//! Durable merge intents, review records, and optional auto-merge (`docs/ade-spec.md` v2.2 B20-B23).
//!
//! Wave 1 stub module: public types, replay fold hook, and signatures are locked for Wave 2.

use std::collections::BTreeMap;

use ade_policy::arbiter::{self, AuthenticatedHumanDecision};
use ade_policy::AutoMergeFacts;
use ade_proto::{
    AttemptId, DurableMergeIntent, EventEnvelope, KernelDomainEvent, MergeOperationId,
    ReviewRecord,
};

use super::Kernel;
use crate::error::KernelError;

/// Replay-folded durable merge intents and review records.
#[derive(Clone, Debug, Default)]
pub(super) struct MergeBook {
    pub(super) intents: BTreeMap<MergeOperationId, DurableMergeIntent>,
    pub(super) open_intents: BTreeMap<MergeOperationId, DurableMergeIntent>,
    pub(super) reviews: BTreeMap<AttemptId, ReviewRecord>,
    pub(super) next_op_id: u64,
}

impl Kernel {
    pub(super) fn fold_merge(&mut self, env: &EventEnvelope) {
        match &env.payload {
            KernelDomainEvent::ReviewRecorded { review } => {
                self.merge_ops
                    .reviews
                    .insert(review.author_attempt_id, review.clone());
            }
            KernelDomainEvent::MergeIntentRecorded { intent } => {
                self.merge_ops.next_op_id =
                    self.merge_ops.next_op_id.max(intent.merge_operation_id.0);
                self.merge_ops
                    .intents
                    .insert(intent.merge_operation_id, intent.clone());
                self.merge_ops
                    .open_intents
                    .insert(intent.merge_operation_id, intent.clone());
            }
            KernelDomainEvent::MergeIntentCancelled {
                merge_operation_id, ..
            }
            | KernelDomainEvent::MergeReceiptRecorded {
                merge_operation_id, ..
            }
            | KernelDomainEvent::MergeIntentResolved {
                merge_operation_id, ..
            } => {
                self.merge_ops.next_op_id =
                    self.merge_ops.next_op_id.max(merge_operation_id.0);
                self.merge_ops.open_intents.remove(merge_operation_id);
            }
            _ => {}
        }
    }

    pub fn open_merge_intents(&self) -> impl Iterator<Item = &DurableMergeIntent> {
        self.merge_ops.open_intents.values()
    }

    pub fn latest_review(&self, attempt_id: AttemptId) -> Option<&ReviewRecord> {
        self.merge_ops.reviews.get(&attempt_id)
    }

    pub fn record_review(
        &mut self,
        _review: ReviewRecord,
        _now_ms: u64,
    ) -> Result<(), KernelError> {
        Err(KernelError::InvalidState("not implemented".to_string()))
    }

    pub fn enqueue_auto_merge(
        &mut self,
        _facts: AutoMergeFacts,
        _now_ms: u64,
    ) -> Result<MergeOperationId, KernelError> {
        Err(KernelError::InvalidState("not implemented".to_string()))
    }

    pub fn record_merge_intent(
        &mut self,
        _intent: DurableMergeIntent,
        _now_ms: u64,
    ) -> Result<(), KernelError> {
        Err(KernelError::InvalidState("not implemented".to_string()))
    }

    pub fn resolve_merge_intent(
        &mut self,
        _decision: AuthenticatedHumanDecision<arbiter::ResolveMergeIntent>,
        _terms: arbiter::ResolveMergeIntent,
        _now_ms: u64,
    ) -> Result<(), KernelError> {
        Err(KernelError::InvalidState("not implemented".to_string()))
    }
}
