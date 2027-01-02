#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::BTreeSet;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ade_kernel::multi_repo::{build_pool_router, serve_team_bridge, RepoPool};
use ade_kernel::scheduler::spawn_scheduler_loop;
use ade_kernel::server::generate_session_token;
use ade_kernel::settings::{
    default_settings_path, ensure_settings_config_dir, load_settings, settings_path_overlaps_repo,
};
use ade_kernel::{check_git_repo_readiness, ensure_git_repo_ready, RepoReadiness};
use ade_workspace::WorkspaceLayout;
use serde::Serialize;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::webview::{PermissionKind, PermissionResponse};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};
use tauri_plugin_dialog::DialogExt;
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Mutex};

const MAX_RECENT_REPOS: usize = 10;
const MAX_RECENT_REPOS_BYTES: usize = 64 * 1024;
const KERNEL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(6);
const TOTAL_EXIT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(7);
static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

struct EmbeddedDaemonHandle {
    pool: RepoPool,
    shutdown_tx: Option<oneshot::Sender<()>>,
    server_task: tokio::task::JoinHandle<()>,
    scheduler_task: tokio::task::JoinHandle<()>,
    base_url: String,
    token: String,
}

impl EmbeddedDaemonHandle {
    async fn to_active_backend(&self) -> ActiveBackend {
        let repo_path = self.pool.active_repo_path().await;
        let is_workbench = is_global_workbench_repo(Path::new(&repo_path));
        ActiveBackend {
            base_url: self.base_url.clone(),
            token: self.token.clone(),
            repo_path,
            is_workbench,
        }
    }

    async fn shutdown(mut self, total_budget: Duration) {
        let deadline = Instant::now() + total_budget;

        // Stop the resident cron scheduler first so no new jobs fire during shutdown.
        self.scheduler_task.abort();
        let _ = self.scheduler_task.await;

        // F-01: Stop admitting new kernel ops across all mounted repos and drain/cancel all
        // live coder, reviewer, verification, and merge tasks before closing the HTTP server.
        let kernel_budget = total_budget.min(KERNEL_SHUTDOWN_TIMEOUT);
        self.pool.shutdown_all(kernel_budget).await;

        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }

        let http_budget = deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(250));
        if tokio::time::timeout(http_budget, &mut self.server_task)
            .await
            .is_err()
        {
            self.server_task.abort();
            let _ = self.server_task.await;
        }
    }

    fn force_abort_nonblocking(mut self) {
        self.pool.force_abort_nonblocking();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.scheduler_task.abort();
        self.server_task.abort();
    }
}

struct DesktopState {
    server: Arc<Mutex<Option<EmbeddedDaemonHandle>>>,
    /// Serializes initial daemon boot separately from `server` so `RunEvent::ExitRequested`
    /// can always acquire `server` immediately without blocking behind slow repo init (F-04).
    boot_lock: Arc<Mutex<()>>,
    recent_lock: Arc<std::sync::Mutex<()>>,
    is_exiting: Arc<AtomicBool>,
}

#[derive(Clone, Debug, Serialize)]
struct ActiveBackend {
    base_url: String,
    token: String,
    repo_path: String,
    is_workbench: bool,
}

#[derive(Clone, Debug, Serialize)]
struct ActiveBackendResponse {
    active: Option<ActiveBackend>,
    /// Why nothing is active: `git_missing`, or the message of the error.
    problem: Option<String>,
    recent_repos: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
struct OpenRepoResponse {
    base_url: String,
    token: String,
    repo_path: String,
    recent_repos: Vec<String>,
}

fn recent_repos_path() -> PathBuf {
    default_settings_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("recent-repos.json")
}

fn global_workbench_repo_path() -> PathBuf {
    let settings_path = default_settings_path();
    let cfg_dir = settings_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    if is_dedicated_config_dir(&cfg_dir) {
        if let Some(base) = cfg_dir.parent() {
            return base.join("workbench");
        }
    }
    cfg_dir.join("tomo-workbench")
}

fn is_workbench_path_matching(candidate: &Path, workbench: &Path) -> bool {
    let a = ade_proto::os::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf());
    let b = ade_proto::os::canonicalize(workbench).unwrap_or_else(|_| workbench.to_path_buf());
    a == b
}

fn is_global_workbench_repo(path: &Path) -> bool {
    is_workbench_path_matching(path, &global_workbench_repo_path())
}

