use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use ade_proto::{
    ConnectorCapabilities, ExternalTicketSnapshot, JsonRpcRequest, JsonRpcResponse,
    LogicalOperation, TrustLevel, WritebackOutcome,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Default, Serialize, Deserialize)]
struct OpLedger {
    ops: BTreeMap<String, (Vec<u8>, WritebackOutcome)>,
}

fn load_ledger(path: &PathBuf) -> OpLedger {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_ledger(path: &PathBuf, ledger: &OpLedger) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json_str) = serde_json::to_string_pretty(ledger) {
        let _ = fs::write(path, json_str);
    }
}

fn sanitize_header_value(raw: &str) -> String {
    raw.chars()
        .filter(|c| !matches!(c, '\r' | '\n' | '"'))
        .collect()
}

/// Invokes `curl` with `-K -` so the GitHub auth token is passed strictly via stdin pipe
/// and NEVER appears in child process argv or environment variables.
fn curl_github_request(
    method: &str,
    url: &str,
    auth_token: Option<&str>,
    body_json: Option<&str>,
) -> Result<(u16, String), String> {
    let mut cmd = Command::new("curl");
    cmd.env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for k in [
        "PATH",
        "HOME",
        "TMPDIR",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "SystemRoot",
        "PATHEXT",
        "TEMP",
    ] {
        if let Ok(v) = std::env::var(k) {
            cmd.env(k, v);
        }
    }

    cmd.args(["-sS", "-w", "\n%{http_code}", "-K", "-", "-X", method]);
    if let Some(body) = body_json {
        cmd.args(["--data-raw", body]);
    }
    cmd.arg(url);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn curl: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        let mut cfg = String::new();
        cfg.push_str("header = \"Accept: application/vnd.github+json\"\n");
        cfg.push_str("header = \"User-Agent: tomo-github-connector/2.0\"\n");
        cfg.push_str("header = \"Content-Type: application/json\"\n");
        if let Some(tok) = auth_token {
            let safe_tok = sanitize_header_value(tok);
            if !safe_tok.is_empty() {
                cfg.push_str(&format!("header = \"Authorization: Bearer {safe_tok}\"\n"));
            }
        }
        stdin
            .write_all(cfg.as_bytes())
            .map_err(|e| format!("failed to write curl config to stdin: {e}"))?;
        // Close stdin so curl begins executing immediately.
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("curl wait failed: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("curl exited with {}: {stderr}", output.status));
    }

    let raw = String::from_utf8_lossy(&output.stdout).to_string();
    let (body, code_str) = match raw.rsplit_once('\n') {
        Some((b, c)) => (b.to_string(), c.trim()),
        None => (String::new(), raw.trim()),
    };
    let status = code_str
        .parse::<u16>()
        .map_err(|_| format!("invalid HTTP status from curl: {code_str:?}"))?;
    Ok((status, body))
}

fn extract_issue_revision(issue: &Value) -> u64 {
    if let Some(rev) = issue.get("remote_revision").and_then(|v| v.as_u64()) {
        return rev;
    }
    issue
        .get("comments")
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        .saturating_add(1)
}

