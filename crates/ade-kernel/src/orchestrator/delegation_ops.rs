//! Batch worker spawning and read-only teammate consultations (`docs/ade-spec.md` v2.2 B02/B19).

use std::collections::BTreeMap;

use ade_policy::CapSet;
use ade_proto::{
    AttemptEpoch, AttemptId, AttemptState, BotId, BudgetTurnKind, ConsultId, DelegationGen,
    EventEnvelope, KernelDomainEvent, Principal, RootBudget, SpawnWorkerItem, SpawnWorkerRequest,
    SpawnWorkersOutcome, SpawnWorkersRequest, TurnId,
};

use super::*;
use crate::budget::{
    AdmittedTurn, NoProgress, TurnUsage, ATTEMPT_MAX_TURNS, ATTEMPT_WALL_MS,
    MAX_CONSECUTIVE_FAILURES,
};
use crate::error::KernelError;

/// Active or completed read-only teammate consultation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsultRecord {
    pub consult_id: ConsultId,
    pub asker_attempt_id: AttemptId,
    pub answerer_bot_id: BotId,
    pub effective_cap_bits: u64,
    pub reservation_id: Option<u64>,
    pub finished: bool,
    pub succeeded: Option<bool>,
}

/// Replay-folded teammate consultation tracking.
#[derive(Clone, Debug, Default)]
pub(super) struct DelegationBook {
    pub(super) consults: BTreeMap<ConsultId, ConsultRecord>,
    pub(super) next_consult_id: u64,
    /// Pairs an atomic `BudgetReserved(Teammate)` with its immediately following
    /// `TeammateConsultStarted` so crash recovery settles the reservation too.
    pending_teammate_reservations: BTreeMap<AttemptId, u64>,
}

impl Kernel {
    pub(super) fn fold_delegation(&mut self, env: &EventEnvelope) {
        match &env.payload {
            KernelDomainEvent::BudgetReserved {
                reservation_id,
                kind: BudgetTurnKind::Teammate,
                ..
            } => {
                if let Some(aid) = env.attempt_id {
                    self.delegation
                        .pending_teammate_reservations
                        .insert(aid, *reservation_id);
                }
            }
            KernelDomainEvent::TeammateConsultStarted {
                consult_id,
                asker_attempt_id,
                answerer_bot_id,
                effective_cap_bits,
            } => {
                self.delegation.next_consult_id =
                    self.delegation.next_consult_id.max(consult_id.0);
                let reservation_id = self
                    .delegation
                    .pending_teammate_reservations
                    .remove(asker_attempt_id);
                self.delegation.consults.insert(
                    *consult_id,
                    ConsultRecord {
                        consult_id: *consult_id,
                        asker_attempt_id: *asker_attempt_id,
                        answerer_bot_id: answerer_bot_id.clone(),
                        effective_cap_bits: *effective_cap_bits,
                        reservation_id,
                        finished: false,
                        succeeded: None,
                    },
                );
            }
            KernelDomainEvent::TeammateConsultFinished {
                consult_id,
                succeeded,
                ..
            } => {
                self.delegation.next_consult_id =
                    self.delegation.next_consult_id.max(consult_id.0);
                if let Some(rec) = self.delegation.consults.get_mut(consult_id) {
                    rec.finished = true;
                    rec.succeeded = Some(*succeeded);
                }
            }
            _ => {}
        }
    }

    /// Atomically spawns `k >= 1` child worker attempts in a single WAL transaction (`B02`).
    /// If ANY precondition, budget, depth, or replay check fails, 0 children are created and
    /// no state or sequence watermark is mutated.
    pub fn spawn_workers(
        &mut self,
        req: SpawnWorkersRequest,
        now_ms: u64,
    ) -> Result<SpawnWorkersOutcome, KernelError> {
        let floor = self.policy.host_cap();
        self.spawn_workers_with_floor(&req, floor, now_ms)
    }

