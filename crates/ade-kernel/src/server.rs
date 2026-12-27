use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ade_harness::sandbox::select_sandbox_strict;
use ade_harness::{
    detect_installed_clis, detect_installed_editors, parse_editor_spec, ClaudeCodeDriver,
    CodexDriver, CursorDriver, DetectedEditor, DriverRole, GeminiDriver, OpenCodeDriver, PiDriver,
    SandboxProvider, TurnStartSpec,
};
use ade_policy::arbiter::{AuthMethod, AuthenticatedHumanDecision};
use ade_policy::{CapSet, PolicyAmendmentProof};
use ade_projector::{
    ArbiterInboxProjector, DagTopologyProjector, DiffArtifactProjector, KanbanBoardProjector,
    ProjectionError, TimelineSwimlaneProjector, ViewProjector,
};
use ade_proto::{
    ActorEvent, AttemptEpoch, AttemptId, AttemptState, EventEnvelope, KernelCommand,
    KernelDomainEvent, Principal, SandboxTier, SessionRef, TrustLevel, TurnId, VerifyOutcome,
    WaitReason, WorkItemId, WorkState, WorkspaceId, WorkspaceState,
};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, oneshot, watch, Mutex, RwLock};

use crate::chat::{
    attempt_allowed_in_channel, plan_dispatch, resolve_channel_candidates, validate_channel_id,
    ActiveAttemptSummary, ChatMessage, ChatRole, ChatStateResponse, ChatStore, DispatchAction,
    DispatchMode, DispatchPlanRecord, DispatchStepStatus, LlmPlannerConfig, PlanRequest,
    RepoStatusSummary, MAX_CHAT_MESSAGE_BYTES,
};
use crate::error::KernelError;
use crate::orchestrator::{FinalizeVerifyStep, Kernel, PrepareVerifyResult};
use crate::settings::{
    canonical_settings_deny_paths, ensure_settings_config_dir, load_settings,
    save_settings_atomic_detailed, settings_path_overlaps_repo, validate_settings,
    validate_verify_program, BotProfile, ChatCategory, ChatGroup, SaveSettingsOutcome,
    SuperAgentRouterMode, UserSettings,
};
use crate::verify::VerificationRecipe;

const INDEX_HTML: &str = include_str!("../assets/dist/index.html");
const APP_JS: &str = include_str!("../assets/dist/app.js");
const APP_CSS: &str = include_str!("../assets/dist/app.css");
const MAX_LIVE_DIFF_BYTES: usize = 128 * 1024;
const MAX_LIVE_DIFF_FILES: usize = 64;
const LIVE_DIFF_TIMEOUT: Duration = Duration::from_secs(5);
const TAURI_ALLOWED_ORIGINS: &[&str] = &["tauri://localhost", "http://tauri.localhost"];

fn matched_tauri_origin(headers: &HeaderMap) -> Option<&'static str> {
    let raw = headers.get(header::ORIGIN)?.to_str().ok()?;
    TAURI_ALLOWED_ORIGINS
        .iter()
        .copied()
        .find(|&allowed| allowed == raw)
}

async fn tauri_cors_middleware(req: Request, next: Next) -> Response {
    let allowed_origin = matched_tauri_origin(req.headers());
    if req.method() == Method::OPTIONS {
        if let Some(origin) = allowed_origin {
            let mut resp = StatusCode::NO_CONTENT.into_response();
            let hdrs = resp.headers_mut();
            hdrs.insert(
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static(origin),
            );
            hdrs.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static("Content-Type, X-ADE-Arbiter-Token"),
            );
            hdrs.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET, POST, PUT, OPTIONS"),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptOpState {
    Idle,
    Starting,
    Running,
    Reviewing,
    Verifying,
    UnknownQuarantined,
}

pub struct DriverSupervisorHandle {
    cancel_tx: Option<oneshot::Sender<()>>,
    stop_rx: watch::Receiver<DriverStopState>,
}

struct OpReserveGuard {
    attempt_ops: Arc<std::sync::Mutex<BTreeMap<AttemptId, AttemptOpState>>>,
    attempt_id: AttemptId,
    expected: AttemptOpState,
    armed: bool,
    side_effects_started: bool,
}

impl OpReserveGuard {
    fn new(
        attempt_ops: Arc<std::sync::Mutex<BTreeMap<AttemptId, AttemptOpState>>>,
        attempt_id: AttemptId,
        expected: AttemptOpState,
    ) -> Self {
        Self {
            attempt_ops,
            attempt_id,
            expected,
            armed: true,
            side_effects_started: false,
        }
    }

    fn mark_side_effects_started(&mut self) {
        self.side_effects_started = true;
    }

    fn disarm(&mut self) {
        self.armed = false;
    }

    fn complete_idle(&mut self) {
        self.armed = false;
        if let Ok(mut ops) = self.attempt_ops.lock() {
            if ops.get(&self.attempt_id).copied() == Some(self.expected) {
                ops.insert(self.attempt_id, AttemptOpState::Idle);
            }
        }
    }
}

impl Drop for OpReserveGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Ok(mut ops) = self.attempt_ops.lock() {
            if ops.get(&self.attempt_id).copied() == Some(self.expected) {
                // F-03(D): Fail-closed to UnknownQuarantined if dropped after side-effects started!
                let next = if self.side_effects_started {
                    AttemptOpState::UnknownQuarantined
                } else {
                    AttemptOpState::Idle
                };
                ops.insert(self.attempt_id, next);
            }
        }
    }
}

/// Fail-closed guard for live driver/reviewer tasks: unless explicitly finished with
/// `confirmed_stopped == true`, transitions the attempt to `UnknownQuarantined` and
/// broadcasts `DriverStopState::Unknown` so waiters never hang on panic.
struct LiveProcessOpGuard {
    attempt_ops: Arc<std::sync::Mutex<BTreeMap<AttemptId, AttemptOpState>>>,
    attempt_id: AttemptId,
    expected: AttemptOpState,
    stop_tx: Option<watch::Sender<DriverStopState>>,
    finished: bool,
}

impl LiveProcessOpGuard {
    fn new(
        attempt_ops: Arc<std::sync::Mutex<BTreeMap<AttemptId, AttemptOpState>>>,
        attempt_id: AttemptId,
        expected: AttemptOpState,
        stop_tx: watch::Sender<DriverStopState>,
    ) -> Self {
        Self {
            attempt_ops,
            attempt_id,
            expected,
            stop_tx: Some(stop_tx),
            finished: false,
        }
    }

    fn finish_confirmed_stopped(&mut self) {
        self.finished = true;
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(DriverStopState::ConfirmedStopped);
        }
        if let Ok(mut ops) = self.attempt_ops.lock() {
            // F-04(2): Never overwrite UnknownQuarantined!
            if ops.get(&self.attempt_id).copied() == Some(self.expected) {
                ops.insert(self.attempt_id, AttemptOpState::Idle);
            }
        }
    }

    /// F-04: Atomically hands off `Running -> Reviewing` without ever exposing `Idle`,
    /// and broadcasts `ConfirmedStopped` on the coder's `stop_tx`.
    /// Returns `true` only if `attempt_ops` was still in `self.expected` (`Running`).
    fn transition_running_to_reviewing(&mut self) -> bool {
        self.finished = true;
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(DriverStopState::ConfirmedStopped);
        }
        if let Ok(mut ops) = self.attempt_ops.lock() {
            if ops.get(&self.attempt_id).copied() == Some(self.expected) {
                ops.insert(self.attempt_id, AttemptOpState::Reviewing);
                return true;
            }
        }
        false
    }

    fn finish_quarantined(&mut self) {
        self.finished = true;
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(DriverStopState::Unknown);
        }
        if let Ok(mut ops) = self.attempt_ops.lock() {
            ops.insert(self.attempt_id, AttemptOpState::UnknownQuarantined);
        }
    }
}

