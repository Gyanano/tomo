//! Interruption, resume and abandonment of attempts (`docs/ade-spec.md` v2.2 §3 Domain 8 B39,
//! B10, B15, T5.2). No branch here depends on which Bot asks or on why the attempt stopped.

use ade_policy::{
    arbiter::PolicyTarget, authorize_owner, authorize_self_triage, check_resume_pace, owns,
    resume_not_before, CallerAttempt, DispatchOriginFacts, InterruptionBinding, OwnerFacts,
    TargetFacts, MAX_RESUMES,
};
use ade_proto::{
    ActorToolCaller, ArtifactId, InterruptedWorkspace, InterruptionEffects, InterruptionFact,
    InterruptionId, InterruptionObservation, InterruptionReason, PolicyDecisionKind,
    ResumeAuthority, ResumeRejection,
};

use super::*;

/// Why a turn ended without a result, as the adapter saw it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterruptionCause {
    pub reason: InterruptionReason,
    pub exit_status: Option<i32>,
    /// Relative to the interruption.
    pub retry_after_ms: Option<u64>,
    /// Untrusted text. Stored as an artifact, never in an event.
    pub raw_cause: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterruptOutcome {
    Interrupted(InterruptionId),
    /// The process may still run or the scene could not be saved, so nothing was released.
    Quarantined,
    /// The attempt had already ended, or already waits because of an interruption.
    Unchanged,
}

/// Exact interruption a command refers to. A command that arrives twice finds a different one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InterruptionTarget {
    pub attempt_id: AttemptId,
    pub interruption_id: InterruptionId,
    pub attempt_epoch: AttemptEpoch,
}

/// Who asks to resume or abandon. `C` is the arbiter command a human must have sent for it.
pub enum ResumeRequester<C: ArbiterCommand> {
    Human(AuthenticatedHumanDecision<C>),
    /// A running attempt. Identity and Bot come from its bridge session.
    OwnerAttempt {
        caller: ActorToolCaller,
        bot: Option<BotId>,
    },
    /// The chat turn of a Bot that answers `message`. The human sent a message, not a resume
    /// command, so the resulting events are never attributed to them.
    OwnerMessage {
        decision: AuthenticatedHumanDecision<arbiter::MessageBot>,
        message: arbiter::MessageBot,
    },
    /// The attempt's own Bot, after the backoff.
    SelfTriage,
}

/// Text added to the resumed turn. Trust given here can only be lowered further by the kernel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumeNote {
    pub text: String,
    pub trust: TrustLevel,
}

/// One admitted and paid turn in the preserved workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumedTurn {
    pub workspace_id: WorkspaceId,
    pub workspace_path: PathBuf,
    pub turn_id: u32,
    pub fact: InterruptionFact,
}

struct Authorized {
    actor: ActorStamp,
    authority: ResumeAuthority,
    /// Trust limit for text written by the requester. `None` for a human.
    note_ceiling: Option<TrustLevel>,
}

/// True if a turn that ended with `tree` changed something since the turn before it.
pub(super) fn turn_progressed(a: &AttemptRecord, tree: Option<&str>, new_deliverable: bool) -> bool {
    new_deliverable
        || matches!((a.last_turn_tree.as_deref(), tree), (Some(prev), Some(now)) if prev != now)
}

impl Kernel {
    /// The open interruption of an attempt.
    pub fn current_interruption(&self, attempt_id: AttemptId) -> Option<&InterruptionFact> {
        self.attempts
            .get(&attempt_id)
            .filter(|a| a.state == AttemptState::WaitingHuman)
            .and_then(|a| a.interruption.as_ref())
    }

    /// Every entry that would move an interrupted attempt without a resume calls this first.
    pub(super) fn ensure_not_interrupted(&self, attempt_id: AttemptId) -> Result<(), KernelError> {
        match self.current_interruption(attempt_id) {
            None => Ok(()),
            Some(f) => Err(KernelError::InvalidState(format!(
                "attempt {} is interrupted (interruption {}); resume or abandon it first",
                attempt_id.0, f.interruption_id.0
            ))),
        }
    }

