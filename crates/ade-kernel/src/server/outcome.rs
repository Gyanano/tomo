//! HTTP endpoints and bridge handler for turn outcomes and clarification questions
//! (`docs/ade-spec.md` v2.2 B04/B24/B38).

use ade_policy::arbiter;
use ade_proto::{
    decode_turn_outcome, AnswerChoice, AskId, AttemptId, AttemptState, CompleteKind, KernelCommand,
    OptionId, TrustLevel, TurnOutcome,
};

use super::*;

type HttpError = (StatusCode, String);

fn http_error(e: KernelError) -> HttpError {
    let status = match &e {
        KernelError::NotFound(_) => StatusCode::NOT_FOUND,
        KernelError::InvalidState(_) | KernelError::ResumeRejected(_) => StatusCode::CONFLICT,
        KernelError::Policy(_) => StatusCode::FORBIDDEN,
        _ => StatusCode::BAD_REQUEST,
    };
    (status, e.to_string())
}

fn trust_wire_label(trust: TrustLevel) -> &'static str {
    match trust {
        TrustLevel::TrustedKernel => "TrustedKernel",
        TrustLevel::HumanAuthored => "HumanAuthored",
        TrustLevel::InternalDerived => "InternalDerived",
        TrustLevel::UntrustedExternal => "UntrustedExternal",
    }
}

pub(super) fn handles(cmd: &KernelCommand) -> bool {
    matches!(cmd, KernelCommand::AnswerQuestion { .. })
}

pub(super) async fn run(
    state: &AppState,
    session: &ArbiterSession,
    cmd: KernelCommand,
) -> Result<Json<serde_json::Value>, HttpError> {
    let KernelCommand::AnswerQuestion {
        attempt_id,
        ask_id,
        choice,
    } = cmd
    else {
        return Err((
            StatusCode::BAD_REQUEST,
            "not an outcome command".to_string(),
        ));
    };

    let (resumed, prompt_text) = {
        let mut k = state.kernel.lock().await;
        let ts = now_ms();
        let pending_opt = k
            .pending_question(attempt_id)
            .filter(|q| q.ask_id == ask_id)
            .cloned();
        let payload = arbiter::AnswerQuestion {
            attempt_id,
            ask_id,
            choice: choice.clone(),
        };
        let decision = session.decide(state, &mut k, &payload).map_err(http_error)?;
        k.answer_question(decision, payload, ts).map_err(http_error)?;

        let resumed = k
            .attempts
            .get(&attempt_id)
            .is_some_and(|a| a.state == AttemptState::Executing);
        let prompt_text = format_answer_prompt(pending_opt.as_ref(), &choice);
        (resumed, prompt_text)
    };

    append_attempt_log(
        state,
        attempt_id.0,
        format!(
            "[user] Answered question #{}: {}",
            ask_id.0,
            redact_attachment_excerpts_for_meta(&prompt_text)
        ),
    )
    .await;

    if resumed {
        launch_answered_question_turn(state.clone(), attempt_id, prompt_text).await?;
    }

    Ok(Json(serde_json::json!({
        "ok": true,
        "attempt_id": attempt_id.0,
        "ask_id": ask_id.0,
        "resumed": resumed,
    })))
}

fn format_answer_prompt(
    pending: Option<&crate::orchestrator::PendingQuestion>,
    choice: &AnswerChoice,
) -> String {
    match choice {
        AnswerChoice::Option(opt_id) => {
            let label = pending
                .and_then(|q| q.options.iter().find(|o| o.id == *opt_id))
                .map(|o| o.label.as_str())
                .unwrap_or(opt_id.0.as_str());
            let q = pending
                .map(|q| q.question.as_str())
                .unwrap_or("Clarification question");
            format!(
                "The user answered your clarification question.\nQuestion: {q}\nSelected option: {label} ({})\nContinue with this choice.",
                opt_id.0
            )
        }
        AnswerChoice::FreeText(text) => {
            let q = pending
                .map(|q| q.question.as_str())
                .unwrap_or("Clarification question");
            format!(
                "The user answered your clarification question.\nQuestion: {q}\nAnswer: {}\nContinue with this answer.",
                text.trim()
            )
        }
    }
}

