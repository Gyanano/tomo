//! HTTP endpoints and lifecycle hooks for merge intent reconciliation and auto-merge
//! (`docs/ade-spec.md` v2.2 B20-B23).

use ade_policy::{
    canonical_branch, is_protected_branch, is_protected_branch_alias, matches_target_pattern,
    DepObject, PolicyError,
};
use ade_proto::{AutoMergeMode, ReviewRecord, ReviewVerdict, TargetRef};

use crate::credentials::ReviewProof;
use super::*;

type HttpError = (StatusCode, String);

const VERDICT_APPROVED: &str = "TOMO_REVIEW_VERDICT: approved";
const VERDICT_CHANGES_REQUESTED: &str = "TOMO_REVIEW_VERDICT: changes_requested";
const AUTO_MERGE_MANUAL_DEDUPE: &str = "auto-merge-manual";

fn http_error(e: KernelError) -> HttpError {
    let status = match &e {
        KernelError::NotFound(_) => StatusCode::NOT_FOUND,
        KernelError::Policy(PolicyError::PresenceRequired | PolicyError::PresenceRejected(_))
        | KernelError::Policy(_)
        | KernelError::PresenceUnavailable
        | KernelError::PresenceDenied => StatusCode::FORBIDDEN,
        KernelError::InvalidState(_) | KernelError::StaleCard => StatusCode::CONFLICT,
        _ => StatusCode::BAD_REQUEST,
    };
    (status, e.to_string())
}

pub(super) fn handles(cmd: &KernelCommand) -> bool {
    matches!(cmd, KernelCommand::ResolveMergeIntent { .. })
}

pub(super) async fn run(
    state: &AppState,
    session: &ArbiterSession,
    cmd: KernelCommand,
) -> Result<Json<serde_json::Value>, HttpError> {
    let KernelCommand::ResolveMergeIntent {
        merge_operation_id,
        mark_committed,
        resolution,
    } = cmd
    else {
        return Err((
            StatusCode::BAD_REQUEST,
            "unsupported merge_api command".to_string(),
        ));
    };

    let resolution = resolution.trim().to_string();
    if resolution.is_empty() || resolution.contains('\0') {
        return Err((
            StatusCode::BAD_REQUEST,
            "resolution must be non-empty and contain no NUL bytes".to_string(),
        ));
    }

    let terms = arbiter::ResolveMergeIntent {
        merge_operation_id,
        mark_committed,
        resolution,
    };
    let work_item_id_opt = {
        let mut k = state.kernel.lock().await;
        let wid = k
            .open_merge_intents()
            .find(|i| i.merge_operation_id == merge_operation_id)
            .map(|i| i.work_item_id);
        let decision = session.decide(state, &mut k, &terms).map_err(http_error)?;
        k.resolve_merge_intent(decision, terms, now_ms())
            .map_err(http_error)?;
        wid
    };

    if mark_committed {
        if let Some(wid) = work_item_id_opt {
            // F-22: Siblings moved to `Cancelling` holding their leases; stop their drivers
            // before releasing leases, matching the human merge path in `server.rs`.
            let sibling_ids: Vec<AttemptId> = {
                let k = state.kernel.lock().await;
                k.attempts
                    .values()
                    .filter(|a| {
                        a.work_item_id == wid
                            && a.state == ade_proto::AttemptState::Cancelling
                    })
                    .map(|a| a.id)
                    .collect()
            };
            for sib in sibling_ids {
                let sib_stopped = super::cancel_and_wait_driver_stop(state, sib).await;
                if !sib_stopped {
                    state
                        .attempt_ops
                        .lock()
                        .unwrap()
                        .insert(sib, AttemptOpState::UnknownQuarantined);
                }
                let mut k = state.kernel.lock().await;
                if let Ok(()) = k.complete_sibling_cancellation(sib, sib_stopped, now_ms()) {
                    if sib_stopped {
                        if let Some(sib_ws_id) = k.attempts.get(&sib).and_then(|a| a.workspace_id) {
                            let _ = k.safe_gc_workspace(sib_ws_id, true, now_ms());
                        }
                    }
                } else {
                    drop(k);
                    state
                        .attempt_ops
                        .lock()
                        .unwrap()
                        .insert(sib, AttemptOpState::UnknownQuarantined);
                }
            }
        }
        // F-06 residual: dispatch newly unblocked downstream DAG dependents after live resolve.
        super::dispatch_unblocked_dag_launches(state).await;
    }

    Ok(Json(serde_json::json!({
        "ok": true,
        "merge_operation_id": merge_operation_id.0,
        "mark_committed": mark_committed,
    })))
}

