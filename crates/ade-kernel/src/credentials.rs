use ade_policy::{ApprovalToken, PolicyError};
use ade_proto::{
    ActionManifest, AttemptEpoch, AttemptId, PolicyDeps, RepoId, TargetRef, TerminalVerifyOutcome,
    WorkItemId,
};
use ade_workspace::ExclusiveWorktreeLease;

/// Exact object one verification run judged. The proof keeps all of it, so a result cannot be
/// credited to another attempt, work item, commit or tree (T1, T7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CandidateBinding {
    pub attempt_id: AttemptId,
    pub work_item_id: WorkItemId,
    pub repo_id: RepoId,
    pub target_ref: TargetRef,
    pub base_oid: String,
    pub head_oid: String,
    pub tree_oid: String,
    pub recipe_hash: [u8; 32],
    /// `Protected` and `Recipe(target_ref)` as they were when verification started.
    pub policy_deps: PolicyDeps,
}

/// Unforgeable proof minted ONLY inside `crate::verify` when kernel sandbox verification passes.
/// Private fields, NO `Clone`/`Copy`/`Deserialize`.
#[must_use = "VerifiedCandidate must be consumed by the merge queue"]
pub struct VerifiedCandidate {
    binding: CandidateBinding,
    env_id: String,
    evidence_ref: String,
    _priv: (),
}

impl VerifiedCandidate {
    pub(crate) fn mint_from_kernel_verification(
        outcome: TerminalVerifyOutcome,
        binding: CandidateBinding,
        env_id: String,
        evidence_ref: String,
    ) -> Result<Self, &'static str> {
        match outcome {
            TerminalVerifyOutcome::Passed => Ok(Self {
                binding,
                env_id,
                evidence_ref,
                _priv: (),
            }),
            TerminalVerifyOutcome::Failed => Err("VerifyOutcome::Failed cannot mint VerifiedCandidate"),
            TerminalVerifyOutcome::Flaky => Err("VerifyOutcome::Flaky must escalate, never mint VerifiedCandidate"),
            TerminalVerifyOutcome::InfraError => Err("VerifyOutcome::InfraError must escalate, never mint VerifiedCandidate"),
        }
    }

    pub(crate) fn binding(&self) -> &CandidateBinding {
        &self.binding
    }
    pub fn attempt_id(&self) -> AttemptId {
        self.binding.attempt_id
    }
    pub fn work_item_id(&self) -> WorkItemId {
        self.binding.work_item_id
    }
    pub fn repo_id(&self) -> RepoId {
        self.binding.repo_id
    }
    pub fn target_ref(&self) -> &TargetRef {
        &self.binding.target_ref
    }
    pub fn base_oid(&self) -> &str {
        &self.binding.base_oid
    }
    pub fn head_oid(&self) -> &str {
        &self.binding.head_oid
    }
    pub fn tree_oid(&self) -> &str {
        &self.binding.tree_oid
    }
    pub fn recipe_hash(&self) -> &[u8; 32] {
        &self.binding.recipe_hash
    }
    pub fn policy_deps(&self) -> &PolicyDeps {
        &self.binding.policy_deps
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
