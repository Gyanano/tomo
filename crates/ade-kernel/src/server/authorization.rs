//! HTTP side of approval cards, standing rules and the presence challenge (`docs/ade-spec.md`
//! v2.2 §3 Domain 5 B26~B33, §6.3 B54).
//!
//! No request can state that a human is present. If the kernel says that a command needs presence,
//! this module opens a challenge, asks the operating system, and hands the answer back to the
//! kernel, all within the one request.

use ade_policy::PRESENCE_TTL_MS;
use ade_proto::{ActionPredicate, ApprovalTier, RuleBots};

use super::*;
use crate::presence::PresenceFailure;

const ONE_SHOT_LIFETIME_MS: u64 = 15 * 60 * 1000;
const MAX_RULE_CANDIDATES: usize = 20;
const MAX_PROMPT_CHARS: usize = 200;

type HttpError = (StatusCode, String);

fn http_error(e: KernelError) -> HttpError {
    use ade_policy::PolicyError;
    let status = match &e {
        KernelError::Policy(PolicyError::PresenceRequired | PolicyError::PresenceRejected(_))
        | KernelError::PresenceUnavailable
        | KernelError::PresenceDenied => StatusCode::FORBIDDEN,
        KernelError::TierNotOffered(_) | KernelError::StaleCard => StatusCode::CONFLICT,
        _ => StatusCode::BAD_REQUEST,
    };
    (status, e.to_string())
}

fn parse_digest(field: &str, text: &str) -> Result<[u8; 32], HttpError> {
    let mut out = [0u8; 32];
    hex::decode_to_slice(text, &mut out)
        .map_err(|_| (StatusCode::BAD_REQUEST, format!("{field} must be 64 hex characters")))?;
    Ok(out)
}

/// Text for the system prompt, written by the kernel from the stored action.
fn prompt(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_PROMPT_CHARS)
        .collect();
    clean.trim().to_string()
}

fn describe(p: &ActionPredicate, bots: &RuleBots) -> String {
    let what = if p.argv_prefix.is_empty() {
        p.target_pattern.clone().unwrap_or_else(|| p.path_scope.join(", "))
    } else {
        p.argv_prefix.join(" ")
    };
    match bots {
        RuleBots::One(bot) => format!("always allow Bot {} to do: {what}", bot.0),
        RuleBots::AllBots => format!("always allow all Bots to do: {what}"),
    }
}

/// Authorizes `payload` and commits it. `presence` says what the system prompt shows, or `None` if
/// the command needs no presence. The commit computes that need again and refuses if it changed.
async fn authorize<C: ArbiterCommand, R>(
    state: &AppState,
    session: &ArbiterSession,
    payload: C,
    presence: impl FnOnce(&Kernel, &C, u64) -> Result<Option<String>, KernelError>,
    commit: impl FnOnce(
        &mut Kernel,
        AuthenticatedHumanDecision<C>,
        C,
        u64,
    ) -> Result<R, KernelError>,
) -> Result<R, HttpError> {
    let user = UserId(state.human_principal.clone());
    // One prompt at a time per repository, so that the human knows which one they are answering.
    let mut _prompt_slot = None;
    let (nonce, reason) = {
        let mut k = state.kernel.lock().await;
        let ts = now_ms();
        let Some(reason) = presence(&k, &payload, ts).map_err(http_error)? else {
            let decision = session.decide(state, &mut k, &payload).map_err(http_error)?;
            return commit(&mut k, decision, payload, ts).map_err(http_error);
        };
        let slot = state.presence_prompt.clone().try_lock_owned().map_err(|_| {
            let text = "another system confirmation is still open".to_string();
            (StatusCode::CONFLICT, text)
        })?;
        _prompt_slot = Some(slot);
        let nonce = k.issue_presence_challenge(&payload, &user, ts).map_err(http_error)?;
        (nonce, prompt(&reason))
    };

    // The kernel stays usable while the human answers.
    let verifier = state.presence.clone();
    let timeout = Duration::from_millis(PRESENCE_TTL_MS);
    let answer =
        tokio::task::spawn_blocking(move || verifier.confirm(nonce, &reason, timeout)).await;
    let attestation = match answer {
        Ok(Ok(attestation)) => attestation,
        Ok(Err(PresenceFailure::Unavailable)) => {
            return Err(http_error(KernelError::PresenceUnavailable))
        }
        Ok(Err(PresenceFailure::Denied)) | Err(_) => {
            return Err(http_error(KernelError::PresenceDenied))
        }
    };

    let mut k = state.kernel.lock().await;
    let ts = now_ms();
    let result = k
        .verify_presence(&payload, &user, attestation, ts)
        .and_then(|evidence| {
            let decision = session.decide(state, &mut k, &payload)?;
            Ok(decision.with_presence(evidence)?.into_decision())
        })
        .and_then(|decision| commit(&mut k, decision, payload, ts));
    result.map_err(http_error)
}

