//! Authorization in the kernel: requests, grants, policy changes and the three effect
//! transactions (`docs/ade-spec.md` v2.2 §3 Domain 5 B25/B27/B31, Domain 8 B42, T4.8).
//!
//! Every decision reads its facts from current kernel state. Nothing that was true when a card, a
//! grant or an intent was created is trusted again later.

use ade_policy::{
    check_amendment, check_rule_source, deny_reason, entry_paths, is_protected_branch,
    known_digest, required_capability, review_amendment, AmendmentReview, DepObject, EntryBlobs,
    MAX_GRANTS_PER_WORK_ITEM,
};
use ade_proto::{
    AuthorizationSource, BotId, CapScope, DenyReason, IsolationCapabilities, PolicyDeps, RuleId, SectionKey,
};
use ade_workspace::{detect_protected_default_branch, resolve_branch_ref};

use super::*;
use crate::pinned_exec::PinnedExecutable;
use crate::wal::{CancelledIntent, TxPlan};

/// Current facts about one attempt, owned so that they can outlive a borrow of the kernel.
pub(super) struct ActionFacts {
    effective_cap: CapSet,
    trust: TrustLevel,
    isolation: IsolationCapabilities,
    chain: BTreeSet<BotId>,
    root_chain: BTreeSet<BotId>,
    work_item_id: WorkItemId,
    lineage: Vec<AttemptId>,
    work_live: bool,
    mount_generation: u64,
    resolved_target: Option<String>,
    repo_instance_id: RepoInstanceId,
    bot: BotId,
    entry_blobs: EntryBlobs,
}

impl ActionFacts {
    pub(super) fn ctx<'a>(&'a self, policy: &'a PolicyEnvelope, now_ms: u64) -> PolicyEvalContext<'a> {
        PolicyEvalContext {
            policy,
            cap_chain: &self.chain,
            root_cap_chain: &self.root_chain,
            effective_cap: self.effective_cap.meet(policy.host_cap()),
            trust: self.trust,
            isolation: &self.isolation,
            work_item_id: self.work_item_id,
            lineage: &self.lineage,
            work_live: self.work_live,
            mount_generation: self.mount_generation,
            now_ms,
            resolved_target: self.resolved_target.as_deref(),
            repo_instance_id: &self.repo_instance_id,
            bot: &self.bot,
            entry_blobs: &self.entry_blobs,
        }
    }

    pub(super) fn bot(&self) -> &BotId {
        &self.bot
    }

    /// For an attempt that is over: judges it as the Bot recorded in the log.
    pub(super) fn acting_as(mut self, bot: BotId) -> Self {
        self.bot = bot;
        self
    }

    pub(super) fn trust(&self) -> TrustLevel {
        self.trust
    }

    pub(super) fn work_item_id(&self) -> WorkItemId {
        self.work_item_id
    }

    pub(super) fn root(&self) -> AttemptId {
        self.lineage[self.lineage.len() - 1]
    }
}

fn is_push(class: ActionClass) -> bool {
    matches!(
        class,
        ActionClass::NonProtectedBranchPush | ActionClass::ProtectedBranchPush
    )
}

impl Kernel {
    /// Current policy. Changes go through [`Self::amend_policy`] and
    /// [`Self::revoke_standing_rule`].
    pub fn policy(&self) -> &PolicyEnvelope {
        &self.policy
    }

    /// Picks up a changed default branch before any decision that depends on `Protected`.
    pub(super) fn sync_default_branch(&mut self) {
        // On failure the branches known so far stay protected.
        if let Ok(branch) = detect_protected_default_branch(&self.authoritative_repo) {
            self.policy.protect_default_branch(&branch);
        }
    }

    /// Attempt, then its ancestors up to the root.
    pub(super) fn lineage(&self, attempt_id: AttemptId) -> Vec<AttemptId> {
        let mut out = vec![attempt_id];
        while let Some(parent) = out
            .last()
            .and_then(|id| self.attempts.get(id))
            .and_then(|a| a.parent_attempt_id)
        {
            if out.contains(&parent) {
                break;
            }
            out.push(parent);
        }
        out
    }

    /// `CapChain(a)`: Bots whose configured permissions bound any of these attempts.
    fn cap_chain(&self, lineage: &[AttemptId]) -> BTreeSet<BotId> {
        lineage
            .iter()
            .flat_map(|id| match self.attempt_bots.get(id) {
                Some(bots) => bots.clone(),
                None => BTreeSet::from([BotId::unassigned()]),
            })
            .collect()
    }

    /// Bot an attempt runs as. A child without a Bot of its own acts for the nearest ancestor.
    pub(super) fn attempt_bot(&self, attempt_id: AttemptId) -> BotId {
        self.lineage(attempt_id)
            .iter()
            .find_map(|id| self.own_bots.get(id).cloned())
            .unwrap_or_else(BotId::unassigned)
    }