fn ensure_global_workbench_repo() -> Result<PathBuf, String> {
    let dir = global_workbench_repo_path();
    if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            format!(
                "failed to create Tomo home directory '{}': {e}",
                parent.display()
            )
        })?;
        reject_symlinked_dedicated_base(parent)?;
    }
    if let Ok(meta) = fs::symlink_metadata(&dir) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to use symlinked global workbench directory '{}'",
                dir.display()
            ));
        }
        if !meta.is_dir() {
            return Err(format!(
                "global workbench path '{}' is not a directory",
                dir.display()
            ));
        }
    } else {
        fs::create_dir_all(&dir).map_err(|e| {
            format!(
                "failed to create global workbench directory '{}': {e}",
                dir.display()
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
    }
    if !matches!(check_git_repo_readiness(&dir), Ok(RepoReadiness::Ready)) {
        ensure_git_repo_ready(&dir, true)
            .map_err(|e| format!("failed to initialize global workbench repo: {e}"))?;
    }
    ade_proto::os::canonicalize(&dir)
        .map_err(|e| format!("failed to canonicalize global workbench '{}': {e}", dir.display()))
}

fn normalize_repo_key(raw: &str) -> String {
    ade_proto::os::canonicalize(raw)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| raw.to_string())
}

fn is_dedicated_config_dir(dir: &Path) -> bool {
    matches!(
        dir.file_name().and_then(|n| n.to_str()),
        Some("config" | "tomo-config")
    )
}

fn reject_symlinked_dedicated_base(parent: &Path) -> Result<(), String> {
    if is_dedicated_config_dir(parent) {
        if let Some(base) = parent.parent() {
            if base.file_name().and_then(|n| n.to_str()) == Some(".tomo") {
                if let Ok(meta) = fs::symlink_metadata(base) {
                    if meta.file_type().is_symlink() {
                        return Err(format!(
                            "refusing to use symlinked Tomo home directory '{}'",
                            base.display()
                        ));
                    }
                    if !meta.is_dir() {
                        return Err(format!(
                            "Tomo home path '{}' is not a directory",
                            base.display()
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn open_verified_dir_fd(parent: &Path) -> Result<std::os::fd::OwnedFd, String> {
    use nix::fcntl::{open, openat, OFlag};
    use nix::sys::stat::{fstat, Mode, SFlag};

    // F-02: Never canonicalize `parent` before opening with O_NOFOLLOW.
    // When `parent` is a dedicated `config` dir under `.tomo`, open `.tomo` first with
    // `O_NOFOLLOW | O_DIRECTORY` and traverse into `config` via `openat(..., O_NOFOLLOW)`
    // so neither `.tomo` nor `config` can be redirected via symlinks or TOCTOU swaps.
    let dir_fd = if is_dedicated_config_dir(parent) {
        if let (Some(base), Some(leaf)) = (parent.parent(), parent.file_name()) {
            if base.file_name().and_then(|n| n.to_str()) == Some(".tomo") {
                let base_fd = open(
                    base,
                    OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|e| {
                    format!(
                        "refusing symlinked or invalid Tomo home directory '{}': {e}",
                        base.display()
                    )
                })?;
                let base_stat = fstat(&base_fd).map_err(|e| {
                    format!("failed to fstat Tomo home directory '{}': {e}", base.display())
                })?;
                if !SFlag::from_bits_truncate(base_stat.st_mode).contains(SFlag::S_IFDIR) {
                    return Err(format!(
                        "Tomo home path '{}' is not a directory",
                        base.display()
                    ));
                }
                openat(
                    &base_fd,
                    leaf,
                    OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|e| {
                    format!(
                        "refusing symlinked or invalid config directory '{}': {e}",
                        parent.display()
                    )
                })?
            } else {
                open(
                    parent,
                    OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|e| {
                    format!(
                        "refusing symlinked or invalid config directory '{}': {e}",
                        parent.display()
                    )
                })?
            }
        } else {
            open(
                parent,
                OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(|e| {
                format!(
                    "refusing symlinked or invalid config directory '{}': {e}",
                    parent.display()
                )
            })?
        }
    } else {
        open(
            parent,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| {
            format!(
                "refusing symlinked or invalid config directory '{}': {e}",
                parent.display()
            )
        })?
    };

    let fd_stat = fstat(&dir_fd).map_err(|e| {
        format!(
            "failed to fstat verified config directory '{}': {e}",
            parent.display()
        )
    })?;
    if !SFlag::from_bits_truncate(fd_stat.st_mode).contains(SFlag::S_IFDIR) {
        return Err(format!(
            "config path '{}' is not a directory",
            parent.display()
        ));
    }

    Ok(dir_fd)
}

#[cfg(unix)]
struct OwnedTempFileGuard<'a> {
    dir_fd: &'a std::os::fd::OwnedFd,
    name: String,
    armed: bool,
}

#[cfg(unix)]
impl<'a> OwnedTempFileGuard<'a> {
    fn new(dir_fd: &'a std::os::fd::OwnedFd, name: String) -> Self {
        Self {
            dir_fd,
            name,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

#[cfg(unix)]
impl Drop for OwnedTempFileGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = nix::unistd::unlinkat(
                self.dir_fd,
                self.name.as_str(),
                nix::unistd::UnlinkatFlags::NoRemoveDir,
            );
        }
    }
}

fn filter_valid_recent_entries_excluding(
    entries: Vec<String>,
    excluded_workbench: &Path,
) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut cleaned = Vec::new();
    for entry in entries {
        // F-11: Preserve valid leading/trailing spaces in directory names.
        if entry.is_empty() {
            continue;
        }
        let p = Path::new(&entry);
        if !p.is_dir() {
            continue;
        }
        let canonical = normalize_repo_key(&entry);
        if is_workbench_path_matching(Path::new(&canonical), excluded_workbench) {
            continue;
        }
        if seen.insert(canonical.clone()) {
            cleaned.push(canonical);
            if cleaned.len() >= MAX_RECENT_REPOS {
                break;
            }
        }
    }
    cleaned
}

fn filter_valid_recent_entries(entries: Vec<String>) -> Vec<String> {
    filter_valid_recent_entries_excluding(entries, &global_workbench_repo_path())
}

fn load_recent_repos_from_path(path: &Path) -> Result<Vec<String>, String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("invalid recent-repos path '{}'", path.display()))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("invalid recent-repos filename '{}'", path.display()))?;

    reject_symlinked_dedicated_base(parent)?;
    match fs::symlink_metadata(parent) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "refusing to read from symlinked config directory '{}'",
                    parent.display()
                ));
            }
            if !meta.is_dir() {
                return Err(format!(
                    "config path '{}' is not a directory",
                    parent.display()
                ));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(format!(
                "failed to inspect config directory '{}': {e}",
                parent.display()
            ));
        }
    }

    #[cfg(unix)]
    let file = {
        use nix::errno::Errno;
        use nix::fcntl::{openat, OFlag};
        use nix::sys::stat::Mode;

        let dir_fd = open_verified_dir_fd(parent)?;
        match openat(
            &dir_fd,
            file_name,
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => File::from(fd),
            Err(Errno::ENOENT) => return Ok(Vec::new()),
            Err(Errno::ELOOP) => {
                return Err(format!(
                    "refusing to read symlinked recent-repos file '{}'",
                    path.display()
                ));
            }
            Err(e) => {
                return Err(format!(
                    "failed to open recent-repos file '{}': {e}",
                    path.display()
                ));
            }
        }
    };

    #[cfg(not(unix))]
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(format!(
                "failed to open recent-repos file '{}': {e}",
                path.display()
            ));
        }
    };

    let meta = file.metadata().map_err(|e| {
        format!(
            "failed to stat recent-repos file '{}': {e}",
            path.display()
        )
    })?;
    if !meta.is_file() {
        return Err(format!(
            "refusing to read non-regular recent-repos file '{}'",
            path.display()
        ));
    }
    if meta.len() > MAX_RECENT_REPOS_BYTES as u64 {
        return Err(format!(
            "recent-repos file '{}' exceeds maximum allowed size ({MAX_RECENT_REPOS_BYTES} bytes)",
            path.display()
        ));
    }

    let mut buf = Vec::new();
    file.take((MAX_RECENT_REPOS_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read recent-repos file '{}': {e}", path.display()))?;
    if buf.len() > MAX_RECENT_REPOS_BYTES {
        return Err(format!(
            "recent-repos file '{}' exceeds maximum allowed size ({MAX_RECENT_REPOS_BYTES} bytes)",
            path.display()
        ));
    }

    let entries: Vec<String> = serde_json::from_slice(&buf).map_err(|e| {
        format!(
            "failed to parse recent-repos file '{}': {e}",
            path.display()
        )
    })?;
    Ok(filter_valid_recent_entries(entries))
}

fn save_recent_repos_to_path(
    path: &Path,
    repos: &[String],
    active_repo: Option<&Path>,
) -> Result<(), String> {
    // F-12: Never write private desktop state inside any target repository.
    if let Some(repo) = active_repo {
        if settings_path_overlaps_repo(path, repo) {
            return Err(format!(
                "recent-repos path '{}' overlaps target repository '{}'; refusing write",
                path.display(),
                repo.display()
            ));
        }
    }
    for entry in repos {
        let repo_path = Path::new(entry);
        if settings_path_overlaps_repo(path, repo_path) {
            return Err(format!(
                "recent-repos path '{}' overlaps repository '{}'; refusing write",
                path.display(),
                repo_path.display()
            ));
        }
    }

    let parent = path
        .parent()
        .ok_or_else(|| format!("invalid recent-repos path '{}'", path.display()))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("invalid recent-repos filename '{}'", path.display()))?;

    let canon_dir = ensure_settings_config_dir(path)?;

    let payload = serde_json::to_vec_pretty(repos)
        .map_err(|e| format!("failed to serialize recent repos: {e}"))?;
    if payload.len() > MAX_RECENT_REPOS_BYTES {
        return Err(format!(
            "serialized recent-repos payload exceeds {MAX_RECENT_REPOS_BYTES} bytes"
        ));
    }

    #[cfg(unix)]
    {
        use nix::errno::Errno;
        use nix::fcntl::{openat, renameat, AtFlags, OFlag};
        use nix::sys::stat::{fchmod, fstat, fstatat, Mode, SFlag};
        use nix::unistd::fsync;
        use std::os::unix::fs::MetadataExt;

        // Open directly via `parent` with O_NOFOLLOW (never via canonicalized path), then verify
        // `(dev, ino)` identity against `ensure_settings_config_dir`'s returned path. All
        // subsequent operations use ONLY `dir_fd` with zero path re-resolution.
        let dir_fd = open_verified_dir_fd(parent)?;
        let fd_stat = fstat(&dir_fd).map_err(|e| {
            format!(
                "failed to fstat verified config directory '{}': {e}",
                parent.display()
            )
        })?;
        let canon_meta = fs::symlink_metadata(&canon_dir).map_err(|e| {
            format!(
                "failed to stat ensured config directory '{}': {e}",
                canon_dir.display()
            )
        })?;
        if canon_meta.file_type().is_symlink()
            || fd_stat.st_dev as u64 != canon_meta.dev()
            || fd_stat.st_ino as u64 != canon_meta.ino()
        {
            return Err(format!(
                "config directory identity changed during verification for '{}'",
                parent.display()
            ));
        }

        if is_dedicated_config_dir(parent) {
            fchmod(&dir_fd, Mode::from_bits_truncate(0o700)).map_err(|e| {
                format!(
                    "failed to chmod verified config directory '{}': {e}",
                    parent.display()
                )
            })?;
        }

        // Refuse to overwrite an existing symlink or non-regular file via relative fstatat.
        match fstatat(&dir_fd, file_name, AtFlags::AT_SYMLINK_NOFOLLOW) {
            Ok(st) => {
                let kind = SFlag::from_bits_truncate(st.st_mode);
                if kind.contains(SFlag::S_IFLNK) || !kind.contains(SFlag::S_IFREG) {
                    return Err(format!(
                        "refusing to overwrite symlinked or non-regular recent-repos file '{}'",
                        path.display()
                    ));
                }
            }
            Err(Errno::ENOENT) => {}
            Err(e) => {
                return Err(format!(
                    "failed to inspect existing recent-repos file '{}': {e}",
                    path.display()
                ));
            }
        }

        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(".recent-repos.json.tmp.{}.{seq}", std::process::id());

        // F-07: Only guard/unlink the temp file AFTER O_CREAT | O_EXCL succeeds so we never
        // unlink a pre-existing unowned file.
        let tmp_fd = openat(
            &dir_fd,
            tmp_name.as_str(),
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::from_bits_truncate(0o600),
        )
        .map_err(|e| format!("failed to create temp recent-repos file '{tmp_name}': {e}"))?;
        let mut tmp_guard = OwnedTempFileGuard::new(&dir_fd, tmp_name.clone());

        fchmod(&tmp_fd, Mode::from_bits_truncate(0o600)).map_err(|e| {
            format!("failed to set 0600 permissions on temp recent-repos file '{tmp_name}': {e}")
        })?;

        let mut tmp_file = File::from(tmp_fd);
        tmp_file
            .write_all(&payload)
            .map_err(|e| format!("failed to write temp recent-repos file: {e}"))?;
        tmp_file
            .sync_all()
            .map_err(|e| format!("failed to sync temp recent-repos file: {e}"))?;
        drop(tmp_file);

        // Atomic dirfd-relative rename — no post-rename path-based chmod!
        renameat(&dir_fd, tmp_name.as_str(), &dir_fd, file_name).map_err(|e| {
            format!(
                "failed to atomically replace recent-repos file '{}': {e}",
                path.display()
            )
        })?;
        tmp_guard.disarm();

        fsync(&dir_fd).map_err(|e| {
            format!(
                "failed to fsync config directory '{}': {e}",
                canon_dir.display()
            )
        })?;
    }

    #[cfg(not(unix))]
    {
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = canon_dir.join(format!(
            ".recent-repos.json.tmp.{}.{seq}",
            std::process::id()
        ));
        let mut tmp_file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)
            .map_err(|e| format!("failed to create temp recent-repos file: {e}"))?;
        let write_res = tmp_file
            .write_all(&payload)
            .and_then(|()| tmp_file.sync_all());
        drop(tmp_file);
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("failed to write temp recent-repos file: {e}"));
        }
        if let Err(e) = fs::rename(&tmp_path, canon_dir.join(file_name)) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("failed to replace recent-repos file: {e}"));
        }
    }

    Ok(())
}

