//! Turn admission, settlement, top-up and plan totals (`docs/ade-spec.md` v2.2 B11~B14, T6.3).

use super::interruption_ops::turn_progressed;
use super::*;

/// Inbox subject of the B14 circuit breaker; plain exhaustion uses the empty subject.
const NO_PROGRESS_SUBJECT: &str = "no-progress";

impl Kernel {
    /// Budget the root work item can still reserve.
    pub fn root_budget(&self, work_item_id: WorkItemId) -> RootBudget {
        self.budget.available(work_item_id)
    }

    /// Initial budget plus every authenticated top-up.
    pub fn issued_root_budget(&self, work_item_id: WorkItemId) -> RootBudget {
        self.budget.issued(work_item_id)
    }

    /// Unallocated rest of an accepted dispatch plan.
    pub fn plan_budget_remaining(&self, plan_id: u64) -> Option<RootBudget> {
        self.budget.plan_remaining(plan_id)
    }

    /// Commits the events as one transaction, then folds and broadcasts them.
    pub(super) fn append_atomic(
        &mut self,
        mut envs: Vec<EventEnvelope>,
    ) -> Result<(), KernelError> {
        let Some(tx_id) = envs.first().map(|e| e.seq_id) else {
            return Ok(());
        };
        for env in &mut envs {
            env.transaction_id = tx_id;
        }
        self.wal.append_events_atomic(&envs)?;
        for env in envs {
            self.record_already_persisted(env);
        }
        Ok(())
    }

