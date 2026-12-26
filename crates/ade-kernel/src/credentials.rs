use ade_policy::{ApprovalToken, PolicyError};
use ade_proto::{
    ActionManifest, AttemptEpoch, AttemptId, RepoId, TargetRef, TerminalVerifyOutcome, WorkItemId,
};
use ade_workspace::ExclusiveWorktreeLease;

/// Unforgeable proof minted ONLY inside `crate::verify` when kernel sandbox verification passes.
/// Private fields, NO `Clone`/`Copy`/`Deserialize`.
#[must_use = "VerifiedCandidate must be consumed by the merge queue"]
pub struct VerifiedCandidate {
    repo_id: RepoId,
    target_ref: TargetRef,
    base_oid: String,
    head_oid: String,
    tree_oid: String,
    recipe_hash: [u8; 32],
    policy_revision: u64,
    env_id: String,
    evidence_ref: String,
    _priv: (),
}

impl VerifiedCandidate {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn mint_from_kernel_verification(
        outcome: TerminalVerifyOutcome,
        repo_id: RepoId,
        target_ref: TargetRef,
        base_oid: String,
        head_oid: String,
        tree_oid: String,
        recipe_hash: [u8; 32],
        policy_revision: u64,
        env_id: String,
        evidence_ref: String,
    ) -> Result<Self, &'static str> {
        match outcome {
            TerminalVerifyOutcome::Passed => Ok(Self {
                repo_id,
                target_ref,
                base_oid,
                head_oid,
                tree_oid,
                recipe_hash,
                policy_revision,
                env_id,
                evidence_ref,
                _priv: (),
            }),
            TerminalVerifyOutcome::Failed => Err("VerifyOutcome::Failed cannot mint VerifiedCandidate"),
            TerminalVerifyOutcome::Flaky => Err("VerifyOutcome::Flaky must escalate, never mint VerifiedCandidate"),
            TerminalVerifyOutcome::InfraError => Err("VerifyOutcome::InfraError must escalate, never mint VerifiedCandidate"),
        }
    }

    pub fn repo_id(&self) -> RepoId {
        self.repo_id
    }
    pub fn target_ref(&self) -> &TargetRef {
        &self.target_ref
    }
    pub fn base_oid(&self) -> &str {
        &self.base_oid
    }
    pub fn head_oid(&self) -> &str {
        &self.head_oid
    }
    pub fn tree_oid(&self) -> &str {
        &self.tree_oid
    }
    pub fn recipe_hash(&self) -> &[u8; 32] {
        &self.recipe_hash
    }
    pub fn policy_revision(&self) -> u64 {
        self.policy_revision
    }
    pub fn env_id(&self) -> &str {
        &self.env_id
    }
    pub fn evidence_ref(&self) -> &str {
        &self.evidence_ref
    }
}

/// Unforgeable receipt minted ONLY inside `crate::merge_queue` after authoritative CAS succeeds.
/// Private fields, NO `Clone`/`Copy`/`Deserialize`.
pub struct MergeReceipt {
    repo_id: RepoId,
    target_ref: TargetRef,
    old_oid: String,
    new_oid: String,
    tree_oid: String,
    verification_id: String,
    _priv: (),
}

impl MergeReceipt {
    pub(crate) fn mint_after_cas(
        repo_id: RepoId,
        target_ref: TargetRef,
        old_oid: String,
        new_oid: String,
        tree_oid: String,
        verification_id: String,
    ) -> Self {
        Self {
            repo_id,
            target_ref,
            old_oid,
            new_oid,
            tree_oid,
            verification_id,
            _priv: (),
        }
    }

    pub fn repo_id(&self) -> RepoId {
        self.repo_id
    }
    pub fn target_ref(&self) -> &TargetRef {
        &self.target_ref
    }
    pub fn old_oid(&self) -> &str {
        &self.old_oid
    }
    pub fn new_oid(&self) -> &str {
        &self.new_oid
    }
    pub fn tree_oid(&self) -> &str {
        &self.tree_oid
    }
    pub fn verification_id(&self) -> &str {
        &self.verification_id
    }
}

