//! Pre-handoff self-check and bounded auto-heal gate inside `AttemptState::Executing`.
//!
//! Runs after `commit_working_tree_if_dirty` and strictly BEFORE `resolve_turn_outcome`:
//! - Executes a scoped preflight check using a borrowed non-merge `HeavyPermit` and discards the
//!   returned `VerifiedCandidate` proof (final merge ALWAYS re-verifies with the frozen recipe).
//! - On preflight failure or review `changes_requested`, rewrites the turn outcome to `Continue`
//!   (up to `DEFAULT_HEAL_MAX` rounds) so the kernel's existing `resolve_turn_outcome` enforces all
//!   five mandatory autonomy guards (`auto_continue`, budget reservation, trust, protected paths,
//!   unknown effects, single candidate).
//! - Never modifies `AttemptState` transitions or emits new domain events.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use ade_harness::{
    AgyDriver, ApiVendor, ClaudeCodeDriver, CodexDriver, DirectApiDriver, DriverRole,
    OpenCodeDriver, PiDriver, TurnStartSpec,
};
use ade_policy::envelope::DepObject;
use ade_proto::{
    ActorEvent, AttemptEpoch, AttemptId, CompleteKind, ReviewRecord, ReviewVerdict,
    SandboxTier, TerminalVerifyOutcome, TrustLevel, TurnId, TurnOutcome, WorkItemId,
    WorkspaceId, WorkspaceState,
};
use serde::{Deserialize, Serialize};

use super::merge_api::{
    model_family_for_driver, parse_review_verdict, strip_review_verdict_line,
    target_eligible_for_auto_merge,
};
use super::presets::PermissionPreset;
use super::{
    append_attempt_log, bot_model_for_driver, build_api_turn_config, canonical_settings_deny_paths,
    driver_overrides_from_settings, ensure_settings_config_dir, generate_csp_nonce, now_ms,
    persistent_bot_dirs, resolve_distinct_family_reviewer_driver, select_admitted_sandbox,
    settle_driver_turn, turn_watch, AppState,
};
use crate::budget::TurnUsage;
use crate::credentials::{CandidateBinding, ReviewProof};
use crate::verify::{
    execute_sandboxed_verification_without_permit_cancellable, parse_observed_test_count,
    tail_excerpt, HeavyPermitLedger, VerificationRecipe,
};
use crate::verify_presets::select_preflight_recipe;

pub const DEFAULT_HEAL_MAX: u8 = 3;
const MAX_PROMPT_EXCERPT_BYTES: usize = 4 * 1024;

/// Drop-safe RAII guard for borrowed non-merge preflight permits (J5, N5).
/// Defaults `confirmed_stopped = false` so unexpected drops/panics hold the permit conservatively
/// per T6; callers explicitly finalize `true` on pre-spawn errors or `vres.confirmed_stopped`.
struct PreflightPermitGuard {
    permits: HeavyPermitLedger,
    permit_id: u64,
    confirmed_stopped: bool,
    finalized: bool,
}

impl PreflightPermitGuard {
    fn new(permits: HeavyPermitLedger, permit_id: u64) -> Self {
        Self {
            permits,
            permit_id,
            confirmed_stopped: false,
            finalized: false,
        }
    }

    fn finalize(mut self, confirmed_stopped: bool) {
        self.confirmed_stopped = confirmed_stopped;
        self.permits.finalize(self.permit_id, confirmed_stopped);
        self.finalized = true;
    }
}

