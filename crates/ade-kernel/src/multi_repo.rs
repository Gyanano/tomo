use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ade_harness::{detect_installed_editors, DetectedEditor};
use ade_projector::{ArbiterInboxProjector, ViewProjector};
use ade_proto::{AttemptId, RepoId, WorkItemId};
use ade_workspace::{CloneStrategy, WorkspaceLayout};
use axum::body::{to_bytes, Body};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, Mutex, RwLock};
use tower::ServiceExt;

use crate::ensure_git_repo_ready;
use crate::orchestrator::Kernel;
use crate::scheduler::{self, ScheduleStore};
use crate::server::{
    build_router, detect_cli_ids, spawn_projector_pump, AppState, AttemptOpState, CliOverrides,
};
use crate::settings::{
    ensure_settings_config_dir, settings_path_overlaps_repo, BotProfile, UserSettings,
};
use crate::verify::HeavyPermitLedger;

const TAURI_ALLOWED_ORIGINS: &[&str] = &["tauri://localhost", "http://tauri.localhost"];
const SINGLE_REPO_CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CHAT_ROUTE_INSPECT_BODY_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSummary {
    pub repo_id: u64,
    pub repo_path: String,
    pub name: String,
    pub default_branch: String,
    pub active: bool,
    pub running_workers: usize,
    pub waiting_human_count: usize,
    pub work_item_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectsListResponse {
    pub active_repo_path: String,
    pub projects: Vec<ProjectSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenProjectResponse {
    pub opened: ProjectSummary,
    pub active_repo_path: String,
    pub projects: Vec<ProjectSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnifiedInboxItem {
    pub repo_id: u64,
    pub repo_path: String,
    pub repo_name: String,
    pub attempt_id: u64,
    pub work_item_id: u64,
    pub title: String,
    pub bot_id: Option<String>,
    pub reason: String,
    pub summary: String,
    pub updated_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnifiedInboxResponse {
    pub total_waiting: usize,
    pub items: Vec<UnifiedInboxItem>,
}

#[derive(Debug, Deserialize)]
pub struct OpenProjectRequest {
    pub repo_path: String,
    #[serde(default)]
    pub auto_init: bool,
    #[serde(default = "default_true")]
    pub set_active: bool,
}

#[derive(Debug, Deserialize)]
pub struct SelectProjectRequest {
    pub repo_path: String,
}

#[derive(Debug, Deserialize)]
pub struct CloseProjectRequest {
    pub repo_path: String,
    #[serde(default)]
    pub force: bool,
}

fn default_true() -> bool {
    true
}

pub struct RepoEntry {
    pub repo_id: u64,
    pub repo_path: String,
    pub name: String,
    pub default_branch: String,
    pub state_dir: PathBuf,
    pub workspaces_dir: PathBuf,
    /// Per-repository closing flag shared directly as `state.shutting_down` (F-03).
    pub closing: Arc<AtomicBool>,
    pub state: AppState,
    pub router: Router,
    pump_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl RepoEntry {
    async fn abort_pump(&self) {
        let handle = self.pump_task.lock().await.take();
        if let Some(h) = handle {
            h.abort();
            let _ = h.await;
        }
    }

    fn abort_pump_nonblocking(&self) {
        if let Ok(mut guard) = self.pump_task.try_lock() {
            if let Some(h) = guard.take() {
                h.abort();
            }
        }
    }
}

#[derive(Clone)]
pub struct RepoPool {
    pub repos: Arc<RwLock<BTreeMap<String, Arc<RepoEntry>>>>,
    pub active_repo: Arc<RwLock<String>>,
    pub next_repo_id: Arc<AtomicU64>,
    pub settings: Arc<RwLock<UserSettings>>,
    pub settings_write_lock: Arc<Mutex<()>>,
    pub settings_path: PathBuf,
    pub installed_clis: Arc<RwLock<Vec<String>>>,
    pub detected_editors: Arc<RwLock<Vec<DetectedEditor>>>,
    pub session_token: Arc<String>,
    pub bound_port: u16,
    pub editor_bin: String,
    pub human_principal: String,
    pub cli_overrides: CliOverrides,
    pub allow_tauri_origin: bool,
    pub shutting_down: Arc<AtomicBool>,
    /// Daemon-wide heavy permit ledger shared by every mounted repository kernel (F-06 / T6).
    pub shared_permits: HeavyPermitLedger,
    pub schedules: Arc<Mutex<ScheduleStore>>,
    pub schedules_write_lock: Arc<Mutex<()>>,
    pub schedules_path: PathBuf,
    /// Pool-wide in-flight scheduled job IDs shared by cron ticks and manual `run-now` (F-11).
    pub schedule_in_flight: Arc<Mutex<HashSet<String>>>,
    /// Tracked background cron execution child tasks cancelled/joined on shutdown (F-11).
    pub scheduler_child_tasks: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    /// Serializes mount publication, selection, close, and shutdown map transitions (F-04).
    lifecycle_lock: Arc<Mutex<()>>,
    /// Canonical paths currently mid-close (blocks overlapping remount until stopped, F-03).
    closing_paths: Arc<Mutex<BTreeSet<String>>>,
    /// Canonical paths whose prior close left an unconfirmed `UnknownQuarantined` op (F-03).
    quarantined_paths: Arc<Mutex<BTreeSet<String>>>,
}

impl RepoPool {
    pub fn new(
        session_token: String,
        bound_port: u16,
        editor_bin: String,
        human_principal: String,
        settings: UserSettings,
        settings_path: PathBuf,
    ) -> Self {
        if let Err(err) = ensure_settings_config_dir(&settings_path) {
            tracing::warn!(
                path = %settings_path.display(),
                error = %err,
                "failed to eagerly create settings config directory for RepoPool"
            );
        }
        let schedules_path = scheduler::schedules_path_from_settings(&settings_path);
        let schedule_store = ScheduleStore::load_or_default(&schedules_path);
        let max_concurrency = settings.max_concurrency.clamp(1, 8);
        let installed_clis = detect_cli_ids(&settings);
        Self {
            repos: Arc::new(RwLock::new(BTreeMap::new())),
            active_repo: Arc::new(RwLock::new(String::new())),
            next_repo_id: Arc::new(AtomicU64::new(1)),
            settings: Arc::new(RwLock::new(settings)),
            settings_write_lock: Arc::new(Mutex::new(())),
            settings_path,
            installed_clis: Arc::new(RwLock::new(installed_clis)),
            detected_editors: Arc::new(RwLock::new(detect_installed_editors())),
            session_token: Arc::new(session_token),
            bound_port,
            editor_bin,
            human_principal,
            cli_overrides: CliOverrides::default(),
            allow_tauri_origin: false,
            shutting_down: Arc::new(AtomicBool::new(false)),
            shared_permits: HeavyPermitLedger::new(max_concurrency, 1),
            schedules: Arc::new(Mutex::new(schedule_store)),
            schedules_write_lock: Arc::new(Mutex::new(())),
            schedules_path,
            schedule_in_flight: Arc::new(Mutex::new(HashSet::new())),
            scheduler_child_tasks: Arc::new(Mutex::new(Vec::new())),
            lifecycle_lock: Arc::new(Mutex::new(())),
            closing_paths: Arc::new(Mutex::new(BTreeSet::new())),
            quarantined_paths: Arc::new(Mutex::new(BTreeSet::new())),
        }
    }

    pub fn with_cli_overrides(mut self, cli_overrides: CliOverrides) -> Self {
        if let Some(max_c) = cli_overrides.max_concurrency {
            self.shared_permits = HeavyPermitLedger::new(max_c.clamp(1, 8), 1);
        }
        self.cli_overrides = cli_overrides;
        self
    }

    pub fn with_tauri_origin(mut self) -> Self {
        self.allow_tauri_origin = true;
        self
    }

    pub async fn active_repo_path(&self) -> String {
        self.active_repo.read().await.clone()
    }

    pub async fn mounted_repo_paths(&self) -> Vec<PathBuf> {
        let repos = self.repos.read().await;
        repos.keys().map(PathBuf::from).collect()
    }

    /// Looks up an active (non-closing) mounted repo entry by exact or canonicalized path.
    pub async fn get_mounted(&self, raw_path: &str) -> Option<Arc<RepoEntry>> {
        let repos = self.repos.read().await;
        if let Some(entry) = repos.get(raw_path) {
            if !entry.closing.load(Ordering::SeqCst) {
                return Some(entry.clone());
            }
            return None;
        }
        if let Ok(canon) = std::fs::canonicalize(raw_path) {
            let key = canon.to_string_lossy();
            if let Some(entry) = repos.get(key.as_ref()) {
                if !entry.closing.load(Ordering::SeqCst) {
                    return Some(entry.clone());
                }
            }
        }
        None
    }

    /// Returns the shared external storage roots that MUST NEVER overlap any mounted repository (F-05).
    fn shared_external_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![self.settings_path.clone(), self.schedules_path.clone()];
        if let Some(parent) = self.settings_path.parent() {
            roots.push(parent.join("memory"));
            if matches!(
                parent.file_name().and_then(|n| n.to_str()),
                Some("config" | "tomo-config")
            ) {
                roots.push(parent.to_path_buf());
            }
        }
        roots
    }

    /// Validates that `candidate_repo` and (optionally) its resolved `state_dir`/`workspaces_dir`
    /// do not overlap ANY shared TOMO storage roots or ANY already-mounted repository's roots (F-05).
    async fn check_storage_isolation(
        &self,
        candidate_repo: &Path,
        candidate_state_dir: Option<&Path>,
        candidate_workspaces_dir: Option<&Path>,
    ) -> Result<(), (StatusCode, String)> {
        for ext_root in self.shared_external_roots() {
            if settings_path_overlaps_repo(&ext_root, candidate_repo) {
                return Err((
                    StatusCode::CONFLICT,
                    format!(
                        "refusing to mount repository '{}': overlaps shared TOMO storage root '{}'",
                        candidate_repo.display(),
                        ext_root.display()
                    ),
                ));
            }
        }

        let existing: Vec<(PathBuf, PathBuf, PathBuf)> = {
            let repos = self.repos.read().await;
            repos
                .values()
                .map(|e| {
                    (
                        PathBuf::from(&e.repo_path),
                        e.state_dir.clone(),
                        e.workspaces_dir.clone(),
                    )
                })
                .collect()
        };

        for (other_repo, other_state, other_ws) in &existing {
            if settings_path_overlaps_repo(other_state, candidate_repo)
                || settings_path_overlaps_repo(other_ws, candidate_repo)
            {
                return Err((
                    StatusCode::CONFLICT,
                    format!(
                        "refusing to mount repository '{}': overlaps external storage of mounted repository '{}'",
                        candidate_repo.display(),
                        other_repo.display()
                    ),
                ));
            }
            if let Some(st) = candidate_state_dir {
                if settings_path_overlaps_repo(st, other_repo)
                    || settings_path_overlaps_repo(st, other_state)
                    || settings_path_overlaps_repo(st, other_ws)
                {
                    return Err((
                        StatusCode::CONFLICT,
                        format!(
                            "refusing to mount repository '{}': state_dir '{}' overlaps mounted repository '{}'",
                            candidate_repo.display(),
                            st.display(),
                            other_repo.display()
                        ),
                    ));
                }
            }
            if let Some(ws) = candidate_workspaces_dir {
                if settings_path_overlaps_repo(ws, other_repo)
                    || settings_path_overlaps_repo(ws, other_state)
                    || settings_path_overlaps_repo(ws, other_ws)
                {
                    return Err((
                        StatusCode::CONFLICT,
                        format!(
                            "refusing to mount repository '{}': workspaces_dir '{}' overlaps mounted repository '{}'",
                            candidate_repo.display(),
                            ws.display(),
                            other_repo.display()
                        ),
                    ));
                }
            }
        }

        Ok(())
    }

    pub async fn open_or_mount(
        &self,
        repo_path: PathBuf,
        auto_init: bool,
        set_active: bool,
    ) -> Result<ProjectSummary, (StatusCode, String)> {
        self.open_or_mount_with_overrides(repo_path, auto_init, set_active, None, None)
            .await
    }

    pub async fn open_or_mount_with_overrides(
        &self,
        repo_path: PathBuf,
        auto_init: bool,
        set_active: bool,
        state_dir_override: Option<PathBuf>,
        workspaces_dir_override: Option<PathBuf>,
    ) -> Result<ProjectSummary, (StatusCode, String)> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "server is shutting down".to_string(),
            ));
        }
        if repo_path.as_os_str().is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                "repo_path must not be empty".to_string(),
            ));
        }

        // Fast-path: already mounted & not closing (serialized under lifecycle_lock).
        {
            let _life = self.lifecycle_lock.lock().await;
            if self.shutting_down.load(Ordering::SeqCst) {
                return Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    "server is shutting down".to_string(),
                ));
            }
            if let Some(existing) = self.get_mounted(&repo_path.to_string_lossy()).await {
                if set_active {
                    *self.active_repo.write().await = existing.repo_path.clone();
                }
                let active_key = self.active_repo.read().await.clone();
                return Ok(build_project_summary(&existing, &active_key).await);
            }
        }

        // Pre-check overlap on canonicalized existing path BEFORE creating any directories (F-05).
        let pre_canon = tokio::task::spawn_blocking({
            let rp = repo_path.clone();
            move || std::fs::canonicalize(&rp)
        })
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("canonicalize task failed: {e}"),
            )
        })?
        .map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                format!("failed to resolve repository '{}': {e}", repo_path.display()),
            )
        })?;
        let pre_key = pre_canon.to_string_lossy().to_string();

        // Refuse remounting a repository that is mid-close or quarantined from an unconfirmed stop (F-03).
        {
            if self.closing_paths.lock().await.contains(&pre_key) {
                return Err((
                    StatusCode::CONFLICT,
                    format!("repository '{pre_key}' is currently closing; retry shortly"),
                ));
            }
            if self.quarantined_paths.lock().await.contains(&pre_key) {
                return Err((
                    StatusCode::CONFLICT,
                    format!(
                        "repository '{pre_key}' is quarantined due to an unconfirmed worker stop during prior close"
                    ),
                ));
            }
        }

        self.check_storage_isolation(
            &pre_canon,
            state_dir_override.as_deref(),
            workspaces_dir_override.as_deref(),
        )
        .await?;

        let settings_snapshot = self.settings.read().await.clone();
        let max_concurrency = self
            .cli_overrides
            .max_concurrency
            .unwrap_or_else(|| settings_snapshot.max_concurrency.clamp(1, 8));
        let editor_bin = self
            .cli_overrides
            .editor
            .clone()
            .unwrap_or_else(|| {
                if !settings_snapshot.editor.trim().is_empty() {
                    settings_snapshot.editor.clone()
                } else if !self.editor_bin.trim().is_empty() {
                    self.editor_bin.clone()
                } else {
                    "code".to_string()
                }
            });

        // Validate Git readiness and resolve layout in spawn_blocking (outside lifecycle_lock so
        // shutdown never stalls behind slow git/FS init — F-04).
        let repo_for_init = pre_canon.clone();
        let (layout, canonical_key) = tokio::task::spawn_blocking(move || {
            ensure_git_repo_ready(&repo_for_init, auto_init)
                .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
            let layout = WorkspaceLayout::resolve(
                &repo_for_init,
                None,
                state_dir_override.as_deref(),
                workspaces_dir_override.as_deref(),
            )
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("failed to resolve ~/.tomo workspace layout: {e}"),
                )
            })?;
            let canonical_key = layout.canonical_repo.to_string_lossy().to_string();
            Ok::<_, (StatusCode, String)>((layout, canonical_key))
        })
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("repository readiness task failed: {e}"),
            )
        })??;

        // Re-check resolved state_dir/workspaces_dir overlaps before creating Kernel (F-05).
        self.check_storage_isolation(
            &layout.canonical_repo,
            Some(&layout.state_dir),
            Some(&layout.workspaces_dir),
        )
        .await?;

        if self.shutting_down.load(Ordering::SeqCst) {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "server is shutting down".to_string(),
            ));
        }

        let repo_id = self.next_repo_id.fetch_add(1, Ordering::SeqCst);
        let state_dir = layout.state_dir.clone();
        let workspaces_dir = layout.workspaces_dir.clone();
        let shared_permits = self.shared_permits.clone();

        let kernel = tokio::task::spawn_blocking(move || {
            Kernel::new_with_layout(
                RepoId(repo_id),
                &layout,
                CloneStrategy::CowLocalNoHardlinks,
                max_concurrency,
            )
            .map(|k| k.with_shared_permits(shared_permits))
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("failed to initialize TOMO kernel: {e}"),
                )
            })
        })
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("kernel initialization task failed: {e}"),
            )
        })??;

        // Atomically re-check shutdown, duplicate mount, closing/quarantine, and overlaps
        // under lifecycle_lock right before publishing (F-03 / F-04 / F-05).
        let _life = self.lifecycle_lock.lock().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "server is shutting down".to_string(),
            ));
        }
        if self.closing_paths.lock().await.contains(&canonical_key) {
            return Err((
                StatusCode::CONFLICT,
                format!("repository '{canonical_key}' is currently closing; retry shortly"),
            ));
        }
        if self.quarantined_paths.lock().await.contains(&canonical_key) {
            return Err((
                StatusCode::CONFLICT,
                format!(
                    "repository '{canonical_key}' is quarantined due to an unconfirmed worker stop during prior close"
                ),
            ));
        }
        if let Some(existing) = self.repos.read().await.get(&canonical_key).cloned() {
            if !existing.closing.load(Ordering::SeqCst) {
                if set_active {
                    *self.active_repo.write().await = existing.repo_path.clone();
                }
                let active_key = self.active_repo.read().await.clone();
                return Ok(build_project_summary(&existing, &active_key).await);
            }
        }
        self.check_storage_isolation(
            Path::new(&canonical_key),
            Some(&state_dir),
            Some(&workspaces_dir),
        )
        .await?;

        let default_branch = kernel.default_target_ref().0.clone();
        let name = Path::new(&canonical_key)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| canonical_key.clone());

        let closing = Arc::new(AtomicBool::new(false));
        let mut app_state = AppState::new_with_settings(
            kernel,
            (*self.session_token).clone(),
            self.bound_port,
            editor_bin,
            self.human_principal.clone(),
            settings_snapshot,
            self.settings_path.clone(),
        )
        .with_cli_overrides(self.cli_overrides.clone());
        if self.allow_tauri_origin {
            app_state = app_state.with_tauri_origin();
        }
        // Share exact daemon-wide Arcs for config/auth/CLIs, and wire per-repo `closing`
        // as `app_state.shutting_down` so closing one repo immediately halts all handles/WS/verifies
        // on that repo without poisoning other mounted repos (F-03).
        app_state.settings = self.settings.clone();
        app_state.settings_write_lock = self.settings_write_lock.clone();
        app_state.installed_clis = self.installed_clis.clone();
        app_state.detected_editors = self.detected_editors.clone();
        app_state.session_token = self.session_token.clone();
        app_state.schedules = self.schedules.clone();
        app_state.schedules_write_lock = self.schedules_write_lock.clone();
        app_state.schedules_path = self.schedules_path.clone();
        app_state.shutting_down = closing.clone();

        let pump_task = spawn_projector_pump(app_state.clone());
        let router = build_router(app_state.clone());
        let entry = Arc::new(RepoEntry {
            repo_id,
            repo_path: canonical_key.clone(),
            name,
            default_branch,
            state_dir,
            workspaces_dir,
            closing,
            state: app_state,
            router,
            pump_task: Mutex::new(Some(pump_task)),
        });

        {
            let mut repos = self.repos.write().await;
            repos.insert(canonical_key.clone(), entry.clone());
        }
        {
            let mut active = self.active_repo.write().await;
            if set_active || active.is_empty() {
                *active = canonical_key.clone();
            }
        }

        let active_key = self.active_repo.read().await.clone();
        Ok(build_project_summary(&entry, &active_key).await)
    }

    pub async fn select_active(&self, raw_repo_path: &str) -> Result<String, (StatusCode, String)> {
        let _life = self.lifecycle_lock.lock().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "server is shutting down".to_string(),
            ));
        }
        let Some(entry) = self.get_mounted(raw_repo_path).await else {
            return Err((
                StatusCode::NOT_FOUND,
                format!("repository is not mounted: {raw_repo_path}"),
            ));
        };
        if entry.closing.load(Ordering::SeqCst) {
            return Err((
                StatusCode::CONFLICT,
                format!("repository is closing: {}", entry.repo_path),
            ));
        }
        let mut active = self.active_repo.write().await;
        *active = entry.repo_path.clone();
        Ok(entry.repo_path.clone())
    }

    pub async fn close_repo(
        &self,
        raw_repo_path: &str,
        force: bool,
    ) -> Result<String, (StatusCode, String)> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "server is shutting down".to_string(),
            ));
        }

        // Phase 1 (under lifecycle_lock): flip `closing = true` BEFORE counting workers so no
        // surviving handle/router/WS can start new work concurrently (F-03 / F-04).
        let (target, next_active) = {
            let _life = self.lifecycle_lock.lock().await;
            if self.shutting_down.load(Ordering::SeqCst) {
                return Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    "server is shutting down".to_string(),
                ));
            }
            let target = self.get_mounted(raw_repo_path).await.ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    format!("repository is not mounted: {raw_repo_path}"),
                )
            })?;
            {
                let repos = self.repos.read().await;
                if repos.len() <= 1 {
                    return Err((
                        StatusCode::CONFLICT,
                        "cannot close the last remaining mounted repository".to_string(),
                    ));
                }
            }

            // Close admission FIRST, then synchronize with kernel mutex before inspecting workers
            // so any admission checking `shutting_down` inside `kernel.lock()` is mutually
            // exclusive with this worker census (F-03).
            target.closing.store(true, Ordering::SeqCst);
            {
                let _kernel_barrier = target.state.kernel.lock().await;
            }
            let running_workers = count_running_workers(&target.state).await;
            if running_workers > 0 && !force {
                target.closing.store(false, Ordering::SeqCst);
                return Err((
                    StatusCode::CONFLICT,
                    format!(
                        "repository '{}' has {running_workers} running worker(s); pass force=true to close",
                        target.repo_path
                    ),
                ));
            }

            self.closing_paths
                .lock()
                .await
                .insert(target.repo_path.clone());

            let next_active = {
                let mut repos = self.repos.write().await;
                repos.remove(&target.repo_path);
                let mut active = self.active_repo.write().await;
                if *active == target.repo_path {
                    *active = repos.keys().next().cloned().unwrap_or_default();
                }
                active.clone()
            };
            (target, next_active)
        };

        // Phase 2 (outside lifecycle_lock): ALWAYS drain accepted ops & abort projector pump so
        // no in-flight verification/driver/WS survives past close (F-03).
        target
            .state
            .shutdown_gracefully(SINGLE_REPO_CLOSE_TIMEOUT)
            .await;
        target.abort_pump().await;

        let has_quarantined = target
            .state
            .attempt_ops
            .lock()
            .map(|ops| {
                ops.values()
                    .any(|&st| st == AttemptOpState::UnknownQuarantined)
            })
            .unwrap_or(true);

        {
            let _life = self.lifecycle_lock.lock().await;
            self.closing_paths.lock().await.remove(&target.repo_path);
            if has_quarantined {
                self.quarantined_paths
                    .lock()
                    .await
                    .insert(target.repo_path.clone());
            }
        }

        Ok(next_active)
    }

    pub async fn list_project_summaries(&self) -> (String, Vec<ProjectSummary>) {
        let active_key = self.active_repo.read().await.clone();
        let entries: Vec<Arc<RepoEntry>> = {
            let repos = self.repos.read().await;
            repos
                .values()
                .filter(|e| !e.closing.load(Ordering::SeqCst))
                .cloned()
                .collect()
        };
        let mut summaries = Vec::with_capacity(entries.len());
        for entry in entries {
            summaries.push(build_project_summary(&entry, &active_key).await);
        }
        summaries.sort_by_key(|p| p.repo_id);
        (active_key, summaries)
    }

    /// Immediately flips daemon-wide and per-repo closing flags and cancels tracked scheduler tasks.
    pub fn signal_shutdown_immediate(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        if let Ok(repos) = self.repos.try_read() {
            for entry in repos.values() {
                entry.closing.store(true, Ordering::SeqCst);
            }
        }
        if let Ok(mut tasks) = self.scheduler_child_tasks.try_lock() {
            for handle in tasks.drain(..) {
                handle.abort();
            }
        }
    }

    /// Concurrently drains all mounted repositories within `budget`, cancels tracked scheduler
    /// child tasks, and aborts all projector pumps (F-03 / F-04 / F-11).
    pub async fn shutdown_all(&self, budget: Duration) {
        self.shutting_down.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + budget;

        // Abort and join any in-flight background cron execution tasks.
        let child_tasks: Vec<tokio::task::JoinHandle<()>> = {
            let mut tasks = self.scheduler_child_tasks.lock().await;
            tasks.drain(..).collect()
        };
        for handle in child_tasks {
            handle.abort();
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(250));
            let _ = tokio::time::timeout(remaining, handle).await;
        }

        // Acquire lifecycle_lock to atomically mark every mounted repo closing and drain the map.
        let entries: Vec<Arc<RepoEntry>> = {
            let _life = self.lifecycle_lock.lock().await;
            let mut repos = self.repos.write().await;
            for entry in repos.values() {
                entry.closing.store(true, Ordering::SeqCst);
            }
            let drained: Vec<Arc<RepoEntry>> = repos.values().cloned().collect();
            repos.clear();
            self.active_repo.write().await.clear();
            drained
        };

        let mut join_set = tokio::task::JoinSet::new();
        for entry in entries {
            let per_repo_budget = deadline.saturating_duration_since(Instant::now());
            join_set.spawn(async move {
                entry.state.shutdown_gracefully(per_repo_budget).await;
                entry.abort_pump().await;
            });
        }

        while !join_set.is_empty() {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                join_set.abort_all();
                break;
            };
            if tokio::time::timeout(remaining, join_set.join_next())
                .await
                .is_err()
            {
                join_set.abort_all();
                break;
            }
        }
    }

    pub fn force_abort_nonblocking(&self) {
        self.signal_shutdown_immediate();
        if let Ok(repos) = self.repos.try_read() {
            for entry in repos.values() {
                entry.closing.store(true, Ordering::SeqCst);
                entry.abort_pump_nonblocking();
            }
        }
    }
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn verify_host_and_origin(
    headers: &HeaderMap,
    bound_port: u16,
    allow_tauri_origin: bool,
) -> Result<(), (StatusCode, String)> {
    // F-10: Require an explicit loopback Host header matching bound_port (matches server.rs).
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let allowed_hosts = [
        format!("127.0.0.1:{bound_port}"),
        format!("localhost:{bound_port}"),
    ];
    if !allowed_hosts.iter().any(|h| h == host) {
        return Err((
            StatusCode::FORBIDDEN,
            "Host header rejected (DNS rebinding guard)".to_string(),
        ));
    }

    // F-10: When Origin header is supplied, reject malformed/non-UTF-8 or foreign origins.
    if let Some(origin_val) = headers.get(header::ORIGIN) {
        let Ok(origin) = origin_val.to_str() else {
            return Err((
                StatusCode::FORBIDDEN,
                "Malformed Origin header rejected (CSRF guard)".to_string(),
            ));
        };
        let allowed_origins = [
            format!("http://127.0.0.1:{bound_port}"),
            format!("http://localhost:{bound_port}"),
        ];
        let allowed = allowed_origins.iter().any(|o| o == origin)
            || (allow_tauri_origin && TAURI_ALLOWED_ORIGINS.contains(&origin));
        if !allowed {
            return Err((
                StatusCode::FORBIDDEN,
                "Origin header rejected (CSRF guard)".to_string(),
            ));
        }
    }

    Ok(())
}

