//! HTTP endpoints, bridge handler, and read-only `AUTONOMY.md` projection for soft autonomy
//! preferences (`docs/ade-spec.md` v2.2 §3 Domain 5 B36).
//!
//! Soft preference writes NEVER touch `PolicyEnvelope`, policy revisions, or `sync_bot_permissions`.

use ade_policy::arbiter;
use ade_projector::autonomy::render_autonomy_md;
use ade_proto::{
    AutonomyGrant, AutonomyGrantId, BotId, KernelCommand, MAX_ACTIVE_AUTONOMY_GRANTS,
    MAX_AUTONOMY_TEXT_SCALARS, MAX_PENDING_AUTONOMY_PROPOSALS,
};

use super::*;

type HttpError = (StatusCode, String);

fn http_error(e: KernelError) -> HttpError {
    let status = match &e {
        KernelError::NotFound(_) => StatusCode::NOT_FOUND,
        KernelError::StaleCard => StatusCode::CONFLICT,
        KernelError::Policy(_) => StatusCode::FORBIDDEN,
        _ => StatusCode::BAD_REQUEST,
    };
    (status, e.to_string())
}

fn parse_digest(field: &str, text: &str) -> Result<[u8; 32], HttpError> {
    let mut out = [0u8; 32];
    hex::decode_to_slice(text, &mut out).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            format!("{field} must be 64 hex characters"),
        )
    })?;
    Ok(out)
}

fn safe_path_segment(raw: &str) -> String {
    let trimmed = raw.trim();
    let safe = !trimmed.is_empty()
        && trimmed != "."
        && trimmed != ".."
        && !trimmed.contains('/')
        && !trimmed.contains('\\')
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if safe {
        trimmed.to_string()
    } else {
        let digest = Sha256::digest(raw.as_bytes());
        format!("id-{}", &hex::encode(digest)[..16])
    }
}

/// Directory containing read-only `AUTONOMY.md` projections for one repo:
/// `<config>/autonomy/<repo_instance_id>/` (outside every Bot's writable directory and workspace).
pub(super) fn autonomy_projection_dir(
    settings_path: &FsPath,
    repo_instance_id: &str,
) -> Result<PathBuf, String> {
    let config_dir = settings_path
        .parent()
        .ok_or_else(|| format!("settings path '{}' has no parent dir", settings_path.display()))?;
    Ok(config_dir
        .join("autonomy")
        .join(safe_path_segment(repo_instance_id)))
}

/// Atomically writes read-only `AUTONOMY.md` (`0444`) under
/// `<config>/autonomy/<repo_instance_id>/<bot_dir>/AUTONOMY.md`.
pub(super) fn write_read_only_autonomy_md(
    settings_path: &FsPath,
    repo_instance_id: &str,
    bot_id: &str,
    grants: &[AutonomyGrant],
) -> Result<PathBuf, String> {
    let repo_dir = autonomy_projection_dir(settings_path, repo_instance_id)?;
    let bot_dir = repo_dir.join(safe_path_segment(bot_id));
    ensure_regular_dir(&bot_dir)?;
    let path = bot_dir.join("AUTONOMY.md");
    let body = render_autonomy_md(bot_id, grants);

    let is_current = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
        && std::fs::read(&path).is_ok_and(|b| b == body.as_bytes());
    if is_current {
        set_read_only_mode(&path)?;
        return Ok(path);
    }

    let mut tmp = tempfile::NamedTempFile::new_in(&bot_dir)
        .map_err(|e| format!("failed to create temp file in '{}': {e}", bot_dir.display()))?;
    tmp.write_all(body.as_bytes())
        .and_then(|()| tmp.flush())
        .map_err(|e| format!("failed to write '{}': {e}", path.display()))?;
    set_read_only_mode(tmp.path())?;
    tmp.persist(&path)
        .map_err(|e| format!("failed to replace '{}': {}", path.display(), e.error))?;
    Ok(path)
}

fn ensure_regular_dir(dir: &FsPath) -> Result<(), String> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(format!("'{}' is not a regular directory", dir.display()));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(dir)
                .map_err(|err| format!("failed to create '{}': {err}", dir.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
            }
            Ok(())
        }
        Err(e) => Err(format!("failed to inspect '{}': {e}", dir.display())),
    }
}

