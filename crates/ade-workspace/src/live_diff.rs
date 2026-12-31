use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::git_safe::{verify_no_untrusted_local_git_config, WorkspaceError};

pub const DEFAULT_LIVE_DIFF_MAX_BYTES: usize = 128 * 1024;
pub const DEFAULT_LIVE_DIFF_MAX_FILES: usize = 200;
pub const DEFAULT_LIVE_DIFF_TIMEOUT: Duration = Duration::from_secs(5);
pub const MAX_UNTRACKED_FILE_BYTES: u64 = 64 * 1024;

const MAX_STDERR_BYTES: usize = 16 * 1024;
const MIN_STATUS_BYTES: usize = 64 * 1024;
const MAX_STATUS_BYTES: usize = 1024 * 1024;
const MAX_CONFIG_LIST_BYTES: usize = 256 * 1024;
const MAX_ATTR_SCAN_BYTES: u64 = 64 * 1024;
const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafeLiveDiff {
    pub dirty: bool,
    pub files: Vec<String>,
    pub diff: String,
    pub truncated: bool,
}

struct BoundedGitOutput {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    stdout_truncated: bool,
    success: bool,
    timed_out: bool,
}

struct PinnedRoot {
    canon_ws: PathBuf,
    #[cfg(unix)]
    root_file: File,
    #[cfg(unix)]
    dev_ino: (u64, u64),
}

/// Safely collects a bounded, read-only live diff of a repository or workspace without
/// executing untrusted local git configs, hooks, fsmonitor, external diff drivers, or filters,
/// and without following symlinks or blocking on special files (F-01, F-08, F-16).
pub fn collect_safe_live_diff(
    repo_or_ws: &Path,
    max_bytes: usize,
    max_files: usize,
    timeout: Duration,
) -> Result<SafeLiveDiff, WorkspaceError> {
    collect_safe_live_diff_checked(repo_or_ws, None, max_bytes, max_files, timeout)
}

/// Like `collect_safe_live_diff`, additionally pinning the root directory via `O_NOFOLLOW` +
/// `fstat` on Unix and verifying it matches both `expected_dev_ino` (when supplied) and the
/// initial `symlink_metadata` `(dev, ino)` (F-02).
pub fn collect_safe_live_diff_checked(
    repo_or_ws: &Path,
    expected_dev_ino: Option<(u64, u64)>,
    max_bytes: usize,
    max_files: usize,
    timeout: Duration,
) -> Result<SafeLiveDiff, WorkspaceError> {
    let deadline = Instant::now() + timeout;
    let pinned = pin_root_dir(repo_or_ws, expected_dev_ino)?;
    verify_no_untrusted_local_git_config(&pinned.canon_ws)?;

    // F-01: Discover any local `filter.<name>.*` (via NUL-delimited config read) and any
    // `filter=<name>` referenced in root `.gitattributes` so every custom filter driver is
    // dynamically neutralized with `-c filter.<name>.*=` on the subsequent status/diff commands.
    let filter_override_args = discover_dynamic_filter_override_args(&pinned, deadline)?;

    // Re-verify root identity right before spawning read-only git commands.
    verify_pinned_root_unchanged(&pinned)?;

    let status_cap = max_bytes.clamp(MIN_STATUS_BYTES, MAX_STATUS_BYTES);
    let status_out = run_bounded_readonly_git(
        &pinned.canon_ws,
        &filter_override_args,
        &["status", "--porcelain=v1", "-z", "-uall"],
        status_cap,
        deadline,
    )?;
    if status_out.timed_out {
        return Err(WorkspaceError::GitFailed {
            cmd: "git status --porcelain=v1 -z -uall".to_string(),
            stderr: format!("git status timed out after {}ms", timeout.as_millis()),
        });
    }
    if !status_out.success && !status_out.stdout_truncated {
        return Err(WorkspaceError::GitFailed {
            cmd: "git status --porcelain=v1 -z -uall".to_string(),
            stderr: String::from_utf8_lossy(&status_out.stderr).trim().to_string(),
        });
    }

    let (files, untracked, status_had_any, mut files_truncated) =
        parse_porcelain_v1_z(&status_out.stdout, status_out.stdout_truncated, max_files);
    if status_out.stdout_truncated {
        files_truncated = true;
    }

    verify_pinned_root_unchanged(&pinned)?;

    let diff_out = run_bounded_readonly_git(
        &pinned.canon_ws,
        &filter_override_args,
        &["diff", "--no-ext-diff", "--no-textconv", "HEAD"],
        max_bytes,
        deadline,
    )?;
    if diff_out.timed_out {
        return Err(WorkspaceError::GitFailed {
            cmd: "git diff --no-ext-diff --no-textconv HEAD".to_string(),
            stderr: format!("git diff timed out after {}ms", timeout.as_millis()),
        });
    }
    if !diff_out.success && !diff_out.stdout_truncated {
        return Err(WorkspaceError::GitFailed {
            cmd: "git diff --no-ext-diff --no-textconv HEAD".to_string(),
            stderr: String::from_utf8_lossy(&diff_out.stderr).trim().to_string(),
        });
    }

    let mut diff = lossy_utf8_respecting_truncation(&diff_out.stdout, diff_out.stdout_truncated);
    let mut diff_truncated = diff_out.stdout_truncated;
    if diff.len() > max_bytes {
        let (clamped, _) = truncate_utf8_bytes(&diff, max_bytes);
        diff = clamped;
        diff_truncated = true;
    }

    if !diff_truncated && !untracked.is_empty() {
        verify_pinned_root_unchanged(&pinned)?;
        for rel in untracked.iter().take(max_files) {
            if Instant::now() >= deadline {
                diff_truncated = true;
                break;
            }
            if diff.len() >= max_bytes {
                diff_truncated = true;
                break;
            }
            let Some(text) = read_safe_untracked_text_file(&pinned, rel) else {
                continue;
            };
            let block = format_untracked_diff_block(
                rel,
                &text,
                !diff.is_empty() && !diff.ends_with('\n'),
            );
            let remaining = max_bytes.saturating_sub(diff.len());
            let (chunk, hit_cap) = truncate_utf8_bytes(&block, remaining);
            diff.push_str(&chunk);
            if hit_cap {
                diff_truncated = true;
                break;
            }
        }
    }

    let dirty = status_had_any || !files.is_empty() || !diff.trim().is_empty();
    let truncated = files_truncated || diff_truncated;
    Ok(SafeLiveDiff {
        dirty,
        files,
        diff,
        truncated,
    })
}