    /// Sole writer of budget balances and per-attempt usage. Runs on every persisted event, live
    /// and on replay.
    pub(super) fn fold_budget(&mut self, env: &EventEnvelope) {
        let closed = self.budget.apply(env);
        match &env.payload {
            KernelDomainEvent::BudgetReserved {
                kind, autonomous, ..
            } if *kind != BudgetTurnKind::Review => {
                if let Some(a) = env.attempt_id.and_then(|id| self.attempts.get_mut(&id)) {
                    a.turns_used = a.turns_used.saturating_add(1);
                    if !*autonomous {
                        a.no_progress = NoProgress::default();
                    }
                }
            }
            KernelDomainEvent::BudgetSettled {
                active_wall_ms,
                tree_oid,
                new_deliverable,
                ..
            } => {
                let Some(r) = closed.filter(|r| r.kind != BudgetTurnKind::Review) else {
                    return;
                };
                if let Some(a) = self.attempts.get_mut(&r.attempt_id) {
                    if turn_progressed(a, tree_oid.as_deref(), *new_deliverable) {
                        a.resume_count = 0;
                    }
                    if tree_oid.is_some() {
                        a.last_turn_tree.clone_from(tree_oid);
                    }
                    a.active_wall_ms = a.active_wall_ms.saturating_add(*active_wall_ms);
                    a.no_progress =
                        a.no_progress
                            .after_turn(r.autonomous, tree_oid.as_deref(), *new_deliverable);
                    a.published_since_settle = false;
                }
            }
            KernelDomainEvent::BudgetToppedUp { .. } => {
                for a in self.attempts.values_mut() {
                    if Some(a.work_item_id) == env.work_item_id {
                        a.no_progress = NoProgress::default();
                    }
                }
            }
            KernelDomainEvent::ArtifactPublished { artifact_ref, .. } => {
                if let Principal::Attempt(aid) = env.principal {
                    if let Some(a) = self.attempts.get_mut(&aid) {
                        if a.published_digests.insert(artifact_ref.content_hash) {
                            a.published_since_settle = true;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Ends a replay (T6.3 e): interrupted turns count as fully used.
    pub(super) fn forfeit_interrupted_turns(&mut self) {
        for r in self.budget.forfeit_open() {
            if r.kind == BudgetTurnKind::Review {
                continue;
            }
            if let Some(a) = self.attempts.get_mut(&r.attempt_id) {
                a.active_wall_ms = a.active_wall_ms.saturating_add(r.amount.active_wall_ms);
            }
        }
    }

    pub(super) fn attempt_turn_kind(&self, attempt_id: AttemptId) -> BudgetTurnKind {
        match self.attempts.get(&attempt_id) {
            Some(a) if a.parent_attempt_id.is_some() => BudgetTurnKind::Worker,
            _ => BudgetTurnKind::Coding,
        }
    }

    /// Decides whether one more turn may start and how much it must reserve. Changes nothing.
    pub(super) fn plan_turn(
        &self,
        attempt_id: AttemptId,
        kind: BudgetTurnKind,
        autonomous: bool,
    ) -> Result<RootBudget, KernelError> {
        let a = self
            .attempts
            .get(&attempt_id)
            .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
        let exhausted = |detail| KernelError::BudgetExhausted {
            work_item_id: a.work_item_id.0,
            detail,
        };
        let mut wall = match kind {
            BudgetTurnKind::Coding => self.turn_caps.coding_wall_ms,
            BudgetTurnKind::Worker | BudgetTurnKind::Review | BudgetTurnKind::Teammate => {
                self.turn_caps.assist_wall_ms
            }
        };
        if kind != BudgetTurnKind::Review {
            if a.turns_used >= a.max_turns {
                return Err(exhausted("attempt turn limit"));
            }
            wall = wall.min(a.active_wall_timeout_ms.saturating_sub(a.active_wall_ms));
            if autonomous && a.no_progress.failures() >= a.max_consecutive_failures {
                return Err(exhausted("no-progress limit"));
            }
        }
        if wall == 0 {
            return Err(exhausted("attempt active wall limit"));
        }
        let amount = RootBudget {
            turns: 1,
            tokens: self.turn_caps.tokens,
            active_wall_ms: wall,
            ..RootBudget::ZERO
        };
        match amount.first_excess(self.budget.available(a.work_item_id)) {
            Some(component) => Err(exhausted(component)),
            None => Ok(amount),
        }
    }

    /// Event that pays for a turn accepted by [`Self::plan_turn`]. The caller must commit it in
    /// the transaction that admits the turn.
    pub(super) fn reservation_event(
        &mut self,
        attempt_id: AttemptId,
        kind: BudgetTurnKind,
        autonomous: bool,
        amount: RootBudget,
        now_ms: u64,
    ) -> EventEnvelope {
        let reservation_id = self.budget.next_reservation_id();
        let turn_id = TurnId(u64::from(
            self.attempts
                .get(&attempt_id)
                .map_or(0, |a| a.turns_used)
                .saturating_add(1),
        ));
        self.attempt_event(
            attempt_id,
            now_ms,
            KernelDomainEvent::BudgetReserved {
                reservation_id,
                turn_id,
                kind,
                autonomous,
                amount,
            },
        )
    }

    /// Kernel event on an attempt that does not change its state revision.
    pub(super) fn attempt_event(
        &mut self,
        attempt_id: AttemptId,
        now_ms: u64,
        payload: KernelDomainEvent,
    ) -> EventEnvelope {
        let (wid, rev) = self
            .attempts
            .get(&attempt_id)
            .map_or((None, 0), |a| (Some(a.work_item_id), a.state_revision));
        let target_ref = wid
            .and_then(|w| self.work_items.get(&w))
            .map(|w| w.target_ref.clone());
        self.build_envelope(
            Principal::Kernel,
            target_ref,
            wid,
            Some(attempt_id),
            rev,
            rev,
            now_ms,
            payload,
        )
    }

    /// Hands the admitted turn to the driver that is about to start. A driver without an admitted
    /// turn, or a second driver for the same turn, must not run.
    pub fn take_admitted_turn(
        &mut self,
        attempt_id: AttemptId,
    ) -> Result<AdmittedTurn, KernelError> {
        let wid = self
            .attempts
            .get(&attempt_id)
            .map(|a| a.work_item_id)
            .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
        self.budget.take_admitted(wid, attempt_id).ok_or_else(|| {
            KernelError::InvalidState(format!(
                "attempt {} has no admitted turn to run",
                attempt_id.0
            ))
        })
    }

    /// Admits one read-only review turn, paid by the root budget of the reviewed attempt.
    pub fn admit_review_turn(
        &mut self,
        attempt_id: AttemptId,
        now_ms: u64,
    ) -> Result<AdmittedTurn, KernelError> {
        let kind = BudgetTurnKind::Review;
        let amount = match self.plan_turn(attempt_id, kind, true) {
            Ok(amount) => amount,
            Err(e) => return Err(self.refuse_turn(attempt_id, e, now_ms)),
        };
        let ev = self.reservation_event(attempt_id, kind, true, amount, now_ms);
        let id = self.budget.next_reservation_id();
        let wid = self.attempts[&attempt_id].work_item_id;
        self.append_atomic(vec![ev])?;
        self.budget.mark_started(wid, id);
        Ok(AdmittedTurn {
            reservation_id: id,
            wall_ms: amount.active_wall_ms,
        })
    }

    /// Settles one turn after its process ended: charges the actual usage, returns the rest, and
    /// trips the B14 breaker, all in one transaction. Settling a closed reservation is a no-op.
    /// Returns the total active wall clock of the attempt.
    pub fn settle_turn(
        &mut self,
        attempt_id: AttemptId,
        reservation_id: u64,
        usage: TurnUsage,
        now_ms: u64,
    ) -> Result<u64, KernelError> {
        let a = self
            .attempts
            .get(&attempt_id)
            .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
        let (wid, from_state, rev, epoch, total) = (
            a.work_item_id,
            a.state,
            a.state_revision,
            a.epoch,
            a.active_wall_ms,
        );
        let Some(r) = self
            .budget
            .reservation(wid, reservation_id)
            .filter(|r| r.attempt_id == attempt_id)
        else {
            return Ok(total);
        };
        let new_deliverable = a.published_since_settle;
        let failures = a
            .no_progress
            .after_turn(r.autonomous, usage.tree_oid.as_deref(), new_deliverable)
            .failures();
        let trips = r.kind != BudgetTurnKind::Review
            && failures >= a.max_consecutive_failures
            && !from_state.is_terminal();
        let charged = self
            .budget
            .charge_for(wid, reservation_id, usage.tokens, usage.active_wall_ms)
            .unwrap_or(RootBudget::ZERO);

        let mut envs = vec![self.attempt_event(
            attempt_id,
            now_ms,
            KernelDomainEvent::BudgetSettled {
                reservation_id,
                reported_tokens: usage.tokens,
                charged,
                active_wall_ms: usage.active_wall_ms,
                tree_oid: usage.tree_oid,
                new_deliverable,
            },
        )];
        let stops_here = trips && from_state == AttemptState::Executing;
        if stops_here {
            let mut ev = self.attempt_event(
                attempt_id,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: from_state,
                    to: AttemptState::WaitingHuman,
                    epoch,
                    reason: Some(WaitReason::BudgetExhausted),
                },
            );
            ev.state_revision_to = rev + 1;
            envs.push(ev);
        }
        if trips {
            envs.extend(self.budget_notice(
                attempt_id,
                NO_PROGRESS_SUBJECT,
                format!(
                    "Stopped after {failures} consecutive automatic turns without progress; \
                     send an instruction, top up the budget, or abort"
                ),
                now_ms,
            ));
        }
        self.append_atomic(envs)?;
        if stops_here {
            if let Some(a) = self.attempts.get_mut(&attempt_id) {
                a.state = AttemptState::WaitingHuman;
                a.state_revision = rev + 1;
            }
            self.sync_work_item_waiting_human(wid, attempt_id, now_ms)?;
        }
        Ok(self.attempts[&attempt_id].active_wall_ms)
    }

    /// Settlement events for turns that will never report: an admitted turn no driver took costs
    /// nothing beyond the turn itself, a taken one is charged in full.
    pub(super) fn close_turns_events(
        &mut self,
        attempt_id: AttemptId,
        now_ms: u64,
    ) -> Vec<EventEnvelope> {
        let open = self.budget.open_reservations(attempt_id);
        open.into_iter()
            .map(|r| {
                let used = if r.is_started() {
                    RootBudget {
                        turns: 0,
                        ..r.amount
                    }
                } else {
                    RootBudget::ZERO
                };
                self.attempt_event(
                    attempt_id,
                    now_ms,
                    KernelDomainEvent::BudgetSettled {
                        reservation_id: r.id,
                        reported_tokens: (!r.is_started()).then_some(0),
                        charged: used,
                        active_wall_ms: used.active_wall_ms,
                        tree_oid: None,
                        new_deliverable: false,
                    },
                )
            })
            .collect()
    }

    /// Blocking inbox notice for exhausted budget, unless the same notice is already open.
    fn budget_notice(
        &mut self,
        attempt_id: AttemptId,
        subject: &str,
        summary: String,
        now_ms: u64,
    ) -> Option<EventEnvelope> {
        let scope = AttentionScope::Attempt(attempt_id);
        let kind = AttentionKind::BudgetExhausted;
        if self.open_attention_key(scope, kind, subject).is_some() {
            return None;
        }
        let key = self.attention_key(scope, kind, subject);
        let label = if subject.is_empty() {
            "budget-exhausted"
        } else {
            subject
        };
        let work_item_id = self.attempts.get(&attempt_id).map(|a| a.work_item_id);
        Some(self.attempt_event(
            attempt_id,
            now_ms,
            KernelDomainEvent::AttentionRaised {
                attention: AttentionRequired {
                    key,
                    dedupe_key: format!("{label}:{}", attempt_id.0),
                    reason: WaitReason::BudgetExhausted,
                    blocking: true,
                    work_item_id,
                    attempt_id: Some(attempt_id),
                    request_id: None,
                    summary,
                    manifest_digest_hex: None,
                    protected_paths: Vec::new(),
                },
            },
        ))
    }

    /// Makes a refused turn visible in the inbox (T6.3 d) and returns the refusal. A cooling
    /// attempt stops waiting for its timer, because the timer cannot restore budget.
    pub(super) fn refuse_turn(
        &mut self,
        attempt_id: AttemptId,
        refusal: KernelError,
        now_ms: u64,
    ) -> KernelError {
        if !matches!(refusal, KernelError::BudgetExhausted { .. }) {
            return refusal;
        }
        let Some((wid, state, rev, epoch)) = self
            .attempts
            .get(&attempt_id)
            .map(|a| (a.work_item_id, a.state, a.state_revision, a.epoch))
        else {
            return refusal;
        };
        let mut envs = Vec::new();
        let leaves_cooldown = state == AttemptState::Cooldown;
        if leaves_cooldown {
            let mut ev = self.attempt_event(
                attempt_id,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: state,
                    to: AttemptState::WaitingHuman,
                    epoch,
                    reason: Some(WaitReason::BudgetExhausted),
                },
            );
            ev.state_revision_to = rev + 1;
            envs.push(ev);
        }
        envs.extend(self.budget_notice(attempt_id, "", refusal.to_string(), now_ms));
        if let Err(e) = self.append_atomic(envs) {
            return e;
        }
        if leaves_cooldown {
            if let Some(a) = self.attempts.get_mut(&attempt_id) {
                a.state = AttemptState::WaitingHuman;
                a.state_revision = rev + 1;
            }
            if let Err(e) = self.sync_work_item_waiting_human(wid, attempt_id, now_ms) {
                return e;
            }
        }
        refusal
    }

    /// Adds budget to one root work item (B12). Only an authenticated human command reaches this,
    /// and each command is accepted once, across restarts.
    pub fn top_up_budget(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::TopUpRootBudget>,
        work_item_id: WorkItemId,
        amounts: RootBudget,
        now_ms: u64,
    ) -> Result<RootBudget, KernelError> {
        let human = self.admit_human(
            &decision,
            &arbiter::TopUpRootBudget {
                work_item_id,
                amounts,
            },
        )?;
        let w = self
            .work_items
            .get(&work_item_id)
            .ok_or_else(|| KernelError::NotFound(format!("work item {}", work_item_id.0)))?;
        if w.state.is_terminal() {
            return Err(KernelError::InvalidState(format!(
                "work item {} is closed ({:?})",
                work_item_id.0, w.state
            )));
        }
        if amounts == RootBudget::ZERO
            || self
                .budget
                .issued(work_item_id)
                .checked_add(amounts)
                .is_none()
        {
            return Err(KernelError::InvalidState(
                "top-up amount must be positive and must not overflow the budget".to_string(),
            ));
        }
        let target_ref = w.target_ref.clone();
        let mut envs = vec![self.build_envelope(
            human.clone(),
            Some(target_ref.clone()),
            Some(work_item_id),
            None,
            0,
            0,
            now_ms,
            KernelDomainEvent::BudgetToppedUp {
                command_id: decision.command_id(),
                amounts,
            },
        )];
        let answered: Vec<(AttemptId, AttentionKey)> = self
            .open_attention_keys()
            .filter(|k| k.kind == AttentionKind::BudgetExhausted)
            .filter_map(|k| k.attempt_id().map(|aid| (aid, k.clone())))
            .filter(|(aid, _)| {
                self.attempts
                    .get(aid)
                    .is_some_and(|a| a.work_item_id == work_item_id)
            })
            .collect();
        for (aid, key) in answered {
            let rev = self.attempts[&aid].state_revision;
            envs.push(self.build_envelope(
                human.clone(),
                Some(target_ref.clone()),
                Some(work_item_id),
                Some(aid),
                rev,
                rev,
                now_ms,
                KernelDomainEvent::AttentionResolved {
                    key,
                    resolution: "budget-topped-up".to_string(),
                },
            ));
        }
        self.append_atomic(envs)?;
        Ok(self.budget.available(work_item_id))
    }

    /// Fixes the total budget of one dispatch plan (B13). `Human` authority means the user
    /// confirmed exactly these steps; `Kernel` marks an automatic dispatch.
    pub fn accept_dispatch_plan(
        &mut self,
        authority: DecisionAuthority<arbiter::AcceptDispatchPlan>,
        plan_digest: [u8; 32],
        now_ms: u64,
    ) -> Result<u64, KernelError> {
        let actor =
            self.admit_authority(&authority, &arbiter::AcceptDispatchPlan { plan_digest })?;
        let plan_id = self.budget.next_plan_id();
        let origin_command_id = actor.command_id;
        let plan_budget = self.root_budget_default;
        let env = self.build_envelope(
            actor,
            None,
            None,
            None,
            0,
            0,
            now_ms,
            KernelDomainEvent::DispatchPlanAccepted {
                plan_id,
                plan_digest,
                origin_command_id,
                plan_budget,
            },
        );
        self.emit(env)?;
        Ok(plan_id)
    }

    /// Even share of what is left of a plan for its next root work item, with `items_left` still
    /// to be created and at most `max_spawns` attempts for this one.
    pub fn plan_share(&self, plan_id: u64, items_left: u64, max_spawns: u64) -> Option<RootBudget> {
        let mut share = self.budget.plan_remaining(plan_id)?.split(items_left);
        share.spawns = share.spawns.min(max_spawns);
        Some(share)
    }

    /// Lowest trust among `declared` and everything the dependencies delivered (T4.4). The only
    /// trust computation used when a work item is created, whatever state its dependencies are in.
    pub fn fold_dependency_trust(
        &self,
        declared: TrustLevel,
        dependencies: &[WorkItemId],
    ) -> Result<TrustLevel, KernelError> {
        dependencies.iter().try_fold(declared, |acc, dep| {
            let w = self
                .work_items
                .get(dep)
                .ok_or_else(|| KernelError::NotFound(format!("dependency work item {}", dep.0)))?;
            let winner_trust = w
                .winner_attempt_id
                .and_then(|aid| self.attempts.get(&aid))
                .map_or(w.trust, |a| a.execution_trust);
            Ok(TrustLevel::min_trust(
                acc,
                TrustLevel::min_trust(w.trust, winner_trust),
            ))
        })
    }
}
