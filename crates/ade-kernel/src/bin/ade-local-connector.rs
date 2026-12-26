use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use ade_proto::{
    ConnectorCapabilities, ExternalTicketSnapshot, JsonRpcRequest, JsonRpcResponse,
    LogicalOperation, WritebackOutcome,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Default, Serialize, Deserialize)]
struct Store {
    tickets: BTreeMap<String, ExternalTicketSnapshot>,
    ops: BTreeMap<String, (Vec<u8>, WritebackOutcome)>,
}

fn load_store(path: &PathBuf) -> Store {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_store(path: &PathBuf, store: &Store) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(store) {
        let _ = fs::write(path, json);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let store_path = args
        .windows(2)
        .find(|w| w[0] == "--store")
        .map(|w| PathBuf::from(&w[1]))
        .unwrap_or_else(|| PathBuf::from(".ade/local-tickets.json"));

    let mut store = load_store(&store_path);
    let mut _auth_token: Option<String> = None;

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let req: JsonRpcRequest = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(e) => {
                let err = JsonRpcResponse::err(0, -32700, format!("parse error: {e}"));
                let _ = writeln!(stdout, "{}", serde_json::to_string(&err).unwrap());
                let _ = stdout.flush();
                continue;
            }
        };

        let resp = match req.method.as_str() {
            "initialize" => {
                _auth_token = req
                    .params
                    .get("auth_token")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let caps = ConnectorCapabilities {
                    protocol_version: "2.0".to_string(),
                    provider: "local".to_string(),
                    supports_idempotency_key: true,
                    supports_query_result: true,
                    supports_conditional_update: true,
                };
                JsonRpcResponse::ok(req.id, serde_json::to_value(caps).unwrap())
            }
            "list_tickets" => {
                let list: Vec<&ExternalTicketSnapshot> = store.tickets.values().collect();
                JsonRpcResponse::ok(req.id, serde_json::to_value(list).unwrap())
            }
            "upsert_ticket" => match serde_json::from_value::<ExternalTicketSnapshot>(req.params) {
                Ok(t) => {
                    store.tickets.insert(t.external_id.clone(), t);
                    save_store(&store_path, &store);
                    JsonRpcResponse::ok(req.id, json!({ "ok": true }))
                }
                Err(e) => JsonRpcResponse::err(req.id, -32602, format!("invalid ticket: {e}")),
            },
            "writeback" => match serde_json::from_value::<LogicalOperation>(req.params) {
                Ok(op) => {
                    let digest_vec = op.payload_digest.to_vec();
                    let outcome = if let Some((prev_digest, prev_outcome)) = store.ops.get(&op.operation_id) {
                        if prev_digest == &digest_vec {
                            match prev_outcome {
                                WritebackOutcome::Applied {
                                    receipt_id,
                                    new_revision,
                                } => WritebackOutcome::AlreadyApplied {
                                    receipt_id: receipt_id.clone(),
                                    revision: *new_revision,
                                },
                                other => other.clone(),
                            }
                        } else {
                            WritebackOutcome::DigestMismatchRejected
                        }
                    } else if let Some(ticket) = store.tickets.get_mut(&op.external_id) {
                        if ticket.remote_revision != op.expected_remote_revision {
                            WritebackOutcome::Conflict {
                                actual_revision: ticket.remote_revision,
                            }
                        } else {
                            ticket.remote_revision += 1;
                            if let Ok(payload) = serde_json::from_str::<serde_json::Value>(&op.payload_json) {
                                if let Some(st) = payload.get("status").and_then(|v| v.as_str()) {
                                    ticket.status = st.to_string();
                                }
                            }
                            let out = WritebackOutcome::Applied {
                                receipt_id: format!("rcpt-{}-r{}", op.operation_id, ticket.remote_revision),
                                new_revision: ticket.remote_revision,
                            };
                            store.ops.insert(op.operation_id.clone(), (digest_vec, out.clone()));
                            save_store(&store_path, &store);
                            out
                        }
                    } else {
                        WritebackOutcome::Unknown
                    };
                    JsonRpcResponse::ok(req.id, serde_json::to_value(outcome).unwrap())
                }
                Err(e) => JsonRpcResponse::err(req.id, -32602, format!("invalid op: {e}")),
            },
            "query_operation" => {
                let op_id = req
                    .params
                    .get("operation_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let found = store.ops.get(op_id).map(|(_, o)| o.clone());
                JsonRpcResponse::ok(req.id, serde_json::to_value(found).unwrap())
            }
            "check_env_has_secret" => {
                let leaked = std::env::vars().any(|(k, _)| {
                    let up = k.to_ascii_uppercase();
                    up.contains("TOKEN") || up.contains("SECRET") || up.contains("API_KEY")
                });
                JsonRpcResponse::ok(req.id, json!({ "leaked": leaked }))
            }
            other => JsonRpcResponse::err(req.id, -32601, format!("unknown method: {other}")),
        };

        let _ = writeln!(stdout, "{}", serde_json::to_string(&resp).unwrap());
        let _ = stdout.flush();
    }
}
