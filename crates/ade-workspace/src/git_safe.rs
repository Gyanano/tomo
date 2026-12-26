use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};
use std::thread;
use std::time::Duration;

use ade_proto::GitOpClass;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum WorkspaceError {
    #[error("git command failed: {cmd} -> {stderr}")]
    GitFailed { cmd: String, stderr: String },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("submodules are unsupported in Phase 1 (found .gitmodules or gitlink 160000)")]
    SubmodulesUnsupported,
    #[error("workspace {0} not found")]
    NotFound(u64),
    #[error("workspace {0} is in state {1:?}, cannot grant lease")]
    CannotGrantLease(u64, ade_proto::WorkspaceState),
    #[error("workspace {workspace_id} lease mismatch: expected gen {expected}, got {actual}")]
    LeaseMismatch {
        workspace_id: u64,
        expected: u64,
        actual: u64,
    },
    #[error("safe GC refused for workspace {0}: {1}")]
    GcRefused(u64, &'static str),
    #[error("CAS update failed for {target_ref} (expected {old_oid}): {detail}")]
    CasMismatch {
        target_ref: String,
        old_oid: String,
        detail: String,
    },
    #[error("unsafe archive path rejected: {0}")]
    UnsafeArchivePath(String),
    #[error("physical identity mismatch for workspace {0}")]
    PhysicalIdentityMismatch(u64),
    #[error("invalid state transition for workspace {0}: {1:?} -> {2}")]
    InvalidTransition(u64, ade_proto::WorkspaceState, &'static str),
    #[error("human takeover error: {0}")]
    HumanTakeoverError(&'static str),
}

/// Hardened Git runner: strips inherited GIT_DIR/GIT_WORK_TREE/system/global configs,
/// disables hooks, fsmonitor, sshCommand, external diff, auto gc, and enforces fsckObjects.
pub fn run_safe_git(
    repo_dir: &Path,
    op_class: GitOpClass,
    args: &[&str],
) -> Result<Output, WorkspaceError> {
    let max_attempts = if op_class == GitOpClass::ReadOnly { 3 } else { 1 };
    let mut attempt = 0u32;

    loop {
        attempt += 1;
        let mut cmd = Command::new("git");
        cmd.env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .current_dir(repo_dir);

        if op_class == GitOpClass::ReadOnly {
            cmd.arg("--no-optional-locks");
        }

        cmd.args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.sshCommand=/usr/bin/false",
            "-c",
            "core.autocrlf=false",
            "-c",
            "diff.external=",
            "-c",
            "transfer.fsckObjects=true",
            "-c",
            "gc.auto=0",
        ]);
        cmd.args(args);

        let out = cmd.output()?;
        if out.status.success() {
            return Ok(out);
        }

        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let transient_lock = stderr.contains(".lock") || stderr.contains("Unable to create");
        if attempt < max_attempts && transient_lock {
            thread::sleep(Duration::from_millis(50 * u64::from(attempt)));
            continue;
        }
        return Err(WorkspaceError::GitFailed {
            cmd: format!("git {}", args.join(" ")),
            stderr,
        });
    }
}

