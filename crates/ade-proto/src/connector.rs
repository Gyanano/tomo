use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::states::TrustLevel;

/// Declared capabilities of an out-of-process JSON-RPC 2.0 ticket connector (A15).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorCapabilities {
    pub protocol_version: String,
    pub provider: String,
    pub supports_idempotency_key: bool,
    pub supports_query_result: bool,
    pub supports_conditional_update: bool,
}

/// Stable logical writeback operation (`docs/ade-spec.md` v2.0 §3 Domain 1).
/// Replaces fragile `hash(work_item_id, target_state, revision)` to preserve A -> B -> A transitions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogicalOperation {
    pub provider: String,
    pub account_scope: String,
    pub external_id: String,
    pub operation_id: String,
    pub operation_kind: String,
    pub payload_json: String,
    pub payload_digest: [u8; 32],
    pub expected_remote_revision: u64,
}

impl LogicalOperation {
    pub fn compute_payload_digest(operation_kind: &str, payload_json: &str) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"ADE-LOGICAL-OP-V2\0");
        h.update((operation_kind.len() as u64).to_be_bytes());
        h.update(operation_kind.as_bytes());
        h.update((payload_json.len() as u64).to_be_bytes());
        h.update(payload_json.as_bytes());
        h.finalize().into()
    }
}

/// 4-state (+ digest-mismatch rejection) remote writeback receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status")]
pub enum WritebackOutcome {
    Applied {
        receipt_id: String,
        new_revision: u64,
    },
    AlreadyApplied {
        receipt_id: String,
        revision: u64,
    },
    Conflict {
        actual_revision: u64,
    },
    Unknown,
    DigestMismatchRejected,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalTicketSnapshot {
    pub provider: String,
    pub external_id: String,
    pub title: String,
    pub body: String,
    pub remote_revision: u64,
    pub status: String,
    pub trust: TrustLevel,
    pub dependencies: Vec<String>,
    pub affected_repo: String,
    pub target_ref: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: u64,
    pub method: String,
    pub params: serde_json::Value,
}

impl JsonRpcRequest {
    pub fn new(id: u64, method: impl Into<String>, params: serde_json::Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            method: method.into(),
            params,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

impl JsonRpcResponse {
    pub fn ok(id: u64, result: serde_json::Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: u64, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data: None,
            }),
        }
    }
}