pub fn verify_pool_arbiter_request(
    headers: &HeaderMap,
    pool: &RepoPool,
) -> Result<(), (StatusCode, String)> {
    verify_host_and_origin(headers, pool.bound_port, pool.allow_tauri_origin)?;

    let provided = headers
        .get("x-ade-arbiter-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let expected = pool.session_token.as_str();
    if provided.is_empty()
        || expected.is_empty()
        || !constant_time_eq(provided.as_bytes(), expected.as_bytes())
    {
        return Err((
            StatusCode::UNAUTHORIZED,
            "Missing or invalid X-ADE-Arbiter-Token".to_string(),
        ));
    }
    Ok(())
}

/// Validates Host and Origin on WebSocket upgrade requests (F-07).
pub fn verify_pool_ws_request(
    headers: &HeaderMap,
    pool: &RepoPool,
) -> Result<(), (StatusCode, String)> {
    verify_host_and_origin(headers, pool.bound_port, pool.allow_tauri_origin)
}

/// Reads `default_repo_path` from `BotProfile` safely via JSON.
pub fn bot_default_repo_path(bot: &BotProfile) -> Option<String> {
    serde_json::to_value(bot).ok().and_then(|v| {
        v.get("default_repo_path")?
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    })
}

/// Reads `allowed_repo_paths` from `BotProfile` safely via JSON.
pub fn bot_allowed_repo_paths(bot: &BotProfile) -> Vec<String> {
    serde_json::to_value(bot)
        .ok()
        .and_then(|v| v.get("allowed_repo_paths")?.as_array().cloned())
        .map(|arr| {
            arr.into_iter()
                .filter_map(|item| {
                    item.as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn canonical_path_eq(a: &Path, b: &Path) -> bool {
    let ca = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let cb = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    // Exact canonical path comparison so case-sensitive volumes on macOS never conflate distinct repos (F-02).
    ca == cb
}

/// Enforces `BotProfile.allowed_repo_paths` against a canonical repository path (F-02).
/// Empty `allowed_repo_paths` allows all mounted repositories; non-empty restricts to exact canonical matches.
pub fn check_bot_repo_allowed(bot: &BotProfile, canonical_repo: &str) -> Result<(), String> {
    let allowed = bot_allowed_repo_paths(bot);
    if allowed.is_empty() {
        return Ok(());
    }
    let target = Path::new(canonical_repo);
    if allowed
        .iter()
        .any(|entry| canonical_path_eq(Path::new(entry), target))
    {
        Ok(())
    } else {
        Err(format!(
            "bot '{}' is not allowed to execute in repository '{}'",
            bot.id, canonical_repo
        ))
    }
}

async fn count_running_workers(state: &AppState) -> usize {
    let mut active: BTreeSet<u64> = BTreeSet::new();
    if let Ok(ops) = state.attempt_ops.lock() {
        for (&AttemptId(aid), &st) in ops.iter() {
            if !matches!(st, AttemptOpState::Idle | AttemptOpState::UnknownQuarantined) {
                active.insert(aid);
            }
        }
    }
    {
        let drivers = state.drivers.lock().await;
        for &AttemptId(aid) in drivers.keys() {
            active.insert(aid);
        }
    }
    {
        let reviewers = state.review_drivers.lock().await;
        for &AttemptId(aid) in reviewers.keys() {
            active.insert(aid);
        }
    }
    {
        let reviews = state.active_reviews.lock().await;
        for &aid in reviews.iter() {
            active.insert(aid);
        }
    }
    active.len()
}

async fn build_project_summary(entry: &RepoEntry, active_key: &str) -> ProjectSummary {
    let running_workers = count_running_workers(&entry.state).await;
    let waiting_human_count = {
        let views = entry.state.views.read().await;
        views.inbox.pending_items().len()
    };
    let work_item_count = {
        let k = entry.state.kernel.lock().await;
        k.work_items.len()
    };
    ProjectSummary {
        repo_id: entry.repo_id,
        repo_path: entry.repo_path.clone(),
        name: entry.name.clone(),
        default_branch: entry.default_branch.clone(),
        active: entry.repo_path == active_key,
        running_workers,
        waiting_human_count,
        work_item_count,
    }
}

fn matched_tauri_origin(headers: &HeaderMap) -> Option<&'static str> {
    let raw = headers.get(header::ORIGIN)?.to_str().ok()?;
    TAURI_ALLOWED_ORIGINS
        .iter()
        .copied()
        .find(|&allowed| allowed == raw)
}

async fn pool_tauri_cors_middleware(req: Request, next: Next) -> Response {
    let allowed_origin = matched_tauri_origin(req.headers());
    if req.method() == Method::OPTIONS {
        if let Some(origin) = allowed_origin {
            let mut resp = StatusCode::NO_CONTENT.into_response();
            let hdrs = resp.headers_mut();
            hdrs.insert(
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static(origin),
            );
            // F-19: Include X-TOMO-Filename alongside X-TOMO-Repo for desktop attachment uploads.
            hdrs.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static(
                    "Content-Type, X-ADE-Arbiter-Token, X-TOMO-Repo, X-TOMO-Filename, X-Tomo-Repo-Instance, X-Tomo-Mount-Gen",
                ),
            );
            hdrs.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET, POST, PUT, DELETE, OPTIONS"),
            );
            hdrs.insert(header::VARY, HeaderValue::from_static("Origin"));
            return resp;
        }
        return next.run(req).await;
    }

    let mut resp = next.run(req).await;
    if let Some(origin) = allowed_origin {
        let hdrs = resp.headers_mut();
        hdrs.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static(origin),
        );
        if let Some(existing) = hdrs.get(header::VARY).and_then(|v| v.to_str().ok()) {
            if !existing
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case("origin"))
            {
                if let Ok(val) = HeaderValue::from_str(&format!("{existing}, Origin")) {
                    hdrs.insert(header::VARY, val);
                }
            }
        } else {
            hdrs.insert(header::VARY, HeaderValue::from_static("Origin"));
        }
    }
    resp
}

fn percent_decode_strict(input: &str, plus_as_space: bool) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                if i + 2 >= bytes.len() {
                    return Err("incomplete percent-encoding".to_string());
                }
                let hi = (bytes[i + 1] as char)
                    .to_digit(16)
                    .ok_or_else(|| "invalid hex in percent-encoding".to_string())?;
                let lo = (bytes[i + 2] as char)
                    .to_digit(16)
                    .ok_or_else(|| "invalid hex in percent-encoding".to_string())?;
                out.push(((hi << 4) | lo) as u8);
                i += 3;
            }
            b'+' if plus_as_space => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| "invalid UTF-8 in percent-encoded value".to_string())
}

