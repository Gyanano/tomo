use serde::{Deserialize, Serialize};

/// Canonical JSONL record matching `specs/traces/trace_validator.mjs` (G9).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalTraceRecord {
    pub schema_version: u16,
    pub seq_id: u64,
    pub action_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_item_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt_epoch: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_revision_from: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_revision_to: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tree_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fencing_token: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_oid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate_oid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified_oid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verify_outcome: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_oid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_oid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verification_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy_revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_phase: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permit_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_cursor_exclusive: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_cursor_inclusive: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applied_sum: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_sum: Option<i64>,
    // v2.1 (schema_version = 3) optional trace fields
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_attempt_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child_attempt_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delegation_gen: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub return_evidence_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_tree_oid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate_tree_oid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified_tree_oid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deferred_phase: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_instance_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mount_generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dedupe_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver_instance_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transaction_id: Option<u64>,
}

impl CanonicalTraceRecord {
    pub fn new(seq_id: u64, action_name: impl Into<String>) -> Self {
        Self {
            schema_version: 3,
            seq_id,
            action_name: action_name.into(),
            ..Default::default()
        }
    }
}
