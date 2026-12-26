use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ade_harness::sandbox::select_sandbox_strict;
use ade_harness::{
    detect_installed_clis, ClaudeCodeDriver, CodexDriver, DriverRole, SandboxProvider,
    TurnStartSpec,
};
use ade_policy::arbiter::{AuthMethod, AuthenticatedHumanDecision};
use ade_policy::{CapSet, PolicyAmendmentProof};
use ade_projector::{
    ArbiterInboxProjector, DagTopologyProjector, DiffArtifactProjector, KanbanBoardProjector,
    ProjectionError, TimelineSwimlaneProjector, ViewProjector,
};
use ade_proto::{
    ActorEvent, AttemptEpoch, AttemptId, EventEnvelope, KernelCommand, Principal, SandboxTier,
    TrustLevel, TurnId, VerifyOutcome, WaitReason, WorkspaceId,
};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch, Mutex, RwLock};

use crate::orchestrator::{FinalizeVerifyStep, Kernel, PrepareVerifyResult};
use crate::verify::VerificationRecipe;

const INDEX_HTML: &str = include_str!("../assets/index.html");

/// Coherent 5-projector bundle protected by a single `RwLock` so every query observes
/// all 5 views at the EXACT same monotonic event-log cursor (F-17 / T9).
pub struct ProjectedViews {
    pub inbox: ArbiterInboxProjector,
    pub diffs: DiffArtifactProjector,
    pub kanban: KanbanBoardProjector,
    pub dag: DagTopologyProjector,
    pub timeline: TimelineSwimlaneProjector,
}

impl Default for ProjectedViews {
    fn default() -> Self {
        Self::new()
    }
}

impl ProjectedViews {
    pub fn new() -> Self {
        Self {
            inbox: ArbiterInboxProjector::new(),
            diffs: DiffArtifactProjector::new(),
            kanban: KanbanBoardProjector::new(),
            dag: DagTopologyProjector::new(),
            timeline: TimelineSwimlaneProjector::new(),
        }
    }

    fn apply_checked_all(&mut self, ev: &EventEnvelope) -> Result<(), ProjectionError> {
        self.inbox.apply_checked(ev)?;
        self.diffs.apply_checked(ev)?;
        self.kanban.apply_checked(ev)?;
        self.dag.apply_checked(ev)?;
        self.timeline.apply_checked(ev)?;
        Ok(())
    }

