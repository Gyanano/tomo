//! Moves the code of a project between devices and to its remote, and merges what comes back.
//!
//! Everything local runs through the hardened Git runner. Only [`net`] uses the user's own Git
//! setup, because the sign-in for the remote lives there; it runs no hook of the project.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ade_proto::GitOpClass;
use ade_workspace::{
    detect_protected_default_branch, git_stdout, run_safe_git, sync_checked_out_branch_after_cas,
    verify_no_untrusted_local_git_config,
};

use crate::settings::UserSettings;
use crate::verify_presets::detect_workspace_check;

const NET_LIMIT: Duration = Duration::from_secs(600);
const CHECK_LIMIT: Duration = Duration::from_secs(1_800);
const MAX_OUTPUT: usize = 4 * 1024;
/// Rounds against somebody who pushes at the same time.
const ROUNDS: usize = 3;

fn local(repo: &Path, args: &[&str]) -> Result<(), String> {
    run_safe_git(repo, GitOpClass::WorktreeLocal, args).map(|_| ()).map_err(|e| e.to_string())
}

fn read(repo: &Path, args: &[&str]) -> Result<String, String> {
    git_stdout(repo, GitOpClass::ReadOnly, args).map_err(|e| e.to_string())
}

/// `refs/heads/…` that tasks start from and are merged into.
pub(super) fn default_ref(repo: &Path) -> Result<String, String> {
    detect_protected_default_branch(repo).map(|r| r.0).map_err(|e| e.to_string())
}

/// Last commit that two branches have in common.
pub(super) fn meeting(repo: &Path, a: &str, b: &str) -> Option<String> {
    read(repo, &["merge-base", a, b]).ok().filter(|o| !o.is_empty())
}

pub(super) fn oid(repo: &Path, name: &str) -> Option<String> {
    let wanted = format!("{name}^{{commit}}");
    read(repo, &["rev-parse", "-q", "--verify", &wanted]).ok().filter(|o| !o.is_empty())
}

fn is_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn contains(repo: &Path, whole: &str, part: &str) -> bool {
    read(repo, &["merge-base", "--is-ancestor", part, whole]).is_ok()
}

/// Address of `origin`, if other devices can use it as well.
pub(super) fn remote_of(repo: &Path) -> Option<String> {
    let url = read(repo, &["config", "--get", "remote.origin.url"]).ok()?;
    may_fetch(&url).then_some(url)
}

fn file_remotes() -> bool {
    // Tests have no server.
    std::env::var("TOMO_FILE_REMOTES").is_ok_and(|v| v == "1")
}

/// Whether Git may be sent to this address, which another device named. Local paths and helpers
/// such as `ext::` are out.
pub(super) fn may_fetch(url: &str) -> bool {
    let plain = !url.starts_with('-') && !url.contains("::") && !url.chars().any(|c| c.is_control() || c.is_whitespace());
    let scp_like = url.split_once(':').is_some_and(|(host, path)| {
        host.contains('@') && !host.contains('/') && !path.is_empty() && !path.starts_with('-')
    });
    let known = url.starts_with("https://") || url.starts_with("ssh://") || scp_like;
    plain && (known || (file_remotes() && url.starts_with("file://")))
}

/// The same project behind `git@host:a/b.git` and `https://host/a/b`.
pub(super) fn same_remote(a: &str, b: &str) -> bool {
    let bare = |url: &str| {
        let url = url.trim().trim_end_matches('/').trim_end_matches(".git").to_lowercase();
        let rest = url.split_once("://").map_or(url.as_str(), |(_, r)| r).to_string();
        let rest = rest.split_once('@').map_or(rest.as_str(), |(_, r)| r).to_string();
        rest.replacen(':', "/", 1)
    };
    bare(a) == bare(b)
}

/// Whether the remote had everything of the default branch when Git last talked to it.
pub(super) fn is_pushed(repo: &Path) -> bool {
    let Ok(target) = default_ref(repo) else { return false };
    let there = target.replacen("refs/heads/", "refs/remotes/origin/", 1);
    matches!((oid(repo, &target), oid(repo, &there)), (Some(here), Some(there)) if contains(repo, &there, &here))
}

/// The `ssh` that the user chose for Git, for example the one of a password manager. It must not ask
/// anything. A choice in the project itself does not count, because others may have written it.
fn ssh_command() -> String {
    let mut cmd = ade_proto::os::git();
    cmd.args(["config", "--global", "--get", "core.sshCommand"]);
    let own = cmd.output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let known = own.contains("ssh") && !own.contains("plink");
    format!("{} -oBatchMode=yes", if known { &own } else { "ssh" })
}

