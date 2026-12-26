use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ade_harness::{
    auto_select_sandbox, detect_installed_clis, ClaudeCodeDriver, CodexDriver, DriverRole,
    TurnStartSpec,
};
use ade_policy::arbiter::{AuthMethod, AuthenticatedHumanDecision};
use ade_policy::{CapSet, PolicyAmendmentProof};
use ade_projector::{
    ArbiterInboxProjector, DagTopologyProjector, DiffArtifactProjector, KanbanBoardProjector,
    TimelineSwimlaneProjector, ViewProjector,
};
use ade_proto::{
    ActorEvent, AttemptEpoch, AttemptId, EventEnvelope, KernelCommand, Principal, SandboxTier,
    TrustLevel, TurnId, VerifyOutcome, WorkspaceId,
};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, RwLock};

use crate::orchestrator::Kernel;
use crate::verify::VerificationRecipe;

const INDEX_HTML: &str = include_str!("../assets/index.html");

#[derive(Clone)]
pub struct AppState {
    pub kernel: Arc<Mutex<Kernel>>,
    pub inbox: Arc<RwLock<ArbiterInboxProjector>>,
    pub diffs: Arc<RwLock<DiffArtifactProjector>>,
    pub kanban: Arc<RwLock<KanbanBoardProjector>>,
    pub dag: Arc<RwLock<DagTopologyProjector>>,
    pub timeline: Arc<RwLock<TimelineSwimlaneProjector>>,
    pub session_token: Arc<String>,
    pub bound_port: u16,
    pub editor_bin: String,
    pub human_principal: String,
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
    pub verify_cmd: Option<String>,
    #[serde(default)]
    pub trust: Option<TrustLevel>,
}

