//! Soft autonomy preferences (`docs/ade-spec.md` v2.2 §3 Domain 5 B36).
//!
//! Soft preference text flows ONLY out of [`Kernel::autonomy_prompt_block`] (and the read-only
//! `render_autonomy_md` projection). No kernel guard ever reads `AutonomyGrant.text` (T4.6).

use std::collections::BTreeMap;

use ade_policy::arbiter::{self, AuthenticatedHumanDecision};
use ade_policy::PolicyError;
use ade_proto::{
    autonomy_text_digest, validate_autonomy_text, AttemptId, AttentionKey, AttentionKind,
    AttentionRequired, AttentionScope, AutonomyGrant, AutonomyGrantId, BotId, EventEnvelope,
    KernelDomainEvent, Principal, TrustLevel, UserId, WaitReason, MAX_ACTIVE_AUTONOMY_GRANTS,
    MAX_PENDING_AUTONOMY_PROPOSALS,
};

use super::Kernel;
use crate::error::KernelError;

/// Fixed disclaimer required by spec §3.5 / B36.6 whenever soft preferences enter a prompt.
pub const AUTONOMY_PROMPT_DISCLAIMER: &str =
    "以下是用户的偏好，只影响你是否询问用户，不改变你的任何权限。";

/// Pending Bot-proposed soft preference awaiting human confirm/reject.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutonomyProposal {
    pub proposal_id: AutonomyGrantId,
    pub bot_id: BotId,
    pub text: String,
    pub text_digest: [u8; 32],
    pub proposed_at_ms: u64,
}

/// Replay-folded soft preferences and proposals.
#[derive(Clone, Debug, Default)]
pub(super) struct AutonomyBook {
    pub(super) grants: BTreeMap<AutonomyGrantId, AutonomyGrant>,
    pub(super) proposals: BTreeMap<AutonomyGrantId, AutonomyProposal>,
    pub(super) next_id: u64,
}

fn autonomy_proposal_key(proposal_id: AutonomyGrantId) -> AttentionKey {
    AttentionKey::new(
        AttentionScope::System,
        AttentionKind::AutonomyProposal,
        proposal_id.0.to_string(),
    )
}