    /// Stops an attempt whose driver ended without a result: settles the turn, saves the working
    /// tree, returns the slot and raises one inbox notice, all in one transaction. No other
    /// attempt changes (T5.2 b). `turn` is the reservation and usage of the turn that ended.
    pub fn interrupt_attempt(
        &mut self,
        attempt_id: AttemptId,
        cause: InterruptionCause,
        turn: Option<(u64, TurnUsage)>,
        process_stopped: bool,
        now_ms: u64,
    ) -> Result<InterruptOutcome, KernelError> {
        let a = self
            .attempts
            .get(&attempt_id)
            .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
        if a.state.is_terminal() || self.current_interruption(attempt_id).is_some() {
            return Ok(InterruptOutcome::Unchanged);
        }
        if !matches!(
            a.state,
            AttemptState::Executing | AttemptState::Cooldown | AttemptState::Recovering
        ) {
            return Err(KernelError::InvalidState(format!(
                "attempt {} cannot be interrupted from state {:?}",
                attempt_id.0, a.state
            )));
        }
        let (from_state, rev, epoch, wid) = (a.state, a.state_revision, a.epoch, a.work_item_id);
        let (turns_used, session_ref) = (a.turns_used, a.session_ref.clone());
        let Some(ws_id) = a.workspace_id else {
            return Err(KernelError::InvalidState(format!(
                "attempt {} has no workspace to preserve",
                attempt_id.0
            )));
        };
        if !process_stopped {
            let why = "its process could not be confirmed stopped";
            return self.quarantine_attempt(attempt_id, ws_id, why, now_ms);
        }
        let id = InterruptionId(self.next_interruption_id);
        let snapshot = match self
            .workspaces
            .snapshot_interrupted(ws_id, id, &self.private_integration)
        {
            Ok(s) => s,
            Err(e) => {
                tracing::error!(attempt_id = attempt_id.0, error = %e, "cannot save interrupted workspace");
                let why = "its working tree could not be saved";
                return self.quarantine_attempt(attempt_id, ws_id, why, now_ms);
            }
        };
        self.next_interruption_id += 1;

        let settled = self.settlement_of_ended_turns(attempt_id, turn, &snapshot.tree_oid, now_ms);
        let mut budget = self.budget.clone();
        for env in &settled {
            budget.apply(env);
        }
        let a = &self.attempts[&attempt_id];
        let resume_count = if turn_progressed(a, Some(&snapshot.tree_oid), a.published_since_settle) {
            0
        } else {
            a.resume_count
        };
        let mut effects = InterruptionEffects::default();
        for e in self.wal.load_attempt_effects(attempt_id)? {
            match e.phase {
                EffectPhase::Intent => effects.intent.push(e.effect_id),
                EffectPhase::Dispatching => effects.dispatching.push(e.effect_id),
                EffectPhase::Unknown => effects.unknown.push(e.effect_id),
                EffectPhase::Committed => effects.committed.push(e.effect_id),
                EffectPhase::FailedProven | EffectPhase::CancelledBeforeDispatch => {}
            }
        }
        let raw_cause = bound_attention_note(&cause.raw_cause);
        let raw_cause_digest: [u8; 32] = Sha256::digest(raw_cause.as_bytes()).into();
        // Content-addressed, so storing the same text again cannot conflict.
        let evidence_ref = ArtifactRef {
            id: ArtifactId(format!("interruption-cause-{}", hex::encode(raw_cause_digest))),
            version: 1,
            content_hash: raw_cause_digest,
        };
        let evidence_kind = "interruption_cause";
        let (evidence_trust, quarantined) = self.wal.publish_artifact(
            &evidence_ref,
            evidence_kind,
            &Principal::Kernel,
            &[],
            &raw_cause,
            TrustLevel::UntrustedExternal,
        )?;
        let generation = self.workspaces.generation(ws_id).unwrap_or(0);
        let fact = InterruptionFact {
            interruption_id: id,
            attempt_id,
            attempt_epoch: epoch,
            turn_id: TurnId(u64::from(turns_used)),
            observed: InterruptionObservation {
                exit_status: cause.exit_status,
                normalized_reason: cause.reason,
                retry_after_ms: cause.retry_after_ms,
                raw_cause_digest,
                evidence_ref: evidence_ref.clone(),
            },
            effects,
            workspace: InterruptedWorkspace {
                workspace_id: ws_id,
                generation,
                snapshot_ref: snapshot.snapshot_ref.clone(),
                dirty: snapshot.dirty,
            },
            session_ref,
            budget_left: budget.available(wid),
            resume_count,
            not_before_ms: resume_not_before(now_ms, resume_count, cause.retry_after_ms),
        };

        let reason = WaitReason::Interrupted(id);
        let from_ws = self
            .workspaces
            .state(ws_id)
            .unwrap_or(WorkspaceState::Quarantined);
        let mut envs = settled;
        envs.push(self.attempt_event(
            attempt_id,
            now_ms,
            KernelDomainEvent::ArtifactPublished {
                artifact_ref: evidence_ref,
                kind: evidence_kind.to_string(),
                trust: evidence_trust,
                derived_from: Vec::new(),
                quarantined,
            },
        ));
        envs.push(self.attempt_event(
            attempt_id,
            now_ms,
            KernelDomainEvent::WorkspaceTransitioned {
                workspace_id: ws_id,
                from: from_ws,
                to: WorkspaceState::Retained,
                generation,
                base_oid: None,
            },
        ));
        envs.push(self.attempt_event(
            attempt_id,
            now_ms,
            KernelDomainEvent::AttemptInterrupted { fact: fact.clone() },
        ));
        let mut e_state = self.attempt_event(
            attempt_id,
            now_ms,
            KernelDomainEvent::AttemptStateChanged {
                from: from_state,
                to: AttemptState::WaitingHuman,
                epoch,
                reason: Some(reason),
            },
        );
        e_state.state_revision_to = rev + 1;
        envs.push(e_state);
        let key = self.attention_key(
            AttentionScope::Attempt(attempt_id),
            AttentionKind::Interrupted,
            &id.0.to_string(),
        );
        envs.push(self.attempt_event(
            attempt_id,
            now_ms,
            KernelDomainEvent::AttentionRaised {
                attention: AttentionRequired {
                    key,
                    dedupe_key: format!("interrupted:{}", attempt_id.0),
                    reason,
                    blocking: true,
                    work_item_id: Some(wid),
                    attempt_id: Some(attempt_id),
                    request_id: None,
                    summary: format!(
                        "Attempt #{} was interrupted; its workspace and session are preserved",
                        attempt_id.0
                    ),
                    manifest_digest_hex: None,
                    protected_paths: Vec::new(),
                },
            },
        ));
        self.append_atomic(envs)?;

        match self.active_leases.remove(&attempt_id) {
            Some(lease) => self.workspaces.retain_interrupted(lease, id, &snapshot)?,
            None => self.workspaces.retain_replayed(ws_id, Some(id))?,
        }
        if let Some(a) = self.attempts.get_mut(&attempt_id) {
            a.state = AttemptState::WaitingHuman;
            a.state_revision = rev + 1;
            a.resume_count = resume_count;
            a.interruption = Some(fact);
            a.active_turn_id = None;
            a.active_driver_instance_id = None;
            a.awaits_resumed_children = false;
        }
        self.sync_work_item_waiting_human(wid, attempt_id, now_ms)?;
        Ok(InterruptOutcome::Interrupted(id))
    }