#[cfg(unix)]
fn pin_root_dir(
    repo_or_ws: &Path,
    expected_dev_ino: Option<(u64, u64)>,
) -> Result<PinnedRoot, WorkspaceError> {
    use nix::fcntl::{open, OFlag};
    use nix::sys::stat::Mode;
    use std::os::unix::fs::MetadataExt;

    let initial_meta = fs::symlink_metadata(repo_or_ws)?;
    if initial_meta.file_type().is_symlink() || !initial_meta.file_type().is_dir() {
        return Err(WorkspaceError::PhysicalIdentityMismatch(0));
    }
    let initial_dev_ino = (initial_meta.dev(), initial_meta.ino());
    if let Some(expected) = expected_dev_ino {
        if initial_dev_ino != expected {
            return Err(WorkspaceError::PhysicalIdentityMismatch(0));
        }
    }

    let root_fd = open(
        repo_or_ws,
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| WorkspaceError::PhysicalIdentityMismatch(0))?;
    let root_file = File::from(root_fd);
    let fd_meta = root_file.metadata()?;
    if !fd_meta.file_type().is_dir() {
        return Err(WorkspaceError::PhysicalIdentityMismatch(0));
    }
    let fd_dev_ino = (fd_meta.dev(), fd_meta.ino());
    if fd_dev_ino != initial_dev_ino {
        return Err(WorkspaceError::PhysicalIdentityMismatch(0));
    }
    if let Some(expected) = expected_dev_ino {
        if fd_dev_ino != expected {
            return Err(WorkspaceError::PhysicalIdentityMismatch(0));
        }
    }

    let canon_ws = ade_proto::os::canonicalize(repo_or_ws)?;
    let canon_meta = fs::symlink_metadata(&canon_ws)?;
    if canon_meta.file_type().is_symlink()
        || !canon_meta.file_type().is_dir()
        || (canon_meta.dev(), canon_meta.ino()) != fd_dev_ino
    {
        return Err(WorkspaceError::PhysicalIdentityMismatch(0));
    }

    Ok(PinnedRoot {
        canon_ws,
        root_file,
        dev_ino: fd_dev_ino,
    })
}

