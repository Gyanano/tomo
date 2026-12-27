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
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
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
            "core.pager=cat",
            "-c",
            "diff.external=",
            "-c",
            "filter.lfs.smudge=",
            "-c",
            "filter.lfs.clean=",
            "-c",
            "filter.lfs.process=",
            "-c",
            "filter.lfs.required=false",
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

const MAX_LOCAL_GIT_CONFIG_BYTES: u64 = 1024 * 1024;

fn inspect_git_config_file_safe(cfg_path: &Path) -> Result<(), WorkspaceError> {
    if !cfg_path.exists() && fs::symlink_metadata(cfg_path).is_err() {
        return Ok(());
    }
    let meta = fs::symlink_metadata(cfg_path)?;
    if meta.file_type().is_symlink() {
        return Err(WorkspaceError::GitFailed {
            cmd: "verify_no_untrusted_local_git_config".to_string(),
            stderr: format!("rejected symlinked git config file: {}", cfg_path.display()),
        });
    }
    if meta.len() > MAX_LOCAL_GIT_CONFIG_BYTES {
        return Err(WorkspaceError::GitFailed {
            cmd: "verify_no_untrusted_local_git_config".to_string(),
            stderr: format!(
                "rejected oversized git config file ({} bytes): {}",
                meta.len(),
                cfg_path.display()
            ),
        });
    }
    let out = Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["config", "--no-includes", "--file"])
        .arg(cfg_path)
        .args(["--list", "-z"])
        .output()?;
    if !out.status.success() {
        return Err(WorkspaceError::GitFailed {
            cmd: format!("git config --no-includes --file {} --list -z", cfg_path.display()),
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
        "core.worktree",
        "core.gitproxy",
        "extensions.",
    ];
    for entry in out.stdout.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        let key_bytes = match entry.iter().position(|&b| b == b'\n') {
            Some(pos) => &entry[..pos],
            None => entry,
        };
        let key = String::from_utf8_lossy(key_bytes).trim().to_ascii_lowercase();
        if FORBIDDEN_PREFIXES.iter().any(|p| key.starts_with(p)) {
            return Err(WorkspaceError::GitFailed {
                cmd: "verify_no_untrusted_local_git_config".to_string(),
                stderr: format!("rejected untrusted local git config key `{key}` in workspace"),
            });
        }
    }
    Ok(())
}

/// Inspects a workspace's `.git` directory/gitfile, `config`, `config.worktree`, and `info/attributes`
/// without executing hooks/filters. Rejects symlinked `.git`, unexpected gitfiles pointing outside
/// the workspace, and Bot-planted executable config/attribute keys (neutralizes F-08).
pub fn verify_no_untrusted_local_git_config(repo_dir: &Path) -> Result<(), WorkspaceError> {
    let canon_repo = fs::canonicalize(repo_dir)?;
    let dot_git = canon_repo.join(".git");
    if !dot_git.exists() && fs::symlink_metadata(&dot_git).is_err() {
        return Ok(());
    }
    let meta = fs::symlink_metadata(&dot_git)?;
    if meta.file_type().is_symlink() {
        return Err(WorkspaceError::GitFailed {
            cmd: "verify_no_untrusted_local_git_config".to_string(),
            stderr: "rejected symlinked .git in workspace".to_string(),
        });
    }

    let git_dir = if meta.is_file() {
        // Gitfile (`gitdir: <path>`): reject any gitfile redirecting outside this workspace
        let raw = fs::read_to_string(&dot_git)?;
        let Some(target) = raw.trim().strip_prefix("gitdir:").map(str::trim) else {
            return Err(WorkspaceError::GitFailed {
                cmd: "verify_no_untrusted_local_git_config".to_string(),
                stderr: "rejected malformed .git gitfile in workspace".to_string(),
            });
        };
        let target_path = if Path::new(target).is_absolute() {
            PathBuf::from(target)
        } else {
            canon_repo.join(target)
        };
        let canon_target = fs::canonicalize(&target_path).map_err(|_| WorkspaceError::GitFailed {
            cmd: "verify_no_untrusted_local_git_config".to_string(),
            stderr: format!("rejected unresolvable .git gitfile target `{target}`"),
        })?;
        if !canon_target.starts_with(&canon_repo) {
            return Err(WorkspaceError::GitFailed {
                cmd: "verify_no_untrusted_local_git_config".to_string(),
                stderr: format!(
                    "rejected .git gitfile pointing outside workspace: {}",
                    canon_target.display()
                ),
            });
        }
        canon_target
    } else {
        dot_git
    };

    inspect_git_config_file_safe(&git_dir.join("config"))?;
    inspect_git_config_file_safe(&git_dir.join("config.worktree"))?;

    // F-08: Guard `commondir` indirection against redirecting config/attributes outside workspace.
    let commondir_file = git_dir.join("commondir");
    if commondir_file.exists() || fs::symlink_metadata(&commondir_file).is_ok() {
        if fs::symlink_metadata(&commondir_file)?.file_type().is_symlink() {
            return Err(WorkspaceError::GitFailed {
                cmd: "verify_no_untrusted_local_git_config".to_string(),
                stderr: "rejected symlinked .git/commondir".to_string(),
            });
        }
        let raw_common = fs::read_to_string(&commondir_file)?;
        let rel = raw_common.trim();
        let common_path = if Path::new(rel).is_absolute() {
            PathBuf::from(rel)
        } else {
            git_dir.join(rel)
        };
        let canon_common =
            fs::canonicalize(&common_path).map_err(|_| WorkspaceError::GitFailed {
                cmd: "verify_no_untrusted_local_git_config".to_string(),
                stderr: format!("rejected unresolvable .git/commondir `{rel}`"),
            })?;
        if !canon_common.starts_with(&canon_repo) {
            return Err(WorkspaceError::GitFailed {
                cmd: "verify_no_untrusted_local_git_config".to_string(),
                stderr: format!(
                    "rejected .git/commondir pointing outside workspace: {}",
                    canon_common.display()
                ),
            });
        }
        inspect_git_config_file_safe(&canon_common.join("config"))?;
        inspect_git_config_file_safe(&canon_common.join("config.worktree"))?;
    }

    let info_attrs = git_dir.join("info").join("attributes");
    if info_attrs.exists() || fs::symlink_metadata(&info_attrs).is_ok() {
        let attrs_meta = fs::symlink_metadata(&info_attrs)?;
        if attrs_meta.file_type().is_symlink() {
            return Err(WorkspaceError::GitFailed {
                cmd: "verify_no_untrusted_local_git_config".to_string(),
                stderr: "rejected symlinked .git/info/attributes".to_string(),
            });
        }
        if attrs_meta.len() > MAX_LOCAL_GIT_CONFIG_BYTES {
            return Err(WorkspaceError::GitFailed {
                cmd: "verify_no_untrusted_local_git_config".to_string(),
                stderr: "rejected oversized .git/info/attributes".to_string(),
            });
        }
        let attrs = fs::read_to_string(&info_attrs)?;
        for line in attrs.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let lower = trimmed.to_ascii_lowercase();
            if lower.contains("filter=") || lower.contains("diff=") || lower.contains("merge=") {
                return Err(WorkspaceError::GitFailed {
                    cmd: "verify_no_untrusted_local_git_config".to_string(),
                    stderr: "rejected untrusted filter/diff/merge attribute in .git/info/attributes"
                        .to_string(),
                });
            }
        }
    }

    Ok(())
}