impl Drop for LiveProcessOpGuard {
    fn drop(&mut self) {
        if !self.finished {
            if let Some(tx) = self.stop_tx.take() {
                let _ = tx.send(DriverStopState::Unknown);
            }
            if let Ok(mut ops) = self.attempt_ops.lock() {
                ops.insert(self.attempt_id, AttemptOpState::UnknownQuarantined);
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AttemptLogEntry {
    pub seq: u64,
    pub ts_ms: u64,
    pub kind: String,
    pub title: String,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AttemptRuntimeMeta {
    pub attempt_id: u64,
    pub work_item_id: u64,
    pub title: String,
    pub prompt: String,
    pub driver: String,
    pub sandbox_tier: String,
    pub workspace_id: Option<u64>,
    pub workspace_path: Option<String>,
    pub session_id: Option<String>,
    pub turns_used: u32,
    pub started_at_ms: u64,
    pub elapsed_ms: u64,
    pub verify_program: Option<String>,
    pub verify_args: Vec<String>,
    #[serde(default)]
    pub bot_id: Option<String>,
    #[serde(default)]
    pub bot_name: Option<String>,
    #[serde(default)]
    pub bot_role: Option<String>,
    #[serde(default)]
    pub bot_avatar: Option<String>,
    #[serde(default)]
    pub reviewer_bot_id: Option<String>,
    #[serde(default)]
    pub updated_at_ms: u64,
}

#[derive(Clone, Debug)]
pub struct PendingDagLaunch {
    pub work_item_id: WorkItemId,
    pub title: String,
    pub prompt: String,
    pub drivers: Vec<String>,
    pub bots: Vec<Option<BotProfile>>,
    pub trust: TrustLevel,
    pub sandbox_tier: SandboxTier,
    pub sandbox_iso: ade_proto::IsolationCapabilities,
    pub verify_program: Option<String>,
    pub verify_args: Vec<String>,
    pub auto_review: bool,
}

/// Explicit CLI flag overrides passed to `ade-server` (F-11), kept separate from persisted
/// `~/.tomo/settings.json` so `PUT /api/v1/arbiter/settings` never clobbers explicit CLI flags.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CliOverrides {
    pub editor: Option<String>,
    pub max_concurrency: Option<usize>,
}

#[derive(Clone)]
pub struct AppState {
    pub kernel: Arc<Mutex<Kernel>>,
    pub views: Arc<RwLock<ProjectedViews>>,
    pub drivers: Arc<Mutex<BTreeMap<AttemptId, DriverSupervisorHandle>>>,
    pub review_drivers: Arc<Mutex<BTreeMap<AttemptId, DriverSupervisorHandle>>>,
    pub verify_waiters: Arc<Mutex<BTreeMap<AttemptId, watch::Receiver<bool>>>>,
    pub review_cancel_requested: Arc<std::sync::Mutex<BTreeSet<AttemptId>>>,
    pub attempt_ops: Arc<std::sync::Mutex<BTreeMap<AttemptId, AttemptOpState>>>,
    pub active_turn_started_at: Arc<RwLock<BTreeMap<u64, Instant>>>,
    pub attempt_logs: Arc<RwLock<BTreeMap<u64, Vec<String>>>>,
    pub attempt_events: Arc<RwLock<BTreeMap<u64, Vec<AttemptLogEntry>>>>,
    pub attempt_meta: Arc<RwLock<BTreeMap<u64, AttemptRuntimeMeta>>>,
    pub pending_dag_launches: Arc<Mutex<Vec<PendingDagLaunch>>>,
    pub active_reviews: Arc<Mutex<BTreeSet<u64>>>,
    pub live_diff_sem: Arc<tokio::sync::Semaphore>,
    pub installed_clis: Arc<RwLock<Vec<String>>>,
    pub detected_editors: Arc<RwLock<Vec<DetectedEditor>>>,
    pub settings: Arc<RwLock<UserSettings>>,
    pub settings_write_lock: Arc<Mutex<()>>,
    pub settings_path: PathBuf,
    pub chat_store: Arc<Mutex<ChatStore>>,
    pub chat_events: broadcast::Sender<String>,
    pub in_flight_confirms: Arc<std::sync::Mutex<BTreeSet<u64>>>,
    pub cli_overrides: CliOverrides,
    pub next_log_seq: Arc<AtomicU64>,
    pub log_version: Arc<AtomicU64>,
    pub session_token: Arc<String>,
    pub bound_port: u16,
    pub editor_bin: String,
    pub human_principal: String,
    pub allow_tauri_origin: bool,
    pub shutting_down: Arc<AtomicBool>,
}

impl AppState {
    pub fn new(
        kernel: Kernel,
        session_token: String,
        bound_port: u16,
        editor_bin: String,
        human_principal: String,
    ) -> Self {
        let settings_path = kernel.state_dir().join("config").join("settings.json");
        let mut settings = load_settings(&settings_path);
        if !editor_bin.trim().is_empty() {
            settings.editor = editor_bin.clone();
        }
        Self::new_with_settings(
            kernel,
            session_token,
            bound_port,
            editor_bin,
            human_principal,
            settings,
            settings_path,
        )
    }

    pub fn new_with_settings(
        kernel: Kernel,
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
                "failed to eagerly create settings config directory"
            );
        }
        let chat_path = kernel.state_dir().join("chat.json");
        let chat_store = ChatStore::load(chat_path);
        let (chat_events, _) = broadcast::channel(128);
        Self {
            kernel: Arc::new(Mutex::new(kernel)),
            views: Arc::new(RwLock::new(ProjectedViews::new())),
            drivers: Arc::new(Mutex::new(BTreeMap::new())),
            review_drivers: Arc::new(Mutex::new(BTreeMap::new())),
            verify_waiters: Arc::new(Mutex::new(BTreeMap::new())),
            review_cancel_requested: Arc::new(std::sync::Mutex::new(BTreeSet::new())),
            attempt_ops: Arc::new(std::sync::Mutex::new(BTreeMap::new())),
            active_turn_started_at: Arc::new(RwLock::new(BTreeMap::new())),
            attempt_logs: Arc::new(RwLock::new(BTreeMap::new())),
            attempt_events: Arc::new(RwLock::new(BTreeMap::new())),
            attempt_meta: Arc::new(RwLock::new(BTreeMap::new())),
            pending_dag_launches: Arc::new(Mutex::new(Vec::new())),
            active_reviews: Arc::new(Mutex::new(BTreeSet::new())),
            live_diff_sem: Arc::new(tokio::sync::Semaphore::new(8)),
            installed_clis: Arc::new(RwLock::new(detect_installed_clis())),
            detected_editors: Arc::new(RwLock::new(detect_installed_editors())),
            settings: Arc::new(RwLock::new(settings)),
            settings_write_lock: Arc::new(Mutex::new(())),
            settings_path,
            chat_store: Arc::new(Mutex::new(chat_store)),
            chat_events,
            in_flight_confirms: Arc::new(std::sync::Mutex::new(BTreeSet::new())),
            cli_overrides: CliOverrides::default(),
            next_log_seq: Arc::new(AtomicU64::new(1)),
            log_version: Arc::new(AtomicU64::new(0)),
            session_token: Arc::new(session_token),
            bound_port,
            editor_bin,
            human_principal,
            allow_tauri_origin: false,
            shutting_down: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn with_cli_overrides(mut self, cli_overrides: CliOverrides) -> Self {
        self.cli_overrides = cli_overrides;
        self
    }

    pub fn with_tauri_origin(mut self) -> Self {
        self.allow_tauri_origin = true;
        self
    }

    /// F-01: Gracefully halts new task/followup/review/verify admission, cancels and awaits all
    /// registered coder & reviewer handles in parallel, awaits all tracked Verify & Merge tasks
    /// up to `timeout`, and quarantines any op not cleanly settled by deadline.
    pub async fn shutdown_gracefully(&self, timeout: Duration) {
        self.shutting_down.store(true, Ordering::Release);
        let deadline = Instant::now() + timeout;

        // Collect all known active attempt IDs across drivers, reviewers, and attempt_ops.
        let mut attempt_ids: BTreeSet<AttemptId> = BTreeSet::new();
        {
            let drivers = self.drivers.lock().await;
            attempt_ids.extend(drivers.keys().copied());
        }
        {
            let review_drivers = self.review_drivers.lock().await;
            attempt_ids.extend(review_drivers.keys().copied());
        }
        if let Ok(ops) = self.attempt_ops.lock() {
            for (&aid, &st) in ops.iter() {
                if !matches!(st, AttemptOpState::Idle | AttemptOpState::UnknownQuarantined) {
                    attempt_ids.insert(aid);
                }
            }
        }

        // Cancel & await all registered coder and reviewer handles concurrently within budget.
        let mut join_set = tokio::task::JoinSet::new();
        for aid in attempt_ids {
            let state = self.clone();
            join_set.spawn(async move {
                let stopped = cancel_and_wait_driver_stop(&state, aid).await;
                (aid, stopped)
            });
        }
        // Also await all tracked Verify & Merge task waiters concurrently within budget.
        let verify_rxs: Vec<(AttemptId, watch::Receiver<bool>)> = {
            let waiters = self.verify_waiters.lock().await;
            waiters
                .iter()
                .filter(|(_, rx)| !*rx.borrow())
                .map(|(&aid, rx)| (aid, rx.clone()))
                .collect()
        };
        for (aid, mut rx) in verify_rxs {
            join_set.spawn(async move {
                while !*rx.borrow() {
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
                (aid, true)
            });
        }

        while !join_set.is_empty() {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                join_set.abort_all();
                break;
            };
            match tokio::time::timeout(remaining, join_set.join_next()).await {
                Ok(Some(Ok((aid, false)))) => {
                    if let Ok(mut ops) = self.attempt_ops.lock() {
                        ops.insert(aid, AttemptOpState::UnknownQuarantined);
                    }
                }
                Ok(Some(Ok((_, true)))) => {}
                Ok(Some(Err(_))) => {}
                Ok(None) => break,
                Err(_) => {
                    join_set.abort_all();
                    break;
                }
            }
        }

        // Wait up to remaining deadline for all in-flight ops (including Verifying) to settle.
        loop {
            let has_inflight = self
                .attempt_ops
                .lock()
                .map(|ops| {
                    ops.values().any(|&st| {
                        !matches!(st, AttemptOpState::Idle | AttemptOpState::UnknownQuarantined)
                    })
                })
                .unwrap_or(false);
            let reviews_empty = self.active_reviews.lock().await.is_empty();
            let verifies_done = self
                .verify_waiters
                .lock()
                .await
                .values()
                .all(|rx| *rx.borrow());
            if !has_inflight && reviews_empty && verifies_done {
                break;
            }
            if Instant::now() >= deadline {
                // Fail-closed: quarantine any op that did not cleanly settle before deadline.
                if let Ok(mut ops) = self.attempt_ops.lock() {
                    for st in ops.values_mut() {
                        if !matches!(
                            *st,
                            AttemptOpState::Idle | AttemptOpState::UnknownQuarantined
                        ) {
                            *st = AttemptOpState::UnknownQuarantined;
                        }
                    }
                }
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

fn reject_if_shutting_down(state: &AppState) -> Result<(), (StatusCode, String)> {
    if state.shutting_down.load(Ordering::SeqCst) {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "server is shutting down".to_string(),
        ));
    }
    Ok(())
}

fn reserve_attempt_op(
    state: &AppState,
    aid: AttemptId,
    target: AttemptOpState,
) -> Result<OpReserveGuard, (StatusCode, String)> {
    reject_if_shutting_down(state)?;
    let mut ops = state
        .attempt_ops
        .lock()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "attempt_ops lock poisoned".to_string()))?;
    let cur = ops.get(&aid).copied().unwrap_or(AttemptOpState::Idle);
    if cur != AttemptOpState::Idle {
        let reason = match cur {
            AttemptOpState::Starting => "attempt is currently starting a turn",
            AttemptOpState::Running => "attempt driver is currently running",
            AttemptOpState::Reviewing => "cross-review is currently running for this attempt",
            AttemptOpState::Verifying => "verification & merge is currently running for this attempt",
            AttemptOpState::UnknownQuarantined => {
                "attempt is quarantined because a prior process stop could not be confirmed"
            }
            AttemptOpState::Idle => unreachable!(),
        };
        return Err((StatusCode::CONFLICT, reason.to_string()));
    }
    ops.insert(aid, target);
    Ok(OpReserveGuard::new(state.attempt_ops.clone(), aid, target))
}

fn session_matches_driver(sref: &SessionRef, driver_kind: &str) -> bool {
    match driver_kind {
        "claude" => sref.harness == "claude-code" || sref.harness == "claude",
        "codex" => sref.harness == "codex",
        "gemini" => sref.harness == "gemini",
        "opencode" => sref.harness == "opencode",
        "pi" => sref.harness == "pi",
        "cursor" => sref.harness == "cursor" || sref.harness == "cursor-agent",
        _ => false,
    }
}

fn is_pre_execution_resume_error(summary: &str) -> bool {
    let lower = summary.to_ascii_lowercase();
    const PATTERNS: &[&str] = &[
        "session",
        "resume",
        "not found",
        "no conversation",
        "invalid",
        "unknown thread",
        "thread_id",
        "expired",
    ];
    PATTERNS.iter().any(|p| lower.contains(p))
}

fn is_side_effect_or_output_event(summary: &str) -> bool {
    let trimmed = summary.trim_start();
    trimmed.starts_with("[assistant]")
        || trimmed.starts_with("[tool]")
        || trimmed.starts_with("[tool-err]")
        || trimmed.starts_with("[cmd]")
        || trimmed.starts_with("[cmd-done]")
        || trimmed.starts_with("[file]")
}

/// Maps prefixed driver/kernel log lines into structured `(kind, title, detail)` entries.
pub fn classify_log_line(line: &str) -> (&'static str, String, String) {
    let trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix("[tool-err]") {
        return ("tool_error", "Tool error".to_string(), rest.trim().to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[tool]") {
        let rest = rest.trim();
        if let Some((name, arg)) = rest.split_once(':') {
            return ("tool", name.trim().to_string(), arg.trim().to_string());
        }
        return ("tool", "Tool".to_string(), rest.to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[cmd-done]") {
        return ("cmd_done", "Command finished".to_string(), rest.trim().to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[cmd]") {
        return ("cmd", "Run command".to_string(), rest.trim().to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[file]") {
        return ("file", "File change".to_string(), rest.trim().to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[thinking]") {
        return ("thinking", "Thinking".to_string(), rest.trim().to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[assistant]") {
        return ("assistant", "Assistant".to_string(), rest.trim().to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[review]") {
        return ("review", "Cross-Review".to_string(), rest.trim().to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[user]") {
        return ("user", "Follow-up".to_string(), rest.trim().to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[verify]") {
        return ("verify", "Verification".to_string(), rest.trim().to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[error]") {
        return ("error", "Error".to_string(), rest.trim().to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[status]") {
        return ("status", "Status".to_string(), rest.trim().to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[plan]") {
        return ("plan", "Plan".to_string(), rest.trim().to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[rate-limit") {
        let detail = rest
            .split_once(']')
            .map(|(_, after)| after.trim())
            .unwrap_or(rest.trim());
        return ("rate_limit", "Rate limit / Auth".to_string(), detail.to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("[exit=") {
        if let Some((code, after)) = rest.split_once(']') {
            return (
                "exit",
                format!("Turn exit ({})", code.trim()),
                after.trim().to_string(),
            );
        }
        return ("exit", "Turn exit".to_string(), rest.trim().to_string());
    }
    ("status", "Log".to_string(), trimmed.to_string())
}

async fn append_attempt_log(state: &AppState, attempt_id: u64, line: String) {
    println!("[TOMO][Attempt #{attempt_id}] {line}");
    let (kind, title, detail) = classify_log_line(&line);
    let seq = state.next_log_seq.fetch_add(1, Ordering::SeqCst);
    let ts_ms = now_ms();
    {
        let mut logs = state.attempt_logs.write().await;
        let entry = logs.entry(attempt_id).or_default();
        entry.push(line);
        if entry.len() > 80 {
            let drain_count = entry.len() - 80;
            entry.drain(0..drain_count);
        }
    }
    {
        let mut events = state.attempt_events.write().await;
        let entry = events.entry(attempt_id).or_default();
        entry.push(AttemptLogEntry {
            seq,
            ts_ms,
            kind: kind.to_string(),
            title,
            detail,
        });
        if entry.len() > 300 {
            let drain_count = entry.len() - 300;
            entry.drain(0..drain_count);
        }
    }
    {
        let mut meta = state.attempt_meta.write().await;
        if let Some(m) = meta.get_mut(&attempt_id) {
            m.updated_at_ms = m.updated_at_ms.max(ts_ms);
        }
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
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub drivers: Option<Vec<String>>,
    #[serde(default)]
    pub bot_ids: Option<Vec<String>>,
    #[serde(default = "default_best_of_n")]
    pub best_of_n: usize,
    #[serde(default = "default_sandbox_tier")]
    pub sandbox_tier: String,
    #[serde(default)]
    pub depends_on: Vec<u64>,
    #[serde(default)]
    pub verify_recipe: Option<VerifyRecipeInput>,
    #[serde(default)]
    pub trust: Option<TrustLevel>,
    #[serde(default)]
    pub auto_review: bool,
}

#[derive(Debug, Deserialize)]
pub struct FollowUpRequest {
    pub prompt: String,
    #[serde(default)]
    pub driver: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ReviewRequest {
    #[serde(default)]
    pub reviewer_driver: Option<String>,
    #[serde(default)]
    pub reviewer_bot_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct LiveDiffResponse {
    pub attempt_id: u64,
    pub dirty: bool,
    pub files: Vec<String>,
    pub diff: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct VerifyMergeRequest {
    #[serde(default)]
    pub sandbox_tier: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct KernelLocksResponse {
    pub untrusted_min_sandbox: &'static str,
    pub zero_verify_merge_forbidden: bool,
    pub offline_verify_no_proxy: bool,
}

#[derive(Debug, Serialize)]
pub struct SettingsQueryResponse {
    pub settings: UserSettings,
    pub settings_path: String,
    pub installed_clis: Vec<String>,
    pub detected_editors: Vec<DetectedEditor>,
    pub kernel_locks: KernelLocksResponse,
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
    pub active_reviews: Vec<u64>,
    pub attempt_workspaces: BTreeMap<u64, u64>,
    pub attempt_drivers: BTreeMap<u64, String>,
    pub attempt_logs: BTreeMap<u64, Vec<String>>,
    pub attempt_events: BTreeMap<u64, Vec<AttemptLogEntry>>,
    pub attempt_meta: BTreeMap<u64, AttemptRuntimeMeta>,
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

fn sandbox_tier_label(tier: SandboxTier) -> &'static str {
    match tier {
        SandboxTier::LocalTrusted => "local",
        SandboxTier::NativeLightweight => "native",
        SandboxTier::ContainerOrRemote => "container",
    }
}

fn validate_driver_name(driver: &str) -> Result<(), (StatusCode, String)> {
    if matches!(
        driver,
        "claude" | "codex" | "gemini" | "opencode" | "pi" | "cursor" | "mock"
    ) {
        Ok(())
    } else {
        Err((
            StatusCode::BAD_REQUEST,
            format!("invalid driver '{driver}' (expected claude, codex, or mock)"),
        ))
    }
}

/// Validates and builds a frozen structured `VerificationRecipe` (F-01):
/// - Rejects empty program names and relative candidate-tree paths (e.g. `./verify`, `scripts/test.sh`)
/// - Requires either an absolute host executable path OR a bare command name resolved from host `PATH`
/// - Rejects shell/trampoline/no-op binaries (`sh`, `bash`, `env`, `true`, `false`, `:`, `xargs`, etc.).
fn build_validated_recipe(input: &VerifyRecipeInput) -> Result<VerificationRecipe, (StatusCode, String)> {
    validate_verify_program(&input.program).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let prog = input.program.trim();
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

fn non_empty_trimmed(val: &str) -> Option<String> {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn driver_overrides_from_settings(
    settings: &UserSettings,
    driver_kind: &str,
) -> (Option<String>, Option<bool>, Option<bool>, BTreeMap<String, String>) {
    let binary_override = match driver_kind {
        "claude" => non_empty_trimmed(&settings.claude_bin),
        "codex" => non_empty_trimmed(&settings.codex_bin),
        "gemini" => non_empty_trimmed(&settings.gemini_bin),
        "opencode" => non_empty_trimmed(&settings.opencode_bin),
        "pi" => non_empty_trimmed(&settings.pi_bin),
        "cursor" => non_empty_trimmed(&settings.cursor_bin),
        _ => None,
    };
    let keep_user_mcp = match driver_kind {
        "claude" => Some(settings.claude_keep_user_mcp),
        "codex" => Some(settings.codex_keep_user_mcp),
        "gemini" => Some(settings.gemini_keep_user_mcp),
        "opencode" => Some(settings.opencode_keep_user_mcp),
        "pi" => Some(settings.pi_keep_user_mcp),
        "cursor" => Some(settings.cursor_keep_user_mcp),
        _ => None,
    };
    let auto_system_proxy = Some(settings.auto_system_proxy);
    let proxy_env_overrides = settings.proxy_env_overrides();
    (
        binary_override,
        keep_user_mcp,
        auto_system_proxy,
        proxy_env_overrides,
    )
}

fn resolve_auto_review_driver(coder_driver: &str, settings: &UserSettings) -> String {
    if coder_driver == "mock" {
        return "mock".to_string();
    }
    match settings.default_review_driver.as_str() {
        "claude" | "codex" | "gemini" | "opencode" | "pi" | "cursor" | "mock" => {
            settings.default_review_driver.clone()
        }
        _ => match coder_driver {
            "claude" => "codex".to_string(),
            "codex" => "claude".to_string(),
            _ => "claude".to_string(),
        },
    }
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
        let allowed = allowed_origins.iter().any(|o| o == origin)
            || (state.allow_tauri_origin && TAURI_ALLOWED_ORIGINS.contains(&origin));
        if !allowed {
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

async fn notify_chat_channel_for_event(state: &AppState, ev: &EventEnvelope) {
    let (wid, aid_opt, summary) = match &ev.payload {
        KernelDomainEvent::AttentionRaised { attention } => {
            let Some(wid) = attention.work_item_id.or(ev.work_item_id) else {
                return;
            };
            (
                wid.0,
                attention.attempt_id.or(ev.attempt_id).map(|a| a.0),
                format!("需要你的确认（任务 #{}）：{}", wid.0, attention.summary),
            )
        }
        KernelDomainEvent::MergeCasCommitted { .. } => {
            let Some(wid) = ev.work_item_id else {
                return;
            };
            (
                wid.0,
                ev.attempt_id.map(|a| a.0),
                format!("任务 #{} 已通过校验并成功合并到目标分支。", wid.0),
            )
        }
        KernelDomainEvent::WorkStateChanged {
            to: WorkState::Failed,
            ..
        }
        | KernelDomainEvent::AttemptStateChanged {
            to: AttemptState::Failed,
            ..
        } => {
            let Some(wid) = ev.work_item_id else {
                return;
            };
            (
                wid.0,
                ev.attempt_id.map(|a| a.0),
                format!("任务 #{} 执行失败，请查看运行日志或直接回复跟进修复。", wid.0),
            )
        }
        _ => return,
    };

    let (role, bot_id, author_name) = if let Some(aid) = aid_opt {
        let meta_map = state.attempt_meta.read().await;
        if let Some(m) = meta_map.get(&aid) {
            if let (Some(bid), Some(bname)) = (&m.bot_id, &m.bot_name) {
                (ChatRole::Bot, Some(bid.clone()), bname.clone())
            } else {
                (ChatRole::Superagent, None, "SuperAgent".to_string())
            }
        } else {
            (ChatRole::Superagent, None, "SuperAgent".to_string())
        }
    } else {
        (ChatRole::Superagent, None, "SuperAgent".to_string())
    };

    let notified_channel = {
        let mut store = state.chat_store.lock().await;
        let Some(channel_id) = store.work_item_channel(wid).map(str::to_string) else {
            return;
        };
        // F-11: Dedup by monotonic kernel event_id so later follow-up rounds still notify while
        // projector replays / lagged resyncs never emit duplicate messages.
        if !store.mark_event_notified(ev.event_id) {
            return;
        }
        let linked_attempts = aid_opt.into_iter().collect();
        store.append_message(
            channel_id.clone(),
            role,
            bot_id,
            author_name,
            summary,
            now_ms(),
            None,
            vec![wid],
            linked_attempts,
            false,
        );
        if let Err(err) = store.save() {
            tracing::warn!(error = %err, "failed to persist chat notification");
        }
        channel_id
    };
    let _ = state.chat_events.send(notified_channel);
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
                Ok(ev) => {
                    apply_event_or_resync(&state, &ev).await;
                    notify_chat_channel_for_event(&state, &ev).await;
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let full = state.kernel.lock().await.event_log().to_vec();
                    *state.views.write().await = ProjectedViews::rebuild_from(&full);
                    // F-11: Replay missed notifications matching the 1024-entry broadcast window
                    // (event_id dedup guarantees zero duplicates).
                    let tail_start = full.len().saturating_sub(1024);
                    for ev in &full[tail_start..] {
                        notify_chat_channel_for_event(&state, ev).await;
                    }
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
        "default-src 'none'; script-src 'self' 'nonce-{nonce}'; style-src 'self' 'unsafe-inline'; connect-src 'self' ws://127.0.0.1:{0} ws://localhost:{0}; img-src 'self' data:; font-src 'none'; frame-ancestors 'none'",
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

async fn serve_app_js() -> Response {
    let mut resp = APP_JS.into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/javascript; charset=utf-8"),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

const BUILTIN_AVATAR_ARCH: &[u8] = include_bytes!("../../../web/public/avatars/avatar-arch.png");
const BUILTIN_AVATAR_CODEX: &[u8] = include_bytes!("../../../web/public/avatars/avatar-codex.png");
const BUILTIN_AVATAR_UI: &[u8] = include_bytes!("../../../web/public/avatars/avatar-ui.png");
const BUILTIN_AVATAR_OPS: &[u8] = include_bytes!("../../../web/public/avatars/avatar-ops.png");
const BUILTIN_AVATAR_SEC: &[u8] = include_bytes!("../../../web/public/avatars/avatar-sec.png");
const BUILTIN_AVATAR_MOCK: &[u8] = include_bytes!("../../../web/public/avatars/avatar-mock.png");
const MAX_CUSTOM_AVATAR_BYTES: usize = 512 * 1024;

fn sniff_avatar_image_format(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    // Reject SVG/HTML/XML explicitly and accept strictly PNG, JPEG, or WebP magic bytes.
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        Some(("png", "image/png"))
    } else if bytes.len() >= 3 && bytes[..3] == [0xFF, 0xD8, 0xFF] {
        Some(("jpg", "image/jpeg"))
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(("webp", "image/webp"))
    } else {
        None
    }
}

fn custom_avatars_dir() -> Result<std::path::PathBuf, String> {
    let settings_path = crate::settings::default_settings_path();
    let config_dir = crate::settings::ensure_settings_config_dir(&settings_path)?;
    let dir = config_dir.join("avatars");
    if !dir.exists() {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&dir)
            .map_err(|e| format!("failed to create avatars dir '{}': {e}", dir.display()))?;
    }
    Ok(dir)
}

async fn serve_builtin_avatar(Path(file): Path<String>) -> Response {
    let bytes = match file.as_str() {
        "avatar-arch.png" => BUILTIN_AVATAR_ARCH,
        "avatar-codex.png" => BUILTIN_AVATAR_CODEX,
        "avatar-ui.png" => BUILTIN_AVATAR_UI,
        "avatar-ops.png" => BUILTIN_AVATAR_OPS,
        "avatar-sec.png" => BUILTIN_AVATAR_SEC,
        "avatar-mock.png" => BUILTIN_AVATAR_MOCK,
        _ => return (StatusCode::NOT_FOUND, "avatar not found").into_response(),
    };
    let mut resp = bytes.into_response();
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=3600"),
    );
    resp
}

async fn serve_custom_avatar(Path(file): Path<String>) -> Response {
    if !crate::settings::is_valid_custom_avatar_file(&file) {
        return (StatusCode::BAD_REQUEST, "invalid avatar filename").into_response();
    }
    let content_type = match file.rsplit_once('.').map(|(_, e)| e) {
        Some("png") => "image/png",
        Some("jpg") => "image/jpeg",
        Some("webp") => "image/webp",
        _ => return (StatusCode::BAD_REQUEST, "unsupported avatar extension").into_response(),
    };
    let dir = match custom_avatars_dir() {
        Ok(d) => d,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    #[cfg(unix)]
    let bytes = {
        use nix::fcntl::{open, openat, OFlag};
        use nix::sys::stat::{fstat, Mode, SFlag};
        use std::io::Read;
        let Ok(dir_fd) = open(
            &dir,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        ) else {
            return (StatusCode::NOT_FOUND, "avatar not found").into_response();
        };
        let Ok(raw_fd) = openat(
            &dir_fd,
            file.as_str(),
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
            Mode::empty(),
        ) else {
            return (StatusCode::NOT_FOUND, "avatar not found").into_response();
        };
        let Ok(st) = fstat(&raw_fd) else {
            return (StatusCode::NOT_FOUND, "avatar not found").into_response();
        };
        if !SFlag::from_bits_truncate(st.st_mode).contains(SFlag::S_IFREG)
            || st.st_size < 0
            || st.st_size as usize > MAX_CUSTOM_AVATAR_BYTES
        {
            return (StatusCode::BAD_REQUEST, "invalid avatar file").into_response();
        }
        let mut f = std::fs::File::from(raw_fd);
        let mut buf = Vec::with_capacity((st.st_size as usize).min(MAX_CUSTOM_AVATAR_BYTES));
        if f.read_to_end(&mut buf).is_err() {
            return (StatusCode::INTERNAL_SERVER_ERROR, "failed to read avatar").into_response();
        }
        buf
    };
    #[cfg(not(unix))]
    let bytes = match std::fs::read(dir.join(&file)) {
        Ok(b) if b.len() <= MAX_CUSTOM_AVATAR_BYTES => b,
        _ => return (StatusCode::NOT_FOUND, "avatar not found").into_response(),
    };
    let mut resp = bytes.into_response();
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    resp
}

async fn upload_custom_avatar(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;
    reject_if_shutting_down(&state)?;
    if body.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "avatar payload is empty".to_string()));
    }
    if body.len() > MAX_CUSTOM_AVATAR_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("avatar exceeds maximum size of {MAX_CUSTOM_AVATAR_BYTES} bytes"),
        ));
    }
    let Some((ext, _mime)) = sniff_avatar_image_format(&body) else {
        return Err((
            StatusCode::BAD_REQUEST,
            "unsupported image format (only binary PNG, JPEG, or WebP allowed; SVG/HTML rejected)"
                .to_string(),
        ));
    };
    use sha2::{Digest, Sha256};
    let hash = hex::encode(Sha256::digest(&body));
    let file_name = format!("{}.{ext}", &hash[..16]);
    let dir = custom_avatars_dir().map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;

    #[cfg(unix)]
    {
        use nix::fcntl::{open, openat, renameat, OFlag};
        use nix::sys::stat::{fchmod, fstat, Mode, SFlag};
        use nix::unistd::{unlinkat, UnlinkatFlags};
        use std::io::Write;
        let dir_fd = open(
            &dir,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to open avatars directory: {e}"),
            )
        })?;
        let st = fstat(&dir_fd).map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to stat avatars directory: {e}"),
            )
        })?;
        if !SFlag::from_bits_truncate(st.st_mode).contains(SFlag::S_IFDIR) {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "avatars path is not a directory".to_string(),
            ));
        }
        let _ = fchmod(&dir_fd, Mode::from_bits_truncate(0o700));
        let tmp_name = format!(".{file_name}.tmp.{}", std::process::id());
        let _ = unlinkat(&dir_fd, tmp_name.as_str(), UnlinkatFlags::NoRemoveDir);
        let raw_fd = openat(
            &dir_fd,
            tmp_name.as_str(),
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::from_bits_truncate(0o600),
        )
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to create temp avatar file: {e}"),
            )
        })?;
        let _ = fchmod(&raw_fd, Mode::from_bits_truncate(0o600));
        let mut f = std::fs::File::from(raw_fd);
        if let Err(e) = f.write_all(&body).and_then(|()| f.sync_all()) {
            let _ = unlinkat(&dir_fd, tmp_name.as_str(), UnlinkatFlags::NoRemoveDir);
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to write avatar file: {e}"),
            ));
        }
        drop(f);
        if let Err(e) = renameat(&dir_fd, tmp_name.as_str(), &dir_fd, file_name.as_str()) {
            let _ = unlinkat(&dir_fd, tmp_name.as_str(), UnlinkatFlags::NoRemoveDir);
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to commit avatar file: {e}"),
            ));
        }
    }
    #[cfg(not(unix))]
    {
        std::fs::write(dir.join(&file_name), &body).map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to save avatar file: {e}"),
            )
        })?;
    }

    Ok(Json(serde_json::json!({
        "ok": true,
        "avatar_id": format!("custom:{file_name}"),
        "url": format!("/api/v1/avatars/{file_name}"),
    })))
}

async fn serve_app_css() -> Response {
    let mut resp = APP_CSS.into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/css; charset=utf-8"),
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

    let active_reviews: Vec<u64> = state.active_reviews.lock().await.iter().copied().collect();
    let attempt_logs = state.attempt_logs.read().await.clone();
    let attempt_events = state.attempt_events.read().await.clone();
    let mut attempt_meta = state.attempt_meta.read().await.clone();
    // F-17: Accumulate ONLY active turn duration (never count idle human wait time).
    {
        let active_turns = state.active_turn_started_at.read().await;
        for (aid, meta) in attempt_meta.iter_mut() {
            if let Some(turn_started) = active_turns.get(aid) {
                meta.elapsed_ms = meta
                    .elapsed_ms
                    .saturating_add(turn_started.elapsed().as_millis() as u64);
            }
        }
    }

    // Single read lock guarantees all 5 views share the exact same monotonic cursor (F-17).
    let views = state.views.read().await;
    let (cursor, inbox) = views.inbox.snapshot();
    let (_, diffs) = views.diffs.snapshot();
    let (_, kanban) = views.kanban.snapshot();
    let (_, dag) = views.dag.snapshot();
    let (_, timeline) = views.timeline.snapshot();

    let installed_clis = state.installed_clis.read().await.clone();

    Json(ViewsResponse {
        cursor,
        repo_path,
        default_target_ref,
        state_dir,
        workspaces_dir,
        installed_clis,
        active_reviews,
        attempt_workspaces,
        attempt_drivers,
        attempt_logs,
        attempt_events,
        attempt_meta,
        inbox,
        diffs,
        kanban,
        dag,
        timeline,
    })
}

async fn build_settings_response(state: &AppState, redact: bool) -> SettingsQueryResponse {
    let settings = {
        let s = state.settings.read().await;
        if redact {
            s.redacted_for_public()
        } else {
            s.clone()
        }
    };
    let installed_clis = state.installed_clis.read().await.clone();
    let detected_editors = state.detected_editors.read().await.clone();
    SettingsQueryResponse {
        settings,
        settings_path: state.settings_path.to_string_lossy().to_string(),
        installed_clis,
        detected_editors,
        kernel_locks: KernelLocksResponse {
            untrusted_min_sandbox: "native",
            zero_verify_merge_forbidden: true,
            offline_verify_no_proxy: true,
        },
    }
}

/// Public read-only settings endpoint (F-01): masks proxy URL userinfo credentials.
async fn query_settings(State(state): State<AppState>) -> Json<SettingsQueryResponse> {
    Json(build_settings_response(&state, true).await)
}

/// Authenticated Arbiter settings read endpoint (F-01): returns full unredacted settings.
async fn arbiter_get_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<SettingsQueryResponse>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;
    Ok(Json(build_settings_response(&state, false).await))
}

/// F-07: Serializes `validate -> save_settings_atomic -> publish in-memory` inside a single
/// detached non-cancellable task guarded by `settings_write_lock` so concurrent PUTs or client
/// disconnects can never split disk vs memory state.
async fn update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(raw_val): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;

    let has_router_mode = raw_val.get("superagent_router_mode").is_some();
    let has_auto_dispatch = raw_val.get("superagent_auto_dispatch").is_some();
    let req: UserSettings = serde_json::from_value(raw_val)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid settings JSON: {e}")))?;

    tokio::spawn(async move {
        let _write_guard = state.settings_write_lock.lock().await;

        // F-07: Preserve newer Chat organization state (`chat_categories`, `chat_groups`,
        // `bot_category_map`, `pinned_channel_ids`) managed via `/api/v1/chat/organization` —
        // and preserve `superagent_router_mode` / `superagent_auto_dispatch` when omitted from
        // the incoming payload — so full Settings PUT never clobbers newer chat edits!
        let existing = state.settings.read().await.clone();
        let mut merged = req;
        merged.chat_categories = existing.chat_categories;
        merged.chat_groups = existing.chat_groups;
        merged.bot_category_map = existing.bot_category_map;
        merged.pinned_channel_ids = existing.pinned_channel_ids;
        if !has_router_mode {
            merged.superagent_router_mode = existing.superagent_router_mode;
        }
        if !has_auto_dispatch {
            merged.superagent_auto_dispatch = existing.superagent_auto_dispatch;
        }

        // Prune any preserved group/pin references to bots that were removed in `merged.bots`.
        let next_bot_ids: BTreeSet<String> = merged
            .bots
            .iter()
            .map(|b| b.id.trim().to_string())
            .collect();
        merged.chat_groups.retain_mut(|grp| {
            grp.member_bot_ids
                .retain(|mid| next_bot_ids.contains(mid.trim()));
            !grp.member_bot_ids.is_empty()
        });
        let next_group_ids: BTreeSet<String> = merged
            .chat_groups
            .iter()
            .map(|g| g.id.trim().to_string())
            .collect();
        merged.pinned_channel_ids.retain(|ch| {
            if let Some(gid) = ch.strip_prefix("group:") {
                next_group_ids.contains(gid)
            } else if let Some(bid) = ch.strip_prefix("bot:") {
                next_bot_ids.contains(bid)
            } else {
                true
            }
        });

        // F-10: Normalize bot & chat text fields before validating, persisting, and publishing.
        let req = merged.normalized();
        validate_settings(&req, validate_verify_program)
            .map_err(|e| (StatusCode::BAD_REQUEST, e))?;

        let canonical_repo = state.kernel.lock().await.authoritative_repo.clone();
        if settings_path_overlaps_repo(&state.settings_path, &canonical_repo) {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "settings_path overlaps target repository; refusing write".to_string(),
            ));
        }

        let path = state.settings_path.clone();
        let to_save = req.clone();
        let save_outcome = tokio::task::spawn_blocking(move || {
            save_settings_atomic_detailed(&path, &to_save)
        })
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("settings save task failed: {e}"),
            )
        })?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;

        // F-17: If persist() already replaced the file on disk, ALWAYS publish in-memory
        // settings even if post-rename parent-dir sync_all() warned, so disk & memory never split!
        if let SaveSettingsOutcome::SavedWithoutDirSync(sync_err) = save_outcome {
            tracing::warn!(error = %sync_err, "settings persisted on disk but parent dir sync_all failed");
        }
        *state.settings.write().await = req.clone();
        Ok(Json(serde_json::json!({
            "ok": true,
            "settings": req,
        })))
    })
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("settings update task failed: {e}"),
        )
    })?
}