fn load_recent_repos(lock: &std::sync::Mutex<()>) -> Result<Vec<String>, String> {
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    load_recent_repos_from_path(&recent_repos_path())
}

fn record_recent_repo(lock: &std::sync::Mutex<()>, repo_path: &str) -> Result<Vec<String>, String> {
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let path = recent_repos_path();
    let target = normalize_repo_key(repo_path);
    // F-07: Propagate read/parse errors instead of clobbering existing data with an empty list.
    let mut repos = load_recent_repos_from_path(&path)?;
    repos.retain(|existing| normalize_repo_key(existing) != target);
    repos.insert(0, target.clone());
    repos.truncate(MAX_RECENT_REPOS);
    save_recent_repos_to_path(&path, &repos, Some(Path::new(&target)))?;
    Ok(repos)
}

fn remove_recent_repo_entry_at(
    recent_path: &Path,
    repo_path: &str,
    active_repo: Option<&Path>,
) -> Result<Vec<String>, String> {
    // F-12: Enforce repo-overlap guard on delete as well as save (against both active repo
    // and the removed repo path).
    if let Some(active) = active_repo {
        if settings_path_overlaps_repo(recent_path, active) {
            return Err(format!(
                "recent-repos path '{}' overlaps active repository '{}'; refusing write",
                recent_path.display(),
                active.display()
            ));
        }
    }
    if !repo_path.is_empty() && settings_path_overlaps_repo(recent_path, Path::new(repo_path)) {
        return Err(format!(
            "recent-repos path '{}' overlaps repository '{}'; refusing write",
            recent_path.display(),
            repo_path
        ));
    }

    let target = normalize_repo_key(repo_path);
    let mut repos = load_recent_repos_from_path(recent_path)?;
    repos.retain(|existing| existing != repo_path && normalize_repo_key(existing) != target);
    save_recent_repos_to_path(recent_path, &repos, active_repo)?;
    Ok(repos)
}

fn remove_recent_repo_entry(
    lock: &std::sync::Mutex<()>,
    repo_path: &str,
    active_repo: Option<&Path>,
) -> Result<Vec<String>, String> {
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let path = recent_repos_path();
    remove_recent_repo_entry_at(&path, repo_path, active_repo)
}

async fn validate_repo_for_open(repo: PathBuf, auto_init: bool) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        // F-05: Classify Git readiness using typed RepoReadiness so real probe errors
        // (missing dir, missing git, permission error, corrupt .git) are never mislabelled
        // as NEEDS_GIT_INIT.
        match check_git_repo_readiness(&repo)? {
            RepoReadiness::Ready => Ok(()),
            RepoReadiness::MissingRepository | RepoReadiness::UnbornHead => {
                if !auto_init {
                    let msg = format!(
                        "Directory '{}' is not an initialized Git repository with at least one commit.",
                        repo.display()
                    );
                    Err(format!("NEEDS_GIT_INIT:{msg}"))
                } else {
                    ensure_git_repo_ready(&repo, true)
                }
            }
        }
    })
    .await
    .map_err(|e| format!("repository validation task failed: {e}"))?
}

async fn spawn_embedded_daemon(repo: PathBuf) -> Result<EmbeddedDaemonHandle, String> {
    let (settings, settings_path, editor_bin, canonical_repo) =
        tokio::task::spawn_blocking(move || {
            let layout = WorkspaceLayout::resolve(&repo, None, None, None)
                .map_err(|e| format!("failed to resolve ~/.tomo workspace layout: {e}"))?;

            let mut settings_path = default_settings_path();
            if settings_path_overlaps_repo(&settings_path, &layout.canonical_repo) {
                settings_path = layout.state_dir.join("config").join("settings.json");
            }
            ensure_settings_config_dir(&settings_path)
                .map_err(|e| format!("failed to prepare config directory: {e}"))?;

            let settings = load_settings(&settings_path);
            let editor_bin = if !settings.editor.trim().is_empty() {
                settings.editor.clone()
            } else {
                "code".to_string()
            };

            Ok::<_, String>((settings, settings_path, editor_bin, layout.canonical_repo))
        })
        .await
        .map_err(|e| format!("daemon initialization task failed: {e}"))??;

    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("failed to bind loopback server on 127.0.0.1:0: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("failed to inspect bound loopback port: {e}"))?
        .port();
    let token = generate_session_token();

    let pool = RepoPool::new(
        token.clone(),
        port,
        editor_bin,
        "local-human".to_string(),
        settings,
        settings_path,
    )
    .with_tauri_origin();

    pool.open_or_mount(canonical_repo, false, true)
        .await
        .map_err(|(_, msg)| msg)?;

    ade_kernel::builtin_skills::materialize_builtin_skills_or_warn();
    let scheduler_task = spawn_scheduler_loop(pool.clone());
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    if let Err(e) = serve_team_bridge(pool.clone()).await {
        tracing::error!(error = %e, "team tools are not available to sandboxed turns");
    }
    let router = build_pool_router(pool.clone());
    let server_task = tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
        {
            tracing::error!("embedded ade-kernel resident daemon exited with error: {e}");
        }
    });

    Ok(EmbeddedDaemonHandle {
        pool,
        shutdown_tx: Some(shutdown_tx),
        server_task,
        scheduler_task,
        base_url: format!("http://127.0.0.1:{port}"),
        token,
    })
}