/// Strictly parses ONLY the final non-empty line for `TOMO_REVIEW_VERDICT: approved` or
/// `TOMO_REVIEW_VERDICT: changes_requested`. Any missing, misplaced, prefixed, suffixed, or
/// differently cased verdict returns `None` and MUST NOT mint a `ReviewProof`.
pub(super) fn parse_review_verdict(text: &str) -> Option<ReviewVerdict> {
    let last_line = text.lines().rev().find(|line| !line.trim().is_empty())?;
    match last_line.trim() {
        VERDICT_APPROVED => Some(ReviewVerdict::Approved),
        VERDICT_CHANGES_REQUESTED => Some(ReviewVerdict::ChangesRequested),
        _ => None,
    }
}

/// Verdict a teammate wrote at the end of its report. It only drives a hint for the user, so
/// Markdown around the line and text after it are accepted.
pub(super) fn find_check_verdict(report: &str) -> Option<ReviewVerdict> {
    report.lines().rev().find_map(|line| {
        parse_review_verdict(line.trim().trim_matches(|c| matches!(c, '`' | '*' | '.')))
    })
}

/// Removes an exact trailing `TOMO_REVIEW_VERDICT:` protocol line from displayed review prose.
pub(super) fn strip_review_verdict_line(text: &str) -> String {
    let trimmed = text.trim_end();
    let Some(last_line) = trimmed.lines().rev().find(|l| !l.trim().is_empty()) else {
        return String::new();
    };
    let verdict = last_line.trim();
    if verdict != VERDICT_APPROVED && verdict != VERDICT_CHANGES_REQUESTED {
        return trimmed.to_string();
    }
    match trimmed.rfind(last_line) {
        Some(idx) => trimmed[..idx].trim_end().to_string(),
        None => trimmed.to_string(),
    }
}

/// Maps a canonical driver identifier to its model family. Returns `""` for unknown/multi-vendor
/// drivers so A17 (`reviewer_family != author_family`) fails closed to manual review.
pub(super) fn model_family_for_driver(driver: &str) -> &'static str {
    match canonical_driver_id(driver.trim()) {
        "claude" | "anthropic_api" => "anthropic",
        "codex" | "openai_api" => "openai",
        "agy" | "gemini_api" => "google",
        "dsh" | "deepseek_api" => "deepseek",
        "mock" => "mock",
        _ => "",
    }
}

pub(super) fn target_eligible_for_auto_merge(
    auto_merge: &AutoMergeMode,
    protected_branches: &[String],
    target_ref: &TargetRef,
) -> bool {
    let AutoMergeMode::On { target_patterns } = auto_merge else {
        return false;
    };
    if is_protected_branch_alias(&target_ref.0, protected_branches) {
        return false;
    }
    let Some(canon) = canonical_branch(&target_ref.0) else {
        return false;
    };
    let full = format!("refs/heads/{canon}");
    if is_protected_branch(&full, protected_branches) {
        return false;
    }
    target_patterns
        .iter()
        .any(|p| matches_target_pattern(p, &full))
}

async fn surface_manual_fallback(state: &AppState, author: AttemptId, reasons: &[String]) {
    let summary = format!(
        "Auto-merge fell back to manual review: {}",
        reasons.join("; ")
    );
    append_attempt_log(state, author.0, format!("[auto-merge] {summary}")).await;
    let mut k = state.kernel.lock().await;
    if let Err(err) = k.escalate_attempt_to_human(
        author,
        WaitReason::Approval,
        AUTO_MERGE_MANUAL_DEDUPE,
        summary,
        now_ms(),
    ) {
        tracing::warn!(
            attempt_id = author.0,
            error = %err,
            "failed to escalate auto-merge manual fallback to inbox"
        );
    }
}