fn percent_decode(input: &str) -> Result<String, String> {
    percent_decode_strict(input, true)
}

fn extract_repo_query_param(uri: &Uri) -> Result<Option<String>, (StatusCode, String)> {
    let Some(query) = uri.query() else {
        return Ok(None);
    };
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        if k == "repo" {
            let decoded = percent_decode(v).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
            if !decoded.is_empty() {
                return Ok(Some(decoded));
            }
        }
    }
    Ok(None)
}

fn is_chat_channel_message_post(method: &Method, path: &str) -> bool {
    *method == Method::POST
        && path.starts_with("/api/v1/chat/channels/")
        && path.ends_with("/messages")
}

fn extract_bot_dm_message_id(method: &Method, path: &str) -> Option<String> {
    if !is_chat_channel_message_post(method, path) {
        return None;
    }
    let rest = path.strip_prefix("/api/v1/chat/channels/")?;
    let channel = rest.strip_suffix("/messages")?;
    let decoded = percent_decode(channel).ok()?;
    let bot_id = decoded.strip_prefix("bot:")?.trim();
    if bot_id.is_empty() {
        None
    } else {
        Some(bot_id.to_string())
    }
}

fn header_has_non_empty_repo(headers: &HeaderMap) -> bool {
    headers
        .get("x-tomo-repo")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| !s.is_empty())
}