fn best_effort_record_recent_repo(lock: &std::sync::Mutex<()>, repo_path: &str) -> Vec<String> {
    match record_recent_repo(lock, repo_path) {
        Ok(repos) => repos,
        Err(err) => {
            tracing::warn!("failed to persist recent-repos.json for '{repo_path}': {err}");
            match load_recent_repos(lock) {
                Ok(mut existing) => {
                    let target = normalize_repo_key(repo_path);
                    existing.retain(|p| normalize_repo_key(p) != target);
                    existing.insert(0, target);
                    existing.truncate(MAX_RECENT_REPOS);
                    existing
                }
                Err(_) => vec![normalize_repo_key(repo_path)],
            }
        }
    }
}

async fn ensure_daemon_booted_handles(
    server_state: &Arc<Mutex<Option<EmbeddedDaemonHandle>>>,
    boot_lock: &Arc<Mutex<()>>,
    recent_lock: &Arc<std::sync::Mutex<()>>,
    is_exiting: &Arc<AtomicBool>,
) -> Result<ActiveBackend, String> {
    {
        let guard = server_state.lock().await;
        if let Some(daemon) = guard.as_ref() {
            return Ok(daemon.to_active_backend().await);
        }
    }

    let _boot_guard = boot_lock.lock().await;
    if is_exiting.load(Ordering::SeqCst) {
        return Err("Tomo is shutting down".to_string());
    }
    {
        let guard = server_state.lock().await;
        if let Some(daemon) = guard.as_ref() {
            return Ok(daemon.to_active_backend().await);
        }
    }

    let recent = match load_recent_repos(recent_lock) {
        Ok(r) => r,
        Err(err) => {
            tracing::warn!("falling back to global workbench; failed to read recent repos: {err}");
            Vec::new()
        }
    };
    let mut ready_repos = Vec::new();
    for entry in recent {
        let p = PathBuf::from(&entry);
        let ready = tokio::task::spawn_blocking({
            let p = p.clone();
            move || matches!(check_git_repo_readiness(&p), Ok(RepoReadiness::Ready))
        })
        .await
        .unwrap_or(false);
        if ready {
            ready_repos.push(p);
        }
    }

    let (boot_repo, extra_repos) = if let Some(first) = ready_repos.first().cloned() {
        (first, ready_repos.into_iter().skip(1).collect::<Vec<_>>())
    } else {
        let wb = tokio::task::spawn_blocking(ensure_global_workbench_repo)
            .await
            .map_err(|e| format!("global workbench init task failed: {e}"))??;
        (wb, Vec::new())
    };

    let new_handle = spawn_embedded_daemon(boot_repo).await?;
    let (active, pool_for_premount) = {
        let mut guard = server_state.lock().await;
        if is_exiting.load(Ordering::SeqCst) || guard.is_some() {
            let existing = match guard.as_ref() {
                Some(d) => Some(d.to_active_backend().await),
                None => None,
            };
            drop(guard);
            new_handle.shutdown(KERNEL_SHUTDOWN_TIMEOUT).await;
            if let Some(active) = existing {
                return Ok(active);
            }
            return Err("Tomo is shutting down".to_string());
        }
        let active = new_handle.to_active_backend().await;
        let pool_clone = new_handle.pool.clone();
        *guard = Some(new_handle);
        (active, pool_clone)
    };

    if !extra_repos.is_empty() {
        let is_exiting = is_exiting.clone();
        tauri::async_runtime::spawn(async move {
            for repo in extra_repos {
                if is_exiting.load(Ordering::SeqCst) {
                    break;
                }
                if let Err((_, msg)) = pool_for_premount.open_or_mount(repo.clone(), false, false).await {
                    tracing::warn!("background pre-mount skipped for '{}': {msg}", repo.display());
                }
            }
        });
    }

    Ok(active)
}

#[tauri::command]
async fn get_active_backend(
    state: State<'_, DesktopState>,
) -> Result<ActiveBackendResponse, String> {
    let mut problem = None;
    let active = match ensure_daemon_booted_handles(
        &state.server,
        &state.boot_lock,
        &state.recent_lock,
        &state.is_exiting,
    )
    .await
    {
        Ok(b) => Some(b),
        Err(err) => {
            tracing::warn!("failed to boot global workbench daemon: {err}");
            let git = tokio::task::spawn_blocking(|| ade_proto::os::git().arg("--version").output()).await;
            let missing = !matches!(git, Ok(Ok(out)) if out.status.success());
            problem = Some(if missing { "git_missing".to_string() } else { err });
            None
        }
    };
    let recent_repos = match load_recent_repos(&state.recent_lock) {
        Ok(repos) => repos,
        Err(err) => {
            tracing::warn!("failed to read recent-repos.json: {err}");
            Vec::new()
        }
    };
    Ok(ActiveBackendResponse {
        active,
        problem,
        recent_repos,
    })
}

#[tauri::command]
async fn open_repository(
    path: String,
    auto_init: bool,
    state: State<'_, DesktopState>,
) -> Result<OpenRepoResponse, String> {
    // F-11: Preserve valid leading/trailing spaces in directory names; only reject empty input.
    if path.is_empty() {
        return Err("Repository path cannot be empty".to_string());
    }
    if state.is_exiting.load(Ordering::SeqCst) {
        return Err("Tomo is shutting down".to_string());
    }
    let repo = PathBuf::from(&path);

    // F-04: Run slow Git validation and canonicalization BEFORE acquiring `state.server` so
    // app exit shutdown never stalls behind slow repository initialization.
    validate_repo_for_open(repo.clone(), auto_init).await?;

    let canonical_target = tokio::task::spawn_blocking({
        let repo = repo.clone();
        move || ade_proto::os::canonicalize(&repo)
    })
    .await
    .map_err(|e| format!("failed to canonicalize repository path: {e}"))?
    .map_err(|e| format!("failed to canonicalize repository '{}': {e}", repo.display()))?;

    if state.is_exiting.load(Ordering::SeqCst) {
        return Err("Tomo is shutting down".to_string());
    }

    // Fast path: if daemon is already booted, clone its RepoPool and release `state.server`
    // before calling `open_or_mount` (which does blocking init without blocking exit).
    let existing = {
        let guard = state.server.lock().await;
        guard
            .as_ref()
            .map(|d| (d.pool.clone(), d.base_url.clone(), d.token.clone()))
    };
    if let Some((pool, base_url, token)) = existing {
        let opened = pool
            .open_or_mount(canonical_target, auto_init, true)
            .await
            .map_err(|(_, msg)| msg)?;
        let repo_path = opened.repo_path;
        let recent_repos = best_effort_record_recent_repo(&state.recent_lock, &repo_path);
        return Ok(OpenRepoResponse {
            base_url,
            token,
            repo_path,
            recent_repos,
        });
    }

    // Serialize first-boot with `boot_lock` (NOT `state.server`) so exit can always inspect `server`.
    let _boot_guard = state.boot_lock.lock().await;
    if state.is_exiting.load(Ordering::SeqCst) {
        return Err("Tomo is shutting down".to_string());
    }
    let existing_after_boot_lock = {
        let guard = state.server.lock().await;
        guard
            .as_ref()
            .map(|d| (d.pool.clone(), d.base_url.clone(), d.token.clone()))
    };
    if let Some((pool, base_url, token)) = existing_after_boot_lock {
        let opened = pool
            .open_or_mount(canonical_target, auto_init, true)
            .await
            .map_err(|(_, msg)| msg)?;
        let repo_path = opened.repo_path;
        let recent_repos = best_effort_record_recent_repo(&state.recent_lock, &repo_path);
        return Ok(OpenRepoResponse {
            base_url,
            token,
            repo_path,
            recent_repos,
        });
    }

    // First repository opens the resident daemon (ONE TcpListener + ONE RepoPool + ONE scheduler).
    let new_handle = spawn_embedded_daemon(canonical_target).await?;

    let (base_url, token, repo_path) = {
        let mut guard = state.server.lock().await;
        if state.is_exiting.load(Ordering::SeqCst) {
            drop(guard);
            new_handle.shutdown(KERNEL_SHUTDOWN_TIMEOUT).await;
            return Err("Tomo is shutting down".to_string());
        }
        let base_url = new_handle.base_url.clone();
        let token = new_handle.token.clone();
        let repo_path = new_handle.pool.active_repo_path().await;
        *guard = Some(new_handle);
        (base_url, token, repo_path)
    };

    // F-03: Do not return Err after committing the new backend; warn and preserve frontend sync.
    let recent_repos = best_effort_record_recent_repo(&state.recent_lock, &repo_path);
    Ok(OpenRepoResponse {
        base_url,
        token,
        repo_path,
        recent_repos,
    })
}