async fn launch_answered_question_turn(
    state: AppState,
    attempt_id: AttemptId,
    prompt_text: String,
) -> Result<(), HttpError> {
    let launch = interruption::load_launch_note(&state, attempt_id)
        .await
        .ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                format!(
                    "the launch settings of attempt {} are not known",
                    attempt_id.0
                ),
            )
        })?;
    let mut meta = launch.meta;
    let auth_repo = state.kernel.lock().await.authoritative_repo.clone();
    let requested_tier =
        parse_sandbox_tier(&meta.sandbox_tier).unwrap_or(SandboxTier::NativeLightweight);
    let trust = {
        let k = state.kernel.lock().await;
        k.execution_trust(attempt_id).map_err(http_error)?
    };
    let sandbox = select_admitted_sandbox(requested_tier, trust)?;
    let (tier, iso) = (sandbox.tier(), sandbox.capabilities());

    let mut op_guard = reserve_attempt_op(&state, attempt_id, AttemptOpState::Starting)?;
    let (turn_num, ws_path, state_dir, resume_session, diff) = {
        let k = state.kernel.lock().await;
        let a = k.attempts.get(&attempt_id).ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                format!("attempt {} not found", attempt_id.0),
            )
        })?;
        let ws_id = a.workspace_id.ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                format!("attempt {} has no workspace", attempt_id.0),
            )
        })?;
        let ws_path = k
            .workspaces
            .path(ws_id)
            .ok_or_else(|| {
                (
                    StatusCode::CONFLICT,
                    format!("workspace {} path unavailable", ws_id.0),
                )
            })?
            .to_path_buf();
        let resume_session = a
            .session_ref
            .clone()
            .filter(|s| session_matches_driver(s, &meta.driver));
        (
            a.turns_used.saturating_add(1),
            ws_path,
            k.state_dir().to_path_buf(),
            resume_session,
            a.last_diff_summary.clone(),
        )
    };
    meta.sandbox_tier = sandbox_tier_label(tier).to_string();
    meta.workspace_path = Some(ws_path.to_string_lossy().to_string());
    meta.updated_at_ms = now_ms();
    state
        .attempt_meta
        .write()
        .await
        .insert(attempt_id.0, meta.clone());
    op_guard.disarm();

    spawn_attempt_driver_task(
        state,
        DriverTurnLaunch {
            attempt_id,
            turn_num,
            ws_path,
            state_dir,
            auth_repo,
            title: meta.title,
            original_prompt: meta.prompt,
            prompt: prompt_text,
            last_diff_summary: diff,
            driver_kind: meta.driver,
            bot_id: meta.bot_id,
            resume: resume_session,
            sandbox_tier: tier,
            sandbox_iso: iso,
            sandbox: Some(sandbox),
            pre_started_turn: None,
        },
    )
    .await;
    Ok(())
}