    /// v2.1 path for a writer that may still run: the workspace is locked and a human decides.
    fn quarantine_attempt(
        &mut self,
        attempt_id: AttemptId,
        ws_id: WorkspaceId,
        why: &str,
        now_ms: u64,
    ) -> Result<InterruptOutcome, KernelError> {
        let from = self.workspaces.state(ws_id);
        if let Some(from) = from.filter(|s| *s != WorkspaceState::Quarantined) {
            let generation = self.workspaces.generation(ws_id).unwrap_or(0);
            let env = self.attempt_event(
                attempt_id,
                now_ms,
                KernelDomainEvent::WorkspaceTransitioned {
                    workspace_id: ws_id,
                    from,
                    to: WorkspaceState::Quarantined,
                    generation,
                    base_oid: None,
                },
            );
            self.emit(env)?;
            self.workspaces.mark_quarantined(ws_id)?;
        }
        self.escalate_attempt_to_human(
            attempt_id,
            WaitReason::RecoveryUnknown,
            "driver-unconfirmed-stop",
            format!("Attempt #{} was quarantined because {why}", attempt_id.0),
            now_ms,
        )?;
        Ok(InterruptOutcome::Quarantined)
    }

    /// Settlement events of all turns that ended with the process. The reported turn is charged by
    /// usage, any other started turn in full.
    fn settlement_of_ended_turns(
        &mut self,
        attempt_id: AttemptId,
        turn: Option<(u64, TurnUsage)>,
        tree_oid: &str,
        now_ms: u64,
    ) -> Vec<EventEnvelope> {
        let (wid, new_deliverable) = {
            let a = &self.attempts[&attempt_id];
            (a.work_item_id, a.published_since_settle)
        };
        let open = self.budget.open_reservations(attempt_id);
        let mut out = Vec::new();
        for r in open.iter().filter(|r| r.kind != BudgetTurnKind::Review) {
            let usage = turn.as_ref().filter(|(id, _)| *id == r.id).map(|(_, u)| u);
            let (reported_tokens, charged, active_wall_ms) = match usage {
                Some(u) => (
                    u.tokens,
                    self.budget
                        .charge_for(wid, r.id, u.tokens, u.active_wall_ms)
                        .unwrap_or(RootBudget::ZERO),
                    u.active_wall_ms,
                ),
                None if r.is_started() => {
                    let full = RootBudget { turns: 0, ..r.amount };
                    (None, full, full.active_wall_ms)
                }
                None => (Some(0), RootBudget::ZERO, 0),
            };
            out.push(self.attempt_event(
                attempt_id,
                now_ms,
                KernelDomainEvent::BudgetSettled {
                    reservation_id: r.id,
                    reported_tokens,
                    charged,
                    active_wall_ms,
                    tree_oid: Some(tree_oid.to_string()),
                    new_deliverable,
                },
            ));
        }
        out
    }

