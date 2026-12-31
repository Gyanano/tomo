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

    let will_resume = {
        let k = state.kernel.lock().await;
        k.will_resume_on_answer(attempt_id, ask_id)
    };
    let mut prepared_launch = if will_resume {
        Some(prepare_answered_question_turn(state, attempt_id).await?)
    } else {
        None
    };

    let host_command = {
        let k = state.kernel.lock().await;
        let turns = k.attempts.get(&attempt_id).map_or(0, |a| a.turns_used);
        let found = super::team::pending_host_command(k.state_dir(), attempt_id, turns);
        super::team::clear_host_command(k.state_dir(), attempt_id);
        found
    };
    let approved = matches!(&choice, AnswerChoice::Option(o) if o.0 == super::team::APPROVE_OPTION);
    let (resumed, prompt_text, display_text) = {
        let mut k = state.kernel.lock().await;
        if will_resume {
            reject_if_shutting_down(state)?;
        }
        // Fail closed if the attempt became resumable between the preflight check and commit.
        if !will_resume && k.will_resume_on_answer(attempt_id, ask_id) {
            return Err((
                StatusCode::CONFLICT,
                "attempt state changed while answering; retry".to_string(),
            ));
        }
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
        if resumed {
            if let Some(prep) = prepared_launch.as_mut() {
                prep.op_guard.mark_side_effects_started();
                if let Some(a) = k.attempts.get(&attempt_id) {
                    // The answer has already paid for this turn.
                    prep.turn_num = a.turns_used;
                    prep.resume_session = a
                        .session_ref
                        .clone()
                        .filter(|s| session_matches_driver(s, &prep.meta.driver));
                    prep.diff = a.last_diff_summary.clone();
                }
            }
        }
        let prompt_text = format_answer_prompt(pending_opt.as_ref(), &choice);
        let display_text = format_answer_display(pending_opt.as_ref(), &choice);
        (resumed, prompt_text, display_text)
    };

    append_attempt_log(
        state,
        attempt_id.0,
        format!("[user] {}", redact_attachment_excerpts_for_meta(&display_text)),
    )
    .await;

    if resumed {
        super::handoff_gate::reset_heal_round(state, attempt_id.0).await;
        if let Some(prep) = prepared_launch {
            match host_command {
                Some(cmd) => {
                    let state = state.clone();
                    // An install can take minutes; the click must not wait for it.
                    tokio::spawn(async move {
                        let prompt = if approved {
                            let output =
                                super::team::run_host_command(&state, attempt_id, &cmd.command).await;
                            format!(
                                "The user approved your command and TOMO ran it on the computer of the user.\nCommand: {}\nResult: {output}\nContinue the task.",
                                cmd.command
                            )
                        } else {
                            format!(
                                "{prompt_text}\nTOMO did not run this command: {}\nFind another way or explain what cannot be done.",
                                cmd.command
                            )
                        };
                        launch_answered_question_turn(state, attempt_id, prompt, prep).await;
                    });
                }
                None => {
                    launch_answered_question_turn(state.clone(), attempt_id, prompt_text, prep)
                        .await;
                }
            }
        }
    }

    Ok(Json(serde_json::json!({
        "ok": true,
        "attempt_id": attempt_id.0,
        "ask_id": ask_id.0,
        "resumed": resumed,
    })))
}

fn format_answer_display(
    pending: Option<&crate::orchestrator::PendingQuestion>,
    choice: &AnswerChoice,
) -> String {
    match choice {
        AnswerChoice::Option(opt_id) => pending
            .and_then(|q| q.options.iter().find(|o| o.id == *opt_id))
            .map(|o| o.label.clone())
            .unwrap_or_else(|| opt_id.0.clone()),
        AnswerChoice::FreeText(text) => text.trim().to_string(),
    }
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

struct PreparedAnswerLaunch {
    op_guard: OpReserveGuard,
    meta: AttemptRuntimeMeta,
    sandbox: Box<dyn SandboxProvider>,
    auth_repo: PathBuf,
    state_dir: PathBuf,
    ws_path: PathBuf,
    turn_num: u32,
    resume_session: Option<SessionRef>,
    diff: Option<String>,
}

async fn prepare_answered_question_turn(
    state: &AppState,
    attempt_id: AttemptId,
) -> Result<PreparedAnswerLaunch, HttpError> {
    let launch = interruption::load_launch_note(state, attempt_id)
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
    let meta = launch.meta;
    let op_guard = reserve_attempt_op(state, attempt_id, AttemptOpState::Starting)?;
    if state.active_reviews.lock().await.contains(&attempt_id.0) {
        return Err((
            StatusCode::CONFLICT,
            "cannot resume while cross-review is running for this attempt".to_string(),
        ));
    }

    let requested_tier =
        parse_sandbox_tier(&meta.sandbox_tier).unwrap_or(SandboxTier::NativeLightweight);
    let (auth_repo, trust, turn_num, ws_path, state_dir, resume_session, diff) = {
        let k = state.kernel.lock().await;
        reject_if_shutting_down(state)?;
        let a = k.attempts.get(&attempt_id).ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                format!("attempt {} not found", attempt_id.0),
            )
        })?;
        let own = k.execution_trust(attempt_id).map_err(http_error)?;
        let work_trust = k
            .work_items
            .get(&a.work_item_id)
            .map(|w| w.trust)
            .unwrap_or(TrustLevel::UntrustedExternal);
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
            k.authoritative_repo.clone(),
            TrustLevel::min_trust(own, work_trust),
            a.turns_used.saturating_add(1),
            ws_path,
            k.state_dir().to_path_buf(),
            resume_session,
            a.last_diff_summary.clone(),
        )
    };
    let sandbox = select_admitted_sandbox(requested_tier, trust)?;

    Ok(PreparedAnswerLaunch {
        op_guard,
        meta,
        sandbox,
        auth_repo,
        state_dir,
        ws_path,
        turn_num,
        resume_session,
        diff,
    })
}