/// Returns `QuestionCardData` for the attempt's open clarification question (404 when none).
pub(super) async fn get_question(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(attempt_id): Path<u64>,
) -> Result<Json<serde_json::Value>, HttpError> {
    verify_arbiter_request(&headers, &state).map_err(|(code, msg)| (code, msg.to_string()))?;
    check_optional_repo_binding_headers(&headers, &state).await?;
    let aid = AttemptId(attempt_id);
    let (question, execution_trust) = {
        let k = state.kernel.lock().await;
        let q = k
            .pending_question(aid)
            .cloned()
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    format!("attempt {attempt_id} has no open question"),
                )
            })?;
        let own = k.execution_trust(aid).unwrap_or(TrustLevel::UntrustedExternal);
        let work_trust = k
            .attempts
            .get(&aid)
            .and_then(|a| k.work_items.get(&a.work_item_id))
            .map(|w| w.trust)
            .unwrap_or(TrustLevel::UntrustedExternal);
        (q, TrustLevel::min_trust(own, work_trust))
    };
    let bot_id = state
        .attempt_meta
        .read()
        .await
        .get(&attempt_id)
        .and_then(|m| m.bot_id.clone());
    let tainted = execution_trust == TrustLevel::UntrustedExternal;
    // B38: Never surface a model-recommended option when the attempt is tainted.
    let recommended = if tainted {
        None
    } else {
        question.recommended.as_ref().map(|r| r.0.as_str())
    };
    let options: Vec<serde_json::Value> = question
        .options
        .iter()
        .map(|o| {
            serde_json::json!({
                "id": o.id.0,
                "label": o.label,
                "effect": o.effect,
                "future_tradeoff": o.future_tradeoff,
            })
        })
        .collect();
    Ok(Json(serde_json::json!({
        "attempt_id": question.attempt_id.0,
        "ask_id": question.ask_id.0,
        "question": question.question,
        "options": options,
        "recommended": recommended,
        "execution_trust": trust_wire_label(execution_trust),
        "tainted": tainted,
        "bot_id": bot_id,
        "answered": false,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AskHumanOptionArg {
    id: String,
    label: String,
    #[serde(default)]
    effect: Option<String>,
    #[serde(default)]
    future_tradeoff: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AskHumanToolArgs {
    question: String,
    #[serde(default)]
    options: Vec<AskHumanOptionArg>,
    #[serde(default)]
    recommended: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CompleteTurnToolArgs {
    kind: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContinueTurnToolArgs {}

/// Records a model-declared turn outcome (`ask_human`, `complete_turn`, `continue_turn`) for
/// settlement when the turn ends. The attempt and turn come from the host bridge session.
pub(super) async fn bridge_declare(
    bridge: &ServerKernelToolBridge,
    name: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let raw = match name {
        "ask_human" => {
            let parsed: AskHumanToolArgs = parse_tool_args(args)?;
            let options: Vec<serde_json::Value> = parsed
                .options
                .into_iter()
                .map(|o| {
                    let mut m = serde_json::Map::new();
                    m.insert("id".to_string(), serde_json::Value::String(o.id));
                    m.insert("label".to_string(), serde_json::Value::String(o.label));
                    if let Some(effect) = o.effect {
                        m.insert("effect".to_string(), serde_json::Value::String(effect));
                    }
                    if let Some(tradeoff) = o.future_tradeoff {
                        m.insert(
                            "future_tradeoff".to_string(),
                            serde_json::Value::String(tradeoff),
                        );
                    }
                    serde_json::Value::Object(m)
                })
                .collect();
            let mut body = serde_json::Map::new();
            body.insert(
                "question".to_string(),
                serde_json::Value::String(parsed.question),
            );
            body.insert("options".to_string(), serde_json::Value::Array(options));
            if let Some(rec) = parsed.recommended {
                body.insert("recommended".to_string(), serde_json::Value::String(rec));
            }
            serde_json::json!({ "AskHuman": serde_json::Value::Object(body) })
        }
        "complete_turn" => {
            let parsed: CompleteTurnToolArgs = parse_tool_args(args)?;
            let kind = match parsed.kind.as_str() {
                "non_code" => CompleteKind::NonCode,
                "code_candidate" => CompleteKind::CodeCandidate,
                other => {
                    return Err(format!(
                        "invalid complete_turn kind '{other}'; expected 'non_code' or 'code_candidate'"
                    ));
                }
            };
            serde_json::to_value(TurnOutcome::Complete { kind })
                .map_err(|e| format!("failed to encode turn outcome: {e}"))?
        }
        "continue_turn" => {
            let _parsed: ContinueTurnToolArgs = parse_tool_args(args)?;
            serde_json::json!("Continue")
        }
        other => return Err(format!("unknown outcome tool '{other}'")),
    };

    // Validate strictly now so malformed declarations fail fast while the model can still fix them.
    let _validated = decode_turn_outcome(raw.clone())?;
    let key = (bridge.parent_attempt_id, bridge.turn_id);
    if let Ok(mut map) = bridge.state.declared_outcomes.lock() {
        map.insert(key, raw);
    }
    Ok(serde_json::json!({
        "status": "declared",
        "tool": name,
        "attempt_id": bridge.parent_attempt_id.0,
        "turn_id": bridge.turn_id.0,
    }))
}

pub(super) fn take_declared_outcome(
    state: &AppState,
    attempt_id: AttemptId,
    turn_id: TurnId,
) -> Option<serde_json::Value> {
    state
        .declared_outcomes
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&(attempt_id, turn_id)))
}

// Keep unused imports silent if feature flags vary.
#[allow(dead_code)]
fn _unused_types(_: (AskId, OptionId)) {}

#[cfg(test)]
mod tests {
    use super::super::tests::{
        call_tool, post_arbiter, read_json, register_bridge, seed_work_item, test_state, tool_ok,
        TEST_PORT,
    };
    use super::*;
    use tower::ServiceExt;

    async fn get_question_http(
        state: &AppState,
        aid: AttemptId,
    ) -> (StatusCode, serde_json::Value) {
        let (instance, mount_gen) = {
            let k = state.kernel.lock().await;
            let (instance, mount_gen) = k.repo_binding();
            (instance.as_str().to_string(), mount_gen.to_string())
        };
        let req = Request::builder()
            .uri(format!("/api/v1/arbiter/attempts/{}/question", aid.0))
            .header(header::HOST, format!("127.0.0.1:{TEST_PORT}"))
            .header("x-ade-arbiter-token", state.session_token.as_str())
            .header("x-tomo-repo-instance", instance)
            .header("x-tomo-mount-gen", mount_gen)
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = build_router(state.clone()).oneshot(req).await.unwrap();
        read_json(resp).await
    }

    #[tokio::test]
    async fn question_endpoint_404_and_hides_recommended_when_tainted() {
        let tmp = tempfile::tempdir().unwrap();
        let state = test_state(&tmp);
        let (_, ids) = seed_work_item(&state, 1).await;
        let aid = ids[0];
        let _ws_path = state.kernel.lock().await.start_attempt(aid, 102).unwrap().1;

        // 404 when no open question.
        assert_eq!(get_question_http(&state, aid).await.0, StatusCode::NOT_FOUND);

        // Declare via bridge tool and reject bad recommended.
        let (tok, _guard) = register_bridge(&state, aid, None).await;
        assert!(
            call_tool(
                &state,
                &tok,
                "ask_human",
                serde_json::json!({
                    "question": "Pick one",
                    "options": [{ "id": "a", "label": "Alpha" }],
                    "recommended": "missing"
                })
            )
            .await
            .0
        );
        let declared = tool_ok(
            &state,
            &tok,
            "ask_human",
            serde_json::json!({
                "question": "Pick one",
                "options": [
                    { "id": "a", "label": "Alpha", "effect": "now a", "future_tradeoff": "later a" },
                    { "id": "b", "label": "Beta", "effect": "now b", "future_tradeoff": "later b" }
                ],
                "recommended": "a"
            }),
        )
        .await;
        assert_eq!(declared["status"], "declared");
        let raw = take_declared_outcome(&state, aid, TurnId(1)).unwrap();

        {
            let mut k = state.kernel.lock().await;
            k.resolve_turn_outcome(aid, TurnId(1), Some(raw), now_ms())
                .unwrap();
        }
        let (status, q) = get_question_http(&state, aid).await;
        assert_eq!(status, StatusCode::OK, "{q}");
        assert_eq!(q["recommended"], "a");
        assert_eq!(q["tainted"], false);
        assert_eq!(q["options"][0]["effect"], "now a");
        assert_eq!(q["options"][0]["future_tradeoff"], "later a");

        // Taint attempt -> recommended MUST become null.
        {
            let mut k = state.kernel.lock().await;
            k.fold_execution_trust(aid, TrustLevel::UntrustedExternal, now_ms())
                .unwrap();
        }
        let (status, qt) = get_question_http(&state, aid).await;
        assert_eq!(status, StatusCode::OK, "{qt}");
        assert_eq!(qt["tainted"], true);
        assert!(qt["recommended"].is_null(), "{qt}");

        // AnswerQuestion closes the question card.
        let (status, ans) = post_arbiter(
            &state,
            "/api/v1/arbiter/command",
            serde_json::json!({
                "kind": "AnswerQuestion",
                "attempt_id": aid.0,
                "ask_id": qt["ask_id"],
                "choice": { "Option": "b" }
            }),
        )
        .await;
        // No launch note was saved in seed_work_item, so resume returns 409 after answering, OR
        // answer succeeds with resumed=false/409; either way question is closed.
        assert!(
            matches!(status, StatusCode::OK | StatusCode::CONFLICT),
            "{status}: {ans}"
        );
        assert_eq!(get_question_http(&state, aid).await.0, StatusCode::NOT_FOUND);
    }
}