#[cfg(not(unix))]
fn pin_root_dir(
    repo_or_ws: &Path,
    _expected_dev_ino: Option<(u64, u64)>,
) -> Result<PinnedRoot, WorkspaceError> {
    let initial_meta = fs::symlink_metadata(repo_or_ws)?;
    if initial_meta.file_type().is_symlink() || !initial_meta.file_type().is_dir() {
        return Err(WorkspaceError::PhysicalIdentityMismatch(0));
    }
    let canon_ws = ade_proto::os::canonicalize(repo_or_ws)?;
    Ok(PinnedRoot { canon_ws })
}

#[cfg(unix)]
fn verify_pinned_root_unchanged(pinned: &PinnedRoot) -> Result<(), WorkspaceError> {
    use std::os::unix::fs::MetadataExt;

    let fd_meta = pinned.root_file.metadata()?;
    if !fd_meta.file_type().is_dir() || (fd_meta.dev(), fd_meta.ino()) != pinned.dev_ino {
        return Err(WorkspaceError::PhysicalIdentityMismatch(0));
    }
    let path_meta = fs::symlink_metadata(&pinned.canon_ws)?;
    if path_meta.file_type().is_symlink()
        || !path_meta.file_type().is_dir()
        || (path_meta.dev(), path_meta.ino()) != pinned.dev_ino
    {
        return Err(WorkspaceError::PhysicalIdentityMismatch(0));
    }
    Ok(())
}

#[cfg(not(unix))]
fn verify_pinned_root_unchanged(pinned: &PinnedRoot) -> Result<(), WorkspaceError> {
    let path_meta = fs::symlink_metadata(&pinned.canon_ws)?;
    if path_meta.file_type().is_symlink() || !path_meta.file_type().is_dir() {
        return Err(WorkspaceError::PhysicalIdentityMismatch(0));
    }
    Ok(())
}

/// Discovers any local `filter.<name>.*` keys via NUL-delimited `git config --no-includes --local --list -z`
/// plus any `filter=<name>` references in root `.gitattributes`, returning `-c filter.<name>.*=`
/// override flags to neutralize arbitrary filter drivers on subsequent `status`/`diff` invocations.
fn discover_dynamic_filter_override_args(
    pinned: &PinnedRoot,
    deadline: Instant,
) -> Result<Vec<String>, WorkspaceError> {
    let mut names = BTreeSet::new();

    let cfg_out = run_bounded_readonly_git(
        &pinned.canon_ws,
        &[],
        &["config", "--no-includes", "--local", "--list", "-z"],
        MAX_CONFIG_LIST_BYTES,
        deadline,
    )?;
    if cfg_out.timed_out {
        return Err(WorkspaceError::GitFailed {
            cmd: "git config --no-includes --local --list -z".to_string(),
            stderr: "git config pre-scan timed out".to_string(),
        });
    }
    if cfg_out.success {
        collect_filter_names_from_nul_config(&cfg_out.stdout, &mut names);
    }

    if let Some(attrs) = read_safe_root_file_bounded(pinned, ".gitattributes", MAX_ATTR_SCAN_BYTES)
    {
        collect_filter_names_from_attributes(&attrs, &mut names);
    }

    Ok(build_filter_override_args(&names))
}

fn collect_filter_names_from_nul_config(raw: &[u8], out: &mut BTreeSet<String>) {
    for entry in raw.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        let key_bytes = match entry.iter().position(|&b| b == b'\n') {
            Some(pos) => &entry[..pos],
            None => entry,
        };
        let key = String::from_utf8_lossy(key_bytes);
        let key_trimmed = key.trim();
        let lower = key_trimmed.to_ascii_lowercase();
        if let Some(rest_lower) = lower.strip_prefix("filter.") {
            if let Some((driver_lower, _subkey)) = rest_lower.rsplit_once('.') {
                let driver_len = driver_lower.len();
                let orig_driver = &key_trimmed["filter.".len().."filter.".len() + driver_len];
                if is_safe_filter_driver_name(orig_driver) && !driver_lower.eq("lfs") {
                    out.insert(orig_driver.to_string());
                }
            }
        }
    }
}