    /// Current blobs of workspace files. A file that is missing or cannot be read has no entry,
    /// which no rule accepts.
    fn read_entry_blobs(
        &self,
        attempt_id: AttemptId,
        paths: impl IntoIterator<Item = String>,
    ) -> EntryBlobs {
        let workspace = self
            .attempts
            .get(&attempt_id)
            .and_then(|a| a.workspace_id)
            .and_then(|ws| self.workspaces.path(ws));
        let Some(workspace) = workspace else {
            return EntryBlobs::new();
        };
        paths
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter_map(|p| Some((p.clone(), working_blob_oid(workspace, &p).ok()??)))
            .collect()
    }

    pub(super) fn action_facts(
        &self,
        attempt_id: AttemptId,
        push_target: Option<&str>,
    ) -> Result<ActionFacts, KernelError> {
        let a = self
            .attempts
            .get(&attempt_id)
            .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
        let w = self
            .work_items
            .get(&a.work_item_id)
            .ok_or_else(|| KernelError::NotFound(format!("work item {}", a.work_item_id.0)))?;
        let lineage = self.lineage(attempt_id);
        let root = lineage[lineage.len() - 1];
        let drifted = |id: &AttemptId| {
            self.attempts
                .get(id)
                .is_none_or(|a| a.spec_revision != w.spec_revision)
        };
        Ok(ActionFacts {
            effective_cap: self.cap_tree.effective_cap(attempt_id)?,
            trust: TrustLevel::min_trust(w.trust, a.execution_trust),
            isolation: self.attempt_isolation(attempt_id),
            chain: self.cap_chain(&lineage),
            root_chain: self.cap_chain(&[root]),
            work_item_id: w.id,
            work_live: !w.state.is_terminal()
                && !a.state.is_terminal()
                && !lineage.iter().any(drifted),
            lineage,
            mount_generation: self.mount_generation,
            // An alias or an unreadable reference resolves to nothing usable, which the policy
            // treats as protected.
            resolved_target: push_target.map(|t| {
                resolve_branch_ref(&self.authoritative_repo, t).unwrap_or_default()
            }),
            repo_instance_id: self.repo_instance_id.clone(),
            bot: self.attempt_bot(attempt_id),
            entry_blobs: EntryBlobs::new(),
        })
    }

    pub(super) fn manifest_facts(
        &self,
        manifest: &ActionManifest,
    ) -> Result<ActionFacts, KernelError> {
        let push = is_push(manifest.action_class).then_some(manifest.target_resource.as_str());
        let mut facts = self.action_facts(manifest.attempt_id, push)?;
        let mut paths = entry_paths(manifest, &facts.ctx(&self.policy, 0));
        paths.extend(manifest.identity.entry_closure.iter().map(|e| e.path.clone()));
        facts.entry_blobs = self.read_entry_blobs(manifest.attempt_id, paths);
        Ok(facts)
    }

    /// Dependencies of an action by this attempt under the current policy.
    pub fn action_policy_deps(&self, attempt_id: AttemptId) -> Result<PolicyDeps, KernelError> {
        self.policy
            .issue_deps(&DepObject::Action, &self.cap_chain(&self.lineage(attempt_id)))
            .ok_or(KernelError::Policy(PolicyError::StalePolicyDeps))
    }

    pub(super) fn action_deps_valid(&self, attempt_id: AttemptId, deps: &PolicyDeps) -> bool {
        let chain = self.cap_chain(&self.lineage(attempt_id));
        self.policy.deps_valid(deps, &DepObject::Action, &chain)
    }

    pub(super) fn candidate_policy_deps(
        &self,
        target_ref: &TargetRef,
    ) -> Result<PolicyDeps, KernelError> {
        self.policy
            .issue_deps(
                &DepObject::VerifiedCandidate(target_ref.clone()),
                &BTreeSet::new(),
            )
            .ok_or(KernelError::Policy(PolicyError::StalePolicyDeps))
    }

    /// Binds an attempt to the Bots that bound its permissions: first the Bot it runs as, then every
    /// creator up the specialist chain, each with a digest of its configured permissions.
    pub fn bind_attempt_bots(
        &mut self,
        attempt_id: AttemptId,
        bots: Vec<(BotId, [u8; 32])>,
    ) -> Result<(), KernelError> {
        if !self.attempts.contains_key(&attempt_id) {
            return Err(KernelError::NotFound(format!("attempt {}", attempt_id.0)));
        }
        if bots.is_empty() {
            return Err(KernelError::InvalidState("an attempt needs a Bot".to_string()));
        }
        self.own_bots.insert(attempt_id, bots[0].0.clone());
        let ids = bots.iter().map(|(id, _)| id.clone()).collect();
        for (id, digest) in bots {
            self.policy.set_bot(id, digest);
        }
        self.attempt_bots.insert(attempt_id, ids);
        Ok(())
    }