/// Runs Git with the user's own setup, for a remote.
pub(super) async fn net(settings: &UserSettings, dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut env: BTreeMap<String, String> = if settings.auto_system_proxy {
        ade_harness::detect_system_proxy_env()
    } else {
        BTreeMap::new()
    };
    env.extend(settings.proxy_env_overrides());
    let mut cmd = tokio::process::Command::from(ade_proto::os::git());
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY"] {
        cmd.env_remove(name);
    }
    cmd.envs(env)
        .env("PATH", ade_harness::effective_tool_path())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_SSH_COMMAND", ssh_command())
        .env("GIT_ALLOW_PROTOCOL", if file_remotes() { "https:ssh:file" } else { "https:ssh" })
        .env("LC_ALL", "C")
        .args(["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false", "-c", "gc.auto=0"])
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(NET_LIMIT, cmd.output()).await;
    let out = out.map_err(|_| "Git took too long".to_string())?.map_err(|e| e.to_string())?;
    let words = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        return Ok(words);
    }
    // An address can hold a password.
    let secret = |w: &str| w.contains("://") && w.contains('@');
    let safe: Vec<&str> = words.split(' ').map(|w| if secret(w) { "<address>" } else { w }).collect();
    Err(crate::verify::tail_excerpt(&safe.join(" "), MAX_OUTPUT).to_string())
}

/// Writes the commits up to `tips` that the other side lacks into `file`. `None` when it has all.
pub(super) fn pack(repo: &Path, tips: &[&str], they_have: &[String], file: &Path) -> Result<bool, String> {
    let known: Vec<String> = they_have
        .iter()
        .filter(|o| is_oid(o) && oid(repo, o).is_some())
        .map(|o| format!("^{o}"))
        .collect();
    let named: Vec<&&str> = tips.iter().filter(|t| {
        let Some(tip) = oid(repo, t) else { return false };
        !they_have.iter().any(|h| is_oid(h) && oid(repo, h).is_some() && contains(repo, h, &tip))
    }).collect();
    if named.is_empty() {
        return Ok(false);
    }
    let file = file.to_string_lossy();
    let mut args = vec!["bundle", "create", "-q", file.as_ref()];
    args.extend(named.iter().map(|t| **t));
    args.extend(known.iter().map(String::as_str));
    local(repo, &args)?;
    Ok(true)
}

/// Takes the commits of a packed file in, each ref below `prefix`.
pub(super) fn unpack(repo: &Path, file: &Path, prefix: &str) -> Result<(), String> {
    let file = file.to_string_lossy();
    local(repo, &["bundle", "verify", "-q", file.as_ref()])?;
    local(repo, &["fetch", "-q", "--no-tags", "--force", file.as_ref(), &format!("refs/*:{prefix}/*")])
}

/// Files of a commit that cannot exist on this computer.
pub(super) fn impossible_files(repo: &Path, commit: &str) -> Vec<String> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let all = read(repo, &["ls-tree", "-r", "-z", "--name-only", commit]).unwrap_or_default();
    ade_proto::os::names_windows_refuses(all.split('\0').filter(|p| !p.is_empty()))
}

/// Newest commits of all branches, to tell another device what need not be sent.
pub(super) fn tips(repo: &Path) -> Vec<String> {
    let list = read(repo, &["for-each-ref", "--count=60", "--sort=-committerdate", "--format=%(objectname)", "refs/heads", "refs/remotes", "refs/tomo"]);
    let mut all: Vec<String> = list.unwrap_or_default().lines().map(str::to_string).collect();
    all.sort();
    all.dedup();
    all
}