#[tauri::command]
async fn pick_repository_folder(window: tauri::WebviewWindow) -> Result<Option<String>, String> {
    let (tx, rx) = oneshot::channel();
    let dialog = window.dialog().file().set_title("Open Repository");
    #[cfg(windows)]
    let dialog = dialog.set_parent(&window);
    dialog
        .pick_folder(move |folder| {
            let selected = folder
                .and_then(|fp| fp.into_path().ok())
                .map(|p| p.to_string_lossy().to_string());
            let _ = tx.send(selected);
        });

    rx.await
        .map_err(|_| "folder picker closed unexpectedly".to_string())
}

#[tauri::command]
async fn remove_recent_repo(
    path: String,
    state: State<'_, DesktopState>,
) -> Result<Vec<String>, String> {
    let active_repo = {
        let guard = state.server.lock().await;
        match guard.as_ref() {
            Some(daemon) => {
                let active = daemon.pool.active_repo_path().await;
                if active.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(active))
                }
            }
            None => None,
        }
    };
    remove_recent_repo_entry(&state.recent_lock, &path, active_repo.as_deref())
}

#[cfg_attr(windows, allow(dead_code))]
fn build_native_menu<R: tauri::Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let settings_item =
        MenuItem::with_id(app, "menu:settings", "Settings…", true, Some("CmdOrCtrl+,"))?;
    let app_submenu = Submenu::with_items(
        app,
        "Tomo",
        true,
        &[
            &PredefinedMenuItem::about(app, Some("About Tomo"), None)?,
            &settings_item,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::services(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::hide(app, None)?,
            &PredefinedMenuItem::hide_others(app, None)?,
            &PredefinedMenuItem::show_all(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::quit(app, None)?,
        ],
    )?;

    let new_thread_item =
        MenuItem::with_id(app, "menu:new-thread", "New Thread", true, Some("CmdOrCtrl+N"))?;
    let open_repo_item = MenuItem::with_id(
        app,
        "menu:open-repo",
        "Open Repository…",
        true,
        Some("CmdOrCtrl+O"),
    )?;
    let file_submenu = Submenu::with_items(
        app,
        "File",
        true,
        &[
            &new_thread_item,
            &open_repo_item,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::close_window(app, None)?,
        ],
    )?;

    let edit_submenu = Submenu::with_items(
        app,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(app, None)?,
            &PredefinedMenuItem::redo(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, None)?,
            &PredefinedMenuItem::copy(app, None)?,
            &PredefinedMenuItem::paste(app, None)?,
            &PredefinedMenuItem::select_all(app, None)?,
        ],
    )?;

    let toggle_sidebar_item = MenuItem::with_id(
        app,
        "menu:toggle-sidebar",
        "Toggle Sidebar",
        true,
        Some("CmdOrCtrl+B"),
    )?;
    let toggle_inspector_item = MenuItem::with_id(
        app,
        "menu:toggle-inspector",
        "Toggle Diff Drawer",
        true,
        Some("CmdOrCtrl+Shift+D"),
    )?;
    let command_palette_item = MenuItem::with_id(
        app,
        "menu:command-palette",
        "Command Palette",
        true,
        Some("CmdOrCtrl+K"),
    )?;
    let view_submenu = Submenu::with_items(
        app,
        "View",
        true,
        &[
            &toggle_sidebar_item,
            &toggle_inspector_item,
            &command_palette_item,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::fullscreen(app, None)?,
        ],
    )?;

    Menu::with_items(
        app,
        &[&app_submenu, &file_submenu, &edit_submenu, &view_submenu],
    )
}

#[tauri::command]
fn set_webview_zoom(window: tauri::WebviewWindow, factor: f64) -> Result<(), String> {
    let clamped = if factor.is_finite() {
        factor.clamp(0.9, 1.25)
    } else {
        1.0
    };
    window
        .set_zoom(clamped)
        .map_err(|e| format!("set_zoom failed: {e}"))
}

/// Brings the window back, wherever it was put away.
fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Puts the window away. The Bots go on with their work, and the phone still reaches them.
fn put_away(window: &tauri::Window) {
    // macOS leaves an empty black screen behind when a full one is hidden.
    #[cfg(target_os = "macos")]
    if window.is_fullscreen().unwrap_or(false) {
        let _ = window.set_fullscreen(false);
        let window = window.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(900)).await;
            let _ = window.hide();
        });
        return;
    }
    let _ = window.hide();
}

/// Words of the tray icon, in the language of the page.
#[derive(Debug, serde::Deserialize)]
#[cfg_attr(not(windows), allow(dead_code))]
struct TrayWords {
    open: String,
    quit: String,
    /// Said once when the window is put away for the first time.
    still_here: String,
}

/// Windows has no Dock, so an icon next to the clock leads back to a window that was put away.
#[tauri::command]
fn set_tray_words(app: AppHandle, words: TrayWords) -> Result<(), String> {
    #[cfg(windows)]
    {
        let menu = tray::menu(&app, &words.open, &words.quit).map_err(|e| e.to_string())?;
        if let Some(icon) = app.tray_by_id(tray::ID) {
            icon.set_menu(Some(menu)).map_err(|e| e.to_string())?;
        }
        *tray::STILL_HERE.lock().unwrap_or_else(|e| e.into_inner()) = Some(words.still_here);
    }
    #[cfg(not(windows))]
    let _ = (app, words);
    Ok(())
}

#[cfg(windows)]
mod tray {
    use super::*;
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    pub const ID: &str = "tomo";
    pub static STILL_HERE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

    pub fn menu(app: &AppHandle, open: &str, quit: &str) -> tauri::Result<Menu<tauri::Wry>> {
        let open = MenuItem::with_id(app, "tray:open", open, true, None::<&str>)?;
        let quit = MenuItem::with_id(app, "tray:quit", quit, true, None::<&str>)?;
        Menu::with_items(app, &[&open, &PredefinedMenuItem::separator(app)?, &quit])
    }

    pub fn add(app: &AppHandle) -> tauri::Result<()> {
        let mut icon = TrayIconBuilder::with_id(ID)
            .tooltip("Tomo")
            .menu(&menu(app, "Open Tomo", "Quit")?)
            .show_menu_on_left_click(false)
            .on_tray_icon_event(|icon, event| {
                let released = MouseButtonState::Up;
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state, .. } = event {
                    if button_state == released {
                        show_window(icon.app_handle());
                    }
                }
            });
        if let Some(picture) = app.default_window_icon() {
            icon = icon.icon(picture.clone());
        }
        icon.build(app).map(|_| ())
    }

    /// Nobody should think that a closed window ended the app.
    pub fn say_still_here(app: &AppHandle) {
        use tauri_plugin_notification::NotificationExt;
        let words = STILL_HERE.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let said = default_settings_path().with_file_name("window-put-away");
        let Some(words) = words.filter(|_| !said.exists()) else { return };
        let _ = std::fs::write(&said, "");
        let _ = app.notification().builder().title("Tomo").body(words).show();
    }
}

