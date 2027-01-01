use super::{fs, io, matches_hash, spawn_blocking, verified, Path, MODEL, TOKENS};
use bzip2::read::BzDecoder;
use reqwest::{header, Client, StatusCode};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

pub(super) const SIZE: u64 = 163_002_883;
const SHA256: &str = "7d1efa2138a65b0b488df37f8b89e3d91a60676e416f515b952358d83dfd347e";
#[cfg(not(test))]
const OFFICIAL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2";
#[cfg(test)]
const OFFICIAL: &str = "http://127.0.0.1:1/model";

pub(super) fn length(path: &Path) -> u64 {
    path.metadata().map(|m| m.len()).unwrap_or(0)
}

async fn fetch(client: &Client, url: &str, part: &Path, total: u64) -> Result<(), ()> {
    let mut n = length(part);
    if n == total {
        return Ok(());
    }
    let mut request = client.get(url);
    if n > 0 {
        request = request.header(header::RANGE, format!("bytes={n}-"));
    }
    let mut response = request.send().await.map_err(|_| ())?;
    match response.status() {
        StatusCode::OK => n = 0, // Some mirrors ignore Range. Never append a full response.
        StatusCode::PARTIAL_CONTENT => {
            let range = format!("bytes {n}-{}/{total}", total - 1);
            if response
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|r| r.to_str().ok())
                != Some(&range)
            {
                return Err(());
            }
        }
        _ => return Err(()),
    }
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .append(n > 0)
        .truncate(n == 0)
        .open(part)
        .await
        .map_err(|_| ())?;
    while let Some(bytes) = response.chunk().await.map_err(|_| ())? {
        n += bytes.len() as u64;
        if n > total {
            return Err(());
        }
        file.write_all(&bytes).await.map_err(|_| ())?;
    }
    file.flush().await.map_err(|_| ())?;
    (n == total).then_some(()).ok_or(())
}

pub(super) async fn retrieve(client: &Client, urls: &[&str], part: &Path, size: u64, hash: &str) -> Result<(), ()> {
    if length(part) > size {
        fs::remove_file(part).map_err(|_| ())?;
    }
    for url in urls {
        if fetch(client, url, part, size).await.is_err() {
            continue;
        }
        let path = part.to_owned();
        let expected = hash.to_owned();
        if spawn_blocking(move || matches_hash(&path, &expected))
            .await
            .map_err(|_| ())?
        {
            return Ok(());
        }
        fs::remove_file(part).map_err(|_| ())?;
    }
    Err(())
}

fn unpack(part: &Path) -> io::Result<tempfile::TempDir> {
    let tmp = tempfile::tempdir_in(part.parent().unwrap())?;
    let mut archive = tar::Archive::new(BzDecoder::new(fs::File::open(part)?));
    for item in archive.entries()? {
        let mut entry = item?;
        for name in [MODEL, TOKENS] {
            if entry.path()?.file_name() == Some(name.as_ref()) && entry.header().entry_type().is_file() {
                io::copy(&mut entry, &mut fs::File::create(tmp.path().join(name))?)?;
            }
        }
    }
    if !verified(tmp.path()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(tmp)
}

pub(super) async fn install(dir: &Path, proxy: Option<reqwest::Proxy>) -> Result<(), ()> {
    let mut builder = Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30));
    if let Some(proxy) = proxy {
        builder = builder.proxy(proxy);
    }
    let client = builder.build().map_err(|_| ())?;
    #[cfg(not(test))]
    let mirror = format!("https://gh-proxy.com/{OFFICIAL}");
    #[cfg(test)]
    let mirror = OFFICIAL.to_owned();
    let part = dir.with_extension("part");
    retrieve(&client, &[OFFICIAL, &mirror], &part, SIZE, SHA256).await?;
    // Only the async owner can publish the files. A cancelled unpack drops its temporary directory.
    let path = part.clone();
    let tmp = spawn_blocking(move || unpack(&path))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    if dir.is_dir() && !dir.is_symlink() {
        // Repair only the two managed files, leaving unrelated files alone.
        for name in [MODEL, TOKENS] {
            fs::rename(tmp.path().join(name), dir.join(name)).map_err(|_| ())?;
        }
    } else {
        fs::rename(tmp.path(), dir).map_err(|_| ())?;
    }
    let _ = fs::remove_file(part);
    Ok(())
}