    /// Applies edited Bot settings to the Bots this kernel already depends on. A Bot missing from
    /// `current` was deleted, which invalidates everything that depends on it.
    pub fn sync_bot_permissions(&mut self, current: &BTreeMap<BotId, [u8; 32]>) {
        let bound: BTreeSet<BotId> = self.attempt_bots.values().flatten().cloned().collect();
        for bot in bound {
            match current.get(&bot) {
                Some(digest) => self.policy.set_bot(bot, *digest),
                None => self.policy.remove_bot(&bot),
            }
        }
    }

    /// Records what the sandbox of the attempt's current process enforces (B16). Reported at every
    /// launch; an attempt without a report counts as unisolated.
    pub fn report_isolation(&mut self, attempt_id: AttemptId, enforced: Option<IsolationCapabilities>) {
        match enforced {
            Some(caps) => self.isolation.insert(attempt_id, caps),
            None => self.isolation.remove(&attempt_id),
        };
    }

    pub fn attempt_isolation(&self, attempt_id: AttemptId) -> IsolationCapabilities {
        self.isolation
            .get(&attempt_id)
            .cloned()
            .unwrap_or_else(|| IsolationCapabilities::tier0_local("none", "nothing reported"))
    }

    pub fn execution_trust(&self, attempt_id: AttemptId) -> Result<TrustLevel, KernelError> {
        Ok(self.action_facts(attempt_id, None)?.trust)
    }

    /// Folds the trust of something the attempt reads (an injected memory, an answer) into its
    /// `ExecutionTrust`, which never rises (B18). Returns the resulting trust.
    pub fn fold_execution_trust(
        &mut self,
        attempt_id: AttemptId,
        input: TrustLevel,
        now_ms: u64,
    ) -> Result<TrustLevel, KernelError> {
        let trust = self.execution_trust(attempt_id)?;
        let folded = TrustLevel::min_trust(trust, input);
        let a = &self.attempts[&attempt_id];
        if folded < a.execution_trust {
            let (wid, from, rev) = (a.work_item_id, a.execution_trust, a.state_revision);
            let target_ref = self.work_items.get(&wid).map(|w| w.target_ref.clone());
            let env = self.build_envelope(
                Principal::Kernel,
                target_ref,
                Some(wid),
                Some(attempt_id),
                rev,
                rev,
                now_ms,
                KernelDomainEvent::AttemptTrustDowngraded { from, to: folded },
            );
            self.emit(env)?;
            if let Some(a) = self.attempts.get_mut(&attempt_id) {
                a.execution_trust = folded;
            }
        }
        Ok(folded)
    }

    pub fn issue_scoped_grant(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::IssueScopedGrant>,
        terms: arbiter::IssueScopedGrant,
        now_ms: u64,
    ) -> Result<GrantId, KernelError> {
        let human = self.admit_human(&decision, &terms)?;
        self.sync_default_branch();
        if self.live_grants(terms.work_item_id) >= MAX_GRANTS_PER_WORK_ITEM {
            return Err(PolicyError::GrantLimit("a work item may hold at most 10 grants").into());
        }
        let facts = self.action_facts(terms.root_attempt_id, None)?;
        if facts.trust == TrustLevel::UntrustedExternal && !terms.taint_ack {
            return Err(PolicyError::TaintNotCovered.into());
        }
        let grant_id = GrantId(self.next_grant_id);
        let grant = ScopedGrant::issue(
            grant_id,
            &terms,
            human.principal.clone(),
            &facts.ctx(&self.policy, now_ms),
        )?;
        self.next_grant_id += 1;
        let rev = self.policy.revision();
        let env = self.build_envelope(
            human,
            None,
            Some(terms.work_item_id),
            Some(terms.root_attempt_id),
            rev,
            rev,
            now_ms,
            Self::grant_issued_event(&grant, rev),
        );
        self.wal.persist_scoped_grant(&grant, &env)?;
        self.record_already_persisted(env);
        self.grants.push(grant);
        Ok(grant_id)
    }

    pub(super) fn live_grants(&self, work_item_id: WorkItemId) -> usize {
        self.grants
            .iter()
            .filter(|g| g.scope.work_item_id == work_item_id && g.revoked_at_ms.is_none())
            .count()
    }

    pub(super) fn grant_issued_event(grant: &ScopedGrant, revision: u64) -> KernelDomainEvent {
        KernelDomainEvent::ScopedGrantIssued {
            grant_id: grant.grant_id,
            action_class: grant.action_class,
            target_pattern: grant.target_pattern.clone(),
            max_uses: grant.remaining_uses,
            expires_at_ms: grant.expires_at_ms,
            policy_revision: revision,
            scope: Some(grant.scope),
            taint_ack: grant.taint_ack,
            policy_deps: Some(grant.policy_deps),
        }
    }