pub(super) fn handles(cmd: &KernelCommand) -> bool {
    matches!(
        cmd,
        KernelCommand::Approve { .. }
            | KernelCommand::AmendPolicy { .. }
            | KernelCommand::CreateStandingRule { .. }
            | KernelCommand::RevokeStandingRule { .. }
            | KernelCommand::ConfirmRuleProposal { .. }
            | KernelCommand::RejectRuleProposal { .. }
    )
}

/// Runs one of the commands named by [`handles`].
pub(super) async fn run(
    state: &AppState,
    session: &ArbiterSession,
    cmd: KernelCommand,
) -> Result<Json<serde_json::Value>, HttpError> {
    let out = match cmd {
        KernelCommand::Approve {
            attempt_id,
            request_id,
            manifest_digest,
            scope_digest,
            tier,
            max_uses,
        } => {
            let manifest_digest = parse_digest("manifest_digest", &manifest_digest)?;
            let scope_digest = parse_digest("scope_digest", &scope_digest)?;
            if max_uses.is_some() && tier != ApprovalTier::Session {
                let text = "max_uses only applies to a Session approval".to_string();
                return Err((StatusCode::BAD_REQUEST, text));
            }
            match tier {
                ApprovalTier::Once => {
                    let mut k = state.kernel.lock().await;
                    let ts = now_ms();
                    let payload = arbiter::ApproveOneShot {
                        attempt_id,
                        request_id,
                        expires_at_ms: ts.saturating_add(ONE_SHOT_LIFETIME_MS),
                    };
                    let effect = k
                        .check_card(attempt_id, request_id, manifest_digest, scope_digest, tier, ts)
                        .and_then(|_| session.decide(state, &mut k, &payload))
                        .and_then(|d| {
                            k.approve_one_shot(d, attempt_id, request_id, payload.expires_at_ms, ts)
                        })
                        .map_err(http_error)?;
                    serde_json::json!({ "ok": true, "effect_id": effect })
                }
                ApprovalTier::Session => {
                    let payload = arbiter::ApproveSession {
                        attempt_id,
                        request_id,
                        manifest_digest,
                        scope_digest,
                        max_uses,
                    };
                    let (grant, effect) =
                        authorize(state, session, payload, |_, _, _| Ok(None), |k, d, p, ts| {
                            k.approve_session(d, p, ts)
                        })
                        .await?;
                    serde_json::json!({ "ok": true, "effect_id": effect, "grant_id": grant })
                }
                ApprovalTier::Always => {
                    let payload = arbiter::ApproveAndAmend {
                        attempt_id,
                        request_id,
                        manifest_digest,
                        scope_digest,
                    };
                    let presence = |k: &Kernel, p: &arbiter::ApproveAndAmend, ts| {
                        let (md, sd) = (p.manifest_digest, p.scope_digest);
                        let card =
                            k.check_card(p.attempt_id, p.request_id, md, sd, tier, ts)?;
                        Ok(card
                            .predicate
                            .filter(|_| card.always_needs_presence)
                            .map(|p| describe(&p, &RuleBots::One(card.bot))))
                    };
                    let (rule, effect) = authorize(state, session, payload, presence, |k, d, p, ts| {
                        k.approve_and_amend(d, p, ts)
                    })
                    .await?;
                    serde_json::json!({ "ok": true, "effect_id": effect, "rule_id": rule })
                }
            }
        }
        KernelCommand::AmendPolicy {
            expected_revision,
            cap_after_bits,
            summary,
            protected_paths,
            protected_branches,
            auto_continue,
            auto_complete_noncode,
            auto_merge,
        } => {
            let payload = arbiter::AmendPolicy {
                expected_revision,
                cap_after_bits,
                summary,
                protected_paths,
                protected_branches,
                auto_continue,
                auto_complete_noncode,
                auto_merge,
            };
            let presence = |k: &Kernel, p: &arbiter::AmendPolicy, _| {
                let review = k.review_policy_change(p)?;
                Ok(review.presence_required.then(|| {
                    let sections = review.changed_sections;
                    let added = review.delta_cap.0;
                    format!("relax the policy: added capability bits {added:#x}, changed {sections:?}")
                }))
            };
            let (revision, review) =
                authorize(state, session, payload, presence, |k, d, p, ts| k.amend_policy(d, p, ts))
                    .await?;
            serde_json::json!({
                "ok": true,
                "policy_revision": revision,
                "delta_cap_bits": review.delta_cap.0,
                "delta_auto": {
                    "rules": review.delta_auto.rules,
                    "auto_continue": review.delta_auto.auto_continue,
                    "auto_complete_noncode": review.delta_auto.auto_complete_noncode,
                    "auto_merge": review.delta_auto.auto_merge,
                },
            })
        }
        KernelCommand::CreateStandingRule {
            expected_revision,
            predicate,
            bots,
            replaces,
        } => {
            let predicate = *predicate;
            let payload =
                arbiter::CreateStandingRule { expected_revision, predicate, bots, replaces };
            let presence = |_: &Kernel, p: &arbiter::CreateStandingRule, _| {
                Ok(Some(describe(&p.predicate, &p.bots)))
            };
            let rule = authorize(state, session, payload, presence, |k, d, p, ts| {
                k.create_standing_rule(d, p, ts)
            })
            .await?;
            serde_json::json!({ "ok": true, "rule_id": rule })
        }
        KernelCommand::RevokeStandingRule { rule_id } => {
            let payload = arbiter::RevokeStandingRule { rule_id };
            let revision =
                authorize(state, session, payload, |_, _, _| Ok(None), |k, d, p, ts| {
                    k.revoke_standing_rule(d, p.rule_id, ts)
                })
                .await?;
            serde_json::json!({ "ok": true, "policy_revision": revision })
        }
        KernelCommand::ConfirmRuleProposal {
            request_id,
            predicate_digest,
        } => {
            let predicate_digest = parse_digest("predicate_digest", &predicate_digest)?;
            let payload = arbiter::ConfirmRuleProposal { request_id, predicate_digest };
            let presence = |k: &Kernel, p: &arbiter::ConfirmRuleProposal, ts| {
                let (rule, needed) = k.preview_proposal(p.request_id, ts)?;
                Ok(needed.then(|| describe(&rule.action_predicate, &rule.scope.bots)))
            };
            let rule = authorize(state, session, payload, presence, |k, d, p, ts| {
                k.confirm_rule_proposal(d, p, ts)
            })
            .await?;
            serde_json::json!({ "ok": true, "rule_id": rule })
        }
        KernelCommand::RejectRuleProposal { request_id } => {
            let payload = arbiter::RejectRuleProposal { request_id };
            authorize(state, session, payload, |_, _, _| Ok(None), |k, d, p, ts| {
                k.reject_rule_proposal(d, p.request_id, ts)
            })
            .await?;
            serde_json::json!({ "ok": true })
        }
        _ => {
            let text = "not an authorization command".to_string();
            return Err((StatusCode::BAD_REQUEST, text));
        }
    };
    Ok(Json(out))
}