async fn redetect_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;

    let (clis, editors) = tokio::task::spawn_blocking(|| {
        (detect_installed_clis(), detect_installed_editors())
    })
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("redetect task failed: {e}"),
        )
    })?;

    *state.installed_clis.write().await = clis.clone();
    *state.detected_editors.write().await = editors.clone();

    Ok(Json(serde_json::json!({
        "ok": true,
        "installed_clis": clis,
        "detected_editors": editors,
    })))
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

fn collect_live_diff_blocking(
    attempt_id: u64,
    ws_path: PathBuf,
    expected_dev_ino: Option<(u64, u64)>,
) -> Result<LiveDiffResponse, String> {
    // F-01, F-02, F-08, F-16: Delegate strictly to ade_workspace::collect_safe_live_diff_checked
    // (O_NOFOLLOW pinned fd + expected (dev, ino) verification, dynamic filter overrides, bounded streaming reads).
    let safe = ade_workspace::collect_safe_live_diff_checked(
        &ws_path,
        expected_dev_ino,
        MAX_LIVE_DIFF_BYTES,
        MAX_LIVE_DIFF_FILES,
        LIVE_DIFF_TIMEOUT,
    )
    .map_err(|e| e.to_string())?;

    let mut diff = safe.diff;
    if safe.truncated && !diff.contains("truncated") {
        diff.push_str("\n... [diff truncated at 128 KB]\n");
    }

    // F-07: Quarantine secret-bearing live diffs (never expose raw secrets on unauthenticated query).
    if crate::wal::patch_contains_secret_indicator(&diff) {
        diff = "[QUARANTINED: secret indicator detected in live diff — inspect workspace locally]"
            .to_string();
    }

    Ok(LiveDiffResponse {
        attempt_id,
        dirty: safe.dirty,
        files: safe.files,
        diff,
    })
}

async fn query_live_diff(
    State(state): State<AppState>,
    Path(attempt_id): Path<u64>,
) -> Result<Json<LiveDiffResponse>, (StatusCode, String)> {
    // F-08: Acquire an owned semaphore permit and move it INTO spawn_blocking so
    // HTTP client disconnect cannot prematurely release the permit while git runs!
    let permit = state
        .live_diff_sem
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "live-diff limiter closed".to_string(),
            )
        })?;

    let (ws_path, expected_dev_ino) = {
        let k = state.kernel.lock().await;
        let a = k
            .attempts
            .get(&AttemptId(attempt_id))
            .ok_or_else(|| (StatusCode::NOT_FOUND, format!("attempt {attempt_id} not found")))?;
        let ws_id = a.workspace_id.ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                format!("attempt {attempt_id} has no workspace"),
            )
        })?;
        // F-02: Verify physical directory identity & extract expected (dev, ino) for pinned fd check.
        let ws_path = k
            .workspaces
            .verify_workspace_identity(ws_id)
            .map_err(|e| match e {
                ade_workspace::WorkspaceError::NotFound(_) => (StatusCode::NOT_FOUND, e.to_string()),
                other => (StatusCode::CONFLICT, other.to_string()),
            })?;
        let expected_dev_ino = k
            .workspaces
            .expected_physical_dev_ino(ws_id)
            .map_err(|e| match e {
                ade_workspace::WorkspaceError::NotFound(_) => (StatusCode::NOT_FOUND, e.to_string()),
                other => (StatusCode::CONFLICT, other.to_string()),
            })?;
        (ws_path, expected_dev_ino)
    };

    let res = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        collect_live_diff_blocking(attempt_id, ws_path, expected_dev_ino)
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("live-diff task failed: {e}")))?
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;

    Ok(Json(res))
}

async fn ws_readonly(ws: WebSocketUpgrade, State(state): State<AppState>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_ws_readonly(socket, state))
}

