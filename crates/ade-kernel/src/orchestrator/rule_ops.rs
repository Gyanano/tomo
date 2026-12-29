//! Approval cards, the three tiers, standing rules and rule proposals (`docs/ade-spec.md` v2.2 §3
//! Domain 5 B26, B28~B30, B32; T4.8 a~d) and the presence challenge (§6.3 B54).
//!
//! What a card shows is recomputed inside the transaction that approves it, so an approval never
//! covers more than the human saw.

use ade_policy::{
    check_amendment, check_new_rule, generalize, manifest_tiers, presence_free, prove_rule,
    review_amendment, PolicyChange, PresenceAttestation, PresenceBinding, PresenceChallenge,
    PresenceEvidence, PresenceRejection, RuleSource, MAX_PENDING_RULE_PROPOSALS,
};
use ade_proto::{
    ActionPredicate, ApprovalTier, PolicyProofRef, RiskLevel, RuleBots, RuleId, RuleOrigin,
    RuleProposalRefusal, RuleScope, StandingRule, TierSet, UserId,
};
use serde::Serialize;

use super::*;
use crate::wal::TxPlan;

/// Defaults of a `Session` approval. The issued grant stores the values it was given.
pub const SESSION_USES: u32 = 20;
pub const SESSION_LIFETIME_MS: u64 = 8 * 60 * 60 * 1000;
pub const TAINTED_SESSION_USES: u32 = 10;
pub const TAINTED_SESSION_LIFETIME_MS: u64 = 60 * 60 * 1000;

const MAX_OPEN_CHALLENGES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SessionTerms {
    pub max_uses: u32,
    pub lifetime_ms: u64,
    /// The Bot has read external content, and the human is told so.
    pub taint_ack: bool,
}

/// What one pending request may be approved as, computed from the current state.
#[derive(Clone, Debug)]
pub struct ApprovalCard {
    pub manifest: ActionManifest,
    pub manifest_digest: [u8; 32],
    pub bot: BotId,
    pub risk: RiskLevel,
    pub execution_trust: TrustLevel,
    pub offered_tiers: TierSet,
    pub session: SessionTerms,
    /// Exactly what `Always` would store. `None` if it is not offered.
    pub predicate: Option<ActionPredicate>,
    pub always_needs_presence: bool,
    /// Covers everything above that a human sees. An approval has to quote it.
    pub scope_digest: [u8; 32],
}

/// A Bot's request for a standing rule that waits for the human.
#[derive(Clone, Debug)]
pub struct RuleProposal {
    pub request_id: RequestId,
    pub attempt_id: AttemptId,
    pub bot_id: BotId,
    pub manifest: ActionManifest,
    pub predicate_digest: [u8; 32],
    pub proposed_at_ms: u64,
}

/// State of rule proposals, folded from the event log.
#[derive(Debug, Default)]
pub(super) struct ProposalBook {
    pending: BTreeMap<RequestId, RuleProposal>,
    rejected: BTreeSet<(RepoInstanceId, BotId, [u8; 32])>,
    refused: BTreeSet<(RequestId, RuleProposalRefusal)>,
}

struct PendingCard {
    wid: WorkItemId,
    target_ref: TargetRef,
    rev: u64,
    manifest: ActionManifest,
}

impl Kernel {
    // ==================== Presence challenge ====================