const DOT: u32 = 16;

/// Pixels of a red dot.
#[cfg_attr(not(windows), allow(dead_code))]
fn red_dot() -> Vec<u8> {
    let half = f64::from(DOT) / 2.0;
    let at = |n: u32| f64::from(n) + 0.5 - half;
    let cover = |x, y| (half - at(x).hypot(at(y))).clamp(0.0, 1.0);
    (0..DOT)
        .flat_map(|y| (0..DOT).map(move |x| (x, y)))
        .flat_map(|(x, y)| [229, 72, 77, (cover(x, y) * 255.0) as u8])
        .collect()
}

/// The title bar of Windows follows the theme of the page.
#[tauri::command]
fn set_titlebar_theme(window: tauri::WebviewWindow, dark: Option<bool>) -> Result<(), String> {
    let theme = dark.map(|dark| if dark { tauri::Theme::Dark } else { tauri::Theme::Light });
    window.set_theme(theme).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_dock_badge(window: tauri::WebviewWindow, count: u32) -> Result<(), String> {
    let badge = if count == 0 { None } else { Some(count as i64) };
    #[cfg(windows)]
    {
        // The taskbar takes a small picture instead of a number.
        let dot = badge.map(|_| tauri::image::Image::new_owned(red_dot(), DOT, DOT));
        return window.set_overlay_icon(dot).map_err(|e| format!("set_overlay_icon failed: {e}"));
    }
    #[cfg(not(windows))]
    window
        .set_badge_count(badge)
        .map_err(|e| format!("set_badge_count failed: {e}"))
}

/// A fixed page, or the page of a ticket. Everything else stays closed, because pages of the app show
/// text that others wrote.
fn resolve_external_link_url(target: &str) -> Option<&str> {
    match target {
        "linear_api_key" => Some("https://linear.app/settings/api"),
        "github_token" => Some("https://github.com/settings/personal-access-tokens"),
        url if ["https://linear.app/", "https://github.com/"].iter().any(|h| url.starts_with(h)) => {
            let safe = |c: char| c.is_alphanumeric() || "-_./:%#".contains(c);
            (url.len() <= 512 && url.chars().all(safe)).then_some(url)
        }
        _ => None,
    }
}

#[tauri::command]
fn open_external_link(target: String) -> Result<(), String> {
    let url = resolve_external_link_url(&target)
        .ok_or_else(|| "unsupported external link target".to_string())?;
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg(url)
            .spawn()
            .map_err(|e| format!("failed to open external link: {e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map_err(|e| format!("failed to open external link: {e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        ade_proto::os::command("cmd")
            .args(["/C", "start", "", url])
            .spawn()
            .map_err(|e| format!("failed to open external link: {e}"))?;
        return Ok(());
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = url;
        Err("unsupported platform".to_string())
    }
}

/// Opens a small window for a call, as messengers do. It stays above other windows and does not
/// need the main one, which the system puts to sleep when it is hidden.
#[tauri::command]
async fn open_call(app: AppHandle, bot: String, title: String) -> Result<(), String> {
    if let Some(open) = app.get_webview_window(CALL) {
        let _ = open.unminimize();
        return open.set_focus().map_err(|e| e.to_string());
    }
    if bot.is_empty() || !bot.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')) {
        return Err("no such Bot".to_string());
    }
    let page = tauri::WebviewUrl::App(format!("index.html#call={bot}").into());
    let window = tauri::WebviewWindowBuilder::new(&app, CALL, page)
        .title(title)
        .inner_size(300.0, 440.0)
        .resizable(false)
        .maximizable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true);
    #[cfg(target_os = "macos")]
    let window = window.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
    window.build().map(|_| ()).map_err(|e| e.to_string())
}

/// Closes the window of a call. Its page is gone then, and with it the microphone.
#[tauri::command]
fn end_call(app: AppHandle) {
    if let Some(open) = app.get_webview_window(CALL) {
        let _ = open.destroy();
    }
}

#[tauri::command]
fn send_desktop_notification(app: AppHandle, title: String, body: String) -> Result<(), String> {
    notify(&app, title, body)
}

/// Tells the user what needs them, what ended and what a Bot said, while they work in another app.
async fn watch_for_news(app: AppHandle, pool: RepoPool) {
    use ade_kernel::server::desk;
    let mut changes = desk::changes(&pool);
    let mut seen: BTreeSet<String> = desk::rings(&pool).await.into_iter().map(|r| r.key).collect();
    loop {
        if let Err(tokio::sync::broadcast::error::RecvError::Closed) = changes.recv().await {
            return;
        }
        // Several changes often come at once.
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        while changes.try_recv().is_ok() {}
        let mut rings = desk::rings(&pool).await;
        if rings.iter().any(|r| !seen.contains(&r.key)) {
            // Between its last turn and the merge, a task looks for a moment as if it waited.
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            let still: BTreeSet<String> = desk::rings(&pool).await.into_iter().map(|r| r.key).collect();
            rings.retain(|r| still.contains(&r.key));
        }
        let window = app.get_webview_window("main");
        let focused = window.as_ref().is_some_and(|w| w.is_focused().unwrap_or(false));
        let now: BTreeSet<String> = rings.iter().map(|r| r.key.clone()).collect();
        // Who talks to a Bot hears what it says, and sees on the window of the call what it needs.
        let calling = app.get_webview_window(CALL).and_then(|w| w.url().ok());
        let calling = calling.as_ref().and_then(|u| u.fragment()?.strip_prefix("call="));
        for ring in rings.into_iter().filter(|r| !seen.contains(&r.key)) {
            if !focused && calling != Some(ring.bot.as_str()) {
                if let Err(e) = notify(&app, ring.title, ring.text) {
                    tracing::warn!("a notification was not shown: {e}");
                }
            }
        }
        seen = now;
    }
}

fn notify(#[allow(unused_variables)] app: &AppHandle, title: String, body: String) -> Result<(), String> {
    let safe_title: String = title.chars().take(120).collect();
    let safe_body: String = body.chars().take(320).collect();
    #[cfg(target_os = "macos")]
    {
        banner::show(app, &safe_title, &safe_body);
    }
    #[cfg(windows)]
    {
        use tauri_plugin_notification::NotificationExt;
        let note = app.notification().builder().title(safe_title).body(safe_body);
        note.show().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Notifications under the name and with the icon of Tomo. The system asks the user once.
#[cfg(target_os = "macos")]
mod banner {
    use std::sync::OnceLock;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{define_class, msg_send, AnyThread, DefinedClass};
    use objc2_foundation::{NSBundle, NSError, NSString, NSUUID};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest, UNNotificationResponse,
        UNUserNotificationCenter, UNUserNotificationCenterDelegate,
    };
    use tauri::AppHandle;

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "TomoBannerClicks"]
        #[ivars = AppHandle]
        struct Clicks;

        unsafe impl NSObjectProtocol for Clicks {}

        unsafe impl UNUserNotificationCenterDelegate for Clicks {
            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn clicked(&self, _: &UNUserNotificationCenter, _: &UNNotificationResponse, done: &block2::DynBlock<dyn Fn()>) {
                super::show_window(self.ivars());
                done.call(());
            }
        }
    );

    /// A program outside of an app bundle has no notifications, and asking for them would end it.
    fn center(app: &AppHandle) -> Option<Retained<UNUserNotificationCenter>> {
        static READY: OnceLock<()> = OnceLock::new();
        NSBundle::mainBundle().bundleIdentifier()?;
        let center = UNUserNotificationCenter::currentNotificationCenter();
        READY.get_or_init(|| {
            let clicks = Clicks::alloc().set_ivars(app.clone());
            let clicks: Retained<Clicks> = unsafe { msg_send![super(clicks), init] };
            center.setDelegate(Some(ProtocolObject::from_ref(&*clicks)));
            // The center does not keep it, and it is needed as long as Tomo runs.
            std::mem::forget(clicks);
        });
        Some(center)
    }

    /// Hears of clicks on notifications of an earlier run too.
    pub fn listen(app: &AppHandle) {
        let _ = center(app);
    }

    pub fn show(app: &AppHandle, title: &str, body: &str) {
        let Some(center) = center(app) else { return };
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(body));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSUUID::new().UUIDString(), &content, None);
        // Asks the user the first time, and answers at once after that.
        let asked = RcBlock::new(move |allowed: Bool, error: *mut NSError| {
            if let Some(error) = unsafe { error.as_ref() } {
                tracing::warn!("notifications are not available: {}", error.localizedDescription());
            }
            if allowed.as_bool() {
                UNUserNotificationCenter::currentNotificationCenter().addNotificationRequest_withCompletionHandler(&request, None);
            }
        });
        let wants = UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound;
        center.requestAuthorizationWithOptions_completionHandler(wants, &asked);
    }
}