fn collect_filter_names_from_attributes(attrs: &str, out: &mut BTreeSet<String>) {
    for line in attrs.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        for token in trimmed.split_whitespace().skip(1) {
            if let Some(driver) = token.strip_prefix("filter=") {
                if is_safe_filter_driver_name(driver) && !driver.eq_ignore_ascii_case("lfs") {
                    out.insert(driver.to_string());
                }
            }
        }
    }
}

fn is_safe_filter_driver_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('=')
        && !name.contains('\0')
        && !name.contains('\n')
        && !name.contains('\r')
}

fn build_filter_override_args(names: &BTreeSet<String>) -> Vec<String> {
    let mut args = Vec::with_capacity(names.len() * 8);
    for name in names {
        args.push("-c".to_string());
        args.push(format!("filter.{name}.smudge="));
        args.push("-c".to_string());
        args.push(format!("filter.{name}.clean="));
        args.push("-c".to_string());
        args.push(format!("filter.{name}.process="));
        args.push("-c".to_string());
        args.push(format!("filter.{name}.required=false"));
    }
    args
}

fn read_safe_root_file_bounded(
    pinned: &PinnedRoot,
    file_name: &str,
    max_bytes: u64,
) -> Option<String> {
    let components = [std::ffi::OsStr::new(file_name)];
    let file = open_regular_file_no_follow(pinned, &components)?;
    let meta = file.metadata().ok()?;
    if !meta.file_type().is_file() || meta.len() > max_bytes {
        return None;
    }
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(max_bytes as usize));
    file.take(max_bytes + 1).read_to_end(&mut bytes).ok()?;
    if (bytes.len() as u64) > max_bytes {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn run_bounded_readonly_git(
    repo_dir: &Path,
    extra_config_args: &[String],
    args: &[&str],
    max_stdout_bytes: usize,
    deadline: Instant,
) -> Result<BoundedGitOutput, WorkspaceError> {
    if Instant::now() >= deadline {
        return Ok(BoundedGitOutput {
            stdout: Vec::new(),
            stderr: Vec::new(),
            stdout_truncated: false,
            success: false,
            timed_out: true,
        });
    }

    let mut cmd = ade_proto::os::git();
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
        .current_dir(repo_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(parent) = repo_dir.parent() {
        cmd.env("GIT_CEILING_DIRECTORIES", parent);
    }

    cmd.args([
        "--no-optional-locks",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.sshCommand=/usr/bin/false",
        "-c",
        ade_proto::os::git_autocrlf(),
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
    cmd.args(extra_config_args);
    cmd.args(args);

    let mut child = cmd.spawn()?;
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();

    let hit_stdout_cap = Arc::new(AtomicBool::new(false));
    let hit_stdout_cap_reader = Arc::clone(&hit_stdout_cap);

    // F-08: Use channels with bounded `recv_timeout` rather than unbounded `.join()` so an
    // inherited pipe fd cannot hang the collector after the child is killed.
    let (stdout_tx, stdout_rx) = mpsc::channel();
    let (stderr_tx, stderr_rx) = mpsc::channel();

    thread::spawn(move || {
        let Some(mut pipe) = stdout_pipe.take() else {
            let _ = stdout_tx.send((Vec::new(), false));
            return;
        };
        let mut out = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => {
                    let _ = stdout_tx.send((out, false));
                    return;
                }
                Ok(n) => {
                    let remaining = max_stdout_bytes.saturating_sub(out.len());
                    if n <= remaining {
                        out.extend_from_slice(&chunk[..n]);
                    } else {
                        out.extend_from_slice(&chunk[..remaining]);
                        hit_stdout_cap_reader.store(true, Ordering::Release);
                        drop(pipe);
                        let _ = stdout_tx.send((out, true));
                        return;
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    let _ = stdout_tx.send((out, false));
                    return;
                }
            }
        }
    });

    thread::spawn(move || {
        let Some(mut pipe) = stderr_pipe.take() else {
            let _ = stderr_tx.send(Vec::new());
            return;
        };
        let mut out = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => {
                    let _ = stderr_tx.send(out);
                    return;
                }
                Ok(n) => {
                    let remaining = MAX_STDERR_BYTES.saturating_sub(out.len());
                    if remaining > 0 {
                        out.extend_from_slice(&chunk[..n.min(remaining)]);
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    let _ = stderr_tx.send(out);
                    return;
                }
            }
        }
    });

    let mut timed_out = false;
    let mut exit_success = false;
    let mut poll_sleep = Duration::from_millis(2);
    let max_poll_sleep = Duration::from_millis(15);

    loop {
        if hit_stdout_cap.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        match child.try_wait()? {
            Some(status) => {
                exit_success = status.success();
                break;
            }
            None => {
                let now = Instant::now();
                if now >= deadline {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                let rem = deadline.saturating_duration_since(now);
                thread::sleep(poll_sleep.min(rem));
                poll_sleep = (poll_sleep * 2).min(max_poll_sleep);
            }
        }
    }

    let drain_wait = if timed_out || hit_stdout_cap.load(Ordering::Acquire) {
        PIPE_DRAIN_TIMEOUT
    } else {
        deadline
            .saturating_duration_since(Instant::now())
            .clamp(PIPE_DRAIN_TIMEOUT, Duration::from_secs(1))
    };

    let (stdout, stdout_truncated) = stdout_rx
        .recv_timeout(drain_wait)
        .unwrap_or_else(|_| (Vec::new(), hit_stdout_cap.load(Ordering::Acquire)));
    let stderr = stderr_rx
        .recv_timeout(PIPE_DRAIN_TIMEOUT)
        .unwrap_or_default();

    Ok(BoundedGitOutput {
        stdout,
        stderr,
        stdout_truncated,
        success: exit_success,
        timed_out,
    })
}

/// Parses `git status --porcelain=v1 -z -uall` raw output without quoting ambiguity or
/// splitting on `" -> "`.
///
/// Format:
/// - Normal entry: `XY <path>\0`
/// - Rename/Copy (`R` or `C` in X or Y): `XY <new_path>\0<orig_path>\0`
fn parse_porcelain_v1_z(
    raw: &[u8],
    raw_truncated: bool,
    max_files: usize,
) -> (Vec<String>, Vec<String>, bool, bool) {
    let slice = if raw_truncated {
        match raw.iter().rposition(|&b| b == 0) {
            Some(last_nul) => &raw[..=last_nul],
            None => &[],
        }
    } else {
        raw
    };

    let mut files = Vec::new();
    let mut untracked = Vec::new();
    let mut had_any = false;
    let mut truncated = raw_truncated;

    let mut iter = slice.split(|&b| b == 0);
    while let Some(entry) = iter.next() {
        if entry.is_empty() {
            continue;
        }
        if entry.len() < 4 || entry[2] != b' ' {
            continue;
        }
        let x = entry[0];
        let y = entry[1];
        let path_bytes = &entry[3..];

        // In porcelain v1 -z, renames/copies emit the destination path first and the
        // original source path as the immediately following NUL-terminated token.
        if x == b'R' || x == b'C' || y == b'R' || y == b'C' {
            let _orig_path = iter.next();
        }

        if path_bytes.is_empty() {
            continue;
        }
        had_any = true;
        if files.len() >= max_files {
            truncated = true;
            continue;
        }

        let display_path = String::from_utf8_lossy(path_bytes).into_owned();
        if x == b'?' && y == b'?' {
            untracked.push(display_path.clone());
        }
        files.push(display_path);
    }

    (files, untracked, had_any, truncated)
}

fn format_untracked_diff_block(rel: &str, text: &str, prepend_newline: bool) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut block = String::new();
    if prepend_newline {
        block.push('\n');
    }
    block.push_str(&format!(
        "diff --git a/{rel} b/{rel}\nnew file mode 100644\n--- /dev/null\n+++ b/{rel}\n@@ -0,0 +1,{} @@\n",
        lines.len()
    ));
    for l in lines {
        block.push('+');
        block.push_str(l);
        block.push('\n');
    }
    block
}

fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_string(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    (input[..end].to_string(), true)
}

fn lossy_utf8_respecting_truncation(bytes: &[u8], was_truncated: bool) -> String {
    let usable = if was_truncated && !bytes.is_empty() {
        let tail_start = bytes.len().saturating_sub(3);
        let mut trim_len = bytes.len();
        for start in tail_start..bytes.len() {
            if let Err(err) = std::str::from_utf8(&bytes[start..]) {
                if err.error_len().is_none() && err.valid_up_to() == 0 {
                    trim_len = start;
                    break;
                }
            }
        }
        &bytes[..trim_len]
    } else {
        bytes
    };
    String::from_utf8_lossy(usable).into_owned()
}

/// Safely opens and reads an untracked regular UTF-8 text file relative to the pinned root:
/// - Refuses path traversal (`..`, absolute paths) and symlinks at ANY component (Unix `openat`
///   anchored directly to the `fstat`-verified `root_file` fd with `O_NOFOLLOW`).
/// - Opens with `O_NONBLOCK` on Unix so a raced FIFO cannot hang the reader.
/// - Verifies `fstat` metadata on the opened `File` handle (`is_file()` excludes FIFOs, sockets,
///   devices, directories; size `<= MAX_UNTRACKED_FILE_BYTES`).
/// - Caps reads with `Read::take(MAX_UNTRACKED_FILE_BYTES + 1)` and skips binary / non-UTF-8 files.
fn read_safe_untracked_text_file(pinned: &PinnedRoot, rel: &str) -> Option<String> {
    let rel_path = Path::new(rel);
    let mut components = Vec::new();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(seg) => components.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if components.is_empty() {
        return None;
    }

    let file = open_regular_file_no_follow(pinned, &components)?;
    let meta = file.metadata().ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_UNTRACKED_FILE_BYTES {
        return None;
    }

    let mut bytes = Vec::with_capacity((meta.len() as usize).min(MAX_UNTRACKED_FILE_BYTES as usize));
    file.take(MAX_UNTRACKED_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if (bytes.len() as u64) > MAX_UNTRACKED_FILE_BYTES {
        return None;
    }
    if bytes.contains(&0u8) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

#[cfg(unix)]
fn open_regular_file_no_follow(
    pinned: &PinnedRoot,
    components: &[&std::ffi::OsStr],
) -> Option<File> {
    use nix::fcntl::{openat, OFlag};
    use nix::sys::stat::Mode;

    let (last, parents) = components.split_last()?;
    if parents.is_empty() {
        let file_fd = openat(
            &pinned.root_file,
            *last,
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .ok()?;
        return Some(File::from(file_fd));
    }

    let mut iter = parents.iter();
    let first_parent = *iter.next()?;
    let mut dir_fd = openat(
        &pinned.root_file,
        first_parent,
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .ok()?;

    for parent in iter {
        let next_fd = openat(
            &dir_fd,
            *parent,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .ok()?;
        dir_fd = next_fd;
    }

    let file_fd = openat(
        &dir_fd,
        *last,
        OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .ok()?;

    Some(File::from(file_fd))
}

#[cfg(not(unix))]
fn open_regular_file_no_follow(
    pinned: &PinnedRoot,
    components: &[&std::ffi::OsStr],
) -> Option<File> {
    let mut cur = pinned.canon_ws.clone();
    let (last, parents) = components.split_last()?;
    for parent in parents {
        cur.push(parent);
        let meta = fs::symlink_metadata(&cur).ok()?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return None;
        }
    }
    cur.push(last);
    let meta = fs::symlink_metadata(&cur).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return None;
    }
    let canon_file = ade_proto::os::canonicalize(&cur).ok()?;
    if !canon_file.starts_with(&pinned.canon_ws) {
        return None;
    }
    File::open(&canon_file).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_filter_override_parses_nul_config_and_attributes() {
        let nul_cfg = b"core.bare\nfalse\0filter.my-evil.clean\necho line1\nline2\0filter.dot.name.smudge\ncat\0filter.lfs.clean\ngit-lfs\0";
        let mut names = BTreeSet::new();
        collect_filter_names_from_nul_config(nul_cfg, &mut names);
        collect_filter_names_from_attributes(
            "# comment\n*.txt filter=attr-driver diff=foo\n*.bin filter=lfs\n",
            &mut names,
        );
        assert!(names.contains("my-evil"));
        assert!(names.contains("dot.name"));
        assert!(names.contains("attr-driver"));
        assert!(!names.contains("lfs"));

        let args = build_filter_override_args(&names);
        assert!(args.contains(&"filter.my-evil.clean=".to_string()));
        assert!(args.contains(&"filter.my-evil.smudge=".to_string()));
        assert!(args.contains(&"filter.my-evil.process=".to_string()));
        assert!(args.contains(&"filter.my-evil.required=false".to_string()));
        assert!(args.contains(&"filter.dot.name.smudge=".to_string()));
        assert!(args.contains(&"filter.attr-driver.clean=".to_string()));
    }
}