    /// Resumes one interrupted attempt: one turn, in its own workspace, on its own session.
    pub fn resume_interrupted(
        &mut self,
        requester: ResumeRequester<arbiter::ResumeInterrupted>,
        target: InterruptionTarget,
        note: Option<ResumeNote>,
        now_ms: u64,
    ) -> Result<ResumedTurn, KernelError> {
        let payload = arbiter::ResumeInterrupted {
            attempt_id: target.attempt_id,
            interruption_id: target.interruption_id,
            attempt_epoch: target.attempt_epoch,
            instruction: note.as_ref().map(|n| n.text.clone()),
        };
        let auth = self.authorize_requester(requester, &payload, target, now_ms)?;
        let command_id = auth.actor.command_id;
        let by_human = auth.authority == ResumeAuthority::Human;
        if let Err(reason) = self.check_resume(target, by_human, now_ms)? {
            return self.reject_resume(target, reason, command_id, now_ms);
        }
        let attempt_id = target.attempt_id;
        let kind = self.attempt_turn_kind(attempt_id);
        let amount = match self.plan_turn(attempt_id, kind, !by_human) {
            Ok(amount) => amount,
            Err(e) => {
                let e = self.refuse_turn(attempt_id, e, now_ms);
                if matches!(e, KernelError::BudgetExhausted { .. }) {
                    let env =
                        self.rejection_event(target, ResumeRejection::BudgetExhausted, command_id, now_ms);
                    self.emit(env)?;
                }
                return Err(e);
            }
        };

        let a = &self.attempts[&attempt_id];
        let (wid, rev, trust) = (a.work_item_id, a.state_revision, a.execution_trust);
        let fact = a.interruption.clone().ok_or_else(|| {
            KernelError::InvalidState(format!("attempt {} is not interrupted", attempt_id.0))
        })?;
        let ws_id = fact.workspace.workspace_id;
        let epoch = target.attempt_epoch;
        let next_trust = match (&note, auth.note_ceiling) {
            (Some(n), Some(ceiling)) => {
                TrustLevel::min_trust(trust, TrustLevel::min_trust(ceiling, n.trust))
            }
            _ => trust,
        };
        let lease = self
            .workspaces
            .regrant_retained(ws_id, LeaseHolder::Attempt(attempt_id), epoch)?;
        let (path, generation) = (lease.path().to_path_buf(), lease.generation());

        let mut envs = vec![
            self.reservation_event(attempt_id, kind, !by_human, amount, now_ms),
            self.attempt_event(
                attempt_id,
                now_ms,
                KernelDomainEvent::WorkspaceTransitioned {
                    workspace_id: ws_id,
                    from: WorkspaceState::Retained,
                    to: WorkspaceState::Leased,
                    generation,
                    base_oid: None,
                },
            ),
            self.stamped_attempt_event(
                attempt_id,
                auth.actor.clone(),
                now_ms,
                KernelDomainEvent::AttemptResumed {
                    interruption_id: target.interruption_id,
                    authority: auth.authority.clone(),
                },
            ),
        ];
        let mut e_state = self.stamped_attempt_event(
            attempt_id,
            auth.actor.clone(),
            now_ms,
            KernelDomainEvent::AttemptStateChanged {
                from: AttemptState::WaitingHuman,
                to: AttemptState::Executing,
                epoch,
                reason: None,
            },
        );
        e_state.state_revision_to = rev + 1;
        envs.push(e_state);
        if next_trust != trust {
            envs.push(self.attempt_event(
                attempt_id,
                now_ms,
                KernelDomainEvent::AttemptTrustDowngraded {
                    from: trust,
                    to: next_trust,
                },
            ));
        }
        // Only the notice of this interruption is closed; approvals stay as they are.
        if let Some(key) = self.open_attention_key(
            AttentionScope::Attempt(attempt_id),
            AttentionKind::Interrupted,
            &target.interruption_id.0.to_string(),
        ) {
            envs.push(self.stamped_attempt_event(
                attempt_id,
                auth.actor,
                now_ms,
                KernelDomainEvent::AttentionResolved {
                    key,
                    resolution: "resumed".to_string(),
                },
            ));
        }
        self.append_atomic(envs)?;

        self.active_leases.insert(attempt_id, lease);
        let turn_id = {
            let Some(a) = self.attempts.get_mut(&attempt_id) else {
                return Err(KernelError::NotFound(format!("attempt {}", attempt_id.0)));
            };
            a.close_interruption();
            a.state = AttemptState::Executing;
            a.state_revision = rev + 1;
            a.execution_trust = next_trust;
            a.turn_from_human = by_human;
            a.turns_used
        };
        self.note_child_resumed(attempt_id, &auth.authority);
        self.sync_work_item_running(wid, attempt_id, now_ms)?;
        Ok(ResumedTurn {
            workspace_id: ws_id,
            workspace_path: path,
            turn_id,
            fact,
        })
    }

    /// Gives an interrupted attempt up. Allowed for the same requesters as a resume. The preserved
    /// workspace becomes subject to normal GC.
    pub fn abandon_interrupted(
        &mut self,
        requester: ResumeRequester<arbiter::AbandonInterrupted>,
        target: InterruptionTarget,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let payload = arbiter::AbandonInterrupted {
            attempt_id: target.attempt_id,
            interruption_id: target.interruption_id,
            attempt_epoch: target.attempt_epoch,
        };
        let auth = self.authorize_requester(requester, &payload, target, now_ms)?;
        if !self.is_current(target) {
            let command_id = auth.actor.command_id;
            return self.reject_resume(
                target,
                ResumeRejection::StaleInterruption,
                command_id,
                now_ms,
            );
        }
        let attempt_id = target.attempt_id;
        let a = &self.attempts[&attempt_id];
        let (wid, rev, ws_id) = (a.work_item_id, a.state_revision, a.workspace_id);
        let mut keys: BTreeSet<AttentionKey> =
            self.wal.peek_open_attentions(attempt_id)?.into_iter().collect();
        keys.extend(
            self.open_attention_keys()
                .filter(|k| k.scope == AttentionScope::Attempt(attempt_id))
                .cloned(),
        );
        let mut envs = vec![self.stamped_attempt_event(
            attempt_id,
            auth.actor.clone(),
            now_ms,
            KernelDomainEvent::InterruptedAbandoned {
                interruption_id: target.interruption_id,
                authority: auth.authority,
            },
        )];
        let mut e_state = self.stamped_attempt_event(
            attempt_id,
            auth.actor,
            now_ms,
            KernelDomainEvent::AttemptStateChanged {
                from: AttemptState::WaitingHuman,
                to: AttemptState::Failed,
                epoch: target.attempt_epoch,
                reason: Some(WaitReason::Interrupted(target.interruption_id)),
            },
        );
        e_state.state_revision_to = rev + 1;
        envs.push(e_state);
        for key in keys {
            // Closing notices of a terminal attempt is the kernel's own duty (T9.5), so a Policy
            // principal never closes an approval.
            envs.push(self.attempt_event(
                attempt_id,
                now_ms,
                KernelDomainEvent::AttentionResolved {
                    key,
                    resolution: "abandoned".to_string(),
                },
            ));
        }
        let tx_id = envs[0].seq_id;
        for env in &mut envs {
            env.transaction_id = tx_id;
        }
        self.wal
            .append_events_and_clear_attentions_atomic(&envs, &[attempt_id.0])?;
        for env in envs {
            self.record_already_persisted(env);
        }
        if let Some(a) = self.attempts.get_mut(&attempt_id) {
            a.interruption = None;
            a.pending_manifest = None;
            a.pending_approval_tree_oid = None;
            a.approved_protected_proof = None;
            a.state = AttemptState::Failed;
            a.state_revision = rev + 1;
        }
        if let Some(ws_id) = ws_id {
            self.workspaces.release_interruption_hold(ws_id);
        }
        self.sync_work_item_waiting_human(wid, attempt_id, now_ms)
    }