    fn rebuild_from(events: &[EventEnvelope]) -> Self {
        let mut fresh = Self::new();
        for ev in events {
            let _ = fresh.inbox.apply_checked(ev);
            let _ = fresh.diffs.apply_checked(ev);
            let _ = fresh.kanban.apply_checked(ev);
            let _ = fresh.dag.apply_checked(ev);
            let _ = fresh.timeline.apply_checked(ev);
        }
        fresh
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriverStopState {
    Running,
    ConfirmedStopped,
    Unknown,
}

pub struct DriverSupervisorHandle {
    cancel_tx: Option<oneshot::Sender<()>>,
    stop_rx: watch::Receiver<DriverStopState>,
}

#[derive(Clone)]
pub struct AppState {
    pub kernel: Arc<Mutex<Kernel>>,
    pub views: Arc<RwLock<ProjectedViews>>,
    pub drivers: Arc<Mutex<BTreeMap<AttemptId, DriverSupervisorHandle>>>,
    pub attempt_logs: Arc<RwLock<BTreeMap<u64, Vec<String>>>>,
    pub log_version: Arc<AtomicU64>,
    pub session_token: Arc<String>,
    pub bound_port: u16,
    pub editor_bin: String,
    pub human_principal: String,
}

impl AppState {
    pub fn new(
        kernel: Kernel,
        session_token: String,
        bound_port: u16,
        editor_bin: String,
        human_principal: String,
    ) -> Self {
        Self {
            kernel: Arc::new(Mutex::new(kernel)),
            views: Arc::new(RwLock::new(ProjectedViews::new())),
            drivers: Arc::new(Mutex::new(BTreeMap::new())),
            attempt_logs: Arc::new(RwLock::new(BTreeMap::new())),
            log_version: Arc::new(AtomicU64::new(0)),
            session_token: Arc::new(session_token),
            bound_port,
            editor_bin,
            human_principal,
        }
    }
}

async fn append_attempt_log(state: &AppState, attempt_id: u64, line: String) {
    println!("[TOMO][Attempt #{attempt_id}] {line}");
    let mut logs = state.attempt_logs.write().await;
    let entry = logs.entry(attempt_id).or_default();
    entry.push(line);
    if entry.len() > 80 {
        let drain_count = entry.len() - 80;
        entry.drain(0..drain_count);
    }
    state.log_version.fetch_add(1, Ordering::SeqCst);
}

#[derive(Debug, Deserialize)]
pub struct OpenEditorRequest {
    pub workspace_id: WorkspaceId,
    pub mode: EditorMode,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditorMode {
    ReadOnly,
    TakeOver,
}

fn default_driver() -> String {
    "mock".to_string()
}

fn default_best_of_n() -> usize {
    1
}

fn default_sandbox_tier() -> String {
    "native".to_string()
}

/// Structured, shell-free verification recipe input (F-01: forbids `/bin/sh -c` and no-op `true`).
#[derive(Clone, Debug, Deserialize)]
pub struct VerifyRecipeInput {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub min_test_count: Option<u32>,
    #[serde(default)]
    pub baseline_rerun_on_failure: bool,
}

#[derive(Debug, Deserialize)]
pub struct CreateTaskRequest {
    pub title: String,
    pub prompt: String,
    #[serde(default = "default_driver")]
    pub driver: String,
    #[serde(default = "default_best_of_n")]
    pub best_of_n: usize,
    #[serde(default = "default_sandbox_tier")]
    pub sandbox_tier: String,
    #[serde(default)]
    pub verify_recipe: Option<VerifyRecipeInput>,
    #[serde(default)]
    pub trust: Option<TrustLevel>,
}

#[derive(Debug, Default, Deserialize)]
pub struct VerifyMergeRequest {
    #[serde(default)]
    pub sandbox_tier: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SnapshotResponse {
    pub cursor: u64,
    pub inbox: ade_projector::ArbiterInboxSnapshot,
    pub diffs: ade_projector::DiffArtifactSnapshot,
}

#[derive(Debug, Serialize)]
pub struct ViewsResponse {
    pub cursor: u64,
    pub repo_path: String,
    pub default_target_ref: String,
    pub state_dir: String,
    pub workspaces_dir: String,
    pub installed_clis: Vec<String>,
    pub attempt_workspaces: BTreeMap<u64, u64>,
    pub attempt_drivers: BTreeMap<u64, String>,
    pub attempt_logs: BTreeMap<u64, Vec<String>>,
    pub inbox: ade_projector::ArbiterInboxSnapshot,
    pub diffs: ade_projector::DiffArtifactSnapshot,
    pub kanban: ade_projector::KanbanBoardSnapshot,
    pub dag: ade_projector::DagTopologySnapshot,
    pub timeline: ade_projector::TimelineSwimlaneSnapshot,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn generate_session_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("OS CSPRNG unavailable");
    hex::encode(bytes)
}

fn generate_csp_nonce() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("OS CSPRNG unavailable");
    hex::encode(bytes)
}

fn parse_sandbox_tier(raw: &str) -> Result<SandboxTier, (StatusCode, String)> {
    match raw {
        "native" => Ok(SandboxTier::NativeLightweight),
        "local" => Ok(SandboxTier::LocalTrusted),
        other => Err((
            StatusCode::BAD_REQUEST,
            format!("invalid sandbox_tier '{other}' (expected 'native' or 'local')"),
        )),
    }
}

/// Validates and builds a frozen structured `VerificationRecipe` (F-01):
/// - Rejects empty program names and relative candidate-tree paths (e.g. `./verify`, `scripts/test.sh`)
/// - Requires either an absolute host executable path OR a bare command name resolved from host `PATH`
/// - Rejects shell/trampoline/no-op binaries (`sh`, `bash`, `env`, `true`, `false`, `:`, `xargs`, etc.).
fn build_validated_recipe(input: &VerifyRecipeInput) -> Result<VerificationRecipe, (StatusCode, String)> {
    let prog = input.program.trim();
    if prog.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "verify_recipe.program must not be empty".to_string(),
        ));
    }
    let prog_path = FsPath::new(prog);
    // Forbid relative paths pointing into the untrusted candidate working tree (e.g. `./verify`)
    if !prog_path.is_absolute() && (prog.contains('/') || prog.contains('\\')) {
        return Err((
            StatusCode::BAD_REQUEST,
            format!(
                "verify_recipe.program '{prog}' must be an absolute host path or bare PATH executable (candidate-relative paths forbidden)"
            ),
        ));
    }
    let base = prog_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(prog)
        .to_ascii_lowercase();
    const FORBIDDEN_PROGRAMS: &[&str] = &[
        "sh",
        "bash",
        "zsh",
        "dash",
        "fish",
        "ksh",
        "csh",
        "tcsh",
        "cmd",
        "cmd.exe",
        "powershell",
        "pwsh",
        "env",
        "true",
        "false",
        ":",
        "exec",
        "xargs",
        "nohup",
        "nice",
        "timeout",
        "stdbuf",
    ];
    if FORBIDDEN_PROGRAMS.contains(&base.as_str()) {
        return Err((
            StatusCode::BAD_REQUEST,
            format!(
                "verify_recipe.program '{prog}' is forbidden (no shells, trampolines like env, or no-op true)"
            ),
        ));
    }
    let mut recipe = VerificationRecipe::new(
        prog.to_string(),
        input.args.clone(),
        Duration::from_secs(30),
        input.min_test_count,
    );
    if input.baseline_rerun_on_failure {
        recipe = recipe.with_baseline_rerun(true);
    }
    Ok(recipe)
}

fn select_admitted_sandbox(
    requested: SandboxTier,
    trust: TrustLevel,
) -> Result<Box<dyn SandboxProvider>, (StatusCode, String)> {
    // F-04: UntrustedExternal tasks MUST run at >= NativeLightweight; NEVER silent Tier 0 downgrade!
    let required = if trust == TrustLevel::UntrustedExternal {
        requested.max(SandboxTier::NativeLightweight)
    } else {
        requested
    };
    select_sandbox_strict(required).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))
}