fn is_json_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/json"))
}

async fn resolve_target_repo(
    pool: &RepoPool,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Arc<RepoEntry>, (StatusCode, String)> {
    resolve_target_repo_with_body_hint(pool, method, uri, headers, None).await
}

async fn resolve_target_repo_with_body_hint(
    pool: &RepoPool,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body_repo_path: Option<&str>,
) -> Result<Arc<RepoEntry>, (StatusCode, String)> {
    if pool.shutting_down.load(Ordering::SeqCst) {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "server is shutting down".to_string(),
        ));
    }

    let dm_bot_id = extract_bot_dm_message_id(method, uri.path());

    // 1) Explicit X-TOMO-Repo header (F-28: percent-decoded for Unicode paths; 400 on malformed, 404 if unmounted).
    let entry = if let Some(raw_hdr) = headers.get("x-tomo-repo") {
        let raw_str = raw_hdr.to_str().map_err(|_| {
            (
                StatusCode::BAD_REQUEST,
                "invalid X-TOMO-Repo header encoding".to_string(),
            )
        })?;
        if !raw_str.is_empty() {
            let decoded = percent_decode_strict(raw_str, false).map_err(|e| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("malformed percent-encoding in X-TOMO-Repo header: {e}"),
                )
            })?;
            pool.get_mounted(&decoded).await.ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    format!("repository specified in X-TOMO-Repo is not mounted: {decoded}"),
                )
            })?
        } else {
            resolve_non_header_target(pool, uri, dm_bot_id.as_deref(), body_repo_path).await?
        }
    } else {
        resolve_non_header_target(pool, uri, dm_bot_id.as_deref(), body_repo_path).await?
    };

    if entry.closing.load(Ordering::SeqCst) || pool.shutting_down.load(Ordering::SeqCst) {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "target repository is closing or server is shutting down".to_string(),
        ));
    }

    // F-02: Enforce BotProfile.allowed_repo_paths for bot DM message dispatches.
    if let Some(ref bot_id) = dm_bot_id {
        let bot_opt = {
            let settings = pool.settings.read().await;
            settings.bots.iter().find(|b| b.id == *bot_id).cloned()
        };
        if let Some(bot) = bot_opt {
            if let Err(reason) = check_bot_repo_allowed(&bot, &entry.repo_path) {
                return Err((StatusCode::FORBIDDEN, reason));
            }
        }
    }

    Ok(entry)
}

async fn resolve_non_header_target(
    pool: &RepoPool,
    uri: &Uri,
    dm_bot_id: Option<&str>,
    body_repo_path: Option<&str>,
) -> Result<Arc<RepoEntry>, (StatusCode, String)> {
    // 2) Explicit ?repo= query param — reject non-mounted explicit query with 404 (F-01).
    if let Some(query_repo) = extract_repo_query_param(uri)? {
        return pool.get_mounted(&query_repo).await.ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                format!("repository specified in ?repo= is not mounted: {query_repo}"),
            )
        });
    }

    // 2b) F-01: Explicit JSON body `repo_path` on POST /api/v1/chat/channels/{ch}/messages —
    // reject non-mounted explicit body target with 404 (NEVER silently fall back!).
    if let Some(body_repo) = body_repo_path {
        return pool.get_mounted(body_repo).await.ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                format!("repository specified in request body repo_path is not mounted: {body_repo}"),
            )
        });
    }

    // 3) For POST /api/v1/chat/channels/bot:<id>/messages, check bot's default_repo_path.
    // F-01: If configured and NOT mounted, return explicit 409 Conflict — NEVER silently fall back!
    if let Some(bot_id) = dm_bot_id {
        let default_repo = {
            let settings = pool.settings.read().await;
            settings
                .bots
                .iter()
                .find(|b| b.id == bot_id)
                .and_then(bot_default_repo_path)
        };
        if let Some(bot_repo) = default_repo {
            return pool.get_mounted(&bot_repo).await.ok_or_else(|| {
                (
                    StatusCode::CONFLICT,
                    format!(
                        "bot '{bot_id}' default_repo_path is not mounted: {bot_repo}"
                    ),
                )
            });
        }
    }

    // 4) Fallback to pool.active_repo ONLY when target is genuinely unspecified.
    let active_key = pool.active_repo.read().await.clone();
    if let Some(entry) = pool.repos.read().await.get(&active_key).cloned() {
        if !entry.closing.load(Ordering::SeqCst) {
            return Ok(entry);
        }
    }

    Err((
        StatusCode::SERVICE_UNAVAILABLE,
        "no repository is currently mounted".to_string(),
    ))
}