async fn launch_answered_question_turn(
    state: AppState,
    attempt_id: AttemptId,
    prompt_text: String,
    mut prep: PreparedAnswerLaunch,
) {
    let (tier, iso) = (prep.sandbox.tier(), prep.sandbox.capabilities());
    prep.meta.sandbox_tier = sandbox_tier_label(tier).to_string();
    prep.meta.workspace_path = Some(prep.ws_path.to_string_lossy().to_string());
    prep.meta.updated_at_ms = now_ms();
    state
        .attempt_meta
        .write()
        .await
        .insert(attempt_id.0, prep.meta.clone());
    prep.op_guard.disarm();

    spawn_attempt_driver_task(
        state,
        DriverTurnLaunch {
            attempt_id,
            turn_num: prep.turn_num,
            ws_path: prep.ws_path,
            state_dir: prep.state_dir,
            auth_repo: prep.auth_repo,
            title: prep.meta.title,
            original_prompt: prep.meta.prompt,
            prompt: prompt_text,
            last_diff_summary: prep.diff,
            driver_kind: prep.meta.driver,
            bot_id: prep.meta.bot_id,
            resume: prep.resume_session,
            sandbox_tier: tier,
            sandbox_iso: iso,
            sandbox: Some(prep.sandbox),
            pre_started_turn: None,
        },
    )
    .await;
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
    let (question, execution_trust, host_command) = {
        let k = state.kernel.lock().await;
        let q = k
            .pending_question(aid)
            .filter(|q| k.is_clarification_open(aid, q.ask_id))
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
        let turns = k.attempts.get(&aid).map_or(0, |a| a.turns_used);
        let host_command = super::team::pending_host_command(k.state_dir(), aid, turns);
        (q, TrustLevel::min_trust(own, work_trust), host_command)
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
        "host_command": host_command.map(|c| c.command),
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
        "next": "Recorded. Your turn ends here: call no more tools and write nothing else.",
    }))
}

