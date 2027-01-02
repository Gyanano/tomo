//! Turn outcome resolution and human clarification questions (`docs/ade-spec.md` v2.2 B04/B24/B38).

use std::collections::BTreeMap;

use ade_policy::arbiter::{self, AuthenticatedHumanDecision, PolicyDecisionProof};
use ade_policy::{prove_complete_noncode, prove_continue_turn, ContinueFacts, NonCodeFacts};
use ade_proto::{
    decode_turn_outcome, ActionClass, ActionManifest, AnswerChoice, AskId, AskOption, AttemptId,
    AttemptState, AttentionKey, AttentionKind, AttentionRequired, AttentionScope, AttentionStatus,
    CompleteKind, CompletionKind, EffectPhase, EventEnvelope, KernelDomainEvent, OptionId,
    PolicyDecisionKind, Principal, TargetRef, TrustLevel, TurnDowngrade, TurnId, TurnOutcome,
    WaitReason, WorkItemId, WorkState, YieldTarget, MAX_ASK_QUESTION_BYTES,
};
use ade_workspace::{compute_working_tree_oid, git_stdout};
use ade_proto::GitOpClass;

use super::{bound_attention_note, AdmittedTurn, CapturedCandidate, Kernel};
use crate::error::KernelError;

/// Unanswered clarification question raised by an attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingQuestion {
    pub ask_id: AskId,
    pub attempt_id: AttemptId,
    pub question: String,
    pub options: Vec<AskOption>,
    pub recommended: Option<OptionId>,
    pub raised_at_ms: u64,
}

/// Replay-folded turn outcome and pending question state.
#[derive(Clone, Debug, Default)]
pub(super) struct TurnBook {
    pub(super) pending_questions: BTreeMap<AttemptId, PendingQuestion>,
    pub(super) answered_asks: BTreeMap<AskId, AnswerChoice>,
    pub(super) undelivered_answers: BTreeMap<AttemptId, Vec<(AskId, AnswerChoice)>>,
    pub(super) last_outcomes: BTreeMap<AttemptId, (TurnId, TurnOutcome, Option<TurnDowngrade>)>,
    pub(super) next_ask_id: u64,
}

struct AskHumanSpec {
    question: String,
    options: Vec<AskOption>,
    recommended: Option<OptionId>,
    downgrade: Option<TurnDowngrade>,
}

