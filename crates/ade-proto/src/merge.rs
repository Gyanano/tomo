//! Durable merge intent, review proof, and auto-merge mode (`docs/ade-spec.md` v2.2 B20-B23).

use serde::{Deserialize, Serialize};

use crate::ids::{AttemptEpoch, AttemptId, PolicyDeps, RepoInstanceId, TargetRef, WorkItemId};
use crate::policy::PolicyProofRef;

/// Identifier of one merge operation intent recorded before authoritative CAS.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MergeOperationId(pub u64);

/// Policy switch governing optional auto-merge into non-protected branches (B20/B23).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum AutoMergeMode {
    #[default]
    Off,
    On {
        target_patterns: Vec<String>,
    },
}

/// Recorded authorization source attached to a merge intent and receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MergeAuthorization {
    Human { command_id: u64 },
    AutoMerge(PolicyProofRef),
    Unattributed,
}

/// Durable pre-CAS merge intent binding all 13 fields required by spec B21.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableMergeIntent {
    pub merge_operation_id: MergeOperationId,
    pub repo_instance_id: RepoInstanceId,
    pub canonical_target_identity: TargetRef,
    pub work_item_id: WorkItemId,
    pub attempt_id: AttemptId,
    pub attempt_epoch: AttemptEpoch,
    pub old_oid: String,
    pub candidate_oid: String,
    pub tree_oid: String,
    pub verification_context_digest: [u8; 32],
    #[serde(default)]
    pub review_proof_digest: Option<[u8; 32]>,
    pub authorization_source: MergeAuthorization,
    pub policy_deps: PolicyDeps,
}

/// Verdict produced by an independent read-only review session (B22).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReviewVerdict {
    Approved,
    ChangesRequested,
}

/// Persistent record backing `ReviewProof` (`docs/ade-spec.md` v2.2 B22).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRecord {
    pub candidate_oid: String,
    pub tree_oid: String,
    pub base_oid: String,
    pub policy_deps: PolicyDeps,
    pub author_attempt_id: AttemptId,
    pub reviewer_attempt: AttemptId,
    pub reviewer_session_id: String,
    pub reviewer_family: String,
    pub verdict: ReviewVerdict,
    #[serde(default)]
    pub family_evidence: Option<[u8; 32]>,
}
