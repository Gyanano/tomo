//! Soft autonomy preferences (`docs/ade-spec.md` v2.2 §3 Domain 5 B36).
//!
//! Wave 1 stub module: public types, replay fold hook, and signatures are locked for Wave 2.

use std::collections::BTreeMap;

use ade_policy::arbiter::{self, AuthenticatedHumanDecision};
use ade_proto::{AutonomyGrant, AutonomyGrantId, BotId, EventEnvelope, KernelDomainEvent, UserId};

use super::Kernel;
use crate::error::KernelError;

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
                        if let ade_proto::Principal::Human(user) = &env.principal {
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

    pub fn create_autonomy_grant(
        &mut self,
        _decision: AuthenticatedHumanDecision<arbiter::CreateAutonomyGrant>,
        _terms: arbiter::CreateAutonomyGrant,
        _now_ms: u64,
    ) -> Result<AutonomyGrantId, KernelError> {
        Err(KernelError::InvalidState("not implemented".to_string()))
    }

    pub fn revoke_autonomy_grant(
        &mut self,
        _decision: AuthenticatedHumanDecision<arbiter::RevokeAutonomyGrant>,
        _grant_id: AutonomyGrantId,
        _now_ms: u64,
    ) -> Result<(), KernelError> {
        Err(KernelError::InvalidState("not implemented".to_string()))
    }

    pub fn propose_autonomy_grant(
        &mut self,
        _attempt_id: ade_proto::AttemptId,
        _text: String,
        _now_ms: u64,
    ) -> Result<AutonomyGrantId, KernelError> {
        Err(KernelError::InvalidState("not implemented".to_string()))
    }

    pub fn confirm_autonomy_proposal(
        &mut self,
        _decision: AuthenticatedHumanDecision<arbiter::ConfirmAutonomyProposal>,
        _terms: arbiter::ConfirmAutonomyProposal,
        _now_ms: u64,
    ) -> Result<AutonomyGrantId, KernelError> {
        Err(KernelError::InvalidState("not implemented".to_string()))
    }

    pub fn reject_autonomy_proposal(
        &mut self,
        _decision: AuthenticatedHumanDecision<arbiter::RejectAutonomyProposal>,
        _proposal_id: AutonomyGrantId,
        _now_ms: u64,
    ) -> Result<(), KernelError> {
        Err(KernelError::InvalidState("not implemented".to_string()))
    }
}
