//! Files on their way between devices, and files that a task hands over as its result.
//!
//! A parcel is named by the SHA-256 of its content. It travels in pieces, so a lost connection
//! costs only the last piece.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(super) const PIECE: usize = 4 * 1024 * 1024;
const MAX_FILES: usize = 50;
const LIST: &str = "files.json";

/// A file with a name for people.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Item {
    pub(super) name: String,
    pub(super) size: u64,
    pub(super) sha: String,
}

fn is_sha(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Name without folders or characters that a file system refuses.
pub(super) fn plain_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let kept: String = last.chars().map(|c| if c.is_control() || r#"<>:"|?*"#.contains(c) { '_' } else { c }).take(120).collect();
    let kept = kept.trim().trim_start_matches('.').trim_end_matches(['.', ' ']).to_string();
    match kept.as_str() {
        "" => "file".to_string(),
        // Such as `aux.txt`, which stands for a device on Windows.
        name if !ade_proto::os::names_windows_refuses(std::iter::once(name)).is_empty() => format!("_{name}"),
        _ => kept,
    }
}

pub(super) fn describe(path: &Path) -> Result<Item, String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("cannot read '{}': {e}", path.display()))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut size = 0u64;
    loop {
        let n = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        size += n as u64;
        hash.update(&buffer[..n]);
    }
    let name = plain_name(&path.file_name().unwrap_or_default().to_string_lossy());
    Ok(Item { name, size, sha: hex::encode(hash.finalize()) })
}