async fn handle_ws_readonly(mut socket: WebSocket, state: AppState) {
    let mut last_sent_cursor = 0u64;
    let mut last_sent_log_ver = 0u64;
    let mut interval = tokio::time::interval(Duration::from_millis(80));
    let mut chat_rx = state.chat_events.subscribe();
    loop {
        tokio::select! {
            chat_ev = chat_rx.recv() => {
                match chat_ev {
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {
                        // F-15: Do NOT emit raw private channel/group/bot IDs on unauthenticated
                        // `/ws/readonly`; emit a minimal wake signal so authenticated UI refreshes.
                        let msg = serde_json::json!({
                            "type": "chat_updated",
                        });
                        if socket.send(Message::Text(msg.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => {}
                }
            }
            _ = interval.tick() => {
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

async fn cancel_and_wait_handle(
    handles: &Mutex<BTreeMap<AttemptId, DriverSupervisorHandle>>,
    attempt_id: AttemptId,
) -> Option<bool> {
    let mut rx_opt = {
        let mut map = handles.lock().await;
        map.get_mut(&attempt_id).map(|h| {
            if let Some(tx) = h.cancel_tx.take() {
                let _ = tx.send(());
            }
            h.stop_rx.clone()
        })
    };
    let rx = rx_opt.as_mut()?;
    if *rx.borrow() == DriverStopState::ConfirmedStopped {
        return Some(true);
    }
    if *rx.borrow() == DriverStopState::Unknown {
        return Some(false);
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
    Some(wait_res.unwrap_or(false))
}

/// F-03(A) & F-04(1)-(3): Cancels and confirms stop across BOTH coder drivers AND reviewers,
/// and consults `attempt_ops` when no handle is registered (never returning `true` for
/// `Starting`, `Running`, `Reviewing`, `Verifying`, or `UnknownQuarantined`).
async fn cancel_and_wait_driver_stop(state: &AppState, attempt_id: AttemptId) -> bool {
    // Check sticky quarantine first (F-04(2))
    let op_before = state
        .attempt_ops
        .lock()
        .map(|ops| ops.get(&attempt_id).copied().unwrap_or(AttemptOpState::Idle))
        .unwrap_or(AttemptOpState::UnknownQuarantined);
    if op_before == AttemptOpState::UnknownQuarantined {
        return false;
    }

    let coder_res = cancel_and_wait_handle(&state.drivers, attempt_id).await;

    // F-04(A): Synchronize on `review_drivers` before checking for a registered handle:
    // if `attempt_ops` is `Reviewing` and no handle is registered yet, record cancel intent
    // in `review_cancel_requested` so late registration sees it and aborts before spawning!
    {
        let rev_map = state.review_drivers.lock().await;
        let is_reviewing = state
            .attempt_ops
            .lock()
            .map(|ops| ops.get(&attempt_id).copied() == Some(AttemptOpState::Reviewing))
            .unwrap_or(false);
        if is_reviewing && !rev_map.contains_key(&attempt_id) {
            if let Ok(mut pending_cancels) = state.review_cancel_requested.lock() {
                pending_cancels.insert(attempt_id);
            }
        }
    }

    let reviewer_res = cancel_and_wait_handle(&state.review_drivers, attempt_id).await;

    if coder_res == Some(false) || reviewer_res == Some(false) {
        if let Ok(mut ops) = state.attempt_ops.lock() {
            ops.insert(attempt_id, AttemptOpState::UnknownQuarantined);
        }
        return false;
    }

    if state.active_reviews.lock().await.contains(&attempt_id.0) {
        return false;
    }

    // F-03(A): When no live handle was registered (or after waiting), confirm `attempt_ops == Idle`.
    let op_after = state
        .attempt_ops
        .lock()
        .map(|ops| ops.get(&attempt_id).copied().unwrap_or(AttemptOpState::Idle))
        .unwrap_or(AttemptOpState::UnknownQuarantined);
    if coder_res.is_none() && reviewer_res.is_none() {
        op_after == AttemptOpState::Idle
    } else {
        op_after != AttemptOpState::UnknownQuarantined
            && op_after != AttemptOpState::Running
            && op_after != AttemptOpState::Reviewing
            && op_after != AttemptOpState::Starting
    }
}

struct DriverTurnLaunch {
    attempt_id: AttemptId,
    turn_num: u32,
    ws_path: PathBuf,
    state_dir: PathBuf,
    auth_repo: PathBuf,
    title: String,
    original_prompt: String,
    prompt: String,
    last_diff_summary: Option<String>,
    driver_kind: String,
    resume: Option<SessionRef>,
    sandbox_tier: SandboxTier,
    sandbox_iso: ade_proto::IsolationCapabilities,
    sandbox: Option<Box<dyn SandboxProvider>>,
    auto_review: bool,
}

async fn spawn_attempt_driver_task(state: AppState, launch: DriverTurnLaunch) {
    let attempt_id = launch.attempt_id;
    let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
    let (stop_tx, stop_rx) = watch::channel(DriverStopState::Running);

    // F-01 & F-03: Atomically transition Starting -> Running; abort if shutting down,
    // cancelled, or quarantined before spawn.
    let admitted_to_run = {
        let mut ops = state.attempt_ops.lock().unwrap();
        if state.shutting_down.load(Ordering::SeqCst) {
            if ops.get(&attempt_id).copied() == Some(AttemptOpState::Starting) {
                ops.insert(attempt_id, AttemptOpState::Idle);
            }
            false
        } else {
            match ops.get(&attempt_id).copied() {
                Some(AttemptOpState::Starting) => {
                    ops.insert(attempt_id, AttemptOpState::Running);
                    if let Ok(mut pending_cancels) = state.review_cancel_requested.lock() {
                        pending_cancels.remove(&attempt_id);
                    }
                    true
                }
                _ => false,
            }
        }
    };
    if !admitted_to_run {
        let _ = stop_tx.send(DriverStopState::ConfirmedStopped);
        return;
    }

    state.drivers.lock().await.insert(
        attempt_id,
        DriverSupervisorHandle {
            cancel_tx: Some(cancel_tx),
            stop_rx,
        },
    );

    tokio::spawn(async move {
        let mut op_guard = LiveProcessOpGuard::new(
            state.attempt_ops.clone(),
            attempt_id,
            AttemptOpState::Running,
            stop_tx,
        );
        let started_at = Instant::now();
        state
            .active_turn_started_at
            .write()
            .await
            .insert(attempt_id.0, started_at);

        let turn_num = launch.turn_num.max(1);
        let new_turns_used = {
            let mut k = state.kernel.lock().await;
            if let Some(a) = k.attempts.get_mut(&attempt_id) {
                a.turns_used = a.turns_used.saturating_add(1);
                a.turns_used
            } else {
                turn_num
            }
        };
        {
            let mut meta = state.attempt_meta.write().await;
            if let Some(m) = meta.get_mut(&attempt_id.0) {
                m.turns_used = new_turns_used;
                m.driver = launch.driver_kind.clone();
                m.workspace_path = Some(launch.ws_path.to_string_lossy().to_string());
            }
        }

        if launch.driver_kind == "mock" {
            append_attempt_log(
                &state,
                attempt_id.0,
                format!(
                    "[status] Starting driver 'mock' (turn #{turn_num}) in {}",
                    launch.ws_path.display()
                ),
            )
            .await;
            let file_name = if turn_num == 1 {
                format!("tomo-attempt-{}.md", attempt_id.0)
            } else {
                format!("tomo-attempt-{}-turn-{}.md", attempt_id.0, turn_num)
            };
            let content = format!(
                "# TOMO Mock Task Summary\n\n- Attempt: {}\n- Turn: {}\n- Title: {}\n- Prompt: {}\n",
                attempt_id.0, turn_num, launch.title, launch.prompt
            );
            let write_res = write_mock_summary_no_symlink(&launch.ws_path, &file_name, &content);
            let elapsed_ms = started_at.elapsed().as_millis() as u64;
            state.active_turn_started_at.write().await.remove(&attempt_id.0);

            let (log_msg, total_elapsed_ms, clean_snapshot_recorded) = {
                let mut k = state.kernel.lock().await;
                let total = if let Some(a) = k.attempts.get_mut(&attempt_id) {
                    a.active_wall_ms = a.active_wall_ms.saturating_add(elapsed_ms);
                    a.active_wall_ms
                } else {
                    elapsed_ms
                };
                let (msg, recorded) = match write_res {
                    Ok(()) => {
                        if let Err(err) = k.commit_working_tree_if_dirty(
                            &launch.ws_path,
                            &format!("tomo(mock): {}", launch.title),
                        ) {
                            let msg = format!("[error] Mock workspace commit blocked: {err}");
                            let _ = k.escalate_attempt_to_human(
                                attempt_id,
                                WaitReason::FlakyOrInfra,
                                "mock-commit-failed",
                                msg.clone(),
                                now_ms(),
                            );
                            (msg, false)
                        } else {
                            let summary = format!(
                                "mock driver completed turn #{turn_num} for '{}'",
                                launch.title
                            );
                            // F-10: Do NOT swallow record_candidate_diff_and_attention errors!
                            match k.record_candidate_diff_and_attention(
                                attempt_id,
                                &summary,
                                launch.sandbox_tier,
                                now_ms(),
                            ) {
                                Ok(_) => (format!("[assistant] {summary}"), true),
                                Err(err) => {
                                    let msg = format!(
                                        "[error] Failed to record mock candidate diff/attention: {err}"
                                    );
                                    let _ = k.escalate_attempt_to_human(
                                        attempt_id,
                                        WaitReason::FlakyOrInfra,
                                        "mock-record-diff-failed",
                                        msg.clone(),
                                        now_ms(),
                                    );
                                    (msg, false)
                                }
                            }
                        }
                    }
                    Err(err) => {
                        let msg = format!("[error] Mock driver refused unsafe write: {err}");
                        let _ = k.escalate_attempt_to_human(
                            attempt_id,
                            WaitReason::FlakyOrInfra,
                            "mock-write-blocked",
                            msg.clone(),
                            now_ms(),
                        );
                        (msg, false)
                    }
                };
                (msg, total, recorded)
            };
            {
                let mut meta = state.attempt_meta.write().await;
                if let Some(m) = meta.get_mut(&attempt_id.0) {
                    m.elapsed_ms = total_elapsed_ms;
                    m.updated_at_ms = m.updated_at_ms.max(now_ms());
                }
            }
            append_attempt_log(&state, attempt_id.0, log_msg).await;
            if launch.auto_review
                && clean_snapshot_recorded
                && !state.shutting_down.load(Ordering::SeqCst)
            {
                // F-04: Atomic Running -> Reviewing handoff without ever flashing through Idle!
                if op_guard.transition_running_to_reviewing() {
                    let pre_reserved = OpReserveGuard::new(
                        state.attempt_ops.clone(),
                        attempt_id,
                        AttemptOpState::Reviewing,
                    );
                    let settings_snap = state.settings.read().await.clone();
                    let reviewer_driver =
                        resolve_auto_review_driver(&launch.driver_kind, &settings_snap);
                    if let Err((_, err)) = start_readonly_review_for_attempt_inner(
                        state.clone(),
                        attempt_id.0,
                        Some(reviewer_driver),
                        None,
                        Some(pre_reserved),
                    )
                    .await
                    {
                        append_attempt_log(
                            &state,
                            attempt_id.0,
                            format!("[review] Auto-review skipped: {err}"),
                        )
                        .await;
                    }
                }
            } else {
                op_guard.finish_confirmed_stopped();
            }
            return;
        }

        let mut admitted_sandbox_opt = launch.sandbox;
        let mut current_resume = launch
            .resume
            .clone()
            .filter(|s| session_matches_driver(s, &launch.driver_kind));
        let mut current_prompt = launch.prompt.clone();
        let mut final_summary = format!("{} turn completed", launch.driver_kind);
        let mut final_exit_code: Option<i32> = None;
        let mut saw_terminated = false;
        let mut was_cancelled = false;
        let mut saw_rate_limit_or_auth = false;
        let mut confirmed_stopped = true;
        let mut start_failed = false;

        for attempt_pass in 0..2u8 {
            let pass_started = Instant::now();
            let mode_note = if current_resume.is_some() {
                "resume"
            } else if attempt_pass > 0 {
                "cold-start-fallback"
            } else {
                "fresh"
            };
            append_attempt_log(
                &state,
                attempt_id.0,
                format!(
                    "[status] Starting driver '{}' (turn #{turn_num}, {mode_note}) in {}",
                    launch.driver_kind,
                    launch.ws_path.display()
                ),
            )
            .await;

            let settings_snap = state.settings.read().await.clone();
            let (binary_override, keep_user_mcp, auto_system_proxy, proxy_env_overrides) =
                driver_overrides_from_settings(&settings_snap, &launch.driver_kind);
            // F-02: Eagerly ensure private settings config dir exists (0700, non-symlink) so
            // Seatbelt always compiles `(deny file-read*/file-write* (subpath ".../config"))`.
            if let Err(err) = ensure_settings_config_dir(&state.settings_path) {
                let msg = format!("[error] Settings config directory check failed: {err}");
                append_attempt_log(&state, attempt_id.0, msg.clone()).await;
                let mut k = state.kernel.lock().await;
                let _ = k.escalate_attempt_to_human(
                    attempt_id,
                    WaitReason::FlakyOrInfra,
                    "settings-config-dir-invalid",
                    msg,
                    now_ms(),
                );
                start_failed = true;
                break;
            }
            // F-02: Include exact settings_path (literal + canonical) in sandbox deny-read set.
            let mut denied_read_paths = vec![launch.state_dir.clone(), launch.auth_repo.clone()];
            for p in canonical_settings_deny_paths(&state.settings_path) {
                if !denied_read_paths.contains(&p) {
                    denied_read_paths.push(p);
                }
            }
            let spec = TurnStartSpec {
                attempt_id,
                epoch: AttemptEpoch(1),
                turn_id: TurnId(u64::from(turn_num)),
                work_dir: launch.ws_path.clone(),
                prompt: current_prompt.clone(),
                role: DriverRole::Coder,
                resume: current_resume.clone(),
                sandbox_tier: launch.sandbox_tier,
                kernel_port: Some(state.bound_port),
                denied_read_paths,
                extra_writable_paths: Vec::new(),
                binary_override,
                keep_user_mcp,
                auto_system_proxy,
                proxy_env_overrides,
            };

            let pass_sandbox = match admitted_sandbox_opt.take() {
                Some(sb) => Ok(sb),
                None => select_sandbox_strict(launch.sandbox_tier),
            };
            let handler_res = match pass_sandbox {
                Ok(sb) => match launch.driver_kind.as_str() {
                    "claude" => ClaudeCodeDriver::new(launch.sandbox_iso.clone())
                        .start_live_turn_with_sandbox(&spec, sb),
                    "codex" => CodexDriver::new(launch.sandbox_iso.clone())
                        .start_live_turn_with_sandbox(&spec, sb),
                    "gemini" => GeminiDriver::new(launch.sandbox_iso.clone())
                        .start_live_turn_with_sandbox(&spec, sb),
                    "opencode" => OpenCodeDriver::new(launch.sandbox_iso.clone())
                        .start_live_turn_with_sandbox(&spec, sb),
                    "pi" => PiDriver::new(launch.sandbox_iso.clone())
                        .start_live_turn_with_sandbox(&spec, sb),
                    "cursor" => CursorDriver::new(launch.sandbox_iso.clone())
                        .start_live_turn_with_sandbox(&spec, sb),
                    _ => {
                        append_attempt_log(
                            &state,
                            attempt_id.0,
                            format!("[error] Unsupported driver '{}'", launch.driver_kind),
                        )
                        .await;
                        state.active_turn_started_at.write().await.remove(&attempt_id.0);
                        op_guard.finish_confirmed_stopped();
                        return;
                    }
                },
                Err(e) => Err(e),
            };

            let mut handler = match handler_res {
                Ok(h) => h,
                Err(err) => {
                    let msg = format!(
                        "[error] Driver '{}' failed to start: {err}",
                        launch.driver_kind
                    );
                    append_attempt_log(&state, attempt_id.0, msg.clone()).await;
                    let mut k = state.kernel.lock().await;
                    let _ = k.escalate_attempt_to_human(
                        attempt_id,
                        WaitReason::FlakyOrInfra,
                        "driver-start-failed",
                        msg,
                        now_ms(),
                    );
                    start_failed = true;
                    break;
                }
            };

            final_summary = format!("{} turn completed", launch.driver_kind);
            final_exit_code = None;
            saw_terminated = false;
            was_cancelled = false;
            saw_rate_limit_or_auth = false;
            let mut saw_side_effect_or_output = false;
            let max_ticks = 6_000u32;

            for _ in 0..max_ticks {
                if cancel_rx.try_recv().is_ok() {
                    was_cancelled = true;
                    let _ = handler.cancel_turn();
                    break;
                }
                while let Some(ev) = handler.poll_domain_event() {
                    if let Some(sref) = handler.session_ref() {
                        let sid = sref.session_id.clone();
                        {
                            let mut k = state.kernel.lock().await;
                            if let Some(a) = k.attempts.get_mut(&attempt_id) {
                                a.session_ref = Some(sref);
                            }
                        }
                        {
                            let mut meta = state.attempt_meta.write().await;
                            if let Some(m) = meta.get_mut(&attempt_id.0) {
                                m.session_id = Some(sid);
                            }
                        }
                    }
                    match ev.payload {
                        ActorEvent::PlanProposed { ref summary, .. } => {
                            saw_side_effect_or_output = true;
                            append_attempt_log(&state, attempt_id.0, format!("[plan] {summary}"))
                                .await;
                        }
                        ActorEvent::ArtifactEmitted { .. }
                        | ActorEvent::CapabilityRequested { .. } => {
                            saw_side_effect_or_output = true;
                        }
                        ActorEvent::ProgressUpdated { ref summary, .. } => {
                            if is_side_effect_or_output_event(summary) {
                                saw_side_effect_or_output = true;
                            }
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
            confirmed_stopped = handler.is_process_stopped();

            if let Some(sref) = handler.session_ref() {
                let sid = sref.session_id.clone();
                {
                    let mut k = state.kernel.lock().await;
                    if let Some(a) = k.attempts.get_mut(&attempt_id) {
                        a.session_ref = Some(sref);
                    }
                }
                {
                    let mut meta = state.attempt_meta.write().await;
                    if let Some(m) = meta.get_mut(&attempt_id.0) {
                        m.session_id = Some(sid);
                    }
                }
            }

            let pass_elapsed_ms = pass_started.elapsed().as_millis() as u64;
            // F-13: Only trigger Level 2 cold-start fallback when ZERO tool/cmd/file/assistant
            // events occurred AND exit summary indicates a pre-execution session/resume error.
            let should_level2_fallback = attempt_pass == 0
                && current_resume.is_some()
                && !was_cancelled
                && !saw_rate_limit_or_auth
                && saw_terminated
                && final_exit_code != Some(0)
                && !saw_side_effect_or_output
                && is_pre_execution_resume_error(&final_summary)
                && pass_elapsed_ms < 15_000
                && confirmed_stopped;

            if should_level2_fallback {
                append_attempt_log(
                    &state,
                    attempt_id.0,
                    "[status] Native session resume failed pre-execution; retrying cold-start with context...".to_string(),
                )
                .await;
                let diff_ctx = launch
                    .last_diff_summary
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("(no prior diff summary)");
                current_resume = None;
                current_prompt = format!(
                    "You are continuing an existing coding task in this workspace.\n\
                     Original task title: {}\n\
                     Original prompt: {}\n\
                     Current diff summary:\n{}\n\n\
                     Follow-up instruction from user:\n{}",
                    launch.title, launch.original_prompt, diff_ctx, launch.prompt
                );
                continue;
            }
            break;
        }

        state.active_turn_started_at.write().await.remove(&attempt_id.0);
        let elapsed_ms = started_at.elapsed().as_millis() as u64;
        let total_elapsed_ms = {
            let mut k = state.kernel.lock().await;
            if let Some(a) = k.attempts.get_mut(&attempt_id) {
                a.active_wall_ms = a.active_wall_ms.saturating_add(elapsed_ms);
                a.active_wall_ms
            } else {
                elapsed_ms
            }
        };
        {
            let mut meta = state.attempt_meta.write().await;
            if let Some(m) = meta.get_mut(&attempt_id.0) {
                m.elapsed_ms = total_elapsed_ms;
                m.updated_at_ms = m.updated_at_ms.max(now_ms());
            }
        }

        let mut clean_snapshot_recorded = false;
        // F-03(B): Keep `attempt_ops == Running` until ALL post-turn git snapshots and
        // WAL commits (`record_candidate_diff_and_attention` / `escalate_attempt_to_human`) finish!
        if !start_failed {
            if was_cancelled {
                append_attempt_log(
                    &state,
                    attempt_id.0,
                    "[status] Driver cancelled by human".to_string(),
                )
                .await;
            } else if !saw_terminated {
                let msg = format!(
                    "[error] Driver '{}' timed out before completing turn",
                    launch.driver_kind
                );
                append_attempt_log(&state, attempt_id.0, msg.clone()).await;
                let mut k = state.kernel.lock().await;
                let _ = k.escalate_attempt_to_human(
                    attempt_id,
                    WaitReason::BudgetExhausted,
                    "driver-timeout",
                    msg,
                    now_ms(),
                );
            } else if final_exit_code != Some(0) {
                let msg = format!(
                    "[error] Driver '{}' exited with code {final_exit_code:?}: {final_summary}",
                    launch.driver_kind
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
            } else if !confirmed_stopped {
                let msg =
                    "[error] Physical driver process stop could not be confirmed; workspace quarantined"
                        .to_string();
                append_attempt_log(&state, attempt_id.0, msg.clone()).await;
                let mut k = state.kernel.lock().await;
                let _ = k.escalate_attempt_to_human(
                    attempt_id,
                    WaitReason::RecoveryUnknown,
                    "driver-unconfirmed-stop",
                    msg,
                    now_ms(),
                );
            } else {
                let commit_and_record = {
                    let mut k = state.kernel.lock().await;
                    match k.commit_working_tree_if_dirty(
                        &launch.ws_path,
                        &format!("tomo({}): {}", launch.driver_kind, launch.title),
                    ) {
                        Ok(committed) => {
                            // F-10: Never swallow record_candidate_diff_and_attention errors!
                            match k.record_candidate_diff_and_attention(
                                attempt_id,
                                &final_summary,
                                launch.sandbox_tier,
                                now_ms(),
                            ) {
                                Ok(_) => Ok(committed),
                                Err(err) => {
                                    let msg = format!(
                                        "Failed to record candidate diff/attention: {err}"
                                    );
                                    let _ = k.escalate_attempt_to_human(
                                        attempt_id,
                                        WaitReason::FlakyOrInfra,
                                        "driver-record-diff-failed",
                                        msg.clone(),
                                        now_ms(),
                                    );
                                    Err(msg)
                                }
                            }
                        }
                        Err(err) => {
                            let msg = format!("Workspace snapshot commit blocked: {err}");
                            let _ = k.escalate_attempt_to_human(
                                attempt_id,
                                WaitReason::FlakyOrInfra,
                                "driver-commit-blocked",
                                msg.clone(),
                                now_ms(),
                            );
                            Err(msg)
                        }
                    }
                };
                match commit_and_record {
                    Ok(committed) => {
                        clean_snapshot_recorded = true;
                        let snap_note = if committed {
                            "snapshot committed"
                        } else {
                            "working tree clean"
                        };
                        append_attempt_log(
                            &state,
                            attempt_id.0,
                            format!(
                                "[status] Driver '{}' completed turn #{turn_num} in {elapsed_ms}ms; {snap_note}",
                                launch.driver_kind
                            ),
                        )
                        .await;
                    }
                    Err(msg) => {
                        append_attempt_log(&state, attempt_id.0, format!("[error] {msg}")).await;
                    }
                }
            }
        }

        // F-03(B) & F-04(2): Release op state ONLY at the very end after WAL commits complete!
        if confirmed_stopped {
            if launch.auto_review
                && clean_snapshot_recorded
                && !state.shutting_down.load(Ordering::SeqCst)
            {
                // F-04: Atomic Running -> Reviewing handoff without ever flashing through Idle!
                if op_guard.transition_running_to_reviewing() {
                    let pre_reserved = OpReserveGuard::new(
                        state.attempt_ops.clone(),
                        attempt_id,
                        AttemptOpState::Reviewing,
                    );
                    let settings_snap = state.settings.read().await.clone();
                    let reviewer_driver =
                        resolve_auto_review_driver(&launch.driver_kind, &settings_snap);
                    if let Err((_, err)) = start_readonly_review_for_attempt_inner(
                        state.clone(),
                        attempt_id.0,
                        Some(reviewer_driver),
                        None,
                        Some(pre_reserved),
                    )
                    .await
                    {
                        append_attempt_log(
                            &state,
                            attempt_id.0,
                            format!("[review] Auto-review skipped: {err}"),
                        )
                        .await;
                    }
                }
            } else {
                op_guard.finish_confirmed_stopped();
            }
        } else {
            op_guard.finish_quarantined();
        }
    });
}

#[allow(clippy::too_many_arguments)]
async fn launch_work_item_attempts(
    state: &AppState,
    wid: WorkItemId,
    title: &str,
    prompt: &str,
    drivers: &[String],
    bots: &[Option<BotProfile>],
    trust: TrustLevel,
    admitted_tier: SandboxTier,
    admitted_iso: &ade_proto::IsolationCapabilities,
    verify_program: Option<String>,
    verify_args: Vec<String>,
    auto_review: bool,
    ts: u64,
) -> Result<Vec<u64>, (StatusCode, String)> {
    // F-15: Admit one concrete sandbox provider per attempt BEFORE mutating kernel state.
    let mut sandboxes: Vec<Box<dyn SandboxProvider>> = Vec::with_capacity(drivers.len());
    for _ in drivers {
        sandboxes.push(select_admitted_sandbox(admitted_tier, trust)?);
    }

    let (state_dir, auth_repo, launched) = {
        let mut k = state.kernel.lock().await;
        let state_dir = k.state_dir().to_path_buf();
        let auth_repo = k.authoritative_repo.clone();
        let mut launched = Vec::with_capacity(drivers.len());
        for (idx, (drv, sb)) in drivers.iter().zip(sandboxes).enumerate() {
            let aid = k
                .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, ts)
                .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
            let (ws_id, ws_path) = k
                .start_attempt(aid, ts)
                .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
            // F-03(C): Reserve `Starting` atomically BEFORE releasing the `kernel` lock so
            // concurrent Review/Abort/Verify cannot slip in between `start_attempt` and spawn!
            {
                let mut ops = state.attempt_ops.lock().unwrap();
                if ops.get(&aid).copied() != Some(AttemptOpState::UnknownQuarantined) {
                    ops.insert(aid, AttemptOpState::Starting);
                }
            }
            let bot_opt = bots.get(idx).cloned().flatten();
            launched.push((aid, ws_id, ws_path, drv.clone(), bot_opt, sb));
        }
        (state_dir, auth_repo, launched)
    };

    let mut attempt_ids = Vec::with_capacity(launched.len());
    for (aid, ws_id, ws_path, drv, bot_opt, sb) in launched {
        attempt_ids.push(aid.0);
        let turn_prompt = match bot_opt
            .as_ref()
            .map(|b| b.persona_prompt.trim())
            .filter(|p| !p.is_empty())
        {
            Some(persona) if !prompt.starts_with(persona) => format!("{persona}\n\n{prompt}"),
            _ => prompt.to_string(),
        };
        {
            let mut meta = state.attempt_meta.write().await;
            meta.insert(
                aid.0,
                AttemptRuntimeMeta {
                    attempt_id: aid.0,
                    work_item_id: wid.0,
                    title: title.to_string(),
                    prompt: prompt.to_string(),
                    driver: drv.clone(),
                    sandbox_tier: sandbox_tier_label(admitted_tier).to_string(),
                    workspace_id: Some(ws_id.0),
                    workspace_path: Some(ws_path.to_string_lossy().to_string()),
                    session_id: None,
                    turns_used: 0,
                    started_at_ms: ts,
                    elapsed_ms: 0,
                    verify_program: verify_program.clone(),
                    verify_args: verify_args.clone(),
                    bot_id: bot_opt.as_ref().map(|b| b.id.clone()),
                    bot_name: bot_opt.as_ref().map(|b| b.name.clone()),
                    bot_role: bot_opt.as_ref().map(|b| b.role.clone()),
                    bot_avatar: bot_opt.as_ref().map(|b| b.avatar.clone()),
                    reviewer_bot_id: None,
                    updated_at_ms: ts,
                },
            );
        }
        spawn_attempt_driver_task(
            state.clone(),
            DriverTurnLaunch {
                attempt_id: aid,
                turn_num: 1,
                ws_path,
                state_dir: state_dir.clone(),
                auth_repo: auth_repo.clone(),
                title: title.to_string(),
                original_prompt: prompt.to_string(),
                prompt: turn_prompt,
                last_diff_summary: None,
                driver_kind: drv,
                resume: None,
                sandbox_tier: admitted_tier,
                sandbox_iso: admitted_iso.clone(),
                sandbox: Some(sb),
                auto_review,
            },
        )
        .await;
    }
    Ok(attempt_ids)
}

async fn dispatch_unblocked_dag_launches(state: &AppState) {
    if state.shutting_down.load(Ordering::SeqCst) {
        return;
    }
    // F-12: Always lock `pending_dag_launches` BEFORE `kernel` (matching `create_task`)
    // so there is zero lost-wakeup window and zero lock-order inversion.
    let ready: Vec<PendingDagLaunch> = {
        let mut pending = state.pending_dag_launches.lock().await;
        if pending.is_empty() {
            return;
        }
        let k = state.kernel.lock().await;
        let mut ready = Vec::new();
        let mut still_waiting = Vec::new();
        for item in pending.drain(..) {
            let is_runnable = k
                .work_items
                .get(&item.work_item_id)
                .map(|w| w.state == WorkState::Runnable)
                .unwrap_or(false);
            if is_runnable {
                ready.push(item);
            } else {
                still_waiting.push(item);
            }
        }
        *pending = still_waiting;
        ready
    };

    for launch in ready {
        let ts = now_ms();
        match launch_work_item_attempts(
            state,
            launch.work_item_id,
            &launch.title,
            &launch.prompt,
            &launch.drivers,
            &launch.bots,
            launch.trust,
            launch.sandbox_tier,
            &launch.sandbox_iso,
            launch.verify_program,
            launch.verify_args,
            launch.auto_review,
            ts,
        )
        .await
        {
            Ok(ids) => {
                println!(
                    "[TOMO] DAG unblocked WorkItem #{} ({:?}) -> attempts {:?}",
                    launch.work_item_id.0, launch.title, ids
                );
            }
            Err((_, err)) => {
                let msg = format!(
                    "Failed to auto-dispatch unblocked WorkItem #{} ({:?}): {err}",
                    launch.work_item_id.0, launch.title
                );
                eprintln!("[TOMO] {msg}");
                // F-12: Surface auto-dispatch failure as blocking AttentionRequired in Inbox!
                let mut k = state.kernel.lock().await;
                let _ = k.raise_work_item_attention(
                    launch.work_item_id,
                    WaitReason::FlakyOrInfra,
                    format!("dag-dispatch-failed:{}", launch.work_item_id.0),
                    msg,
                    now_ms(),
                );
            }
        }
    }
}

struct CreateTaskOutcome {
    status: &'static str,
    work_item_id: u64,
    attempt_ids: Vec<u64>,
    target_ref: String,
    sandbox_tier: SandboxTier,
}

async fn create_task_internal(
    state: &AppState,
    req: CreateTaskRequest,
    force_mock_driver: bool,
    origin_channel_id: Option<&str>,
) -> Result<CreateTaskOutcome, (StatusCode, String)> {
    reject_if_shutting_down(state)?;

    let title = req.title.trim().to_string();
    if title.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "title must not be empty".to_string()));
    }

    let (driver_list, bot_profiles): (Vec<String>, Vec<Option<BotProfile>>) = match req.bot_ids {
        Some(bot_ids) => {
            if !(1..=3).contains(&bot_ids.len()) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "bot_ids list must contain between 1 and 3 entries".to_string(),
                ));
            }
            let configured_bots = state.settings.read().await.bots.clone();
            let mut resolved_bots = Vec::with_capacity(bot_ids.len());
            for bid in &bot_ids {
                let bot = configured_bots
                    .iter()
                    .find(|b| b.id == *bid)
                    .cloned()
                    .ok_or_else(|| (StatusCode::BAD_REQUEST, format!("unknown bot_id '{bid}'")))?;
                // F-08: Reject disabled bots.
                if !bot.enabled {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        format!("bot '{bid}' is disabled"),
                    ));
                }
                resolved_bots.push(bot);
            }
            let drivers = if force_mock_driver {
                vec!["mock".to_string(); resolved_bots.len()]
            } else {
                match req.drivers {
                    Some(list) => {
                        if list.is_empty() {
                            return Err((
                                StatusCode::BAD_REQUEST,
                                "drivers must not be empty".to_string(),
                            ));
                        }
                        if list.len() != resolved_bots.len() {
                            return Err((
                                StatusCode::BAD_REQUEST,
                                "drivers and bot_ids must have the same length".to_string(),
                            ));
                        }
                        // F-08: Reject conflicting explicit drivers when bot_ids are specified.
                        for (drv, bot) in list.iter().zip(&resolved_bots) {
                            validate_driver_name(drv)?;
                            if drv != &bot.driver {
                                return Err((
                                    StatusCode::BAD_REQUEST,
                                    format!(
                                        "driver '{drv}' conflicts with bot '{}' driver '{}'",
                                        bot.id, bot.driver
                                    ),
                                ));
                            }
                        }
                        // F-08: In heterogeneous Compare mode, allow singular `driver` only when it is
                        // omitted or agrees with `drivers[0]`. Reject genuinely conflicting singular
                        // values (e.g. `driver: "mock"` alongside `drivers: ["claude", "codex"]`).
                        if let Some(ref explicit_drv) = req.driver {
                            validate_driver_name(explicit_drv)?;
                            if explicit_drv != &list[0] {
                                return Err((
                                    StatusCode::BAD_REQUEST,
                                    format!(
                                        "driver '{explicit_drv}' conflicts with primary drivers[0] '{}'",
                                        list[0]
                                    ),
                                ));
                            }
                        }
                        list
                    }
                    None => {
                        // F-08: Without explicit `drivers`, a singular `driver` must agree with every
                        // selected bot.
                        if let Some(ref explicit_drv) = req.driver {
                            validate_driver_name(explicit_drv)?;
                            for bot in &resolved_bots {
                                if explicit_drv != &bot.driver {
                                    return Err((
                                        StatusCode::BAD_REQUEST,
                                        format!(
                                            "driver '{explicit_drv}' conflicts with bot '{}' driver '{}'",
                                            bot.id, bot.driver
                                        ),
                                    ));
                                }
                            }
                        }
                        let mut derived = Vec::with_capacity(resolved_bots.len());
                        for bot in &resolved_bots {
                            validate_driver_name(&bot.driver)?;
                            derived.push(bot.driver.clone());
                        }
                        derived
                    }
                }
            };
            (drivers, resolved_bots.into_iter().map(Some).collect())
        }
        None => {
            let drivers = match req.drivers {
                Some(list) => {
                    if !(1..=3).contains(&list.len()) {
                        return Err((
                            StatusCode::BAD_REQUEST,
                            "drivers list must contain between 1 and 3 entries".to_string(),
                        ));
                    }
                    for drv in &list {
                        validate_driver_name(drv)?;
                    }
                    if force_mock_driver {
                        vec!["mock".to_string(); list.len()]
                    } else {
                        list
                    }
                }
                None => {
                    let drv = if force_mock_driver {
                        "mock".to_string()
                    } else {
                        req.driver.unwrap_or_else(|| "mock".to_string())
                    };
                    validate_driver_name(&drv)?;
                    if !(1..=3).contains(&req.best_of_n) {
                        return Err((
                            StatusCode::BAD_REQUEST,
                            "best_of_n must be between 1 and 3".to_string(),
                        ));
                    }
                    vec![drv; req.best_of_n]
                }
            };
            let len = drivers.len();
            (drivers, vec![None; len])
        }
    };

    let requested_tier = parse_sandbox_tier(&req.sandbox_tier)?;
    let trust = req.trust.unwrap_or(TrustLevel::HumanAuthored);
    // F-04: Strictly admit sandbox capabilities (no silent Tier 0 downgrade!).
    let admitted_sandbox = select_admitted_sandbox(requested_tier, trust)?;
    let admitted_tier = admitted_sandbox.tier();
    let admitted_iso = admitted_sandbox.capabilities();
    drop(admitted_sandbox);

    // F-01: Validate and freeze structured verification recipe if provided at task creation.
    let (frozen_recipe, verify_program, verify_args) = match &req.verify_recipe {
        Some(spec) => {
            let recipe = build_validated_recipe(spec)?;
            let prog = Some(recipe.program.clone());
            let args = recipe.args.clone();
            (Some(recipe), prog, args)
        }
        None => (None, None, Vec::new()),
    };

    let deps: Vec<WorkItemId> = req.depends_on.into_iter().map(WorkItemId).collect();
    let ts = now_ms();
    // F-12: Lock `pending_dag_launches` BEFORE `kernel` so creating a Blocked WorkItem and
    // enqueuing its PendingDagLaunch are atomic with respect to `dispatch_unblocked_dag_launches`!
    let (wid, target_ref, was_blocked) = {
        let mut pending = state.pending_dag_launches.lock().await;
        let mut k = state.kernel.lock().await;
        let target_ref = k.default_target_ref().clone();
        let wid = k
            .create_work_item(
                title.clone(),
                target_ref.clone(),
                trust,
                deps,
                (driver_list.len() as u32).max(3),
                ts,
            )
            .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        if let Some(recipe) = frozen_recipe {
            k.set_work_item_recipe(wid, recipe)
                .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        }
        // F-11: Register work_item_id -> origin_channel_id BEFORE releasing `kernel` lock (for
        // BOTH runnable and blocked DAG items) so neither fast drivers nor DAG auto-dispatch can
        // emit notifications before the channel mapping exists!
        if let Some(ch) = origin_channel_id {
            let mut store = state.chat_store.lock().await;
            store.register_work_item_channel(wid.0, ch.to_string());
            if let Err(err) = store.save() {
                tracing::warn!(error = %err, "failed to persist work_item_channel mapping");
            }
        }
        let w_state = k
            .work_items
            .get(&wid)
            .map(|w| w.state)
            .unwrap_or(WorkState::Runnable);
        if w_state == WorkState::Blocked {
            pending.push(PendingDagLaunch {
                work_item_id: wid,
                title: title.clone(),
                prompt: req.prompt.clone(),
                drivers: driver_list.clone(),
                bots: bot_profiles.clone(),
                trust,
                sandbox_tier: admitted_tier,
                sandbox_iso: admitted_iso.clone(),
                verify_program: verify_program.clone(),
                verify_args: verify_args.clone(),
                auto_review: req.auto_review,
            });
            (wid, target_ref, true)
        } else {
            (wid, target_ref, false)
        }
    };

    if was_blocked {
        println!(
            "[TOMO] Task #{} queued as DAG-blocked: {:?} | drivers={:?} | sandbox={:?}",
            wid.0, title, driver_list, admitted_tier
        );
        return Ok(CreateTaskOutcome {
            status: "blocked",
            work_item_id: wid.0,
            attempt_ids: Vec::new(),
            target_ref: target_ref.0,
            sandbox_tier: admitted_tier,
        });
    }

    let attempt_ids = launch_work_item_attempts(
        state,
        wid,
        &title,
        &req.prompt,
        &driver_list,
        &bot_profiles,
        trust,
        admitted_tier,
        &admitted_iso,
        verify_program,
        verify_args,
        req.auto_review,
        ts,
    )
    .await?;

    println!(
        "[TOMO] Task #{} created: {:?} | drivers={:?} | sandbox={:?} | attempts={:?}",
        wid.0, title, driver_list, admitted_tier, attempt_ids
    );

    Ok(CreateTaskOutcome {
        status: "running",
        work_item_id: wid.0,
        attempt_ids,
        target_ref: target_ref.0,
        sandbox_tier: admitted_tier,
    })
}

async fn create_task(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateTaskRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;
    let outcome = create_task_internal(&state, req, false, None).await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "status": outcome.status,
        "work_item_id": outcome.work_item_id,
        "attempt_ids": outcome.attempt_ids,
        "target_ref": outcome.target_ref,
        "sandbox_tier": outcome.sandbox_tier,
    })))
}