/// Triggered when an attempt produces a code candidate. If `AutoMerge` is `On` and the work item's
/// canonical target branch is non-protected and matches `target_patterns`, starts an independent
/// read-only review via `super::start_readonly_review_for_attempt`.
pub(super) async fn on_candidate_ready(state: &AppState, attempt_id: AttemptId) {
    super::finish::note_failed_check(state, attempt_id).await;
    let preset = super::presets::effective_preset_for_attempt(state, attempt_id).await;
    if matches!(
        preset,
        super::presets::PermissionPreset::Ask | super::presets::PermissionPreset::AcceptEdits
    ) {
        return;
    }
    let should_review = {
        let k = state.kernel.lock().await;
        let Some(a) = k.attempts.get(&attempt_id) else {
            return;
        };
        if a.parent_attempt_id.is_some() || a.state.is_terminal() {
            return;
        }
        let Some(w) = k.work_items.get(&a.work_item_id) else {
            return;
        };
        if w.winner_attempt_id.is_some() {
            return;
        }
        target_eligible_for_auto_merge(
            k.policy().auto_merge(),
            k.policy().protected_branches(),
            &w.target_ref,
        )
    };
    if !should_review {
        return;
    }
    if let Err((status, msg)) =
        super::start_readonly_review_for_attempt(state.clone(), attempt_id.0, None, None).await
    {
        append_attempt_log(
            state,
            attempt_id.0,
            format!("[auto-merge] Skipped automatic read-only review ({status}): {msg}"),
        )
        .await;
    }
}

/// Triggered when an independent read-only review finishes.
/// - Accepts ONLY a strict final-line verdict (`TOMO_REVIEW_VERDICT: approved` or
///   `TOMO_REVIEW_VERDICT: changes_requested`). Missing/malformed output records NO `ReviewProof`.
/// - On `changes_requested`, records the verdict (no proof) and surfaces it for manual attention.
/// - On `approved`, records the review + mints `ReviewProof`; if `AutoMerge` is `On` and target
///   matches `target_patterns`, runs verification and calls `k.request_auto_merge(...)`. Any
///   ineligibility or verification/anti-tamper failure surfaces `Manual(reasons)` in inbox attention.
pub(super) async fn on_review_finished(
    state: &AppState,
    author: AttemptId,
    reviewer_session_id: &str,
    reviewer_driver: &str,
    candidate_oid: &str,
    text: &str,
) {
    let Some(verdict) = parse_review_verdict(text) else {
        append_attempt_log(
            state,
            author.0,
            "[review] Missing or malformed final-line TOMO_REVIEW_VERDICT; no ReviewProof minted"
                .to_string(),
        )
        .await;
        // F-25: Only surface an auto-merge fallback card when auto-merge is actually eligible
        // for this target; otherwise a manual review without the verdict line just logs.
        let auto_merge_eligible = {
            let k = state.kernel.lock().await;
            k.attempts
                .get(&author)
                .and_then(|a| k.work_items.get(&a.work_item_id))
                .is_some_and(|w| {
                    target_eligible_for_auto_merge(
                        k.policy().auto_merge(),
                        k.policy().protected_branches(),
                        &w.target_ref,
                    )
                })
        };
        if auto_merge_eligible {
            surface_manual_fallback(
                state,
                author,
                &["review output missing required final-line TOMO_REVIEW_VERDICT".to_string()],
            )
            .await;
        }
        return;
    };

    let author_driver = state
        .attempt_meta
        .read()
        .await
        .get(&author.0)
        .map(|m| m.driver.clone())
        .unwrap_or_default();
    let requested_tier = state
        .attempt_meta
        .read()
        .await
        .get(&author.0)
        .and_then(|m| parse_sandbox_tier(&m.sandbox_tier).ok())
        .unwrap_or(SandboxTier::NativeLightweight);

    let (
        wid,
        work_trust,
        ws_id_opt,
        frozen_recipe,
        auto_merge_eligible,
        review_record_res,
    ) = {
        let mut k = state.kernel.lock().await;
        let Some(a) = k.attempts.get(&author) else {
            return;
        };
        if a.state.is_terminal() {
            return;
        }
        if a.candidate_oid.as_deref() != Some(candidate_oid) {
            drop(k);
            append_attempt_log(
                state,
                author.0,
                "[review] Discarded stale review (candidate_oid changed)".to_string(),
            )
            .await;
            return;
        }
        let Some(w) = k.work_items.get(&a.work_item_id) else {
            return;
        };
        let wid = w.id;
        let target_ref = w.target_ref.clone();
        let work_trust = w.trust;
        let ws_id_opt = a.workspace_id;
        let base_oid = a.base_oid.clone().unwrap_or_default();
        let tree_oid = a.candidate_tree_oid.clone().unwrap_or_default();
        let author_session_id = a.session_ref.as_ref().map(|s| s.session_id.clone());
        let frozen_recipe = w.verify_recipe.clone();
        let auto_merge_eligible = target_eligible_for_auto_merge(
            k.policy().auto_merge(),
            k.policy().protected_branches(),
            &target_ref,
        );
        let Some(policy_deps) = k
            .policy()
            .issue_deps(&DepObject::VerifiedCandidate(target_ref.clone()), &BTreeSet::new())
        else {
            drop(k);
            if auto_merge_eligible {
                surface_manual_fallback(
                    state,
                    author,
                    &["failed to compute policy_deps for target".to_string()],
                )
                .await;
            }
            return;
        };
        let reviewer_attempt = k.allocate_reviewer_attempt_id();
        let reviewer_family = model_family_for_driver(reviewer_driver).to_string();
        let review = ReviewRecord {
            candidate_oid: candidate_oid.to_string(),
            tree_oid,
            base_oid,
            policy_deps,
            author_attempt_id: author,
            reviewer_attempt,
            reviewer_session_id: reviewer_session_id.to_string(),
            reviewer_family,
            verdict,
            family_evidence: None,
        };
        let res = k.record_review_with_proof(review, author_session_id.as_deref(), now_ms());
        (
            wid,
            work_trust,
            ws_id_opt,
            frozen_recipe,
            auto_merge_eligible,
            res,
        )
    };

    let review_proof = match review_record_res {
        Ok(proof_opt) => proof_opt,
        Err(err) => {
            if auto_merge_eligible {
                surface_manual_fallback(state, author, &[err.to_string()]).await;
            } else {
                append_attempt_log(
                    state,
                    author.0,
                    format!("[review] Failed to record review verdict: {err}"),
                )
                .await;
            }
            return;
        }
    };

    if verdict == ReviewVerdict::ChangesRequested {
        if auto_merge_eligible {
            surface_manual_fallback(
                state,
                author,
                &["independent read-only review requested changes".to_string()],
            )
            .await;
        } else {
            append_attempt_log(
                state,
                author.0,
                "[review] Verdict recorded: changes_requested".to_string(),
            )
            .await;
        }
        return;
    }

    let Some(review_proof) = review_proof else {
        return;
    };

    if !auto_merge_eligible {
        append_attempt_log(
            state,
            author.0,
            "[review] Verdict recorded: approved (auto_merge ineligible for target)".to_string(),
        )
        .await;
        return;
    }

    run_auto_merge_tail(
        state,
        author,
        wid,
        work_trust,
        ws_id_opt,
        frozen_recipe,
        review_proof,
        &author_driver,
        reviewer_driver,
        requested_tier,
    )
    .await;
}