#[cfg(unix)]
fn set_read_only_mode(path: &FsPath) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444))
        .map_err(|e| format!("failed to chmod '{}': {e}", path.display()))
}

#[cfg(not(unix))]
fn set_read_only_mode(_path: &FsPath) -> Result<(), String> {
    Ok(())
}

/// Refreshes the read-only `AUTONOMY.md` projection for `bot_id` from the live kernel grant list.
fn refresh_bot_autonomy_md(
    settings_path: &FsPath,
    repo_instance_id: &str,
    bot_id: &str,
    grants: &[AutonomyGrant],
) {
    if let Err(err) = write_read_only_autonomy_md(settings_path, repo_instance_id, bot_id, grants) {
        tracing::warn!(bot_id, error = %err, "failed to write read-only AUTONOMY.md projection");
    }
}

pub(super) fn handles(cmd: &KernelCommand) -> bool {
    matches!(
        cmd,
        KernelCommand::CreateAutonomyGrant { .. }
            | KernelCommand::RevokeAutonomyGrant { .. }
            | KernelCommand::ConfirmAutonomyProposal { .. }
            | KernelCommand::RejectAutonomyProposal { .. }
    )
}

pub(super) async fn run(
    state: &AppState,
    session: &ArbiterSession,
    cmd: KernelCommand,
) -> Result<Json<serde_json::Value>, HttpError> {
    let out = match cmd {
        KernelCommand::CreateAutonomyGrant { bot_id, text } => {
            let (grant_id, repo_id, grants_snap, bot_id_str) = {
                let mut k = state.kernel.lock().await;
                let ts = now_ms();
                let bot_id_str = bot_id.0.clone();
                let payload = arbiter::CreateAutonomyGrant { bot_id, text };
                let decision = session.decide(state, &mut k, &payload).map_err(http_error)?;
                let grant_id = k
                    .create_autonomy_grant(decision, payload, ts)
                    .map_err(http_error)?;
                let repo_id = k.repo_binding().0.as_str().to_string();
                let grants_snap: Vec<AutonomyGrant> =
                    k.active_autonomy_grants().cloned().collect();
                (grant_id, repo_id, grants_snap, bot_id_str)
            };
            refresh_bot_autonomy_md(&state.settings_path, &repo_id, &bot_id_str, &grants_snap);
            serde_json::json!({ "ok": true, "grant_id": grant_id.0 })
        }
        KernelCommand::RevokeAutonomyGrant { grant_id } => {
            let (repo_id, grants_snap, bot_id_opt) = {
                let mut k = state.kernel.lock().await;
                let ts = now_ms();
                let bot_id_opt = k
                    .active_autonomy_grants()
                    .find(|g| g.grant_id == grant_id)
                    .map(|g| g.bot_id.0.clone());
                let payload = arbiter::RevokeAutonomyGrant { grant_id };
                let decision = session.decide(state, &mut k, &payload).map_err(http_error)?;
                k.revoke_autonomy_grant(decision, grant_id, ts)
                    .map_err(http_error)?;
                let repo_id = k.repo_binding().0.as_str().to_string();
                let grants_snap: Vec<AutonomyGrant> =
                    k.active_autonomy_grants().cloned().collect();
                (repo_id, grants_snap, bot_id_opt)
            };
            if let Some(bot_id_str) = bot_id_opt {
                refresh_bot_autonomy_md(&state.settings_path, &repo_id, &bot_id_str, &grants_snap);
            }
            serde_json::json!({ "ok": true, "grant_id": grant_id.0 })
        }
        KernelCommand::ConfirmAutonomyProposal {
            proposal_id,
            text_digest,
        } => {
            let text_digest = parse_digest("text_digest", &text_digest)?;
            let (grant_id, repo_id, grants_snap, bot_id_opt) = {
                let mut k = state.kernel.lock().await;
                let ts = now_ms();
                let bot_id_opt = k
                    .pending_autonomy_proposals()
                    .find(|p| p.proposal_id == proposal_id)
                    .map(|p| p.bot_id.0.clone());
                let payload = arbiter::ConfirmAutonomyProposal {
                    proposal_id,
                    text_digest,
                };
                let decision = session.decide(state, &mut k, &payload).map_err(http_error)?;
                let grant_id = k
                    .confirm_autonomy_proposal(decision, payload, ts)
                    .map_err(http_error)?;
                let repo_id = k.repo_binding().0.as_str().to_string();
                let grants_snap: Vec<AutonomyGrant> =
                    k.active_autonomy_grants().cloned().collect();
                (grant_id, repo_id, grants_snap, bot_id_opt)
            };
            if let Some(bot_id_str) = bot_id_opt {
                refresh_bot_autonomy_md(&state.settings_path, &repo_id, &bot_id_str, &grants_snap);
            }
            serde_json::json!({ "ok": true, "grant_id": grant_id.0 })
        }
        KernelCommand::RejectAutonomyProposal { proposal_id } => {
            let mut k = state.kernel.lock().await;
            let ts = now_ms();
            let payload = arbiter::RejectAutonomyProposal { proposal_id };
            let decision = session.decide(state, &mut k, &payload).map_err(http_error)?;
            k.reject_autonomy_proposal(decision, proposal_id, ts)
                .map_err(http_error)?;
            serde_json::json!({ "ok": true, "proposal_id": proposal_id.0 })
        }
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                "not an autonomy command".to_string(),
            ));
        }
    };
    Ok(Json(out))
}