struct FollowUpOutcome {
    attempt_id: u64,
    turn_id: u32,
    driver: String,
}

async fn followup_attempt_internal(
    state: AppState,
    attempt_id: u64,
    prompt: String,
    requested_driver: Option<String>,
) -> Result<FollowUpOutcome, (StatusCode, String)> {
    reject_if_shutting_down(&state)?;

    let prompt = prompt.trim().to_string();
    if prompt.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "prompt must not be empty".to_string()));
    }

    // F-03(D): Run state transition + driver spawn inside a detached task so HTTP client
    // disconnect/Future cancellation can never drop `OpReserveGuard` mid-transition!
    tokio::spawn(async move {
        let existing_meta = state.attempt_meta.read().await.get(&attempt_id).cloned();
        let driver_kind = match requested_driver {
            Some(d) => {
                validate_driver_name(&d)?;
                d
            }
            None => existing_meta
                .as_ref()
                .map(|m| m.driver.clone())
                .unwrap_or_else(|| "mock".to_string()),
        };
        validate_driver_name(&driver_kind)?;

        let aid = AttemptId(attempt_id);

        // F-03 & F-04: Atomically reserve Starting; reject Running, Reviewing, Verifying, or Unknown!
        let mut op_guard = reserve_attempt_op(&state, aid, AttemptOpState::Starting)?;

        let driver_stop_state = {
            let drivers = state.drivers.lock().await;
            drivers.get(&aid).map(|h| *h.stop_rx.borrow())
        };
        match driver_stop_state {
            Some(DriverStopState::Running) => {
                return Err((
                    StatusCode::CONFLICT,
                    "cannot send follow-up while attempt driver is still running".to_string(),
                ));
            }
            Some(DriverStopState::Unknown) => {
                op_guard.disarm();
                state
                    .attempt_ops
                    .lock()
                    .unwrap()
                    .insert(aid, AttemptOpState::UnknownQuarantined);
                return Err((
                    StatusCode::CONFLICT,
                    "cannot send follow-up while prior driver stop state is Unknown (quarantined)"
                        .to_string(),
                ));
            }
            Some(DriverStopState::ConfirmedStopped) | None => {}
        }
        if state.active_reviews.lock().await.contains(&attempt_id) {
            return Err((
                StatusCode::CONFLICT,
                "cannot send follow-up while cross-review is running for this attempt".to_string(),
            ));
        }

        // F-15: Read trust & admit strict sandbox BEFORE mutating kernel state in resume_attempt_for_followup!
        let trust = {
            let k = state.kernel.lock().await;
            let a = k
                .attempts
                .get(&aid)
                .ok_or_else(|| (StatusCode::NOT_FOUND, format!("attempt {attempt_id} not found")))?;
            let w = k
                .work_items
                .get(&a.work_item_id)
                .ok_or_else(|| (StatusCode::NOT_FOUND, "work item not found".to_string()))?;
            w.trust
        };
        let requested_tier = existing_meta
            .as_ref()
            .and_then(|m| parse_sandbox_tier(&m.sandbox_tier).ok())
            .unwrap_or(SandboxTier::NativeLightweight);
        let admitted_sandbox = select_admitted_sandbox(requested_tier, trust)?;
        let admitted_tier = admitted_sandbox.tier();
        let admitted_iso = admitted_sandbox.capabilities();

        let decision = AuthenticatedHumanDecision::from_verified_channel(
            state.human_principal.clone(),
            AuthMethod::IpcSessionSecret,
        )
        .map_err(|e| (StatusCode::UNAUTHORIZED, e.to_string()))?;

        let ts = now_ms();
        let (
            ws_id,
            ws_path,
            session_ref,
            next_turn_id,
            wid,
            work_title,
            last_diff_summary,
            state_dir,
            auth_repo,
            verify_program,
            verify_args,
        ) = {
            let mut k = state.kernel.lock().await;
            let (ws_id, ws_path, session_ref, next_turn_id) = k
                .resume_attempt_for_followup(&decision, aid, &prompt, ts)
                .map_err(|e| match e {
                    KernelError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
                    other => (StatusCode::BAD_REQUEST, other.to_string()),
                })?;
            // Kernel state committed to Executing; mark side effects started on guard!
            op_guard.mark_side_effects_started();
            let a = k.attempts.get(&aid).unwrap();
            let w = k.work_items.get(&a.work_item_id).unwrap();
            let (vp, va) = match &w.verify_recipe {
                Some(r) => (Some(r.program.clone()), r.args.clone()),
                None => (None, Vec::new()),
            };
            (
                ws_id,
                ws_path,
                session_ref,
                next_turn_id,
                w.id,
                w.title.clone(),
                a.last_diff_summary.clone(),
                k.state_dir().to_path_buf(),
                k.authoritative_repo.clone(),
                vp,
                va,
            )
        };

        // F-14: Only pass SessionRef when its harness matches the requested driver!
        let matched_resume = session_ref
            .clone()
            .filter(|s| session_matches_driver(s, &driver_kind));

        let original_prompt = existing_meta
            .as_ref()
            .map(|m| m.prompt.clone())
            .unwrap_or_else(|| work_title.clone());

        {
            let mut meta = state.attempt_meta.write().await;
            meta.entry(attempt_id)
                .and_modify(|m| {
                    // F-09: Clear stale coder Bot ownership when follow-up switches driver.
                    if m.driver != driver_kind {
                        m.bot_id = None;
                        m.bot_name = None;
                        m.bot_role = None;
                        m.bot_avatar = None;
                    }
                    m.driver = driver_kind.clone();
                    m.workspace_id = Some(ws_id.0);
                    m.workspace_path = Some(ws_path.to_string_lossy().to_string());
                    m.updated_at_ms = m.updated_at_ms.max(ts);
                    if let Some(ref sref) = matched_resume {
                        m.session_id = Some(sref.session_id.clone());
                    } else if existing_meta
                        .as_ref()
                        .map(|em| em.driver != driver_kind)
                        .unwrap_or(false)
                    {
                        m.session_id = None;
                    }
                })
                .or_insert_with(|| AttemptRuntimeMeta {
                    attempt_id,
                    work_item_id: wid.0,
                    title: work_title.clone(),
                    prompt: original_prompt.clone(),
                    driver: driver_kind.clone(),
                    sandbox_tier: sandbox_tier_label(admitted_tier).to_string(),
                    workspace_id: Some(ws_id.0),
                    workspace_path: Some(ws_path.to_string_lossy().to_string()),
                    session_id: matched_resume.as_ref().map(|s| s.session_id.clone()),
                    turns_used: next_turn_id.saturating_sub(1),
                    started_at_ms: ts,
                    elapsed_ms: 0,
                    verify_program,
                    verify_args,
                    bot_id: None,
                    bot_name: None,
                    bot_role: None,
                    bot_avatar: None,
                    reviewer_bot_id: None,
                    updated_at_ms: ts,
                });
        }

        append_attempt_log(&state, attempt_id, format!("[user] {prompt}")).await;

        op_guard.disarm();
        spawn_attempt_driver_task(
            state.clone(),
            DriverTurnLaunch {
                attempt_id: aid,
                turn_num: next_turn_id,
                ws_path,
                state_dir,
                auth_repo,
                title: work_title,
                original_prompt,
                prompt,
                last_diff_summary,
                driver_kind: driver_kind.clone(),
                resume: matched_resume,
                sandbox_tier: admitted_tier,
                sandbox_iso: admitted_iso,
                sandbox: Some(admitted_sandbox),
                auto_review: false,
            },
        )
        .await;

        Ok(FollowUpOutcome {
            attempt_id,
            turn_id: next_turn_id,
            driver: driver_kind,
        })
    })
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("followup task failed: {e}"),
        )
    })?
}

async fn followup_attempt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(attempt_id): Path<u64>,
    Json(req): Json<FollowUpRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;
    let outcome = followup_attempt_internal(state, attempt_id, req.prompt, req.driver).await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "attempt_id": outcome.attempt_id,
        "turn_id": outcome.turn_id,
        "driver": outcome.driver,
    })))
}

async fn start_readonly_review_for_attempt(
    state: AppState,
    attempt_id: u64,
    requested_reviewer_driver: Option<String>,
    requested_reviewer_bot_id: Option<String>,
) -> Result<(String, Option<String>), (StatusCode, String)> {
    start_readonly_review_for_attempt_inner(
        state,
        attempt_id,
        requested_reviewer_driver,
        requested_reviewer_bot_id,
        None,
    )
    .await
}

