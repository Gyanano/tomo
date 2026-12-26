pub mod connector_client;
pub mod credentials;
pub mod error;
pub mod merge_queue;
pub mod orchestrator;
pub mod recovery;
#[cfg(feature = "server")]
pub mod server;
pub mod trace_emitter;
pub mod verify;
pub mod wal;

pub use connector_client::JsonRpcTicketClient;
pub use credentials::{
    AttemptMachine, ExecutingState, IntegratedState, MergeReceipt, QueuedState, ReadyToMergeState,
    VerifiedCandidate, WaitingHumanState,
};
pub use error::KernelError;
pub use merge_queue::MergeQueue;
pub use orchestrator::{
    ApprovedProtectedProof, AttemptRecord, FinalizeVerifyStep, Kernel, PrepareVerifyResult,
    PreparedVerification, ResumeStrategy, WorkItemRecord,
};
pub use recovery::{recover_from_wal, EffectReconciler, ProbeOutcome, RevalidatedRuntimeState};
pub use trace_emitter::export_wal_events_to_jsonl;
pub use verify::{
    execute_sandboxed_verification_without_permit, inspect_anti_tampering,
    parse_observed_test_count, run_sandboxed_verification, AntiTamperReport, HeavyPermitLedger,
    VerificationExecutionResult, VerificationRecipe,
};
pub use wal::{patch_contains_secret_indicator, EffectRecord, HeavyReservationRecord, WalStore};