/// Inspects a repository's local git configuration using NUL-delimited
/// `git config --no-includes --local --list -z` without executing hooks or filters,
/// returning `true` if any `filter.*.smudge`/`clean`/`process` driver or
/// `include.`/`includeif.` directive is configured (or if any local config file is a symlink
/// or oversized).
pub(crate) fn has_local_filter_or_include_config(repo_dir: &Path) -> Result<bool, WorkspaceError> {
    let git_dir_raw = git_stdout(repo_dir, GitOpClass::ReadOnly, &["rev-parse", "--git-dir"])?;
    let common_dir_raw = git_stdout(
        repo_dir,
        GitOpClass::ReadOnly,
        &["rev-parse", "--git-common-dir"],
    )?;

    let resolve_dir = |raw: &str| {
        let p = Path::new(raw);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            repo_dir.join(p)
        }
    };

    let git_dir = resolve_dir(&git_dir_raw);
    let common_dir = resolve_dir(&common_dir_raw);

    let mut cfg_paths = vec![git_dir.join("config"), git_dir.join("config.worktree")];
    if common_dir != git_dir {
        cfg_paths.push(common_dir.join("config"));
        cfg_paths.push(common_dir.join("config.worktree"));
    }

    for cfg_path in &cfg_paths {
        if !cfg_path.exists() && fs::symlink_metadata(cfg_path).is_err() {
            continue;
        }
        let meta = fs::symlink_metadata(cfg_path)?;
        if meta.file_type().is_symlink() || meta.len() > MAX_LOCAL_GIT_CONFIG_BYTES {
            return Ok(true);
        }
    }

    let out = match run_safe_git(
        repo_dir,
        GitOpClass::ReadOnly,
        &["config", "--no-includes", "--local", "--list", "-z"],
    ) {
        Ok(out) => out,
        Err(WorkspaceError::GitFailed { .. }) => return Ok(true),
        Err(e) => return Err(e),
    };

    Ok(nul_config_has_filter_or_include(&out.stdout))
}

pub(crate) fn nul_config_has_filter_or_include(raw: &[u8]) -> bool {
    for entry in raw.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        let (key_bytes, val_bytes) = match entry.iter().position(|&b| b == b'\n') {
            Some(pos) => (&entry[..pos], &entry[pos + 1..]),
            None => (entry, &[][..]),
        };
        let key = String::from_utf8_lossy(key_bytes).trim().to_ascii_lowercase();
        let val = String::from_utf8_lossy(val_bytes);
        if key.starts_with("include.") || key.starts_with("includeif.") {
            return true;
        }
        if key.starts_with("filter.")
            && (key.ends_with(".smudge") || key.ends_with(".clean") || key.ends_with(".process"))
            && !val.trim().is_empty()
        {
            return true;
        }
    }
    false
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