async fn start_readonly_review_for_attempt_inner(
    state: AppState,
    attempt_id: u64,
    requested_reviewer_driver: Option<String>,
    requested_reviewer_bot_id: Option<String>,
    pre_reserved_guard: Option<OpReserveGuard>,
) -> Result<(String, Option<String>), (StatusCode, String)> {
    let aid = AttemptId(attempt_id);

    // F-03 & F-04: Either take ownership of an atomically handed-off Reviewing guard
    // (`Running -> Reviewing` from auto_review) or atomically reserve `Idle -> Reviewing`.
    let mut op_guard = match pre_reserved_guard {
        Some(g) => g,
        None => reserve_attempt_op(&state, aid, AttemptOpState::Reviewing)?,
    };

    let existing_meta = state.attempt_meta.read().await.get(&attempt_id).cloned();
    let settings_snap = state.settings.read().await.clone();
    let resolved_reviewer_bot: Option<BotProfile> = match requested_reviewer_bot_id {
        Some(ref bid) => {
            let bot = settings_snap
                .bots
                .iter()
                .find(|b| b.id == *bid)
                .cloned()
                .ok_or_else(|| {
                    (
                        StatusCode::BAD_REQUEST,
                        format!("unknown reviewer_bot_id '{bid}'"),
                    )
                })?;
            // F-08: Reject disabled reviewer bots.
            if !bot.enabled {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("reviewer bot '{bid}' is disabled"),
                ));
            }
            Some(bot)
        }
        None => None,
    };
    let resolved_reviewer_bot_id = resolved_reviewer_bot.as_ref().map(|b| b.id.clone());

    let reviewer_driver = match requested_reviewer_driver {
        Some(d) => {
            validate_driver_name(&d)?;
            // F-08: Reject conflicting explicit reviewer_driver when reviewer_bot_id is specified.
            if let Some(ref bot) = resolved_reviewer_bot {
                if d != bot.driver {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        format!(
                            "reviewer_driver '{d}' conflicts with reviewer bot '{}' driver '{}'",
                            bot.id, bot.driver
                        ),
                    ));
                }
            }
            d
        }
        None => match resolved_reviewer_bot.as_ref() {
            Some(bot) => {
                validate_driver_name(&bot.driver)?;
                bot.driver.clone()
            }
            None => {
                let coder_driver = existing_meta
                    .as_ref()
                    .map(|m| m.driver.as_str())
                    .unwrap_or("codex");
                match settings_snap.default_review_driver.as_str() {
                    "claude" | "codex" | "gemini" | "opencode" | "pi" | "cursor" | "mock" => {
                        settings_snap.default_review_driver.clone()
                    }
                    _ => match coder_driver {
                        "claude" => "codex".to_string(),
                        _ => "claude".to_string(),
                    },
                }
            }
        },
    };

    let driver_stop_state = {
        let drivers = state.drivers.lock().await;
        drivers.get(&aid).map(|h| *h.stop_rx.borrow())
    };
    match driver_stop_state {
        Some(DriverStopState::Running) => {
            return Err((
                StatusCode::CONFLICT,
                "cannot start review while attempt driver is still running".to_string(),
            ));
        }
        Some(DriverStopState::Unknown) => {
            op_guard.disarm();
            state
                .attempt_ops
                .lock()
                .unwrap()
                .insert(aid, AttemptOpState::UnknownQuarantined);
            return Err((
                StatusCode::CONFLICT,
                "cannot start review while prior driver stop state is Unknown (quarantined)"
                    .to_string(),
            ));
        }
        Some(DriverStopState::ConfirmedStopped) | None => {}
    }

    let (
        ws_path,
        expected_dev_ino,
        state_dir,
        auth_repo,
        trust,
        work_title,
        last_diff_summary,
        expected_candidate_oid,
    ) = {
        let k = state.kernel.lock().await;
        let a = k
            .attempts
            .get(&aid)
            .ok_or_else(|| (StatusCode::NOT_FOUND, format!("attempt {attempt_id} not found")))?;
        // F-04: Reject reviewing terminal/cancelled/failed attempts.
        if matches!(
            a.state,
            AttemptState::Cancelled
                | AttemptState::Cancelling
                | AttemptState::Integrated
                | AttemptState::Failed
        ) {
            return Err((
                StatusCode::CONFLICT,
                format!("cannot review attempt {attempt_id} in state {:?}", a.state),
            ));
        }
        let ws_id = a.workspace_id.ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                format!("attempt {attempt_id} has no workspace"),
            )
        })?;
        // F-04: Workspace MUST still be actively Leased (never Retained or Quarantined).
        match k.workspaces.state(ws_id) {
            Some(WorkspaceState::Leased) => {}
            other => {
                return Err((
                    StatusCode::CONFLICT,
                    format!("cannot review workspace in state {other:?} (must be Leased)"),
                ));
            }
        }
        // F-02: Verify physical directory identity & extract expected (dev, ino) before starting review.
        let ws_path = k
            .workspaces
            .verify_workspace_identity(ws_id)
            .map_err(|e| match e {
                ade_workspace::WorkspaceError::NotFound(_) => {
                    (StatusCode::NOT_FOUND, e.to_string())
                }
                other => (StatusCode::CONFLICT, other.to_string()),
            })?;
        let expected_dev_ino = k
            .workspaces
            .expected_physical_dev_ino(ws_id)
            .map_err(|e| match e {
                ade_workspace::WorkspaceError::NotFound(_) => {
                    (StatusCode::NOT_FOUND, e.to_string())
                }
                other => (StatusCode::CONFLICT, other.to_string()),
            })?;
        let w = k
            .work_items
            .get(&a.work_item_id)
            .ok_or_else(|| (StatusCode::NOT_FOUND, "work item not found".to_string()))?;
        (
            ws_path,
            expected_dev_ino,
            k.state_dir().to_path_buf(),
            k.authoritative_repo.clone(),
            w.trust,
            w.title.clone(),
            a.last_diff_summary.clone(),
            a.candidate_oid.clone(),
        )
    };

    let requested_tier = existing_meta
        .as_ref()
        .and_then(|m| parse_sandbox_tier(&m.sandbox_tier).ok())
        .unwrap_or(SandboxTier::NativeLightweight);
    let admitted_sandbox = select_admitted_sandbox(requested_tier, trust)?;
    let admitted_tier = admitted_sandbox.tier();
    let admitted_iso = admitted_sandbox.capabilities();

    {
        let mut reviews = state.active_reviews.lock().await;
        if !reviews.insert(attempt_id) {
            return Err((
                StatusCode::CONFLICT,
                "a review is already running for this attempt".to_string(),
            ));
        }
    }

    // F-04(A) & F-04(3): Under `review_drivers` lock, re-verify we STILL own `Reviewing` AND
    // check/clear any `review_cancel_requested` recorded by an Abort racing before handle registration!
    let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
    let (stop_tx, stop_rx) = watch::channel(DriverStopState::Running);
    {
        let mut review_drivers = state.review_drivers.lock().await;
        let still_reviewing = state
            .attempt_ops
            .lock()
            .map(|ops| ops.get(&aid).copied() == Some(AttemptOpState::Reviewing))
            .unwrap_or(false);
        let cancel_requested = state
            .review_cancel_requested
            .lock()
            .map(|mut set| set.remove(&aid))
            .unwrap_or(false);
        if !still_reviewing || cancel_requested {
            drop(review_drivers);
            state.active_reviews.lock().await.remove(&attempt_id);
            if still_reviewing && cancel_requested {
                op_guard.complete_idle();
            } else {
                op_guard.disarm();
            }
            return Err((
                StatusCode::CONFLICT,
                "review cancelled or attempt quarantined before reviewer launch".to_string(),
            ));
        }
        review_drivers.insert(
            aid,
            DriverSupervisorHandle {
                cancel_tx: Some(cancel_tx),
                stop_rx,
            },
        );
    }

    op_guard.disarm();
    {
        let mut meta = state.attempt_meta.write().await;
        if let Some(m) = meta.get_mut(&attempt_id) {
            // F-09: Unconditionally update reviewer_bot_id so stale prior reviewers never persist.
            m.reviewer_bot_id = resolved_reviewer_bot_id.clone();
            m.updated_at_ms = m.updated_at_ms.max(now_ms());
        }
    }
    let state_clone = state.clone();
    let reviewer_clone = reviewer_driver.clone();
    tokio::spawn(async move {
        let mut review_op_guard = LiveProcessOpGuard::new(
            state_clone.attempt_ops.clone(),
            aid,
            AttemptOpState::Reviewing,
            stop_tx,
        );
        append_attempt_log(
            &state_clone,
            attempt_id,
            format!(
                "[review] Starting read-only cross-review with '{reviewer_clone}' for '{work_title}'"
            ),
        )
        .await;

        if reviewer_clone == "mock" {
            let ws_for_diff = ws_path.clone();
            // F-08 & F-02: Acquire live_diff_sem owned permit & run checked diff inside spawn_blocking.
            let diff_res = match state_clone.live_diff_sem.clone().acquire_owned().await {
                Ok(permit) => tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    collect_live_diff_blocking(attempt_id, ws_for_diff, expected_dev_ino)
                })
                .await
                .map_err(|e| format!("mock review diff task failed: {e}"))
                .and_then(|r| r),
                Err(_) => Err("live-diff limiter closed".to_string()),
            };
            let diff_note = match diff_res {
                Ok(ld) if ld.dirty => format!(
                    "working tree has {} dirty file(s): {}",
                    ld.files.len(),
                    ld.files.join(", ")
                ),
                Ok(_) => match last_diff_summary {
                    Some(ref d) if !d.trim().is_empty() => {
                        format!("committed diff snapshot ({} chars) inspected", d.len())
                    }
                    _ => "workspace clean; no uncommitted changes".to_string(),
                },
                Err(e) => format!("read-only inspection note: {e}"),
            };
            // F-04(B): Verify candidate_oid has not changed before publishing final verdict.
            let current_candidate_oid = state_clone
                .kernel
                .lock()
                .await
                .attempts
                .get(&aid)
                .and_then(|a| a.candidate_oid.clone());
            if current_candidate_oid != expected_candidate_oid {
                append_attempt_log(
                    &state_clone,
                    attempt_id,
                    "[review] Discarded stale review (candidate_oid changed)".to_string(),
                )
                .await;
            } else {
                append_attempt_log(
                    &state_clone,
                    attempt_id,
                    format!("[review] Verdict (mock, read-only): LGTM — {diff_note}"),
                )
                .await;
            }
            state_clone.active_reviews.lock().await.remove(&attempt_id);
            review_op_guard.finish_confirmed_stopped();
            return;
        }

        let review_prompt = format!(
            "Perform a concise, strictly read-only code review of the changes in this workspace for task '{work_title}'. \
             Inspect `git status`, `git log -n 3`, and `git diff HEAD~1..HEAD` (plus `git diff HEAD` if dirty). \
             Do NOT edit files, commit, or run destructive commands. Report concrete bugs, edge cases, security issues, and a brief verdict."
        );
        let settings_snap = state_clone.settings.read().await.clone();
        let (binary_override, keep_user_mcp, auto_system_proxy, proxy_env_overrides) =
            driver_overrides_from_settings(&settings_snap, &reviewer_clone);
        // F-02: Eagerly ensure private settings config dir exists (0700, non-symlink) so
        // Seatbelt always compiles `(deny file-read*/file-write* (subpath ".../config"))`.
        if let Err(err) = ensure_settings_config_dir(&state_clone.settings_path) {
            append_attempt_log(
                &state_clone,
                attempt_id,
                format!("[review] [error] Settings config directory check failed: {err}"),
            )
            .await;
            state_clone.active_reviews.lock().await.remove(&attempt_id);
            review_op_guard.finish_confirmed_stopped();
            return;
        }
        // F-02: Include exact settings_path (literal + canonical) in reviewer sandbox deny-read set.
        let mut denied_read_paths = vec![state_dir, auth_repo];
        for p in canonical_settings_deny_paths(&state_clone.settings_path) {
            if !denied_read_paths.contains(&p) {
                denied_read_paths.push(p);
            }
        }
        let spec = TurnStartSpec {
            attempt_id: aid,
            epoch: AttemptEpoch(1),
            turn_id: TurnId(1),
            work_dir: ws_path,
            prompt: review_prompt,
            role: DriverRole::ReviewerReadOnly,
            resume: None,
            sandbox_tier: admitted_tier,
            kernel_port: Some(state_clone.bound_port),
            denied_read_paths,
            extra_writable_paths: Vec::new(),
            binary_override,
            keep_user_mcp,
            auto_system_proxy,
            proxy_env_overrides,
        };

        let handler_res = match reviewer_clone.as_str() {
            "claude" => ClaudeCodeDriver::new(admitted_iso)
                .start_live_turn_with_sandbox(&spec, admitted_sandbox),
            "codex" => CodexDriver::new(admitted_iso)
                .start_live_turn_with_sandbox(&spec, admitted_sandbox),
            "gemini" => GeminiDriver::new(admitted_iso)
                .start_live_turn_with_sandbox(&spec, admitted_sandbox),
            "opencode" => OpenCodeDriver::new(admitted_iso)
                .start_live_turn_with_sandbox(&spec, admitted_sandbox),
            "pi" => PiDriver::new(admitted_iso)
                .start_live_turn_with_sandbox(&spec, admitted_sandbox),
            "cursor" => CursorDriver::new(admitted_iso)
                .start_live_turn_with_sandbox(&spec, admitted_sandbox),
            _ => {
                append_attempt_log(
                    &state_clone,
                    attempt_id,
                    format!("[review] Unsupported reviewer driver '{reviewer_clone}'"),
                )
                .await;
                state_clone.active_reviews.lock().await.remove(&attempt_id);
                review_op_guard.finish_confirmed_stopped();
                return;
            }
        };

        let mut handler = match handler_res {
            Ok(h) => h,
            Err(err) => {
                append_attempt_log(
                    &state_clone,
                    attempt_id,
                    format!("[review] Reviewer '{reviewer_clone}' failed to start: {err}"),
                )
                .await;
                state_clone.active_reviews.lock().await.remove(&attempt_id);
                review_op_guard.finish_confirmed_stopped();
                return;
            }
        };

        // F-04(3): Enforce an internal wall-clock deadline (including inside the drain loop)
        // and honor cancel_rx so a hung/chatty reviewer always terminates cleanly.
        let deadline = Instant::now() + Duration::from_secs(180);
        let mut saw_terminated = false;
        let mut was_cancelled = false;
        let mut timed_out = false;

        while Instant::now() < deadline {
            if cancel_rx.try_recv().is_ok() {
                was_cancelled = true;
                let _ = handler.cancel_turn();
                break;
            }
            while let Some(ev) = handler.poll_domain_event() {
                if Instant::now() >= deadline {
                    timed_out = true;
                    break;
                }
                if cancel_rx.try_recv().is_ok() {
                    was_cancelled = true;
                    break;
                }
                match ev.payload {
                    ActorEvent::PlanProposed { ref summary, .. }
                    | ActorEvent::ProgressUpdated { ref summary, .. } => {
                        append_attempt_log(
                            &state_clone,
                            attempt_id,
                            format!("[review] {summary}"),
                        )
                        .await;
                    }
                    ActorEvent::RateLimitedOrOffline { reason, .. } => {
                        append_attempt_log(
                            &state_clone,
                            attempt_id,
                            format!("[review] Rate limited / offline: {reason}"),
                        )
                        .await;
                    }
                    ActorEvent::TurnTerminated {
                        exit_code, summary, ..
                    } => {
                        // F-04(B): Verify candidate_oid has not changed before publishing final verdict.
                        let current_candidate_oid = state_clone
                            .kernel
                            .lock()
                            .await
                            .attempts
                            .get(&aid)
                            .and_then(|a| a.candidate_oid.clone());
                        if current_candidate_oid != expected_candidate_oid {
                            append_attempt_log(
                                &state_clone,
                                attempt_id,
                                "[review] Discarded stale review (candidate_oid changed)"
                                    .to_string(),
                            )
                            .await;
                        } else {
                            append_attempt_log(
                                &state_clone,
                                attempt_id,
                                format!(
                                    "[review] Review finished (exit={exit_code:?}): {summary}"
                                ),
                            )
                            .await;
                        }
                        saw_terminated = true;
                        break;
                    }
                    _ => {}
                }
            }
            if saw_terminated || was_cancelled || timed_out {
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
        if !saw_terminated {
            let _ = handler.cancel_turn();
            let msg = if was_cancelled {
                format!("[review] Reviewer '{reviewer_clone}' cancelled")
            } else {
                format!("[review] Reviewer '{reviewer_clone}' timed out")
            };
            append_attempt_log(&state_clone, attempt_id, msg).await;
        }
        for _ in 0..40 {
            if handler.is_process_stopped() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // F-04(3): Only clear active_reviews & op lock once OS process stop is CONFIRMED!
        if handler.is_process_stopped() {
            state_clone.active_reviews.lock().await.remove(&attempt_id);
            review_op_guard.finish_confirmed_stopped();
        } else {
            append_attempt_log(
                &state_clone,
                attempt_id,
                "[review] [error] Reviewer process stop could not be confirmed; attempt quarantined"
                    .to_string(),
            )
            .await;
            review_op_guard.finish_quarantined();
        }
    });

    Ok((reviewer_driver, resolved_reviewer_bot_id))
}

async fn review_attempt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(attempt_id): Path<u64>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;
    reject_if_shutting_down(&state)?;

    let req: ReviewRequest = if body.is_empty() {
        ReviewRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}")))?
    };

    // F-03(D): Run reservation + reviewer spawn in a detached task immune to HTTP cancellation.
    tokio::spawn(async move {
        let (reviewer_driver, reviewer_bot_id) = start_readonly_review_for_attempt(
            state,
            attempt_id,
            req.reviewer_driver,
            req.reviewer_bot_id,
        )
        .await?;
        Ok(Json(serde_json::json!({
            "ok": true,
            "attempt_id": attempt_id,
            "reviewer_driver": reviewer_driver,
            "reviewer_bot_id": reviewer_bot_id,
        })))
    })
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("review task failed: {e}"),
        )
    })?
}