pub(super) async fn presence_available(state: &AppState) -> bool {
    let verifier = state.presence.clone();
    tokio::task::spawn_blocking(move || verifier.is_available())
        .await
        .unwrap_or(false)
}

/// Card of the request an attempt is waiting for, computed now.
pub(super) async fn get_card(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(attempt_id): Path<u64>,
) -> Result<Json<serde_json::Value>, HttpError> {
    verify_arbiter_request(&headers, &state).map_err(|(code, msg)| (code, msg.to_string()))?;
    check_optional_repo_binding_headers(&headers, &state).await?;
    let available = presence_available(&state).await;
    let k = state.kernel.lock().await;
    let attempt_id = AttemptId(attempt_id);
    let request_id = k
        .attempts
        .get(&attempt_id)
        .and_then(|a| a.pending_manifest.as_ref())
        .map(|m| m.request_id)
        .ok_or_else(|| {
            let text = format!("attempt {} has no pending request", attempt_id.0);
            (StatusCode::NOT_FOUND, text)
        })?;
    let card = k.approval_card(attempt_id, request_id, now_ms()).map_err(http_error)?;
    let m = &card.manifest;
    Ok(Json(serde_json::json!({
        "attempt_id": attempt_id,
        "request_id": request_id,
        "manifest_digest": hex::encode(card.manifest_digest),
        "scope_digest": hex::encode(card.scope_digest),
        "bot_id": card.bot,
        "bot_note": k.bot_note(request_id),
        "risk": card.risk,
        "execution_trust": card.execution_trust,
        "offered_tiers": card.offered_tiers,
        "always_needs_presence": card.always_needs_presence,
        "presence_available": available,
        "session": card.session,
        "action": {
            "action_class": m.action_class,
            "exe_path": m.exe_path,
            "argv": m.argv,
            "cwd_rel": m.cwd_rel,
            "target_resource": m.target_resource,
            "affected_paths": m.affected_paths,
        },
        "predicate": card.predicate,
    })))
}