    /// Opens a challenge for exactly this payload in the current state. It lives in memory only.
    pub fn issue_presence_challenge<C: ArbiterCommand>(
        &mut self,
        payload: &C,
        user: &UserId,
        now_ms: u64,
    ) -> Result<u128, KernelError> {
        self.presence_challenges.retain(|c| !c.is_expired(now_ms));
        if self.presence_challenges.len() >= MAX_OPEN_CHALLENGES {
            return Err(KernelError::InvalidState("too many open presence challenges".into()));
        }
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|e| {
            KernelError::InvalidState(format!("no random numbers for a presence challenge: {e}"))
        })?;
        let nonce = u128::from_be_bytes(nonce);
        let binding = self.presence_binding(nonce, payload, user)?;
        self.presence_challenges.push(PresenceChallenge::issue(binding, now_ms));
        Ok(nonce)
    }

    fn presence_binding<C: ArbiterCommand>(
        &self,
        nonce: u128,
        payload: &C,
        user: &UserId,
    ) -> Result<PresenceBinding, KernelError> {
        Ok(PresenceBinding {
            nonce,
            command_digest: payload.digest()?,
            user: user.clone(),
            repo_instance_id: self.repo_instance_id.0.clone(),
            mount_generation: self.mount_generation,
            policy_revision: self.policy.revision(),
        })
    }

    /// Judges what the provider reported against the command and the state as they are now.
    pub fn verify_presence<C: ArbiterCommand>(
        &mut self,
        payload: &C,
        user: &UserId,
        attestation: PresenceAttestation,
        now_ms: u64,
    ) -> Result<PresenceEvidence, KernelError> {
        let live = self.presence_binding(attestation.nonce, payload, user)?;
        let challenge = self
            .presence_challenges
            .iter_mut()
            .find(|c| c.nonce() == attestation.nonce)
            .ok_or(PolicyError::PresenceRejected(PresenceRejection::Unknown))?;
        challenge
            .verify(&live, attestation, now_ms)
            .map_err(|e| PolicyError::PresenceRejected(e).into())
    }

    // ==================== Card ====================

    fn pending_card(
        &self,
        attempt_id: AttemptId,
        request_id: RequestId,
    ) -> Result<PendingCard, KernelError> {
        self.ensure_not_interrupted(attempt_id)?;
        let a = self
            .attempts
            .get(&attempt_id)
            .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
        let manifest = a
            .pending_manifest
            .clone()
            .filter(|m| a.state == AttemptState::WaitingHuman && m.request_id == request_id)
            .ok_or_else(|| {
                KernelError::InvalidState(format!(
                    "attempt {} does not wait for a decision on request {}",
                    attempt_id.0, request_id.0
                ))
            })?;
        let w = self
            .work_items
            .get(&a.work_item_id)
            .ok_or_else(|| KernelError::NotFound(format!("work item {}", a.work_item_id.0)))?;
        Ok(PendingCard {
            wid: w.id,
            target_ref: w.target_ref.clone(),
            rev: a.state_revision,
            manifest,
        })
    }

    /// Refuses if the workspace changed after the request (F-02).
    fn check_frozen_tree(&self, attempt_id: AttemptId) -> Result<(), KernelError> {
        let a = &self.attempts[&attempt_id];
        let path = a.workspace_id.and_then(|ws| self.workspaces.path(ws));
        if let (Some(path), Some(frozen)) = (path, &a.pending_approval_tree_oid) {
            if compute_working_tree_oid(path)? != *frozen {
                return Err(KernelError::InvalidState(
                    "TOCTOU: working tree changed since approval request".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Everything the human needs to decide about the pending request.
    pub fn approval_card(
        &self,
        attempt_id: AttemptId,
        request_id: RequestId,
        now_ms: u64,
    ) -> Result<ApprovalCard, KernelError> {
        self.build_card(&self.pending_card(attempt_id, request_id)?.manifest, now_ms)
    }

    pub(super) fn build_card(
        &self,
        manifest: &ActionManifest,
        now_ms: u64,
    ) -> Result<ApprovalCard, KernelError> {
        let facts = self.manifest_facts(manifest)?;
        let ctx = facts.ctx(&self.policy, now_ms);
        let mut offered_tiers = manifest_tiers(manifest, &ctx);
        let taint_ack = ctx.trust == TrustLevel::UntrustedExternal;
        let session = SessionTerms {
            max_uses: if taint_ack { TAINTED_SESSION_USES } else { SESSION_USES },
            lifetime_ms: if taint_ack {
                TAINTED_SESSION_LIFETIME_MS
            } else {
                SESSION_LIFETIME_MS
            },
            taint_ack,
        };
        // A tier is only offered if choosing it would really let this request through.
        if self
            .draft_session_grant(manifest, session, Principal::Kernel, now_ms)
            .and_then(|g| Ok(g.check(manifest, &ctx)?))
            .is_err()
        {
            offered_tiers.remove(&ApprovalTier::Session);
        }
        let mut predicate = None;
        let mut always_needs_presence = false;
        if offered_tiers.contains(&ApprovalTier::Always) {
            match self.draft_card_rule(manifest, &CardIssuer::probe(), now_ms) {
                Ok(draft) => {
                    always_needs_presence = !draft.presence_free;
                    predicate = Some(draft.rule.action_predicate);
                }
                Err(_) => {
                    offered_tiers.remove(&ApprovalTier::Always);
                }
            }
        }
        let manifest_digest = manifest.canonical_digest();
        let bot = facts.bot().clone();
        let shown = serde_json::to_vec(&(
            manifest_digest,
            &bot,
            facts.work_item_id(),
            facts.root(),
            session,
            &predicate,
        ))?;
        let mut h = Sha256::new();
        h.update(b"ADE-DISPLAYED-SCOPE-V1\0");
        h.update(&shown);
        Ok(ApprovalCard {
            manifest: manifest.clone(),
            manifest_digest,
            bot,
            risk: ade_policy::classify_risk(
                manifest,
                self.policy.protected_branches(),
                self.policy.protected_paths(),
            )
            .0,
            execution_trust: facts.trust(),
            offered_tiers,
            session,
            predicate,
            always_needs_presence,
            scope_digest: h.finalize().into(),
        })
    }

    /// T4.8 (a): recomputes the card and compares it with what the human saw.
    pub fn check_card(
        &self,
        attempt_id: AttemptId,
        request_id: RequestId,
        manifest_digest: [u8; 32],
        scope_digest: [u8; 32],
        tier: ApprovalTier,
        now_ms: u64,
    ) -> Result<ApprovalCard, KernelError> {
        let card = self.approval_card(attempt_id, request_id, now_ms)?;
        if !card.offered_tiers.contains(&tier) {
            return Err(KernelError::TierNotOffered(tier));
        }
        if card.manifest_digest != manifest_digest || card.scope_digest != scope_digest {
            return Err(KernelError::StaleCard);
        }
        Ok(card)
    }

    // ==================== Session ====================

    fn draft_session_grant(
        &self,
        manifest: &ActionManifest,
        session: SessionTerms,
        issued_by: Principal,
        now_ms: u64,
    ) -> Result<ScopedGrant, KernelError> {
        let root = *self
            .lineage(manifest.attempt_id)
            .last()
            .expect("a lineage contains the attempt itself");
        let root_facts = self.action_facts(root, None)?;
        let wid = root_facts.work_item_id();
        if self.live_grants(wid) >= ade_policy::MAX_GRANTS_PER_WORK_ITEM {
            return Err(PolicyError::GrantLimit("a work item may hold at most 10 grants").into());
        }
        // A literal that ends in `*` would be read as a pattern.
        if manifest.target_resource.contains('*') {
            return Err(PolicyError::ForbiddenGrantTarget(manifest.target_resource.clone()).into());
        }
        let terms = arbiter::IssueScopedGrant {
            work_item_id: wid,
            root_attempt_id: root,
            action_class: manifest.action_class,
            target_pattern: manifest.target_resource.clone(),
            max_uses: session.max_uses,
            expires_at_ms: now_ms.saturating_add(session.lifetime_ms),
            taint_ack: session.taint_ack,
        };
        Ok(ScopedGrant::issue(
            GrantId(self.next_grant_id),
            &terms,
            issued_by,
            &root_facts.ctx(&self.policy, now_ms),
        )?)
    }

    /// `Session`: issues a grant for the work item and takes its first use for this request, in one
    /// transaction.
    pub fn approve_session(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::ApproveSession>,
        terms: arbiter::ApproveSession,
        now_ms: u64,
    ) -> Result<(GrantId, EffectId), KernelError> {
        let human = self.admit_human(&decision, &terms)?;
        let (attempt_id, request_id) = (terms.attempt_id, terms.request_id);
        let pending = self.pending_card(attempt_id, request_id)?;
        self.recheck_before_approval(&pending.manifest, now_ms)?;
        self.check_frozen_tree(attempt_id)?;
        let tier = ApprovalTier::Session;
        let (md, sd) = (terms.manifest_digest, terms.scope_digest);
        let card = self.check_card(attempt_id, request_id, md, sd, tier, now_ms)?;
        let mut session = card.session;
        if let Some(uses) = terms.max_uses {
            if uses == 0 || uses > session.max_uses {
                return Err(PolicyError::GrantLimit("a card can only be narrowed").into());
            }
            session.max_uses = uses;
        }
        let manifest = &pending.manifest;
        let mut grant =
            self.draft_session_grant(manifest, session, human.principal.clone(), now_ms)?;
        {
            let facts = self.manifest_facts(manifest)?;
            grant.check(manifest, &facts.ctx(&self.policy, now_ms))?;
        }
        self.next_grant_id += 1;
        let grant_id = grant.grant_id;
        let source = AuthorizationSource::Grant(grant_id);
        let effect = self.new_effect(manifest, source, format!("scoped grant {}", grant_id.0));
        let payloads = vec![
            (human.clone(), decided(&card, tier)),
            (human.clone(), Self::grant_issued_event(&grant, self.policy.revision())),
            (
                Principal::Kernel.into(),
                KernelDomainEvent::ScopedGrantUsedAndEffectIntent {
                    grant_id,
                    effect_id: effect.effect_id,
                    action_class: manifest.action_class,
                    target_resource: manifest.target_resource.clone(),
                    remaining_uses: grant.remaining_uses - 1,
                },
            ),
            (human, approval_closed(attempt_id, request_id, "approved for this session")),
        ];
        let events = self.card_events(&pending, payloads, now_ms);
        self.wal.commit(TxPlan {
            events: &events,
            issued_grant: Some(&grant),
            effect: Some((&effect, now_ms)),
            ..Default::default()
        })?;
        grant.remaining_uses -= 1;
        self.grants.push(grant);
        self.finish_card(&pending, events, now_ms)?;
        Ok((grant_id, effect.effect_id))
    }

    // ==================== Always ====================

    fn new_rule(
        &self,
        predicate: ActionPredicate,
        bots: RuleBots,
        origin: RuleOrigin,
        issuer: &CardIssuer,
        now_ms: u64,
    ) -> StandingRule {
        StandingRule {
            rule_id: self.policy.next_rule_id(),
            predicate_digest: predicate.digest(),
            action_predicate: predicate,
            scope: RuleScope {
                repo_instance_id: self.repo_instance_id.clone(),
                bots,
            },
            issued_by: issuer.user.clone(),
            auth_method: if issuer.presence {
                AuthMethod::Presence
            } else {
                AuthMethod::ChannelSession
            },
            command_id: issuer.command_id,
            origin,
            policy_rev_at_issue: self.policy.revision(),
            created_at_ms: now_ms,
            revoked_at_ms: None,
            revoked_by: None,
            last_matched_at_ms: None,
            match_count: 0,
        }
    }

    /// The rule `Always` creates for this action, the policy that contains it, and the proof that
    /// it lets this very action through. Changes nothing.
    fn draft_card_rule(
        &self,
        manifest: &ActionManifest,
        issuer: &CardIssuer,
        now_ms: u64,
    ) -> Result<RuleDraft, KernelError> {
        let facts = self.manifest_facts(manifest)?;
        let draft = self.draft_rule_from(manifest, facts.bot().clone(), issuer, now_ms)?;
        let proof = prove_rule(&draft.rule, manifest, &facts.ctx(&draft.next, now_ms))?.to_ref();
        Ok(RuleDraft { proof: Some(proof), ..draft })
    }

    /// Like [`Self::draft_card_rule`], for an action that is not waiting any more.
    fn draft_rule_from(
        &self,
        manifest: &ActionManifest,
        bot: BotId,
        issuer: &CardIssuer,
        now_ms: u64,
    ) -> Result<RuleDraft, KernelError> {
        let facts = self.manifest_facts(manifest)?.acting_as(bot);
        let ctx = facts.ctx(&self.policy, now_ms);
        let predicate = generalize(manifest, &ctx.control_classes(manifest))
            .ok_or(KernelError::TierNotOffered(ApprovalTier::Always))?;
        let origin = RuleOrigin::Card {
            request_id: manifest.request_id,
            manifest_digest: manifest.canonical_digest(),
        };
        let bots = RuleBots::One(facts.bot().clone());
        let rule = self.new_rule(predicate, bots, origin, issuer, now_ms);
        let change = PolicyChange { create_rule: Some(rule.clone()), ..Default::default() };
        let next = self.policy.amend(change)?;
        let source = RuleSource {
            manifest,
            ctx: &ctx,
            recoverable: self.is_recoverable(manifest),
        };
        check_new_rule(&rule, &next, Some(source))?;
        let presence_free = presence_free(&rule, Some(source));
        check_amendment(
            &self.policy,
            &next,
            self.policy.revision(),
            presence_free.then_some(rule.rule_id),
            rule.auth_method,
        )?;
        Ok(RuleDraft { rule, next, presence_free, proof: None })
    }

    /// Everything the action writes is in the private workspace of a running attempt, and the
    /// snapshot at the turn boundary contains it.
    fn is_recoverable(&self, manifest: &ActionManifest) -> bool {
        // A lease only ever covers a private workspace.
        self.active_leases.get(&manifest.attempt_id).is_some_and(|lease| {
            manifest
                .affected_paths
                .iter()
                .all(|p| matches!(is_ignored_path(lease.path(), p), Ok(false)))
        })
    }

    /// `ApproveAndAmend` (B30). One transaction creates the rule, proves that it covers this
    /// request, and records the effect. Memory changes only after the commit.
    pub fn approve_and_amend(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::ApproveAndAmend>,
        terms: arbiter::ApproveAndAmend,
        now_ms: u64,
    ) -> Result<(RuleId, EffectId), KernelError> {
        let human = self.admit_human(&decision, &terms)?;
        let (attempt_id, request_id) = (terms.attempt_id, terms.request_id);
        let pending = self.pending_card(attempt_id, request_id)?;
        self.recheck_before_approval(&pending.manifest, now_ms)?;
        self.check_frozen_tree(attempt_id)?;
        let tier = ApprovalTier::Always;
        let (md, sd) = (terms.manifest_digest, terms.scope_digest);
        let card = self.check_card(attempt_id, request_id, md, sd, tier, now_ms)?;
        let manifest = &pending.manifest;
        let RuleDraft { rule, next, proof, .. } =
            self.draft_card_rule(manifest, &CardIssuer::of(&decision), now_ms)?;
        let proof = proof.ok_or(PolicyError::PolicyProofMismatch)?;

        let rule_id = rule.rule_id;
        let source = AuthorizationSource::Rule(rule_id, proof);
        let effect = self.new_effect(manifest, source, format!("standing rule {}", rule_id.0));
        let payloads = vec![
            (human.clone(), decided(&card, tier)),
            (human.clone(), KernelDomainEvent::StandingRuleCreated { rule }),
            (
                human.clone(),
                self.amended_event(&next, format!("standing rule {} created", rule_id.0)),
            ),
            (
                Principal::Policy(proof.kind).into(),
                Self::rule_applied_event(manifest, &effect, proof),
            ),
            (human, approval_closed(attempt_id, request_id, "approved for good")),
        ];
        let events = self.card_events(&pending, payloads, now_ms);
        self.wal.commit(TxPlan {
            events: &events,
            effect: Some((&effect, now_ms)),
            ..Default::default()
        })?;
        self.policy = next;
        self.finish_card(&pending, events, now_ms)?;
        Ok((rule_id, effect.effect_id))
    }

    pub(super) fn rule_applied_event(
        manifest: &ActionManifest,
        effect: &EffectRecord,
        proof: PolicyProofRef,
    ) -> KernelDomainEvent {
        KernelDomainEvent::PolicyDecisionApplied {
            request_id: manifest.request_id,
            effect_id: effect.effect_id,
            action_class: manifest.action_class,
            target_resource: manifest.target_resource.clone(),
            proof,
        }
    }

    fn amended_event(&self, next: &PolicyEnvelope, summary: String) -> KernelDomainEvent {
        KernelDomainEvent::PolicyAmended {
            old_revision: self.policy.revision(),
            new_revision: next.revision(),
            summary,
            changed_sections: review_amendment(&self.policy, next, None).changed_sections,
            host_cap_bits: None,
            protected_paths: None,
            protected_branches: None,
            auto_continue: None,
            auto_complete_noncode: None,
            auto_merge: None,
        }
    }

    /// Envelopes of one card decision: one transaction, one revision step of the attempt.
    fn card_events(
        &mut self,
        pending: &PendingCard,
        payloads: Vec<(ActorStamp, KernelDomainEvent)>,
        now_ms: u64,
    ) -> Vec<EventEnvelope> {
        let tx_id = self.next_seq;
        payloads
            .into_iter()
            .map(|(actor, payload)| {
                let mut env = self.build_envelope(
                    actor,
                    Some(pending.target_ref.clone()),
                    Some(pending.wid),
                    Some(pending.manifest.attempt_id),
                    pending.rev,
                    pending.rev + 1,
                    now_ms,
                    payload,
                );
                env.transaction_id = tx_id;
                env
            })
            .collect()
    }

    /// Memory side of a committed card decision: the attempt runs again.
    fn finish_card(
        &mut self,
        pending: &PendingCard,
        events: Vec<EventEnvelope>,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let attempt_id = pending.manifest.attempt_id;
        if let Some(a) = self.attempts.get_mut(&attempt_id) {
            a.state = AttemptState::Executing;
            a.state_revision = pending.rev + 1;
            a.pending_manifest = None;
            a.pending_approval_tree_oid = None;
        }
        for env in events {
            self.record_already_persisted(env);
        }
        self.sync_work_item_running(pending.wid, attempt_id, now_ms)
    }

    // ==================== Rules page ====================

    /// Creates a rule from the rules page, or replaces one. Always needs presence.
    pub fn create_standing_rule(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::CreateStandingRule>,
        terms: arbiter::CreateStandingRule,
        now_ms: u64,
    ) -> Result<RuleId, KernelError> {
        let human = self.admit_human(&decision, &terms)?;
        self.sync_default_branch();
        let issuer = CardIssuer::of(&decision);
        let (origin, bots) = (RuleOrigin::RulesPage, terms.bots.clone());
        let rule = self.new_rule(terms.predicate.clone(), bots, origin, &issuer, now_ms);
        let next = self.policy.amend(PolicyChange {
            revoke_rule: terms.replaces.map(|old| (old, issuer.user.clone(), now_ms)),
            create_rule: Some(rule.clone()),
            ..Default::default()
        })?;
        check_new_rule(&rule, &next, None)?;
        let auth = decision.auth_method();
        check_amendment(&self.policy, &next, terms.expected_revision, None, auth)?;
        let rule_id = rule.rule_id;
        let mut payloads = Vec::new();
        if let Some(old) = terms.replaces {
            payloads.push(KernelDomainEvent::StandingRuleRevoked { rule_id: old });
        }
        payloads.push(self.amended_event(&next, format!("standing rule {} created", rule_id.0)));
        payloads.push(KernelDomainEvent::StandingRuleCreated { rule });
        self.commit_policy(next, human, payloads, now_ms)?;
        Ok(rule_id)
    }

    // ==================== Proposals (B32) ====================

    pub fn rule_proposals(&self) -> impl Iterator<Item = &RuleProposal> {
        self.proposals.pending.values()
    }

    /// Folds proposals and rule usage, live and on replay.
    pub(super) fn fold_rules(&mut self, env: &EventEnvelope) {
        match &env.payload {
            KernelDomainEvent::StandingRuleProposed {
                request_id,
                predicate_digest,
                bot_id,
                ..
            } => {
                if let Some(manifest) = self.requested_manifest(*request_id).cloned() {
                    self.proposals.pending.insert(
                        *request_id,
                        RuleProposal {
                            request_id: *request_id,
                            attempt_id: manifest.attempt_id,
                            bot_id: bot_id.clone(),
                            manifest,
                            predicate_digest: *predicate_digest,
                            proposed_at_ms: env.timestamp_ms,
                        },
                    );
                }
            }
            KernelDomainEvent::StandingRuleProposalRejected {
                request_id,
                predicate_digest: Some(digest),
                repo_instance_id,
                bot_id,
                refusal: None,
            } => {
                self.proposals.pending.remove(request_id);
                self.proposals.rejected.insert((
                    repo_instance_id.clone(),
                    bot_id.clone(),
                    *digest,
                ));
            }
            KernelDomainEvent::StandingRuleProposalRejected {
                request_id,
                refusal: Some(refusal),
                ..
            } => {
                self.proposals.refused.insert((*request_id, *refusal));
            }
            KernelDomainEvent::StandingRuleCreated { rule } => {
                if let RuleOrigin::Card { request_id, .. } = rule.origin {
                    self.proposals.pending.remove(&request_id);
                }
            }
            KernelDomainEvent::PolicyDecisionApplied { proof, .. } => {
                if let ade_proto::PolicyDecisionKind::ExecuteStandingRule(rule) = proof.kind {
                    self.policy.note_rule_match(rule, env.timestamp_ms);
                }
            }
            _ => {}
        }
    }

    fn requested_manifest(&self, request: RequestId) -> Option<&ActionManifest> {
        self.event_log.iter().rev().find_map(|e| match &e.payload {
            KernelDomainEvent::ApprovalRequested { request_id, manifest, .. }
                if *request_id == request =>
            {
                Some(manifest)
            }
            _ => None,
        })
    }

    /// How a human approved the request, and the trust and the Bot of the attempt at that moment.
    fn approval_of(&self, request: RequestId) -> Option<(ApprovalTier, TrustLevel, &BotId)> {
        self.event_log.iter().rev().find_map(|e| match &e.payload {
            KernelDomainEvent::AuthorizationDecided {
                request_id,
                tier,
                execution_trust,
                bot_id,
                ..
            } if *request_id == request => Some((*tier, *execution_trust, bot_id)),
            _ => None,
        })
    }

    /// Approved actions a rule could be made from on the rules page, newest first.
    pub fn rule_candidates(
        &self,
        limit: usize,
        now_ms: u64,
    ) -> Vec<(&ActionManifest, BotId, ActionPredicate)> {
        let mut seen = BTreeSet::new();
        let approved = self.event_log.iter().rev().filter_map(|e| match &e.payload {
            KernelDomainEvent::AuthorizationDecided { request_id, bot_id, .. } => {
                Some((*request_id, bot_id))
            }
            _ => None,
        });
        approved
            .filter_map(|(request, bot)| {
                let manifest = self.requested_manifest(request)?;
                let facts = self.manifest_facts(manifest).ok()?;
                let classes = facts.ctx(&self.policy, now_ms).control_classes(manifest);
                let predicate = generalize(manifest, &classes)?;
                let covered = |r: &StandingRule| r.action_predicate == predicate;
                if self.policy.active_rules().any(covered) || !seen.insert(predicate.digest()) {
                    return None;
                }
                Some((manifest, bot.clone(), predicate))
            })
            .take(limit)
            .collect()
    }

    /// `propose_rule_from_action`: a Bot points at one of its own approved requests. It cannot
    /// supply any part of the rule.
    pub fn propose_rule_from_action(
        &mut self,
        attempt_id: AttemptId,
        request_id: RequestId,
        now_ms: u64,
    ) -> Result<[u8; 32], KernelError> {
        if !self.attempts.contains_key(&attempt_id) {
            return Err(KernelError::NotFound(format!("attempt {}", attempt_id.0)));
        }
        let bot_id = self.attempt_bot(attempt_id);
        let own = self
            .requested_manifest(request_id)
            .filter(|m| m.attempt_id == attempt_id)
            .cloned();
        let Some(manifest) = own else {
            // Not logged: the caller could make up any number of IDs.
            return Err(KernelError::RuleProposalRefused(RuleProposalRefusal::NotOwnRequest));
        };
        let checked = self.check_proposal(&bot_id, &manifest, now_ms)?;
        let wid = self.attempts[&attempt_id].work_item_id;
        let repo_instance_id = self.repo_instance_id.clone();
        let digest = match checked {
            Ok(digest) => digest,
            Err(refusal) => {
                if !self.proposals.refused.contains(&(request_id, refusal)) {
                    let env = self.build_envelope(
                        Principal::Kernel,
                        None,
                        Some(wid),
                        Some(attempt_id),
                        0,
                        0,
                        now_ms,
                        KernelDomainEvent::StandingRuleProposalRejected {
                            request_id,
                            predicate_digest: None,
                            repo_instance_id,
                            bot_id,
                            refusal: Some(refusal),
                        },
                    );
                    self.emit(env)?;
                }
                return Err(KernelError::RuleProposalRefused(refusal));
            }
        };
        let proposed = self.build_envelope(
            Principal::Attempt(attempt_id),
            None,
            Some(wid),
            Some(attempt_id),
            0,
            0,
            now_ms,
            KernelDomainEvent::StandingRuleProposed {
                request_id,
                manifest_digest: manifest.canonical_digest(),
                predicate_digest: digest,
                repo_instance_id,
                bot_id,
            },
        );
        // System scope: the proposal outlives the attempt that made it.
        let raised = self.build_envelope(
            Principal::Kernel,
            None,
            Some(wid),
            None,
            0,
            0,
            now_ms,
            KernelDomainEvent::AttentionRaised {
                attention: AttentionRequired {
                    key: proposal_key(request_id),
                    dedupe_key: format!("rule-proposal:{}", request_id.0),
                    reason: WaitReason::Approval,
                    blocking: false,
                    work_item_id: Some(wid),
                    attempt_id: None,
                    request_id: None,
                    summary: "A Bot asks for a standing rule. Decide on the rules page."
                        .to_string(),
                    manifest_digest_hex: None,
                    protected_paths: Vec::new(),
                },
            },
        );
        self.append_atomic(vec![proposed, raised])?;
        Ok(digest)
    }

    fn check_proposal(
        &self,
        bot: &BotId,
        manifest: &ActionManifest,
        now_ms: u64,
    ) -> Result<Result<[u8; 32], RuleProposalRefusal>, KernelError> {
        use RuleProposalRefusal::*;
        let facts = self.manifest_facts(manifest)?;
        let ctx = facts.ctx(&self.policy, now_ms);
        let trusted = |t: TrustLevel| t >= TrustLevel::InternalDerived;
        let decided_trust = match self.approval_of(manifest.request_id) {
            Some((ApprovalTier::Once | ApprovalTier::Session, trust, by)) if by == bot => trust,
            _ => return Ok(Err(NotApproved)),
        };
        if !trusted(decided_trust) || !trusted(ctx.trust) {
            return Ok(Err(UntrustedContent));
        }
        let predicate = generalize(manifest, &ctx.control_classes(manifest))
            .filter(|_| manifest_tiers(manifest, &ctx).contains(&ApprovalTier::Always));
        let Some(predicate) = predicate else {
            return Ok(Err(AlwaysNotOffered));
        };
        let digest = predicate.digest();
        let key = (self.repo_instance_id.clone(), bot.clone(), digest);
        if self.proposals.rejected.contains(&key) {
            return Ok(Err(RejectedBefore));
        }
        let of_bot = |p: &&RuleProposal| p.bot_id == *bot;
        let covered = self.policy.active_rules().any(|r| {
            r.predicate_digest == digest
                && (r.scope.bots == RuleBots::AllBots || r.scope.bots == RuleBots::One(bot.clone()))
        });
        if covered || self.rule_proposals().filter(of_bot).any(|p| p.predicate_digest == digest) {
            return Ok(Err(AlreadyCovered));
        }
        if self.rule_proposals().filter(of_bot).count() >= MAX_PENDING_RULE_PROPOSALS {
            return Ok(Err(TooManyPending));
        }
        Ok(Ok(digest))
    }

    fn pending_proposal(&self, request_id: RequestId) -> Result<RuleProposal, KernelError> {
        self.proposals
            .pending
            .get(&request_id)
            .cloned()
            .ok_or_else(|| KernelError::NotFound(format!("rule proposal {}", request_id.0)))
    }

    /// The rule a confirmation would create now, and whether that needs a presence challenge.
    pub fn preview_proposal(
        &self,
        request_id: RequestId,
        now_ms: u64,
    ) -> Result<(StandingRule, bool), KernelError> {
        let RuleProposal { manifest, bot_id, .. } = self.pending_proposal(request_id)?;
        let draft = self.draft_rule_from(&manifest, bot_id, &CardIssuer::probe(), now_ms)?;
        Ok((draft.rule, !draft.presence_free))
    }

    /// What the Bot wrote about its request. Unverified text.
    pub fn bot_note(&self, request: RequestId) -> Option<&str> {
        self.event_log.iter().rev().find_map(|e| match &e.payload {
            KernelDomainEvent::ApprovalRequested { request_id, bot_note, .. }
                if *request_id == request =>
            {
                bot_note.as_deref()
            }
            _ => None,
        })
    }

    /// Grants that can still be used, for display and revocation.
    pub fn active_grants(&self, now_ms: u64) -> Vec<&ScopedGrant> {
        self.grants
            .iter()
            .filter(|g| {
                g.revoked_at_ms.is_none()
                    && g.remaining_uses > 0
                    && g.expires_at_ms > now_ms
                    && g.mount_generation == self.mount_generation
                    && self
                        .work_items
                        .get(&g.scope.work_item_id)
                        .is_some_and(|w| !w.state.is_terminal())
            })
            .collect()
    }

    /// Creates the rule a Bot asked for. The approved action itself is not repeated: no effect is
    /// recorded.
    pub fn confirm_rule_proposal(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::ConfirmRuleProposal>,
        terms: arbiter::ConfirmRuleProposal,
        now_ms: u64,
    ) -> Result<RuleId, KernelError> {
        let human = self.admit_human(&decision, &terms)?;
        self.sync_default_branch();
        let proposal = self.pending_proposal(terms.request_id)?;
        let manifest = &proposal.manifest;
        let offered = {
            let facts = self.manifest_facts(manifest)?;
            let ctx = facts.ctx(&self.policy, now_ms);
            manifest_tiers(manifest, &ctx).contains(&ApprovalTier::Always)
        };
        if !offered {
            return Err(KernelError::TierNotOffered(ApprovalTier::Always));
        }
        let issuer = CardIssuer::of(&decision);
        let draft = self.draft_rule_from(manifest, proposal.bot_id, &issuer, now_ms)?;
        let digest = draft.rule.predicate_digest;
        if digest != terms.predicate_digest || digest != proposal.predicate_digest {
            return Err(KernelError::StaleCard);
        }
        let rule_id = draft.rule.rule_id;
        let summary = format!("standing rule {} created", rule_id.0);
        let payloads = vec![
            KernelDomainEvent::StandingRuleCreated { rule: draft.rule },
            self.amended_event(&draft.next, summary),
            KernelDomainEvent::AttentionResolved {
                key: proposal_key(terms.request_id),
                resolution: "confirmed".to_string(),
            },
        ];
        self.commit_policy(draft.next, human, payloads, now_ms)?;
        Ok(rule_id)
    }

    /// The same Bot can never propose the same rule in this repository again.
    pub fn reject_rule_proposal(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::RejectRuleProposal>,
        request_id: RequestId,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let human = self.admit_human(&decision, &arbiter::RejectRuleProposal { request_id })?;
        let proposal = self.pending_proposal(request_id)?;
        let payloads = [
            KernelDomainEvent::StandingRuleProposalRejected {
                request_id,
                predicate_digest: Some(proposal.predicate_digest),
                repo_instance_id: self.repo_instance_id.clone(),
                bot_id: proposal.bot_id,
                refusal: None,
            },
            KernelDomainEvent::AttentionResolved {
                key: proposal_key(request_id),
                resolution: "rejected".to_string(),
            },
        ];
        let events = payloads
            .into_iter()
            .map(|p| self.build_envelope(human.clone(), None, None, None, 0, 0, now_ms, p))
            .collect();
        self.append_atomic(events)
    }
}

/// Who creates a rule.
struct CardIssuer {
    user: UserId,
    command_id: u64,
    presence: bool,
}

impl CardIssuer {
    /// For previews: judges a rule as if presence were given, and reports separately whether it is
    /// needed. A rule drafted with it is never committed.
    fn probe() -> Self {
        Self { user: UserId("preview".into()), command_id: 0, presence: true }
    }

    fn of<C: ArbiterCommand>(decision: &AuthenticatedHumanDecision<C>) -> Self {
        Self {
            user: decision.user().clone(),
            command_id: decision.command_id(),
            presence: decision.auth_method() == AuthMethod::Presence,
        }
    }
}

struct RuleDraft {
    rule: StandingRule,
    next: PolicyEnvelope,
    presence_free: bool,
    /// Set if the rule lets the action it comes from through right now.
    proof: Option<PolicyProofRef>,
}

pub(super) fn decided(card: &ApprovalCard, tier: ApprovalTier) -> KernelDomainEvent {
    KernelDomainEvent::AuthorizationDecided {
        request_id: card.manifest.request_id,
        manifest_digest: card.manifest_digest,
        tier,
        scope_digest: card.scope_digest,
        execution_trust: card.execution_trust,
        bot_id: card.bot.clone(),
    }
}

fn approval_closed(
    attempt_id: AttemptId,
    request_id: RequestId,
    resolution: &str,
) -> KernelDomainEvent {
    KernelDomainEvent::AttentionResolved {
        key: AttentionKey::new(
            AttentionScope::Attempt(attempt_id),
            AttentionKind::Approval,
            request_id.0.to_string(),
        ),
        resolution: resolution.to_string(),
    }
}

fn proposal_key(request_id: RequestId) -> AttentionKey {
    AttentionKey::new(
        AttentionScope::System,
        AttentionKind::RuleProposal,
        request_id.0.to_string(),
    )
}