/// Validates Host allowlist (anti-DNS-rebinding), Origin (anti-CSRF), and constant-time session token.
fn verify_arbiter_request(
    headers: &HeaderMap,
    state: &AppState,
) -> Result<(), (StatusCode, &'static str)> {
    let allowed_hosts = [
        format!("127.0.0.1:{}", state.bound_port),
        format!("localhost:{}", state.bound_port),
    ];
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !allowed_hosts.iter().any(|h| h == host) {
        return Err((
            StatusCode::FORBIDDEN,
            "Host header rejected (DNS rebinding guard)",
        ));
    }

    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let allowed_origins = [
            format!("http://127.0.0.1:{}", state.bound_port),
            format!("http://localhost:{}", state.bound_port),
        ];
        if !allowed_origins.iter().any(|o| o == origin) {
            return Err((StatusCode::FORBIDDEN, "Origin header rejected (CSRF guard)"));
        }
    }

    let provided = headers
        .get("x-ade-arbiter-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !constant_time_eq(provided.as_bytes(), state.session_token.as_bytes()) {
        return Err((
            StatusCode::UNAUTHORIZED,
            "Missing or invalid X-ADE-Arbiter-Token",
        ));
    }
    Ok(())
}

async fn apply_event_or_resync(state: &AppState, ev: &EventEnvelope) {
    let needs_rebuild = {
        let mut views = state.views.write().await;
        views.apply_checked_all(ev).is_err()
    };
    if needs_rebuild {
        let full = state.kernel.lock().await.event_log().to_vec();
        *state.views.write().await = ProjectedViews::rebuild_from(&full);
    }
}