#[derive(Debug, Default, Deserialize)]
pub struct VerifyMergeRequest {
    #[serde(default)]
    pub verify_cmd: Option<String>,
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

async fn apply_event_to_projectors(state: &AppState, ev: &EventEnvelope) {
    let _ = state.inbox.write().await.apply_checked(ev);
    let _ = state.diffs.write().await.apply_checked(ev);
    let _ = state.kanban.write().await.apply_checked(ev);
    let _ = state.dag.write().await.apply_checked(ev);
    let _ = state.timeline.write().await.apply_checked(ev);
}

pub fn spawn_projector_pump(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut rx = state.kernel.lock().await.subscribe();
        // Catch up initial log
        let initial = state.kernel.lock().await.event_log().to_vec();
        for ev in &initial {
            apply_event_to_projectors(&state, ev).await;
        }
        loop {
            match rx.recv().await {
                Ok(ev) => apply_event_to_projectors(&state, &ev).await,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    // Resync all 5 projectors from kernel event log without blocking write plane (T9)
                    let full = state.kernel.lock().await.event_log().to_vec();
                    let mut inbox = ArbiterInboxProjector::new();
                    let mut diffs = DiffArtifactProjector::new();
                    let mut kanban = KanbanBoardProjector::new();
                    let mut dag = DagTopologyProjector::new();
                    let mut timeline = TimelineSwimlaneProjector::new();
                    for ev in &full {
                        let _ = inbox.apply_checked(ev);
                        let _ = diffs.apply_checked(ev);
                        let _ = kanban.apply_checked(ev);
                        let _ = dag.apply_checked(ev);
                        let _ = timeline.apply_checked(ev);
                    }
                    *state.inbox.write().await = inbox;
                    *state.diffs.write().await = diffs;
                    *state.kanban.write().await = kanban;
                    *state.dag.write().await = dag;
                    *state.timeline.write().await = timeline;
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
    let (c1, inbox) = state.inbox.read().await.snapshot();
    let (_c2, diffs) = state.diffs.read().await.snapshot();
    Json(SnapshotResponse {
        cursor: c1,
        inbox,
        diffs,
    })
}

async fn query_views(State(state): State<AppState>) -> Json<ViewsResponse> {
    let (repo_path, default_target_ref, state_dir, workspaces_dir) = {
        let k = state.kernel.lock().await;
        (
            k.authoritative_repo.to_string_lossy().to_string(),
            k.default_target_ref().0.clone(),
            k.state_dir().to_string_lossy().to_string(),
            k.workspaces_dir().to_string_lossy().to_string(),
        )
    };
    let (cursor, inbox) = state.inbox.read().await.snapshot();
    let (_, diffs) = state.diffs.read().await.snapshot();
    let (_, kanban) = state.kanban.read().await.snapshot();
    let (_, dag) = state.dag.read().await.snapshot();
    let (_, timeline) = state.timeline.read().await.snapshot();

    Json(ViewsResponse {
        cursor,
        repo_path,
        default_target_ref,
        state_dir,
        workspaces_dir,
        installed_clis: detect_installed_clis(),
        inbox,
        diffs,
        kanban,
        dag,
        timeline,
    })
}

async fn query_inbox(State(state): State<AppState>) -> Json<ade_projector::ArbiterInboxSnapshot> {
    let (_, inbox) = state.inbox.read().await.snapshot();
    Json(inbox)
}

async fn query_diff(
    State(state): State<AppState>,
    Path(attempt_id): Path<u64>,
) -> Result<Json<ade_projector::AttemptView>, StatusCode> {
    let (_, diffs) = state.diffs.read().await.snapshot();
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
    let mut interval = tokio::time::interval(Duration::from_millis(80));
    loop {
        interval.tick().await;
        let (cursor, inbox) = state.inbox.read().await.snapshot();
        if cursor > last_sent_cursor {
            let msg = serde_json::json!({
                "projector_version": ArbiterInboxProjector::PROJECTOR_VERSION,
                "from_cursor_exclusive": last_sent_cursor,
                "to_cursor_inclusive": cursor,
                "inbox_pending": inbox.items.values().filter(|i| !i.resolved).count(),
            });
            if socket.send(Message::Text(msg.to_string().into())).await.is_err() {
                break;
            }
            last_sent_cursor = cursor;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_attempt_driver_task(
    state: AppState,
    attempt_id: AttemptId,
    ws_path: PathBuf,
    state_dir: PathBuf,
    auth_repo: PathBuf,
    title: String,
    prompt: String,
    driver_kind: String,
    sandbox_tier: SandboxTier,
) {
    tokio::spawn(async move {
        if driver_kind == "mock" {
            let summary_file = ws_path.join(format!("tomo-attempt-{}.md", attempt_id.0));
            let content = format!(
                "# TOMO Mock Task Summary\n\n- Attempt: {}\n- Title: {}\n- Prompt: {}\n",
                attempt_id.0, title, prompt
            );
            let _ = std::fs::write(&summary_file, content);

            let mut k = state.kernel.lock().await;
            let _ = k.commit_working_tree_if_dirty(
                &ws_path,
                &format!("tomo(mock): {title}"),
            );
            let _ = k.record_candidate_diff_and_attention(
                attempt_id,
                &format!("mock driver completed for '{title}'"),
                sandbox_tier,
                now_ms(),
            );
            return;
        }

        let sandbox = auto_select_sandbox(sandbox_tier);
        let iso = sandbox.capabilities().clone();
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
            "claude" => ClaudeCodeDriver::new(iso).start_live_turn(&spec),
            "codex" => CodexDriver::new(iso).start_live_turn(&spec),
            _ => return,
        };

        let mut handler = match handler_res {
            Ok(h) => h,
            Err(err) => {
                let mut k = state.kernel.lock().await;
                let _ = k.handle_rate_limit_or_offline(
                    attempt_id,
                    &format!("driver start failed: {err}"),
                    false,
                    None,
                    now_ms(),
                );
                return;
            }
        };

        let mut final_summary = format!("{driver_kind} turn completed");
        let max_ticks = 6_000u32; // up to 10 min polling at 100ms
        for _ in 0..max_ticks {
            let mut terminated = false;
            while let Some(ev) = handler.poll_domain_event() {
                if let Some(sref) = handler.session_ref() {
                    let mut k = state.kernel.lock().await;
                    if let Some(a) = k.attempts.get_mut(&attempt_id) {
                        a.session_ref = Some(sref);
                    }
                }
                match ev.payload {
                    ActorEvent::RateLimitedOrOffline {
                        reason,
                        retry_after_ms,
                        auth_expired,
                    } => {
                        let mut k = state.kernel.lock().await;
                        let _ = k.handle_rate_limit_or_offline(
                            attempt_id,
                            &reason,
                            auth_expired,
                            retry_after_ms,
                            now_ms(),
                        );
                    }
                    ActorEvent::TurnTerminated { summary, .. } => {
                        final_summary = summary;
                        terminated = true;
                        break;
                    }
                    _ => {}
                }
            }
            if terminated {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        let mut k = state.kernel.lock().await;
        if let Some(sref) = handler.session_ref() {
            if let Some(a) = k.attempts.get_mut(&attempt_id) {
                a.session_ref = Some(sref);
            }
        }
        let _ = k.commit_working_tree_if_dirty(&ws_path, &format!("tomo({driver_kind}): {title}"));
        let _ = k.record_candidate_diff_and_attention(
            attempt_id,
            &final_summary,
            sandbox_tier,
            now_ms(),
        );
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
            format!("invalid driver '{}' (expected claude, codex, or mock)", req.driver),
        ));
    }
    if !(1..=3).contains(&req.best_of_n) {
        return Err((
            StatusCode::BAD_REQUEST,
            "best_of_n must be between 1 and 3".to_string(),
        ));
    }
    let sandbox_tier = parse_sandbox_tier(&req.sandbox_tier)?;
    let trust = req.trust.unwrap_or(TrustLevel::HumanAuthored);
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
            sandbox_tier,
        );
    }

    Ok(Json(serde_json::json!({
        "ok": true,
        "work_item_id": wid.0,
        "attempt_ids": attempt_ids,
        "target_ref": target_ref.0,
        "verify_cmd": req.verify_cmd,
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

    let tier = match req.sandbox_tier.as_deref() {
        Some(raw) => parse_sandbox_tier(raw)?,
        None => SandboxTier::NativeLightweight,
    };
    let sandbox = auto_select_sandbox(tier);
    let recipe = match req.verify_cmd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(cmd) => VerificationRecipe::new(
            "/bin/sh".to_string(),
            vec!["-c".to_string(), cmd.to_string()],
            Duration::from_secs(30),
            None,
        ),
        None => VerificationRecipe::new(
            "/bin/sh".to_string(),
            vec!["-c".to_string(), "true".to_string()],
            Duration::from_secs(10),
            None,
        ),
    };

    let aid = AttemptId(attempt_id);
    let mut k = state.kernel.lock().await;
    let ws_info = k.attempts.get(&aid).and_then(|a| {
        a.workspace_id.and_then(|ws| {
            k.workspaces
                .path(ws)
                .map(|p| (ws, p.to_path_buf()))
        })
    });
    if let Some((_, ref ws_path)) = ws_info {
        let _ = k.commit_working_tree_if_dirty(ws_path, "tomo: snapshot before verify");
    }

    let outcome = k
        .verify_and_merge(aid, &recipe, sandbox.as_ref(), now_ms())
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;

    let mut backup_ref = None;
    if outcome == VerifyOutcome::Passed {
        if let Some((ws_id, _)) = ws_info {
            if let Ok(bref) = k.safe_gc_workspace(ws_id, true, now_ms()) {
                backup_ref = Some(bref);
            }
        }
    }

    Ok(Json(serde_json::json!({
        "ok": true,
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
                .abort_attempt(&decision, attempt_id, ts)
                .map(|_| serde_json::json!({ "ok": true })),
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