    /// Ends a grant and cancels every undispatched effect it authorized.
    pub fn revoke_scoped_grant(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::RevokeScopedGrant>,
        grant_id: GrantId,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let human = self.admit_human(&decision, &arbiter::RevokeScopedGrant { grant_id })?;
        let idx = self
            .grants
            .iter()
            .position(|g| g.grant_id == grant_id && g.revoked_at_ms.is_none())
            .ok_or_else(|| KernelError::NotFound(format!("active grant {}", grant_id.0)))?;
        let rev = self.policy.revision();
        let env = self.build_envelope(
            human,
            None,
            Some(self.grants[idx].scope.work_item_id),
            Some(self.grants[idx].scope.root_attempt_id),
            rev,
            rev,
            now_ms,
            KernelDomainEvent::ScopedGrantRevoked { grant_id },
        );
        let cancelled = self.cancel_intents(now_ms, env.seq_id, |_, e| {
            (e.authorization == Some(AuthorizationSource::Grant(grant_id)))
                .then(|| "its grant was revoked".to_string())
        })?;
        self.wal.commit(TxPlan {
            events: std::slice::from_ref(&env),
            revoked_grant: Some((grant_id, now_ms)),
            cancelled: &cancelled,
            ..Default::default()
        })?;
        self.grants[idx].revoked_at_ms = Some(now_ms);
        self.record_already_persisted(env);
        for c in cancelled {
            self.record_already_persisted(c.event);
        }
        Ok(())
    }

    fn amended_policy(&self, terms: &arbiter::AmendPolicy) -> Result<PolicyEnvelope, PolicyError> {
        self.policy.amend(PolicyChange {
            host_cap: Some(CapSet(terms.cap_after_bits)),
            protected_paths: terms.protected_paths.clone(),
            protected_branches: terms.protected_branches.clone(),
            auto_continue: terms.auto_continue,
            auto_complete_noncode: terms.auto_complete_noncode,
            auto_merge: terms.auto_merge.clone(),
            ..Default::default()
        })
    }

    /// `ΔCap`, `ΔAuto` and `PresenceRequired` of a change, computed from the policy itself.
    pub fn review_policy_change(
        &self,
        terms: &arbiter::AmendPolicy,
    ) -> Result<AmendmentReview, KernelError> {
        Ok(review_amendment(&self.policy, &self.amended_policy(terms)?, None))
    }

    /// Changes the policy (B33). Whether presence is needed follows from the two policies; the
    /// request cannot state it. Returns the new revision and what the change allows in addition.
    pub fn amend_policy(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::AmendPolicy>,
        terms: arbiter::AmendPolicy,
        now_ms: u64,
    ) -> Result<(u64, AmendmentReview), KernelError> {
        let human = self.admit_human(&decision, &terms)?;
        self.sync_default_branch();
        let next = self.amended_policy(&terms)?;
        let auth = decision.auth_method();
        let review = check_amendment(&self.policy, &next, terms.expected_revision, None, auth)?;
        let changed = |key: &SectionKey| review.changed_sections.contains(key);
        let protected = changed(&SectionKey::Protected);
        let payload = KernelDomainEvent::PolicyAmended {
            old_revision: self.policy.revision(),
            new_revision: next.revision(),
            summary: terms.summary,
            host_cap_bits: changed(&SectionKey::Cap(CapScope::Host)).then_some(next.host_cap().0),
            protected_paths: protected.then(|| next.protected_paths().to_vec()),
            protected_branches: protected.then(|| next.protected_branches().to_vec()),
            auto_continue: changed(&SectionKey::Autonomy).then_some(next.auto_continue()),
            auto_complete_noncode: changed(&SectionKey::Autonomy)
                .then_some(next.auto_complete_noncode()),
            auto_merge: changed(&SectionKey::Autonomy).then(|| next.auto_merge().clone()),
            changed_sections: review.changed_sections.clone(),
        };
        let revision = self.commit_policy(next, human, vec![payload], now_ms)?;
        Ok((revision, review))
    }