pub(super) fn piece(path: &Path, at: u64) -> Result<Vec<u8>, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(PIECE);
    file.take(PIECE as u64).read_to_end(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

#[derive(Clone)]
pub(super) struct Parcels {
    root: PathBuf,
}

impl Parcels {
    pub(super) fn new(home: &Path) -> Self {
        Self { root: home.join("parcels") }
    }

    /// Removes what was only on its way: old drafts, parcels and the material of old tasks.
    pub(super) fn tidy(&self) {
        let day = std::time::Duration::from_secs(24 * 60 * 60);
        for (name, days) in [("draft", 1), ("in", 14), ("given", 14)] {
            for entry in std::fs::read_dir(self.root.join(name)).into_iter().flatten().flatten() {
                let age = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
                if age.is_some_and(|a| a > day * days) {
                    let path = entry.path();
                    let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
                }
            }
        }
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    fn dir(&self, name: &str) -> Result<PathBuf, String> {
        let dir = self.root.join(name);
        std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create '{}': {e}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.root, std::fs::Permissions::from_mode(0o700));
        }
        Ok(dir)
    }

    /// A new empty place for a file that is about to be sent.
    pub(super) fn draft(&self, name: &str) -> Result<PathBuf, String> {
        let path = self.dir("draft")?.join(plain_name(name));
        let _ = std::fs::remove_file(&path);
        Ok(path)
    }

    /// Where a parcel lies once it arrived.
    pub(super) fn arrived(&self, sha: &str) -> Option<PathBuf> {
        let path = self.root.join("in").join(sha);
        (is_sha(sha) && path.is_file()).then_some(path)
    }

    /// Bytes of a parcel that are here.
    pub(super) fn have(&self, sha: &str) -> u64 {
        if !is_sha(sha) {
            return 0;
        }
        let part = self.root.join("in").join(format!("{sha}.part"));
        let path = self.arrived(sha).unwrap_or(part);
        std::fs::metadata(path).map_or(0, |m| m.len())
    }

    /// Adds a piece. Returns how much is here now. A piece that does not fit changes nothing.
    pub(super) fn add(&self, sha: &str, size: u64, at: u64, bytes: &[u8]) -> Result<u64, String> {
        if !is_sha(sha) || bytes.len() > PIECE {
            return Err("not a piece of a parcel".to_string());
        }
        let have = self.have(sha);
        if self.arrived(sha).is_some() || at != have {
            return Ok(have);
        }
        if at + bytes.len() as u64 > size {
            return Err("the piece is longer than the parcel".to_string());
        }
        let dir = self.dir("in")?;
        let part = dir.join(format!("{sha}.part"));
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&part).map_err(|e| e.to_string())?;
        file.write_all(bytes).map_err(|e| e.to_string())?;
        let have = at + bytes.len() as u64;
        if have == size {
            file.sync_all().map_err(|e| e.to_string())?;
            drop(file);
            if describe(&part)?.sha != sha {
                let _ = std::fs::remove_file(&part);
                return Err("the parcel was damaged on its way".to_string());
            }
            std::fs::rename(&part, dir.join(sha)).map_err(|e| e.to_string())?;
        }
        Ok(have)
    }

    pub(super) fn drop_parcel(&self, sha: &str) {
        if let Some(path) = self.arrived(sha) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Lays arrived parcels under their names into a folder of their own.
    pub(super) fn lay_out(&self, folder: &str, items: &[Item]) -> Result<Vec<PathBuf>, String> {
        let dir = self.dir(&format!("given/{}", plain_name(folder)))?;
        let mut out = Vec::new();
        for (n, item) in items.iter().enumerate() {
            let mut to = dir.join(plain_name(&item.name));
            if items[..n].iter().any(|i| plain_name(&i.name) == plain_name(&item.name)) {
                to = dir.join(format!("{n}-{}", plain_name(&item.name)));
            }
            if !to.exists() {
                let from = self.arrived(&item.sha).ok_or_else(|| format!("'{}' did not arrive", item.name))?;
                std::fs::hard_link(&from, &to).or_else(|_| std::fs::copy(&from, &to).map(|_| ())).map_err(|e| e.to_string())?;
            }
            out.push(to);
        }
        Ok(out)
    }

    /// Folder with the files that a task handed over.
    pub(super) fn results(&self, key: &str) -> PathBuf {
        self.root.join("results").join(plain_name(key))
    }

    pub(super) fn list(&self, key: &str) -> Vec<Item> {
        let raw = std::fs::read(self.results(key).join(LIST)).unwrap_or_default();
        serde_json::from_slice(&raw).unwrap_or_default()
    }

    /// Path of a file that a task handed over, if it is here.
    pub(super) fn result(&self, key: &str, item: &Item) -> Option<PathBuf> {
        let path = self.results(key).join(plain_name(&item.name));
        path.is_file().then_some(path)
    }

    /// Takes a file as a result. An older one of the same name is replaced.
    pub(super) fn keep(&self, key: &str, from: &Path, mut item: Item) -> Result<Item, String> {
        let dir = self.dir(&format!("results/{}", plain_name(key)))?;
        let mut all = self.list(key);
        all.retain(|i| i.name != item.name);
        if all.len() >= MAX_FILES {
            return Err(format!("a task can hand over at most {MAX_FILES} files"));
        }
        let mut to = dir.join(plain_name(&item.name));
        let _ = std::fs::remove_file(&to);
        // Windows keeps a file that is open in another program, so the new one gets its own name.
        let (stem, ending) = match item.name.rsplit_once('.') {
            Some((stem, ending)) if !stem.is_empty() => (stem.to_string(), format!(".{ending}")),
            _ => (item.name.clone(), String::new()),
        };
        for n in 2..100 {
            if !to.exists() {
                break;
            }
            item.name = format!("{stem}-{n}{ending}");
            to = dir.join(plain_name(&item.name));
        }
        // A rename needs no space. Between disks only a copy works.
        if std::fs::rename(from, &to).is_err() {
            std::fs::copy(from, &to).map_err(|e| format!("cannot keep '{}': {e}", item.name))?;
            let _ = std::fs::remove_file(from);
        }
        all.push(item.clone());
        let raw = serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(LIST), raw).map_err(|e| e.to_string())?;
        Ok(item)
    }

    /// Notes files that are still on another device.
    pub(super) fn expect(&self, key: &str, items: &[Item]) -> Result<(), String> {
        let dir = self.dir(&format!("results/{}", plain_name(key)))?;
        let raw = serde_json::to_vec_pretty(items).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(LIST), raw).map_err(|e| e.to_string())
    }

    /// Puts an arrived parcel in its place among the results.
    pub(super) fn settle(&self, key: &str, item: &Item) -> Result<PathBuf, String> {
        let to = self.dir(&format!("results/{}", plain_name(key)))?.join(plain_name(&item.name));
        let from = self.arrived(&item.sha).ok_or("the parcel is not here")?;
        std::fs::rename(from, &to).map_err(|e| e.to_string())?;
        Ok(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_parcel_arrives_in_pieces_and_survives_repeats() {
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join("成片 1.mp4");
        std::fs::write(&from, vec![7u8; 10_000]).unwrap();
        let item = describe(&from).unwrap();
        assert_eq!((item.name.as_str(), item.size), ("成片 1.mp4", 10_000));
        let p = Parcels::new(&tmp.path().join("other"));
        assert_eq!(p.add(&item.sha, item.size, 0, &[7; 6_000]), Ok(6_000));
        // The answer got lost, so the piece comes again.
        assert_eq!(p.add(&item.sha, item.size, 0, &[7; 6_000]), Ok(6_000));
        assert_eq!(p.have(&item.sha), 6_000);
        assert!(p.arrived(&item.sha).is_none());
        assert_eq!(p.add(&item.sha, item.size, 6_000, &[7; 4_000]), Ok(10_000));
        assert_eq!(p.add(&item.sha, item.size, 0, &[7; 6_000]), Ok(10_000));
        let laid = p.lay_out("../x", std::slice::from_ref(&item)).unwrap();
        assert!(laid[0].starts_with(tmp.path().join("other/parcels/given")), "{laid:?}");
        p.expect("t1", std::slice::from_ref(&item)).unwrap();
        assert!(p.result("t1", &item).is_none());
        assert_eq!(std::fs::read(p.settle("t1", &item).unwrap()).unwrap().len(), 10_000);
        assert!(p.result("t1", &p.list("t1")[0]).is_some());

        let wrong = "0".repeat(64);
        assert!(p.add(&wrong, 3, 0, b"abc").is_err());
        assert_eq!(p.have(&wrong), 0);
        assert!(p.add("../../x", 3, 0, b"abc").is_err());
        assert_eq!(plain_name("../../.ssh/id"), "id");
        assert_eq!(plain_name("..\\a?b"), "a_b");
        assert_eq!(plain_name(".."), "file");
    }

    #[test]
    fn a_result_replaces_the_older_one() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Parcels::new(tmp.path());
        for text in ["one", "three"] {
            let from = tmp.path().join("a.txt");
            std::fs::write(&from, text).unwrap();
            let item = describe(&from).unwrap();
            p.keep("k", &from, item).unwrap();
            assert!(!from.exists());
        }
        let all = p.list("k");
        assert_eq!((all.len(), all[0].size), (1, 5));
        assert_eq!(std::fs::read_to_string(p.result("k", &all[0]).unwrap()).unwrap(), "three");
    }
}
