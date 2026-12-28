use thiserror::Error;

#[derive(Debug, Error)]
pub enum KernelError {
    #[error("policy error: {0}")]
    Policy(#[from] ade_policy::PolicyError),
    #[error("workspace error: {0}")]
    Workspace(#[from] ade_workspace::WorkspaceError),
    #[error("harness error: {0}")]
    Harness(#[from] ade_harness::HarnessError),
    #[error("sqlite wal error: {0}")]
    Wal(#[from] rusqlite::Error),
    #[error("WAL halted after persistence failure; all side effects blocked")]
    WalHalted,
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unknown entity: {0}")]
    NotFound(String),
    #[error("invalid state transition: {0}")]
    InvalidState(String),
    #[error("DAG cycle detected involving work item {0}")]
    DagCycle(u64),
    #[error("spawn budget exhausted for root work item {0}")]
    SpawnBudgetExhausted(u64),
    #[error("heavy permit capacity exhausted")]
    HeavyPermitExhausted,
    #[error("effect {0} is in phase {1:?}, blind retry forbidden")]
    EffectNotDispatchable(u64, ade_proto::EffectPhase),
    #[error("artifact conflict for {0} (same ref, different content hash)")]
    ArtifactConflict(String),
    #[error("winner already selected for work item {0}")]
    WinnerAlreadySelected(u64),
    #[error("verification failed or ineligible: {0}")]
    VerificationRejected(String),
    /// The candidate has no file changes, so there is nothing to verify or merge.
    #[error("attempt {0} has no code changes to verify or merge")]
    NoCodeChanges(u64),
    #[error("connector error: {0}")]
    Connector(String),
    #[error("recovery blocked: {0}")]
    RecoveryBlocked(String),
    #[error("stale repo binding: expected ({expected_instance}, gen={expected_gen}), got ({actual_instance}, gen={actual_gen})")]
    StaleRepoBinding {
        expected_instance: String,
        actual_instance: String,
        expected_gen: u64,
        actual_gen: u64,
    },
    #[error("adoption requires verified merge: {0}")]
    AdoptionRequiresVerifiedMerge(String),
    #[error("replayed or stale tool call rejected: {0}")]
    ReplayDetected(String),
}