    fn is_current(&self, target: InterruptionTarget) -> bool {
        self.current_interruption(target.attempt_id).is_some_and(|f| {
            f.interruption_id == target.interruption_id && f.attempt_epoch == target.attempt_epoch
        })
    }

    /// Guards of T5.2 (c) that are not about authority or budget.
    fn check_resume(
        &self,
        target: InterruptionTarget,
        by_human: bool,
        now_ms: u64,
    ) -> Result<Result<(), ResumeRejection>, KernelError> {
        if !self.is_current(target) {
            return Ok(Err(ResumeRejection::StaleInterruption));
        }
        let a = &self.attempts[&target.attempt_id];
        if !self.work_accepts_resume(a) {
            return Ok(Err(ResumeRejection::WorkNotActive));
        }
        // Read from the ledger, not from the fact: a human may have reconciled the effect since.
        let unresolved = self
            .wal
            .load_attempt_effects(target.attempt_id)?
            .iter()
            .any(|e| matches!(e.phase, EffectPhase::Dispatching | EffectPhase::Unknown));
        if unresolved {
            return Ok(Err(ResumeRejection::ResumeBlockedByUnresolvedEffect));
        }
        let ready = a.workspace_id.is_some_and(|ws| {
            self.workspaces.holds_interruption(ws, target.interruption_id)
                && self.workspaces.verify_workspace_identity(ws).is_ok()
        });
        if !ready {
            return Ok(Err(ResumeRejection::WorkspaceNotRetained));
        }
        let not_before = a.interruption.as_ref().map_or(u64::MAX, |f| f.not_before_ms);
        if !by_human {
            if let Err(reason) = check_resume_pace(now_ms, not_before, a.resume_count) {
                return Ok(Err(reason));
            }
        }
        Ok(Ok(()))
    }

    fn work_accepts_resume(&self, a: &AttemptRecord) -> bool {
        let Some(w) = self.work_items.get(&a.work_item_id) else {
            return false;
        };
        let parent_alive = a.parent_attempt_id.is_none_or(|pid| {
            self.attempts.get(&pid).is_some_and(|p| !p.state.is_terminal())
        });
        parent_alive
            && w.winner_attempt_id.is_none()
            && matches!(
                w.state,
                WorkState::Runnable | WorkState::Running | WorkState::WaitingHuman
            )
            && a.spec_revision == w.spec_revision
            && w.dependencies.iter().all(|d| {
                self.work_items
                    .get(d)
                    .is_some_and(|dw| dw.state == WorkState::Succeeded)
            })
    }

    /// Turns a requester into an event stamp. A refused requester leaves a `ResumeRejected` event
    /// and changes nothing else.
    fn authorize_requester<C: ArbiterCommand>(
        &mut self,
        requester: ResumeRequester<C>,
        payload: &C,
        target: InterruptionTarget,
        now_ms: u64,
    ) -> Result<Authorized, KernelError> {
        if !self.attempts.contains_key(&target.attempt_id) {
            return Err(KernelError::NotFound(format!("attempt {}", target.attempt_id.0)));
        }
        let (owner, authority, note_ceiling, command_id) = match requester {
            ResumeRequester::Human(decision) => {
                return Ok(Authorized {
                    actor: self.admit_human(&decision, payload)?,
                    authority: ResumeAuthority::Human,
                    note_ceiling: None,
                });
            }
            ResumeRequester::OwnerAttempt { caller, bot } => {
                let owner = self.caller_facts(&caller, bot)?;
                let trust = self.execution_trust(caller.attempt_id)?;
                let authority = ResumeAuthority::Owner {
                    attempt_id: Some(caller.attempt_id),
                    bot_id: owner.caller_bot.clone(),
                };
                (Some(owner), authority, trust, None)
            }
            ResumeRequester::OwnerMessage { decision, message } => {
                let human = self.admit_human(&decision, &message)?;
                let owner = OwnerFacts {
                    attempt: None,
                    caller_bot: Some(message.bot_id.clone()),
                    turn_from_human_message: true,
                };
                let authority = ResumeAuthority::Owner {
                    attempt_id: None,
                    bot_id: Some(message.bot_id),
                };
                (Some(owner), authority, TrustLevel::InternalDerived, human.command_id)
            }
            ResumeRequester::SelfTriage => {
                (None, ResumeAuthority::SelfTriage, TrustLevel::InternalDerived, None)
            }
        };
        let input_digest = payload.digest()?;
        let target_facts = self.target_facts(target.attempt_id);
        let trust = self.execution_trust(target.attempt_id)?;
        let binding = InterruptionBinding {
            policy: &self.policy,
            interruption_id: target.interruption_id,
            attempt_id: target.attempt_id,
            repo_instance_id: self.repo_instance_id.as_str(),
            input_digest,
        };
        let proof = match &owner {
            Some(owner) => authorize_owner(owner, &target_facts, binding),
            None => authorize_self_triage(trust, binding),
        };
        let proof = match proof {
            Ok(proof) => proof,
            Err(reason) => return self.reject_resume(target, reason, command_id, now_ms),
        };
        let kind = PolicyDecisionKind::ResumeInterrupted(target.interruption_id);
        let current_deps = ade_policy::dep_keys(&ade_policy::DepObject::ResumeInterrupted, &BTreeSet::new())
            .and_then(|keys| self.policy.deps_digest(&keys));
        proof.verify(
            kind,
            target.attempt_id,
            self.repo_instance_id.as_str(),
            &PolicyTarget::Attempt(target.attempt_id),
            &input_digest,
            current_deps,
        )?;
        Ok(Authorized {
            actor: ActorStamp {
                principal: Principal::Policy(proof.kind()),
                command_id,
                auth_method: None,
            },
            authority,
            note_ceiling: Some(TrustLevel::min_trust(TrustLevel::InternalDerived, note_ceiling)),
        })
    }