pub fn spawn_projector_pump(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let (mut rx, initial) = {
            let k = state.kernel.lock().await;
            (k.subscribe(), k.event_log().to_vec())
        };
        *state.views.write().await = ProjectedViews::rebuild_from(&initial);
        loop {
            match rx.recv().await {
                Ok(ev) => apply_event_or_resync(&state, &ev).await,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let full = state.kernel.lock().await.event_log().to_vec();
                    *state.views.write().await = ProjectedViews::rebuild_from(&full);
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

async fn serve_index(State(state): State<AppState>) -> Response {
    let nonce = generate_csp_nonce();
    let html = INDEX_HTML.replace("__ADE_NONCE__", &nonce);
    let csp = format!(
        "default-src 'none'; script-src 'self' 'nonce-{nonce}'; style-src 'self' 'unsafe-inline'; connect-src 'self' ws://127.0.0.1:{0} ws://localhost:{0}; img-src 'none'; font-src 'none'; frame-ancestors 'none'",
        state.bound_port
    );
    let mut resp = Html(html).into_response();
    resp.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_str(&csp).unwrap(),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

async fn query_snapshot(State(state): State<AppState>) -> Json<SnapshotResponse> {
    let views = state.views.read().await;
    let (c1, inbox) = views.inbox.snapshot();
    let (_c2, diffs) = views.diffs.snapshot();
    Json(SnapshotResponse {
        cursor: c1,
        inbox,
        diffs,
    })
}

async fn query_views(State(state): State<AppState>) -> Json<ViewsResponse> {
    let (repo_path, default_target_ref, state_dir, workspaces_dir, attempt_workspaces) = {
        let k = state.kernel.lock().await;
        let ws_map: BTreeMap<u64, u64> = k
            .attempts
            .iter()
            .filter_map(|(aid, rec)| rec.workspace_id.map(|ws| (aid.0, ws.0)))
            .collect();
        (
            k.authoritative_repo.to_string_lossy().to_string(),
            k.default_target_ref().0.clone(),
            k.state_dir().to_string_lossy().to_string(),
            k.workspaces_dir().to_string_lossy().to_string(),
            ws_map,
        )
    };

    let attempt_drivers: BTreeMap<u64, String> = {
        let drivers = state.drivers.lock().await;
        drivers
            .iter()
            .map(|(aid, h)| {
                let label = match *h.stop_rx.borrow() {
                    DriverStopState::Running => "Running",
                    DriverStopState::ConfirmedStopped => "ConfirmedStopped",
                    DriverStopState::Unknown => "Unknown",
                };
                (aid.0, label.to_string())
            })
            .collect()
    };

    let attempt_logs = state.attempt_logs.read().await.clone();

    // Single read lock guarantees all 5 views share the exact same monotonic cursor (F-17).
    let views = state.views.read().await;
    let (cursor, inbox) = views.inbox.snapshot();
    let (_, diffs) = views.diffs.snapshot();
    let (_, kanban) = views.kanban.snapshot();
    let (_, dag) = views.dag.snapshot();
    let (_, timeline) = views.timeline.snapshot();

    Json(ViewsResponse {
        cursor,
        repo_path,
        default_target_ref,
        state_dir,
        workspaces_dir,
        installed_clis: detect_installed_clis(),
        attempt_workspaces,
        attempt_drivers,
        attempt_logs,
        inbox,
        diffs,
        kanban,
        dag,
        timeline,
    })
}

async fn query_inbox(State(state): State<AppState>) -> Json<ade_projector::ArbiterInboxSnapshot> {
    let views = state.views.read().await;
    let (_, inbox) = views.inbox.snapshot();
    Json(inbox)
}

async fn query_diff(
    State(state): State<AppState>,
    Path(attempt_id): Path<u64>,
) -> Result<Json<ade_projector::AttemptView>, StatusCode> {
    let views = state.views.read().await;
    let (_, diffs) = views.diffs.snapshot();
    diffs
        .attempts
        .get(&attempt_id)
        .cloned()
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

async fn ws_readonly(ws: WebSocketUpgrade, State(state): State<AppState>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_ws_readonly(socket, state))
}

async fn handle_ws_readonly(mut socket: WebSocket, state: AppState) {
    let mut last_sent_cursor = 0u64;
    let mut last_sent_log_ver = 0u64;
    let mut interval = tokio::time::interval(Duration::from_millis(80));
    loop {
        interval.tick().await;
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

/// Safely creates a new file inside `ws_path` using atomic `create_new(true)` (`O_CREAT | O_EXCL`),
/// which POSIX guarantees refuses pre-existing files AND symbolic links (even dangling ones — F-05).
fn write_mock_summary_no_symlink(ws_path: &FsPath, file_name: &str, content: &str) -> std::io::Result<()> {
    let canon_ws = std::fs::canonicalize(ws_path)?;
    let target = canon_ws.join(file_name);
    if std::fs::symlink_metadata(&target).is_ok() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("refusing to overwrite existing file or symlink: {file_name}"),
        ));
    }
    let mut f = OpenOptions::new().write(true).create_new(true).open(&target)?;
    f.write_all(content.as_bytes())?;
    f.sync_all()
}

async fn cancel_and_wait_driver_stop(state: &AppState, attempt_id: AttemptId) -> bool {
    let mut rx_opt = {
        let mut drivers = state.drivers.lock().await;
        drivers.get_mut(&attempt_id).map(|h| {
            if let Some(tx) = h.cancel_tx.take() {
                let _ = tx.send(());
            }
            h.stop_rx.clone()
        })
    };
    let Some(ref mut rx) = rx_opt else {
        // No live driver was registered for this attempt (e.g. direct kernel API test)
        return true;
    };
    if *rx.borrow() == DriverStopState::ConfirmedStopped {
        return true;
    }
    let wait_res = tokio::time::timeout(Duration::from_secs(2), async {
        while rx.changed().await.is_ok() {
            let st = *rx.borrow();
            if st != DriverStopState::Running {
                return st == DriverStopState::ConfirmedStopped;
            }
        }
        *rx.borrow() == DriverStopState::ConfirmedStopped
    })
    .await;
    wait_res.unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
async fn spawn_attempt_driver_task(
    state: AppState,
    attempt_id: AttemptId,
    ws_path: PathBuf,
    state_dir: PathBuf,
    auth_repo: PathBuf,
    title: String,
    prompt: String,
    driver_kind: String,
    sandbox_tier: SandboxTier,
    sandbox_iso: ade_proto::IsolationCapabilities,
) {
    let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
    let (stop_tx, stop_rx) = watch::channel(DriverStopState::Running);
    state.drivers.lock().await.insert(
        attempt_id,
        DriverSupervisorHandle {
            cancel_tx: Some(cancel_tx),
            stop_rx,
        },
    );

    tokio::spawn(async move {
        let started_at = Instant::now();
        {
            let mut k = state.kernel.lock().await;
            if let Some(a) = k.attempts.get_mut(&attempt_id) {
                a.turns_used = a.turns_used.saturating_add(1);
            }
        }

        if driver_kind == "mock" {
            append_attempt_log(
                &state,
                attempt_id.0,
                format!("Starting driver 'mock' in {}", ws_path.display()),
            )
            .await;
            let file_name = format!("tomo-attempt-{}.md", attempt_id.0);
            let content = format!(
                "# TOMO Mock Task Summary\n\n- Attempt: {}\n- Title: {}\n- Prompt: {}\n",
                attempt_id.0, title, prompt
            );
            let write_res = write_mock_summary_no_symlink(&ws_path, &file_name, &content);
            let elapsed_ms = started_at.elapsed().as_millis() as u64;

            let log_msg = {
                let mut k = state.kernel.lock().await;
                if let Some(a) = k.attempts.get_mut(&attempt_id) {
                    a.active_wall_ms = a.active_wall_ms.saturating_add(elapsed_ms);
                }
                match write_res {
                    Ok(()) => {
                        if let Err(err) = k.commit_working_tree_if_dirty(
                            &ws_path,
                            &format!("tomo(mock): {title}"),
                        ) {
                            let msg = format!("Mock workspace commit blocked: {err}");
                            let _ = k.escalate_attempt_to_human(
                                attempt_id,
                                WaitReason::FlakyOrInfra,
                                "mock-commit-failed",
                                msg.clone(),
                                now_ms(),
                            );
                            msg
                        } else {
                            let msg = format!("mock driver completed for '{title}'");
                            let _ = k.record_candidate_diff_and_attention(
                                attempt_id,
                                &msg,
                                sandbox_tier,
                                now_ms(),
                            );
                            msg
                        }
                    }
                    Err(err) => {
                        let msg = format!("Mock driver refused unsafe write: {err}");
                        let _ = k.escalate_attempt_to_human(
                            attempt_id,
                            WaitReason::FlakyOrInfra,
                            "mock-write-blocked",
                            msg.clone(),
                            now_ms(),
                        );
                        msg
                    }
                }
            };
            append_attempt_log(&state, attempt_id.0, log_msg).await;
            let _ = stop_tx.send(DriverStopState::ConfirmedStopped);
            return;
        }

        append_attempt_log(
            &state,
            attempt_id.0,
            format!("Starting driver '{driver_kind}' in {}", ws_path.display()),
        )
        .await;

        let spec = TurnStartSpec {
            attempt_id,
            epoch: AttemptEpoch(1),
            turn_id: TurnId(1),
            work_dir: ws_path.clone(),
            prompt: prompt.clone(),
            role: DriverRole::Coder,
            resume: None,
            sandbox_tier,
            kernel_port: Some(state.bound_port),
            denied_read_paths: vec![state_dir, auth_repo],
            extra_writable_paths: Vec::new(),
        };

        let handler_res = match driver_kind.as_str() {
            "claude" => ClaudeCodeDriver::new(sandbox_iso).start_live_turn(&spec),
            "codex" => CodexDriver::new(sandbox_iso).start_live_turn(&spec),
            _ => {
                append_attempt_log(
                    &state,
                    attempt_id.0,
                    format!("Unsupported driver '{driver_kind}'"),
                )
                .await;
                let _ = stop_tx.send(DriverStopState::ConfirmedStopped);
                return;
            }
        };

        let mut handler = match handler_res {
            Ok(h) => h,
            Err(err) => {
                let msg = format!("Driver '{driver_kind}' failed to start: {err}");
                append_attempt_log(&state, attempt_id.0, msg.clone()).await;
                // F-14: Escalate startup failure directly to WaitingHuman (no dead-end Cooldown)
                let mut k = state.kernel.lock().await;
                let _ = k.escalate_attempt_to_human(
                    attempt_id,
                    WaitReason::FlakyOrInfra,
                    "driver-start-failed",
                    msg,
                    now_ms(),
                );
                let _ = stop_tx.send(DriverStopState::ConfirmedStopped);
                return;
            }
        };

        let mut final_summary = format!("{driver_kind} turn completed");
        let mut final_exit_code: Option<i32> = None;
        let mut saw_terminated = false;
        let mut was_cancelled = false;
        let mut saw_rate_limit_or_auth = false;
        let max_ticks = 6_000u32;

        for _ in 0..max_ticks {
            if cancel_rx.try_recv().is_ok() {
                was_cancelled = true;
                let _ = handler.cancel_turn();
                break;
            }
            while let Some(ev) = handler.poll_domain_event() {
                if let Some(sref) = handler.session_ref() {
                    let mut k = state.kernel.lock().await;
                    if let Some(a) = k.attempts.get_mut(&attempt_id) {
                        a.session_ref = Some(sref);
                    }
                }
                match ev.payload {
                    ActorEvent::PlanProposed { ref summary, .. } => {
                        append_attempt_log(&state, attempt_id.0, format!("[plan] {summary}")).await;
                    }
                    ActorEvent::ProgressUpdated { ref summary, .. } => {
                        append_attempt_log(&state, attempt_id.0, summary.clone()).await;
                    }
                    ActorEvent::RateLimitedOrOffline {
                        reason,
                        retry_after_ms,
                        auth_expired,
                    } => {
                        append_attempt_log(
                            &state,
                            attempt_id.0,
                            format!("[rate-limit/auth={auth_expired}] {reason}"),
                        )
                        .await;
                        saw_rate_limit_or_auth = true;
                        let mut k = state.kernel.lock().await;
                        let _ = k.handle_rate_limit_or_offline(
                            attempt_id,
                            &reason,
                            auth_expired,
                            retry_after_ms,
                            now_ms(),
                        );
                    }
                    ActorEvent::TurnTerminated {
                        exit_code, summary, ..
                    } => {
                        append_attempt_log(
                            &state,
                            attempt_id.0,
                            format!("[exit={exit_code:?}] {summary}"),
                        )
                        .await;
                        final_exit_code = exit_code;
                        final_summary = summary;
                        saw_terminated = true;
                        break;
                    }
                    _ => {}
                }
            }
            if saw_terminated {
                break;
            }
            tokio::select! {
                _ = &mut cancel_rx => {
                    was_cancelled = true;
                    let _ = handler.cancel_turn();
                    break;
                }
                _ = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
        }

        if !saw_terminated && !was_cancelled {
            // Timed out waiting for turn termination: cancel physical process and do NOT commit!
            let _ = handler.cancel_turn();
        }

        // Wait up to 2s for physical OS process stop confirmation (F-07)
        for _ in 0..40 {
            if handler.is_process_stopped() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let confirmed_stopped = handler.is_process_stopped();
        let stop_state = if confirmed_stopped {
            DriverStopState::ConfirmedStopped
        } else {
            DriverStopState::Unknown
        };
        let _ = stop_tx.send(stop_state);

        let elapsed_ms = started_at.elapsed().as_millis() as u64;
        {
            let mut k = state.kernel.lock().await;
            if let Some(sref) = handler.session_ref() {
                if let Some(a) = k.attempts.get_mut(&attempt_id) {
                    a.session_ref = Some(sref);
                }
            }
            if let Some(a) = k.attempts.get_mut(&attempt_id) {
                a.active_wall_ms = a.active_wall_ms.saturating_add(elapsed_ms);
            }
        }

        if was_cancelled {
            append_attempt_log(&state, attempt_id.0, "Driver cancelled by human".to_string()).await;
            return;
        }
        if !saw_terminated {
            let msg = format!("Driver '{driver_kind}' timed out before completing turn");
            append_attempt_log(&state, attempt_id.0, msg.clone()).await;
            let mut k = state.kernel.lock().await;
            let _ = k.escalate_attempt_to_human(
                attempt_id,
                WaitReason::BudgetExhausted,
                "driver-timeout",
                msg,
                now_ms(),
            );
            return;
        }
        if final_exit_code != Some(0) {
            let msg = format!(
                "Driver '{driver_kind}' exited with code {final_exit_code:?}: {final_summary}"
            );
            append_attempt_log(&state, attempt_id.0, msg.clone()).await;
            if !saw_rate_limit_or_auth {
                let mut k = state.kernel.lock().await;
                let _ = k.escalate_attempt_to_human(
                    attempt_id,
                    WaitReason::FlakyOrInfra,
                    "driver-nonzero-exit",
                    msg,
                    now_ms(),
                );
            }
            return;
        }
        if !confirmed_stopped {
            let msg =
                "Physical driver process stop could not be confirmed; workspace held".to_string();
            append_attempt_log(&state, attempt_id.0, msg.clone()).await;
            let mut k = state.kernel.lock().await;
            let _ = k.escalate_attempt_to_human(
                attempt_id,
                WaitReason::RecoveryUnknown,
                "driver-unconfirmed-stop",
                msg,
                now_ms(),
            );
            return;
        }

        let commit_res = {
            let mut k = state.kernel.lock().await;
            let res =
                k.commit_working_tree_if_dirty(&ws_path, &format!("tomo({driver_kind}): {title}"));
            match &res {
                Ok(_) => {
                    let _ = k.record_candidate_diff_and_attention(
                        attempt_id,
                        &final_summary,
                        sandbox_tier,
                        now_ms(),
                    );
                }
                Err(err) => {
                    let _ = k.escalate_attempt_to_human(
                        attempt_id,
                        WaitReason::FlakyOrInfra,
                        "driver-commit-blocked",
                        format!("Workspace snapshot commit blocked: {err}"),
                        now_ms(),
                    );
                }
            }
            res
        };
        match commit_res {
            Ok(committed) => {
                let snap_note = if committed {
                    "snapshot committed"
                } else {
                    "working tree clean"
                };
                append_attempt_log(
                    &state,
                    attempt_id.0,
                    format!("Driver '{driver_kind}' completed in {elapsed_ms}ms; {snap_note}"),
                )
                .await;
            }
            Err(err) => {
                append_attempt_log(
                    &state,
                    attempt_id.0,
                    format!("Workspace snapshot commit blocked: {err}"),
                )
                .await;
            }
        }
    });
}

async fn create_task(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateTaskRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;

    let title = req.title.trim().to_string();
    if title.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "title must not be empty".to_string()));
    }
    if !matches!(req.driver.as_str(), "claude" | "codex" | "mock") {
        return Err((
            StatusCode::BAD_REQUEST,
            format!(
                "invalid driver '{}' (expected claude, codex, or mock)",
                req.driver
            ),
        ));
    }
    if !(1..=3).contains(&req.best_of_n) {
        return Err((
            StatusCode::BAD_REQUEST,
            "best_of_n must be between 1 and 3".to_string(),
        ));
    }
    let requested_tier = parse_sandbox_tier(&req.sandbox_tier)?;
    let trust = req.trust.unwrap_or(TrustLevel::HumanAuthored);
    // F-04: Strictly admit sandbox capabilities (no silent Tier 0 downgrade!).
    let admitted_sandbox = select_admitted_sandbox(requested_tier, trust)?;
    let admitted_tier = admitted_sandbox.tier();
    let admitted_iso = admitted_sandbox.capabilities();

    // F-01: Validate and freeze structured verification recipe if provided at task creation.
    let frozen_recipe = match &req.verify_recipe {
        Some(spec) => Some(build_validated_recipe(spec)?),
        None => None,
    };

    let ts = now_ms();
    let (wid, target_ref, state_dir, auth_repo, launched) = {
        let mut k = state.kernel.lock().await;
        let target_ref = k.default_target_ref().clone();
        let state_dir = k.state_dir().to_path_buf();
        let auth_repo = k.authoritative_repo.clone();
        let wid = k
            .create_work_item(
                title.clone(),
                target_ref.clone(),
                trust,
                Vec::new(),
                (req.best_of_n as u32).max(3),
                ts,
            )
            .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        if let Some(recipe) = frozen_recipe {
            k.set_work_item_recipe(wid, recipe)
                .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        }

        let mut launched = Vec::with_capacity(req.best_of_n);
        for _ in 0..req.best_of_n {
            let aid = k
                .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, ts)
                .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
            let (ws_id, ws_path) = k
                .start_attempt(aid, ts)
                .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
            launched.push((aid, ws_id, ws_path));
        }
        (wid, target_ref, state_dir, auth_repo, launched)
    };

    let mut attempt_ids = Vec::with_capacity(launched.len());
    for (aid, _ws_id, ws_path) in launched {
        attempt_ids.push(aid.0);
        spawn_attempt_driver_task(
            state.clone(),
            aid,
            ws_path,
            state_dir.clone(),
            auth_repo.clone(),
            title.clone(),
            req.prompt.clone(),
            req.driver.clone(),
            admitted_tier,
            admitted_iso.clone(),
        )
        .await;
    }

    println!(
        "[TOMO] Task #{} created: {:?} | driver={} | sandbox={:?} | attempts={:?}",
        wid.0, title, req.driver, admitted_tier, attempt_ids
    );

    Ok(Json(serde_json::json!({
        "ok": true,
        "work_item_id": wid.0,
        "attempt_ids": attempt_ids,
        "target_ref": target_ref.0,
        "sandbox_tier": admitted_tier,
    })))
}

async fn verify_and_merge_attempt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(attempt_id): Path<u64>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;

    let req: VerifyMergeRequest = if body.is_empty() {
        VerifyMergeRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}")))?
    };

    let aid = AttemptId(attempt_id);

    // F-07: Refuse verify-merge if physical writer driver is still active!
    let driver_stop_state = {
        let drivers = state.drivers.lock().await;
        drivers.get(&aid).map(|h| *h.stop_rx.borrow())
    };
    if driver_stop_state == Some(DriverStopState::Running) {
        return Err((
            StatusCode::CONFLICT,
            "cannot verify & merge while attempt driver process is still running".to_string(),
        ));
    }
    let confirmed_stopped = match driver_stop_state {
        Some(DriverStopState::ConfirmedStopped) | None => true,
        Some(DriverStopState::Running | DriverStopState::Unknown) => false,
    };

    // F-01 & F-04 & F-18: Resolve frozen recipe + strict sandbox + Stage 1 under short lock
    append_attempt_log(&state, attempt_id, "Starting Verify & Merge...".to_string()).await;
    let (mut prepared, sandbox, ws_id_opt, work_item_id) = {
        let mut k = state.kernel.lock().await;
        let (wid, trust, ws_info, frozen_recipe) = {
            let a = k
                .attempts
                .get(&aid)
                .ok_or_else(|| (StatusCode::NOT_FOUND, format!("attempt {attempt_id} not found")))?;
            let w = k
                .work_items
                .get(&a.work_item_id)
                .ok_or_else(|| (StatusCode::NOT_FOUND, "work item not found".to_string()))?;
            let ws_info = a.workspace_id.and_then(|ws| {
                k.workspaces.path(ws).map(|p| (ws, p.to_path_buf()))
            });
            (w.id, w.trust, ws_info, w.verify_recipe.clone())
        };

        // F-01: Frozen recipe bound at WorkItem creation is mandatory; NO ad-hoc override or default `true`!
        let recipe = match frozen_recipe {
            Some(r) => r,
            None => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "no frozen verification recipe bound at WorkItem creation (zero-verify merge forbidden)"
                        .to_string(),
                ));
            }
        };

        let requested_tier = match req.sandbox_tier.as_deref() {
            Some(raw) => parse_sandbox_tier(raw)?,
            None => SandboxTier::NativeLightweight,
        };
        let sandbox = select_admitted_sandbox(requested_tier, trust)?;

        if let Some((_, ref ws_path)) = ws_info {
            k.commit_working_tree_if_dirty(ws_path, "tomo: snapshot before verify")
                .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        }

        match k
            .prepare_candidate_verification(aid, &recipe, now_ms())
            .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?
        {
            PrepareVerifyResult::Blocked(out) => {
                return Ok(Json(serde_json::json!({
                    "ok": false,
                    "attempt_id": attempt_id,
                    "outcome": out,
                    "backup_ref": null,
                })));
            }
            PrepareVerifyResult::Ready(p) => (*p, sandbox, ws_info.map(|(ws, _)| ws), wid),
        }
    };

    // F-18 & F-21: Execute sandboxed verification OUTSIDE global `Mutex<Kernel>`,
    // moving `prepared` by value so one heavy permit cannot spawn concurrent runs.
    let outcome = loop {
        let (prepared_back, vres) =
            Kernel::execute_prepared_verification(prepared, sandbox.as_ref())
                .await
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let step = {
            let mut k = state.kernel.lock().await;
            k.finalize_prepared_verification(prepared_back, vres, sandbox.tier(), now_ms())
                .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?
        };
        match step {
            FinalizeVerifyStep::Completed(out) => break out,
            FinalizeVerifyStep::NeedsReverify(next_p) => prepared = *next_p,
        }
    };

    let mut backup_ref = None;
    if outcome == VerifyOutcome::Passed {
        // F-07: Siblings were transitioned to `Cancelling` holding their leases;
        // await each sibling driver stop FIRST, then release their lease ONLY on ConfirmedStopped!
        let sibling_ids: Vec<AttemptId> = {
            let k = state.kernel.lock().await;
            k.attempts
                .values()
                .filter(|a| {
                    a.work_item_id == work_item_id
                        && a.id != aid
                        && a.state == ade_proto::AttemptState::Cancelling
                })
                .map(|a| a.id)
                .collect()
        };
        for sib in sibling_ids {
            let sib_stopped = cancel_and_wait_driver_stop(&state, sib).await;
            let mut k = state.kernel.lock().await;
            let _ = k.complete_sibling_cancellation(sib, sib_stopped, now_ms());
        }

        if let Some(ws_id) = ws_id_opt {
            let mut k = state.kernel.lock().await;
            if let Ok(bref) = k.safe_gc_workspace(ws_id, confirmed_stopped, now_ms()) {
                backup_ref = Some(bref);
            }
        }
    }

    append_attempt_log(
        &state,
        attempt_id,
        format!("Verify & Merge outcome: {outcome:?}"),
    )
    .await;

    Ok(Json(serde_json::json!({
        "ok": outcome == VerifyOutcome::Passed,
        "attempt_id": attempt_id,
        "outcome": outcome,
        "backup_ref": backup_ref,
    })))
}