    /// Ends a standing rule. Undispatched effects that rest on it are cancelled in the same
    /// transaction; effects of other rules are untouched (T4.8 f).
    pub fn revoke_standing_rule(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::RevokeStandingRule>,
        rule_id: RuleId,
        now_ms: u64,
    ) -> Result<u64, KernelError> {
        let human = self.admit_human(&decision, &arbiter::RevokeStandingRule { rule_id })?;
        let next = self.policy.amend(PolicyChange {
            revoke_rule: Some((rule_id, decision.user().clone(), now_ms)),
            ..Default::default()
        })?;
        let amended = KernelDomainEvent::PolicyAmended {
            old_revision: self.policy.revision(),
            new_revision: next.revision(),
            summary: format!("standing rule {} revoked", rule_id.0),
            changed_sections: vec![SectionKey::Rule(rule_id)],
            host_cap_bits: None,
            protected_paths: None,
            protected_branches: None,
            auto_continue: None,
            auto_complete_noncode: None,
            auto_merge: None,
        };
        let revoked = KernelDomainEvent::StandingRuleRevoked { rule_id };
        self.commit_policy(next, human, vec![amended, revoked], now_ms)
    }

    /// Persists a policy change and its cancellations first, then switches to the new policy.
    pub(super) fn commit_policy(
        &mut self,
        next: PolicyEnvelope,
        human: ActorStamp,
        payloads: Vec<KernelDomainEvent>,
        now_ms: u64,
    ) -> Result<u64, KernelError> {
        let (from, to) = (self.policy.revision(), next.revision());
        let tx_id = self.next_seq;
        let mut envs: Vec<EventEnvelope> = payloads
            .into_iter()
            .map(|p| self.build_envelope(human.clone(), None, None, None, from, to, now_ms, p))
            .collect();
        for env in &mut envs {
            env.transaction_id = tx_id;
        }
        let cancelled =
            self.cancel_intents(now_ms, tx_id, |k, e| k.source_ended(e, &next, now_ms))?;
        self.wal.commit(TxPlan { events: &envs, cancelled: &cancelled, ..Default::default() })?;
        self.cap_tree.set_host_max(next.host_cap());
        self.policy = next;
        for env in envs.into_iter().chain(cancelled.into_iter().map(|c| c.event)) {
            self.record_already_persisted(env);
        }
        Ok(to)
    }

    /// Builds cancellations, as part of transaction `tx_id`, for every `Intent` for which `ended`
    /// gives a reason.
    fn cancel_intents(
        &mut self,
        now_ms: u64,
        tx_id: u64,
        ended: impl Fn(&Self, &EffectRecord) -> Option<String>,
    ) -> Result<Vec<CancelledIntent>, KernelError> {
        let mut out = Vec::new();
        for effect in self.wal.load_effects()? {
            if effect.phase != EffectPhase::Intent || self.legacy_intents.contains(&effect.effect_id)
            {
                continue;
            }
            if let Some(reason) = ended(self, &effect) {
                let mut event = self.cancellation_event(&effect, reason, now_ms);
                event.transaction_id = tx_id;
                out.push(CancelledIntent {
                    effect_id: effect.effect_id,
                    event,
                });
            }
        }
        Ok(out)
    }

    fn cancellation_event(
        &mut self,
        effect: &EffectRecord,
        reason: String,
        now_ms: u64,
    ) -> EventEnvelope {
        self.build_envelope(
            Principal::Kernel,
            None,
            None,
            Some(effect.attempt_id),
            0,
            0,
            now_ms,
            KernelDomainEvent::EffectPhaseChanged {
                effect_id: effect.effect_id,
                from: EffectPhase::Intent,
                to: EffectPhase::CancelledBeforeDispatch,
                detail: reason,
            },
        )
    }

    /// `¬SourceStillValid(src(e), s)` of T4.8 (f): why the effect may no longer be dispatched.
    fn source_ended(
        &self,
        effect: &EffectRecord,
        policy: &PolicyEnvelope,
        now_ms: u64,
    ) -> Option<String> {
        let push = is_push(effect.action_class).then_some(effect.target_resource.as_str());
        let mut facts = match self.action_facts(effect.attempt_id, push) {
            Ok(facts) => facts,
            Err(e) => return Some(format!("its attempt cannot be evaluated: {e}")),
        };
        if let Some(AuthorizationSource::Rule(id, _)) = effect.authorization {
            let closure = policy.rule(id).into_iter().flat_map(|r| &r.action_predicate.entry_closure);
            let paths = closure.map(|e| e.path.clone());
            facts.entry_blobs = self.read_entry_blobs(effect.attempt_id, paths);
        }
        let ctx = facts.ctx(policy, now_ms);
        let (Some(source), Some(deps)) = (effect.authorization, effect.policy_deps) else {
            return Some("it has no recorded authorization".to_string());
        };
        if !ctx.work_live {
            return Some("its attempt or work item has ended or drifted".to_string());
        }
        if !policy.deps_valid(&deps, &DepObject::Action, ctx.cap_chain) {
            return Some(PolicyError::StalePolicyDeps.to_string());
        }
        if !required_capability(effect.action_class).le(ctx.effective_cap) {
            return Some("the attempt lost the required capability".to_string());
        }
        // Only a human decision about this very request may reach a protected branch.
        let reaches_protected = push.is_some_and(|t| {
            let protected = policy.protected_branches();
            is_protected_branch(t, protected)
                || ctx
                    .resolved_target
                    .is_some_and(|r| is_protected_branch(r, protected))
        });
        if reaches_protected && !matches!(source, AuthorizationSource::Token(_)) {
            return Some("its target is now a protected branch".to_string());
        }
        match source {
            // The token was consumed in Tx1 for exactly this effect; the checks above cover the
            // policy, the attempt and the work item it was issued for.
            AuthorizationSource::Token(_) => None,
            AuthorizationSource::Grant(id) => match self.grants.iter().find(|g| g.grant_id == id) {
                Some(grant) => grant.check_source(&ctx).err().map(|e| e.to_string()),
                None => Some("its grant does not exist".to_string()),
            },
            AuthorizationSource::Rule(rule, proof) => {
                let object = DepObject::ExecuteStandingRule(rule);
                let exe = effect.exe_digest.and_then(known_digest);
                let checked = match policy.rule(rule) {
                    Some(r) if policy.deps_valid(&proof.policy_deps, &object, ctx.cap_chain) => {
                        check_rule_source(r, exe, &ctx)
                    }
                    _ => Err(PolicyError::StalePolicyDeps),
                };
                checked
                    .err()
                    .map(|e| format!("standing rule {} no longer applies: {e}", rule.0))
            }
            // Merges have their own protocol (stage 9); nothing dispatches them as effects.
            AuthorizationSource::AutoMerge(_) => Some("auto-merge is not enabled".to_string()),
        }
    }