pub struct QueuedState;
pub struct ExecutingState {
    pub(crate) lease: ExclusiveWorktreeLease,
}
pub struct WaitingHumanState {
    pub(crate) lease: ExclusiveWorktreeLease,
}
pub struct ReadyToMergeState {
    #[allow(dead_code)]
    pub(crate) lease: ExclusiveWorktreeLease,
    #[allow(dead_code)]
    pub(crate) proof: VerifiedCandidate,
}
pub struct IntegratedState {
    receipt: MergeReceipt,
}

/// Compile-time state machine wrapper with ALL fields private (`docs/ade-spec.md` v2.0 §5.2).
pub struct AttemptMachine<S> {
    id: AttemptId,
    work_item_id: WorkItemId,
    epoch: AttemptEpoch,
    state_revision: u64,
    state: S,
}

impl<S> AttemptMachine<S> {
    pub fn id(&self) -> AttemptId {
        self.id
    }
    pub fn work_item_id(&self) -> WorkItemId {
        self.work_item_id
    }
    pub fn epoch(&self) -> AttemptEpoch {
        self.epoch
    }
    pub fn state_revision(&self) -> u64 {
        self.state_revision
    }
}

impl AttemptMachine<QueuedState> {
    pub fn new_queued(id: AttemptId, work_item_id: WorkItemId, epoch: AttemptEpoch) -> Self {
        Self {
            id,
            work_item_id,
            epoch,
            state_revision: 0,
            state: QueuedState,
        }
    }

    pub fn start(self, lease: ExclusiveWorktreeLease) -> AttemptMachine<ExecutingState> {
        AttemptMachine {
            id: self.id,
            work_item_id: self.work_item_id,
            epoch: self.epoch,
            state_revision: self.state_revision + 1,
            state: ExecutingState { lease },
        }
    }
}

impl AttemptMachine<ExecutingState> {
    pub fn suspend_for_human(self) -> AttemptMachine<WaitingHumanState> {
        AttemptMachine {
            id: self.id,
            work_item_id: self.work_item_id,
            epoch: self.epoch,
            state_revision: self.state_revision + 1,
            state: WaitingHumanState {
                lease: self.state.lease,
            },
        }
    }

    pub fn pass_verification(self, proof: VerifiedCandidate) -> AttemptMachine<ReadyToMergeState> {
        AttemptMachine {
            id: self.id,
            work_item_id: self.work_item_id,
            epoch: self.epoch,
            state_revision: self.state_revision + 1,
            state: ReadyToMergeState {
                lease: self.state.lease,
                proof,
            },
        }
    }
}

impl AttemptMachine<WaitingHumanState> {
    /// Consumes token by value and returns strictly to `Executing` (never bypasses verification).
    pub fn resume_with_approval(
        self,
        token: ApprovalToken,
        manifest: &ActionManifest,
        now_ms: u64,
    ) -> Result<AttemptMachine<ExecutingState>, PolicyError> {
        let _receipt = token.consume(manifest, now_ms)?;
        Ok(AttemptMachine {
            id: self.id,
            work_item_id: self.work_item_id,
            epoch: self.epoch,
            state_revision: self.state_revision + 1,
            state: ExecutingState {
                lease: self.state.lease,
            },
        })
    }
}

impl AttemptMachine<ReadyToMergeState> {
    #[allow(dead_code)]
    pub(crate) fn integrate(
        self,
        receipt: MergeReceipt,
    ) -> (ExclusiveWorktreeLease, AttemptMachine<IntegratedState>) {
        (
            self.state.lease,
            AttemptMachine {
                id: self.id,
                work_item_id: self.work_item_id,
                epoch: self.epoch,
                state_revision: self.state_revision + 1,
                state: IntegratedState { receipt },
            },
        )
    }
}

impl AttemptMachine<IntegratedState> {
    pub fn receipt(&self) -> &MergeReceipt {
        &self.state.receipt
    }
}
