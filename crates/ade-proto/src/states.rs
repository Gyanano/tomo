use serde::{Deserialize, Serialize};

use crate::ids::InterruptionId;

/// 8-state WorkItem lifecycle (`docs/ade-spec.md` v2.0 §4.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WorkState {
    Blocked,
    Runnable,
    Running,
    WaitingHuman,
    IntegrationPending,
    Succeeded,
    Failed,
    Cancelled,
}

impl WorkState {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}

/// 14-state Attempt lifecycle (`docs/ade-spec.md` v2.1 §4.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AttemptState {
    Queued,
    Executing,
    WaitingChildren,
    WaitingHuman,
    Cooldown,
    Verifying,
    ReadyToMerge,
    Integrating,
    Cancelling,
    Recovering,
    Integrated,
    Returned,
    Failed,
    Cancelled,
}

impl AttemptState {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Integrated | Self::Returned | Self::Failed | Self::Cancelled
        )
    }

    /// Per T6: waiting/cooldown states MUST release execution slots.
    pub fn holds_execution_slot(self) -> bool {
        matches!(self, Self::Executing | Self::Verifying | Self::Integrating)
    }
}

/// Orthogonal completion kind recorded alongside `WorkState::Succeeded` (`docs/ade-spec.md` v2.1 E4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CompletionKind {
    VerifiedMerge,
    NonCodeDecision,
}

/// Crash-safe deferred DAG launch state (`docs/ade-spec.md` v2.1 E1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeferredLaunchPhase {
    Pending,
    Launched,
    Cancelled,
}

/// Orthogonal wait reason (`docs/ade-spec.md` v2.2 §4.3). An interruption is a reason of
/// `WaitingHuman`, not a state of its own (B49).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WaitReason {
    Approval,
    Clarification,
    DependencyFailure,
    BudgetExhausted,
    /// Read from v3 history only. A v4 kernel records `Interrupted` instead (B15).
    RateLimitExhausted,
    MergeConflict,
    ReverifyExhausted,
    ExternalSpecDrift,
    RecoveryUnknown,
    FlakyOrInfra,
    AuthExpired,
    Interrupted(InterruptionId),
}

/// 7-variant orthogonal verification outcome (`docs/ade-spec.md` v2.0 §4.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VerifyOutcome {
    None,
    Pending,
    Passed,
    Failed,
    Flaky,
    InfraError,
    Invalidated,
}

/// 4-value terminal outcome produced by kernel-executed verification (`docs/ade-spec.md` v2.0 §3 Domain 7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TerminalVerifyOutcome {
    Passed,
    Failed,
    Flaky,
    InfraError,
}

impl From<TerminalVerifyOutcome> for VerifyOutcome {
    fn from(v: TerminalVerifyOutcome) -> Self {
        match v {
            TerminalVerifyOutcome::Passed => Self::Passed,
            TerminalVerifyOutcome::Failed => Self::Failed,
            TerminalVerifyOutcome::Flaky => Self::Flaky,
            TerminalVerifyOutcome::InfraError => Self::InfraError,
        }
    }
}

/// 6-state supervised process lifecycle (`KillRequested != ProcessStopped`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProcessState {
    Absent,
    Starting,
    Running,
    Stopping,
    Stopped,
    Unknown,
}

/// 9-state isolated workspace lifecycle (`docs/ade-spec.md` v2.0 §3 Domain 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WorkspaceState {
    Absent,
    Provisioning,
    Idle,
    Leased,
    Revoking,
    Retained,
    Reclaiming,
    Deleting,
    Quarantined,
}

impl WorkspaceState {
    pub fn can_grant_lease(self) -> bool {
        matches!(self, Self::Idle)
    }

    pub fn is_blocked_for_grant(self) -> bool {
        matches!(
            self,
            Self::Revoking | Self::Reclaiming | Self::Deleting | Self::Quarantined
        )
    }
}

/// 6-phase two-phase external effect ledger state (`docs/ade-spec.md` v2.0 §3 Domain 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EffectPhase {
    Intent,
    Dispatching,
    Committed,
    FailedProven,
    Unknown,
    CancelledBeforeDispatch,
}

impl EffectPhase {
    pub fn can_dispatch(self) -> bool {
        matches!(self, Self::Intent)
    }
}

/// Ordered trust lattice: lowest trust dominates under derivation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TrustLevel {
    UntrustedExternal = 0,
    InternalDerived = 1,
    HumanAuthored = 2,
    TrustedKernel = 3,
}

impl TrustLevel {
    pub fn min_trust(a: Self, b: Self) -> Self {
        a.min(b)
    }
}

/// Narrowed repository lock classes (`docs/ade-spec.md` v2.0 §3 Domain 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GitOpClass {
    SharedMeta,
    WorktreeLocal,
    ReadOnly,
}

/// Heavy permit supervisor reservation phase (T6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HeavyPhase {
    Reserved,
    Starting,
    Running,
    Stopping,
    ConfirmedStopped,
    Unknown,
}