/// macOS starts GUI apps with a minimal `PATH`, and Windows keeps an old one until the next sign-in.
/// Append the user's tool directories before any thread exists, so every child process (git helpers, connectors, CLIs) can find them. Existing
/// entries keep their order and precedence.
#[cfg(any(target_os = "macos", windows))]
fn enrich_gui_path() {
    std::env::set_var("PATH", ade_harness::effective_tool_path());
}

// wry 0.58.2 grants capture on macOS without a handler. Default with a handler
// asks WebKit. This URL is the top page only, so PagePreview also denies capture.
/// Label of the window of a call.
const CALL: &str = "call";

fn capture_permission(
    label: &str,
    url: Option<&tauri::Url>,
    kind: PermissionKind,
) -> PermissionResponse {
    match kind {
        PermissionKind::Camera => PermissionResponse::Deny,
        PermissionKind::Microphone => {
            let local = url.is_some_and(|u| {
                u.port().is_none()
                    && matches!(
                        (u.scheme(), u.host_str()),
                        ("tauri", Some("localhost")) | ("http", Some("tauri.localhost"))
                    )
            });
            if matches!(label, "main" | CALL) && local {
                PermissionResponse::Default
            } else {
                PermissionResponse::Deny
            }
        }
        _ => PermissionResponse::Default,
    }
}