    /// Checks the bridge session against the live turn (F08) and reads the caller's DAG facts.
    fn caller_facts(
        &self,
        caller: &ActorToolCaller,
        bot: Option<BotId>,
    ) -> Result<OwnerFacts, KernelError> {
        let a = self
            .attempts
            .get(&caller.attempt_id)
            .ok_or_else(|| KernelError::NotFound(format!("attempt {}", caller.attempt_id.0)))?;
        if a.epoch != caller.attempt_epoch
            || a.active_turn_id != Some(caller.turn_id)
            || a.active_driver_instance_id != Some(caller.driver_instance_id)
        {
            return Err(KernelError::ReplayDetected(format!(
                "the session of attempt {} does not match its running turn",
                caller.attempt_id.0
            )));
        }
        // The session names a Bot; it counts only if the kernel bound the attempt to that Bot.
        let caller_bot = bot.filter(|b| {
            self.attempt_bots
                .get(&caller.attempt_id)
                .is_some_and(|bound| bound.contains(b))
        });
        Ok(OwnerFacts {
            attempt: Some(CallerAttempt {
                attempt_id: a.id,
                executing: a.state == AttemptState::Executing,
                delegation_gen: a.delegation_gen,
                is_root: a.parent_attempt_id.is_none(),
                work_item_id: a.work_item_id,
            }),
            caller_bot,
            turn_from_human_message: a.turn_from_human,
        })
    }

    /// Open interruptions the caller owns.
    pub fn owned_interruptions(
        &self,
        caller: &ActorToolCaller,
        bot: Option<BotId>,
    ) -> Result<Vec<InterruptionFact>, KernelError> {
        let owner = self.caller_facts(caller, bot)?;
        Ok(self
            .attempts
            .keys()
            .filter_map(|id| self.current_interruption(*id))
            .filter(|f| owns(&owner, &self.target_facts(f.attempt_id)))
            .cloned()
            .collect())
    }

    fn target_facts(&self, attempt_id: AttemptId) -> TargetFacts {
        let a = &self.attempts[&attempt_id];
        let work = self.work_items.get(&a.work_item_id);
        TargetFacts {
            parent: a.parent_attempt_id,
            delegation_gen: a.child_delegation_gen,
            work_terminal: work.is_none_or(|w| w.state.is_terminal()),
            dispatch_origin: work.and_then(|w| w.dispatch_origin.as_ref()).map(|d| {
                DispatchOriginFacts {
                    owner_bot_id: d.owner_bot_id.clone(),
                    owner_work_item_id: d.owner_work_item_id,
                    plan_open: self.work_items.values().any(|w| {
                        !w.state.is_terminal()
                            && w.dispatch_origin.as_ref().is_some_and(|o| o.plan_id == d.plan_id)
                    }),
                }
            }),
        }
    }

    fn rejection_event(
        &mut self,
        target: InterruptionTarget,
        reason: ResumeRejection,
        command_id: Option<u64>,
        now_ms: u64,
    ) -> EventEnvelope {
        let actor = ActorStamp {
            principal: Principal::Kernel,
            command_id,
            auth_method: None,
        };
        self.stamped_attempt_event(
            target.attempt_id,
            actor,
            now_ms,
            KernelDomainEvent::ResumeRejected {
                interruption_id: target.interruption_id,
                reason,
            },
        )
    }

    fn reject_resume<T>(
        &mut self,
        target: InterruptionTarget,
        reason: ResumeRejection,
        command_id: Option<u64>,
        now_ms: u64,
    ) -> Result<T, KernelError> {
        let env = self.rejection_event(target, reason, command_id, now_ms);
        self.emit(env)?;
        Err(KernelError::ResumeRejected(reason))
    }

    /// Kernel or authorized event on an attempt that does not change its state revision.
    fn stamped_attempt_event(
        &mut self,
        attempt_id: AttemptId,
        actor: ActorStamp,
        now_ms: u64,
        payload: KernelDomainEvent,
    ) -> EventEnvelope {
        let mut env = self.attempt_event(attempt_id, now_ms, payload);
        env.principal = actor.principal;
        env.command_id = actor.command_id;
        env.auth_method = actor.auth_method;
        env
    }

