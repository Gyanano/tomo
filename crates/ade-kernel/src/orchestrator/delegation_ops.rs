//! Batch worker spawning and read-only teammate consultations (`docs/ade-spec.md` v2.2 B02/B19).
//!
//! Wave 1 stub module: public types, replay fold hook, and signatures are locked for Wave 2.

use std::collections::BTreeMap;

use ade_proto::{
    AttemptId, BotId, ConsultId, EventEnvelope, KernelDomainEvent, SpawnWorkersOutcome,
    SpawnWorkersRequest,
};

use super::Kernel;
use crate::error::KernelError;

/// Active or completed read-only teammate consultation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsultRecord {
    pub consult_id: ConsultId,
    pub asker_attempt_id: AttemptId,
    pub answerer_bot_id: BotId,
    pub effective_cap_bits: u64,
    pub finished: bool,
    pub succeeded: Option<bool>,
}

/// Replay-folded teammate consultation tracking.
#[derive(Clone, Debug, Default)]
pub(super) struct DelegationBook {
    pub(super) consults: BTreeMap<ConsultId, ConsultRecord>,
    pub(super) next_consult_id: u64,
}

impl Kernel {
    pub(super) fn fold_delegation(&mut self, env: &EventEnvelope) {
        match &env.payload {
            KernelDomainEvent::TeammateConsultStarted {
                consult_id,
                asker_attempt_id,
                answerer_bot_id,
                effective_cap_bits,
            } => {
                self.delegation.next_consult_id =
                    self.delegation.next_consult_id.max(consult_id.0);
                self.delegation.consults.insert(
                    *consult_id,
                    ConsultRecord {
                        consult_id: *consult_id,
                        asker_attempt_id: *asker_attempt_id,
                        answerer_bot_id: answerer_bot_id.clone(),
                        effective_cap_bits: *effective_cap_bits,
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

    pub fn spawn_workers(
        &mut self,
        _req: SpawnWorkersRequest,
        _now_ms: u64,
    ) -> Result<SpawnWorkersOutcome, KernelError> {
        Err(KernelError::InvalidState("not implemented".to_string()))
    }

    pub fn start_teammate_consult(
        &mut self,
        _asker_attempt_id: AttemptId,
        _answerer_bot_id: BotId,
        _now_ms: u64,
    ) -> Result<ConsultId, KernelError> {
        Err(KernelError::InvalidState("not implemented".to_string()))
    }

    pub fn finish_teammate_consult(
        &mut self,
        _consult_id: ConsultId,
        _succeeded: bool,
        _now_ms: u64,
    ) -> Result<(), KernelError> {
        Err(KernelError::InvalidState("not implemented".to_string()))
    }
}