    /// Variant of [`Self::spawn_workers`] allowing an explicit `settings_floor` capability bound.
    pub fn spawn_workers_with_floor(
        &mut self,
        req: &SpawnWorkersRequest,
        settings_floor: CapSet,
        now_ms: u64,
    ) -> Result<SpawnWorkersOutcome, KernelError> {
        let k = req.workers.len();
        if k == 0 {
            return Err(KernelError::InvalidState(
                "spawn_workers requires at least 1 worker".to_string(),
            ));
        }

        let caller = &req.caller;
        if caller.call_id.trim().is_empty() {
            return Err(KernelError::ReplayDetected("empty call_id".to_string()));
        }
        if self.used_call_ids.contains(&caller.call_id) {
            return Err(KernelError::ReplayDetected(format!(
                "duplicate call_id '{}'",
                caller.call_id
            )));
        }

        let (wid, target_ref, parent_rev, parent_gen, parent_trust, depth, max_depth, spec_rev) = {
            let p = self
                .attempts
                .get(&caller.attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", caller.attempt_id.0)))?;
            if p.parent_attempt_id.is_some() {
                return Err(KernelError::InvalidState(
                    "only root attempts may spawn child workers".to_string(),
                ));
            }
            if p.state != AttemptState::Executing {
                return Err(KernelError::InvalidState(format!(
                    "parent attempt {} must be Executing to spawn workers",
                    caller.attempt_id.0
                )));
            }
            if p.epoch != caller.attempt_epoch {
                return Err(KernelError::ReplayDetected(format!(
                    "stale attempt epoch on parent {}",
                    caller.attempt_id.0
                )));
            }
            // Active turn and driver instance binding are mandatory (fail-closed).
            let (Some(expected_turn), Some(expected_driver)) =
                (p.active_turn_id, p.active_driver_instance_id)
            else {
                return Err(KernelError::ReplayDetected(format!(
                    "parent attempt {} has no bound active turn/driver session",
                    caller.attempt_id.0
                )));
            };
            if caller.turn_id != expected_turn {
                return Err(KernelError::ReplayDetected(format!(
                    "stale turn_id {} (active {}) on parent {}",
                    caller.turn_id.0, expected_turn.0, caller.attempt_id.0
                )));
            }
            if caller.driver_instance_id != expected_driver {
                return Err(KernelError::ReplayDetected(format!(
                    "driver_instance_id {} does not match active {} on parent {}",
                    caller.driver_instance_id, expected_driver, caller.attempt_id.0
                )));
            }
            if p.last_yielded_turn_id
                .is_some_and(|y| caller.turn_id.0 <= y.0)
            {
                return Err(KernelError::ReplayDetected(format!(
                    "turn_id {} already yielded on parent {}",
                    caller.turn_id.0, caller.attempt_id.0
                )));
            }
            let w = self.work_items.get(&p.work_item_id).ok_or_else(|| {
                KernelError::NotFound(format!("work item {}", p.work_item_id.0))
            })?;
            if w.winner_attempt_id.is_some() {
                return Err(KernelError::WinnerAlreadySelected(w.id.0));
            }
            if self.budget.available(w.id).spawns < k as u64 {
                return Err(KernelError::SpawnBudgetExhausted(w.id.0));
            }
            if p.depth >= p.max_depth {
                return Err(KernelError::InvalidState(
                    "max delegation depth reached".to_string(),
                ));
            }
            (
                w.id,
                w.target_ref.clone(),
                p.state_revision,
                p.delegation_gen,
                p.execution_trust,
                p.depth,
                p.max_depth,
                p.spec_revision,
            )
        };

        let creator_eff = self.cap_tree.effective_cap(caller.attempt_id)?;
        let mut child_caps = Vec::with_capacity(k);
        for item in &req.workers {
            let requested_cap = item
                .specialist
                .as_ref()
                .map(|s| CapSet(s.requested_cap_bits))
                .unwrap_or(creator_eff);
            let child_cap = CapSet::effective_specialist(
                requested_cap,
                settings_floor,
                creator_eff,
                CapSet::DEFAULT_LOCAL_SAFE,
            );
            child_caps.push(child_cap);
        }

        // All preconditions succeeded: allocate k IDs without mutating kernel state yet.
        let first_child_id = self.next_attempt_id;
        let child_ids: Vec<AttemptId> = (0..k as u64)
            .map(|i| AttemptId(first_child_id + i))
            .collect();

        // Build all 2*k events for a single atomic WAL transaction.
        let mut envs = Vec::with_capacity(k * 2);
        let first_seq = self.next_seq;
        for (idx, &child_id) in child_ids.iter().enumerate() {
            let call_id = if k == 1 {
                caller.call_id.clone()
            } else {
                format!("{}:{}", caller.call_id, idx)
            };
            let ev_created = self.build_envelope(
                Principal::Attempt(caller.attempt_id),
                Some(target_ref.clone()),
                Some(wid),
                Some(child_id),
                0,
                0,
                now_ms,
                KernelDomainEvent::AttemptCreated {
                    parent_attempt_id: Some(caller.attempt_id),
                    spec_revision: spec_rev,
                    epoch: AttemptEpoch(1),
                },
            );
            let ev_spawned = self.build_envelope(
                Principal::Attempt(caller.attempt_id),
                Some(target_ref.clone()),
                Some(wid),
                Some(caller.attempt_id),
                parent_rev,
                parent_rev + 1,
                now_ms,
                KernelDomainEvent::WorkerSpawned {
                    parent_attempt_id: caller.attempt_id,
                    child_attempt_id: child_id,
                    delegation_gen: parent_gen,
                    call_id,
                    yielded_turn_id: caller.turn_id,
                },
            );
            envs.push(ev_created);
            envs.push(ev_spawned);
        }
        for env in &mut envs {
            env.transaction_id = first_seq;
        }
        if let Err(err) = self.wal.append_events_atomic(&envs) {
            self.next_seq = first_seq;
            return Err(err);
        }
        self.next_attempt_id = first_child_id + k as u64;
        for env in envs {
            self.record_already_persisted(env);
        }

        // Record outer batch call_id too so retrying the exact batch request is rejected.
        self.used_call_ids.insert(caller.call_id.clone());

        for (&child_id, child_cap) in child_ids.iter().zip(child_caps) {
            self.cap_tree.insert_child(
                child_id,
                caller.attempt_id,
                child_cap,
                CapSet::DEFAULT_LOCAL_SAFE,
            )?;
            self.attempts.insert(
                child_id,
                AttemptRecord {
                    id: child_id,
                    work_item_id: wid,
                    parent_attempt_id: Some(caller.attempt_id),
                    epoch: AttemptEpoch(1),
                    state: AttemptState::Queued,
                    state_revision: 0,
                    spec_revision: spec_rev,
                    workspace_id: None,
                    initial_base_oid: None,
                    base_oid: None,
                    candidate_oid: None,
                    candidate_tree_oid: None,
                    last_diff_summary: None,
                    pending_manifest: None,
                    pending_approval_tree_oid: None,
                    max_turns: ATTEMPT_MAX_TURNS,
                    turns_used: 0,
                    max_cooldown_retries: 2,
                    cooldown_retries_used: 0,
                    reverify_budget: 0,
                    command_seq: 0,
                    queued_steers: Vec::new(),
                    depth: depth + 1,
                    max_depth,
                    active_wall_ms: 0,
                    active_wall_timeout_ms: ATTEMPT_WALL_MS,
                    cooldown_deadline_ms: now_ms.saturating_add(1_800_000),
                    session_ref: None,
                    approved_protected_proof: None,
                    delegation_gen: DelegationGen(1),
                    child_delegation_gen: Some(parent_gen),
                    execution_trust: parent_trust,
                    return_evidence_ref: None,
                    active_turn_id: None,
                    active_driver_instance_id: None,
                    last_yielded_turn_id: None,
                    max_consecutive_failures: MAX_CONSECUTIVE_FAILURES,
                    no_progress: NoProgress::default(),
                    published_digests: BTreeSet::new(),
                    published_since_settle: false,
                    interruption: None,
                    resume_count: 0,
                    last_turn_tree: None,
                    turn_from_human: false,
                    awaits_resumed_children: false,
                },
            );
        }

        // Transition parent to WaitingChildren & invalidate active turn/driver execution slot.
        if let Some(p) = self.attempts.get_mut(&caller.attempt_id) {
            p.state = AttemptState::WaitingChildren;
            p.state_revision = parent_rev + 1;
            p.active_turn_id = None;
            p.active_driver_instance_id = None;
            p.last_yielded_turn_id = Some(
                p.last_yielded_turn_id
                    .map_or(caller.turn_id, |prev| TurnId(prev.0.max(caller.turn_id.0))),
            );
        }

        Ok(SpawnWorkersOutcome {
            child_attempt_ids: child_ids,
            delegation_gen: parent_gen,
        })
    }

    pub(super) fn spawn_single_from_batch(
        &mut self,
        req: &SpawnWorkerRequest,
        settings_floor: CapSet,
        now_ms: u64,
    ) -> Result<SpawnWorkerOutcome, KernelError> {
        let batch = SpawnWorkersRequest {
            caller: req.caller.clone(),
            workers: vec![SpawnWorkerItem {
                prompt: req.prompt.clone(),
                specialist: req.specialist.clone(),
                persist_bot_proposal: req.persist_bot_proposal,
            }],
        };
        let out = self.spawn_workers_with_floor(&batch, settings_floor, now_ms)?;
        Ok(SpawnWorkerOutcome {
            child_attempt_id: out.child_attempt_ids[0],
            delegation_gen: out.delegation_gen,
            yielded: true,
            proposal_id: None,
        })
    }

    /// Admits a read-only `ask_teammate` consultation (`B19`):
    /// reserves 1 `BudgetTurnKind::Teammate` turn + 1 `teammate_calls`, bounds effective cap to
    /// `CAP_READ_REPO ⊓ Cap(asker) ⊓ Cap(answerer)`, enforces depth limit 1 (no nested consult,
    /// no workspace, no `WorkItem`, no lease).
    pub fn admit_consult(
        &mut self,
        asker_attempt_id: AttemptId,
        answerer_bot_id: BotId,
        answerer_cap: CapSet,
        now_ms: u64,
    ) -> Result<(ConsultId, AdmittedTurn, CapSet), KernelError> {
        if answerer_bot_id.0.trim().is_empty() {
            return Err(KernelError::InvalidState(
                "answerer_bot_id must not be empty".to_string(),
            ));
        }
        let wid = {
            let a = self
                .attempts
                .get(&asker_attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", asker_attempt_id.0)))?;
            if a.state != AttemptState::Executing {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} must be Executing to consult a teammate",
                    asker_attempt_id.0
                )));
            }
            a.work_item_id
        };
        // Depth limit 1: prevent concurrent/nested consultations from the same asker turn.
        if self
            .delegation
            .consults
            .values()
            .any(|c| c.asker_attempt_id == asker_attempt_id && !c.finished)
        {
            return Err(KernelError::InvalidState(format!(
                "attempt {} already has an active teammate consultation (depth limit 1)",
                asker_attempt_id.0
            )));
        }

        let mut amount = match self.plan_turn(asker_attempt_id, BudgetTurnKind::Teammate, true) {
            Ok(a) => a,
            Err(e) => return Err(self.refuse_turn(asker_attempt_id, e, now_ms)),
        };
        amount.teammate_calls = 1;
        if let Some(component) = amount.first_excess(self.budget.available(wid)) {
            let refusal = KernelError::BudgetExhausted {
                work_item_id: wid.0,
                detail: component,
            };
            return Err(self.refuse_turn(asker_attempt_id, refusal, now_ms));
        }

        let asker_cap = self.cap_tree.effective_cap(asker_attempt_id)?;
        let effective_cap = CapSet::CAP_READ_REPO.meet(asker_cap).meet(answerer_cap);

        let reservation_id = self.budget.next_reservation_id();
        let consult_id = ConsultId(self.delegation.next_consult_id.saturating_add(1));

        let ev_reserved =
            self.reservation_event(asker_attempt_id, BudgetTurnKind::Teammate, true, amount, now_ms);
        let ev_started = self.attempt_event(
            asker_attempt_id,
            now_ms,
            KernelDomainEvent::TeammateConsultStarted {
                consult_id,
                asker_attempt_id,
                answerer_bot_id,
                effective_cap_bits: effective_cap.0,
            },
        );
        self.append_atomic(vec![ev_reserved, ev_started])?;
        self.budget.mark_started(wid, reservation_id);
        if let Some(rec) = self.delegation.consults.get_mut(&consult_id) {
            rec.reservation_id = Some(reservation_id);
        }

        Ok((
            consult_id,
            AdmittedTurn {
                reservation_id,
                wall_ms: amount.active_wall_ms,
            },
            effective_cap,
        ))
    }

    /// Wave 1 stub-compatible entry point delegating to [`Self::admit_consult`].
    pub fn start_teammate_consult(
        &mut self,
        asker_attempt_id: AttemptId,
        answerer_bot_id: BotId,
        now_ms: u64,
    ) -> Result<ConsultId, KernelError> {
        let floor = self.policy.host_cap();
        let (consult_id, _admitted, _eff_cap) =
            self.admit_consult(asker_attempt_id, answerer_bot_id, floor, now_ms)?;
        Ok(consult_id)
    }

    /// Settles a read-only teammate consultation (`B19`): charges actual turn usage plus
    /// `teammate_calls: 1`, folds `min(asker_trust, read_trust)` back into the asker's
    /// `ExecutionTrust`, and records `TeammateConsultFinished` in one atomic WAL transaction.
    pub fn finish_consult(
        &mut self,
        consult_id: ConsultId,
        succeeded: bool,
        read_trust: TrustLevel,
        usage: TurnUsage,
        now_ms: u64,
    ) -> Result<TrustLevel, KernelError> {
        let rec = self
            .delegation
            .consults
            .get(&consult_id)
            .cloned()
            .ok_or_else(|| KernelError::NotFound(format!("consult {}", consult_id.0)))?;
        if rec.finished {
            return Err(KernelError::InvalidState(format!(
                "consult {} is already finished",
                consult_id.0
            )));
        }

        let asker = self.attempts.get(&rec.asker_attempt_id).ok_or_else(|| {
            KernelError::NotFound(format!("attempt {}", rec.asker_attempt_id.0))
        })?;
        let wid = asker.work_item_id;
        let current_exec_trust = asker.execution_trust;
        let work_trust = self
            .work_items
            .get(&wid)
            .map_or(current_exec_trust, |w| w.trust);
        let effective_trust = TrustLevel::min_trust(work_trust, current_exec_trust);
        let folded_trust = TrustLevel::min_trust(effective_trust, read_trust);

        let mut envs = Vec::with_capacity(3);
        if let Some(res_id) = rec.reservation_id {
            if self.budget.reservation(wid, res_id).is_some() {
                let mut charged = self
                    .budget
                    .charge_for(wid, res_id, usage.tokens, usage.active_wall_ms)
                    .unwrap_or(RootBudget::ZERO);
                charged.teammate_calls = 1;
                envs.push(self.attempt_event(
                    rec.asker_attempt_id,
                    now_ms,
                    KernelDomainEvent::BudgetSettled {
                        reservation_id: res_id,
                        reported_tokens: usage.tokens,
                        charged,
                        active_wall_ms: usage.active_wall_ms,
                        tree_oid: usage.tree_oid,
                        new_deliverable: false,
                    },
                ));
            }
        }
        if folded_trust < current_exec_trust {
            envs.push(self.attempt_event(
                rec.asker_attempt_id,
                now_ms,
                KernelDomainEvent::AttemptTrustDowngraded {
                    from: current_exec_trust,
                    to: folded_trust,
                },
            ));
        }
        envs.push(self.attempt_event(
            rec.asker_attempt_id,
            now_ms,
            KernelDomainEvent::TeammateConsultFinished {
                consult_id,
                asker_attempt_id: rec.asker_attempt_id,
                answerer_bot_id: rec.answerer_bot_id,
                succeeded,
            },
        ));
        self.append_atomic(envs)?;
        if folded_trust < current_exec_trust {
            if let Some(a) = self.attempts.get_mut(&rec.asker_attempt_id) {
                a.execution_trust = folded_trust;
            }
        }
        Ok(folded_trust)
    }

    /// Wave 1 stub-compatible entry point delegating to [`Self::finish_consult`].
    pub fn finish_teammate_consult(
        &mut self,
        consult_id: ConsultId,
        succeeded: bool,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let _ = self.finish_consult(
            consult_id,
            succeeded,
            TrustLevel::InternalDerived,
            TurnUsage::default(),
            now_ms,
        )?;
        Ok(())
    }

    /// Closes any consultations left open (`finished: false`) across a crash/restart (`B19`).
    /// Emits `TeammateConsultFinished` with `succeeded: false`, folds `UntrustedExternal`
    /// (fail-closed) into the asker's execution trust, and settles any in-memory reservation
    /// still held. Returns the number of consults closed.
    pub(crate) fn close_open_consults_on_mount(&mut self, now_ms: u64) -> Result<usize, KernelError> {
        let open_ids: Vec<ConsultId> = self
            .delegation
            .consults
            .iter()
            .filter_map(|(cid, rec)| (!rec.finished).then_some(*cid))
            .collect();
        let mut closed = 0usize;
        for cid in open_ids {
            let Some(asker_id) = self.delegation.consults.get(&cid).map(|r| r.asker_attempt_id) else {
                continue;
            };
            if !self.attempts.contains_key(&asker_id) {
                continue;
            }
            self.finish_consult(
                cid,
                false,
                TrustLevel::UntrustedExternal,
                TurnUsage::default(),
                now_ms,
            )?;
            closed += 1;
        }
        Ok(closed)
    }

    /// Read-only view of a recorded consultation.
    pub fn consult(&self, consult_id: ConsultId) -> Option<&ConsultRecord> {
        self.delegation.consults.get(&consult_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestrator::NewWorkItem;
    use ade_proto::{RepoId, TargetRef, TrustLevel};
    use ade_workspace::CloneStrategy;
    use std::process::Command;

    #[test]
    fn close_open_consults_on_mount_recovers_after_crash_and_unblocks_asker() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let state = tmp.path().join("state");
        std::fs::create_dir_all(&repo).unwrap();
        for args in [
            vec!["init", "-b", "main"],
            vec!["config", "user.name", "Test"],
            vec!["config", "user.email", "test@local"],
        ] {
            assert!(Command::new("git").current_dir(&repo).args(args).status().unwrap().success());
        }
        std::fs::write(repo.join("README.md"), "init\n").unwrap();
        assert!(Command::new("git").current_dir(&repo).args(["add", "."]).status().unwrap().success());
        assert!(Command::new("git").current_dir(&repo).args(["commit", "-m", "init"]).status().unwrap().success());

        let wid;
        let aid;
        let cid;
        {
            let mut k = Kernel::new(
                RepoId(1),
                repo.clone(),
                &state,
                CloneStrategy::CowLocalNoHardlinks,
                2,
            )
            .unwrap();
            wid = k
                .create_root_work_item(
                    NewWorkItem {
                        title: "consult recovery".into(),
                        target_ref: TargetRef("refs/heads/main".into()),
                        declared_trust: TrustLevel::HumanAuthored,
                        dependencies: vec![],
                        budget: RootBudget {
                            turns: 10,
                            tokens: 1_000_000,
                            active_wall_ms: 1_000_000_000,
                            spawns: 2,
                            teammate_calls: 2,
                        },
                        plan_id: None,
                        dispatch_origin: None,
                        deferred_launch: None,
                    },
                    100,
                )
                .unwrap();
            aid = k.spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 101).unwrap();
            k.start_attempt(aid, 102).unwrap();
            let (consult_id, _, _) = k
                .admit_consult(aid, BotId("planner".into()), CapSet::CAP_READ_REPO, 103)
                .unwrap();
            cid = consult_id;
            assert!(!k.consult(cid).unwrap().finished);
        }

        // Simulate crash/reopen with an unfinished consult: Kernel::new must automatically
        // run close_open_consults_on_mount so ask_teammate is unblocked immediately on mount.
        let mut reopened = Kernel::new(
            RepoId(1),
            repo,
            &state,
            CloneStrategy::CowLocalNoHardlinks,
            2,
        )
        .unwrap();
        let closed = reopened.close_open_consults_on_mount(105).unwrap();
        assert_eq!(closed, 0, "mount already closed the open consult");
        let rec = reopened.consult(cid).unwrap();
        assert!(rec.finished);
        assert_eq!(rec.succeeded, Some(false));
        assert!(
            rec.reservation_id.is_some(),
            "replay must recover consult reservation_id"
        );
        assert!(
            reopened
                .budget
                .reservation(wid, rec.reservation_id.unwrap())
                .is_none(),
            "close_open_consults_on_mount must settle the orphaned budget reservation"
        );
        assert_eq!(
            reopened.attempts[&aid].execution_trust,
            TrustLevel::UntrustedExternal
        );

        // Subsequent ask_teammate succeeds once the orphaned consult is closed.
        let (cid2, _, _) = reopened
            .admit_consult(aid, BotId("planner".into()), CapSet::CAP_READ_REPO, 106)
            .unwrap();
        assert_ne!(cid2, cid);
    }
}