fn find_remote_marker_status(
    comments: &[Value],
    operation_id: &str,
    expected_digest16: &str,
) -> Option<(bool /* digest_matches */, String /* comment_id */)> {
    let prefix = format!("<!-- tomo-op:{operation_id}:");
    for c in comments {
        let body = c.get("body").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(start) = body.find(&prefix) {
            let rest = &body[start + prefix.len()..];
            let found_digest = rest.split_whitespace().next().unwrap_or("");
            let cid = c
                .get("id")
                .map(|v| v.to_string().trim_matches('"').to_string())
                .unwrap_or_else(|| "remote".to_string());
            return Some((found_digest == expected_digest16, cid));
        }
    }
    None
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let ledger_path = args
        .windows(2)
        .find(|w| w[0] == "--ledger" || w[0] == "--store")
        .map(|w| PathBuf::from(&w[1]))
        .unwrap_or_else(|| PathBuf::from(".tomo/github-connector-ledger.json"));
    let mut repo = args
        .windows(2)
        .find(|w| w[0] == "--repo")
        .map(|w| w[1].clone())
        .unwrap_or_default();
    let mut api_base_url = args
        .windows(2)
        .find(|w| w[0] == "--api-base-url")
        .map(|w| w[1].trim_end_matches('/').to_string())
        .unwrap_or_else(|| "https://api.github.com".to_string());

    let mut ledger = load_ledger(&ledger_path);
    let mut auth_token: Option<String> = None;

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
                auth_token = req
                    .params
                    .get("auth_token")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                if let Some(r) = req.params.get("repo").and_then(|v| v.as_str()) {
                    if !r.is_empty() {
                        repo = r.to_string();
                    }
                }
                if let Some(base) = req.params.get("api_base_url").and_then(|v| v.as_str()) {
                    if !base.is_empty() {
                        api_base_url = base.trim_end_matches('/').to_string();
                    }
                }
                let caps = ConnectorCapabilities {
                    protocol_version: "2.0".to_string(),
                    provider: "github".to_string(),
                    supports_idempotency_key: true,
                    supports_query_result: true,
                    supports_conditional_update: true,
                };
                JsonRpcResponse::ok(req.id, serde_json::to_value(caps).unwrap())
            }
            "list_tickets" => {
                if repo.is_empty() {
                    JsonRpcResponse::err(req.id, -32602, "connector not initialized with `repo`")
                } else {
                    let url = format!("{api_base_url}/repos/{repo}/issues?state=open");
                    match curl_github_request("GET", &url, auth_token.as_deref(), None) {
                        Ok((status, body)) if (200..300).contains(&status) => {
                            match serde_json::from_str::<Vec<Value>>(&body) {
                                Ok(items) => {
                                    let tickets: Vec<ExternalTicketSnapshot> = items
                                        .into_iter()
                                        .filter(|it| it.get("pull_request").is_none())
                                        .map(|it| {
                                            let number = it
                                                .get("number")
                                                .and_then(|v| v.as_u64())
                                                .map(|n| n.to_string())
                                                .or_else(|| {
                                                    it.get("id")
                                                        .and_then(|v| v.as_str())
                                                        .map(str::to_string)
                                                })
                                                .unwrap_or_else(|| "0".to_string());
                                            ExternalTicketSnapshot {
                                                provider: "github".to_string(),
                                                external_id: number,
                                                title: it
                                                    .get("title")
                                                    .and_then(|v| v.as_str())
                                                    .unwrap_or("")
                                                    .to_string(),
                                                body: it
                                                    .get("body")
                                                    .and_then(|v| v.as_str())
                                                    .unwrap_or("")
                                                    .to_string(),
                                                remote_revision: extract_issue_revision(&it),
                                                status: it
                                                    .get("state")
                                                    .and_then(|v| v.as_str())
                                                    .unwrap_or("open")
                                                    .to_string(),
                                                trust: TrustLevel::UntrustedExternal,
                                                dependencies: Vec::new(),
                                                affected_repo: repo.clone(),
                                                target_ref: "refs/heads/main".to_string(),
                                            }
                                        })
                                        .collect();
                                    JsonRpcResponse::ok(
                                        req.id,
                                        serde_json::to_value(tickets).unwrap(),
                                    )
                                }
                                Err(e) => JsonRpcResponse::err(
                                    req.id,
                                    -32000,
                                    format!("failed to parse GitHub issues JSON: {e}"),
                                ),
                            }
                        }
                        Ok((status, body)) => JsonRpcResponse::err(
                            req.id,
                            -32001,
                            format!("GitHub API HTTP {status}: {body}"),
                        ),
                        Err(e) => JsonRpcResponse::err(req.id, -32002, e),
                    }
                }
            }
            "writeback" => match serde_json::from_value::<LogicalOperation>(req.params) {
                Ok(op) => {
                    let digest_vec = op.payload_digest.to_vec();
                    let digest_hex = hex::encode(op.payload_digest);
                    let digest16 = &digest_hex[..16];
                    let marker = format!("<!-- tomo-op:{}:{digest16} -->", op.operation_id);

                    let outcome = if let Some((prev_digest, prev_outcome)) =
                        ledger.ops.get(&op.operation_id)
                    {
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
                    } else if repo.is_empty() {
                        WritebackOutcome::Unknown
                    } else {
                        // 1. Check remote comments for existing idempotency marker (crash recovery)
                        let comments_url = format!(
                            "{api_base_url}/repos/{repo}/issues/{}/comments",
                            op.external_id
                        );
                        let remote_match = match curl_github_request(
                            "GET",
                            &comments_url,
                            auth_token.as_deref(),
                            None,
                        ) {
                            Ok((status, body)) if (200..300).contains(&status) => {
                                serde_json::from_str::<Vec<Value>>(&body)
                                    .ok()
                                    .and_then(|cs| {
                                        find_remote_marker_status(&cs, &op.operation_id, digest16)
                                    })
                            }
                            _ => None,
                        };

                        if let Some((matches_digest, cid)) = remote_match {
                            if matches_digest {
                                let out = WritebackOutcome::AlreadyApplied {
                                    receipt_id: format!("gh-comment-{cid}"),
                                    revision: op.expected_remote_revision.saturating_add(1),
                                };
                                ledger.ops.insert(
                                    op.operation_id.clone(),
                                    (digest_vec, out.clone()),
                                );
                                save_ledger(&ledger_path, &ledger);
                                out
                            } else {
                                WritebackOutcome::DigestMismatchRejected
                            }
                        } else {
                            // 2. Conditional revision check on the issue
                            let issue_url = format!(
                                "{api_base_url}/repos/{repo}/issues/{}",
                                op.external_id
                            );
                            let cond_check = curl_github_request(
                                "GET",
                                &issue_url,
                                auth_token.as_deref(),
                                None,
                            );
                            match cond_check {
                                Ok((404, _)) => WritebackOutcome::Unknown,
                                Ok((status, body)) if (200..300).contains(&status) => {
                                    let actual_rev = serde_json::from_str::<Value>(&body)
                                        .ok()
                                        .map(|v| extract_issue_revision(&v))
                                        .unwrap_or(op.expected_remote_revision);
                                    if op.expected_remote_revision > 0
                                        && actual_rev != op.expected_remote_revision
                                    {
                                        WritebackOutcome::Conflict {
                                            actual_revision: actual_rev,
                                        }
                                    } else {
                                        // 3. Post comment containing `<!-- tomo-op:<op_id>:<digest16> -->`
                                        let payload_val =
                                            serde_json::from_str::<Value>(&op.payload_json).ok();
                                        let text = payload_val
                                            .as_ref()
                                            .and_then(|v| {
                                                v.get("comment")
                                                    .or_else(|| v.get("body"))
                                                    .and_then(|s| s.as_str())
                                            })
                                            .unwrap_or(&op.payload_json);
                                        let comment_body = json!({
                                            "body": format!("{text}\n\n{marker}")
                                        })
                                        .to_string();

                                        match curl_github_request(
                                            "POST",
                                            &comments_url,
                                            auth_token.as_deref(),
                                            Some(&comment_body),
                                        ) {
                                            Ok((c_status, c_body))
                                                if (200..300).contains(&c_status) =>
                                            {
                                                let cid = serde_json::from_str::<Value>(&c_body)
                                                    .ok()
                                                    .and_then(|v| {
                                                        v.get("id").map(|id| {
                                                            id.to_string()
                                                                .trim_matches('"')
                                                                .to_string()
                                                        })
                                                    })
                                                    .unwrap_or_else(|| op.operation_id.clone());

                                                // Optional issue state transition if payload requests closed
                                                if let Some(st) = payload_val
                                                    .as_ref()
                                                    .and_then(|v| {
                                                        v.get("state")
                                                            .or_else(|| v.get("status"))
                                                            .and_then(|s| s.as_str())
                                                    })
                                                {
                                                    if st == "closed" || st == "open" {
                                                        let patch_body =
                                                            json!({ "state": st }).to_string();
                                                        let _ = curl_github_request(
                                                            "PATCH",
                                                            &issue_url,
                                                            auth_token.as_deref(),
                                                            Some(&patch_body),
                                                        );
                                                    }
                                                }

                                                let new_rev = actual_rev.saturating_add(1);
                                                let out = WritebackOutcome::Applied {
                                                    receipt_id: format!("gh-comment-{cid}"),
                                                    new_revision: new_rev,
                                                };
                                                ledger.ops.insert(
                                                    op.operation_id.clone(),
                                                    (digest_vec, out.clone()),
                                                );
                                                save_ledger(&ledger_path, &ledger);
                                                out
                                            }
                                            Ok((409 | 412, c_body)) => {
                                                let rev = serde_json::from_str::<Value>(&c_body)
                                                    .ok()
                                                    .and_then(|v| {
                                                        v.get("actual_revision")
                                                            .and_then(|r| r.as_u64())
                                                    })
                                                    .unwrap_or(actual_rev);
                                                WritebackOutcome::Conflict {
                                                    actual_revision: rev,
                                                }
                                            }
                                            _ => WritebackOutcome::Unknown,
                                        }
                                    }
                                }
                                _ => WritebackOutcome::Unknown,
                            }
                        }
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
                let found = ledger.ops.get(op_id).map(|(_, o)| o.clone());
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