async fn arbiter_command(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(cmd): Json<KernelCommand>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;

    let decision = AuthenticatedHumanDecision::from_verified_channel(
        state.human_principal.clone(),
        AuthMethod::IpcSessionSecret,
    )
    .map_err(|e| (StatusCode::UNAUTHORIZED, e.to_string()))?;

    // F-07: On Abort, signal live driver cancellation & await stop confirmation BEFORE releasing lease!
    let abort_confirmed_stopped = if let KernelCommand::Abort { attempt_id, .. } = &cmd {
        cancel_and_wait_driver_stop(&state, *attempt_id).await
    } else {
        true
    };

    let ts = now_ms();
    let result = {
        let mut k = state.kernel.lock().await;
        match cmd {
            KernelCommand::ApproveOneShot {
                attempt_id,
                request_id,
                expires_at_ms,
            } => k
                .approve_one_shot(&decision, attempt_id, request_id, expires_at_ms, ts)
                .map(|eid| serde_json::json!({ "ok": true, "effect_id": eid.0 })),
            KernelCommand::IssueScopedGrant {
                action_class,
                target_pattern,
                max_uses,
                expires_at_ms,
            } => k
                .issue_scoped_grant(
                    &decision,
                    action_class,
                    target_pattern,
                    max_uses,
                    expires_at_ms,
                    ts,
                )
                .map(|gid| serde_json::json!({ "ok": true, "grant_id": gid.0 })),
            KernelCommand::AmendPolicy {
                expected_revision,
                cap_after_bits,
                scope_covered,
                os_presence_verified,
                summary,
            } => {
                let proof = PolicyAmendmentProof {
                    old_revision: expected_revision,
                    cap_before: ade_policy::CapSet::DEFAULT_LOCAL_SAFE,
                    cap_after: ade_policy::CapSet(cap_after_bits),
                    host_max: k.cap_tree.host_max(),
                    scope_covered,
                    respects_host_isolation: true,
                    os_presence_verified,
                };
                k.amend_policy(&decision, &proof, summary, ts)
                    .map(|rev| serde_json::json!({ "ok": true, "policy_revision": rev }))
            }
            KernelCommand::CommentAndReject {
                attempt_id,
                request_id,
                comment,
                fail_attempt,
            } => k
                .comment_and_reject(&decision, attempt_id, request_id, comment, fail_attempt, ts)
                .map(|_| serde_json::json!({ "ok": true })),
            KernelCommand::Steer {
                attempt_id,
                instruction,
            } => k
                .steer_attempt(&decision, attempt_id, instruction, ts)
                .map(|seq| serde_json::json!({ "ok": true, "command_seq": seq })),
            KernelCommand::Abort { attempt_id, .. } => k
                .abort_attempt_with_stop_confirmation(
                    &decision,
                    attempt_id,
                    abort_confirmed_stopped,
                    ts,
                )
                .map(|_| {
                    serde_json::json!({
                        "ok": true,
                        "confirmed_stopped": abort_confirmed_stopped
                    })
                }),
            KernelCommand::ResolveUnknownEffect {
                effect_id,
                mark_committed,
                receipt_id,
            } => match k.wal.get_effect_phase(effect_id) {
                Ok(ade_proto::EffectPhase::Unknown) => {
                    let to = if mark_committed {
                        ade_proto::EffectPhase::Committed
                    } else {
                        ade_proto::EffectPhase::FailedProven
                    };
                    k.finalize_effect(
                        effect_id,
                        ade_proto::AttemptId(0),
                        ade_proto::EffectPhase::Unknown,
                        to,
                        &receipt_id,
                        ts,
                    )
                    .map(|_| serde_json::json!({ "ok": true }))
                }
                Ok(other) => Err(crate::error::KernelError::EffectNotDispatchable(
                    effect_id.0,
                    other,
                )),
                Err(e) => Err(e),
            },
            KernelCommand::TakeOverWorkspace {
                workspace_id,
                human_id,
            } => k
                .workspaces
                .human_takeover(workspace_id, &human_id)
                .map(|tree| serde_json::json!({ "ok": true, "prev_tree_oid": tree }))
                .map_err(Into::into),
            KernelCommand::ReturnWorkspace { workspace_id, .. } => k
                .workspaces
                .human_return(workspace_id)
                .map(|rec| serde_json::json!({ "ok": true, "changed_paths": rec.changed_paths }))
                .map_err(Into::into),
        }
    };

    match result {
        Ok(val) => Ok(Json(val)),
        Err(e) => Err((StatusCode::BAD_REQUEST, e.to_string())),
    }
}

