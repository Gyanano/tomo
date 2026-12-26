use serde::{Deserialize, Serialize};

use crate::policy::{ActionManifest, ApprovalToken, AttemptEpoch, AttemptId, PolicyError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VerifyOutcome {
    Passed,
    Failed,
    Flaky,
    InfraError,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkItemId(pub u64);

/// 四类不可伪造凭证（所有字段私有，且均不派生 Deserialize）
pub struct ExclusiveWorktreeLease {
    tree_id: u64,
    generation: u64,
    owner: AttemptId,
    _priv: (),
}

impl ExclusiveWorktreeLease {
    #[allow(dead_code)]
    pub(crate) fn mint_for_verified_test(tree_id: u64, generation: u64, owner: AttemptId) -> Self {
        Self {
            tree_id,
            generation,
            owner,
            _priv: (),
        }
    }

    pub fn tree_id(&self) -> u64 {
        self.tree_id
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn owner(&self) -> AttemptId {
        self.owner
    }
}

pub struct VerifiedCandidate {
    base_oid: String,
    candidate_oid: String,
    tree_oid: String,
    policy_revision: u64,
    evidence_ref: String,
    _priv: (),
}

impl VerifiedCandidate {
    pub fn from_kernel_verification(
        outcome: VerifyOutcome,
        base_oid: String,
        candidate_oid: String,
        tree_oid: String,
        policy_revision: u64,
        evidence_ref: String,
    ) -> Result<Self, &'static str> {
        match outcome {
            VerifyOutcome::Passed => Ok(Self {
                base_oid,
                candidate_oid,
                tree_oid,
                policy_revision,
                evidence_ref,
                _priv: (),
            }),
            VerifyOutcome::Failed => Err("VerifyFailed cannot mint VerifiedCandidate"),
            VerifyOutcome::Flaky => Err("Flaky must escalate to inbox, never mint VerifiedCandidate"),
            VerifyOutcome::InfraError => Err("InfraError must escalate, never mint VerifiedCandidate"),
        }
    }

    pub fn base_oid(&self) -> &str {
        &self.base_oid
    }

    pub fn candidate_oid(&self) -> &str {
        &self.candidate_oid
    }

    pub fn tree_oid(&self) -> &str {
        &self.tree_oid
    }

    pub fn policy_revision(&self) -> u64 {
        self.policy_revision
    }

    pub fn evidence_ref(&self) -> &str {
        &self.evidence_ref
    }
}

pub struct MergeReceipt {
    merged_oid: String,
    _priv: (),
}

impl MergeReceipt {
    pub fn merged_oid(&self) -> &str {
        &self.merged_oid
    }
}

pub struct Queued;
pub struct Executing {
    lease: ExclusiveWorktreeLease,
}
pub struct WaitingHuman {
    lease: ExclusiveWorktreeLease,
}
pub struct ReadyToMerge {
    lease: ExclusiveWorktreeLease,
    proof: VerifiedCandidate,
}
pub struct Integrated {
    receipt: MergeReceipt,
}

/// 所有字段私有：模块外无法直接结构体字面量伪造任何状态
pub struct AttemptMachine<S> {
    id: AttemptId,
    work_item_id: WorkItemId,
    epoch: AttemptEpoch,
    state_revision: u64,
    state: S,
}

impl AttemptMachine<Queued> {
    pub fn new_queued(id: AttemptId, work_item_id: WorkItemId, epoch: AttemptEpoch) -> Self {
        Self {
            id,
            work_item_id,
            epoch,
            state_revision: 0,
            state: Queued,
        }
    }

    pub fn start(
        self,
        lease: ExclusiveWorktreeLease,
    ) -> Result<AttemptMachine<Executing>, &'static str> {
        if lease.owner != self.id {
            return Err("lease owner mismatch");
        }
        Ok(AttemptMachine {
            id: self.id,
            work_item_id: self.work_item_id,
            epoch: self.epoch,
            state_revision: self.state_revision + 1,
            state: Executing { lease },
        })
    }
}

impl AttemptMachine<Executing> {
    pub fn suspend_for_human(self) -> AttemptMachine<WaitingHuman> {
        AttemptMachine {
            id: self.id,
            work_item_id: self.work_item_id,
            epoch: self.epoch,
            state_revision: self.state_revision + 1,
            state: WaitingHuman {
                lease: self.state.lease,
            },
        }
    }

    pub fn pass_verification(self, proof: VerifiedCandidate) -> AttemptMachine<ReadyToMerge> {
        AttemptMachine {
            id: self.id,
            work_item_id: self.work_item_id,
            epoch: self.epoch,
            state_revision: self.state_revision + 1,
            state: ReadyToMerge {
                lease: self.state.lease,
                proof,
            },
        }
    }
}

impl AttemptMachine<WaitingHuman> {
    /// 与 Quint M3 严格对齐：按值消费令牌后返回 Executing（绝不跳过验证直入 ReadyToMerge）
    pub fn resume_with_approval(
        self,
        token: ApprovalToken,
        manifest: &ActionManifest,
        now_ms: u64,
    ) -> Result<AttemptMachine<Executing>, PolicyError> {
        let _receipt = token.consume(manifest, now_ms)?;
        Ok(AttemptMachine {
            id: self.id,
            work_item_id: self.work_item_id,
            epoch: self.epoch,
            state_revision: self.state_revision + 1,
            state: Executing {
                lease: self.state.lease,
            },
        })
    }
}

impl AttemptMachine<ReadyToMerge> {
    pub fn merge_cas(self, current_head_pre: &str) -> Result<AttemptMachine<Integrated>, &'static str> {
        if self.state.proof.base_oid != current_head_pre {
            return Err("CAS mismatch: HEAD_pre != proof.base_oid");
        }
        let merged_oid = self.state.proof.candidate_oid.clone();
        let _ = self.state.lease;
        Ok(AttemptMachine {
            id: self.id,
            work_item_id: self.work_item_id,
            epoch: self.epoch,
            state_revision: self.state_revision + 1,
            state: Integrated {
                receipt: MergeReceipt {
                    merged_oid,
                    _priv: (),
                },
            },
        })
    }
}

impl AttemptMachine<Integrated> {
    pub fn merged_oid(&self) -> &str {
        self.state.receipt.merged_oid()
    }
}

impl<S> AttemptMachine<S> {
    pub fn id(&self) -> AttemptId {
        self.id
    }
    pub fn work_item_id(&self) -> &WorkItemId {
        &self.work_item_id
    }
    pub fn epoch(&self) -> AttemptEpoch {
        self.epoch
    }
    pub fn state_revision(&self) -> u64 {
        self.state_revision
    }
}

/// 4 阶段受控 WAL 恢复重建（禁止旧格式/缺证据事件直接构造运行时凭证）
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoricalWalEvent {
    pub schema_version: u16,
    pub claimed_state: String,
    pub has_verification_evidence: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RevalidatedState {
    NeedsRevalidation,
    UnknownBlocked,
    SafeIdle,
}

pub fn restore_from_wal(ev: &HistoricalWalEvent) -> RevalidatedState {
    if ev.schema_version != 2 {
        return RevalidatedState::UnknownBlocked;
    }
    match ev.claimed_state.as_str() {
        "ReadyToMerge" if !ev.has_verification_evidence => RevalidatedState::NeedsRevalidation,
        "ReadyToMerge" => RevalidatedState::NeedsRevalidation, // 仍须重新对账与确认基线
        "Dispatching" | "Unknown" => RevalidatedState::UnknownBlocked,
        _ => RevalidatedState::SafeIdle,
    }
}