async fn list_projects(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
) -> Result<Json<ProjectsListResponse>, (StatusCode, String)> {
    verify_pool_arbiter_request(&headers, &pool)?;
    let (active_repo_path, projects) = pool.list_project_summaries().await;
    Ok(Json(ProjectsListResponse {
        active_repo_path,
        projects,
    }))
}

/// Expands a leading `~` or `~/` using `HOME` and resolves the default projects root.
pub fn resolve_projects_root(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    let effective = if trimmed.is_empty() {
        "~/TomoProjects"
    } else {
        trimmed
    };
    if let Some(rest) = effective.strip_prefix("~/") {
        let home = std::env::var_os("HOME")
            .ok_or_else(|| "HOME environment variable is not set".to_string())?;
        return Ok(PathBuf::from(home).join(rest));
    }
    if effective == "~" {
        let home = std::env::var_os("HOME")
            .ok_or_else(|| "HOME environment variable is not set".to_string())?;
        return Ok(PathBuf::from(home).join("TomoProjects"));
    }
    let p = PathBuf::from(effective);
    if !p.is_absolute() {
        return Err("default_projects_root must be an absolute path or start with ~/".into());
    }
    Ok(p)
}

/// Sanitizes a human project name into a single safe directory segment (letters, digits, `-`, `_`).
pub fn sanitize_project_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
            prev_dash = ch == '-';
        } else if (ch.is_whitespace() || ch == '.') && !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.chars().count() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches(['-', '_']).to_string();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "new-project".to_string()
    } else {
        trimmed
    }
}

/// Creates a brand-new project directory strictly under `root_raw`, auto-suffixing on collisions
/// (`-2`, `-3`, ...), rejecting any symlinked ancestor component, and NEVER overwriting existing dirs.
pub fn create_project_directory_safe(root_raw: &str, name: &str) -> Result<(String, PathBuf), String> {
    let root = resolve_projects_root(root_raw)?;
    // Reject symlinked components anywhere along `root` (prevents ~/link/projects escape).
    let mut cur = PathBuf::new();
    for comp in root.components() {
        cur.push(comp);
        if matches!(comp, std::path::Component::RootDir) {
            continue;
        }
        if let Ok(meta) = std::fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "refusing to create project through symlink '{}'",
                    cur.display()
                ));
            }
        }
    }
    std::fs::create_dir_all(&root)
        .map_err(|e| format!("failed to create projects root '{}': {e}", root.display()))?;
    let slug = sanitize_project_slug(name);
    for idx in 1..=99u32 {
        let dir_name = if idx == 1 {
            slug.clone()
        } else {
            format!("{slug}-{idx}")
        };
        let candidate = root.join(&dir_name);
        if std::fs::symlink_metadata(&candidate).is_ok() {
            continue;
        }
        std::fs::create_dir(&candidate)
            .map_err(|e| format!("failed to create project dir '{}': {e}", candidate.display()))?;
        return Ok((dir_name, candidate));
    }
    Err(format!("too many existing projects matching '{slug}'"))
}

#[derive(Debug, Deserialize)]
struct CreateProjectRequest {
    name: String,
    #[serde(default = "default_true")]
    set_active: bool,
}

async fn create_project(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<CreateProjectRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_pool_arbiter_request(&headers, &pool)?;
    let root_raw = crate::settings::load_settings(&pool.settings_path).default_projects_root;
    let (dir_name, target_dir) = create_project_directory_safe(&root_raw, &req.name)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    // Initialize child git repo FIRST so open_or_mount never touches an enclosing parent repo.
    ade_workspace::run_safe_git(
        &target_dir,
        ade_proto::GitOpClass::WorktreeLocal,
        &["init", "-b", "main"],
    )
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("git init failed: {e}")))?;
    let opened = pool
        .open_or_mount(target_dir.clone(), false, req.set_active)
        .await?;
    let (active_repo_path, projects) = pool.list_project_summaries().await;
    Ok(Json(serde_json::json!({
        "ok": true,
        "name": dir_name,
        "repo_path": target_dir.to_string_lossy().to_string(),
        "opened": opened,
        "active_repo_path": active_repo_path,
        "projects": projects,
    })))
}

async fn open_project(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<OpenProjectRequest>,
) -> Result<Json<OpenProjectResponse>, (StatusCode, String)> {
    verify_pool_arbiter_request(&headers, &pool)?;
    let opened = pool
        .open_or_mount(PathBuf::from(&req.repo_path), req.auto_init, req.set_active)
        .await?;
    let (active_repo_path, projects) = pool.list_project_summaries().await;
    Ok(Json(OpenProjectResponse {
        opened,
        active_repo_path,
        projects,
    }))
}

async fn select_project(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<SelectProjectRequest>,
) -> Result<Json<ProjectsListResponse>, (StatusCode, String)> {
    verify_pool_arbiter_request(&headers, &pool)?;
    pool.select_active(&req.repo_path).await?;
    let (active_repo_path, projects) = pool.list_project_summaries().await;
    Ok(Json(ProjectsListResponse {
        active_repo_path,
        projects,
    }))
}

async fn close_project(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<CloseProjectRequest>,
) -> Result<Json<ProjectsListResponse>, (StatusCode, String)> {
    verify_pool_arbiter_request(&headers, &pool)?;
    pool.close_repo(&req.repo_path, req.force).await?;
    let (active_repo_path, projects) = pool.list_project_summaries().await;
    Ok(Json(ProjectsListResponse {
        active_repo_path,
        projects,
    }))
}

async fn query_inbox_unified(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
) -> Result<Json<UnifiedInboxResponse>, (StatusCode, String)> {
    verify_pool_arbiter_request(&headers, &pool)?;
    let entries: Vec<Arc<RepoEntry>> = {
        let repos = pool.repos.read().await;
        repos
            .values()
            .filter(|e| !e.closing.load(Ordering::SeqCst))
            .cloned()
            .collect()
    };

    let mut items = Vec::new();
    for entry in entries {
        let pending_items: Vec<ade_projector::InboxItem> = {
            let views = entry.state.views.read().await;
            let (_, snap) = views.inbox.snapshot();
            snap.items
                .into_values()
                .filter(|item| !item.resolved)
                .collect()
        };
        if pending_items.is_empty() {
            continue;
        }

        let meta_map = entry.state.attempt_meta.read().await.clone();
        let (work_titles, event_timestamps) = {
            let k = entry.state.kernel.lock().await;
            let titles: BTreeMap<u64, String> = k
                .work_items
                .iter()
                .map(|(&WorkItemId(id), wi)| (id, wi.title.clone()))
                .collect();
            let ts: BTreeMap<u64, u64> = k
                .event_log()
                .iter()
                .map(|ev| (ev.seq_id, ev.timestamp_ms))
                .collect();
            (titles, ts)
        };

        for item in pending_items {
            let attempt_id = item.attention.attempt_id.map(|a| a.0).unwrap_or(0);
            let work_item_id = item.attention.work_item_id.map(|w| w.0).unwrap_or(0);
            let meta = meta_map.get(&attempt_id);
            let title = meta
                .map(|m| m.title.clone())
                .filter(|t| !t.is_empty())
                .or_else(|| work_titles.get(&work_item_id).cloned())
                .unwrap_or_else(|| item.attention.summary.clone());
            let bot_id = meta.and_then(|m| m.bot_id.clone());
            let updated_at_ms = meta
                .map(|m| m.updated_at_ms)
                .filter(|&t| t > 0)
                .or_else(|| event_timestamps.get(&item.raised_seq).copied())
                .unwrap_or(0);
            items.push(UnifiedInboxItem {
                repo_id: entry.repo_id,
                repo_path: entry.repo_path.clone(),
                repo_name: entry.name.clone(),
                attempt_id,
                work_item_id,
                title,
                bot_id,
                reason: format!("{:?}", item.attention.reason),
                summary: item.attention.summary,
                updated_at_ms,
            });
        }
    }

    items.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| a.repo_id.cmp(&b.repo_id))
            .then_with(|| a.work_item_id.cmp(&b.work_item_id))
            .then_with(|| a.attempt_id.cmp(&b.attempt_id))
    });

    let total_waiting = items.len();
    Ok(Json(UnifiedInboxResponse {
        total_waiting,
        items,
    }))
}

async fn ws_readonly_pool(
    State(pool): State<RepoPool>,
    req: Request,
) -> Result<Response, (StatusCode, String)> {
    let (mut parts, _body) = req.into_parts();
    // F-07: Validate Host and Origin strictly BEFORE extracting WebSocketUpgrade!
    verify_pool_ws_request(&parts.headers, &pool)?;
    let entry = resolve_target_repo(&pool, &Method::GET, &parts.uri, &parts.headers).await?;
    let ws = WebSocketUpgrade::from_request_parts(&mut parts, &())
        .await
        .map_err(|rej| (rej.status(), rej.body_text()))?;
    let target_state = entry.state.clone();
    let pool_shutdown = pool.shutting_down.clone();
    Ok(ws
        .on_upgrade(move |socket| handle_ws_readonly_pool(socket, target_state, pool_shutdown))
        .into_response())
}

