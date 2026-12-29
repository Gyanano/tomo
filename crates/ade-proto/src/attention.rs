//! Structured attention identity shared by the kernel index, the WAL side table and
//! `ade-projector` (`docs/ade-spec.md` v2.2 §3 Domain 8 F12, B40).

use serde::{Deserialize, Serialize};

use crate::ids::{AttemptId, WorkItemId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AttentionScope {
    Attempt(AttemptId),
    WorkItem(WorkItemId),
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AttentionKind {
    Approval,
    ReviewReady,
    AuthExpired,
    RateLimitExhausted,
    BudgetExhausted,
    AntiTamper,
    ReverifyTamper,
    ReverifyExhausted,
    MergeConflict,
    FlakyOrInfra,
    DriverEscalation,
    DependencyUnsatisfiable,
    DispatchBlocked,
    EffectUnknown,
    Quarantined,
    RecoveryBlocked,
    Interrupted,
    /// A Bot pointed at one of its approved actions and asks for a standing rule (B32).
    RuleProposal,
    /// A Bot asked the human a question; local_id `{ask}` (dedupe key `clarification:{aid}:{ask}`).
    Clarification,
    /// A Bot proposed a soft autonomy preference; scope `System`, dedupe key `autonomy-proposal:{id}`.
    AutonomyProposal,
    /// A merge intent needs manual reconciliation; dedupe key `merge-reconcile:{op}`.
    MergeReconcile,
    /// Decoded from a v2/v3 string key. Never written by a v4 kernel.
    Legacy,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AttentionKey {
    pub scope: AttentionScope,
    pub kind: AttentionKind,
    pub local_id: String,
}

impl AttentionKey {
    pub fn new(scope: AttentionScope, kind: AttentionKind, local_id: impl Into<String>) -> Self {
        Self {
            scope,
            kind,
            local_id: local_id.into(),
        }
    }

    /// Reads a v2/v3 string key. The only legacy interpretation used by kernel and projector.
    pub fn from_legacy(attempt_id: Option<AttemptId>, dedupe_key: &str) -> Self {
        Self::new(
            attempt_id.map_or(AttentionScope::System, AttentionScope::Attempt),
            AttentionKind::Legacy,
            dedupe_key,
        )
    }

    /// Key of the `n`-th occurrence (1-based) of the same notice. A closed key stays closed, so
    /// a recurring notice needs a new `local_id`.
    pub fn occurrence(
        scope: AttentionScope,
        kind: AttentionKind,
        subject: &str,
        n: u64,
    ) -> Self {
        let local_id = if n <= 1 {
            subject.to_string()
        } else {
            format!("{subject}#{n}")
        };
        Self::new(scope, kind, local_id)
    }

    pub fn attempt_id(&self) -> Option<AttemptId> {
        match self.scope {
            AttentionScope::Attempt(aid) => Some(aid),
            AttentionScope::WorkItem(_) | AttentionScope::System => None,
        }
    }
}

/// Fold state of one key. Kernel and projector both advance it with the functions below, which
/// keeps `t9_kernel_index_eq_inbox_fold` true by construction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttentionStatus {
    Open,
    Closed,
}

impl AttentionStatus {
    /// A closed v4 key is frozen. A closed `Legacy` key may reopen, because v3 kernels reused one
    /// string for every occurrence and freezing it would hide a notice that is still open.
    pub fn on_raised(prev: Option<Self>, kind: AttentionKind) -> Self {
        match prev {
            Some(Self::Closed) if kind != AttentionKind::Legacy => Self::Closed,
            _ => Self::Open,
        }
    }

    /// Returns `true` only for the first effective close; every other close is a no-op.
    pub fn is_effective_close(prev: Option<Self>) -> bool {
        prev == Some(Self::Open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_local_id_in_two_attempts_does_not_collide() {
        let a = AttentionKey::from_legacy(Some(AttemptId(1)), "k");
        let b = AttentionKey::from_legacy(Some(AttemptId(2)), "k");
        assert_ne!(a, b);
        assert_eq!(AttentionKey::from_legacy(None, "k").scope, AttentionScope::System);
    }

    #[test]
    fn closed_v4_key_is_frozen_and_legacy_key_may_reopen() {
        use AttentionStatus::{Closed, Open};
        assert_eq!(AttentionStatus::on_raised(None, AttentionKind::Approval), Open);
        assert_eq!(AttentionStatus::on_raised(Some(Closed), AttentionKind::Approval), Closed);
        assert_eq!(AttentionStatus::on_raised(Some(Closed), AttentionKind::Legacy), Open);
        assert!(AttentionStatus::is_effective_close(Some(Open)));
        assert!(!AttentionStatus::is_effective_close(Some(Closed)));
        assert!(!AttentionStatus::is_effective_close(None));
    }
}