/// Runs authoritative verification and `request_auto_merge` for an already-recorded `ReviewProof`.
/// Shared by manual cross-review completion and M1's pre-handoff gate after `WaitingHuman`.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_auto_merge_tail(
    state: &AppState,
    author: AttemptId,
    wid: WorkItemId,
    work_trust: TrustLevel,
    ws_id_opt: Option<WorkspaceId>,
    frozen_recipe: Option<VerificationRecipe>,
    review_proof: ReviewProof,
    author_driver: &str,
    reviewer_driver: &str,
    requested_tier: SandboxTier,
) {
    // Fail-closed A17 pre-check before launching verification.
    let author_family = model_family_for_driver(author_driver);
    let reviewer_family = model_family_for_driver(reviewer_driver);
    if author_family.is_empty()
        || reviewer_family.is_empty()
        || author_family.eq_ignore_ascii_case(reviewer_family)
    {
        surface_manual_fallback(
            state,
            author,
            &[format!(
                "reviewer model family '{reviewer_family}' is not distinct from author model family '{author_family}' (A17)"
            )],
        )
        .await;
        return;
    }

    let Some(mut recipe) = frozen_recipe else {
        surface_manual_fallback(
            state,
            author,
            &["no frozen verification recipe bound at WorkItem creation (zero-verify merge forbidden)".to_string()],
        )
        .await;
        return;
    };
    if !verify_program_is_resolvable(&recipe.program) {
        surface_manual_fallback(
            state,
            author,
            &[format!(
                "verify program '{}' was not found on PATH",
                recipe.program
            )],
        )
        .await;
        return;
    }
    if let Err(err) = ensure_settings_config_dir(&state.settings_path) {
        surface_manual_fallback(state, author, &[err]).await;
        return;
    }
    for p in canonical_settings_deny_paths(&state.settings_path) {
        if !recipe.denied_read_paths.contains(&p) {
            recipe.denied_read_paths.push(p);
        }
    }

    let sandbox = match select_admitted_sandbox(requested_tier, work_trust) {
        Ok(sb) => sb,
        Err((_, msg)) => {
            surface_manual_fallback(state, author, &[msg]).await;
            return;
        }
    };

    if state.shutting_down.load(Ordering::Acquire) {
        surface_manual_fallback(
            state,
            author,
            &["auto-merge skipped because server is shutting down".to_string()],
        )
        .await;
        return;
    }

    let prepared = {
        let mut k = state.kernel.lock().await;
        match k.prepare_candidate_verification(author, &recipe, now_ms()) {
            Ok(PrepareVerifyResult::Ready(p)) => *p,
            Ok(PrepareVerifyResult::Blocked(out)) => {
                drop(k);
                surface_manual_fallback(
                    state,
                    author,
                    &[format!("verification blocked: {out:?}")],
                )
                .await;
                return;
            }
            Err(err) => {
                drop(k);
                surface_manual_fallback(state, author, &[err.to_string()]).await;
                return;
            }
        }
    };

    // Execute sandboxed verification OUTSIDE the global kernel mutex.
    let (prepared_back, mut vres) =
        match Kernel::execute_prepared_verification(prepared, sandbox.as_ref()).await {
            Ok(v) => v,
            Err(err) => {
                surface_manual_fallback(state, author, &[err.to_string()]).await;
                return;
            }
        };

    let observed_test_count = crate::verify::parse_observed_test_count(&vres.evidence_summary);
    let confirmed_stopped = vres.confirmed_stopped;
    let verified_proof = vres.verified.take();
    let evidence_summary = vres.evidence_summary.clone();
    let anti_tamper_reasons = vres.anti_tamper_reasons.clone();

    let merge_res = {
        let mut k = state.kernel.lock().await;
        // Release the heavy permit cleanly before requesting auto-merge.
        let _ = k.abort_prepared_verification_on_shutdown(
            prepared_back,
            confirmed_stopped,
            now_ms(),
        );
        if state.shutting_down.load(Ordering::Acquire) {
            drop(k);
            surface_manual_fallback(
                state,
                author,
                &["auto-merge aborted because server is shutting down".to_string()],
            )
            .await;
            return;
        }
        let Some(proof) = verified_proof else {
            let mut reasons = anti_tamper_reasons;
            if reasons.is_empty() {
                let detail = if evidence_summary.trim().is_empty() {
                    format!("verification outcome: {:?}", vres.outcome)
                } else {
                    format!("verification outcome {:?}: {}", vres.outcome, evidence_summary)
                };
                reasons.push(detail);
            }
            drop(k);
            surface_manual_fallback(state, author, &reasons).await;
            return;
        };
        k.request_auto_merge(
            wid,
            author,
            proof,
            review_proof,
            Some(author_family),
            &recipe,
            observed_test_count,
            None,
            now_ms(),
        )
    };

    match merge_res {
        Ok(receipt) => {
            {
                let mut handoffs = state.attempt_handoffs.write().await;
                let entry = handoffs.entry(author.0).or_default();
                entry.merged = true;
                entry.preflight = Some("passed".to_string());
                if entry.review.is_none() {
                    entry.review = Some("approved".to_string());
                }
            }
            append_attempt_log(
                state,
                author.0,
                format!(
                    "[auto-merge] Integrated candidate {} -> {}",
                    receipt.old_oid(),
                    receipt.new_oid()
                ),
            )
            .await;
            let mut backup_ref = None;
            if let Some(ws_id) = ws_id_opt {
                let mut k = state.kernel.lock().await;
                if let Ok(bref) = k.safe_gc_workspace(ws_id, confirmed_stopped, now_ms()) {
                    backup_ref = Some(bref);
                }
            }
            super::record_merge_handoff_and_reveal(state, wid, author, backup_ref.as_deref()).await;
            super::dispatch_unblocked_dag_launches(state).await;
        }
        Err(err) => {
            let msg = err.to_string();
            if msg.contains(crate::orchestrator::POST_CAS_WAL_FAILURE_PREFIX) {
                tracing::error!(
                    work_item_id = wid.0,
                    attempt_id = author.0,
                    error = %msg,
                    "auto-merge Git CAS succeeded but WAL commit failed; triggering in-process reconciliation"
                );
                append_attempt_log(
                    state,
                    author.0,
                    format!(
                        "[auto-merge] Git CAS succeeded but WAL commit failed; reconciling: {msg}"
                    ),
                )
                .await;
                let reconcile_res = {
                    let mut k = state.kernel.lock().await;
                    k.reconcile_merge_intents(now_ms())
                };
                match reconcile_res {
                    Ok(ambiguous) if ambiguous.is_empty() => {
                        append_attempt_log(
                            state,
                            author.0,
                            "[auto-merge] Post-CAS merge reconciliation completed cleanly"
                                .to_string(),
                        )
                        .await;
                        super::dispatch_unblocked_dag_launches(state).await;
                    }
                    Ok(ambiguous) => {
                        let ops = ambiguous
                            .iter()
                            .map(|id| id.0.to_string())
                            .collect::<Vec<_>>()
                            .join(", ");
                        tracing::warn!(
                            work_item_id = wid.0,
                            attempt_id = author.0,
                            ambiguous_ops = %ops,
                            "post-CAS merge reconciliation left ambiguous intents for human review"
                        );
                        append_attempt_log(
                            state,
                            author.0,
                            format!(
                                "[auto-merge] Post-CAS reconciliation raised MergeReconcile for op(s): {ops}"
                            ),
                        )
                        .await;
                    }
                    Err(rec_err) => {
                        tracing::error!(
                            work_item_id = wid.0,
                            attempt_id = author.0,
                            error = %rec_err,
                            "post-CAS merge reconciliation failed; manual recovery required"
                        );
                        append_attempt_log(
                            state,
                            author.0,
                            format!("[auto-merge] Post-CAS reconciliation failed: {rec_err}"),
                        )
                        .await;
                    }
                }
            } else {
                surface_manual_fallback(state, author, &[msg]).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_final_line_verdict_parser() {
        assert_eq!(
            parse_review_verdict("Looks clean.\nTOMO_REVIEW_VERDICT: approved"),
            Some(ReviewVerdict::Approved)
        );
        assert_eq!(
            parse_review_verdict("Looks clean.\r\nTOMO_REVIEW_VERDICT: approved\r\n\r\n"),
            Some(ReviewVerdict::Approved)
        );
        assert_eq!(
            parse_review_verdict("Bug on line 12.\nTOMO_REVIEW_VERDICT: changes_requested"),
            Some(ReviewVerdict::ChangesRequested)
        );
        // Must reject missing, misplaced, prefixed, suffixed, wrapped, or wrong-case verdicts.
        assert_eq!(parse_review_verdict(""), None);
        assert_eq!(parse_review_verdict("LGTM!"), None);
        assert_eq!(
            parse_review_verdict("TOMO_REVIEW_VERDICT: approved\nWait, found a bug."),
            None
        );
        assert_eq!(parse_review_verdict("TOMO_REVIEW_VERDICT: APPROVED"), None);
        assert_eq!(parse_review_verdict("TOMO_REVIEW_VERDICT: approved."), None);
        assert_eq!(
            parse_review_verdict("TOMO_REVIEW_VERDICT: approved (nits)"),
            None
        );
        assert_eq!(
            parse_review_verdict("`TOMO_REVIEW_VERDICT: approved`"),
            None
        );
        assert_eq!(
            parse_review_verdict("Note: TOMO_REVIEW_VERDICT: approved"),
            None
        );
        assert_eq!(
            parse_review_verdict("TOMO_REVIEW_VERDICT: approved\nTOMO_REVIEW_VERDICT: changes_requested"),
            Some(ReviewVerdict::ChangesRequested)
        );
    }

    #[test]
    fn model_family_fails_closed_for_unknown_drivers() {
        assert_eq!(model_family_for_driver("claude"), "anthropic");
        assert_eq!(model_family_for_driver("anthropic_api"), "anthropic");
        assert_eq!(model_family_for_driver("codex"), "openai");
        assert_eq!(model_family_for_driver("openai_api"), "openai");
        assert_eq!(model_family_for_driver("agy"), "google");
        assert_eq!(model_family_for_driver("gemini_api"), "google");
        assert_eq!(model_family_for_driver("deepseek_api"), "deepseek");
        assert_eq!(model_family_for_driver("opencode"), "");
        assert_eq!(model_family_for_driver("pi"), "");
        assert_eq!(model_family_for_driver("custom"), "");
    }

    #[test]
    fn target_eligibility_blocks_off_and_protected_aliases() {
        let protected = vec!["main".to_string(), "master".to_string()];
        assert!(!target_eligible_for_auto_merge(
            &AutoMergeMode::Off,
            &protected,
            &TargetRef("refs/heads/ade/int".into())
        ));
        let on = AutoMergeMode::On {
            target_patterns: vec!["ade/*".into(), "main".into()],
        };
        assert!(!target_eligible_for_auto_merge(
            &on,
            &protected,
            &TargetRef("refs/heads/main".into())
        ));
        assert!(!target_eligible_for_auto_merge(
            &on,
            &protected,
            &TargetRef("refs/heads/Main".into())
        ));
        assert!(!target_eligible_for_auto_merge(
            &on,
            &protected,
            &TargetRef("refs/heads/feat/other".into())
        ));
        assert!(target_eligible_for_auto_merge(
            &on,
            &protected,
            &TargetRef("refs/heads/ade/int".into())
        ));
    }

    fn init_test_repo(repo: &std::path::Path) -> String {
        std::fs::create_dir_all(repo).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@local"]);
        std::fs::write(repo.join("app.txt"), "base\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "base"]);
        let base_oid = git(&["rev-parse", "HEAD"]);
        git(&["branch", "ade/int", &base_oid]);
        base_oid
    }

    fn test_app_state(tmp: &tempfile::TempDir) -> AppState {
        let repo = tmp.path().join("repo");
        init_test_repo(&repo);
        let state_dir = tmp.path().join("state");
        let kernel = Kernel::new(
            ade_proto::RepoId(1),
            repo,
            &state_dir,
            ade_workspace::CloneStrategy::CowLocalNoHardlinks,
            2,
        )
        .unwrap();
        let settings_path = state_dir.join("config").join("settings.json");
        let settings = crate::settings::UserSettings::default();
        AppState::new_with_settings(
            kernel,
            generate_session_token(),
            0,
            String::new(),
            "alice".to_string(),
            settings,
            settings_path,
        )
    }

    fn enable_auto_merge_on(k: &mut Kernel, patterns: Vec<String>) {
        let terms = arbiter::AmendPolicy {
            expected_revision: k.policy().revision(),
            cap_after_bits: k.policy().host_cap().0,
            summary: "enable auto_merge".into(),
            protected_paths: None,
            protected_branches: None,
            auto_continue: None,
            auto_complete_noncode: None,
            auto_merge: Some(AutoMergeMode::On {
                target_patterns: patterns,
            }),
        };
        let cmd_id = k.allocate_command_id();
        let ev = arbiter::verify_arbiter_channel(
            ArbiterChannelRequest {
                presented_session_token: "tok",
                expected_session_token: "tok",
                presented_repo_instance: k.repo_instance_id.as_str(),
                presented_mount_generation: k.mount_generation,
                live_repo_instance: k.repo_instance_id.as_str(),
                live_mount_generation: k.mount_generation,
                user: UserId("alice".into()),
                command_id: cmd_id,
            },
            &terms,
        )
        .unwrap();
        let user = UserId("alice".into());
        let nonce = k.issue_presence_challenge(&terms, &user, 1).unwrap();
        let evidence = k
            .verify_presence(
                &terms,
                &user,
                ade_policy::presence::PresenceAttestation {
                    provider: ade_policy::presence::PresenceProvider::LocalOs,
                    nonce,
                    cached: false,
                },
                2,
            )
            .unwrap();
        let dec = AuthenticatedHumanDecision::from_evidence(ev)
            .with_presence(evidence)
            .ok()
            .unwrap()
            .into_decision();
        k.amend_policy(dec, terms, 100).unwrap();
    }

    #[tokio::test]
    async fn malformed_verdict_records_no_review_and_ineligible_auto_merge_falls_back_to_manual() {
        let tmp = tempfile::TempDir::new().unwrap();
        let state = test_app_state(&tmp);

        let (aid, candidate_oid) = {
            let mut k = state.kernel.lock().await;
            enable_auto_merge_on(&mut k, vec!["ade/*".into()]);
            let wid = k
                .create_work_item(
                    "merge flow test",
                    TargetRef("refs/heads/ade/int".into()),
                    TrustLevel::HumanAuthored,
                    vec![],
                    3,
                    200,
                )
                .unwrap();
            let aid = k
                .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 201)
                .unwrap();
            let (_ws_id, ws_path) = k.start_attempt(aid, 202).unwrap();
            std::fs::write(ws_path.join("app.txt"), "changed\n").unwrap();
            let _ = k.commit_working_tree_if_dirty(&ws_path, "cand").unwrap();
            let oid_out = ade_workspace::run_safe_git(
                &ws_path,
                ade_proto::GitOpClass::ReadOnly,
                &["rev-parse", "HEAD"],
            )
            .unwrap();
            let oid = String::from_utf8(oid_out.stdout).unwrap().trim().to_string();
            let tree_out = ade_workspace::run_safe_git(
                &ws_path,
                ade_proto::GitOpClass::ReadOnly,
                &["rev-parse", "HEAD^{tree}"],
            )
            .unwrap();
            let tree = String::from_utf8(tree_out.stdout).unwrap().trim().to_string();
            let a = k.attempts.get_mut(&aid).unwrap();
            a.candidate_oid = Some(oid.clone());
            a.candidate_tree_oid = Some(tree);
            (aid, oid)
        };
        {
            let mut meta = state.attempt_meta.write().await;
            meta.insert(
                aid.0,
                AttemptRuntimeMeta {
                    attempt_id: aid.0,
                    work_item_id: 1,
                    title: "merge flow test".into(),
                    prompt: "change".into(),
                    driver: "claude".into(),
                    sandbox_tier: "local".into(),
                    workspace_id: None,
                    workspace_path: None,
                    session_id: None,
                    turns_used: 1,
                    started_at_ms: 200,
                    elapsed_ms: 10,
                    verify_program: None,
                    verify_args: vec![],
                    bot_id: None,
                    bot_name: None,
                    bot_role: None,
                    bot_avatar: None,
                    reviewer_bot_id: None,
                    updated_at_ms: 200,
                    state_revision: None,
                    parent_attempt_id: None,
                },
            );
        }

        // 1. Malformed verdict (missing final line) must produce NO ReviewRecord / NO ReviewProof.
        on_review_finished(
            &state,
            aid,
            "rev-sess-malformed",
            "codex",
            &candidate_oid,
            "TOMO_REVIEW_VERDICT: approved\nWait, actually I found a bug!",
        )
        .await;
        assert!(state.kernel.lock().await.latest_review(aid).is_none());

        // 2. Approved verdict with ineligible A17 (same model family: claude vs anthropic_api)
        //    must record the review and escalate to Manual review in inbox attention.
        on_review_finished(
            &state,
            aid,
            "rev-sess-same-fam",
            "anthropic_api",
            &candidate_oid,
            "Looks fine.\nTOMO_REVIEW_VERDICT: approved",
        )
        .await;
        {
            let k = state.kernel.lock().await;
            assert!(k.latest_review(aid).is_some());
            assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
            assert!(k.event_log().iter().any(|e| matches!(
                &e.payload,
                KernelDomainEvent::AttentionRaised { attention }
                    if attention.attempt_id == Some(aid)
                        && attention.summary.contains("not distinct from author model family")
            )));
        }
    }

    #[tokio::test]
    async fn on_candidate_ready_skips_when_auto_merge_off_or_protected() {
        let tmp = tempfile::TempDir::new().unwrap();
        let state = test_app_state(&tmp);
        let aid = {
            let mut k = state.kernel.lock().await;
            let wid = k
                .create_work_item(
                    "off test",
                    TargetRef("refs/heads/ade/int".into()),
                    TrustLevel::HumanAuthored,
                    vec![],
                    3,
                    200,
                )
                .unwrap();
            let aid = k
                .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 201)
                .unwrap();
            let _ = k.start_attempt(aid, 202).unwrap();
            aid
        };
        on_candidate_ready(&state, aid).await;
        assert!(state.active_reviews.lock().await.is_empty());
    }
}