impl Drop for PreflightPermitGuard {
    fn drop(&mut self) {
        if !self.finalized {
            self.permits.finalize(self.permit_id, self.confirmed_stopped);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PendingHeal {
    VerifyHeal,
    VerifyExhausted,
    VerifyAskOnly,
    ReviewHeal,
    ReviewExhausted,
}

/// Non-sensitive handoff progress exposed to the UI (`ViewsResponse.attempt_handoffs`).
/// Raw compiler/test excerpts are intentionally excluded from unauthenticated views.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptHandoffMeta {
    pub preflight: Option<String>,
    pub heal_round: u8,
    pub heal_max: u8,
    pub review: Option<String>,
    pub merged: bool,
    pub reviewer_bot_name: Option<String>,
    /// Why the result waits for the user: `checks`, `conflict` or `merge`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_by: Option<String>,
    /// Teammate whose check did not pass, when nobody checked the result again after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_check_by: Option<String>,
}

impl AttemptHandoffMeta {
    pub fn with_defaults() -> Self {
        Self {
            preflight: None,
            heal_round: 0,
            heal_max: DEFAULT_HEAL_MAX,
            review: None,
            merged: false,
            reviewer_bot_name: None,
            blocked_by: None,
            failed_check_by: None,
        }
    }
}

pub(super) struct CachedApprovedReview {
    pub(super) wid: WorkItemId,
    pub(super) work_trust: TrustLevel,
    pub(super) ws_id_opt: Option<WorkspaceId>,
    pub(super) frozen_recipe: Option<VerificationRecipe>,
    pub(super) candidate_oid: String,
    pub(super) review_proof: ReviewProof,
    pub(super) reviewer_driver: String,
}

pub(super) struct PreflightGateResult {
    pub(super) effective_outcome: Option<serde_json::Value>,
    pub(super) continue_prompt: Option<String>,
    pub(super) cached_review: Option<CachedApprovedReview>,
    pub(super) pending_heal: Option<PendingHeal>,
    pub(super) was_cancelled: bool,
}

impl PreflightGateResult {
    /// Passes the declared outcome on unchanged.
    pub(super) fn skipped(effective_outcome: Option<serde_json::Value>) -> Self {
        Self {
            effective_outcome,
            continue_prompt: None,
            cached_review: None,
            pending_heal: None,
            was_cancelled: false,
        }
    }
}

const MAX_QUESTION_CHARS: usize = 900;

fn outcome_to_value(out: TurnOutcome) -> Option<serde_json::Value> {
    serde_json::to_value(out).ok()
}

fn value_to_outcome(val: Option<&serde_json::Value>) -> Option<TurnOutcome> {
    val.and_then(|v| serde_json::from_value::<TurnOutcome>(v.clone()).ok())
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    text.chars().take(max_chars).collect()
}

/// Pure policy decision for whether preflight failure/feedback should auto-heal or ask the human.
pub(super) fn decide_heal_action(
    heal_round: u8,
    heal_max: u8,
    excerpt: &str,
    source_label: &str,
) -> (Option<serde_json::Value>, Option<String>, bool /* incremented */) {
    let trimmed = tail_excerpt(excerpt, MAX_PROMPT_EXCERPT_BYTES);
    if heal_round < heal_max {
        let next_round = heal_round.saturating_add(1);
        let prompt = format!(
            "Automatic {source_label} failed (self-heal round {next_round}/{heal_max}). \
             Fix the concrete issue below, re-run relevant checks, and then declare your turn outcome \
             (`complete_turn` or trailing `tomo-turn-outcome` JSON block):\n\n{trimmed}"
        );
        (outcome_to_value(TurnOutcome::Continue), Some(prompt), true)
    } else {
        let source_key = if source_label.contains("review") {
            "review"
        } else {
            "verify"
        };
        let raw_question = if trimmed.is_empty() {
            format!("[TOMO_PREFLIGHT_EXHAUSTED:{source_key}:{heal_max}]")
        } else {
            format!("[TOMO_PREFLIGHT_EXHAUSTED:{source_key}:{heal_max}]\n{trimmed}")
        };
        (
            outcome_to_value(TurnOutcome::AskHuman {
                question: truncate_chars(&raw_question, MAX_QUESTION_CHARS),
                options: Vec::new(),
                recommended: None,
            }),
            None,
            false,
        )
    }
}

/// Records `heal_round` and handoff progress ONLY AFTER `resolve_turn_outcome` decides (J7).
pub(super) async fn apply_post_resolve_handoff(
    state: &AppState,
    attempt_id: u64,
    pending: Option<PendingHeal>,
    out: &TurnOutcome,
    downgrade: Option<ade_proto::TurnDowngrade>,
) {
    let Some(kind) = pending else {
        return;
    };
    let continued = matches!(out, TurnOutcome::Continue) && downgrade.is_none();
    update_handoff(state, attempt_id, |h| match kind {
        PendingHeal::VerifyHeal => {
            if continued {
                h.heal_round = h.heal_round.saturating_add(1);
                h.preflight = Some("healing".to_string());
            } else {
                h.preflight = Some("failed_needs_human".to_string());
            }
        }
        PendingHeal::VerifyExhausted => {
            h.preflight = Some("failed_exhausted".to_string());
        }
        PendingHeal::VerifyAskOnly => {
            h.preflight = Some("failed_needs_human".to_string());
        }
        PendingHeal::ReviewHeal => {
            h.review = Some("changes_requested".to_string());
            if continued {
                h.heal_round = h.heal_round.saturating_add(1);
            }
        }
        PendingHeal::ReviewExhausted => {
            h.review = Some("changes_requested".to_string());
            h.preflight = Some("failed_exhausted".to_string());
        }
    })
    .await;
}

/// Resets self-heal round counter after a human follow-up message (J7).
pub(super) async fn reset_heal_round(state: &AppState, attempt_id: u64) {
    let mut map = state.attempt_handoffs.write().await;
    if let Some(h) = map.get_mut(&attempt_id) {
        h.heal_round = 0;
    }
}

/// Pure predicate for whether an attempt turn qualifies for pre-handoff self-check.
pub(super) fn should_run_preflight(
    is_root_attempt: bool,
    has_frozen_recipe: bool,
    effective_outcome: Option<&TurnOutcome>,
    committed: bool,
    has_tree_diff: bool,
) -> bool {
    if !is_root_attempt || !has_frozen_recipe {
        return false;
    }
    match effective_outcome {
        Some(TurnOutcome::Complete {
            kind: CompleteKind::CodeCandidate,
        }) => true,
        None => committed || has_tree_diff,
        _ => false,
    }
}

pub(super) async fn update_handoff(
    state: &AppState,
    attempt_id: u64,
    f: impl FnOnce(&mut AttemptHandoffMeta),
) {
    let mut map = state.attempt_handoffs.write().await;
    let entry = map
        .entry(attempt_id)
        .or_insert_with(AttemptHandoffMeta::with_defaults);
    if entry.heal_max == 0 {
        entry.heal_max = DEFAULT_HEAL_MAX;
    }
    f(entry);
}

fn clean_excerpt_from_summary(evidence_summary: &str, max_bytes: usize) -> String {
    if let Some((_, tail)) = evidence_summary.split_once(", output=\n") {
        tail_excerpt(tail, max_bytes).to_string()
    } else {
        tail_excerpt(evidence_summary, max_bytes).to_string()
    }
}

fn pick_distinct_reviewer_bot(
    settings: &crate::settings::UserSettings,
    author_driver: &str,
    author_bot_id: Option<&str>,
    installed_clis: &[String],
) -> Option<(String, Option<String>, Option<String>)> {
    let author_family = model_family_for_driver(author_driver);
    if author_family.is_empty() || author_driver == "mock" {
        return None;
    }
    let ready_apis = settings.ready_api_driver_ids();
    let is_usable = |driver: &str| {
        if ApiVendor::from_driver_id(driver).is_some() {
            ready_apis.iter().any(|d| d == driver)
        } else {
            installed_clis.iter().any(|d| d == driver)
        }
    };
    if let Some(bot) = settings.bots.iter().find(|b| {
        b.enabled
            && author_bot_id != Some(b.id.as_str())
            && is_usable(&b.driver)
            && {
                let fam = model_family_for_driver(&b.driver);
                !fam.is_empty() && !fam.eq_ignore_ascii_case(author_family)
            }
    }) {
        return Some((
            bot.driver.clone(),
            Some(bot.id.clone()),
            Some(bot.name.clone()),
        ));
    }
    let fallback = resolve_distinct_family_reviewer_driver(author_driver, settings)?;
    if is_usable(&fallback) {
        Some((fallback, None, None))
    } else {
        None
    }
}

/// Executes Step 1-5 of the pre-handoff gate strictly inside `AttemptState::Executing`.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_preflight_gate(
    state: &AppState,
    attempt_id: AttemptId,
    ws_path: &Path,
    auth_repo: &Path,
    work_title: &str,
    author_driver: &str,
    author_bot_id: Option<&str>,
    requested_tier: SandboxTier,
    preset: PermissionPreset,
    committed: bool,
    effective_outcome: Option<serde_json::Value>,
    cancel_rx: Option<&mut tokio::sync::oneshot::Receiver<()>>,
) -> PreflightGateResult {
    let passthrough = PreflightGateResult::skipped;
    let cancelled_result = |out| PreflightGateResult {
        effective_outcome: out,
        continue_prompt: None,
        cached_review: None,
        pending_heal: None,
        was_cancelled: true,
    };
    let mut live_cancel = cancel_rx;

    if state.shutting_down.load(Ordering::Acquire) {
        return passthrough(effective_outcome);
    }

    let decoded_outcome = value_to_outcome(effective_outcome.as_ref());
    let slot = format!("preflight-{}", attempt_id.0);
    let attempt_branch = format!("ade/attempt-{}", attempt_id.0);

    let candidate_info = {
        let k = state.kernel.lock().await;
        let Some(a) = k.attempts.get(&attempt_id) else {
            return passthrough(effective_outcome);
        };
        let Some(w) = k.work_items.get(&a.work_item_id) else {
            return passthrough(effective_outcome);
        };
        // Compare commit OID against commit OID (never commit OID against tree OID).
        let has_commit_diff = a.base_oid.is_some()
            && a.candidate_oid.is_some()
            && a.base_oid != a.candidate_oid;
        if !should_run_preflight(
            a.parent_attempt_id.is_none(),
            w.verify_recipe.is_some(),
            decoded_outcome.as_ref(),
            committed,
            has_commit_diff,
        ) {
            return passthrough(effective_outcome);
        }
        let Some(base_oid) = a.base_oid.clone() else {
            return passthrough(effective_outcome);
        };
        let Some(ws_id) = a.workspace_id else {
            return passthrough(effective_outcome);
        };
        if k.workspaces.state(ws_id) != Some(WorkspaceState::Leased) {
            return passthrough(effective_outcome);
        }
        let auto_merge_eligible = !matches!(
            preset,
            PermissionPreset::Ask | PermissionPreset::AcceptEdits
        ) && target_eligible_for_auto_merge(
            k.policy().auto_merge(),
            k.policy().protected_branches(),
            &w.target_ref,
        );
        // B1: Fetch the attempt's actual candidate branch (`ade/attempt-<id>`), never `HEAD`.
        let fetch_res = k
            .private_integration
            .fetch_candidate(ws_path, &attempt_branch, &base_oid, &slot);
        let policy_deps_opt = k.policy().issue_deps(
            &ade_policy::envelope::DepObject::VerifiedCandidate(w.target_ref.clone()),
            &BTreeSet::new(),
        );
        let control_plane_denied = k.control_plane_denied_read_paths();
        let exec_trust = TrustLevel::min_trust(w.trust, a.execution_trust);
        let repo_id = k.repo_id;
        let wid = w.id;
        let target_ref = w.target_ref.clone();
        let session_id = a.session_ref.as_ref().map(|s| s.session_id.clone());
        let frozen_recipe = w.verify_recipe.clone().unwrap();
        let private_integration_path = k.private_integration.path().to_path_buf();
        let state_dir = k.state_dir().to_path_buf();
        drop(k);

        let fetched = match fetch_res {
            Ok(f) => f,
            Err(err) => {
                append_attempt_log(
                    state,
                    attempt_id.0,
                    format!("[verify] preflight fetch skipped: {err}"),
                )
                .await;
                return passthrough(effective_outcome);
            }
        };
        let Some(policy_deps) = policy_deps_opt else {
            return passthrough(effective_outcome);
        };
        (
            wid,
            repo_id,
            target_ref,
            exec_trust,
            ws_id,
            base_oid,
            session_id,
            frozen_recipe,
            private_integration_path,
            state_dir,
            control_plane_denied,
            auto_merge_eligible,
            fetched,
            policy_deps,
        )
    };

    let (
        wid,
        repo_id,
        target_ref,
        exec_trust,
        ws_id,
        base_oid,
        author_session_id,
        frozen_recipe,
        private_integration_path,
        state_dir,
        control_plane_denied,
        auto_merge_eligible,
        fetched,
        preflight_policy_deps,
    ) = candidate_info;

    if fetched.changed_paths.is_empty() {
        return passthrough(effective_outcome);
    }

    let mut preflight_recipe = select_preflight_recipe(
        auth_repo,
        &target_ref.0,
        &fetched.changed_paths,
        &frozen_recipe,
    );
    if !crate::settings::verify_program_is_resolvable(&preflight_recipe.program) {
        append_attempt_log(
            state,
            attempt_id.0,
            format!(
                "[verify] preflight program '{}' not found on PATH; skipping preflight",
                preflight_recipe.program
            ),
        )
        .await;
        return passthrough(effective_outcome);
    }
    if ensure_settings_config_dir(&state.settings_path).is_err() {
        return passthrough(effective_outcome);
    }
    // J2: Prepend control-plane deny paths matching `prepare_candidate_verification_inner`.
    let mut merged_denied = control_plane_denied;
    for p in preflight_recipe
        .denied_read_paths
        .iter()
        .cloned()
        .chain(canonical_settings_deny_paths(&state.settings_path))
    {
        if !merged_denied.contains(&p) {
            merged_denied.push(p);
        }
    }
    preflight_recipe.denied_read_paths = merged_denied;

    // J3: Always select sandbox using effective `exec_trust` (never raw `w.trust`).
    let verify_sandbox = match select_admitted_sandbox(SandboxTier::NativeLightweight, exec_trust) {
        Ok(sb) => sb,
        Err((_, msg)) => {
            append_attempt_log(
                state,
                attempt_id.0,
                format!("[verify] preflight sandbox unavailable: {msg}"),
            )
            .await;
            return passthrough(effective_outcome);
        }
    };

    update_handoff(state, attempt_id.0, |h| {
        h.preflight = Some("running".to_string());
        // N3: Clear previous turn's review outcome so a skipped review never shows stale approval.
        h.review = None;
        h.reviewer_bot_name = None;
    })
    .await;

    let binding = CandidateBinding {
        attempt_id,
        work_item_id: wid,
        repo_id,
        target_ref: target_ref.clone(),
        base_oid: base_oid.clone(),
        head_oid: fetched.head_oid.clone(),
        tree_oid: fetched.tree_oid.clone(),
        recipe_hash: preflight_recipe.recipe_hash,
        policy_deps: preflight_policy_deps,
    };

    let mut last_vres = None;
    for attempt_try in 0..2 {
        let permit_res = {
            let mut k = state.kernel.lock().await;
            let permits = k.permits.clone();
            k.acquire_preflight_permit(attempt_id)
                .map(|id| PreflightPermitGuard::new(permits, id))
        };
        let permit_guard = match permit_res {
            Ok(g) => g,
            Err(err) => {
                append_attempt_log(
                    state,
                    attempt_id.0,
                    format!("[verify] preflight permit unavailable: {err}"),
                )
                .await;
                update_handoff(state, attempt_id.0, |h| {
                    h.preflight = Some("infra_skipped".to_string());
                })
                .await;
                return passthrough(effective_outcome);
            }
        };

        let ver_id = format!("preflight-{}-{}", attempt_id.0, attempt_try + 1);
        let exec_res = execute_sandboxed_verification_without_permit_cancellable(
            binding.clone(),
            &private_integration_path,
            &preflight_recipe,
            verify_sandbox.as_ref(),
            ver_id,
            live_cancel.as_deref_mut(),
        )
        .await;

        match exec_res {
            Ok(mut vres) => {
                permit_guard.finalize(vres.confirmed_stopped);
                // CRITICAL: Always discard preflight VerifiedCandidate proof (T7).
                let _ = vres.verified.take();
                if vres.evidence_summary.contains(", detail=cancelled") {
                    update_handoff(state, attempt_id.0, |h| {
                        h.preflight = None;
                    })
                    .await;
                    return cancelled_result(effective_outcome);
                }
                let outcome = vres.outcome;
                last_vres = Some(vres);
                if matches!(
                    outcome,
                    TerminalVerifyOutcome::Passed | TerminalVerifyOutcome::Failed
                ) {
                    break;
                }
                if attempt_try == 0 && !state.shutting_down.load(Ordering::Acquire) {
                    continue;
                }
            }
            Err(err) => {
                // Pre-spawn error spawned no OS process; explicitly release permit (N5).
                permit_guard.finalize(true);
                append_attempt_log(
                    state,
                    attempt_id.0,
                    format!("[verify] preflight error: {err}"),
                )
                .await;
                if attempt_try == 1 {
                    update_handoff(state, attempt_id.0, |h| {
                        h.preflight = Some("infra_skipped".to_string());
                    })
                    .await;
                    return passthrough(effective_outcome);
                }
            }
        }
    }

    let Some(vres) = last_vres else {
        update_handoff(state, attempt_id.0, |h| {
            h.preflight = Some("infra_skipped".to_string());
        })
        .await;
        return passthrough(effective_outcome);
    };

    let observed_tests = parse_observed_test_count(&vres.evidence_summary);
    match vres.outcome {
        TerminalVerifyOutcome::Failed => {
            let excerpt = clean_excerpt_from_summary(&vres.evidence_summary, MAX_PROMPT_EXCERPT_BYTES);
            if preset == PermissionPreset::Ask {
                let raw_q = if excerpt.is_empty() {
                    "[TOMO_PREFLIGHT_EXHAUSTED:verify:0]".to_string()
                } else {
                    format!("[TOMO_PREFLIGHT_EXHAUSTED:verify:0]\n{excerpt}")
                };
                append_attempt_log(
                    state,
                    attempt_id.0,
                    format!("[verify] preflight failed (preset=ask; asking human, tests={observed_tests:?})"),
                )
                .await;
                return PreflightGateResult {
                    effective_outcome: outcome_to_value(TurnOutcome::AskHuman {
                        question: truncate_chars(&raw_q, MAX_QUESTION_CHARS),
                        options: Vec::new(),
                        recommended: None,
                    }),
                    continue_prompt: None,
                    cached_review: None,
                    pending_heal: Some(PendingHeal::VerifyAskOnly),
                    was_cancelled: false,
                };
            }
            let cur_round = state
                .attempt_handoffs
                .read()
                .await
                .get(&attempt_id.0)
                .map_or(0, |h| h.heal_round);
            let (next_out, cont_prompt, incremented) =
                decide_heal_action(cur_round, DEFAULT_HEAL_MAX, &excerpt, "verification");
            append_attempt_log(
                state,
                attempt_id.0,
                format!(
                    "[verify] preflight failed (attempt_heal_round={}/{}, tests={:?})",
                    if incremented { cur_round + 1 } else { cur_round },
                    DEFAULT_HEAL_MAX,
                    observed_tests
                ),
            )
            .await;
            return PreflightGateResult {
                effective_outcome: next_out,
                continue_prompt: cont_prompt,
                cached_review: None,
                pending_heal: Some(if incremented {
                    PendingHeal::VerifyHeal
                } else {
                    PendingHeal::VerifyExhausted
                }),
                was_cancelled: false,
            };
        }
        TerminalVerifyOutcome::Flaky | TerminalVerifyOutcome::InfraError => {
            update_handoff(state, attempt_id.0, |h| {
                h.preflight = Some("infra_skipped".to_string());
            })
            .await;
            append_attempt_log(
                state,
                attempt_id.0,
                format!("[verify] preflight skipped ({:?})", vres.outcome),
            )
            .await;
            return passthrough(effective_outcome);
        }
        TerminalVerifyOutcome::Passed => {
            // N1: Do NOT reset `heal_round` here! Wait until review passes or is skipped
            // so repeated `review changes_requested` rounds still hit DEFAULT_HEAL_MAX.
            update_handoff(state, attempt_id.0, |h| {
                h.preflight = Some("passed".to_string());
            })
            .await;
            append_attempt_log(
                state,
                attempt_id.0,
                format!("[verify] preflight passed (tests={:?})", observed_tests),
            )
            .await;
        }
    }

    // Step 5: Preflight Passed + Auto-Merge Eligible -> run cross-family read-only review inside Executing.
    if !auto_merge_eligible || state.shutting_down.load(Ordering::Acquire) {
        update_handoff(state, attempt_id.0, |h| {
            h.heal_round = 0;
        })
        .await;
        return passthrough(effective_outcome);
    }

    let settings_snap = state.settings.read().await.clone();
    let installed_clis = state.installed_clis.read().await.clone();
    let Some((reviewer_driver, reviewer_bot_id, reviewer_bot_name)) =
        pick_distinct_reviewer_bot(&settings_snap, author_driver, author_bot_id, &installed_clis)
    else {
        update_handoff(state, attempt_id.0, |h| {
            h.heal_round = 0;
        })
        .await;
        return passthrough(effective_outcome);
    };

    let review_turn_res = {
        let mut k = state.kernel.lock().await;
        k.admit_review_turn(attempt_id, now_ms())
    };
    let review_turn = match review_turn_res {
        Ok(t) => t,
        Err(err) => {
            append_attempt_log(
                state,
                attempt_id.0,
                format!("[review] skipped preflight review: {err}"),
            )
            .await;
            return passthrough(effective_outcome);
        }
    };

    update_handoff(state, attempt_id.0, |h| {
        h.review = Some("running".to_string());
        h.reviewer_bot_name = reviewer_bot_name.clone();
    })
    .await;

    // J3: Enforce effective `exec_trust` for preflight reviewer sandbox too.
    let admitted_sandbox = match select_admitted_sandbox(
        requested_tier.max(SandboxTier::NativeLightweight),
        exec_trust,
    ) {
        Ok(sb) => sb,
        Err((_, msg)) => {
            settle_driver_turn(
                &mut *state.kernel.lock().await,
                attempt_id,
                review_turn,
                TurnUsage {
                    tokens: Some(0),
                    ..TurnUsage::default()
                },
            );
            update_handoff(state, attempt_id.0, |h| {
                h.review = Some("failed".to_string());
            })
            .await;
            append_attempt_log(
                state,
                attempt_id.0,
                format!("[review] sandbox unavailable: {msg}"),
            )
            .await;
            return passthrough(effective_outcome);
        }
    };
    let admitted_tier = admitted_sandbox.tier();
    let admitted_iso = admitted_sandbox.capabilities();
    let (binary_override, keep_user_mcp, auto_system_proxy, proxy_env_overrides) =
        driver_overrides_from_settings(&settings_snap, &reviewer_driver);
    let mut denied_read_paths = vec![state_dir, auth_repo.to_path_buf()];
    for p in canonical_settings_deny_paths(&state.settings_path) {
        if !denied_read_paths.contains(&p) {
            denied_read_paths.push(p);
        }
    }
    let (rev_model, rev_effort) = bot_model_for_driver(
        &settings_snap,
        reviewer_bot_id.as_deref(),
        &reviewer_driver,
    );
    let review_prompt = format!(
        "Perform a concise, strictly read-only code review of the changes in this workspace for task '{work_title}'. \
         Inspect `git status`, `git log -n 3`, and `git diff HEAD~1..HEAD`. \
         Do NOT edit files, commit, or run destructive commands. Report concrete bugs, edge cases, and security issues. \
         Conclude with an exact final line containing ONLY one of:\n\
         TOMO_REVIEW_VERDICT: approved\n\
         TOMO_REVIEW_VERDICT: changes_requested\n\
         Do not add punctuation, backticks, or any text after that final line."
    );
    let spec = TurnStartSpec {
        attempt_id,
        epoch: AttemptEpoch(1),
        turn_id: TurnId(1),
        work_dir: ws_path.to_path_buf(),
        prompt: review_prompt,
        role: DriverRole::ReviewerReadOnly,
        resume: None,
        sandbox_tier: admitted_tier,
        kernel_port: Some(state.bound_port),
        denied_read_paths,
        extra_writable_paths: Vec::new(),
        read_only_paths: persistent_bot_dirs(&state.settings_path),
        binary_override,
        keep_user_mcp,
        auto_system_proxy,
        proxy_env_overrides,
        mcp_config_path: None,
        extra_env: std::collections::BTreeMap::new(),
        model: rev_model,
        reasoning_effort: rev_effort,
    };

    let handler_res = if ApiVendor::from_driver_id(&reviewer_driver).is_some() {
        match build_api_turn_config(
            &settings_snap,
            &reviewer_driver,
            reviewer_bot_id.as_deref(),
            Some("You are a concise, strictly read-only code reviewer.".to_string()),
            true,
            Vec::new(),
        ) {
            Ok(api_cfg) => DirectApiDriver::new().start_api_turn(&spec, api_cfg),
            Err(msg) => Err(ade_harness::HarnessError::Driver(msg)),
        }
    } else {
        match reviewer_driver.as_str() {
            "claude" => ClaudeCodeDriver::new(admitted_iso)
                .start_live_turn_with_sandbox(&spec, admitted_sandbox),
            "codex" => CodexDriver::new(admitted_iso)
                .start_live_turn_with_sandbox(&spec, admitted_sandbox),
            "agy" => AgyDriver::new(admitted_iso)
                .start_live_turn_with_sandbox(&spec, admitted_sandbox),
            "opencode" => OpenCodeDriver::new(admitted_iso)
                .start_live_turn_with_sandbox(&spec, admitted_sandbox),
            "pi" => PiDriver::new(admitted_iso)
                .start_live_turn_with_sandbox(&spec, admitted_sandbox),
            _ => Err(ade_harness::HarnessError::Driver(format!(
                "unsupported reviewer driver '{reviewer_driver}'"
            ))),
        }
    };

    let mut handler = match handler_res {
        Ok(h) => h,
        Err(err) => {
            settle_driver_turn(
                &mut *state.kernel.lock().await,
                attempt_id,
                review_turn,
                TurnUsage {
                    tokens: Some(0),
                    ..TurnUsage::default()
                },
            );
            update_handoff(state, attempt_id.0, |h| {
                h.review = Some("failed".to_string());
            })
            .await;
            append_attempt_log(
                state,
                attempt_id.0,
                format!("[review] Reviewer '{reviewer_driver}' failed to start: {err}"),
            )
            .await;
            return passthrough(effective_outcome);
        }
    };

    let started = Instant::now();
    let watch = turn_watch::TurnWatch::new(review_turn.wall_ms, &settings_snap.automation);
    let mut raw_output = String::new();
    let mut exit_code: Option<i32> = None;
    let mut saw_terminated = false;
    let mut review_cancelled = false;

    while watch.stuck(handler.as_ref()).is_none() && !state.shutting_down.load(Ordering::Acquire) {
        while let Some(ev) = handler.poll_domain_event() {
            if let ActorEvent::TurnTerminated {
                exit_code: ec,
                summary,
                ..
            } = ev.payload
            {
                exit_code = ec;
                raw_output = handler
                    .verbatim_assistant_output()
                    .filter(|v| !v.trim().is_empty() && ec == Some(0))
                    .unwrap_or(summary);
                saw_terminated = true;
                break;
            }
        }
        if saw_terminated {
            break;
        }
        tokio::select! {
            _ = async {
                match live_cancel.as_mut() {
                    Some(rx) => { let _ = rx.await; }
                    None => std::future::pending().await,
                }
            } => {
                review_cancelled = true;
                break;
            }
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
    }
    if !saw_terminated {
        let _ = handler.cancel_turn();
    }
    let max_wait_ticks = if review_cancelled { 20 } else { 40 };
    for _ in 0..max_wait_ticks {
        if handler.is_process_stopped() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let review_wall_ms = started.elapsed().as_millis() as u64;
    settle_driver_turn(
        &mut *state.kernel.lock().await,
        attempt_id,
        review_turn,
        TurnUsage {
            tokens: Some(0),
            active_wall_ms: review_wall_ms,
            ..TurnUsage::default()
        },
    );

    if review_cancelled {
        update_handoff(state, attempt_id.0, |h| {
            h.review = None;
        })
        .await;
        return cancelled_result(effective_outcome);
    }

    if exit_code != Some(0) || !handler.is_process_stopped() {
        update_handoff(state, attempt_id.0, |h| {
            h.review = Some("failed".to_string());
        })
        .await;
        return passthrough(effective_outcome);
    }

    let cleaned_display = strip_review_verdict_line(&raw_output);
    append_attempt_log(
        state,
        attempt_id.0,
        format!("[review] {cleaned_display}"),
    )
    .await;

    let Some(verdict) = parse_review_verdict(&raw_output) else {
        update_handoff(state, attempt_id.0, |h| {
            h.review = Some("missing_verdict".to_string());
        })
        .await;
        return passthrough(effective_outcome);
    };

    let reviewer_session_id = handler
        .session_ref()
        .map(|s| s.session_id)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("preflight-review-{}-{}", attempt_id.0, generate_csp_nonce()));

    let recorded_opt = {
        let mut k = state.kernel.lock().await;
        let reviewer_attempt = k.allocate_reviewer_attempt_id();
        let reviewer_family = model_family_for_driver(&reviewer_driver).to_string();
        k.policy()
            .issue_deps(
                &DepObject::VerifiedCandidate(target_ref.clone()),
                &BTreeSet::new(),
            )
            .map(|policy_deps| {
                let review = ReviewRecord {
                    candidate_oid: fetched.head_oid.clone(),
                    tree_oid: fetched.tree_oid.clone(),
                    base_oid: base_oid.clone(),
                    policy_deps,
                    author_attempt_id: attempt_id,
                    reviewer_attempt,
                    reviewer_session_id,
                    reviewer_family,
                    verdict,
                    family_evidence: None,
                };
                k.record_review_with_proof(review, author_session_id.as_deref(), now_ms())
            })
    };
    let Some(recorded) = recorded_opt else {
        update_handoff(state, attempt_id.0, |h| {
            h.review = Some("failed".to_string());
        })
        .await;
        return passthrough(effective_outcome);
    };

    match (verdict, recorded) {
        (ReviewVerdict::ChangesRequested, _) => {
            let cur_round = state
                .attempt_handoffs
                .read()
                .await
                .get(&attempt_id.0)
                .map_or(0, |h| h.heal_round);
            let (next_out, cont_prompt, incremented) = decide_heal_action(
                cur_round,
                DEFAULT_HEAL_MAX,
                &cleaned_display,
                "code review",
            );
            PreflightGateResult {
                effective_outcome: next_out,
                continue_prompt: cont_prompt,
                cached_review: None,
                pending_heal: Some(if incremented {
                    PendingHeal::ReviewHeal
                } else {
                    PendingHeal::ReviewExhausted
                }),
                was_cancelled: false,
            }
        }
        (ReviewVerdict::Approved, Ok(Some(proof))) => {
            update_handoff(state, attempt_id.0, |h| {
                h.review = Some("approved".to_string());
                h.heal_round = 0;
            })
            .await;
            PreflightGateResult {
                effective_outcome,
                continue_prompt: None,
                cached_review: Some(CachedApprovedReview {
                    wid,
                    work_trust: exec_trust,
                    ws_id_opt: Some(ws_id),
                    frozen_recipe: Some(frozen_recipe),
                    candidate_oid: fetched.head_oid,
                    review_proof: proof,
                    reviewer_driver,
                }),
                pending_heal: None,
                was_cancelled: false,
            }
        }
        _ => {
            update_handoff(state, attempt_id.0, |h| {
                h.review = Some("failed".to_string());
            })
            .await;
            passthrough(effective_outcome)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestrator::Kernel;
    use ade_proto::{CompleteKind, TargetRef, TurnDowngrade, WaitReason};

    fn init_git_repo(dir: &Path) {
        let git = |args: &[&str]| {
            let st = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .current_dir(dir)
                .status()
                .unwrap();
            assert!(st.success(), "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("README.md"), "init\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "init"]);
    }

    fn setup_kernel(
        tmp: &tempfile::TempDir,
        auto_continue: bool,
        trust: TrustLevel,
    ) -> (Kernel, AttemptId, std::path::PathBuf) {
        use ade_policy::arbiter::{
            self, ArbiterChannelRequest, AuthenticatedHumanDecision,
        };
        use ade_policy::presence::{PresenceAttestation, PresenceProvider};
        use ade_policy::CapSet;
        let repo = tmp.path().join("repo");
        let state_dir = tmp.path().join("state");
        std::fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo);
        let mut k = Kernel::new(
            ade_proto::RepoId(1),
            repo,
            &state_dir,
            ade_workspace::CloneStrategy::CowLocalNoHardlinks,
            2,
        )
        .unwrap();
        if auto_continue {
            let terms = arbiter::AmendPolicy {
                expected_revision: k.policy().revision(),
                cap_after_bits: k.policy().host_cap().0,
                summary: "enable auto_continue".into(),
                protected_paths: None,
                protected_branches: None,
                auto_continue: Some(true),
                auto_complete_noncode: None,
                auto_merge: None,
            };
            let cmd_id = k.allocate_command_id();
            let user = ade_proto::UserId("alice".into());
            let ev = arbiter::verify_arbiter_channel(
                ArbiterChannelRequest {
                    presented_session_token: "tok",
                    expected_session_token: "tok",
                    presented_repo_instance: k.repo_instance_id.as_str(),
                    presented_mount_generation: k.mount_generation,
                    live_repo_instance: k.repo_instance_id.as_str(),
                    live_mount_generation: k.mount_generation,
                    user: user.clone(),
                    command_id: cmd_id,
                },
                &terms,
            )
            .unwrap();
            let nonce = k.issue_presence_challenge(&terms, &user, 100).unwrap();
            let evidence = k
                .verify_presence(
                    &terms,
                    &user,
                    PresenceAttestation {
                        provider: PresenceProvider::LocalOs,
                        nonce,
                        cached: false,
                    },
                    101,
                )
                .unwrap();
            let dec = AuthenticatedHumanDecision::from_evidence(ev)
                .with_presence(evidence)
                .ok()
                .unwrap()
                .into_decision();
            k.amend_policy(dec, terms, 101).unwrap();
        }
        let wid = k
            .create_work_item("t", TargetRef("refs/heads/main".into()), trust, vec![], 3, 102)
            .unwrap();
        let aid = k
            .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 103)
            .unwrap();
        let (_ws_id, ws_path) = k.start_attempt(aid, 104).unwrap();
        (k, aid, ws_path)
    }

    #[test]
    fn preflight_predicate_matches_code_candidate_and_undeclared_with_diff() {
        let code = TurnOutcome::Complete {
            kind: CompleteKind::CodeCandidate,
        };
        let noncode = TurnOutcome::Complete {
            kind: CompleteKind::NonCode,
        };
        assert!(should_run_preflight(true, true, Some(&code), false, false));
        assert!(should_run_preflight(true, true, None, true, false));
        assert!(should_run_preflight(true, true, None, false, true));
        assert!(!should_run_preflight(true, true, None, false, false));
        assert!(!should_run_preflight(false, true, Some(&code), true, true));
        assert!(!should_run_preflight(true, false, Some(&code), true, true));
        assert!(!should_run_preflight(true, true, Some(&noncode), false, false));
    }

    #[test]
    fn heal_round_continues_then_escalates_to_waiting_human_at_limit() {
        let (out1, prompt1, inc1) = decide_heal_action(0, DEFAULT_HEAL_MAX, "boom", "verification");
        assert_eq!(value_to_outcome(out1.as_ref()), Some(TurnOutcome::Continue));
        assert!(prompt1.unwrap().contains("self-heal round 1/3"));
        assert!(inc1);

        let (out_max, prompt_max, inc_max) =
            decide_heal_action(DEFAULT_HEAL_MAX, DEFAULT_HEAL_MAX, "boom", "verification");
        assert!(matches!(
            value_to_outcome(out_max.as_ref()),
            Some(TurnOutcome::AskHuman { .. })
        ));
        assert!(prompt_max.is_none());
        assert!(!inc_max);
    }

    #[test]
    fn resolve_turn_outcome_continues_when_auto_continue_on_and_downgrades_when_off_or_tainted() {
        // 1. auto_continue=true + InternalDerived -> Continue stays Executing
        let tmp_on = tempfile::tempdir().unwrap();
        let (mut k_on, aid_on, _ws) = setup_kernel(&tmp_on, true, TrustLevel::HumanAuthored);
        let (out, dg) = k_on
            .resolve_turn_outcome(
                aid_on,
                TurnId(1),
                outcome_to_value(TurnOutcome::Continue),
                200,
            )
            .unwrap();
        assert_eq!(out, TurnOutcome::Continue);
        assert_eq!(dg, None);
        assert_eq!(k_on.attempts[&aid_on].state, ade_proto::AttemptState::Executing);

        // 2. auto_continue=false -> downgrades to WaitingHuman (NOT Failed)
        let tmp_off = tempfile::tempdir().unwrap();
        let (mut k_off, aid_off, _ws) = setup_kernel(&tmp_off, false, TrustLevel::HumanAuthored);
        let (out_off, dg_off) = k_off
            .resolve_turn_outcome(
                aid_off,
                TurnId(1),
                outcome_to_value(TurnOutcome::Continue),
                200,
            )
            .unwrap();
        assert!(matches!(out_off, TurnOutcome::AskHuman { .. }));
        assert_eq!(dg_off, Some(TurnDowngrade::GuardFailed));
        assert_eq!(
            k_off.attempts[&aid_off].state,
            ade_proto::AttemptState::WaitingHuman
        );

        // 3. UntrustedExternal -> downgrades to WaitingHuman (T4.4 preserved)
        let tmp_taint = tempfile::tempdir().unwrap();
        let (mut k_taint, aid_taint, _ws) =
            setup_kernel(&tmp_taint, true, TrustLevel::UntrustedExternal);
        let (out_t, dg_t) = k_taint
            .resolve_turn_outcome(
                aid_taint,
                TurnId(1),
                outcome_to_value(TurnOutcome::Continue),
                200,
            )
            .unwrap();
        assert!(matches!(out_t, TurnOutcome::AskHuman { .. }));
        assert_eq!(dg_t, Some(TurnDowngrade::Tainted));
        assert_eq!(
            k_taint.attempts[&aid_taint].state,
            ade_proto::AttemptState::WaitingHuman
        );

        // 4. Exhausted AskHuman enters WaitingHuman (never Failed)
        let tmp_ex = tempfile::tempdir().unwrap();
        let (mut k_ex, aid_ex, _ws) = setup_kernel(&tmp_ex, true, TrustLevel::HumanAuthored);
        let (ask_out, _, _) =
            decide_heal_action(DEFAULT_HEAL_MAX, DEFAULT_HEAL_MAX, "err", "verification");
        let _ = k_ex
            .resolve_turn_outcome(aid_ex, TurnId(1), ask_out, 200)
            .unwrap();
        assert_eq!(
            k_ex.attempts[&aid_ex].state,
            ade_proto::AttemptState::WaitingHuman
        );
        let _ = WaitReason::Clarification;
    }

    #[tokio::test]
    async fn run_preflight_gate_fetches_attempt_branch_and_reports_pass_and_heal() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut k, aid, ws_path) = setup_kernel(&tmp, true, TrustLevel::HumanAuthored);
        let auth_repo = k.authoritative_repo.clone();
        let wid = k.attempts[&aid].work_item_id;
        let recipe = VerificationRecipe::new(
            "/bin/sh",
            vec!["-c".to_string(), "test -f ok.txt".to_string()],
            Duration::from_secs(10),
            None,
        );
        k.set_work_item_recipe(wid, recipe).unwrap();

        let state = AppState::new(k, "tok".into(), 0, String::new(), "alice".into());
        // Case 1: commit a file that fails the recipe (`wrong.txt` without `ok.txt`)
        std::fs::write(ws_path.join("wrong.txt"), "hi\n").unwrap();
        let committed_fail = {
            let k = state.kernel.lock().await;
            k.commit_working_tree_if_dirty(&ws_path, "add wrong.txt")
                .unwrap()
        };
        assert!(committed_fail);
        let fail_res = run_preflight_gate(
            &state,
            aid,
            &ws_path,
            &auth_repo,
            "t",
            "mock",
            None,
            SandboxTier::NativeLightweight,
            PermissionPreset::ApproveForMe,
            committed_fail,
            outcome_to_value(TurnOutcome::Complete {
                kind: CompleteKind::CodeCandidate,
            }),
            None,
        )
        .await;
        if std::env::var_os("TOMO_VERIFY_SANDBOXED").is_some()
            && !ade_harness::seatbelt_can_apply()
        {
            eprintln!("SKIPPED(nested-seatbelt): run_preflight_gate_fetches_attempt_branch_and_reports_pass_and_heal");
            return;
        }
        assert!(!fail_res.was_cancelled);
        assert_eq!(fail_res.pending_heal, Some(PendingHeal::VerifyHeal));
        assert_eq!(
            value_to_outcome(fail_res.effective_outcome.as_ref()),
            Some(TurnOutcome::Continue)
        );
        assert!(fail_res
            .continue_prompt
            .as_deref()
            .unwrap_or("")
            .contains("self-heal round 1/3"));

        // Case 2: commit `ok.txt` and verify preflight actually runs and passes
        std::fs::write(ws_path.join("ok.txt"), "pass\n").unwrap();
        let committed_pass = {
            let k = state.kernel.lock().await;
            k.commit_working_tree_if_dirty(&ws_path, "add ok.txt")
                .unwrap()
        };
        assert!(committed_pass);
        let pass_res = run_preflight_gate(
            &state,
            aid,
            &ws_path,
            &auth_repo,
            "t",
            "mock",
            None,
            SandboxTier::NativeLightweight,
            PermissionPreset::ApproveForMe,
            committed_pass,
            outcome_to_value(TurnOutcome::Complete {
                kind: CompleteKind::CodeCandidate,
            }),
            None,
        )
        .await;
        assert!(!pass_res.was_cancelled);
        assert_eq!(pass_res.pending_heal, None);
        assert!(pass_res.cached_review.is_none());
        let meta = state.attempt_handoffs.read().await;
        assert_eq!(meta.get(&aid.0).and_then(|m| m.preflight.as_deref()), Some("passed"));
        assert_eq!(meta.get(&aid.0).map(|m| m.heal_round), Some(0));
    }
}