/// Returns `PreferencesPageData` including hex `text_digest` on every proposal and read-only
/// `projection_path`.
pub(super) async fn get_preferences(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, HttpError> {
    verify_arbiter_request(&headers, &state).map_err(|(code, msg)| (code, msg.to_string()))?;
    check_optional_repo_binding_headers(&headers, &state).await?;
    let available = authorization::presence_available(&state).await;
    let k = state.kernel.lock().await;
    let repo_id = k.repo_binding().0.as_str().to_string();
    let projection_path = autonomy_projection_dir(&state.settings_path, &repo_id)
        .ok()
        .map(|p| p.to_string_lossy().to_string());

    let grants: Vec<serde_json::Value> = k
        .active_autonomy_grants()
        .map(|g| {
            serde_json::json!({
                "grant_id": g.grant_id.0,
                "bot_id": g.bot_id.0,
                "text": g.text,
                "text_digest": hex::encode(g.text_digest),
                "issued_by": g.issued_by.0,
                "auth_method": g.auth_method,
                "command_id": g.command_id,
                "policy_rev_at_issue": g.policy_rev_at_issue,
                "created_at_ms": g.created_at_ms,
                "revoked_at_ms": g.revoked_at_ms,
            })
        })
        .collect();

    let proposals: Vec<serde_json::Value> = k
        .pending_autonomy_proposals()
        .map(|p| {
            serde_json::json!({
                "proposal_id": p.proposal_id.0,
                "bot_id": p.bot_id.0,
                "text": p.text,
                "text_digest": hex::encode(p.text_digest),
                "created_at_ms": p.proposed_at_ms,
            })
        })
        .collect();

    Ok(Json(serde_json::json!({
        "policy_revision": k.policy().revision(),
        "presence_available": available,
        "max_grants": MAX_ACTIVE_AUTONOMY_GRANTS,
        "max_proposals_per_bot": MAX_PENDING_AUTONOMY_PROPOSALS,
        "max_text_chars": MAX_AUTONOMY_TEXT_SCALARS,
        "grants": grants,
        "proposals": proposals,
        "projection_path": projection_path,
        "switches": {
            "auto_continue": k.policy().auto_continue(),
            "auto_complete_noncode": k.policy().auto_complete_noncode(),
            "auto_merge": k.policy().auto_merge(),
            "protected_branches": k.policy().protected_branches(),
        },
    })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposeAutonomyToolArgs {
    text: String,
}

/// `propose_autonomy_grant`. The attempt comes from the bridge session, never from arguments.
pub(super) async fn bridge_propose(
    bridge: &ServerKernelToolBridge,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let args: ProposeAutonomyToolArgs = parse_tool_args(args)?;
    let mut k = bridge.state.kernel.lock().await;
    let proposal_id: AutonomyGrantId = k
        .propose_autonomy_grant(bridge.parent_attempt_id, args.text, now_ms())
        .map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "proposal_id": proposal_id.0,
        "status": "waiting_for_human",
        "note": "No preference takes effect until the human confirms it.",
    }))
}

#[allow(dead_code)]
fn _unused_bot_id(_: BotId) {}

#[cfg(test)]
mod tests {
    use super::super::tests::{
        post_arbiter, read_json, register_bridge, seed_work_item, test_state, tool_ok, TEST_PORT,
    };
    use super::*;
    use tower::ServiceExt;

    async fn get_prefs(state: &AppState) -> serde_json::Value {
        let (instance, mount_gen) = {
            let k = state.kernel.lock().await;
            let (instance, mount_gen) = k.repo_binding();
            (instance.as_str().to_string(), mount_gen.to_string())
        };
        let req = Request::builder()
            .uri("/api/v1/arbiter/preferences")
            .header(header::HOST, format!("127.0.0.1:{TEST_PORT}"))
            .header("x-ade-arbiter-token", state.session_token.as_str())
            .header("x-tomo-repo-instance", instance)
            .header("x-tomo-mount-gen", mount_gen)
            .body(axum::body::Body::empty())
            .unwrap();
        let (status, json) = read_json(build_router(state.clone()).oneshot(req).await.unwrap()).await;
        assert_eq!(status, StatusCode::OK, "{json}");
        json
    }

    #[tokio::test]
    async fn preferences_crud_writes_readonly_autonomy_md_without_policy_bump() {
        let tmp = tempfile::tempdir().unwrap();
        let state = test_state(&tmp);
        let (_, ids) = seed_work_item(&state, 1).await;
        let aid = ids[0];
        let ws_path = state.kernel.lock().await.start_attempt(aid, 102).unwrap().1;
        let rev_before = state.kernel.lock().await.policy().revision();

        // Create grant directly.
        let (status, created) = post_arbiter(
            &state,
            "/api/v1/arbiter/command",
            serde_json::json!({
                "kind": "CreateAutonomyGrant",
                "bot_id": "bot-a",
                "text": "Prefer concise summaries."
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        assert_eq!(
            state.kernel.lock().await.policy().revision(),
            rev_before,
            "soft preference writes must NEVER bump policy revision"
        );

        // Verify read-only AUTONOMY.md under <config>/autonomy/<repo_instance_id>/<bot_dir>/
        let prefs = get_prefs(&state).await;
        let proj_dir = PathBuf::from(prefs["projection_path"].as_str().unwrap());
        let autonomy_file = proj_dir.join("bot-a").join("AUTONOMY.md");
        assert!(autonomy_file.exists(), "AUTONOMY.md must exist");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&autonomy_file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o444, "AUTONOMY.md must be read-only (0444)");
        }
        assert!(
            !autonomy_file.starts_with(&ws_path),
            "AUTONOMY.md must be outside workspace"
        );

        // Bridge proposal -> preferences lists text_digest -> confirm.
        let (tok, _guard) = register_bridge(&state, aid, Some("bot-a".to_string())).await;
        let prop = tool_ok(
            &state,
            &tok,
            "propose_autonomy_grant",
            serde_json::json!({ "text": "Ask less often on formatting choices." }),
        )
        .await;
        let proposal_id = prop["proposal_id"].as_u64().unwrap();
        let prefs2 = get_prefs(&state).await;
        let digest = prefs2["proposals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["proposal_id"] == proposal_id)
            .unwrap()["text_digest"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(digest.len(), 64);

        let (status, confirmed) = post_arbiter(
            &state,
            "/api/v1/arbiter/command",
            serde_json::json!({
                "kind": "ConfirmAutonomyProposal",
                "proposal_id": proposal_id,
                "text_digest": digest,
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{confirmed}");
        assert_eq!(
            state.kernel.lock().await.policy().revision(),
            rev_before,
            "confirming soft preference must NEVER bump policy revision"
        );
    }
}
