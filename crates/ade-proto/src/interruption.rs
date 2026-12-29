//! Interruption facts and dispatch ownership (`docs/ade-spec.md` v2.2 §3 Domain 1 B05, Domain 8 B39).

use serde::{Deserialize, Serialize};

use crate::budget::RootBudget;
use crate::ids::{
    ArtifactRef, AttemptEpoch, AttemptId, EffectId, InterruptionId, TurnId, WorkItemId, WorkspaceId,
};
use crate::policy::BotId;
use crate::sandbox::SessionRef;

/// What the adapter observed. Shown to Bots and humans; no kernel guard reads it (T5.2 d).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InterruptionReason {
    RateLimited,
    CooldownExhausted,
    DriverStartFailed,
    DriverExited,
    TurnTimedOut,
    AuthExpired,
    HostRestarted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterruptionObservation {
    #[serde(default)]
    pub exit_status: Option<i32>,
    pub normalized_reason: InterruptionReason,
    #[serde(default)]
    pub retry_after_ms: Option<u64>,
    /// SHA-256 of the raw error text. The text itself never enters the WAL.
    pub raw_cause_digest: [u8; 32],
    /// `UntrustedExternal` artifact that holds the raw error text.
    pub evidence_ref: ArtifactRef,
}

/// Effects of the attempt by phase at the moment of the interruption.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterruptionEffects {
    pub intent: Vec<EffectId>,
    pub dispatching: Vec<EffectId>,
    pub unknown: Vec<EffectId>,
    pub committed: Vec<EffectId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterruptedWorkspace {
    pub workspace_id: WorkspaceId,
    pub generation: u64,
    /// Private kernel reference of the full working tree, untracked files included.
    pub snapshot_ref: String,
    pub dirty: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterruptionFact {
    pub interruption_id: InterruptionId,
    pub attempt_id: AttemptId,
    pub attempt_epoch: AttemptEpoch,
    pub turn_id: TurnId,
    pub observed: InterruptionObservation,
    pub effects: InterruptionEffects,
    pub workspace: InterruptedWorkspace,
    #[serde(default)]
    pub session_ref: Option<SessionRef>,
    pub budget_left: RootBudget,
    /// Resumes since the attempt last made progress.
    pub resume_count: u32,
    /// Earliest time of a resume that no human asked for.
    pub not_before_ms: u64,
}

/// Who dispatched a work item. Immutable after creation; a work item without it has no owner.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DispatchOrigin {
    pub plan_id: u64,
    pub owner_bot_id: BotId,
    #[serde(default)]
    pub owner_work_item_id: Option<WorkItemId>,
    /// Arbiter command (plan confirmation or chat message) that led to the dispatch.
    pub origin_command_id: u64,
    pub plan_digest: [u8; 32],
}

/// Path on which a resume or an abandonment was allowed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResumeAuthority {
    Human,
    /// The requesting side of an owner decision. `attempt_id` is `None` when the Bot acted in the
    /// chat turn that answered a human message.
    Owner {
        #[serde(default)]
        attempt_id: Option<AttemptId>,
        #[serde(default)]
        bot_id: Option<BotId>,
    },
    SelfTriage,
}

/// Why a resume or an abandonment was refused. Nothing protected changes on a refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ResumeRejection {
    NotOwnerOfTarget,
    /// `auto_continue` is off, or the attempt read external content.
    SelfResumeNotPermitted,
    /// The interruption was already resumed or abandoned, or the epoch is old.
    StaleInterruption,
    ResumeBlockedByUnresolvedEffect,
    BackoffNotElapsed,
    MaxResumesReached,
    WorkNotActive,
    WorkspaceNotRetained,
    BudgetExhausted,
}

impl std::fmt::Display for ResumeRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let detail = match self {
            Self::NotOwnerOfTarget => "the caller did not dispatch this work",
            Self::SelfResumeNotPermitted => "automatic continuation is not allowed for this attempt",
            Self::StaleInterruption => "this interruption was already handled",
            Self::ResumeBlockedByUnresolvedEffect => {
                "an external effect has an unknown outcome; reconcile it first"
            }
            Self::BackoffNotElapsed => "the backoff has not elapsed",
            Self::MaxResumesReached => "only a human can resume this attempt now",
            Self::WorkNotActive => "the work item or a parent attempt is closed or has changed",
            Self::WorkspaceNotRetained => "the preserved workspace is not available",
            Self::BudgetExhausted => "the root budget cannot pay for another turn",
        };
        write!(f, "{self:?}: {detail}")
    }
}