pub fn git_stdout(
    repo_dir: &Path,
    op_class: GitOpClass,
    args: &[&str],
) -> Result<String, WorkspaceError> {
    let out = run_safe_git(repo_dir, op_class, args)?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Phase 1 fail-fast submodule guard (spec v2.0 §3 Domain 2).
pub fn reject_if_submodules_present(repo_dir: &Path) -> Result<(), WorkspaceError> {
    if repo_dir.join(".gitmodules").exists() {
        return Err(WorkspaceError::SubmodulesUnsupported);
    }
    let stage = git_stdout(repo_dir, GitOpClass::ReadOnly, &["ls-files", "--stage"])?;
    for line in stage.lines() {
        if line.starts_with("160000 ") {
            return Err(WorkspaceError::SubmodulesUnsupported);
        }
    }
    Ok(())
}

/// Inspects a workspace's local `.git/config` without executing hooks/filters and rejects
/// any Bot-planted executable config keys (`filter.*`, `diff.*`, `merge.*`, `credential.*`,
/// `alias.*`, `include*`, `core.fsmonitor`, `core.hooksPath`, `core.sshCommand`, `core.pager`,
/// `core.editor`, `core.askPass`). Neutralizes F-08 host-Git local config escape.
pub fn verify_no_untrusted_local_git_config(repo_dir: &Path) -> Result<(), WorkspaceError> {
    let cfg_path = repo_dir.join(".git").join("config");
    if !cfg_path.is_file() {
        return Ok(());
    }
    let out = Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["config", "--file"])
        .arg(&cfg_path)
        .arg("--list")
        .output()?;
    if !out.status.success() {
        return Err(WorkspaceError::GitFailed {
            cmd: "git config --file .git/config --list".to_string(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    const FORBIDDEN_PREFIXES: &[&str] = &[
        "filter.",
        "diff.",
        "merge.",
        "credential.",
        "alias.",
        "include.",
        "includeif.",
        "uploadpack.",
        "receivepack.",
        "protocol.",
        "core.fsmonitor",
        "core.hookspath",
        "core.sshcommand",
        "core.pager",
        "core.editor",
        "core.askpass",
        "core.attributesfile",
    ];
    let listing = String::from_utf8_lossy(&out.stdout);
    for line in listing.lines() {
        let key = line.split('=').next().unwrap_or("").trim().to_ascii_lowercase();
        if FORBIDDEN_PREFIXES.iter().any(|p| key.starts_with(p)) {
            return Err(WorkspaceError::GitFailed {
                cmd: "verify_no_untrusted_local_git_config".to_string(),
                stderr: format!("rejected untrusted local git config key `{key}` in workspace"),
            });
        }
    }
    Ok(())
}

/// Computes an authoritative snapshot `tree_oid` including untracked files
/// using a temporary `GIT_INDEX_FILE` so `.git/index` is never mutated.
pub fn compute_working_tree_oid(repo_dir: &Path) -> Result<String, WorkspaceError> {
    verify_no_untrusted_local_git_config(repo_dir)?;
    let tmp = tempfile::TempDir::new()?;
    let idx_path = tmp.path().join("ade-temp-index");

    let run_with_idx = |args: &[&str]| -> Result<String, WorkspaceError> {
        let out = Command::new("git")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_INDEX_FILE", &idx_path)
            .current_dir(repo_dir)
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.autocrlf=false",
                "-c",
                "gc.auto=0",
            ])
            .args(args)
            .output()?;
        if !out.status.success() {
            return Err(WorkspaceError::GitFailed {
                cmd: format!("git {}", args.join(" ")),
                stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            });
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };

    let _ = run_with_idx(&["add", "-A"])?;
    run_with_idx(&["write-tree"])
}

/// Materializes a frozen `tree_oid` into `dest_dir` safely (refusing `..` or absolute paths
/// and refusing symlink entries escaping `dest_dir`), neutralizing A5 TOCTOU attacks.
pub fn materialize_frozen_tree(
    repo_dir: &Path,
    frozen_tree_oid: &str,
    dest_dir: &Path,
) -> Result<(), WorkspaceError> {
    if !frozen_tree_oid
        .chars()
        .all(|c| c.is_ascii_hexdigit())
        || frozen_tree_oid.is_empty()
    {
        return Err(WorkspaceError::GitFailed {
            cmd: "materialize_frozen_tree".to_string(),
            stderr: format!("invalid tree oid: {frozen_tree_oid}"),
        });
    }

    fs::create_dir_all(dest_dir)?;

    // Validate all tree entries first (reject symlinks or path traversal entries).
    let ls = git_stdout(
        repo_dir,
        GitOpClass::ReadOnly,
        &["ls-tree", "-r", "-z", frozen_tree_oid],
    )?;
    for entry in ls.split('\0').filter(|e| !e.is_empty()) {
        let Some((meta, path_str)) = entry.split_once('\t') else {
            continue;
        };
        if meta.starts_with("120000 ") {
            return Err(WorkspaceError::UnsafeArchivePath(format!(
                "symlink refused in materialized tree: {path_str}"
            )));
        }
        if meta.starts_with("160000 ") {
            return Err(WorkspaceError::SubmodulesUnsupported);
        }
        let p = Path::new(path_str);
        if p.is_absolute()
            || p.components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            return Err(WorkspaceError::UnsafeArchivePath(path_str.to_string()));
        }
    }

    // Stream `git archive --format=tar` into `tar -x -C dest_dir` (no shell interpolation).
    let archive_out = run_safe_git(
        repo_dir,
        GitOpClass::ReadOnly,
        &["archive", "--format=tar", frozen_tree_oid],
    )?;
    let mut tar = Command::new("tar")
        .args(["-x", "-C"])
        .arg(dest_dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = tar.stdin.take() {
        use std::io::Write;
        stdin.write_all(&archive_out.stdout)?;
    }
    let tar_out = tar.wait_with_output()?;
    if !tar_out.status.success() {
        return Err(WorkspaceError::GitFailed {
            cmd: "tar -x".to_string(),
            stderr: String::from_utf8_lossy(&tar_out.stderr).trim().to_string(),
        });
    }
    Ok(())
}

pub fn changed_paths_between(
    repo_dir: &Path,
    base_oid: &str,
    head_oid: &str,
) -> Result<Vec<String>, WorkspaceError> {
    let out = git_stdout(
        repo_dir,
        GitOpClass::ReadOnly,
        &["diff", "--name-only", base_oid, head_oid],
    )?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

pub fn diff_between_trees(
    repo_dir: &Path,
    base_oid: &str,
    head_oid: &str,
) -> Result<String, WorkspaceError> {
    git_stdout(
        repo_dir,
        GitOpClass::ReadOnly,
        &["diff", "--no-ext-diff", "--no-textconv", base_oid, head_oid],
    )
}

pub fn ensure_dir_exists(path: &Path) -> Result<PathBuf, WorkspaceError> {
    fs::create_dir_all(path)?;
    Ok(fs::canonicalize(path)?)
}