async fn verify_and_merge_attempt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(attempt_id): Path<u64>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;
    reject_if_shutting_down(&state)?;

    let req: VerifyMergeRequest = if body.is_empty() {
        VerifyMergeRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}")))?
    };

    // F-01 & F-03(D): Run Verify & Merge inside a detached tokio::spawn task tracked in
    // `verify_waiters` so HTTP disconnect cannot drop `OpReserveGuard` mid-run AND
    // `shutdown_gracefully` awaits/gates verification before any authoritative HEAD commit!
    let aid = AttemptId(attempt_id);
    let (verify_done_tx, verify_done_rx) = watch::channel(false);
    struct VerifyDoneGuard(Option<watch::Sender<bool>>);
    impl Drop for VerifyDoneGuard {
        fn drop(&mut self) {
            if let Some(tx) = self.0.take() {
                let _ = tx.send(true);
            }
        }
    }
    state.verify_waiters.lock().await.insert(aid, verify_done_rx);

    tokio::spawn(async move {
        let _done_guard = VerifyDoneGuard(Some(verify_done_tx));

        // F-03 & F-04: Atomically reserve Verifying; refuse Running, Reviewing, Starting, or Unknown!
        let mut op_guard = reserve_attempt_op(&state, aid, AttemptOpState::Verifying)?;

        let driver_stop_state = {
            let drivers = state.drivers.lock().await;
            drivers.get(&aid).map(|h| *h.stop_rx.borrow())
        };
        match driver_stop_state {
            Some(DriverStopState::Running) => {
                return Err((
                    StatusCode::CONFLICT,
                    "cannot verify & merge while attempt driver process is still running"
                        .to_string(),
                ));
            }
            Some(DriverStopState::Unknown) => {
                op_guard.disarm();
                state
                    .attempt_ops
                    .lock()
                    .unwrap()
                    .insert(aid, AttemptOpState::UnknownQuarantined);
                return Err((
                    StatusCode::CONFLICT,
                    "cannot verify & merge while prior driver stop state is Unknown (quarantined)"
                        .to_string(),
                ));
            }
            Some(DriverStopState::ConfirmedStopped) | None => {}
        }
        if state.active_reviews.lock().await.contains(&attempt_id) {
            return Err((
                StatusCode::CONFLICT,
                "cannot verify & merge while cross-review is running for this attempt".to_string(),
            ));
        }
        let confirmed_stopped = true;

        // F-01 & F-04 & F-18: Resolve frozen recipe + strict sandbox + Stage 1 under short lock
        append_attempt_log(&state, attempt_id, "[verify] Starting Verify & Merge...".to_string())
            .await;
        let (mut prepared, sandbox, ws_id_opt, work_item_id) = {
            let mut k = state.kernel.lock().await;
            let (wid, trust, ws_info, frozen_recipe) = {
                let a = k.attempts.get(&aid).ok_or_else(|| {
                    (
                        StatusCode::NOT_FOUND,
                        format!("attempt {attempt_id} not found"),
                    )
                })?;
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
            let mut recipe = match frozen_recipe {
                Some(r) => r,
                None => {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        "no frozen verification recipe bound at WorkItem creation (zero-verify merge forbidden)"
                            .to_string(),
                    ));
                }
            };
            // F-02: Eagerly ensure private settings config dir exists (0700, non-symlink) so
            // Seatbelt always compiles `(deny file-read*/file-write* (subpath ".../config"))`.
            ensure_settings_config_dir(&state.settings_path)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
            // F-02: Include exact settings_path (literal + canonical) in verification sandbox deny-read set.
            for p in canonical_settings_deny_paths(&state.settings_path) {
                if !recipe.denied_read_paths.contains(&p) {
                    recipe.denied_read_paths.push(p);
                }
            }

            let requested_tier = match req.sandbox_tier.as_deref() {
                Some(raw) => parse_sandbox_tier(raw)?,
                None => SandboxTier::NativeLightweight,
            };
            let sandbox = select_admitted_sandbox(requested_tier, trust)?;

            if let Some((_, ref ws_path)) = ws_info {
                k.commit_working_tree_if_dirty(ws_path, "tomo: snapshot before verify")
                    .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
            }

            reject_if_shutting_down(&state)?;
            match k
                .prepare_candidate_verification(aid, &recipe, now_ms())
                .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?
            {
                PrepareVerifyResult::Blocked(out) => {
                    {
                        let mut meta = state.attempt_meta.write().await;
                        if let Some(m) = meta.get_mut(&attempt_id) {
                            m.updated_at_ms = m.updated_at_ms.max(now_ms());
                        }
                    }
                    op_guard.complete_idle();
                    return Ok(Json(serde_json::json!({
                        "ok": false,
                        "attempt_id": attempt_id,
                        "outcome": out,
                        "backup_ref": null,
                    })));
                }
                PrepareVerifyResult::Ready(p) => {
                    op_guard.mark_side_effects_started();
                    (*p, sandbox, ws_info.map(|(ws, _)| ws), wid)
                }
            }
        };

        // F-18 & F-21: Execute sandboxed verification OUTSIDE global `Mutex<Kernel>`,
        // moving `prepared` by value so one heavy permit cannot spawn concurrent runs.
        let (outcome, last_evidence) = loop {
            if state.shutting_down.load(Ordering::Acquire) {
                let mut k = state.kernel.lock().await;
                let _ = k.abort_prepared_verification_on_shutdown(prepared, true, now_ms());
                return Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    "verify-merge aborted due to server shutdown".to_string(),
                ));
            }
            let (prepared_back, vres) =
                Kernel::execute_prepared_verification(prepared, sandbox.as_ref())
                    .await
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            let evidence = vres.evidence_summary.clone();
            let step = {
                let mut k = state.kernel.lock().await;
                // F-01: Re-check shutdown & quarantine gate right before committing HEAD /
                // emitting MergeCasCommitted so a stale verify task can NEVER mutate repo HEAD
                // after shutdown begins or after timeout quarantine!
                let op_still_verifying = state
                    .attempt_ops
                    .lock()
                    .map(|ops| ops.get(&aid).copied() == Some(AttemptOpState::Verifying))
                    .unwrap_or(false);
                if state.shutting_down.load(Ordering::Acquire) || !op_still_verifying {
                    let _ = k.abort_prepared_verification_on_shutdown(
                        prepared_back,
                        vres.confirmed_stopped,
                        now_ms(),
                    );
                    return Err((
                        StatusCode::SERVICE_UNAVAILABLE,
                        "verify-merge aborted before commit due to server shutdown or quarantine"
                            .to_string(),
                    ));
                }
                k.finalize_prepared_verification_with_shutdown(
                    prepared_back,
                    vres,
                    sandbox.tier(),
                    now_ms(),
                    Some(&state.shutting_down),
                )
                .map_err(|e| match e {
                    KernelError::InvalidState(msg) if msg.contains("server shutdown") => {
                        (StatusCode::SERVICE_UNAVAILABLE, msg)
                    }
                    other => (StatusCode::BAD_REQUEST, other.to_string()),
                })?
            };
            match step {
                FinalizeVerifyStep::Completed(out) => break (out, Some(evidence)),
                FinalizeVerifyStep::NeedsReverify(next_p) => prepared = *next_p,
            }
        };

        let mut backup_ref = None;
        if outcome == VerifyOutcome::Passed {
            // F-07 & F-04(1): Siblings were transitioned to `Cancelling` holding their leases;
            // cancel & await BOTH coder AND reviewer stop confirmation BEFORE releasing leases!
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
                if !sib_stopped {
                    state
                        .attempt_ops
                        .lock()
                        .unwrap()
                        .insert(sib, AttemptOpState::UnknownQuarantined);
                }
                let mut k = state.kernel.lock().await;
                let _ = k.complete_sibling_cancellation(sib, sib_stopped, now_ms());
            }

            if let Some(ws_id) = ws_id_opt {
                let mut k = state.kernel.lock().await;
                if let Ok(bref) = k.safe_gc_workspace(ws_id, confirmed_stopped, now_ms()) {
                    backup_ref = Some(bref);
                }
            }

            // Auto-dispatch any DAG-blocked WorkItems that became Runnable after this merge
            dispatch_unblocked_dag_launches(&state).await;
        }

        let verify_log = if outcome != VerifyOutcome::Passed {
            match last_evidence.as_deref().filter(|s| !s.is_empty()) {
                Some(detail) => format!("[verify] Verify & Merge outcome: {outcome:?} ({detail})"),
                None => format!("[verify] Verify & Merge outcome: {outcome:?}"),
            }
        } else {
            format!("[verify] Verify & Merge outcome: {outcome:?}")
        };
        append_attempt_log(&state, attempt_id, verify_log).await;

        op_guard.complete_idle();
        Ok(Json(serde_json::json!({
            "ok": outcome == VerifyOutcome::Passed,
            "attempt_id": attempt_id,
            "outcome": outcome,
            "backup_ref": backup_ref,
            "detail": if outcome != VerifyOutcome::Passed { last_evidence } else { None },
        })))
    })
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("verify-merge task failed: {e}"),
        )
    })?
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

    // F-07, F-03 & F-04: On Abort, cancel reserved Starting ops, signal BOTH coder driver
    // AND reviewer cancellation & await stop confirmation BEFORE releasing lease!
    let abort_confirmed_stopped = if let KernelCommand::Abort { attempt_id, .. } = &cmd {
        let op_before = {
            let mut ops = state.attempt_ops.lock().unwrap();
            let cur = ops.get(attempt_id).copied().unwrap_or(AttemptOpState::Idle);
            if cur == AttemptOpState::Starting {
                ops.insert(*attempt_id, AttemptOpState::Idle);
            }
            cur
        };
        if op_before == AttemptOpState::UnknownQuarantined {
            false
        } else {
            let stopped = cancel_and_wait_driver_stop(&state, *attempt_id).await;
            if !stopped {
                state
                    .attempt_ops
                    .lock()
                    .unwrap()
                    .insert(*attempt_id, AttemptOpState::UnknownQuarantined);
            }
            stopped
        }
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

    // F-11: Explicit CLI `--editor` override takes precedence over persisted settings.
    let editor_cmd = if let Some(ref cli_ed) = state.cli_overrides.editor {
        cli_ed.clone()
    } else {
        let s = state.settings.read().await;
        if !s.editor.is_empty() {
            s.editor.clone()
        } else {
            state.editor_bin.clone()
        }
    };

    // F-10: Validate editor spec strictly BEFORE calling human_takeover!
    parse_editor_spec(&editor_cmd)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid editor spec: {e}")))?;

    let is_takeover = matches!(req.mode, EditorMode::TakeOver);
    let path = {
        let mut k = state.kernel.lock().await;
        let path = k
            .workspaces
            .path(req.workspace_id)
            .ok_or_else(|| (StatusCode::NOT_FOUND, "workspace not found".to_string()))?
            .to_path_buf();
        if is_takeover {
            k.workspaces
                .human_takeover(req.workspace_id, &state.human_principal)
                .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        }
        path
    };

    let launch_cmd = editor_cmd.clone();
    let launch_path = path.clone();
    let launch_res = tokio::task::spawn_blocking(move || {
        ade_harness::launch_external_editor(&launch_cmd, &launch_path)
    })
    .await
    .map_err(|e| format!("editor launch task failed: {e}"))
    .and_then(|r| r.map_err(|e| e.to_string()));

    match launch_res {
        Ok(pid) => {
            let _ = Principal::Kernel;
            Ok(Json(serde_json::json!({ "ok": true, "editor_pid": pid })))
        }
        Err(err) => {
            // F-10: Roll back human_takeover lease if editor launch failed!
            if is_takeover {
                let mut k = state.kernel.lock().await;
                let _ = k.workspaces.human_return(req.workspace_id);
            }
            Err((StatusCode::INTERNAL_SERVER_ERROR, err))
        }
    }
}

// ============================================================================
// Wave 2: Authenticated IM Chat / SuperAgent Denoising & Dispatch Routes
// ============================================================================

#[derive(Debug, Deserialize)]
pub struct PostChatMessageRequest {
    pub content: String,
    #[serde(default)]
    pub router_mode: Option<SuperAgentRouterMode>,
    #[serde(default)]
    pub auto_dispatch: Option<bool>,
    #[serde(default)]
    pub force_mock: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct ConfirmChatMessageRequest {
    #[serde(default)]
    pub force_mock: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct UpdateChatOrganizationRequest {
    #[serde(default)]
    pub chat_categories: Option<Vec<ChatCategory>>,
    #[serde(default)]
    pub chat_groups: Option<Vec<ChatGroup>>,
    #[serde(default)]
    pub bot_category_map: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub bot_order: Option<Vec<String>>,
    #[serde(default)]
    pub pinned_channel_ids: Option<Vec<String>>,
    #[serde(default)]
    pub superagent_router_mode: Option<SuperAgentRouterMode>,
    #[serde(default)]
    pub superagent_auto_dispatch: Option<bool>,
}

async fn build_chat_state_response(state: &AppState) -> ChatStateResponse {
    let settings = state.settings.read().await.clone();
    let messages = state.chat_store.lock().await.messages().clone();
    ChatStateResponse {
        superagent_router_mode: settings.superagent_router_mode,
        superagent_auto_dispatch: settings.superagent_auto_dispatch,
        chat_categories: settings.chat_categories,
        chat_groups: settings.chat_groups,
        bot_category_map: settings.bot_category_map,
        pinned_channel_ids: settings.pinned_channel_ids,
        messages,
    }
}

async fn build_repo_status_summary(state: &AppState) -> RepoStatusSummary {
    let work_item_channels = state.chat_store.lock().await.work_item_channels().clone();
    let attempt_meta = state.attempt_meta.read().await.clone();
    let k = state.kernel.lock().await;

    let repo_name = k
        .authoritative_repo
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("workspace")
        .to_string();

    let mut active_count = 0usize;
    let mut waiting_count = 0usize;
    let mut succeeded_count = 0usize;
    let mut failed_count = 0usize;
    for w in k.work_items.values() {
        match w.state {
            WorkState::Succeeded => succeeded_count += 1,
            WorkState::Failed | WorkState::Cancelled => failed_count += 1,
            WorkState::Blocked
            | WorkState::Runnable
            | WorkState::Running
            | WorkState::WaitingHuman
            | WorkState::IntegrationPending => active_count += 1,
        }
    }

    let mut recent_active = Vec::new();
    for (aid, a) in &k.attempts {
        if a.state == AttemptState::WaitingHuman {
            waiting_count += 1;
        }
        // F-10: Only advertise attempts strictly eligible for Kernel `resume_attempt_for_followup`
        // (matching `orchestrator.rs:2450`: WaitingHuman | Cooldown | Failed, within turn/wall
        // budgets, and parent WorkItem in Runnable | Running | WaitingHuman — NEVER Executing!).
        if !matches!(
            a.state,
            AttemptState::WaitingHuman | AttemptState::Cooldown | AttemptState::Failed
        ) {
            continue;
        }
        if a.turns_used >= a.max_turns || a.active_wall_ms >= a.active_wall_timeout_ms {
            continue;
        }
        let Some(w) = k.work_items.get(&a.work_item_id) else {
            continue;
        };
        if !matches!(
            w.state,
            WorkState::Runnable | WorkState::Running | WorkState::WaitingHuman
        ) {
            continue;
        }
        let state_label = match a.state {
            AttemptState::WaitingHuman => "WaitingHuman",
            AttemptState::Cooldown => "Cooldown",
            AttemptState::Failed => "Failed",
            _ => continue,
        };
        let meta = attempt_meta.get(&aid.0);
        recent_active.push(ActiveAttemptSummary {
            attempt_id: aid.0,
            work_item_id: a.work_item_id.0,
            title: w.title.clone(),
            state: state_label.to_string(),
            bot_id: meta.and_then(|m| m.bot_id.clone()),
            driver: meta
                .map(|m| m.driver.clone())
                .unwrap_or_else(|| "mock".to_string()),
            origin_channel_id: work_item_channels.get(&a.work_item_id.0).cloned(),
            updated_at_ms: meta.map(|m| m.updated_at_ms).unwrap_or(0),
        });
    }

    RepoStatusSummary {
        repo_name,
        active_count,
        waiting_count,
        succeeded_count,
        failed_count,
        recent_active,
    }
}

fn default_chat_sandbox_tier(bot_tier: &str, force_mock: bool) -> String {
    if force_mock && !cfg!(target_os = "macos") {
        "local".to_string()
    } else if matches!(bot_tier, "native" | "local") {
        bot_tier.to_string()
    } else {
        "native".to_string()
    }
}

/// Detects a safe, non-shell default verification recipe for SuperAgent-dispatched
/// WorkItems when the user has not configured an explicit global default recipe.
/// Every returned program is strictly validated via `validate_verify_program`.
fn detect_default_verify_recipe(repo_root: &std::path::Path) -> Option<VerifyRecipeInput> {
    let recipe = if repo_root.join("Cargo.toml").is_file() {
        VerifyRecipeInput {
            program: "cargo".to_string(),
            args: vec!["test".to_string()],
            min_test_count: None,
            baseline_rerun_on_failure: false,
        }
    } else if repo_root.join("package.json").is_file() {
        let pkg_path = repo_root.join("package.json");
        let file = std::fs::File::open(&pkg_path).ok()?;
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(file, 64 * 1024), &mut buf).ok()?;
        let pkg: serde_json::Value = serde_json::from_slice(&buf).ok()?;
        let test_script = pkg
            .get("scripts")
            .and_then(|s| s.get("test"))
            .and_then(|v| v.as_str())
            .map(str::trim)?;
        if test_script.is_empty()
            || test_script
                .to_ascii_lowercase()
                .contains("no test specified")
        {
            return None;
        }
        if test_script == "node --test" {
            VerifyRecipeInput {
                program: "node".to_string(),
                args: vec!["--test".to_string()],
                min_test_count: None,
                baseline_rerun_on_failure: false,
            }
        } else if repo_root.join("pnpm-lock.yaml").is_file() {
            VerifyRecipeInput {
                program: "pnpm".to_string(),
                args: vec!["test".to_string()],
                min_test_count: None,
                baseline_rerun_on_failure: false,
            }
        } else if repo_root.join("yarn.lock").is_file() {
            VerifyRecipeInput {
                program: "yarn".to_string(),
                args: vec!["test".to_string()],
                min_test_count: None,
                baseline_rerun_on_failure: false,
            }
        } else if repo_root.join("bun.lockb").is_file() || repo_root.join("bun.lock").is_file() {
            VerifyRecipeInput {
                program: "bun".to_string(),
                args: vec!["test".to_string()],
                min_test_count: None,
                baseline_rerun_on_failure: false,
            }
        } else {
            VerifyRecipeInput {
                program: "npm".to_string(),
                args: vec!["test".to_string()],
                min_test_count: None,
                baseline_rerun_on_failure: false,
            }
        }
    } else if repo_root.join("go.mod").is_file() {
        VerifyRecipeInput {
            program: "go".to_string(),
            args: vec!["test".to_string(), "./...".to_string()],
            min_test_count: None,
            baseline_rerun_on_failure: false,
        }
    } else if repo_root.join("pyproject.toml").is_file() || repo_root.join("pytest.ini").is_file() {
        VerifyRecipeInput {
            program: "pytest".to_string(),
            args: Vec::new(),
            min_test_count: None,
            baseline_rerun_on_failure: false,
        }
    } else {
        return None;
    };

    validate_verify_program(&recipe.program).ok()?;
    Some(recipe)
}

async fn execute_dispatch_plan(
    state: &AppState,
    channel_id: &str,
    plan: &mut DispatchPlanRecord,
    force_mock: bool,
) -> (Vec<u64>, Vec<u64>) {
    let settings_snap = state.settings.read().await.clone();
    // F-03: Re-resolve current channel candidates live (guards both initial dispatch AND /confirm
    // against group membership changes or newly disabled bots!).
    let live_candidates = match resolve_channel_candidates(
        channel_id,
        &settings_snap.bots,
        &settings_snap.chat_groups,
    ) {
        Ok(c) => c,
        Err(err) => {
            for step in &mut plan.steps {
                if step.action != DispatchAction::DirectReply {
                    step.status = DispatchStepStatus::Failed;
                    step.error = Some(err.clone());
                }
            }
            return (Vec::new(), Vec::new());
        }
    };

    let default_verify = if !settings_snap.default_verify_program.trim().is_empty() {
        Some(VerifyRecipeInput {
            program: settings_snap.default_verify_program.trim().to_string(),
            args: settings_snap.default_verify_args.clone(),
            min_test_count: None,
            baseline_rerun_on_failure: false,
        })
    } else {
        let repo_root = state.kernel.lock().await.authoritative_repo.clone();
        detect_default_verify_recipe(&repo_root)
    };

    let mut step_work_items: BTreeMap<usize, u64> = BTreeMap::new();
    let mut linked_wids: Vec<u64> = Vec::new();
    let mut linked_aids: Vec<u64> = Vec::new();

    for step in &mut plan.steps {
        if step.action != DispatchAction::DirectReply
            && !live_candidates.iter().any(|b| b.id == step.bot_id)
        {
            step.status = DispatchStepStatus::Failed;
            step.error = Some(format!(
                "bot '{}' is no longer an enabled member of channel '{channel_id}'",
                step.bot_id
            ));
            continue;
        }

        match step.action {
            DispatchAction::DirectReply => {
                step.status = DispatchStepStatus::Dispatched;
            }
            DispatchAction::FollowupAttempt => {
                let Some(target_aid) = step.target_attempt_id else {
                    step.status = DispatchStepStatus::Failed;
                    step.error = Some("missing target_attempt_id".to_string());
                    continue;
                };
                // F-03 & F-10: Re-verify live attempt ownership, channel scope, and follow-up
                // eligibility right before executing (blocks cross-bot hijack & stale /confirm!).
                let live_summary = build_repo_status_summary(state)
                    .await
                    .recent_active
                    .into_iter()
                    .find(|a| a.attempt_id == target_aid);
                let Some(live_attempt) = live_summary else {
                    step.status = DispatchStepStatus::Failed;
                    step.error = Some(format!(
                        "attempt #{target_aid} is not currently eligible for follow-up"
                    ));
                    continue;
                };
                if !attempt_allowed_in_channel(
                    channel_id,
                    &live_attempt,
                    &live_candidates,
                    &step.bot_id,
                ) {
                    step.status = DispatchStepStatus::Failed;
                    step.error = Some(format!(
                        "attempt #{target_aid} is not owned by bot '{}' within channel '{channel_id}'",
                        step.bot_id
                    ));
                    continue;
                }
                step.work_item_id = Some(live_attempt.work_item_id);

                // F-03 & F-11: Only bind origin channel if unmapped; NEVER overwrite an existing
                // group's channel ownership when SuperAgent follows up an attempt!
                {
                    let mut store = state.chat_store.lock().await;
                    if store.work_item_channel(live_attempt.work_item_id).is_none() {
                        store.register_work_item_channel(
                            live_attempt.work_item_id,
                            channel_id.to_string(),
                        );
                    }
                }

                let drv_opt = if force_mock {
                    Some("mock".to_string())
                } else {
                    Some(step.driver.clone())
                };
                match followup_attempt_internal(
                    state.clone(),
                    target_aid,
                    step.prompt.clone(),
                    drv_opt,
                )
                .await
                {
                    Ok(out) => {
                        step.status = DispatchStepStatus::Dispatched;
                        step.attempt_id = Some(out.attempt_id);
                        step.error = None;
                        if !linked_aids.contains(&out.attempt_id) {
                            linked_aids.push(out.attempt_id);
                        }
                        if !linked_wids.contains(&live_attempt.work_item_id) {
                            linked_wids.push(live_attempt.work_item_id);
                        }
                    }
                    Err((_, err)) => {
                        step.status = DispatchStepStatus::Failed;
                        step.error = Some(err);
                    }
                }
            }
            DispatchAction::CreateWorkItem => {
                let mut deps = Vec::with_capacity(step.depends_on_steps.len());
                let mut missing_dep = None;
                for &dep_idx in &step.depends_on_steps {
                    if let Some(&dep_wid) = step_work_items.get(&dep_idx) {
                        deps.push(dep_wid);
                    } else {
                        missing_dep = Some(dep_idx);
                        break;
                    }
                }
                if let Some(dep_idx) = missing_dep {
                    step.status = DispatchStepStatus::Failed;
                    step.error = Some(format!(
                        "upstream step {dep_idx} did not produce a work item"
                    ));
                    continue;
                }

                let bot_tier = settings_snap
                    .bots
                    .iter()
                    .find(|b| b.id == step.bot_id)
                    .map(|b| b.sandbox_tier.as_str())
                    .unwrap_or(&settings_snap.default_sandbox_tier);
                let req = CreateTaskRequest {
                    title: step.title.clone(),
                    prompt: step.prompt.clone(),
                    driver: None,
                    drivers: None,
                    bot_ids: Some(vec![step.bot_id.clone()]),
                    best_of_n: 1,
                    sandbox_tier: default_chat_sandbox_tier(bot_tier, force_mock),
                    depends_on: deps,
                    verify_recipe: default_verify.clone(),
                    trust: None,
                    auto_review: false,
                };
                match create_task_internal(state, req, force_mock, Some(channel_id)).await {
                    Ok(out) => {
                        step.status = DispatchStepStatus::Dispatched;
                        step.work_item_id = Some(out.work_item_id);
                        step.attempt_id = out.attempt_ids.first().copied();
                        step.error = None;
                        step_work_items.insert(step.step_index, out.work_item_id);
                        if !linked_wids.contains(&out.work_item_id) {
                            linked_wids.push(out.work_item_id);
                        }
                        for aid in out.attempt_ids {
                            if !linked_aids.contains(&aid) {
                                linked_aids.push(aid);
                            }
                        }
                    }
                    Err((_, err)) => {
                        step.status = DispatchStepStatus::Failed;
                        step.error = Some(err);
                    }
                }
            }
        }
    }

    (linked_wids, linked_aids)
}

fn summarize_dispatch_reply(
    plan: &DispatchPlanRecord,
    pending_confirmation: bool,
    direct_reply: Option<String>,
) -> String {
    if let Some(reply) = direct_reply {
        return reply;
    }
    if pending_confirmation {
        let lines: Vec<String> = plan
            .steps
            .iter()
            .map(|s| {
                let dep_note = if s.depends_on_steps.is_empty() {
                    String::new()
                } else {
                    format!("（依赖步骤 {:?}）", s.depends_on_steps)
                };
                format!("{}. [{}] {}{}", s.step_index + 1, s.bot_name, s.title, dep_note)
            })
            .collect();
        return format!(
            "已去噪整理为执行计划（待你确认后派发）：\n{}\n\n路由说明：{}",
            lines.join("\n"),
            plan.rationale
        );
    }

    let ok_count = plan
        .steps
        .iter()
        .filter(|s| s.status == DispatchStepStatus::Dispatched)
        .count();
    let fail_count = plan
        .steps
        .iter()
        .filter(|s| s.status == DispatchStepStatus::Failed)
        .count();
    let lines: Vec<String> = plan
        .steps
        .iter()
        .map(|s| match s.status {
            DispatchStepStatus::Dispatched => {
                let ref_tag = match (s.work_item_id, s.attempt_id) {
                    (Some(wid), Some(aid)) => format!("任务 #{wid} / Attempt #{aid}"),
                    (Some(wid), None) => format!("任务 #{wid}（等待前置合并后自动启动）"),
                    (None, Some(aid)) => format!("Attempt #{aid}"),
                    (None, None) => "已处理".to_string(),
                };
                format!("• [{}] {} -> {}", s.bot_name, s.title, ref_tag)
            }
            DispatchStepStatus::Failed => format!(
                "• [{}] {} -> 派发失败：{}",
                s.bot_name,
                s.title,
                s.error.as_deref().unwrap_or("unknown error")
            ),
            DispatchStepStatus::Pending => format!("• [{}] {} -> 待派发", s.bot_name, s.title),
        })
        .collect();
    if fail_count == 0 {
        format!(
            "已自动去噪并派发 {} 项任务：\n{}",
            ok_count,
            lines.join("\n")
        )
    } else {
        format!(
            "派发完成（成功 {}，失败 {}）：\n{}",
            ok_count,
            fail_count,
            lines.join("\n")
        )
    }
}

async fn chat_get_state(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<ChatStateResponse>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;
    // F-17: Reject with 503 during graceful shutdown so clients don't read stale repo state.
    reject_if_shutting_down(&state)?;
    Ok(Json(build_chat_state_response(&state).await))
}

async fn chat_post_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(channel_id): Path<String>,
    Json(req): Json<PostChatMessageRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;
    reject_if_shutting_down(&state)?;