async fn handle_ws_readonly_pool(
    mut socket: WebSocket,
    state: AppState,
    pool_shutdown: Arc<AtomicBool>,
) {
    let mut last_sent_cursor = 0u64;
    let mut last_sent_log_ver = 0u64;
    let mut interval = tokio::time::interval(Duration::from_millis(80));
    let mut chat_rx = state.chat_events.subscribe();
    loop {
        if state.shutting_down.load(Ordering::SeqCst) || pool_shutdown.load(Ordering::SeqCst) {
            break;
        }
        tokio::select! {
            chat_ev = chat_rx.recv() => {
                if state.shutting_down.load(Ordering::SeqCst) || pool_shutdown.load(Ordering::SeqCst) {
                    break;
                }
                match chat_ev {
                    ev @ (Ok(_) | Err(broadcast::error::RecvError::Lagged(_))) => {
                        let msg = serde_json::json!({
                            "type": "chat_updated",
                            "settings": ev.as_deref().ok() == Some(crate::server::SETTINGS_EVENT),
                        });
                        if socket.send(Message::Text(msg.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => {}
                }
            }
            _ = interval.tick() => {
                if state.shutting_down.load(Ordering::SeqCst) || pool_shutdown.load(Ordering::SeqCst) {
                    break;
                }
                let (cursor, inbox_pending) = {
                    let views = state.views.read().await;
                    let (c, inbox) = views.inbox.snapshot();
                    (c, inbox.items.values().filter(|i| !i.resolved).count())
                };
                let log_ver = state.log_version.load(Ordering::SeqCst);
                if cursor > last_sent_cursor {
                    let msg = serde_json::json!({
                        "projector_version": ArbiterInboxProjector::PROJECTOR_VERSION,
                        "from_cursor_exclusive": last_sent_cursor,
                        "to_cursor_inclusive": cursor,
                        "inbox_pending": inbox_pending,
                    });
                    if socket.send(Message::Text(msg.to_string().into())).await.is_err() {
                        break;
                    }
                    last_sent_cursor = cursor;
                    last_sent_log_ver = log_ver;
                } else if last_sent_cursor > 0 && log_ver > last_sent_log_ver {
                    let msg = serde_json::json!({
                        "kind": "log_update",
                        "log_version": log_ver,
                        "to_cursor_inclusive": cursor,
                    });
                    if socket.send(Message::Text(msg.to_string().into())).await.is_err() {
                        break;
                    }
                    last_sent_log_ver = log_ver;
                }
            }
        }
    }
}

async fn route_to_repo_fallback(State(pool): State<RepoPool>, req: Request) -> Response {
    // F-01: For POST /api/v1/chat/channels/{ch}/messages with JSON body and no explicit
    // X-TOMO-Repo header or ?repo= query param, inspect optional JSON `repo_path` (<= 256 KiB)
    // and preserve body bytes cleanly for downstream handler.
    let inspect_chat_body = is_chat_channel_message_post(req.method(), req.uri().path())
        && !header_has_non_empty_repo(req.headers())
        && matches!(extract_repo_query_param(req.uri()), Ok(None))
        && is_json_content_type(req.headers());

    let (req, body_repo_path) = if inspect_chat_body {
        let (parts, body) = req.into_parts();
        let bytes = match to_bytes(body, MAX_CHAT_ROUTE_INSPECT_BODY_BYTES).await {
            Ok(b) => b,
            Err(_) => {
                return (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "chat message request body exceeds 256 KiB routing inspection limit",
                )
                    .into_response();
            }
        };
        let hint = serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|v| {
                v.get("repo_path")?
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            });
        (Request::from_parts(parts, Body::from(bytes)), hint)
    } else {
        (req, None)
    };

    let entry = match resolve_target_repo_with_body_hint(
        &pool,
        req.method(),
        req.uri(),
        req.headers(),
        body_repo_path.as_deref(),
    )
    .await
    {
        Ok(entry) => entry,
        Err((status, msg)) => return (status, msg).into_response(),
    };
    if entry.closing.load(Ordering::SeqCst) || pool.shutting_down.load(Ordering::SeqCst) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "target repository is closing or server is shutting down",
        )
            .into_response();
    }
    match entry.router.clone().oneshot(req).await {
        Ok(resp) => resp,
        Err(never) => match never {},
    }
}

async fn create_scratch_workspace_pool(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<crate::server::scratch_workspace::CreateScratchWorkspaceRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_pool_arbiter_request(&headers, &pool)?;
    let (target_dir, branch, date_dir, slug) =
        crate::server::scratch_workspace::create_managed_scratch_workspace(&req.title, None)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let opened = pool
        .open_or_mount(target_dir.clone(), false, true)
        .await?;
    let (active_repo_path, projects) = pool.list_project_summaries().await;
    Ok(Json(serde_json::json!({
        "ok": true,
        "repo_path": target_dir.to_string_lossy().to_string(),
        "branch": branch,
        "date_dir": date_dir,
        "slug": slug,
        "opened": opened,
        "active_repo_path": active_repo_path,
        "projects": projects,
    })))
}

static TEAM_BRIDGE_PORT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();

/// Port of the team-tool listener of this process, once it runs.
pub fn team_bridge_port() -> Option<u16> {
    TEAM_BRIDGE_PORT.get().copied()
}

const TEAM_BRIDGE_PREFIX: &str = "/api/v1/internal/";

/// Serves the per-turn team tools, and nothing else, on a loopback port of their own. Sandboxed
/// turns may reach this port while the main port, with the user's commands, stays blocked. Every
/// request still needs the 256-bit token of a running turn.
pub async fn serve_team_bridge(pool: RepoPool) -> std::io::Result<u16> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let main_port = pool.bound_port;
    let router = build_pool_router(pool).layer(middleware::from_fn(
        move |mut req: Request, next: middleware::Next| async move {
            let expected = format!("127.0.0.1:{port}");
            let host_ok = req
                .headers()
                .get(header::HOST)
                .is_some_and(|h| h.as_bytes() == expected.as_bytes());
            if !host_ok || !req.uri().path().starts_with(TEAM_BRIDGE_PREFIX) {
                return StatusCode::NOT_FOUND.into_response();
            }
            if let Ok(host) = format!("127.0.0.1:{main_port}").parse() {
                req.headers_mut().insert(header::HOST, host);
            }
            next.run(req).await
        },
    ));
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, router).await {
            tracing::error!(error = %e, "team tool listener stopped");
        }
    });
    let _ = TEAM_BRIDGE_PORT.set(port);
    Ok(port)
}