/// A clean exit is a result: the Bot only has to declare a question or that more work remains.
/// Whether files changed is decided later from the workspace, not from what the Bot declared.
pub(super) fn or_complete(declared: Option<serde_json::Value>) -> Option<serde_json::Value> {
    let keep = declared.as_ref().is_some_and(|v| {
        matches!(
            serde_json::from_value(v.clone()),
            Ok(TurnOutcome::AskHuman { .. } | TurnOutcome::Continue | TurnOutcome::Yield { .. })
        )
    });
    if keep {
        return declared;
    }
    serde_json::to_value(TurnOutcome::Complete {
        kind: CompleteKind::CodeCandidate,
    })
    .ok()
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
    use ade_proto::{AttentionKey, AttentionKind, AttentionScope, TargetRef};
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

        let turns_before = {
            let mut k = state.kernel.lock().await;
            k.resolve_turn_outcome(aid, TurnId(1), Some(raw), now_ms())
                .unwrap();
            k.attempts[&aid].turns_used
        };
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

        // No launch note was saved in seed_work_item, so F-02 rejects BEFORE mutating kernel state.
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
        assert_eq!(status, StatusCode::CONFLICT, "{ans}");
        assert_eq!(get_question_http(&state, aid).await.0, StatusCode::OK);
        {
            let k = state.kernel.lock().await;
            assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
            assert_eq!(k.attempts[&aid].turns_used, turns_before);
        }
    }

    #[tokio::test]
    async fn answer_question_rejects_active_attempt_op_and_hides_closed_attention() {
        let tmp = tempfile::tempdir().unwrap();
        let state = test_state(&tmp);
        let (_, ids) = seed_work_item(&state, 1).await;
        let aid = ids[0];
        let (wid, turns_before) = {
            let mut k = state.kernel.lock().await;
            let _ws_path = k.start_attempt(aid, 102).unwrap().1;
            let wid = k.attempts[&aid].work_item_id;
            k.resolve_turn_outcome(
                aid,
                TurnId(1),
                Some(serde_json::json!({
                    "AskHuman": {
                        "question": "Continue?",
                        "options": [{ "id": "yes", "label": "Yes" }]
                    }
                })),
                now_ms(),
            )
            .unwrap();
            let meta = AttemptRuntimeMeta {
                attempt_id: aid.0,
                work_item_id: wid.0,
                title: "outcome op test".into(),
                prompt: "do thing".into(),
                driver: "claude".into(),
                sandbox_tier: "native_lightweight".into(),
                workspace_id: k.attempts[&aid].workspace_id.map(|w| w.0),
                workspace_path: None,
                session_id: None,
                turns_used: k.attempts[&aid].turns_used,
                started_at_ms: 100,
                elapsed_ms: 0,
                verify_program: None,
                verify_args: vec![],
                bot_id: None,
                bot_name: None,
                bot_role: None,
                bot_avatar: None,
                reviewer_bot_id: None,
                updated_at_ms: 100,
                state_revision: None,
                parent_attempt_id: None,
            };
            interruption::note_launch(&mut k, aid, &interruption::LaunchNote { meta });
            (wid, k.attempts[&aid].turns_used)
        };
        let (status, q) = get_question_http(&state, aid).await;
        assert_eq!(status, StatusCode::OK, "{q}");
        let ask_id = q["ask_id"].as_u64().unwrap();

        // Active manual review op must reject AnswerQuestion with 409 without mutating kernel.
        state
            .attempt_ops
            .lock()
            .unwrap()
            .insert(aid, AttemptOpState::Reviewing);
        let (status, ans) = post_arbiter(
            &state,
            "/api/v1/arbiter/command",
            serde_json::json!({
                "kind": "AnswerQuestion",
                "attempt_id": aid.0,
                "ask_id": ask_id,
                "choice": { "Option": "yes" }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{ans}");
        {
            let k = state.kernel.lock().await;
            assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
            assert_eq!(k.attempts[&aid].turns_used, turns_before);
            assert!(k.pending_question(aid).is_some());
        }
        assert_eq!(get_question_http(&state, aid).await.0, StatusCode::OK);

        // Quarantined op must also reject AnswerQuestion with 409 without mutating kernel.
        state
            .attempt_ops
            .lock()
            .unwrap()
            .insert(aid, AttemptOpState::UnknownQuarantined);
        let (status, ans) = post_arbiter(
            &state,
            "/api/v1/arbiter/command",
            serde_json::json!({
                "kind": "AnswerQuestion",
                "attempt_id": aid.0,
                "ask_id": ask_id,
                "choice": { "Option": "yes" }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{ans}");
        assert_eq!(get_question_http(&state, aid).await.0, StatusCode::OK);

        // F-16: If the clarification attention is no longer Open, GET /question returns 404.
        {
            let mut k = state.kernel.lock().await;
            let key = AttentionKey::new(
                AttentionScope::Attempt(aid),
                AttentionKind::Clarification,
                ask_id.to_string(),
            );
            let seq = k.event_log().last().unwrap().seq_id + 1;
            let rev = k.attempts[&aid].state_revision;
            let mount_gen = k.mount_generation;
            let repo_id = k.repo_id;
            k.wal
                .append_event(&EventEnvelope {
                    schema_version: EventEnvelope::CURRENT_SCHEMA_VERSION,
                    event_id: 999_100,
                    seq_id: seq,
                    command_id: None,
                    causation_id: None,
                    transaction_id: seq,
                    span_id: ade_proto::SpanId(1),
                    parent_span_id: None,
                    correlation_id: None,
                    principal: Principal::Kernel,
                    auth_method: None,
                    origin_mount_generation: Some(mount_gen),
                    repo_id,
                    target_ref: Some(TargetRef("refs/heads/main".into())),
                    work_item_id: Some(wid),
                    attempt_id: Some(aid),
                    state_revision_from: rev,
                    state_revision_to: rev,
                    timestamp_ms: now_ms(),
                    payload: KernelDomainEvent::AttentionResolved {
                        key,
                        resolution: "closed".to_string(),
                    },
                })
                .unwrap();
            // Reopen kernel so the resolved attention event is folded into the attention index.
            let reopened = Kernel::new(
                k.repo_id,
                k.authoritative_repo.clone(),
                k.state_dir(),
                ade_workspace::CloneStrategy::CowLocalNoHardlinks,
                2,
            )
            .unwrap();
            *k = reopened;
        }
        assert_eq!(get_question_http(&state, aid).await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn answer_question_budget_exhausted_keeps_undelivered_answer_and_notice() {
        let tmp = tempfile::tempdir().unwrap();
        let state = test_state(&tmp);
        let (_, ids) = seed_work_item(&state, 1).await;
        let aid = ids[0];
        let ask_id = {
            let mut k = state.kernel.lock().await;
            k.start_attempt(aid, 102).unwrap();
            // Enable auto_continue so admit_continue_turn can spend the remaining budget.
            let amend = arbiter::AmendPolicy {
                expected_revision: k.policy().revision(),
                cap_after_bits: k.policy().host_cap().0,
                summary: "enable auto_continue for budget test".into(),
                protected_paths: None,
                protected_branches: None,
                auto_continue: Some(true),
                auto_complete_noncode: None,
                auto_merge: None,
            };
            let user = ade_proto::UserId("alice".into());
            let nonce = k.issue_presence_challenge(&amend, &user, 103).unwrap();
            let ev = k
                .verify_presence(
                    &amend,
                    &user,
                    ade_policy::PresenceAttestation {
                        provider: ade_policy::PresenceProvider::LocalOs,
                        nonce,
                        cached: false,
                    },
                    104,
                )
                .unwrap();
            let command_id = k.allocate_command_id();
            let chan_ev = arbiter::verify_arbiter_channel(
                arbiter::ArbiterChannelRequest {
                    presented_session_token: "test-session",
                    expected_session_token: "test-session",
                    presented_repo_instance: k.repo_instance_id.as_str(),
                    presented_mount_generation: k.mount_generation,
                    live_repo_instance: k.repo_instance_id.as_str(),
                    live_mount_generation: k.mount_generation,
                    user,
                    command_id,
                },
                &amend,
            )
            .unwrap();
            let dec = arbiter::AuthenticatedHumanDecision::from_evidence(chan_ev)
                .with_presence(ev)
                .ok()
                .unwrap()
                .into_decision();
            k.amend_policy(dec, amend, 105).unwrap();
            // Exhaust turn budget before answering without triggering refuse_turn beforehand.
            k.attempts.get_mut(&aid).unwrap().max_turns = 5;
            let wid = k.attempts[&aid].work_item_id;
            let turns_to_spend = u64::from(
                k.attempts[&aid]
                    .max_turns
                    .saturating_sub(k.attempts[&aid].turns_used),
            )
            .min(k.root_budget(wid).turns);
            for i in 0..turns_to_spend {
                let _ = k.admit_continue_turn(aid, 110 + i).unwrap();
            }
            k.resolve_turn_outcome(
                aid,
                TurnId(1),
                Some(serde_json::json!({ "AskHuman": { "question": "Proceed?" } })),
                200,
            )
            .unwrap();
            let ask_id = k.pending_question(aid).unwrap().ask_id;
            assert!(!k.will_resume_on_answer(aid, ask_id));
            ask_id
        };
        let (status, ans) = post_arbiter(
            &state,
            "/api/v1/arbiter/command",
            serde_json::json!({
                "kind": "AnswerQuestion",
                "attempt_id": aid.0,
                "ask_id": ask_id.0,
                "choice": { "FreeText": "keep going after top-up" }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{ans}");
        assert_eq!(ans["resumed"], false);
        let tx_id = {
            let k = state.kernel.lock().await;
            assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
            assert_eq!(
                k.pending_undelivered_answers(aid),
                &[(ask_id, AnswerChoice::FreeText("keep going after top-up".into()))]
            );
            let answered_tx = k
                .event_log()
                .iter()
                .rev()
                .find(|e| matches!(e.payload, KernelDomainEvent::HumanAnswered { .. }))
                .unwrap()
                .transaction_id;
            let has_budget_card = k.event_log().iter().any(|e| {
                e.transaction_id == answered_tx
                    && matches!(
                        &e.payload,
                        KernelDomainEvent::AttentionRaised { attention }
                            if attention.key.kind == AttentionKind::BudgetExhausted
                    )
            });
            assert!(has_budget_card, "expected BudgetExhausted attention in same tx");
            answered_tx
        };
        assert_eq!(get_question_http(&state, aid).await.0, StatusCode::NOT_FOUND);
        let _ = (ask_id, tx_id);
    }
}
