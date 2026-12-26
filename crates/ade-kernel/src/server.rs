use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ade_policy::arbiter::{AuthMethod, AuthenticatedHumanDecision};
use ade_policy::PolicyAmendmentProof;
use ade_projector::{ArbiterInboxProjector, DiffArtifactProjector, ViewProjector};
use ade_proto::{EventEnvelope, KernelCommand, Principal, WorkspaceId};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, RwLock};

use crate::orchestrator::Kernel;

const INDEX_HTML: &str = include_str!("../assets/index.html");

#[derive(Clone)]
pub struct AppState {
    pub kernel: Arc<Mutex<Kernel>>,
    pub inbox: Arc<RwLock<ArbiterInboxProjector>>,
    pub diffs: Arc<RwLock<DiffArtifactProjector>>,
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

#[derive(Debug, Serialize)]
pub struct SnapshotResponse {
    pub cursor: u64,
    pub inbox: ade_projector::ArbiterInboxSnapshot,
    pub diffs: ade_projector::DiffArtifactSnapshot,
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

/// Validates Host allowlist (anti-DNS-rebinding), Origin (anti-CSRF), and constant-time session token.
fn verify_arbiter_request(headers: &HeaderMap, state: &AppState) -> Result<(), (StatusCode, &'static str)> {
    let allowed_hosts = [
        format!("127.0.0.1:{}", state.bound_port),
        format!("localhost:{}", state.bound_port),
    ];
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !allowed_hosts.iter().any(|h| h == host) {
        return Err((StatusCode::FORBIDDEN, "Host header rejected (DNS rebinding guard)"));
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
        return Err((StatusCode::UNAUTHORIZED, "Missing or invalid X-ADE-Arbiter-Token"));
    }
    Ok(())
}

async fn apply_event_to_projectors(state: &AppState, ev: &EventEnvelope) {
    let _ = state.inbox.write().await.apply_checked(ev);
    let _ = state.diffs.write().await.apply_checked(ev);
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
                    // Resync from kernel event log without blocking write plane (T9)
                    let full = state.kernel.lock().await.event_log().to_vec();
                    let mut inbox = ArbiterInboxProjector::new();
                    let mut diffs = DiffArtifactProjector::new();
                    for ev in &full {
                        let _ = inbox.apply_checked(ev);
                        let _ = diffs.apply_checked(ev);
                    }
                    *state.inbox.write().await = inbox;
                    *state.diffs.write().await = diffs;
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
                .issue_scoped_grant(&decision, action_class, target_pattern, max_uses, expires_at_ms, ts)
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
            } => {
                match k.wal.get_effect_phase(effect_id) {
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
                }
            }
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
        .route("/api/v1/query/inbox", get(query_inbox))
        .route("/api/v1/query/diffs/{attempt_id}", get(query_diff))
        .route("/ws/readonly", get(ws_readonly))
        // Authenticated Arbiter Channel
        .route("/api/v1/arbiter/command", post(arbiter_command))
        .route("/api/v1/arbiter/open-editor", post(open_editor))
        .with_state(state)
}