/// Moves a branch and the files that are checked out from it.
pub(super) fn move_branch(repo: &Path, target: &str, old: Option<&str>, new: &str) -> Result<(), String> {
    let zero = "0".repeat(new.len());
    local(repo, &["update-ref", target, new, old.unwrap_or(&zero)])?;
    match old {
        Some(old) => {
            sync_checked_out_branch_after_cas(repo, target, old, new).map_err(|e| e.to_string())?;
        }
        None => {
            if let Err(e) = local(repo, &["reset", "-q", "--hard"]) {
                // Without its files the branch would look finished to the next try.
                let _ = local(repo, &["update-ref", "-d", target, new]);
                return Err(e);
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Landed {
    Merged,
    Conflict(Vec<String>),
    /// The checks failed on the merged code.
    Checks(String),
}

fn conflicts(repo: &Path, a: &str, b: &str) -> Vec<String> {
    let out = ade_proto::os::git()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["-c", "core.quotepath=false", "merge-tree", "--write-tree", "--name-only", "--no-messages", a, b])
        .current_dir(repo)
        .output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    text.lines().skip(1).filter(|l| !l.trim().is_empty()).map(str::to_string).collect()
}

/// Brings `tip`, whose own checks passed elsewhere, into the default branch. When the branch went
/// on meanwhile, the two are merged and the project's checks run on the result first.
pub(super) async fn land(repo: &Path, tip: &str, denied: &[PathBuf]) -> Result<Landed, String> {
    let target = default_ref(repo)?;
    for _ in 0..ROUNDS {
        let old = oid(repo, &target).ok_or("the default branch has no commit")?;
        if contains(repo, &old, tip) {
            return Ok(Landed::Merged);
        }
        let new = if contains(repo, tip, &old) {
            tip.to_string()
        } else {
            let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
            let tree = dir.path().join("merge");
            let private = ade_workspace::PrivateIntegrationRepo::init_from(repo, &tree).map_err(|e| e.to_string())?;
            private.fetch_object_to_ref(repo, tip, "refs/tomo/theirs").map_err(|e| e.to_string())?;
            let merged = private.rebase_or_merge_candidate_onto(&old, tip, &old, repo);
            let Ok((merged, _)) = merged else {
                return Ok(Landed::Conflict(conflicts(repo, &old, tip)));
            };
            if let Some(check) = detect_workspace_check(private.path()) {
                for cmd in check.install.iter().chain([&check.command]) {
                    let ran = ade_harness::run_workspace_command(private.path(), cmd, CHECK_LIMIT, denied.to_vec());
                    let (code, out) = ran.await?;
                    if code != Some(0) {
                        let tail = crate::verify::tail_excerpt(&out, MAX_OUTPUT);
                        return Ok(Landed::Checks(format!("{cmd} (exit {code:?})\n{tail}")));
                    }
                }
            }
            let from = private.path().to_string_lossy().into_owned();
            local(repo, &["fetch", "-q", "--no-tags", &from, &merged])?;
            merged
        };
        if move_branch(repo, &target, Some(&old), &new).is_ok() {
            return Ok(Landed::Merged);
        }
        // Another task was merged in between.
    }
    Err("the default branch kept changing".to_string())
}

/// Pushes the default branch. When the remote is ahead, its commits are merged first; nothing is
/// ever overwritten.
pub(super) async fn push(settings: &UserSettings, repo: &Path, denied: &[PathBuf]) -> Result<(), String> {
    verify_no_untrusted_local_git_config(repo).map_err(|e| e.to_string())?;
    if remote_of(repo).is_none() {
        return Err("the project has no remote named origin".to_string());
    }
    let target = default_ref(repo)?;
    let spec = format!("{target}:{target}");
    for _ in 0..ROUNDS {
        let Err(words) = net(settings, repo, &["push", "--porcelain", "origin", &spec]).await else {
            return Ok(());
        };
        let behind = ["fetch first", "non-fast-forward", "failed to push some refs"];
        if !behind.iter().any(|w| words.contains(w)) {
            return Err(words);
        }
        net(settings, repo, &["fetch", "--no-tags", "origin", &target]).await?;
        let theirs = oid(repo, "FETCH_HEAD").ok_or("the remote branch is empty")?;
        if oid(repo, &target).is_some_and(|ours| contains(repo, &ours, &theirs)) {
            // The remote is not ahead, so it refuses for a reason of its own.
            return Err(words);
        }
        match land(repo, &theirs, denied).await? {
            Landed::Merged => {}
            Landed::Conflict(files) => {
                return Err(format!("the remote has changes that conflict with these files: {}", files.join(", ")))
            }
            Landed::Checks(out) => {
                return Err(format!("the checks fail together with the newer commits of the remote:\n{out}"))
            }
        }
    }
    Err("the remote kept changing".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(dir: &Path, name: &str) -> PathBuf {
        let repo = dir.join(name);
        std::fs::create_dir_all(&repo).unwrap();
        local(&repo, &["init", "-q", "-b", "main"]).unwrap();
        repo
    }

    fn commit(repo: &Path, file: &str, text: &str) -> String {
        std::fs::write(repo.join(file), text).unwrap();
        local(repo, &["add", "-A"]).unwrap();
        local(repo, &["-c", "user.name=T", "-c", "user.email=t@local", "commit", "-qm", file]).unwrap();
        oid(repo, "HEAD").unwrap()
    }

    #[tokio::test]
    async fn code_goes_to_another_device_and_comes_back() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, far) = (repo(tmp.path(), "home"), repo(tmp.path(), "far"));
        let file = tmp.path().join("code");
        let base = commit(&home, "a.txt", "1\n");
        assert!(pack(&home, &["refs/heads/main"], &[], &file).unwrap());
        unpack(&far, &file, "refs/tomo/from").unwrap();
        move_branch(&far, "refs/heads/main", None, &base).unwrap();
        assert_eq!(std::fs::read_to_string(far.join("a.txt")).unwrap().replace('\r', ""), "1\n");
        // Nothing is sent twice.
        assert!(!pack(&home, &["refs/heads/main"], &tips(&far), &file).unwrap());

        let done = commit(&far, "b.txt", "far\n");
        std::fs::remove_file(&file).unwrap();
        assert!(pack(&far, &["refs/heads/main"], &tips(&home), &file).unwrap());
        unpack(&home, &file, "refs/tomo/far/t1").unwrap();
        // The user went on at home meanwhile, with other files and an unsaved edit.
        commit(&home, "c.txt", "home\n");
        std::fs::write(home.join("a.txt"), "being edited\n").unwrap();
        assert_eq!(land(&home, &done, &[]).await.unwrap(), Landed::Merged);
        for (name, text) in [("a.txt", "being edited\n"), ("b.txt", "far\n"), ("c.txt", "home\n")] {
            assert_eq!(std::fs::read_to_string(home.join(name)).unwrap().replace('\r', ""), text);
        }
        assert_eq!(land(&home, &done, &[]).await.unwrap(), Landed::Merged);

        let theirs = commit(&far, "c.txt", "other\n");
        std::fs::remove_file(&file).unwrap();
        pack(&far, &["refs/heads/main"], &tips(&home), &file).unwrap();
        unpack(&home, &file, "refs/tomo/far/t2").unwrap();
        let before = oid(&home, "refs/heads/main");
        assert_eq!(land(&home, &theirs, &[]).await.unwrap(), Landed::Conflict(vec!["c.txt".into()]));
        assert_eq!(oid(&home, "refs/heads/main"), before);
    }

    #[tokio::test]
    async fn only_real_remotes_are_used_and_a_push_never_overwrites() {
        for url in ["https://github.com/a/b.git", "ssh://git@host/a", "git@github.com:a/b.git"] {
            assert!(may_fetch(url), "{url}");
        }
        for url in ["ext::sh -c x", "/tmp/x", "file:///tmp/x", "-oProxyCommand=x", "--upload-pack=x", "http://x/y", "git@h:-x"] {
            assert!(!may_fetch(url), "{url}");
        }
        assert!(same_remote("git@github.com:A/b.git", "https://github.com/a/b/"));
        assert!(same_remote("https://user@github.com/a/b", "ssh://git@github.com/a/b.git"));
        assert!(!same_remote("https://github.com/a/b", "https://github.com/a/c"));

        std::env::set_var("TOMO_FILE_REMOTES", "1");
        let tmp = tempfile::tempdir().unwrap();
        let bare = tmp.path().join("remote.git");
        run_safe_git(tmp.path(), GitOpClass::WorktreeLocal, &["init", "-q", "--bare", "-b", "main", "remote.git"]).unwrap();
        let url = format!("file://{}", bare.display());
        let (mine, other) = (repo(tmp.path(), "mine"), repo(tmp.path(), "other"));
        let settings = UserSettings { auto_system_proxy: false, ..UserSettings::default() };
        commit(&mine, "a.txt", "1\n");
        assert!(push(&settings, &mine, &[]).await.unwrap_err().contains("no remote"));
        for r in [&mine, &other] {
            local(r, &["remote", "add", "origin", &url]).unwrap();
        }
        push(&settings, &mine, &[]).await.unwrap();
        // Somebody else pushes something, and then both changed the same file.
        net(&settings, &other, &["fetch", "-q", "origin"]).await.unwrap();
        local(&other, &["reset", "-q", "--hard", "refs/remotes/origin/main"]).unwrap();
        let theirs = commit(&other, "b.txt", "2\n");
        push(&settings, &other, &[]).await.unwrap();
        let ours = commit(&mine, "c.txt", "3\n");
        push(&settings, &mine, &[]).await.unwrap();
        let there = oid(&bare, "main").unwrap();
        assert!(contains(&bare, &there, &theirs) && contains(&bare, &there, &ours));
        assert!(mine.join("b.txt").exists());
        commit(&other, "c.txt", "x\n");
        let before = oid(&other, "HEAD");
        assert!(push(&settings, &other, &[]).await.unwrap_err().contains("c.txt"));
        assert_eq!((oid(&bare, "main"), oid(&other, "HEAD")), (Some(there), before));
        std::env::remove_var("TOMO_FILE_REMOTES");
    }
}