async fn open_editor(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<OpenEditorRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;
    let mut k = state.kernel.lock().await;
    let path = k
        .workspaces
        .path(req.workspace_id)
        .ok_or_else(|| (StatusCode::NOT_FOUND, "workspace not found".to_string()))?
        .to_path_buf();
    if matches!(req.mode, EditorMode::TakeOver) {
        k.workspaces
            .human_takeover(req.workspace_id, &state.human_principal)
            .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    }
    let pid = ade_harness::launch_external_editor(&state.editor_bin, &path)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = Principal::Kernel;
    Ok(Json(serde_json::json!({ "ok": true, "editor_pid": pid })))
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        // Read-Only Query Channel
        .route("/", get(serve_index))
        .route("/api/v1/query/snapshot", get(query_snapshot))
        .route("/api/v1/query/views", get(query_views))
        .route("/api/v1/query/inbox", get(query_inbox))
        .route("/api/v1/query/diffs/{attempt_id}", get(query_diff))
        .route("/ws/readonly", get(ws_readonly))
        // Authenticated Arbiter Channel
        .route("/api/v1/arbiter/tasks", post(create_task))
        .route(
            "/api/v1/arbiter/attempts/{attempt_id}/verify-merge",
            post(verify_and_merge_attempt),
        )
        .route("/api/v1/arbiter/command", post(arbiter_command))
        .route("/api/v1/arbiter/open-editor", post(open_editor))
        .with_state(state)
}