/// Everything the rules section shows.
pub(super) async fn get_rules(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, HttpError> {
    verify_arbiter_request(&headers, &state).map_err(|(code, msg)| (code, msg.to_string()))?;
    check_optional_repo_binding_headers(&headers, &state).await?;
    let available = presence_available(&state).await;
    let k = state.kernel.lock().await;
    let ts = now_ms();
    let proposals: Vec<_> = k
        .rule_proposals()
        .map(|p| {
            // A proposal the policy no longer allows can still be rejected.
            let preview = k.preview_proposal(p.request_id, ts).ok();
            serde_json::json!({
                "request_id": p.request_id,
                "attempt_id": p.attempt_id,
                "bot_id": p.bot_id,
                "proposed_at_ms": p.proposed_at_ms,
                "predicate_digest": hex::encode(p.predicate_digest),
                "predicate": preview.as_ref().map(|(rule, _)| &rule.action_predicate),
                "needs_presence": preview.as_ref().is_none_or(|(_, needed)| *needed),
            })
        })
        .collect();
    let candidates: Vec<_> = k
        .rule_candidates(MAX_RULE_CANDIDATES, ts)
        .into_iter()
        .map(|(manifest, bot, predicate)| {
            serde_json::json!({
                "request_id": manifest.request_id,
                "bot_id": bot,
                "predicate": predicate,
            })
        })
        .collect();
    Ok(Json(serde_json::json!({
        "policy_revision": k.policy().revision(),
        "presence_available": available,
        "max_rules": ade_policy::MAX_ACTIVE_RULES,
        "max_all_bots_rules": ade_policy::MAX_ALL_BOTS_RULES,
        "rules": k.policy().active_rules().collect::<Vec<_>>(),
        "grants": k.active_grants(ts),
        "proposals": proposals,
        "candidates": candidates,
        "policy": {
            "host_cap_bits": k.policy().host_cap().0,
            "auto_continue": k.policy().auto_continue(),
            "auto_complete_noncode": k.policy().auto_complete_noncode(),
            "auto_merge": k.policy().auto_merge(),
            "protected_branches": k.policy().protected_branches(),
            "presence_available": available,
        },
    })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposeRuleToolArgs {
    request_id: u64,
}

/// `propose_rule_from_action`. The attempt comes from the bridge session, never from arguments.
pub(super) async fn bridge_propose_rule(
    bridge: &ServerKernelToolBridge,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let args: ProposeRuleToolArgs = parse_tool_args(args)?;
    let mut k = bridge.state.kernel.lock().await;
    k.propose_rule_from_action(
        bridge.parent_attempt_id,
        ade_proto::RequestId(args.request_id),
        now_ms(),
    )
    .map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "status": "waiting_for_human",
        "note": "No rule exists until the human confirms it."
    }))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{
        post_arbiter, read_json, register_bridge, seed_work_item, test_state, tool_ok, call_tool,
        TEST_PORT,
    };
    use super::*;
    use crate::presence::testing::ScriptedPresence;
    use ade_proto::{ActionClass, ActionManifest, RequestId, RuleId};
    use tower::ServiceExt;

    fn with_presence(
        tmp: &tempfile::TempDir,
        answer: Result<(), PresenceFailure>,
    ) -> (AppState, Arc<ScriptedPresence>) {
        let mut state = test_state(tmp);
        let provider = Arc::new(ScriptedPresence::new(answer));
        state.presence = provider.clone();
        (state, provider)
    }

    async fn get(state: &AppState, uri: &str) -> serde_json::Value {
        let (instance, mount_gen) = {
            let k = state.kernel.lock().await;
            let (instance, mount_gen) = k.repo_binding();
            (instance.as_str().to_string(), mount_gen.to_string())
        };
        let request = Request::builder()
            .uri(uri)
            .header(header::HOST, format!("127.0.0.1:{TEST_PORT}"))
            .header("x-ade-arbiter-token", state.session_token.as_str())
            .header("x-tomo-repo-instance", instance)
            .header("x-tomo-mount-gen", mount_gen)
            .body(axum::body::Body::empty())
            .unwrap();
        let (status, json) = read_json(build_router(state.clone()).oneshot(request).await.unwrap()).await;
        assert_eq!(status, StatusCode::OK, "{json}");
        json
    }

    async fn command(state: &AppState, body: serde_json::Value) -> (StatusCode, serde_json::Value) {
        post_arbiter(state, "/api/v1/arbiter/command", body).await
    }

    /// A running attempt outside any sandbox that asks to write `path`.
    async fn ask(state: &AppState, path: &str) -> (AttemptId, RequestId) {
        let (_, ids) = seed_work_item(state, 1).await;
        let aid = ids[0];
        state.kernel.lock().await.start_attempt(aid, 102).unwrap();
        (aid, ask_again(state, aid, path).await)
    }

    async fn ask_again(state: &AppState, aid: AttemptId, path: &str) -> RequestId {
        let mut k = state.kernel.lock().await;
        let request_id = k.next_request_id();
        let manifest = ActionManifest {
            request_id,
            attempt_id: aid,
            attempt_epoch: AttemptEpoch(1),
            lease_generation: 1,
            action_class: ActionClass::WorkspaceFileWrite,
            exe_path: "tomo".into(),
            exe_digest: [0; 32],
            argv: vec![],
            cwd_rel: ".".into(),
            env_hash: [0; 32],
            tree_oid: "live".into(),
            target_resource: path.into(),
            expected_old: None,
            policy_deps: k.action_policy_deps(aid).unwrap(),
            affected_paths: vec![path.into()],
            identity: Default::default(),
        };
        let note = Some("please".to_string());
        assert_eq!(k.request_action_with_note(aid, manifest, note, now_ms()).unwrap(), None);
        request_id
    }

    async fn card(state: &AppState, aid: AttemptId) -> serde_json::Value {
        get(state, &format!("/api/v1/arbiter/attempts/{}/approval-card", aid.0)).await
    }

    fn approve(card: &serde_json::Value, tier: &str) -> serde_json::Value {
        serde_json::json!({
            "kind": "Approve",
            "attempt_id": card["attempt_id"],
            "request_id": card["request_id"],
            "manifest_digest": card["manifest_digest"],
            "scope_digest": card["scope_digest"],
            "tier": tier,
        })
    }

    async fn amend(state: &AppState) -> serde_json::Value {
        let k = state.kernel.lock().await;
        serde_json::json!({
            "kind": "AmendPolicy",
            "expected_revision": k.policy().revision(),
            "cap_after_bits": k.policy().host_cap().0,
            "summary": "s",
        })
    }

    #[tokio::test]
    async fn self_reported_presence_fields_are_unprocessable() {
        let tmp = tempfile::tempdir().unwrap();
        let (state, provider) = with_presence(&tmp, Ok(()));
        let before = state.kernel.lock().await.policy().clone();
        for field in ["os_presence_verified", "scope_covered", "respects_host_isolation"] {
            let mut body = amend(&state).await;
            body[field] = true.into();
            let (status, text) = command(&state, body).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{field}: {text}");
        }
        assert_eq!(*state.kernel.lock().await.policy(), before);
        assert!(provider.prompts.lock().unwrap().is_empty());
        let (status, text) = command(&state, amend(&state).await).await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    #[tokio::test]
    async fn a_relaxation_asks_the_system_and_every_failure_changes_nothing() {
        use PresenceFailure::{Denied, Unavailable};
        for (answer, cached, expected) in [
            (Err(Unavailable), false, Err("PresenceUnavailable")),
            (Err(Denied), false, Err("PresenceDenied")),
            (Ok(()), true, Err("PresenceRejected")),
            (Ok(()), false, Ok(())),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let (mut state, _) = with_presence(&tmp, answer);
            let provider = Arc::new(ScriptedPresence { cached, ..ScriptedPresence::new(answer) });
            state.presence = provider.clone();
            let mut body = amend(&state).await;
            body["auto_continue"] = true.into();
            let (status, text) = command(&state, body).await;
            let on = state.kernel.lock().await.policy().auto_continue();
            assert_eq!(provider.prompts.lock().unwrap().len(), 1);
            match expected {
                Ok(()) => {
                    assert_eq!(status, StatusCode::OK, "{text}");
                    assert_eq!(text["delta_auto"]["auto_continue"], true);
                    assert!(on);
                }
                Err(why) => {
                    assert_eq!(status, StatusCode::FORBIDDEN);
                    assert!(text.to_string().contains(why), "{text}");
                    assert!(!on);
                }
            }
        }
    }

    #[tokio::test]
    async fn the_card_endpoint_and_the_three_tiers_work_end_to_end() {
        let tmp = tempfile::tempdir().unwrap();
        let (state, provider) = with_presence(&tmp, Ok(()));
        let (aid, _) = ask(&state, "src/a.rs").await;
        let shown = card(&state, aid).await;
        assert_eq!(shown["offered_tiers"], serde_json::json!(["Once", "Session", "Always"]));
        assert_eq!(shown["bot_note"], "please");
        assert_eq!(shown["always_needs_presence"], true, "Tier 0");
        assert_eq!(shown["predicate"]["path_scope"], serde_json::json!(["src/a.rs"]));

        let mut stale = approve(&shown, "Once");
        stale["scope_digest"] = "0".repeat(64).into();
        assert_eq!(command(&state, stale).await.0, StatusCode::CONFLICT);
        let mut unknown = approve(&shown, "Once");
        unknown["presence"] = true.into();
        assert_eq!(command(&state, unknown).await.0, StatusCode::UNPROCESSABLE_ENTITY);

        let (status, text) = command(&state, approve(&shown, "Once")).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert!(provider.prompts.lock().unwrap().is_empty());

        ask_again(&state, aid, "src/b.rs").await;
        let mut body = approve(&card(&state, aid).await, "Session");
        body["max_uses"] = 1.into();
        let (status, text) = command(&state, body).await;
        assert_eq!(status, StatusCode::OK, "{text}");

        ask_again(&state, aid, "src/c.rs").await;
        let body = approve(&card(&state, aid).await, "Always");
        let (status, text) = command(&state, body).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let prompts = provider.prompts.lock().unwrap().clone();
        assert_eq!(prompts.len(), 1);
        assert!(prompts[0].1.contains("src/c.rs"), "{prompts:?}");

        // The rules page lists it, offers the one-off approval as a candidate, and revokes it.
        let page = get(&state, "/api/v1/arbiter/rules").await;
        assert_eq!(page["rules"].as_array().unwrap().len(), 1);
        assert_eq!(page["policy"]["auto_continue"], false);
        assert_eq!(page["policy"]["auto_complete_noncode"], false);
        assert_eq!(page["policy"]["auto_merge"], serde_json::json!({"kind": "Off"}));
        assert_eq!(page["policy"]["presence_available"], true);
        assert!(page["policy"]["host_cap_bits"].is_number());
        assert!(page["policy"]["protected_branches"].is_array());
        assert_eq!(page["rules"][0]["auth_method"], "Presence");
        assert_eq!(page["grants"].as_array().unwrap().len(), 0, "its only use is spent");
        let candidates = page["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 2);
        let create = serde_json::json!({
            "kind": "CreateStandingRule",
            "expected_revision": page["policy_revision"],
            "predicate": candidates[0]["predicate"],
            "bots": "AllBots",
        });
        let (status, text) = command(&state, create).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(provider.prompts.lock().unwrap().len(), 2);
        let revoke = serde_json::json!({ "kind": "RevokeStandingRule", "rule_id": 1 });
        assert_eq!(command(&state, revoke).await.0, StatusCode::OK);
        assert_eq!(provider.prompts.lock().unwrap().len(), 2, "revoking tightens");
        assert!(!state.kernel.lock().await.policy().rule_active(RuleId(1)));
    }

    #[tokio::test]
    async fn without_a_provider_low_risk_decisions_work_and_rules_do_not() {
        let tmp = tempfile::tempdir().unwrap();
        let state = test_state(&tmp);
        let (aid, _) = ask(&state, "src/a.rs").await;
        let shown = card(&state, aid).await;
        assert_eq!(shown["presence_available"], false);
        let (status, text) = command(&state, approve(&shown, "Always")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(text.to_string().contains("PresenceUnavailable"), "{text}");
        assert_eq!(state.kernel.lock().await.policy().rules().count(), 0);
        assert_eq!(command(&state, approve(&shown, "Once")).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_bot_proposes_through_the_bridge_and_the_human_decides() {
        let tmp = tempfile::tempdir().unwrap();
        let (state, provider) = with_presence(&tmp, Ok(()));
        let (aid, first) = ask(&state, "src/a.rs").await;
        let shown = card(&state, aid).await;
        assert_eq!(command(&state, approve(&shown, "Once")).await.0, StatusCode::OK);
        let (token, _guard) = register_bridge(&state, aid, None).await;
        let tool = "propose_rule_from_action";
        // The Bot cannot supply any part of the rule.
        let args = serde_json::json!({ "request_id": first, "path_scope": ["**"] });
        assert!(call_tool(&state, &token, tool, args).await.0);
        tool_ok(&state, &token, tool, serde_json::json!({ "request_id": first })).await;

        let page = get(&state, "/api/v1/arbiter/rules").await;
        let proposal = &page["proposals"][0];
        assert_eq!(proposal["needs_presence"], true);
        let effects = state.kernel.lock().await.wal.load_effects().unwrap().len();
        let confirm = serde_json::json!({
            "kind": "ConfirmRuleProposal",
            "request_id": first,
            "predicate_digest": proposal["predicate_digest"],
        });
        let (status, text) = command(&state, confirm).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(provider.prompts.lock().unwrap().len(), 1);
        let k = state.kernel.lock().await;
        assert_eq!(k.wal.load_effects().unwrap().len(), effects, "nothing is repeated");
        assert_eq!(k.policy().active_rules().count(), 1);
    }
}