    pub fn request_action(
        &mut self,
        attempt_id: AttemptId,
        manifest: ActionManifest,
        now_ms: u64,
    ) -> Result<Option<EffectId>, KernelError> {
        self.request_action_with_note(attempt_id, manifest, None, now_ms)
    }

    /// Evaluates an action request. `Ok(Some(effect))`: a standing rule allowed it, or a grant
    /// did and one use was deducted. `bot_note` is shown on the card as unverified text and has
    /// no influence on the decision. `Ok(None)`: it waits for a human, with a card in the inbox. A denial is an error
    /// and leaves only an `AuthorizationDenied` event; the attempt keeps running.
    pub fn request_action_with_note(
        &mut self,
        attempt_id: AttemptId,
        manifest: ActionManifest,
        bot_note: Option<String>,
        now_ms: u64,
    ) -> Result<Option<EffectId>, KernelError> {
        let (wid, target_ref, rev_from) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            if a.state != AttemptState::Executing {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} must be Executing",
                    attempt_id.0
                )));
            }
            let w = self.work_items.get(&a.work_item_id).ok_or_else(|| {
                KernelError::NotFound(format!("work item {}", a.work_item_id.0))
            })?;
            (w.id, w.target_ref.clone(), a.state_revision)
        };
        if manifest.attempt_id != attempt_id {
            return Err(KernelError::InvalidState(
                "manifest belongs to another attempt".to_string(),
            ));
        }
        self.sync_default_branch();
        let facts = self.manifest_facts(&manifest)?;
        let decision =
            evaluate_action(&manifest, &facts.ctx(&self.policy, now_ms), &self.grants);

        match decision {
            AuthorizationDecision::Deny { reason } => {
                let env = self.build_envelope(
                    Principal::Kernel,
                    Some(target_ref),
                    Some(wid),
                    Some(attempt_id),
                    rev_from,
                    rev_from,
                    now_ms,
                    KernelDomainEvent::AuthorizationDenied {
                        request_id: manifest.request_id,
                        manifest_digest: manifest.canonical_digest(),
                        reason,
                    },
                );
                self.emit(env)?;
                Err(KernelError::AuthorizationDenied(reason))
            }
            AuthorizationDecision::Allow { source, .. } => {
                let grant_id = match source {
                    AuthorizationSource::Grant(grant_id) => grant_id,
                    AuthorizationSource::Rule(rule, proof) => {
                        let detail = format!("standing rule {}", rule.0);
                        let effect = self.new_effect(&manifest, source, detail);
                        let env = self.build_envelope(
                            Principal::Policy(proof.kind),
                            Some(target_ref),
                            Some(wid),
                            Some(attempt_id),
                            rev_from,
                            rev_from,
                            now_ms,
                            Self::rule_applied_event(&manifest, &effect, proof),
                        );
                        self.wal.tx1_record_policy_intent(&effect, &env)?;
                        self.record_already_persisted(env);
                        return Ok(Some(effect.effect_id));
                    }
                    // `evaluate_action` never names these: a token follows a human decision, and
                    // merges have their own protocol.
                    AuthorizationSource::Token(_) | AuthorizationSource::AutoMerge(_) => {
                        return Err(KernelError::AuthorizationDenied(DenyReason::ManifestMismatch));
                    }
                };
                let idx = self
                    .grants
                    .iter()
                    .position(|g| g.grant_id == grant_id)
                    .ok_or_else(|| KernelError::NotFound(format!("grant {}", grant_id.0)))?;
                let effect = self.new_effect(&manifest, source, format!("scoped grant {}", grant_id.0));
                let effect_id = effect.effect_id;
                let env = self.build_envelope(
                    Principal::Kernel,
                    Some(target_ref),
                    Some(wid),
                    Some(attempt_id),
                    rev_from,
                    rev_from,
                    now_ms,
                    KernelDomainEvent::ScopedGrantUsedAndEffectIntent {
                        grant_id,
                        effect_id,
                        action_class: manifest.action_class,
                        target_resource: manifest.target_resource,
                        remaining_uses: self.grants[idx].remaining_uses.saturating_sub(1),
                    },
                );
                self.wal.tx1_deduct_scoped_grant_and_record_intent(
                    &mut self.grants[idx],
                    now_ms,
                    &effect,
                    &env,
                )?;
                self.record_already_persisted(env);
                Ok(Some(effect_id))
            }
            AuthorizationDecision::RequireHumanApproval {
                reason,
                protected_paths,
                ..
            } => {
                self.raise_approval_card(
                    (wid, target_ref),
                    manifest,
                    reason,
                    protected_paths,
                    bot_note,
                    now_ms,
                )?;
                Ok(None)
            }
        }
    }

    /// Freezes the attempt in `WaitingHuman(Approval)` and posts the card.
    fn raise_approval_card(
        &mut self,
        (wid, target_ref): (WorkItemId, TargetRef),
        manifest: ActionManifest,
        reason: String,
        protected_paths: Vec<String>,
        bot_note: Option<String>,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let attempt_id = manifest.attempt_id;
        // F-02: Capture the working tree at request time, so that approval can reject any
        // mutation made in between.
        let live_tree = self.attempts[&attempt_id]
            .workspace_id
            .and_then(|ws| self.workspaces.path(ws))
            .and_then(|p| compute_working_tree_oid(p).ok());
        let manifest_is_hex_oid =
            manifest.tree_oid.len() == 40 && manifest.tree_oid.chars().all(|c| c.is_ascii_hexdigit());
        if manifest_is_hex_oid && live_tree.as_ref().is_some_and(|t| *t != manifest.tree_oid) {
            return Err(KernelError::InvalidState(
                "manifest tree_oid does not match live workspace tree".to_string(),
            ));
        }
        let frozen_tree = match live_tree {
            Some(tree) if !manifest_is_hex_oid => tree,
            _ => manifest.tree_oid.clone(),
        };
        let request_id = manifest.request_id;
        let rev_from = self.attempts[&attempt_id].state_revision;
        let rev_to = rev_from + 1;
        let requested = self.build_envelope(
            Principal::Attempt(attempt_id),
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_from,
            rev_to,
            now_ms,
            KernelDomainEvent::ApprovalRequested {
                request_id,
                manifest: manifest.clone(),
                protected_paths: protected_paths.clone(),
                bot_note,
            },
        );
        let card = self.build_card(&manifest, now_ms)?;
        let offered = self.build_envelope(
            Principal::Kernel,
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_to,
            rev_to,
            now_ms,
            KernelDomainEvent::AuthorizationCardRaised {
                request_id,
                manifest_digest: card.manifest_digest,
                risk: card.risk,
                execution_trust: card.execution_trust,
                offered_tiers: card.offered_tiers,
                scope_digest: card.scope_digest,
            },
        );
        let attention = AttentionRequired {
            key: self.attention_key(
                AttentionScope::Attempt(attempt_id),
                AttentionKind::Approval,
                &request_id.0.to_string(),
            ),
            dedupe_key: format!("approval:{}:{}", attempt_id.0, request_id.0),
            reason: WaitReason::Approval,
            blocking: true,
            work_item_id: Some(wid),
            attempt_id: Some(attempt_id),
            request_id: Some(request_id),
            summary: reason,
            manifest_digest_hex: Some(manifest.canonical_digest_hex()),
            protected_paths,
        };
        let raised = self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(wid),
            Some(attempt_id),
            rev_to,
            rev_to,
            now_ms,
            KernelDomainEvent::AttentionRaised { attention },
        );
        self.append_atomic(vec![requested, offered, raised])?;
        if let Some(a) = self.attempts.get_mut(&attempt_id) {
            a.state = AttemptState::WaitingHuman;
            a.state_revision = rev_to;
            a.pending_manifest = Some(manifest);
            a.pending_approval_tree_oid = Some(frozen_tree);
        }
        Ok(())
    }

    /// Allocates the ledger entry of an action that `source` just allowed.
    pub(super) fn new_effect(
        &mut self,
        manifest: &ActionManifest,
        source: AuthorizationSource,
        detail: String,
    ) -> EffectRecord {
        let effect_id = EffectId(self.next_effect_id);
        self.next_effect_id += 1;
        EffectRecord {
            effect_id,
            attempt_id: manifest.attempt_id,
            action_class: manifest.action_class,
            target_resource: manifest.target_resource.clone(),
            operation_id: format!("op-{}-{}", manifest.attempt_id.0, effect_id.0),
            phase: EffectPhase::Intent,
            detail,
            authorization: Some(source),
            policy_deps: Some(manifest.policy_deps),
            exe_digest: Some(manifest.exe_digest),
        }
    }

    /// Part of Tx1 that repeats the decision with current facts: `EffectiveCap`, trust,
    /// enforced isolation and policy dependencies. A card raised before the policy was tightened
    /// cannot be approved, whoever approves it.
    pub(super) fn recheck_before_approval(
        &mut self,
        manifest: &ActionManifest,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        self.sync_default_branch();
        let facts = self.manifest_facts(manifest)?;
        let ctx = facts.ctx(&self.policy, now_ms);
        if let Some(reason) = deny_reason(manifest, &ctx) {
            return Err(KernelError::AuthorizationDenied(reason));
        }
        if !ctx.work_live {
            return Err(KernelError::InvalidState(
                "work item has ended or its specification drifted".to_string(),
            ));
        }
        Ok(())
    }

    /// Tx2. Re-checks the authority behind the effect; if it has ended, the effect becomes
    /// `CancelledBeforeDispatch` and is never executed.
    pub fn mark_effect_dispatching(
        &mut self,
        effect_id: EffectId,
        attempt_id: AttemptId,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        if self.legacy_intents.contains(&effect_id) {
            return Err(KernelError::RecoveryBlocked(format!(
                "effect {} was authorized before schema v4; request it again",
                effect_id.0
            )));
        }
        let effect = self.wal.load_effect(effect_id)?;
        if effect.attempt_id != attempt_id {
            return Err(KernelError::InvalidState(format!(
                "effect {} belongs to attempt {}",
                effect_id.0, effect.attempt_id.0
            )));
        }
        if !effect.phase.can_dispatch() {
            return Err(KernelError::EffectNotDispatchable(effect_id.0, effect.phase));
        }
        self.sync_default_branch();
        if let Some(reason) = self.source_ended(&effect, &self.policy, now_ms) {
            let env = self.cancellation_event(&effect, reason.clone(), now_ms);
            self.wal.tx2_cancel_before_dispatch(effect_id, &env)?;
            self.record_already_persisted(env);
            return Err(KernelError::CancelledBeforeDispatch(effect_id.0, reason));
        }
        let env = self.build_envelope(
            Principal::Kernel,
            None,
            None,
            Some(attempt_id),
            0,
            0,
            now_ms,
            KernelDomainEvent::EffectPhaseChanged {
                effect_id,
                from: EffectPhase::Intent,
                to: EffectPhase::Dispatching,
                detail: "dispatching".to_string(),
            },
        );
        self.wal.tx2_mark_dispatching(effect_id, &env)?;
        self.record_already_persisted(env);
        Ok(())
    }

    /// Copies the executable of a dispatched effect into kernel-private storage. Fails if the file
    /// is no longer the one the decision was made about (B17). Execute only the returned copy.
    pub fn pin_effect_executable(
        &self,
        effect_id: EffectId,
        source: &Path,
    ) -> Result<PinnedExecutable, KernelError> {
        let effect = self.wal.load_effect(effect_id)?;
        if effect.phase != EffectPhase::Dispatching {
            return Err(KernelError::EffectNotDispatchable(effect_id.0, effect.phase));
        }
        let pinned = PinnedExecutable::pin(source)?;
        if effect.exe_digest != Some(pinned.digest()) {
            return Err(KernelError::InvalidState(format!(
                "{} was replaced after effect {} was authorized",
                source.display(),
                effect_id.0
            )));
        }
        Ok(pinned)
    }

    /// Tx3 for a dispatched effect. The stored phase decides, not the caller.
    pub fn finalize_effect(
        &mut self,
        effect_id: EffectId,
        attempt_id: AttemptId,
        to: EffectPhase,
        detail: &str,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let from = EffectPhase::Dispatching;
        let env = self.build_envelope(
            Principal::Kernel,
            None,
            None,
            Some(attempt_id),
            0,
            0,
            now_ms,
            KernelDomainEvent::EffectPhaseChanged {
                effect_id,
                from,
                to,
                detail: detail.to_string(),
            },
        );
        self.wal.tx3_finalize_effect(effect_id, from, to, detail, &env)?;
        self.record_already_persisted(env);
        Ok(())
    }
}