    /// Interrupted root attempts whose own Bot may take one turn now. A child is left to its
    /// parent, which learns about the interruption when it wakes.
    pub fn due_self_resumes(&self, now_ms: u64) -> Vec<InterruptionTarget> {
        if !self.policy.auto_continue() {
            return Vec::new();
        }
        self.attempts
            .values()
            .filter(|a| a.parent_attempt_id.is_none())
            .filter_map(|a| self.current_interruption(a.id))
            .map(|f| InterruptionTarget {
                attempt_id: f.attempt_id,
                interruption_id: f.interruption_id,
                attempt_epoch: f.attempt_epoch,
            })
            .filter(|t| {
                self.execution_trust(t.attempt_id)
                    .is_ok_and(|trust| trust >= TrustLevel::InternalDerived)
                    && matches!(self.check_resume(*t, false, now_ms), Ok(Ok(())))
                    && self
                        .plan_turn(t.attempt_id, self.attempt_turn_kind(t.attempt_id), true)
                        .is_ok()
            })
            .collect()
    }

    /// Interrupted root attempts that may simply try again now. Leaves out causes that only the
    /// user can fix, such as an expired login, and attempts that already failed several times
    /// without progress.
    pub fn due_automatic_resumes(&self, now_ms: u64) -> Vec<InterruptionTarget> {
        self.attempts
            .values()
            .filter(|a| a.parent_attempt_id.is_none())
            .filter_map(|a| self.current_interruption(a.id))
            .filter(|f| resumes_on_its_own(f.observed.normalized_reason))
            .map(|f| InterruptionTarget {
                attempt_id: f.attempt_id,
                interruption_id: f.interruption_id,
                attempt_epoch: f.attempt_epoch,
            })
            .filter(|t| {
                matches!(self.check_resume(*t, false, now_ms), Ok(Ok(())))
                    && self
                        .plan_turn(t.attempt_id, self.attempt_turn_kind(t.attempt_id), true)
                        .is_ok()
            })
            .collect()
    }

    /// Root attempts that stopped because the quota of their engine is used up.
    pub fn limited_attempts(&self, now_ms: u64) -> Vec<InterruptionTarget> {
        self.attempts
            .values()
            .filter(|a| a.parent_attempt_id.is_none())
            .filter_map(|a| self.current_interruption(a.id))
            .filter(|f| f.observed.normalized_reason == InterruptionReason::RateLimited)
            .map(|f| InterruptionTarget {
                attempt_id: f.attempt_id,
                interruption_id: f.interruption_id,
                attempt_epoch: f.attempt_epoch,
            })
            .filter(|t| matches!(self.check_resume(*t, true, now_ms), Ok(Ok(()))))
            .collect()
    }

    /// Turns every cooldown past its absolute deadline into an interruption (B15).
    pub fn expire_cooldowns(&mut self, now_ms: u64) -> Result<Vec<AttemptId>, KernelError> {
        let expired: Vec<AttemptId> = self
            .attempts
            .values()
            .filter(|a| a.state == AttemptState::Cooldown && now_ms >= a.cooldown_deadline_ms)
            .map(|a| a.id)
            .collect();
        for id in &expired {
            let cause = InterruptionCause {
                reason: InterruptionReason::CooldownExhausted,
                exit_status: None,
                retry_after_ms: None,
                raw_cause: "the absolute cooldown deadline passed".to_string(),
            };
            // `Cooldown` is entered only after the process stopped.
            self.interrupt_attempt(*id, cause, None, true, now_ms)?;
        }
        Ok(expired)
    }

    /// Reconciles attempts that were active when the host died. `stopped` holds the attempts whose
    /// process is known to be gone. Returns the parents that can be woken now.
    pub fn reconcile_after_restart(
        &mut self,
        stopped: &BTreeSet<AttemptId>,
        now_ms: u64,
    ) -> Result<Vec<AttemptId>, KernelError> {
        let active: Vec<(AttemptId, AttemptState, Option<WorkspaceId>, AttemptEpoch)> = self
            .attempts
            .values()
            .filter(|a| !self.active_leases.contains_key(&a.id))
            .map(|a| (a.id, a.state, a.workspace_id, a.epoch))
            .collect();
        let mut parents = Vec::new();
        for (id, state, ws_id, epoch) in active {
            let is_stopped = stopped.contains(&id);
            match (state, ws_id) {
                (
                    AttemptState::Executing | AttemptState::Cooldown | AttemptState::Recovering,
                    Some(_),
                ) => {
                    let cause = InterruptionCause {
                        reason: InterruptionReason::HostRestarted,
                        exit_status: None,
                        retry_after_ms: None,
                        raw_cause: "the host process ended while the attempt was active".to_string(),
                    };
                    self.interrupt_attempt(id, cause, None, is_stopped, now_ms)?;
                }
                // The process stopped before the attempt began to wait, for its children (F04 ④) or
                // for the user, so its lease can be granted again. Without the lease the attempt
                // could never delegate, take a follow-up or be merged after a restart.
                (AttemptState::WaitingChildren | AttemptState::WaitingHuman, Some(ws_id))
                    if is_stopped && self.current_interruption(id).is_none() =>
                {
                    if self.workspaces.retain_replayed(ws_id, None).is_err() {
                        continue;
                    }
                    let lease = self.workspaces.regrant_retained(
                        ws_id,
                        LeaseHolder::Attempt(id),
                        epoch,
                    )?;
                    let generation = lease.generation();
                    self.active_leases.insert(id, lease);
                    let env = self.attempt_event(
                        id,
                        now_ms,
                        KernelDomainEvent::WorkspaceTransitioned {
                            workspace_id: ws_id,
                            from: WorkspaceState::Quarantined,
                            to: WorkspaceState::Leased,
                            generation,
                            base_oid: None,
                        },
                    );
                    self.emit(env)?;
                    if state == AttemptState::WaitingChildren {
                        parents.push(id);
                    }
                }
                _ => {}
            }
        }
        Ok(parents)
    }