fn main() {
    ade_proto::os::set_home();
    #[cfg(any(target_os = "macos", windows))]
    enrich_gui_path();
    let settings_path = default_settings_path();
    let logs_dir = ade_kernel::logging::default_logs_dir_from_settings(&settings_path);
    ade_kernel::logging::init_tomo_logging(&logs_dir);
    let server_state = Arc::new(Mutex::new(None));
    let boot_lock = Arc::new(Mutex::new(()));
    let recent_lock = Arc::new(std::sync::Mutex::new(()));
    let is_exiting = Arc::new(AtomicBool::new(false));
    let exit_started = Arc::new(AtomicBool::new(false));
    let shutdown_done = Arc::new(AtomicBool::new(false));

    let builder = tauri::Builder::default();
    // Two kernels must not share one state folder. macOS itself starts an app only once.
    #[cfg(windows)]
    let builder = builder
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            show_window(app);
        }))
        .plugin(tauri_plugin_notification::init());
    // The page handles the shortcuts itself, so Windows needs no menu bar.
    #[cfg(not(windows))]
    let builder = builder.menu(build_native_menu);

    let app = builder
        .on_permission_request(|view, kind| {
            capture_permission(view.label(), view.url().ok().as_ref(), kind)
        })
        .plugin(tauri_plugin_dialog::init())
        .manage(DesktopState {
            server: server_state.clone(),
            boot_lock: boot_lock.clone(),
            recent_lock: recent_lock.clone(),
            is_exiting: is_exiting.clone(),
        })
        .on_menu_event(|app, event| {
            let id = event.id().as_ref();
            match id {
                "menu:settings"
                | "menu:new-thread"
                | "menu:open-repo"
                | "menu:toggle-sidebar"
                | "menu:toggle-inspector"
                | "menu:command-palette" => {
                    show_window(app);
                    let _ = app.emit(id, ());
                }
                "tray:open" => show_window(app),
                "tray:quit" => app.exit(0),
                _ => {}
            }
        })
        .on_window_event(|window, event| {
            // The window of a call ends with its call. Only the main one is put away.
            if window.label() == CALL {
                if let tauri::WindowEvent::Destroyed = event {
                    let _ = window.app_handle().emit_to("main", "call:closed", ());
                }
                return;
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                put_away(window);
                #[cfg(windows)]
                tray::say_still_here(window.app_handle());
            }
        })
        .setup({
            let server_state = server_state.clone();
            let boot_lock = boot_lock.clone();
            let recent_lock = recent_lock.clone();
            let is_exiting = is_exiting.clone();
            move |_app| {
                let app = _app.handle().clone();
                #[cfg(target_os = "macos")]
                banner::listen(&app);
                #[cfg(windows)]
                tray::add(_app.handle())?;
                let server_state = server_state.clone();
                let boot_lock = boot_lock.clone();
                let recent_lock = recent_lock.clone();
                let is_exiting = is_exiting.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = ensure_daemon_booted_handles(
                        &server_state,
                        &boot_lock,
                        &recent_lock,
                        &is_exiting,
                    )
                    .await
                    {
                        tracing::warn!("eager global workbench daemon boot skipped: {err}");
                    }
                    // Opening a project may also be what starts it.
                    loop {
                        let pool = server_state.lock().await.as_ref().map(|d| d.pool.clone());
                        if let Some(pool) = pool {
                            return watch_for_news(app, pool).await;
                        }
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    }
                });
                Ok(())
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_active_backend,
            open_repository,
            pick_repository_folder,
            remove_recent_repo,
            set_dock_badge,
            set_tray_words,
            set_titlebar_theme,
            set_webview_zoom,
            open_external_link,
            open_call,
            end_call,
            send_desktop_notification
        ])
        .build(tauri::generate_context!())
        .expect("error while building Tomo desktop application");

    app.run(move |app_handle, event| match event {
        // F-06: Intercept first ExitRequested and run a single-shot bounded async shutdown
        // without ever blocking the macOS AppKit main event loop.
        RunEvent::ExitRequested { api, .. } => {
            if !shutdown_done.load(Ordering::SeqCst) {
                api.prevent_exit();
                if exit_started
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    is_exiting.store(true, Ordering::SeqCst);
                    let app_handle = app_handle.clone();
                    let server_state = server_state.clone();
                    let shutdown_done = shutdown_done.clone();
                    tauri::async_runtime::spawn(async move {
                        let timed = tokio::time::timeout(TOTAL_EXIT_SHUTDOWN_TIMEOUT, async {
                            let active = {
                                let mut guard = server_state.lock().await;
                                guard.take()
                            };
                            if let Some(handle) = active {
                                handle.shutdown(KERNEL_SHUTDOWN_TIMEOUT).await;
                            }
                        })
                        .await;
                        if timed.is_err() {
                            tracing::warn!(
                                "bounded exit shutdown exceeded {:?}; forcing exit",
                                TOTAL_EXIT_SHUTDOWN_TIMEOUT
                            );
                            if let Ok(mut guard) = server_state.try_lock() {
                                if let Some(handle) = guard.take() {
                                    handle.force_abort_nonblocking();
                                }
                            }
                        }
                        shutdown_done.store(true, Ordering::SeqCst);
                        app_handle.exit(0);
                    });
                }
            }
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show_window(app_handle),
        RunEvent::Exit => {
            is_exiting.store(true, Ordering::SeqCst);
            if let Ok(mut guard) = server_state.try_lock() {
                if let Some(handle) = guard.take() {
                    handle.force_abort_nonblocking();
                }
            }
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn only_the_app_can_prompt_for_microphone() {
        use PermissionKind::{Camera, Microphone};
        use PermissionResponse::{Default, Deny};
        let check = |label, url, kind| {
            capture_permission(label, tauri::Url::parse(url).ok().as_ref(), kind)
        };
        for url in ["tauri://localhost/", "http://tauri.localhost/index.html"] {
            assert_eq!(check("main", url, Microphone), Default);
            assert_eq!(check("call", url, Microphone), Default);
            assert_eq!(check("main", url, Camera), Deny);
            assert_eq!(check("preview", url, Microphone), Deny);
        }
        for url in [
            "",
            "http://127.0.0.1:9000/",
            "http://tauri.localhost:9000/",
            "https://localhost/",
        ] {
            assert_eq!(check("main", url, Microphone), Deny);
        }
    }

    #[test]
    fn recent_repos_roundtrip_and_preserves_spaces() {
        let tmp = TempDir::new().expect("tempdir");
        let config_dir = tmp.path().join(".tomo").join("config");
        let recent_path = config_dir.join("recent-repos.json");

        // Nonexistent config dir returns Ok(empty) without creating files.
        assert_eq!(
            load_recent_repos_from_path(&recent_path).expect("missing should be ok"),
            Vec::<String>::new()
        );

        let spaced_repo = tmp.path().join(" spaced repo ");
        fs::create_dir_all(&spaced_repo).expect("create spaced repo");
        let canon_spaced = ade_proto::os::canonicalize(&spaced_repo)
            .expect("canon")
            .to_string_lossy()
            .to_string();

        save_recent_repos_to_path(&recent_path, std::slice::from_ref(&canon_spaced), Some(&spaced_repo))
            .expect("save should succeed");

        let loaded = load_recent_repos_from_path(&recent_path).expect("load should succeed");
        assert_eq!(loaded, vec![canon_spaced]);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file_mode = fs::symlink_metadata(&recent_path)
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            let dir_mode = fs::symlink_metadata(&config_dir)
                .expect("dir meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(file_mode, 0o600);
            assert_eq!(dir_mode, 0o700);
        }
    }

    #[test]
    fn recent_repos_propagates_corrupt_json_instead_of_clobbering() {
        let tmp = TempDir::new().expect("tempdir");
        let config_dir = tmp.path().join(".tomo").join("config");
        fs::create_dir_all(&config_dir).expect("mkdir");
        let recent_path = config_dir.join("recent-repos.json");
        fs::write(&recent_path, b"{not valid json").expect("write corrupt");

        let err = load_recent_repos_from_path(&recent_path).unwrap_err();
        assert!(err.contains("failed to parse"), "unexpected err: {err}");
    }

    #[test]
    fn recent_repos_rejects_oversized_file() {
        let tmp = TempDir::new().expect("tempdir");
        let config_dir = tmp.path().join(".tomo").join("config");
        fs::create_dir_all(&config_dir).expect("mkdir");
        let recent_path = config_dir.join("recent-repos.json");
        fs::write(&recent_path, vec![b' '; MAX_RECENT_REPOS_BYTES + 16]).expect("write big");

        let err = load_recent_repos_from_path(&recent_path).unwrap_err();
        assert!(err.contains("maximum allowed size"), "unexpected err: {err}");
    }

    #[test]
    fn recent_repos_refuses_repo_overlap() {
        let tmp = TempDir::new().expect("tempdir");
        let repo = tmp.path().join("my-repo");
        let overlapping = repo.join(".tomo").join("config").join("recent-repos.json");
        fs::create_dir_all(&repo).expect("mkdir");

        let err = save_recent_repos_to_path(&overlapping, &[], Some(&repo)).unwrap_err();
        assert!(err.contains("overlaps"), "unexpected err: {err}");

        // F-12: Removing a recent repo must also enforce overlap against active_repo.
        let remove_err =
            remove_recent_repo_entry_at(&overlapping, "/nonexistent/other", Some(&repo))
                .unwrap_err();
        assert!(
            remove_err.contains("overlaps"),
            "unexpected remove err: {remove_err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn recent_repos_rejects_symlinked_file_and_dir() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().expect("tempdir");
        let config_dir = tmp.path().join(".tomo").join("config");
        fs::create_dir_all(&config_dir).expect("mkdir");
        let target = tmp.path().join("outside.json");
        fs::write(&target, b"[]").expect("write target");
        let link_file = config_dir.join("recent-repos.json");
        symlink(&target, &link_file).expect("symlink file");

        assert!(load_recent_repos_from_path(&link_file).is_err());
        assert!(save_recent_repos_to_path(&link_file, &[], None).is_err());

        let tmp2 = TempDir::new().expect("tempdir");
        let real_dir = tmp2.path().join("real");
        fs::create_dir_all(&real_dir).expect("mkdir real");
        let tomo_dir = tmp2.path().join(".tomo");
        fs::create_dir_all(&tomo_dir).expect("mkdir .tomo");
        symlink(&real_dir, tomo_dir.join("config")).expect("symlink config");
        let link_dir_file = tomo_dir.join("config").join("recent-repos.json");

        assert!(load_recent_repos_from_path(&link_dir_file).is_err());
        assert!(save_recent_repos_to_path(&link_dir_file, &[], None).is_err());
        assert!(open_verified_dir_fd(&tomo_dir.join("config")).is_err());

        // F-02: Symlinked `.tomo` base directory must also be rejected directly by dirfd open.
        let tmp3 = TempDir::new().expect("tempdir");
        let real_home = tmp3.path().join("real-home");
        fs::create_dir_all(real_home.join("config")).expect("mkdir real-home/config");
        symlink(&real_home, tmp3.path().join(".tomo")).expect("symlink .tomo");
        let link_base_config = tmp3.path().join(".tomo").join("config");
        assert!(open_verified_dir_fd(&link_base_config).is_err());
        assert!(load_recent_repos_from_path(&link_base_config.join("recent-repos.json")).is_err());
        assert!(save_recent_repos_to_path(&link_base_config.join("recent-repos.json"), &[], None).is_err());
    }

    #[test]
    fn filter_recent_repos_excludes_global_workbench() {
        let tmp = TempDir::new().expect("tempdir");
        let wb = tmp.path().join(".tomo").join("workbench");
        let real_repo = tmp.path().join("my-project");
        fs::create_dir_all(&wb).expect("mkdir wb");
        fs::create_dir_all(&real_repo).expect("mkdir repo");
        assert!(is_workbench_path_matching(&wb, &wb));
        assert!(!is_workbench_path_matching(&real_repo, &wb));

        let wb_str = wb.to_string_lossy().to_string();
        let repo_str = real_repo.to_string_lossy().to_string();
        let filtered = filter_valid_recent_entries_excluding(vec![wb_str, repo_str], &wb);
        assert_eq!(filtered.len(), 1);
        assert!(!is_workbench_path_matching(Path::new(&filtered[0]), &wb));
    }

    #[test]
    fn only_ticket_pages_and_known_pages_open() {
        let opens = |url: &str| resolve_external_link_url(url).is_some();
        assert!(opens("linear_api_key"));
        assert!(opens("https://linear.app/acme/issue/ENG-1/修复-login"));
        assert!(opens("https://github.com/acme/app/issues/7"));
        for bad in [
            "https://linear.app.evil.test/x",
            "http://linear.app/x",
            "file:///etc/passwd",
            "https://linear.app/x&calc",
            "https://linear.app/x\" -a Terminal",
        ] {
            assert!(!opens(bad), "{bad}");
        }
    }

    #[test]
    fn external_link_allowlist_resolves_only_known_targets() {
        assert_eq!(
            resolve_external_link_url("linear_api_key"),
            Some("https://linear.app/settings/api")
        );
        assert_eq!(
            resolve_external_link_url("github_token"),
            Some("https://github.com/settings/personal-access-tokens")
        );
        assert_eq!(resolve_external_link_url("https://evil.example"), None);
        assert_eq!(resolve_external_link_url("unknown"), None);
    }
}