pub fn build_pool_router(pool: RepoPool) -> Router {
    let allow_tauri_origin = pool.allow_tauri_origin;
    let router = Router::new()
        // Multi-Repo Project Management & Unified Inbox
        .route("/api/v1/projects", get(list_projects))
        .route("/api/v1/projects/create", post(create_project))
        .route(
            "/api/v1/arbiter/scratch-workspace",
            post(create_scratch_workspace_pool),
        )
        .route("/api/v1/projects/open", post(open_project))
        .route("/api/v1/projects/select", post(select_project))
        .route("/api/v1/projects/close", post(close_project))
        .route("/api/v1/query/inbox/unified", get(query_inbox_unified))
        // Resident Backend Cron Schedules
        .route(
            "/api/v1/schedules",
            get(scheduler::list_schedules).post(scheduler::create_schedule),
        )
        .route(
            "/api/v1/schedules/{id}",
            put(scheduler::update_schedule).delete(scheduler::delete_schedule),
        )
        .route(
            "/api/v1/schedules/{id}/run-now",
            post(scheduler::run_schedule_now),
        )
        // WebSocket upgrade handled directly on the pool router
        .route("/ws/readonly", get(ws_readonly_pool))
        // Everything else routed to resolved RepoEntry router
        .fallback(route_to_repo_fallback)
        .with_state(pool);

    if allow_tauri_origin {
        router.layer(middleware::from_fn(pool_tauri_cors_middleware))
    } else {
        router
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ade_proto::{
        AttentionRequired, EventEnvelope, KernelDomainEvent, Principal, RequestId, SpanId,
        TargetRef, TrustLevel, WaitReason,
    };
    use axum::body::{to_bytes, Body};
    use tempfile::TempDir;

    fn init_temp_git_repo(dir: &Path) {
        std::fs::create_dir_all(dir).expect("mkdir repo");
        ade_workspace::run_safe_git(
            dir,
            ade_proto::GitOpClass::WorktreeLocal,
            &["init", "-b", "main"],
        )
        .expect("git init");
        ade_workspace::run_safe_git(
            dir,
            ade_proto::GitOpClass::WorktreeLocal,
            &["config", "user.email", "test@tomo.local"],
        )
        .expect("git config email");
        ade_workspace::run_safe_git(
            dir,
            ade_proto::GitOpClass::WorktreeLocal,
            &["config", "user.name", "Tomo Test"],
        )
        .expect("git config name");
        std::fs::write(dir.join("README.md"), "# test\n").expect("write readme");
        ade_workspace::run_safe_git(dir, ade_proto::GitOpClass::WorktreeLocal, &["add", "."])
            .expect("git add");
        ade_workspace::run_safe_git(
            dir,
            ade_proto::GitOpClass::WorktreeLocal,
            &["commit", "-m", "init"],
        )
        .expect("git commit");
    }

    async fn setup_test_pool(tmp: &TempDir) -> (RepoPool, PathBuf, PathBuf) {
        let repo1 = tmp.path().join("repo-alpha");
        let repo2 = tmp.path().join("repo-beta");
        init_temp_git_repo(&repo1);
        init_temp_git_repo(&repo2);

        let settings_path = tmp.path().join("config").join("settings.json");
        let pool = RepoPool::new(
            "test-token-123456".to_string(),
            43210,
            "code".to_string(),
            "local-human".to_string(),
            UserSettings::default(),
            settings_path,
        )
        .with_tauri_origin();

        pool.open_or_mount_with_overrides(
            repo1.clone(),
            false,
            true,
            Some(tmp.path().join("state-1")),
            Some(tmp.path().join("ws-1")),
        )
        .await
        .expect("mount repo1");

        pool.open_or_mount_with_overrides(
            repo2.clone(),
            false,
            false,
            Some(tmp.path().join("state-2")),
            Some(tmp.path().join("ws-2")),
        )
        .await
        .expect("mount repo2");

        let c1 = std::fs::canonicalize(&repo1).unwrap();
        let c2 = std::fs::canonicalize(&repo2).unwrap();
        (pool, c1, c2)
    }

    #[tokio::test]
    async fn multi_repo_mount_select_close_and_last_repo_guard() {
        let tmp = TempDir::new().expect("tempdir");
        let (pool, repo1, repo2) = setup_test_pool(&tmp).await;
        let app = build_pool_router(pool.clone());

        // Verify shared Arc pointers across mounted repos & isolated per-repo closing flag (F-03).
        let e1 = pool.get_mounted(&repo1.to_string_lossy()).await.unwrap();
        let e2 = pool.get_mounted(&repo2.to_string_lossy()).await.unwrap();
        assert!(Arc::ptr_eq(&e1.state.settings, &e2.state.settings));
        assert!(Arc::ptr_eq(
            &e1.state.settings_write_lock,
            &e2.state.settings_write_lock
        ));
        assert!(Arc::ptr_eq(
            &e1.state.installed_clis,
            &e2.state.installed_clis
        ));
        assert!(Arc::ptr_eq(
            &e1.state.detected_editors,
            &e2.state.detected_editors
        ));
        assert!(Arc::ptr_eq(
            &e1.state.session_token,
            &e2.state.session_token
        ));
        assert!(Arc::ptr_eq(&e1.state.shutting_down, &e1.closing));
        assert!(!Arc::ptr_eq(&e1.state.shutting_down, &e2.state.shutting_down));

        // F-07 / F-10: GET /api/v1/projects requires auth AND Host header.
        let no_auth = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/projects")
                    .header("host", "127.0.0.1:43210")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(no_auth.status(), StatusCode::UNAUTHORIZED);

        let no_host = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/projects")
                    .header("x-ade-arbiter-token", "test-token-123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(no_host.status(), StatusCode::FORBIDDEN);

        // Select repo2 -> repo1 stays mounted & healthy.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/projects/select")
                    .header("host", "127.0.0.1:43210")
                    .header("content-type", "application/json")
                    .header("x-ade-arbiter-token", "test-token-123456")
                    .body(Body::from(
                        serde_json::json!({ "repo_path": repo2.to_string_lossy() }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
        let parsed: ProjectsListResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed.active_repo_path, repo2.to_string_lossy());
        assert_eq!(parsed.projects.len(), 2);

        // Close repo2 invalidates surviving Arc<RepoEntry> handle (F-03) and promotes repo1.
        let close_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/projects/close")
                    .header("host", "127.0.0.1:43210")
                    .header("content-type", "application/json")
                    .header("x-ade-arbiter-token", "test-token-123456")
                    .body(Body::from(
                        serde_json::json!({ "repo_path": repo2.to_string_lossy() }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(close_resp.status(), StatusCode::OK);
        assert!(
            e2.state.shutting_down.load(Ordering::SeqCst),
            "closing repo2 MUST invalidate surviving handle's shutting_down flag"
        );
        assert!(
            !e1.state.shutting_down.load(Ordering::SeqCst),
            "closing repo2 MUST NOT affect repo1's shutting_down flag"
        );
        let body = to_bytes(close_resp.into_body(), 1024 * 1024).await.unwrap();
        let parsed: ProjectsListResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed.active_repo_path, repo1.to_string_lossy());
        assert_eq!(parsed.projects.len(), 1);

        // Closing last remaining repo rejected with 409.
        let close_last = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/projects/close")
                    .header("host", "127.0.0.1:43210")
                    .header("content-type", "application/json")
                    .header("x-ade-arbiter-token", "test-token-123456")
                    .body(Body::from(
                        serde_json::json!({ "repo_path": repo1.to_string_lossy() }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(close_last.status(), StatusCode::CONFLICT);

        pool.shutdown_all(Duration::from_secs(2)).await;
    }

    #[tokio::test]
    async fn routing_via_header_query_and_404_on_unknown() {
        let tmp = TempDir::new().expect("tempdir");
        let (pool, repo1, repo2) = setup_test_pool(&tmp).await;
        let app = build_pool_router(pool.clone());

        // Default routes to active repo (repo1).
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/query/views")
                    .header("host", "127.0.0.1:43210")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: serde_json::Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(v["repo_path"].as_str().unwrap(), repo1.to_string_lossy());

        // X-TOMO-Repo header routes to repo2.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/query/views")
                    .header("host", "127.0.0.1:43210")
                    .header("x-tomo-repo", repo2.to_string_lossy().as_ref())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: serde_json::Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(v["repo_path"].as_str().unwrap(), repo2.to_string_lossy());

        // ?repo= query param routes to repo2.
        let encoded = repo2
            .to_string_lossy()
            .replace('%', "%25")
            .replace(' ', "%20")
            .replace('/', "%2F");
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/v1/query/views?repo={encoded}"))
                    .header("host", "127.0.0.1:43210")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: serde_json::Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(v["repo_path"].as_str().unwrap(), repo2.to_string_lossy());

        // Unknown explicit header -> 404.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/query/views")
                    .header("host", "127.0.0.1:43210")
                    .header("x-tomo-repo", "/nonexistent/unmounted/repo")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // Unknown explicit ?repo= -> 404.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/query/views?repo=%2Fnonexistent%2Funmounted")
                    .header("host", "127.0.0.1:43210")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // F-01 & F-02: Unmounted bot default_repo_path -> 409; disallowed repo in allowed_repo_paths -> 403.
        {
            let mut s = pool.settings.write().await;
            if !s.bots.iter().any(|b| b.id == "bot-mock") {
                s.bots.push(crate::settings::BotProfile {
                    id: "bot-mock".to_string(),
                    name: "Mock".to_string(),
                    role: "Test".to_string(),
                    avatar: "avatar-mock".to_string(),
                    driver: "mock".to_string(),
                    sandbox_tier: "native".to_string(),
                    persona_prompt: String::new(),
                    enabled: true,
                    builtin: false,
                    default_repo_path: None,
                    allowed_repo_paths: Vec::new(),
                    skills: Vec::new(),
                    model_override: String::new(),
                    reasoning_effort: String::new(),
                    soft_context_budget: None,
                    disabled_builtin_skills: Vec::new(),
                });
            }
            if let Some(bot) = s.bots.iter_mut().find(|b| b.id == "bot-mock") {
                bot.default_repo_path = Some("/nonexistent/unmounted-default".to_string());
                bot.allowed_repo_paths = vec![repo1.to_string_lossy().to_string()];
            }
        }
        let unmounted_default = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/chat/channels/bot:bot-mock/messages")
                    .header("host", "127.0.0.1:43210")
                    .header("content-type", "application/json")
                    .header("x-ade-arbiter-token", "test-token-123456")
                    .body(Body::from(r#"{"content":"hi"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unmounted_default.status(), StatusCode::CONFLICT);

        let disallowed_repo = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/chat/channels/bot:bot-mock/messages")
                    .header("host", "127.0.0.1:43210")
                    .header("content-type", "application/json")
                    .header("x-ade-arbiter-token", "test-token-123456")
                    .header("x-tomo-repo", repo2.to_string_lossy().as_ref())
                    .body(Body::from(r#"{"content":"hi"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(disallowed_repo.status(), StatusCode::FORBIDDEN);

        pool.shutdown_all(Duration::from_secs(2)).await;
    }

    #[tokio::test]
    async fn unified_inbox_aggregates_across_mounted_repos() {
        let tmp = TempDir::new().expect("tempdir");
        let (pool, repo1, repo2) = setup_test_pool(&tmp).await;

        let e1 = pool.get_mounted(&repo1.to_string_lossy()).await.unwrap();
        let e2 = pool.get_mounted(&repo2.to_string_lossy()).await.unwrap();

        for (entry, title, summary, ts) in [
            (&e1, "Alpha Task", "Approve alpha migration", 1000u64),
            (&e2, "Beta Task", "Approve beta deploy", 2000u64),
        ] {
            let (wi, att) = {
                let mut k = entry.state.kernel.lock().await;
                let wi = k
                    .create_work_item(
                        title.to_string(),
                        TargetRef("main".to_string()),
                        TrustLevel::HumanAuthored,
                        vec![],
                        4,
                        ts,
                    )
                    .expect("create work item");
                let att = AttemptId(1);
                (wi, att)
            };
            {
                let mut meta = entry.state.attempt_meta.write().await;
                meta.insert(
                    att.0,
                    crate::server::AttemptRuntimeMeta {
                        attempt_id: att.0,
                        work_item_id: wi.0,
                        title: title.to_string(),
                        prompt: summary.to_string(),
                        driver: "mock".to_string(),
                        sandbox_tier: "local".to_string(),
                        workspace_id: None,
                        workspace_path: None,
                        session_id: None,
                        turns_used: 1,
                        started_at_ms: ts,
                        elapsed_ms: 0,
                        verify_program: None,
                        verify_args: vec![],
                        bot_id: Some("bot-mock".to_string()),
                        bot_name: Some("Mock".to_string()),
                        bot_role: None,
                        bot_avatar: None,
                        reviewer_bot_id: None,
                        updated_at_ms: ts,
                        state_revision: None,
                        parent_attempt_id: None,
                    },
                );
            }
            let ev = EventEnvelope {
                schema_version: EventEnvelope::CURRENT_SCHEMA_VERSION,
                event_id: 999,
                seq_id: 999,
                command_id: None,
                causation_id: None,
                transaction_id: 999,
                span_id: SpanId(1),
                parent_span_id: None,
                correlation_id: None,
                principal: Principal::Kernel,
                auth_method: None,
                origin_mount_generation: Some(1),
                repo_id: RepoId(entry.repo_id),
                target_ref: Some(TargetRef("main".to_string())),
                work_item_id: Some(wi),
                attempt_id: Some(att),
                state_revision_from: 0,
                state_revision_to: 1,
                timestamp_ms: ts,
                payload: KernelDomainEvent::AttentionRaised {
                    attention: AttentionRequired {
                        key: ade_proto::AttentionKey::new(
                            ade_proto::AttentionScope::Attempt(att),
                            ade_proto::AttentionKind::Approval,
                            "1",
                        ),
                        dedupe_key: format!("attn-{}-{}", entry.repo_id, att.0),
                        reason: WaitReason::Approval,
                        blocking: true,
                        work_item_id: Some(wi),
                        attempt_id: Some(att),
                        request_id: Some(RequestId(1)),
                        summary: summary.to_string(),
                        manifest_digest_hex: None,
                        protected_paths: vec![],
                    },
                },
            };
            let mut views = entry.state.views.write().await;
            let _ = views.inbox.apply(&ev);
        }

        let app = build_pool_router(pool.clone());
        // Unauthenticated unified inbox rejected with 401 (F-07).
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/query/inbox/unified")
                    .header("host", "127.0.0.1:43210")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let resp = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/query/inbox/unified")
                    .header("host", "127.0.0.1:43210")
                    .header("x-ade-arbiter-token", "test-token-123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let parsed: UnifiedInboxResponse =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(parsed.total_waiting, 2);
        assert_eq!(parsed.items.len(), 2);
        assert_eq!(parsed.items[0].repo_name, "repo-beta");
        assert_eq!(parsed.items[0].title, "Beta Task");
        assert_eq!(parsed.items[0].reason, "Approval");
        assert_eq!(parsed.items[1].repo_name, "repo-alpha");
        assert_eq!(parsed.items[1].title, "Alpha Task");

        pool.shutdown_all(Duration::from_secs(2)).await;
    }

    #[tokio::test]
    async fn shared_heavy_permits_and_storage_overlap_and_cors() {
        let tmp = TempDir::new().expect("tempdir");
        let repo1 = tmp.path().join("repo-one");
        let repo2 = tmp.path().join("repo-two");
        init_temp_git_repo(&repo1);
        init_temp_git_repo(&repo2);

        let settings_path = tmp.path().join("config").join("settings.json");
        let pool = RepoPool::new(
            "test-token-123456".to_string(),
            43210,
            "code".to_string(),
            "local-human".to_string(),
            UserSettings::default(),
            settings_path,
        )
        .with_cli_overrides(CliOverrides {
            editor: None,
            max_concurrency: Some(1),
        })
        .with_tauri_origin();

        pool.open_or_mount_with_overrides(
            repo1.clone(),
            false,
            true,
            Some(tmp.path().join("state-1")),
            Some(tmp.path().join("ws-1")),
        )
        .await
        .expect("mount repo1");
        pool.open_or_mount_with_overrides(
            repo2.clone(),
            false,
            false,
            Some(tmp.path().join("state-2")),
            Some(tmp.path().join("ws-2")),
        )
        .await
        .expect("mount repo2");

        // F-06: Shared daemon-wide HeavyPermitLedger enforces max_concurrency=1 across repos!
        let e1 = pool.get_mounted(&repo1.to_string_lossy()).await.unwrap();
        let e2 = pool.get_mounted(&repo2.to_string_lossy()).await.unwrap();
        let pid = {
            let mut k1 = e1.state.kernel.lock().await;
            k1.permits
                .acquire(AttemptId(1), true)
                .expect("first permit should succeed")
        };
        {
            let mut k2 = e2.state.kernel.lock().await;
            assert!(
                k2.permits.acquire(AttemptId(1), true).is_err(),
                "second repo MUST see daemon-wide permit exhaustion"
            );
        }
        {
            let mut k1 = e1.state.kernel.lock().await;
            k1.permits.finalize(pid, true);
        }
        {
            let mut k2 = e2.state.kernel.lock().await;
            let pid2 = k2
                .permits
                .acquire(AttemptId(1), true)
                .expect("permit released after confirmed_stopped");
            k2.permits.finalize(pid2, true);
        }

        // F-05: Refuse mounting a repo that overlaps shared config dir or another repo's state_dir.
        let bad_repo = tmp.path().join("config");
        init_temp_git_repo(&bad_repo);
        let overlap_err = pool
            .open_or_mount_with_overrides(
                bad_repo,
                false,
                false,
                Some(tmp.path().join("state-3")),
                Some(tmp.path().join("ws-3")),
            )
            .await
            .unwrap_err();
        assert_eq!(overlap_err.0, StatusCode::CONFLICT);

        // F-19: CORS preflight includes X-TOMO-Filename & X-TOMO-Repo & DELETE.
        let app = build_pool_router(pool.clone());
        let preflight = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("OPTIONS")
                    .uri("/api/v1/chat/attachments")
                    .header("origin", "tauri://localhost")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
        let allow_hdrs = preflight
            .headers()
            .get("access-control-allow-headers")
            .unwrap()
            .to_str()
            .unwrap();
        assert!(allow_hdrs.contains("X-TOMO-Repo"));
        assert!(allow_hdrs.contains("X-TOMO-Filename"));
        assert!(preflight
            .headers()
            .get("access-control-allow-methods")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("DELETE"));

        // F-07: Foreign WS origin rejected with 403.
        let bad_ws = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/ws/readonly")
                    .header("host", "127.0.0.1:43210")
                    .header("origin", "https://evil.example")
                    .header("connection", "upgrade")
                    .header("upgrade", "websocket")
                    .header("sec-websocket-version", "13")
                    .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_ws.status(), StatusCode::FORBIDDEN);

        pool.shutdown_all(Duration::from_secs(2)).await;
    }

    #[tokio::test]
    async fn unicode_header_percent_decoding_and_body_repo_path_routing() {
        let tmp = TempDir::new().expect("tempdir");
        let repo_ascii = tmp.path().join("repo-ascii");
        let repo_unicode = tmp.path().join("repo-中文+项目");
        init_temp_git_repo(&repo_ascii);
        init_temp_git_repo(&repo_unicode);

        let settings_path = tmp.path().join("config").join("settings.json");
        let pool = RepoPool::new(
            "test-token-r3".to_string(),
            43212,
            "code".to_string(),
            "local-human".to_string(),
            UserSettings::default(),
            settings_path,
        );
        pool.open_or_mount_with_overrides(
            repo_ascii.clone(),
            false,
            true,
            Some(tmp.path().join("state-a")),
            Some(tmp.path().join("ws-a")),
        )
        .await
        .expect("mount ascii");
        pool.open_or_mount_with_overrides(
            repo_unicode.clone(),
            false,
            false,
            Some(tmp.path().join("state-u")),
            Some(tmp.path().join("ws-u")),
        )
        .await
        .expect("mount unicode");

        let canon_unicode = std::fs::canonicalize(&repo_unicode).unwrap();
        let canon_unicode_str = canon_unicode.to_string_lossy().to_string();

        // F-28: Percent-encode Unicode path (matching JS encodeURIComponent) in X-TOMO-Repo header.
        let mut encoded = String::new();
        for &b in canon_unicode_str.as_bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                encoded.push(b as char);
            } else {
                encoded.push_str(&format!("%{b:02X}"));
            }
        }

        let app = build_pool_router(pool.clone());
        {
            let mut s = pool.settings.write().await;
            if !s.bots.iter().any(|b| b.id == "bot-mock") {
                s.bots.push(crate::settings::BotProfile {
                    id: "bot-mock".to_string(),
                    name: "Mock".to_string(),
                    role: "Test".to_string(),
                    avatar: "avatar-mock".to_string(),
                    driver: "mock".to_string(),
                    sandbox_tier: "native".to_string(),
                    persona_prompt: String::new(),
                    enabled: true,
                    builtin: false,
                    default_repo_path: None,
                    allowed_repo_paths: Vec::new(),
                    skills: Vec::new(),
                    model_override: String::new(),
                    reasoning_effort: String::new(),
                    soft_context_budget: None,
                    disabled_builtin_skills: Vec::new(),
                });
            }
        }
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/query/views")
                    .header("host", "127.0.0.1:43212")
                    .header("x-tomo-repo", encoded.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: serde_json::Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(v["repo_path"].as_str().unwrap(), canon_unicode_str);

        // F-28: Malformed percent-encoding in X-TOMO-Repo returns 400.
        let bad_pct = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/query/views")
                    .header("host", "127.0.0.1:43212")
                    .header("x-tomo-repo", "/tmp/bad%ZZpath")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_pct.status(), StatusCode::BAD_REQUEST);

        // F-01: Body-only `repo_path` on POST /api/v1/chat/channels/{ch}/messages routes to that repo,
        // and unmounted body `repo_path` returns 404 (never falls back to active repo!).
        let body_unmounted = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/chat/channels/superagent/messages")
                    .header("host", "127.0.0.1:43212")
                    .header("content-type", "application/json")
                    .header("x-ade-arbiter-token", "test-token-r3")
                    .body(Body::from(
                        serde_json::json!({
                            "content": "status",
                            "repo_path": "/nonexistent/body-unmounted"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(body_unmounted.status(), StatusCode::NOT_FOUND);

        let e_unicode_pre = pool.get_mounted(&canon_unicode_str).await.unwrap();
        let (u_inst, u_gen) = {
            let k = e_unicode_pre.state.kernel.lock().await;
            let (i, g) = k.repo_binding();
            (i.as_str().to_string(), g.to_string())
        };
        let body_mounted = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/chat/channels/bot:bot-mock/messages")
                    .header("host", "127.0.0.1:43212")
                    .header("content-type", "application/json")
                    .header("x-ade-arbiter-token", "test-token-r3")
                    .header("x-tomo-repo-instance", &u_inst)
                    .header("x-tomo-mount-gen", &u_gen)
                    .body(Body::from(
                        serde_json::json!({
                            "content": "status",
                            "repo_path": canon_unicode_str,
                            "force_mock": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(body_mounted.status(), StatusCode::OK);
        // Verify message landed in repo_unicode's chat store, NOT repo_ascii's!
        let e_ascii = pool
            .get_mounted(&repo_ascii.to_string_lossy())
            .await
            .unwrap();
        let e_unicode = pool.get_mounted(&canon_unicode_str).await.unwrap();
        assert!(
            e_ascii.state.chat_store.lock().await.messages().is_empty(),
            "active repo must NOT receive message targeted at body repo_path"
        );
        assert!(
            !e_unicode.state.chat_store.lock().await.messages().is_empty(),
            "body repo_path target MUST receive the chat message"
        );

        pool.shutdown_all(Duration::from_secs(2)).await;
    }
}