    validate_channel_id(&channel_id).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let content = req.content.trim().to_string();
    if content.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "content must not be empty".to_string()));
    }
    if content.len() > MAX_CHAT_MESSAGE_BYTES || content.contains('\0') {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("content must be <= {MAX_CHAT_MESSAGE_BYTES} bytes without NUL bytes"),
        ));
    }

    let settings_snap = state.settings.read().await.clone();
    let candidates =
        resolve_channel_candidates(&channel_id, &settings_snap.bots, &settings_snap.chat_groups)
            .map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    let effective_router_mode = req
        .router_mode
        .unwrap_or(settings_snap.superagent_router_mode);
    let effective_auto_dispatch = req
        .auto_dispatch
        .unwrap_or(settings_snap.superagent_auto_dispatch);

    let user_message = {
        let mut store = state.chat_store.lock().await;
        let msg = store.append_message(
            channel_id.clone(),
            ChatRole::User,
            None,
            state.human_principal.clone(),
            content.clone(),
            now_ms(),
            None,
            Vec::new(),
            Vec::new(),
            false,
        );
        store
            .save()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        msg
    };

    let installed_clis = state.installed_clis.read().await.clone();
    let repo_status = build_repo_status_summary(&state).await;
    let (state_dir, auth_repo) = {
        let k = state.kernel.lock().await;
        (k.state_dir().to_path_buf(), k.authoritative_repo.clone())
    };
    let planner_config = LlmPlannerConfig {
        state_dir: Some(state_dir),
        auth_repo: Some(auth_repo),
        settings_path: Some(state.settings_path.clone()),
        kernel_port: Some(state.bound_port),
        claude_bin: settings_snap.claude_bin.clone(),
        codex_bin: settings_snap.codex_bin.clone(),
        auto_system_proxy: settings_snap.auto_system_proxy,
        proxy_env_overrides: settings_snap.proxy_env_overrides(),
    };
    let plan_req = PlanRequest {
        channel_id: channel_id.clone(),
        content,
        router_mode: effective_router_mode,
        force_mock: req.force_mock,
        bots: settings_snap.bots.clone(),
        groups: settings_snap.chat_groups.clone(),
        installed_clis,
        repo_status,
        planner_config,
    };
    let mut plan_out = plan_dispatch(&plan_req)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    let (reply_role, reply_bot_id, reply_author) = if let Some(dm_bid) =
        channel_id.strip_prefix("bot:")
    {
        let bot = candidates
            .iter()
            .find(|b| b.id == dm_bid)
            .unwrap_or(&candidates[0]);
        (ChatRole::Bot, Some(bot.id.clone()), bot.name.clone())
    } else {
        (ChatRole::Superagent, None, "SuperAgent".to_string())
    };

    let (pending_confirmation, linked_wids, linked_aids) =
        if plan_out.plan.mode == DispatchMode::DirectReply {
            (false, Vec::new(), Vec::new())
        } else if !effective_auto_dispatch {
            (true, Vec::new(), Vec::new())
        } else {
            let (wids, aids) =
                execute_dispatch_plan(&state, &channel_id, &mut plan_out.plan, req.force_mock)
                    .await;
            (false, wids, aids)
        };

    let reply_text = summarize_dispatch_reply(
        &plan_out.plan,
        pending_confirmation,
        plan_out.direct_reply_text,
    );

    let reply_msg: ChatMessage = {
        let mut store = state.chat_store.lock().await;
        let msg = store.append_message(
            channel_id.clone(),
            reply_role,
            reply_bot_id,
            reply_author,
            reply_text,
            now_ms(),
            Some(plan_out.plan),
            linked_wids,
            linked_aids,
            pending_confirmation,
        );
        store
            .save()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        msg
    };

    let _ = state.chat_events.send(channel_id);
    Ok(Json(serde_json::json!({
        "ok": true,
        "user_message": user_message,
        "reply_messages": vec![reply_msg],
    })))
}

async fn chat_confirm_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<u64>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;
    reject_if_shutting_down(&state)?;

    let req: ConfirmChatMessageRequest = if body.is_empty() {
        ConfirmChatMessageRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}")))?
    };

    // F-06: Crash-safe & race-safe confirmation claim.
    // Acquire an in-memory in-flight slot so concurrent `/confirm` calls get 409 immediately,
    // while keeping `pending_confirmation = true` on disk until dispatch completes so a crash or
    // I/O failure mid-dispatch never permanently bricks confirmation!
    {
        let mut inflight = state.in_flight_confirms.lock().map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "in_flight_confirms lock poisoned".to_string(),
            )
        })?;
        if !inflight.insert(message_id) {
            return Err((
                StatusCode::CONFLICT,
                format!("chat message {message_id} confirmation is already in progress"),
            ));
        }
    }
    struct InFlightConfirmGuard {
        set: Arc<std::sync::Mutex<BTreeSet<u64>>>,
        id: u64,
    }
    impl Drop for InFlightConfirmGuard {
        fn drop(&mut self) {
            if let Ok(mut guard) = self.set.lock() {
                guard.remove(&self.id);
            }
        }
    }
    let _confirm_guard = InFlightConfirmGuard {
        set: state.in_flight_confirms.clone(),
        id: message_id,
    };

    // F-06: Two-phase crash-safe & concurrency-safe confirmation:
    // Phase 1: Check preconditions and persist `pending_confirmation = false` BEFORE launching
    // any WorkItem so a crash mid/post-dispatch can NEVER duplicate WorkItems on restart; if
    // Phase 1 save fails, restore ONLY this message's fields (never overwrite concurrent changes
    // to other messages!).
    let (channel_id, mut plan, reply_role, reply_bot_id, reply_author) = {
        let mut store = state.chat_store.lock().await;
        let (ch, plan, role, bid, author) = {
            let Some(msg) = store.get_message_mut(message_id) else {
                return Err((
                    StatusCode::NOT_FOUND,
                    format!("chat message {message_id} not found"),
                ));
            };
            if !msg.pending_confirmation {
                return Err((
                    StatusCode::CONFLICT,
                    format!("chat message {message_id} is not pending confirmation"),
                ));
            }
            let Some(plan) = msg.dispatch.clone() else {
                return Err((
                    StatusCode::CONFLICT,
                    format!("chat message {message_id} has no dispatch plan"),
                ));
            };
            msg.pending_confirmation = false;
            (
                msg.channel_id.clone(),
                plan,
                msg.role,
                msg.bot_id.clone(),
                msg.author_name.clone(),
            )
        };
        if let Err(err) = store.save() {
            if let Some(msg) = store.get_message_mut(message_id) {
                msg.pending_confirmation = true;
            }
            return Err((StatusCode::INTERNAL_SERVER_ERROR, err));
        }
        (ch, plan, role, bid, author)
    };

    let effective_force_mock = req.force_mock
        || plan
            .steps
            .iter()
            .all(|s| s.driver == "mock" && !plan.steps.is_empty());
    let (linked_wids, linked_aids) =
        execute_dispatch_plan(&state, &channel_id, &mut plan, effective_force_mock).await;
    let summary_text = summarize_dispatch_reply(&plan, false, None);

    // Phase 2: Persist final dispatch results; on save error, roll back ONLY message `message_id`
    // and remove the newly appended reply message so concurrent confirmations on other messages
    // are NEVER clobbered!
    let (updated_msg, reply_msg) = {
        let mut store = state.chat_store.lock().await;
        let prev_msg = store
            .get_message(message_id)
            .cloned()
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    format!("chat message {message_id} not found"),
                )
            })?;
        let updated = {
            let msg = store.get_message_mut(message_id).ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    format!("chat message {message_id} not found"),
                )
            })?;
            msg.dispatch = Some(plan.clone());
            msg.linked_work_item_ids = linked_wids.clone();
            msg.linked_attempt_ids = linked_aids.clone();
            msg.pending_confirmation = false;
            msg.clone()
        };
        let reply = store.append_message(
            channel_id.clone(),
            reply_role,
            reply_bot_id,
            reply_author,
            summary_text,
            now_ms(),
            Some(plan),
            linked_wids,
            linked_aids,
            false,
        );
        if let Err(err) = store.save() {
            let _ = store.remove_message(&channel_id, reply.id);
            if let Some(msg) = store.get_message_mut(message_id) {
                *msg = prev_msg;
            }
            return Err((StatusCode::INTERNAL_SERVER_ERROR, err));
        }
        (updated, reply)
    };

    let _ = state.chat_events.send(channel_id);
    Ok(Json(serde_json::json!({
        "ok": true,
        "message": updated_msg,
        "reply_messages": vec![reply_msg],
    })))
}

async fn chat_update_organization(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpdateChatOrganizationRequest>,
) -> Result<Json<ChatStateResponse>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state)
        .map_err(|(code, msg)| (code, msg.to_string()))?;
    reject_if_shutting_down(&state)?;

    tokio::spawn(async move {
        let _write_guard = state.settings_write_lock.lock().await;

        let mut next = state.settings.read().await.clone();
        if let Some(cats) = req.chat_categories {
            next.chat_categories = cats;
        }
        if let Some(groups) = req.chat_groups {
            next.chat_groups = groups;
        }
        if let Some(map) = req.bot_category_map {
            next.bot_category_map = map;
        }
        if let Some(order) = req.bot_order {
            let mut remaining: Vec<BotProfile> = std::mem::take(&mut next.bots);
            let mut reordered: Vec<BotProfile> = Vec::with_capacity(remaining.len());
            for id in order {
                let target_id = id.trim();
                if let Some(pos) = remaining.iter().position(|b| b.id == target_id) {
                    reordered.push(remaining.remove(pos));
                }
            }
            reordered.extend(remaining);
            next.bots = reordered;
        }
        if let Some(pins) = req.pinned_channel_ids {
            next.pinned_channel_ids = pins;
        }
        if let Some(mode) = req.superagent_router_mode {
            next.superagent_router_mode = mode;
        }
        if let Some(auto_disp) = req.superagent_auto_dispatch {
            next.superagent_auto_dispatch = auto_disp;
        }

        let next = next.normalized();
        validate_settings(&next, validate_verify_program)
            .map_err(|e| (StatusCode::BAD_REQUEST, e))?;

        let canonical_repo = state.kernel.lock().await.authoritative_repo.clone();
        if settings_path_overlaps_repo(&state.settings_path, &canonical_repo) {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "settings_path overlaps target repository; refusing write".to_string(),
            ));
        }

        let path = state.settings_path.clone();
        let to_save = next.clone();
        let save_outcome = tokio::task::spawn_blocking(move || {
            save_settings_atomic_detailed(&path, &to_save)
        })
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("chat organization save task failed: {e}"),
            )
        })?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;

        if let SaveSettingsOutcome::SavedWithoutDirSync(sync_err) = save_outcome {
            tracing::warn!(error = %sync_err, "chat organization persisted on disk but parent dir sync failed");
        }
        *state.settings.write().await = next;
        let _ = state.chat_events.send("superagent".to_string());
        Ok(Json(build_chat_state_response(&state).await))
    })
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("chat organization update task failed: {e}"),
        )
    })?
}

pub fn build_router(state: AppState) -> Router {
    let allow_tauri_origin = state.allow_tauri_origin;
    let router = Router::new()
        // Static UI Assets & Read-Only Query Channel
        .route("/", get(serve_index))
        .route("/assets/app.js", get(serve_app_js))
        .route("/assets/app.css", get(serve_app_css))
        .route("/avatars/{file}", get(serve_builtin_avatar))
        .route("/api/v1/avatars/{file}", get(serve_custom_avatar))
        .route("/api/v1/arbiter/avatars", post(upload_custom_avatar))
        .route("/api/v1/query/snapshot", get(query_snapshot))
        .route("/api/v1/query/views", get(query_views))
        .route("/api/v1/query/settings", get(query_settings))
        .route("/api/v1/query/inbox", get(query_inbox))
        .route("/api/v1/query/diffs/{attempt_id}", get(query_diff))
        .route(
            "/api/v1/query/attempts/{attempt_id}/live-diff",
            get(query_live_diff),
        )
        .route("/ws/readonly", get(ws_readonly))
        // Authenticated Arbiter Channel
        .route(
            "/api/v1/arbiter/settings",
            get(arbiter_get_settings).put(update_settings),
        )
        .route("/api/v1/arbiter/settings/redetect", post(redetect_settings))
        .route("/api/v1/arbiter/tasks", post(create_task))
        .route(
            "/api/v1/arbiter/attempts/{attempt_id}/verify-merge",
            post(verify_and_merge_attempt),
        )
        .route(
            "/api/v1/arbiter/attempts/{attempt_id}/followup",
            post(followup_attempt),
        )
        .route(
            "/api/v1/arbiter/attempts/{attempt_id}/review",
            post(review_attempt),
        )
        .route("/api/v1/arbiter/command", post(arbiter_command))
        .route("/api/v1/arbiter/open-editor", post(open_editor))
        // Wave 2: Authenticated IM Chat / SuperAgent Routes
        .route("/api/v1/chat/state", get(chat_get_state))
        .route(
            "/api/v1/chat/channels/{channel_id}/messages",
            post(chat_post_message),
        )
        .route(
            "/api/v1/chat/messages/{message_id}/confirm",
            post(chat_confirm_message),
        )
        .route("/api/v1/chat/organization", put(chat_update_organization))
        .with_state(state);

    if allow_tauri_origin {
        router.layer(middleware::from_fn(tauri_cors_middleware))
    } else {
        router
    }
}