    /// After a replay: a workspace saved for an open interruption is `Retained` again. Its writer
    /// was confirmed stopped before the interruption was written.
    pub(super) fn restore_interrupted_workspaces(&mut self) {
        let held: Vec<(WorkspaceId, InterruptionId)> = self
            .attempts
            .keys()
            .filter_map(|id| self.current_interruption(*id))
            .map(|f| (f.workspace.workspace_id, f.interruption_id))
            .collect();
        for (ws_id, id) in held {
            if let Err(e) = self.workspaces.retain_replayed(ws_id, Some(id)) {
                tracing::warn!(ws_id = ws_id.0, error = %e, "interrupted workspace is not available");
            }
        }
    }

    /// The parent that resumed a child has to wait for it before its own turn counts as finished.
    pub(super) fn note_child_resumed(&mut self, child: AttemptId, authority: &ResumeAuthority) {
        let ResumeAuthority::Owner {
            attempt_id: Some(owner),
            ..
        } = authority
        else {
            return;
        };
        let is_parent = self
            .attempts
            .get(&child)
            .is_some_and(|c| c.parent_attempt_id == Some(*owner));
        if let Some(p) = self.attempts.get_mut(owner).filter(|_| is_parent) {
            p.awaits_resumed_children = true;
        }
    }

    /// A parent that was itself interrupted may have missed children of its current generation.
    fn has_undelivered_children(&self, parent: &AttemptRecord) -> bool {
        self.attempts.values().any(|c| {
            c.parent_attempt_id == Some(parent.id)
                && c.child_delegation_gen == Some(parent.delegation_gen)
                && !matches!(c.state, AttemptState::Failed | AttemptState::Cancelled)
                && self.current_interruption(c.id).is_none()
        })
    }

    /// Ends the turn of a parent that resumed children: `Executing -> WaitingChildren`. Returns
    /// `false` if there is nothing to wait for.
    pub fn yield_to_resumed_children(
        &mut self,
        parent_id: AttemptId,
        now_ms: u64,
    ) -> Result<bool, KernelError> {
        let Some((rev, epoch)) = self
            .attempts
            .get(&parent_id)
            .filter(|p| {
                p.state == AttemptState::Executing
                    && (p.awaits_resumed_children || self.has_undelivered_children(p))
            })
            .map(|p| (p.state_revision, p.epoch))
        else {
            return Ok(false);
        };
        let mut env = self.attempt_event(
            parent_id,
            now_ms,
            KernelDomainEvent::AttemptStateChanged {
                from: AttemptState::Executing,
                to: AttemptState::WaitingChildren,
                epoch,
                reason: None,
            },
        );
        env.state_revision_to = rev + 1;
        self.emit(env)?;
        if let Some(p) = self.attempts.get_mut(&parent_id) {
            p.state = AttemptState::WaitingChildren;
            p.state_revision = rev + 1;
            p.awaits_resumed_children = false;
            p.last_yielded_turn_id = p.active_turn_id.take().or(p.last_yielded_turn_id);
            p.active_driver_instance_id = None;
        }
        Ok(true)
    }

    /// Children that are still interrupted when their parent wakes move into its next generation.
    /// That keeps them owned by the parent, and the parent waits for them again once resumed.
    pub(super) fn carry_interrupted_children(&mut self, parent_id: AttemptId, from: DelegationGen) {
        let next = DelegationGen(from.0.saturating_add(1));
        for c in self.attempts.values_mut() {
            if c.parent_attempt_id == Some(parent_id)
                && c.child_delegation_gen == Some(from)
                && c.state == AttemptState::WaitingHuman
                && c.interruption.is_some()
            {
                c.child_delegation_gen = Some(next);
            }
        }
    }

    /// Resumes left before only a human can resume.
    pub fn automatic_resumes_left(&self, attempt_id: AttemptId) -> u32 {
        self.attempts
            .get(&attempt_id)
            .map_or(0, |a| MAX_RESUMES.saturating_sub(a.resume_count))
    }

    /// Raw error text behind an interruption, for a human. It is untrusted.
    pub fn interruption_evidence(&self, fact: &InterruptionFact) -> Result<Option<String>, KernelError> {
        Ok(self
            .wal
            .load_artifact_content(&fact.observed.evidence_ref)?
            .filter(|(_, quarantined, tombstoned)| !quarantined && !tombstoned)
            .map(|(text, _, _)| text)
            .filter(|text| !patch_contains_secret_indicator(text)))
    }
}

/// Causes that can pass without the user doing anything.
pub fn resumes_on_its_own(reason: InterruptionReason) -> bool {
    match reason {
        InterruptionReason::RateLimited
        | InterruptionReason::CooldownExhausted
        | InterruptionReason::DriverExited
        | InterruptionReason::TurnTimedOut
        | InterruptionReason::HostRestarted => true,
        InterruptionReason::DriverStartFailed | InterruptionReason::AuthExpired => false,
    }
}

impl AttemptRecord {
    /// State shared by a live resume and its replay.
    pub(super) fn close_interruption(&mut self) {
        self.interruption = None;
        self.resume_count = self.resume_count.saturating_add(1);
    }
}