impl Kernel {
    pub(super) fn fold_autonomy(&mut self, env: &EventEnvelope) {
        match &env.payload {
            KernelDomainEvent::AutonomyGrantProposed {
                proposal_id,
                bot_id,
                text,
                text_digest,
            } => {
                self.autonomy.next_id = self.autonomy.next_id.max(proposal_id.0);
                self.autonomy.proposals.insert(
                    *proposal_id,
                    AutonomyProposal {
                        proposal_id: *proposal_id,
                        bot_id: bot_id.clone(),
                        text: text.clone(),
                        text_digest: *text_digest,
                        proposed_at_ms: env.timestamp_ms,
                    },
                );
            }
            KernelDomainEvent::AutonomyGrantProposalRejected { proposal_id, .. } => {
                self.autonomy.next_id = self.autonomy.next_id.max(proposal_id.0);
                self.autonomy.proposals.remove(proposal_id);
            }
            KernelDomainEvent::AutonomyGrantCreated { grant } => {
                self.autonomy.next_id = self.autonomy.next_id.max(grant.grant_id.0);
                self.autonomy.proposals.remove(&grant.grant_id);
                self.autonomy.grants.insert(grant.grant_id, grant.clone());
            }
            KernelDomainEvent::AutonomyGrantRevoked { grant_id } => {
                self.autonomy.next_id = self.autonomy.next_id.max(grant_id.0);
                if let Some(g) = self.autonomy.grants.get_mut(grant_id) {
                    if g.revoked_at_ms.is_none() {
                        g.revoked_at_ms = Some(env.timestamp_ms);
                        if let Principal::Human(user) = &env.principal {
                            g.revoked_by = Some(UserId(user.clone()));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub fn active_autonomy_grants(&self) -> impl Iterator<Item = &AutonomyGrant> {
        self.autonomy
            .grants
            .values()
            .filter(|g| g.revoked_at_ms.is_none())
    }

    pub fn pending_autonomy_proposals(&self) -> impl Iterator<Item = &AutonomyProposal> {
        self.autonomy.proposals.values()
    }

    /// Formats the sole prompt block through which soft preference text reaches a Bot (B36.6).
    pub fn autonomy_prompt_block(&self, bot_id: &BotId) -> String {
        let mut active: Vec<&AutonomyGrant> = self
            .active_autonomy_grants()
            .filter(|g| &g.bot_id == bot_id)
            .collect();
        if active.is_empty() {
            return String::new();
        }
        active.sort_by_key(|g| g.grant_id);
        let mut out = String::new();
        out.push_str("<autonomy_preferences>\n");
        out.push_str(AUTONOMY_PROMPT_DISCLAIMER);
        out.push('\n');
        for grant in active {
            out.push_str(&format!("- {}\n", grant.text.trim_end()));
        }
        out.push_str("</autonomy_preferences>\n\n");
        out
    }

    pub fn create_autonomy_grant(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::CreateAutonomyGrant>,
        terms: arbiter::CreateAutonomyGrant,
        now_ms: u64,
    ) -> Result<AutonomyGrantId, KernelError> {
        let human = self.admit_human(&decision, &terms)?;
        if terms.bot_id.0.trim().is_empty() {
            return Err(KernelError::InvalidState(
                "autonomy grant bot_id must not be empty".to_string(),
            ));
        }
        validate_autonomy_text(&terms.text)
            .map_err(|msg| KernelError::InvalidState(msg.to_string()))?;
        let active_count = self
            .active_autonomy_grants()
            .filter(|g| g.bot_id == terms.bot_id)
            .count();
        if active_count >= MAX_ACTIVE_AUTONOMY_GRANTS {
            return Err(KernelError::InvalidState(format!(
                "bot '{}' already has {MAX_ACTIVE_AUTONOMY_GRANTS} active autonomy grants",
                terms.bot_id.0
            )));
        }

        let grant_id = AutonomyGrantId(self.autonomy.next_id.saturating_add(1));
        let text_digest = autonomy_text_digest(&terms.text);
        let grant = AutonomyGrant {
            grant_id,
            bot_id: terms.bot_id,
            text: terms.text,
            text_digest,
            issued_by: decision.user().clone(),
            auth_method: decision.auth_method(),
            command_id: decision.command_id(),
            policy_rev_at_issue: self.policy.revision(),
            created_at_ms: now_ms,
            revoked_at_ms: None,
            revoked_by: None,
        };
        let env = self.build_envelope(
            human,
            None,
            None,
            None,
            0,
            0,
            now_ms,
            KernelDomainEvent::AutonomyGrantCreated { grant },
        );
        self.append_atomic(vec![env])?;
        Ok(grant_id)
    }

    pub fn revoke_autonomy_grant(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::RevokeAutonomyGrant>,
        grant_id: AutonomyGrantId,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let human = self.admit_human(&decision, &arbiter::RevokeAutonomyGrant { grant_id })?;
        let grant = self
            .autonomy
            .grants
            .get(&grant_id)
            .ok_or_else(|| KernelError::NotFound(format!("autonomy grant {}", grant_id.0)))?;
        if grant.revoked_at_ms.is_some() {
            return Err(KernelError::InvalidState(format!(
                "autonomy grant {} is already revoked",
                grant_id.0
            )));
        }
        let env = self.build_envelope(
            human,
            None,
            None,
            None,
            0,
            0,
            now_ms,
            KernelDomainEvent::AutonomyGrantRevoked { grant_id },
        );
        self.append_atomic(vec![env])?;
        Ok(())
    }

    pub fn propose_autonomy_grant(
        &mut self,
        attempt_id: AttemptId,
        text: String,
        now_ms: u64,
    ) -> Result<AutonomyGrantId, KernelError> {
        self.ensure_not_interrupted(attempt_id)?;
        let (wid, is_terminal, execution_trust) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            let w = self
                .work_items
                .get(&a.work_item_id)
                .ok_or_else(|| KernelError::NotFound(format!("work item {}", a.work_item_id.0)))?;
            (
                w.id,
                a.state.is_terminal(),
                TrustLevel::min_trust(w.trust, a.execution_trust),
            )
        };
        if is_terminal {
            return Err(KernelError::InvalidState(format!(
                "terminal attempt {} cannot propose an autonomy grant",
                attempt_id.0
            )));
        }
        validate_autonomy_text(&text).map_err(|msg| KernelError::InvalidState(msg.to_string()))?;

        let bot_id = self.attempt_bot(attempt_id);
        if execution_trust == TrustLevel::UntrustedExternal {
            let proposal_id = AutonomyGrantId(self.autonomy.next_id.saturating_add(1));
            let rejected = self.build_envelope(
                Principal::Kernel,
                None,
                Some(wid),
                Some(attempt_id),
                0,
                0,
                now_ms,
                KernelDomainEvent::AutonomyGrantProposalRejected {
                    proposal_id,
                    bot_id,
                    reason: Some("untrusted external content".to_string()),
                },
            );
            self.append_atomic(vec![rejected])?;
            return Err(KernelError::Policy(PolicyError::TrustViolation(
                "tainted attempt cannot propose autonomy grant",
            )));
        }

        let pending_count = self
            .pending_autonomy_proposals()
            .filter(|p| p.bot_id == bot_id)
            .count();
        if pending_count >= MAX_PENDING_AUTONOMY_PROPOSALS {
            return Err(KernelError::InvalidState(format!(
                "bot '{}' already has {MAX_PENDING_AUTONOMY_PROPOSALS} pending autonomy proposals",
                bot_id.0
            )));
        }

        let proposal_id = AutonomyGrantId(self.autonomy.next_id.saturating_add(1));
        let text_digest = autonomy_text_digest(&text);
        let proposed = self.build_envelope(
            Principal::Attempt(attempt_id),
            None,
            Some(wid),
            Some(attempt_id),
            0,
            0,
            now_ms,
            KernelDomainEvent::AutonomyGrantProposed {
                proposal_id,
                bot_id,
                text,
                text_digest,
            },
        );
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
                    key: autonomy_proposal_key(proposal_id),
                    dedupe_key: format!("autonomy-proposal:{}", proposal_id.0),
                    reason: WaitReason::Approval,
                    blocking: false,
                    work_item_id: Some(wid),
                    attempt_id: None,
                    request_id: None,
                    summary: "A Bot proposed a soft autonomy preference. Decide on the preferences page."
                        .to_string(),
                    manifest_digest_hex: None,
                    protected_paths: Vec::new(),
                },
            },
        );
        self.append_atomic(vec![proposed, raised])?;
        Ok(proposal_id)
    }

    pub fn confirm_autonomy_proposal(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::ConfirmAutonomyProposal>,
        terms: arbiter::ConfirmAutonomyProposal,
        now_ms: u64,
    ) -> Result<AutonomyGrantId, KernelError> {
        let human = self.admit_human(&decision, &terms)?;
        let proposal = self
            .autonomy
            .proposals
            .get(&terms.proposal_id)
            .cloned()
            .ok_or_else(|| {
                KernelError::NotFound(format!("autonomy proposal {}", terms.proposal_id.0))
            })?;
        let computed = autonomy_text_digest(&proposal.text);
        if proposal.text_digest != terms.text_digest || computed != terms.text_digest {
            return Err(KernelError::StaleCard);
        }
        validate_autonomy_text(&proposal.text)
            .map_err(|msg| KernelError::InvalidState(msg.to_string()))?;
        let active_count = self
            .active_autonomy_grants()
            .filter(|g| g.bot_id == proposal.bot_id)
            .count();
        if active_count >= MAX_ACTIVE_AUTONOMY_GRANTS {
            return Err(KernelError::InvalidState(format!(
                "bot '{}' already has {MAX_ACTIVE_AUTONOMY_GRANTS} active autonomy grants",
                proposal.bot_id.0
            )));
        }

        let grant_id = proposal.proposal_id;
        let grant = AutonomyGrant {
            grant_id,
            bot_id: proposal.bot_id,
            text: proposal.text,
            text_digest: computed,
            issued_by: decision.user().clone(),
            auth_method: decision.auth_method(),
            command_id: decision.command_id(),
            policy_rev_at_issue: self.policy.revision(),
            created_at_ms: now_ms,
            revoked_at_ms: None,
            revoked_by: None,
        };
        let created = self.build_envelope(
            human,
            None,
            None,
            None,
            0,
            0,
            now_ms,
            KernelDomainEvent::AutonomyGrantCreated { grant },
        );
        let resolved = self.build_envelope(
            Principal::Kernel,
            None,
            None,
            None,
            0,
            0,
            now_ms,
            KernelDomainEvent::AttentionResolved {
                key: autonomy_proposal_key(grant_id),
                resolution: "confirmed".to_string(),
            },
        );
        self.append_atomic(vec![created, resolved])?;
        Ok(grant_id)
    }

    pub fn reject_autonomy_proposal(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::RejectAutonomyProposal>,
        proposal_id: AutonomyGrantId,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let human = self.admit_human(
            &decision,
            &arbiter::RejectAutonomyProposal { proposal_id },
        )?;
        let proposal = self
            .autonomy
            .proposals
            .get(&proposal_id)
            .cloned()
            .ok_or_else(|| {
                KernelError::NotFound(format!("autonomy proposal {}", proposal_id.0))
            })?;
        let rejected = self.build_envelope(
            human,
            None,
            None,
            None,
            0,
            0,
            now_ms,
            KernelDomainEvent::AutonomyGrantProposalRejected {
                proposal_id,
                bot_id: proposal.bot_id,
                reason: None,
            },
        );
        let resolved = self.build_envelope(
            Principal::Kernel,
            None,
            None,
            None,
            0,
            0,
            now_ms,
            KernelDomainEvent::AttentionResolved {
                key: autonomy_proposal_key(proposal_id),
                resolution: "rejected".to_string(),
            },
        );
        self.append_atomic(vec![rejected, resolved])?;
        Ok(())
    }
}