fn default_question(downgrade: TurnDowngrade, detail: &str) -> String {
    let label = match downgrade {
        TurnDowngrade::Undeclared => "The turn ended without declaring an outcome.",
        TurnDowngrade::Malformed => "The declared turn outcome was invalid.",
        TurnDowngrade::ProtectedPath => "Changes touched a protected path and require your decision.",
        TurnDowngrade::Tainted => "This attempt read untrusted external content and cannot run a policy action.",
        TurnDowngrade::BudgetExhausted => "Budget is exhausted; approve a top-up or decide how to proceed.",
        TurnDowngrade::UnknownEffect => "An external effect has an unknown outcome and must be reconciled.",
        TurnDowngrade::MultipleCandidates => "Multiple candidate attempts exist; choose which one to keep.",
        TurnDowngrade::GuardFailed => "The declared turn outcome did not satisfy its safety guards.",
    };
    let note = bound_attention_note(detail);
    let combined = if note.is_empty() {
        label.to_string()
    } else {
        format!("{label} {note}")
    };
    truncate_utf8(&combined, MAX_ASK_QUESTION_BYTES)
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn clarification_key(attempt_id: AttemptId, ask_id: AskId) -> AttentionKey {
    AttentionKey::new(
        AttentionScope::Attempt(attempt_id),
        AttentionKind::Clarification,
        ask_id.0.to_string(),
    )
}

impl Kernel {
    pub(super) fn fold_turns(&mut self, env: &EventEnvelope) {
        match &env.payload {
            KernelDomainEvent::TurnOutcomeResolved {
                turn_id,
                outcome,
                downgrade,
            } => {
                if let Some(aid) = env.attempt_id {
                    self.turns
                        .last_outcomes
                        .insert(aid, (*turn_id, outcome.clone(), *downgrade));
                }
            }
            KernelDomainEvent::AskRaised {
                ask_id,
                question,
                options,
                recommended,
            } => {
                self.turns.next_ask_id = self.turns.next_ask_id.max(ask_id.0);
                if let Some(aid) = env.attempt_id {
                    self.turns.pending_questions.insert(
                        aid,
                        PendingQuestion {
                            ask_id: *ask_id,
                            attempt_id: aid,
                            question: question.clone(),
                            options: options.clone(),
                            recommended: recommended.clone(),
                            raised_at_ms: env.timestamp_ms,
                        },
                    );
                }
            }
            KernelDomainEvent::HumanAnswered { ask_id, choice, .. } => {
                self.turns.next_ask_id = self.turns.next_ask_id.max(ask_id.0);
                self.turns.answered_asks.insert(*ask_id, choice.clone());
                if let Some(aid) = env.attempt_id {
                    if self
                        .turns
                        .pending_questions
                        .get(&aid)
                        .is_some_and(|q| q.ask_id == *ask_id)
                    {
                        self.turns.pending_questions.remove(&aid);
                    }
                    self.turns
                        .undelivered_answers
                        .entry(aid)
                        .or_default()
                        .push((*ask_id, choice.clone()));
                }
            }
            KernelDomainEvent::AttemptStateChanged {
                to: AttemptState::Executing,
                ..
            } => {
                if let Some(aid) = env.attempt_id {
                    self.turns.undelivered_answers.remove(&aid);
                }
            }
            _ => {}
        }
    }

    pub fn pending_question(&self, attempt_id: AttemptId) -> Option<&PendingQuestion> {
        self.turns.pending_questions.get(&attempt_id)
    }

    #[cfg(feature = "server")]
    pub(crate) fn answer_to(&self, ask: AskId) -> Option<&AnswerChoice> {
        self.turns.answered_asks.get(&ask)
    }

    /// Returns human answers recorded while the attempt was blocked from resuming.
    pub(crate) fn pending_undelivered_answers(
        &self,
        attempt_id: AttemptId,
    ) -> &[(AskId, AnswerChoice)] {
        self.turns
            .undelivered_answers
            .get(&attempt_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Formats saved undelivered human answers for prepending to the next resumed turn prompt.
    pub(crate) fn format_undelivered_answers(answers: &[(AskId, AnswerChoice)]) -> String {
        let mut lines = vec!["Previously recorded user answer(s) (not yet delivered):".to_string()];
        for (ask_id, choice) in answers {
            match choice {
                AnswerChoice::Option(opt_id) => {
                    lines.push(format!("- Ask #{}: selected option `{}`", ask_id.0, opt_id.0));
                }
                AnswerChoice::FreeText(text) => {
                    lines.push(format!("- Ask #{}: {}", ask_id.0, text.trim()));
                }
            }
        }
        lines.join("\n")
    }

    /// True when the clarification attention card for `(attempt_id, ask_id)` is still open.
    pub(crate) fn is_clarification_open(&self, attempt_id: AttemptId, ask_id: AskId) -> bool {
        let key = clarification_key(attempt_id, ask_id);
        self.attention_index.get(&key) == Some(&AttentionStatus::Open)
    }

    /// True when answering `ask_id` would resume `attempt_id` into `Executing`.
    pub(crate) fn will_resume_on_answer(&self, attempt_id: AttemptId, ask_id: AskId) -> bool {
        let Some(a) = self.attempts.get(&attempt_id) else {
            return false;
        };
        if a.state != AttemptState::WaitingHuman || a.state.is_terminal() {
            return false;
        }
        if !self
            .turns
            .pending_questions
            .get(&attempt_id)
            .is_some_and(|q| q.ask_id == ask_id)
        {
            return false;
        }
        let key = clarification_key(attempt_id, ask_id);
        if self.attention_index.get(&key) != Some(&AttentionStatus::Open) {
            return false;
        }
        if self.has_other_open_blocking_attention(attempt_id, &key) {
            return false;
        }
        if self
            .attempt_has_effect_phase(attempt_id, |p| p == EffectPhase::Unknown)
            .unwrap_or(true)
        {
            return false;
        }
        let kind = self.attempt_turn_kind(attempt_id);
        self.plan_turn(attempt_id, kind, false).is_ok()
    }

    fn turn_budget_notice(
        &mut self,
        attempt_id: AttemptId,
        wid: WorkItemId,
        summary: String,
        now_ms: u64,
    ) -> Option<EventEnvelope> {
        let scope = AttentionScope::Attempt(attempt_id);
        let kind = AttentionKind::BudgetExhausted;
        if self.open_attention_key(scope, kind, "").is_some() {
            return None;
        }
        let key = self.attention_key(scope, kind, "");
        Some(self.attempt_event(
            attempt_id,
            now_ms,
            KernelDomainEvent::AttentionRaised {
                attention: AttentionRequired {
                    key,
                    dedupe_key: format!("budget-exhausted:{}", attempt_id.0),
                    reason: WaitReason::BudgetExhausted,
                    blocking: true,
                    work_item_id: Some(wid),
                    attempt_id: Some(attempt_id),
                    request_id: None,
                    summary,
                    manifest_digest_hex: None,
                    protected_paths: Vec::new(),
                },
            },
        ))
    }

    fn effective_execution_trust(&self, attempt_id: AttemptId) -> Result<TrustLevel, KernelError> {
        let a = self
            .attempts
            .get(&attempt_id)
            .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
        let w = self
            .work_items
            .get(&a.work_item_id)
            .ok_or_else(|| KernelError::NotFound(format!("work item {}", a.work_item_id.0)))?;
        Ok(TrustLevel::min_trust(w.trust, a.execution_trust))
    }

    fn live_root_candidate_count(&self, wid: WorkItemId) -> usize {
        self.attempts
            .values()
            .filter(|s| s.work_item_id == wid && s.parent_attempt_id.is_none() && !s.state.is_terminal())
            .count()
    }

    fn attempt_has_effect_phase(
        &self,
        attempt_id: AttemptId,
        pred: impl Fn(EffectPhase) -> bool,
    ) -> Result<bool, KernelError> {
        Ok(self
            .wal
            .load_attempt_effects(attempt_id)?
            .into_iter()
            .any(|e| pred(e.phase)))
    }

    fn has_other_open_blocking_attention(
        &self,
        attempt_id: AttemptId,
        excluded: &AttentionKey,
    ) -> bool {
        let open_keys: Vec<AttentionKey> = self
            .open_attention_keys()
            .filter(|k| k.scope == AttentionScope::Attempt(attempt_id) && *k != excluded)
            .cloned()
            .collect();
        for key in open_keys {
            let blocking = self
                .event_log
                .iter()
                .rev()
                .find_map(|env| match &env.payload {
                    KernelDomainEvent::AttentionRaised { attention } if attention.key == key => {
                        Some(attention.blocking)
                    }
                    _ => None,
                })
                // Fail closed if the raising event is not found in the in-memory log.
                .unwrap_or(true);
            if blocking {
                return true;
            }
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_ask_human(
        &mut self,
        attempt_id: AttemptId,
        turn_id: TurnId,
        wid: WorkItemId,
        target_ref: &TargetRef,
        rev_from: u64,
        epoch: ade_proto::AttemptEpoch,
        spec: AskHumanSpec,
        now_ms: u64,
    ) -> Result<(TurnOutcome, Option<TurnDowngrade>), KernelError> {
        let ask_id = AskId(self.turns.next_ask_id.saturating_add(1));
        let outcome = TurnOutcome::AskHuman {
            question: spec.question.clone(),
            options: spec.options.clone(),
            recommended: spec.recommended.clone(),
        };
        let rev_to = rev_from + 1;
        let key = clarification_key(attempt_id, ask_id);
        let summary = truncate_utf8(
            &if spec.question.trim().is_empty() {
                format!("Clarification needed for attempt #{}", attempt_id.0)
            } else {
                spec.question.clone()
            },
            240,
        );
        let envs = vec![
            self.attempt_event(
                attempt_id,
                now_ms,
                KernelDomainEvent::TurnOutcomeResolved {
                    turn_id,
                    outcome: outcome.clone(),
                    downgrade: spec.downgrade,
                },
            ),
            self.attempt_event(
                attempt_id,
                now_ms,
                KernelDomainEvent::AskRaised {
                    ask_id,
                    question: spec.question,
                    options: spec.options,
                    recommended: spec.recommended,
                },
            ),
            self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_from,
                rev_to,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: AttemptState::Executing,
                    to: AttemptState::WaitingHuman,
                    epoch,
                    reason: Some(WaitReason::Clarification),
                },
            ),
            self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_to,
                rev_to,
                now_ms,
                KernelDomainEvent::AttentionRaised {
                    attention: AttentionRequired {
                        key,
                        dedupe_key: format!("clarification:{}:{}", attempt_id.0, ask_id.0),
                        reason: WaitReason::Clarification,
                        blocking: true,
                        work_item_id: Some(wid),
                        attempt_id: Some(attempt_id),
                        request_id: None,
                        summary,
                        manifest_digest_hex: None,
                        protected_paths: Vec::new(),
                    },
                },
            ),
        ];
        self.append_atomic(envs)?;
        if let Some(a) = self.attempts.get_mut(&attempt_id) {
            a.state = AttemptState::WaitingHuman;
            a.state_revision = rev_to;
        }
        self.sync_work_item_waiting_human(wid, attempt_id, now_ms)?;
        Ok((outcome, spec.downgrade))
    }

    #[allow(clippy::too_many_arguments)]
    fn downgrade_to_ask_human(
        &mut self,
        attempt_id: AttemptId,
        turn_id: TurnId,
        wid: WorkItemId,
        target_ref: &TargetRef,
        rev_from: u64,
        epoch: ade_proto::AttemptEpoch,
        downgrade: TurnDowngrade,
        detail: &str,
        now_ms: u64,
    ) -> Result<(TurnOutcome, Option<TurnDowngrade>), KernelError> {
        self.commit_ask_human(
            attempt_id,
            turn_id,
            wid,
            target_ref,
            rev_from,
            epoch,
            AskHumanSpec {
                question: default_question(downgrade, detail),
                options: Vec::new(),
                recommended: None,
                downgrade: Some(downgrade),
            },
            now_ms,
        )
    }

    fn check_noncode_conjuncts(
        &self,
        attempt_id: AttemptId,
        captured: &CapturedCandidate,
        execution_trust: TrustLevel,
        live_root_candidates: usize,
        has_unresolved_effect: bool,
    ) -> Result<(String, PolicyDecisionProof), (TurnDowngrade, String)> {
        if !captured.protected_hits.is_empty() {
            return Err((
                TurnDowngrade::ProtectedPath,
                format!("protected paths touched: {}", captured.protected_hits.join(", ")),
            ));
        }
        if execution_trust < TrustLevel::InternalDerived {
            return Err((
                TurnDowngrade::Tainted,
                "execution trust is below InternalDerived".to_string(),
            ));
        }
        if has_unresolved_effect {
            return Err((
                TurnDowngrade::UnknownEffect,
                "attempt has unresolved external effects".to_string(),
            ));
        }
        let a = self
            .attempts
            .get(&attempt_id)
            .ok_or_else(|| (TurnDowngrade::GuardFailed, "attempt not found".to_string()))?;
        let w = self
            .work_items
            .get(&captured.work_item_id)
            .ok_or_else(|| (TurnDowngrade::GuardFailed, "work item not found".to_string()))?;

        // M01: child attempts may never autonomously complete a work item.
        if a.parent_attempt_id.is_some() {
            return Err((
                TurnDowngrade::GuardFailed,
                "child worker attempt cannot complete a work item".to_string(),
            ));
        }
        // D05 / M04: single-candidate check (re-verified right before atomic winner commit).
        if live_root_candidates != 1 {
            return Err((
                TurnDowngrade::MultipleCandidates,
                format!("expected 1 candidate attempt, found {live_root_candidates}"),
            ));
        }
        if w.winner_attempt_id.is_some() || w.state.is_terminal() {
            return Err((
                TurnDowngrade::GuardFailed,
                "work item already has a winner or is terminal".to_string(),
            ));
        }
        if a.spec_revision != w.spec_revision {
            return Err((
                TurnDowngrade::GuardFailed,
                "attempt spec_revision drifted from work item".to_string(),
            ));
        }
        if self
            .open_merge_intents()
            .any(|i| i.work_item_id == w.id)
        {
            return Err((
                TurnDowngrade::GuardFailed,
                format!(
                    "work item {} has an unresolved merge intent requiring reconciliation",
                    w.id.0
                ),
            ));
        }
        if self
            .attempts
            .values()
            .any(|s| s.work_item_id == w.id && s.state == AttemptState::Integrating)
        {
            return Err((
                TurnDowngrade::GuardFailed,
                "a sibling attempt is currently integrating".to_string(),
            ));
        }
        if self
            .merge_queue
            .winner(w.id)
            .is_some_and(|existing| existing != attempt_id)
        {
            return Err((
                TurnDowngrade::GuardFailed,
                "merge queue already recorded another winner".to_string(),
            ));
        }
        if self
            .open_attention_keys()
            .any(|k| k.scope == AttentionScope::Attempt(attempt_id))
        {
            return Err((
                TurnDowngrade::GuardFailed,
                "attempt has open attention items".to_string(),
            ));
        }

        let ws_path = self.workspaces.path(captured.workspace_id).ok_or_else(|| {
            (
                TurnDowngrade::GuardFailed,
                "attempt workspace path is unavailable".to_string(),
            )
        })?;
        let auth_base_tree = git_stdout(
            &self.authoritative_repo,
            GitOpClass::ReadOnly,
            &[
                "--no-replace-objects",
                "rev-parse",
                &format!("{}^{{tree}}", captured.base_oid),
            ],
        )
        .map(|s| s.trim().to_string())
        .map_err(|e| {
            (
                TurnDowngrade::GuardFailed,
                format!("failed to resolve authoritative base tree: {e}"),
            )
        })?;

        // M02: live working tree and untracked/uncommitted status must match authoritative base.
        let status = git_stdout(
            ws_path,
            GitOpClass::ReadOnly,
            &["status", "--porcelain=v1", "-z", "-uall"],
        )
        .map_err(|e| {
            (
                TurnDowngrade::GuardFailed,
                format!("failed to check workspace cleanliness: {e}"),
            )
        })?;
        let clean_snapshot = status.is_empty();
        let live_tree = compute_working_tree_oid(ws_path).map_err(|e| {
            (
                TurnDowngrade::GuardFailed,
                format!("failed to compute live tree oid: {e}"),
            )
        })?;
        if !clean_snapshot || live_tree != auth_base_tree || captured.fetched.tree_oid != auth_base_tree {
            return Err((
                TurnDowngrade::GuardFailed,
                format!(
                    "non-code completion requires clean empty diff (clean={clean_snapshot}, base={auth_base_tree}, live={live_tree}, candidate={})",
                    captured.fetched.tree_oid
                ),
            ));
        }

        let facts = NonCodeFacts {
            attempt_id,
            work_item_id: captured.work_item_id,
            repo_instance_id: self.repo_instance_id.0.clone(),
            is_root_attempt: a.parent_attempt_id.is_none(),
            execution_trust,
            base_tree_oid: auth_base_tree.clone(),
            candidate_tree_oid: captured.fetched.tree_oid.clone(),
            workspace_generation: self.workspaces.generation(captured.workspace_id).unwrap_or(0),
            attempt_revision: captured.rev_from,
            clean_snapshot,
            single_candidate: live_root_candidates == 1,
            protected_path_hit: !captured.protected_hits.is_empty(),
            has_unknown_effect: has_unresolved_effect,
        };
        let proof = prove_complete_noncode(&self.policy, &facts)
            .map_err(|e| (TurnDowngrade::GuardFailed, e.to_string()))?;
        Ok((auth_base_tree, proof))
    }

    fn build_continue_facts(
        &self,
        attempt_id: AttemptId,
        budget_reserved: bool,
        protected_path_hit: bool,
        has_unknown_effect: bool,
        multiple_candidates: bool,
    ) -> Result<ContinueFacts, KernelError> {
        let execution_trust = self.effective_execution_trust(attempt_id)?;
        Ok(ContinueFacts {
            attempt_id,
            repo_instance_id: self.repo_instance_id.0.clone(),
            execution_trust,
            budget_reserved,
            protected_path_hit,
            has_unknown_effect,
            multiple_candidates,
        })
    }

    /// Charges root budget and enforces `prove_continue_turn` for an autonomous follow-up turn.
    pub fn admit_continue_turn(
        &mut self,
        attempt_id: AttemptId,
        now_ms: u64,
    ) -> Result<AdmittedTurn, KernelError> {
        self.ensure_not_interrupted(attempt_id)?;
        let (wid, state, protected_hits) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            let hits = a
                .pending_manifest
                .as_ref()
                .map(|m| ade_policy::find_protected_paths(&m.affected_paths, self.policy.protected_paths()))
                .unwrap_or_default();
            (a.work_item_id, a.state, hits)
        };
        if state != AttemptState::Executing {
            return Err(KernelError::InvalidState(format!(
                "attempt {} must be Executing to continue (is {:?})",
                attempt_id.0, state
            )));
        }
        let has_unknown_effect =
            self.attempt_has_effect_phase(attempt_id, |p| p == EffectPhase::Unknown)?;
        let multiple_candidates = self.live_root_candidate_count(wid) > 1;
        let kind = self.attempt_turn_kind(attempt_id);
        let amount = match self.plan_turn(attempt_id, kind, true) {
            Ok(amount) => amount,
            Err(e) => return Err(self.refuse_turn(attempt_id, e, now_ms)),
        };
        let facts = self.build_continue_facts(
            attempt_id,
            true,
            !protected_hits.is_empty(),
            has_unknown_effect,
            multiple_candidates,
        )?;
        let _proof = prove_continue_turn(&self.policy, &facts)?;
        let id = self.budget.next_reservation_id();
        let envs = vec![self.reservation_event(attempt_id, kind, true, amount, now_ms)];
        self.append_atomic(envs)?;
        self.budget.mark_started(wid, id);
        Ok(AdmittedTurn {
            reservation_id: id,
            wall_ms: amount.active_wall_ms,
        })
    }

    /// Resolves a model-declared turn outcome (`docs/ade-spec.md` v2.2 B04/B24, T1.5).
    ///
    /// Order: snapshot (`capture_candidate`) -> 5 mandatory `AskHuman` guards -> declared branch.
    /// Never reads `AutonomyGrant.text` or clarification free text.
    pub fn resolve_turn_outcome(
        &mut self,
        attempt_id: AttemptId,
        turn_id: TurnId,
        raw_outcome: Option<serde_json::Value>,
        now_ms: u64,
    ) -> Result<(TurnOutcome, Option<TurnDowngrade>), KernelError> {
        self.ensure_not_interrupted(attempt_id)?;
        // Step 1: snapshot candidate state (persists DiffUpdated and checks Executing + workspace).
        let captured = self.capture_candidate(attempt_id, now_ms)?;
        let wid = captured.work_item_id;
        let target_ref = captured.target_ref.clone();
        let rev_from = captured.rev_from;
        let epoch = captured.epoch;

        // Decode declared outcome strictly (no truncation).
        let (decoded, decode_err) = match raw_outcome {
            None => (None, Some((TurnDowngrade::Undeclared, String::new()))),
            Some(v) => match decode_turn_outcome(v) {
                Ok(o) => (Some(o), None),
                Err(e) => (None, Some((TurnDowngrade::Malformed, e))),
            },
        };

        // Step 2: evaluate the 5 mandatory AskHuman guards (never reads soft preferences).
        let protected_hit = !captured.protected_hits.is_empty();
        let has_unknown_effect =
            self.attempt_has_effect_phase(attempt_id, |p| p == EffectPhase::Unknown)?;
        let has_unresolved_effect = self.attempt_has_effect_phase(attempt_id, |p| {
            matches!(p, EffectPhase::Intent | EffectPhase::Dispatching | EffectPhase::Unknown)
        })?;
        let live_root_candidates = self.live_root_candidate_count(wid);
        let multiple_candidates = live_root_candidates > 1;
        let execution_trust = self.effective_execution_trust(attempt_id)?;
        let is_tainted = execution_trust == TrustLevel::UntrustedExternal;
        let has_pending_policy_action = self
            .attempts
            .get(&attempt_id)
            .and_then(|a| a.pending_manifest.as_ref())
            .is_some();
        let is_policy_declared = matches!(
            decoded,
            Some(TurnOutcome::Complete { kind: CompleteKind::NonCode } | TurnOutcome::Continue)
        );
        let continue_budget_plan = if matches!(decoded, Some(TurnOutcome::Continue)) {
            Some(self.plan_turn(attempt_id, self.attempt_turn_kind(attempt_id), true))
        } else {
            None
        };
        let budget_exhausted = matches!(
            continue_budget_plan,
            Some(Err(KernelError::BudgetExhausted { .. }))
        );

        let mandatory_guard: Option<(TurnDowngrade, String)> = if protected_hit {
            Some((
                TurnDowngrade::ProtectedPath,
                format!("protected paths touched: {}", captured.protected_hits.join(", ")),
            ))
        } else if is_tainted && (is_policy_declared || has_pending_policy_action) {
            Some((
                TurnDowngrade::Tainted,
                "attempt execution trust is UntrustedExternal".to_string(),
            ))
        } else if has_unknown_effect {
            Some((
                TurnDowngrade::UnknownEffect,
                "attempt has an effect in Unknown phase".to_string(),
            ))
        } else if multiple_candidates {
            Some((
                TurnDowngrade::MultipleCandidates,
                format!("{live_root_candidates} candidate attempts exist for work item #{}", wid.0),
            ))
        } else if budget_exhausted {
            Some((
                TurnDowngrade::BudgetExhausted,
                continue_budget_plan
                    .as_ref()
                    .and_then(|r| r.as_ref().err())
                    .map(|e| e.to_string())
                    .unwrap_or_default(),
            ))
        } else {
            None
        };

        // If a mandatory guard fired, force human decision regardless of declared branch.
        if let Some((dg, detail)) = mandatory_guard {
            if dg == TurnDowngrade::ProtectedPath {
                let note = match decoded {
                    Some(TurnOutcome::AskHuman { question, .. }) => question,
                    _ => default_question(dg, &detail),
                };
                let ask_outcome = TurnOutcome::AskHuman {
                    question: note.clone(),
                    options: Vec::new(),
                    recommended: None,
                };
                let policy_deps = self.action_policy_deps(attempt_id)?;
                let req_id = self.next_request_id();
                let lease_gen = self.workspaces.generation(captured.workspace_id).unwrap_or(1);
                let manifest = ActionManifest {
                    request_id: req_id,
                    attempt_id,
                    attempt_epoch: epoch,
                    lease_generation: lease_gen,
                    action_class: ActionClass::ProtectedPathWrite,
                    exe_path: "tomo-driver".to_string(),
                    exe_digest: [0; 32],
                    argv: vec!["candidate-review".to_string(), captured.branch.clone()],
                    cwd_rel: ".".to_string(),
                    env_hash: [0; 32],
                    tree_oid: captured.fetched.tree_oid.clone(),
                    target_resource: target_ref.0.clone(),
                    expected_old: Some(captured.base_oid.clone()),
                    policy_deps,
                    affected_paths: captured.protected_hits.clone(),
                    identity: Default::default(),
                };
                let resolved_ev = self.attempt_event(
                    attempt_id,
                    now_ms,
                    KernelDomainEvent::TurnOutcomeResolved {
                        turn_id,
                        outcome: ask_outcome.clone(),
                        downgrade: Some(TurnDowngrade::ProtectedPath),
                    },
                );
                self.emit(resolved_ev)?;
                let _ = self.request_action_with_note(
                    attempt_id,
                    manifest,
                    Some(bound_attention_note(&note)),
                    now_ms,
                )?;
                self.sync_work_item_waiting_human(wid, attempt_id, now_ms)?;
                return Ok((ask_outcome, Some(TurnDowngrade::ProtectedPath)));
            }
            if let Some(TurnOutcome::AskHuman {
                question,
                options,
                recommended,
            }) = decoded
            {
                return self.commit_ask_human(
                    attempt_id,
                    turn_id,
                    wid,
                    &target_ref,
                    rev_from,
                    epoch,
                    AskHumanSpec {
                        question,
                        options,
                        recommended,
                        downgrade: Some(dg),
                    },
                    now_ms,
                );
            }
            return self.downgrade_to_ask_human(
                attempt_id,
                turn_id,
                wid,
                &target_ref,
                rev_from,
                epoch,
                dg,
                &detail,
                now_ms,
            );
        }

        let Some(outcome) = decoded else {
            let (dg, detail) = decode_err.unwrap_or((TurnDowngrade::Undeclared, String::new()));
            return self.downgrade_to_ask_human(
                attempt_id,
                turn_id,
                wid,
                &target_ref,
                rev_from,
                epoch,
                dg,
                &detail,
                now_ms,
            );
        };

        // Step 3: execute declared branch.
        match outcome {
            TurnOutcome::AskHuman {
                question,
                options,
                recommended,
            } => self.commit_ask_human(
                attempt_id,
                turn_id,
                wid,
                &target_ref,
                rev_from,
                epoch,
                AskHumanSpec {
                    question,
                    options,
                    recommended,
                    downgrade: None,
                },
                now_ms,
            ),
            TurnOutcome::Complete {
                kind: CompleteKind::NonCode,
            } => {
                let (auth_base_tree, _proof) = match self.check_noncode_conjuncts(
                    attempt_id,
                    &captured,
                    execution_trust,
                    live_root_candidates,
                    has_unresolved_effect,
                ) {
                    Ok(ok) => ok,
                    Err((dg, detail)) => {
                        return self.downgrade_to_ask_human(
                            attempt_id,
                            turn_id,
                            wid,
                            &target_ref,
                            rev_from,
                            epoch,
                            dg,
                            &detail,
                            now_ms,
                        );
                    }
                };

                let work_from = self.work_items[&wid].state;
                let summary = format!(
                    "autonomous non-code completion for attempt #{}",
                    attempt_id.0
                );
                let tx_id = self.next_seq;
                let mut envs = vec![
                    self.attempt_event(
                        attempt_id,
                        now_ms,
                        KernelDomainEvent::TurnOutcomeResolved {
                            turn_id,
                            outcome: outcome.clone(),
                            downgrade: None,
                        },
                    ),
                    self.build_envelope(
                        Principal::Policy(PolicyDecisionKind::CompleteNonCode),
                        Some(target_ref.clone()),
                        Some(wid),
                        Some(attempt_id),
                        rev_from,
                        rev_from + 1,
                        now_ms,
                        KernelDomainEvent::NonCodeDecisionAdopted {
                            winner_attempt_id: attempt_id,
                            base_tree_oid: auth_base_tree,
                            candidate_tree_oid: captured.fetched.tree_oid.clone(),
                            completion_kind: CompletionKind::NonCodeDecision,
                            decision_summary: summary,
                        },
                    ),
                    self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(wid),
                        None,
                        1,
                        2,
                        now_ms,
                        KernelDomainEvent::WorkStateChanged {
                            from: work_from,
                            to: WorkState::Succeeded,
                            winner_attempt_id: Some(attempt_id),
                        },
                    ),
                ];

                let now_runnable: Vec<(WorkItemId, TargetRef)> = self
                    .work_items
                    .values()
                    .filter(|w| {
                        w.state == WorkState::Blocked
                            && w.dependencies.iter().all(|d| {
                                *d == wid
                                    || self
                                        .work_items
                                        .get(d)
                                        .is_some_and(|dw| dw.state == WorkState::Succeeded)
                            })
                    })
                    .map(|w| (w.id, w.target_ref.clone()))
                    .collect();
                for (rid, rtgt) in &now_runnable {
                    envs.push(self.build_envelope(
                        Principal::Kernel,
                        Some(rtgt.clone()),
                        Some(*rid),
                        None,
                        1,
                        2,
                        now_ms,
                        KernelDomainEvent::WorkStateChanged {
                            from: WorkState::Blocked,
                            to: WorkState::Runnable,
                            winner_attempt_id: None,
                        },
                    ));
                }

                for env in &mut envs {
                    env.transaction_id = tx_id;
                }
                self.wal
                    .append_events_and_clear_attentions_atomic(&envs, &[attempt_id.0])?;
                self.merge_queue.record_adopted_winner(wid, attempt_id)?;
                for env in envs {
                    self.record_already_persisted(env);
                }

                if let Some(a) = self.attempts.get_mut(&attempt_id) {
                    a.state = AttemptState::Integrated;
                    a.state_revision = rev_from + 1;
                }
                if let Some(lease) = self.active_leases.remove(&attempt_id) {
                    let _ = self.workspaces.release_to_retained(lease);
                }
                if let Some(w) = self.work_items.get_mut(&wid) {
                    w.state = WorkState::Succeeded;
                    w.winner_attempt_id = Some(attempt_id);
                    w.completion_kind = Some(CompletionKind::NonCodeDecision);
                }
                for (rid, _) in now_runnable {
                    if let Some(rw) = self.work_items.get_mut(&rid) {
                        rw.state = WorkState::Runnable;
                    }
                }
                Ok((outcome, None))
            }
            TurnOutcome::Complete {
                kind: CompleteKind::CodeCandidate,
            } => {
                let rev_to = rev_from + 1;
                let envs = vec![
                    self.attempt_event(
                        attempt_id,
                        now_ms,
                        KernelDomainEvent::TurnOutcomeResolved {
                            turn_id,
                            outcome: outcome.clone(),
                            downgrade: None,
                        },
                    ),
                    self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(wid),
                        Some(attempt_id),
                        rev_from,
                        rev_to,
                        now_ms,
                        KernelDomainEvent::AttemptStateChanged {
                            from: AttemptState::Executing,
                            to: AttemptState::WaitingHuman,
                            epoch,
                            reason: Some(WaitReason::Approval),
                        },
                    ),
                    self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(wid),
                        Some(attempt_id),
                        rev_to,
                        rev_to,
                        now_ms,
                        KernelDomainEvent::AttentionRaised {
                            attention: AttentionRequired {
                                key: self.attention_key(
                                    AttentionScope::Attempt(attempt_id),
                                    AttentionKind::ReviewReady,
                                    "",
                                ),
                                dedupe_key: format!("review-ready:{}", attempt_id.0),
                                reason: WaitReason::Approval,
                                blocking: false,
                                work_item_id: Some(wid),
                                attempt_id: Some(attempt_id),
                                request_id: None,
                                summary: format!(
                                    "Ready for review & merge ({} changed file(s))",
                                    captured.fetched.changed_paths.len()
                                ),
                                manifest_digest_hex: None,
                                protected_paths: Vec::new(),
                            },
                        },
                    ),
                ];
                self.append_atomic(envs)?;
                if let Some(a) = self.attempts.get_mut(&attempt_id) {
                    a.state = AttemptState::WaitingHuman;
                    a.state_revision = rev_to;
                }
                self.sync_work_item_waiting_human(wid, attempt_id, now_ms)?;
                Ok((outcome, None))
            }
            TurnOutcome::Continue => {
                let kind = self.attempt_turn_kind(attempt_id);
                let amount = match continue_budget_plan
                    .unwrap_or_else(|| self.plan_turn(attempt_id, kind, true))
                {
                    Ok(amount) => amount,
                    Err(e) => {
                        return self.downgrade_to_ask_human(
                            attempt_id,
                            turn_id,
                            wid,
                            &target_ref,
                            rev_from,
                            epoch,
                            TurnDowngrade::BudgetExhausted,
                            &e.to_string(),
                            now_ms,
                        );
                    }
                };
                let facts = self.build_continue_facts(
                    attempt_id,
                    true,
                    protected_hit,
                    has_unknown_effect,
                    multiple_candidates,
                )?;
                let _proof = match prove_continue_turn(&self.policy, &facts) {
                    Ok(proof) => proof,
                    Err(e) => {
                        return self.downgrade_to_ask_human(
                            attempt_id,
                            turn_id,
                            wid,
                            &target_ref,
                            rev_from,
                            epoch,
                            TurnDowngrade::GuardFailed,
                            &e.to_string(),
                            now_ms,
                        );
                    }
                };
                let res_id = self.budget.next_reservation_id();
                let envs = vec![
                    self.attempt_event(
                        attempt_id,
                        now_ms,
                        KernelDomainEvent::TurnOutcomeResolved {
                            turn_id,
                            outcome: outcome.clone(),
                            downgrade: None,
                        },
                    ),
                    self.reservation_event(attempt_id, kind, true, amount, now_ms),
                ];
                self.append_atomic(envs)?;
                self.budget.mark_started(wid, res_id);
                Ok((outcome, None))
            }
            TurnOutcome::Yield { waiting_on } => {
                let has_wait_object = match waiting_on {
                    YieldTarget::Children => self
                        .attempts
                        .values()
                        .any(|c| c.parent_attempt_id == Some(attempt_id) && !c.state.is_terminal()),
                    YieldTarget::Teammate => self
                        .delegation
                        .consults
                        .values()
                        .any(|c| c.asker_attempt_id == attempt_id && !c.finished),
                };
                if !has_wait_object {
                    return self.downgrade_to_ask_human(
                        attempt_id,
                        turn_id,
                        wid,
                        &target_ref,
                        rev_from,
                        epoch,
                        TurnDowngrade::GuardFailed,
                        &format!("no active wait target for Yield({waiting_on:?})"),
                        now_ms,
                    );
                }
                let rev_to = rev_from + 1;
                let envs = vec![
                    self.attempt_event(
                        attempt_id,
                        now_ms,
                        KernelDomainEvent::TurnOutcomeResolved {
                            turn_id,
                            outcome: outcome.clone(),
                            downgrade: None,
                        },
                    ),
                    self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(wid),
                        Some(attempt_id),
                        rev_from,
                        rev_to,
                        now_ms,
                        KernelDomainEvent::AttemptStateChanged {
                            from: AttemptState::Executing,
                            to: AttemptState::WaitingChildren,
                            epoch,
                            reason: None,
                        },
                    ),
                ];
                self.append_atomic(envs)?;
                if let Some(a) = self.attempts.get_mut(&attempt_id) {
                    a.state = AttemptState::WaitingChildren;
                    a.state_revision = rev_to;
                }
                Ok((outcome, None))
            }
        }
    }

    /// Records a human answer to an open clarification card (`docs/ade-spec.md` v2.2 B38).
    ///
    /// Never reuses `resume_attempt_for_followup*`, never raises asker `ExecutionTrust`,
    /// never alters authorization state, and closes only the matching `Clarification` attention.
    pub fn answer_question(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::AnswerQuestion>,
        terms: arbiter::AnswerQuestion,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let human = self.admit_human(&decision, &terms)?;
        self.ensure_not_interrupted(terms.attempt_id)?;

        if self.turns.answered_asks.contains_key(&terms.ask_id) {
            return Err(KernelError::InvalidState(format!(
                "question {} was already answered",
                terms.ask_id.0
            )));
        }
        let pending = self
            .turns
            .pending_questions
            .get(&terms.attempt_id)
            .cloned()
            .filter(|q| q.ask_id == terms.ask_id)
            .ok_or_else(|| {
                KernelError::InvalidState(format!(
                    "attempt {} does not have open question {}",
                    terms.attempt_id.0, terms.ask_id.0
                ))
            })?;

        let key = clarification_key(terms.attempt_id, terms.ask_id);
        if self.attention_index.get(&key) != Some(&AttentionStatus::Open) {
            return Err(KernelError::InvalidState(format!(
                "clarification attention for ask {} on attempt {} is not open",
                terms.ask_id.0, terms.attempt_id.0
            )));
        }

        let (wid, target_ref, rev_from, epoch, state, work_state) = {
            let a = self
                .attempts
                .get(&terms.attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", terms.attempt_id.0)))?;
            if a.state.is_terminal() {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} is terminal",
                    terms.attempt_id.0
                )));
            }
            let w = self
                .work_items
                .get(&a.work_item_id)
                .ok_or_else(|| KernelError::NotFound(format!("work item {}", a.work_item_id.0)))?;
            (w.id, w.target_ref.clone(), a.state_revision, a.epoch, a.state, w.state)
        };

        let asker_trust = self.effective_execution_trust(terms.attempt_id)?;
        let answer_trust = match &terms.choice {
            AnswerChoice::Option(opt_id) => {
                if !pending.options.iter().any(|o| o.id == *opt_id) {
                    return Err(KernelError::InvalidState(format!(
                        "option '{}' does not exist on question {}",
                        opt_id.0, terms.ask_id.0
                    )));
                }
                TrustLevel::min_trust(TrustLevel::HumanAuthored, asker_trust)
            }
            AnswerChoice::FreeText(text) => {
                if text.trim().is_empty() {
                    return Err(KernelError::InvalidState(
                        "free-text answer must not be empty".to_string(),
                    ));
                }
                if text.len() > MAX_ASK_QUESTION_BYTES {
                    return Err(KernelError::InvalidState(format!(
                        "free-text answer exceeds {MAX_ASK_QUESTION_BYTES} bytes"
                    )));
                }
                TrustLevel::HumanAuthored
            }
        };

        let other_blocking = self.has_other_open_blocking_attention(terms.attempt_id, &key);
        let has_unknown_effect =
            self.attempt_has_effect_phase(terms.attempt_id, |p| p == EffectPhase::Unknown)?;
        let can_resume =
            state == AttemptState::WaitingHuman && !other_blocking && !has_unknown_effect;
        let (next_turn_budget, budget_refusal) = if can_resume {
            let kind = self.attempt_turn_kind(terms.attempt_id);
            match self.plan_turn(terms.attempt_id, kind, false) {
                Ok(amt) => (Some((kind, amt)), None),
                Err(e @ KernelError::BudgetExhausted { .. }) => (None, Some(e)),
                Err(e) => return Err(e),
            }
        } else {
            (None, None)
        };
        let moves_to_executing = next_turn_budget.is_some();

        let mut envs = vec![
            self.build_envelope(
                human,
                Some(target_ref.clone()),
                Some(wid),
                Some(terms.attempt_id),
                rev_from,
                rev_from,
                now_ms,
                KernelDomainEvent::HumanAnswered {
                    ask_id: terms.ask_id,
                    choice: terms.choice,
                    answer_trust,
                },
            ),
            self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(terms.attempt_id),
                rev_from,
                rev_from,
                now_ms,
                KernelDomainEvent::AttentionResolved {
                    key,
                    resolution: "answered".to_string(),
                },
            ),
        ];

        if let Some((kind, amount)) = next_turn_budget {
            let rev_to = rev_from + 1;
            envs.push(self.reservation_event(terms.attempt_id, kind, false, amount, now_ms));
            envs.push(self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(terms.attempt_id),
                rev_from,
                rev_to,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: AttemptState::WaitingHuman,
                    to: AttemptState::Executing,
                    epoch,
                    reason: None,
                },
            ));
            if work_state == WorkState::WaitingHuman {
                envs.push(self.build_envelope(
                    Principal::Kernel,
                    Some(target_ref),
                    Some(wid),
                    Some(terms.attempt_id),
                    1,
                    2,
                    now_ms,
                    KernelDomainEvent::WorkStateChanged {
                        from: WorkState::WaitingHuman,
                        to: WorkState::Running,
                        winner_attempt_id: None,
                    },
                ));
            }
        } else if let Some(refusal) = budget_refusal {
            if let Some(notice) =
                self.turn_budget_notice(terms.attempt_id, wid, refusal.to_string(), now_ms)
            {
                envs.push(notice);
            }
        }

        self.append_atomic(envs)?;

        if moves_to_executing {
            if let Some(a) = self.attempts.get_mut(&terms.attempt_id) {
                a.state = AttemptState::Executing;
                a.state_revision = rev_from + 1;
            }
            if work_state == WorkState::WaitingHuman {
                if let Some(w) = self.work_items.get_mut(&wid) {
                    w.state = WorkState::Running;
                }
            }
        }
        Ok(())
    }
}
