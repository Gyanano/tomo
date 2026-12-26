use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;

use ade_kernel::JsonRpcTicketClient;
use ade_proto::{LogicalOperation, WritebackOutcome};
use serde_json::{json, Value};
use tempfile::TempDir;

struct MockGitHubState {
    seen_auth_headers: Vec<String>,
    issue_revision: u64,
    comments: Vec<Value>,
}

fn spawn_mock_github_server(expected_token: String) -> (u16, Arc<Mutex<MockGitHubState>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock github");
    let port = listener.local_addr().unwrap().port();
    let state = Arc::new(Mutex::new(MockGitHubState {
        seen_auth_headers: Vec::new(),
        issue_revision: 1,
        comments: Vec::new(),
    }));
    let st_bg = Arc::clone(&state);

    thread::spawn(move || {
        for stream_res in listener.incoming() {
            let Ok(mut stream) = stream_res else { break };
            let mut reader = BufReader::new(stream.try_clone().unwrap());

            let mut request_line = String::new();
            if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                continue;
            }
            let parts: Vec<&str> = request_line.split_whitespace().collect();
            if parts.len() < 2 {
                continue;
            }
            let method = parts[0].to_string();
            let path = parts[1].to_string();

            let mut content_len: usize = 0;
            let mut auth_header = String::new();
            loop {
                let mut hline = String::new();
                if reader.read_line(&mut hline).unwrap_or(0) == 0 {
                    break;
                }
                let trimmed = hline.trim();
                if trimmed.is_empty() {
                    break;
                }
                if let Some((k, v)) = trimmed.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") {
                        content_len = v.trim().parse().unwrap_or(0);
                    } else if k.eq_ignore_ascii_case("authorization") {
                        auth_header = v.trim().to_string();
                    }
                }
            }

            let mut body_buf = vec![0u8; content_len];
            if content_len > 0 {
                let _ = reader.read_exact(&mut body_buf);
            }
            let body_str = String::from_utf8_lossy(&body_buf).to_string();

            let mut st = st_bg.lock().unwrap();
            st.seen_auth_headers.push(auth_header.clone());

            let expected_auth = format!("Bearer {expected_token}");
            let (status_line, resp_json) = if auth_header != expected_auth {
                (
                    "HTTP/1.1 401 Unauthorized",
                    json!({ "message": "bad credentials" }).to_string(),
                )
            } else if method == "GET" && path == "/repos/acme/tomo/issues?state=open" {
                (
                    "HTTP/1.1 200 OK",
                    json!([
                        {
                            "number": 42,
                            "title": "Add parallel merge queue",
                            "body": "Implement CAS reverify loop",
                            "state": "open",
                            "comments": st.comments.len(),
                            "remote_revision": st.issue_revision
                        }
                    ])
                    .to_string(),
                )
            } else if method == "GET" && path == "/repos/acme/tomo/issues/42" {
                (
                    "HTTP/1.1 200 OK",
                    json!({
                        "number": 42,
                        "title": "Add parallel merge queue",
                        "state": "open",
                        "comments": st.comments.len(),
                        "remote_revision": st.issue_revision
                    })
                    .to_string(),
                )
            } else if method == "GET" && path.starts_with("/repos/acme/tomo/issues/42/comments") {
                (
                    "HTTP/1.1 200 OK",
                    serde_json::to_string(&st.comments).unwrap(),
                )
            } else if method == "POST" && path == "/repos/acme/tomo/issues/42/comments" {
                let parsed: Value = serde_json::from_str(&body_str).unwrap_or_default();
                let cid = 1000 + st.comments.len() as u64 + 1;
                let comment_obj = json!({
                    "id": cid,
                    "body": parsed.get("body").and_then(|v| v.as_str()).unwrap_or("")
                });
                st.comments.push(comment_obj.clone());
                st.issue_revision += 1;
                ("HTTP/1.1 201 Created", comment_obj.to_string())
            } else if method == "GET" && path == "/repos/acme/other/issues/42" {
                (
                    "HTTP/1.1 200 OK",
                    json!({
                        "number": 42,
                        "title": "Other repo issue",
                        "state": "open",
                        "comments": 0,
                        "remote_revision": 1
                    })
                    .to_string(),
                )
            } else if method == "GET" && path.starts_with("/repos/acme/other/issues/42/comments") {
                ("HTTP/1.1 200 OK", "[]".to_string())
            } else if method == "POST" && path == "/repos/acme/other/issues/42/comments" {
                let parsed: Value = serde_json::from_str(&body_str).unwrap_or_default();
                let comment_obj = json!({
                    "id": 9001,
                    "body": parsed.get("body").and_then(|v| v.as_str()).unwrap_or("")
                });
                ("HTTP/1.1 201 Created", comment_obj.to_string())
            } else if method == "PATCH" && path == "/repos/acme/tomo/issues/42" {
                // Simulate PATCH failure to test partial-effect Unknown handling (F-09)
                (
                    "HTTP/1.1 500 Internal Server Error",
                    json!({ "message": "state patch failed" }).to_string(),
                )
            } else {
                (
                    "HTTP/1.1 404 Not Found",
                    json!({ "message": "not found" }).to_string(),
                )
            };

            let resp = format!(
                "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                resp_json.len(),
                resp_json
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });

    (port, state)
}

#[test]
fn github_connector_enforces_stdin_only_auth_and_idempotent_writeback() {
    let secret = "ghp_super_secret_stdin_only_token_999".to_string();
    let (port, mock_state) = spawn_mock_github_server(secret.clone());

    let tmp = TempDir::new().unwrap();
    let ledger_path = tmp.path().join("gh-ledger.json");
    let connector_bin = env!("CARGO_BIN_EXE_ade-github-connector");

    let mut client = JsonRpcTicketClient::spawn_and_initialize_with_params(
        Path::new(connector_bin),
        &["--ledger", ledger_path.to_str().unwrap()],
        json!({
            "protocol_version": "2.0",
            "auth_token": secret,
            "repo": "acme/tomo",
            "api_base_url": format!("http://127.0.0.1:{port}"),
        }),
    )
    .expect("spawn ade-github-connector");

    // 1. Capabilities check
    let caps = client.capabilities();
    assert_eq!(caps.provider, "github");
    assert_eq!(caps.protocol_version, "2.0");
    assert!(caps.supports_idempotency_key);
    assert!(caps.supports_query_result);
    assert!(caps.supports_conditional_update);

    // 2. Zero secret leakage into connector process environment
    let env_check = client.call("check_env_has_secret", json!({})).unwrap();
    assert_eq!(env_check.get("leaked").and_then(|v| v.as_bool()), Some(false));

    // 3. list_tickets fetches issues using stdin-supplied Authorization header
    let tickets = client.list_tickets().unwrap();
    assert_eq!(tickets.len(), 1);
    assert_eq!(tickets[0].provider, "github");
    assert_eq!(tickets[0].external_id, "42");
    assert_eq!(tickets[0].remote_revision, 1);

    // 4. First writeback applies comment containing <!-- tomo-op:<op_id>:<digest16> -->
    let payload = r#"{"comment":"Merged PR after sandbox verification"}"#.to_string();
    let digest = LogicalOperation::compute_payload_digest("comment", &payload);
    let digest16 = &hex::encode(digest)[..16];
    let op = LogicalOperation {
        provider: "github".into(),
        account_scope: "acme".into(),
        external_id: "42".into(),
        operation_id: "op-gh-42-1".into(),
        operation_kind: "comment".into(),
        payload_json: payload,
        payload_digest: digest,
        expected_remote_revision: 1,
    };

    let out1 = client.writeback(&op).unwrap();
    assert!(
        matches!(out1, WritebackOutcome::Applied { new_revision: 2, .. }),
        "expected Applied r2, got {out1:?}"
    );

    {
        let st = mock_state.lock().unwrap();
        assert_eq!(st.comments.len(), 1);
        let body = st.comments[0]["body"].as_str().unwrap();
        let expected_marker = format!("<!-- tomo-op:op-gh-42-1:{digest16} -->");
        assert!(
            body.contains(&expected_marker),
            "comment body missing idempotency marker {expected_marker}: {body}"
        );
        assert!(st
            .seen_auth_headers
            .iter()
            .all(|h| h == "Bearer ghp_super_secret_stdin_only_token_999"));
    }

    // 5. Idempotent retry returns AlreadyApplied without creating a duplicate comment
    let out2 = client.writeback(&op).unwrap();
    assert!(
        matches!(out2, WritebackOutcome::AlreadyApplied { revision: 2, .. }),
        "expected AlreadyApplied r2, got {out2:?}"
    );
    assert_eq!(mock_state.lock().unwrap().comments.len(), 1);

    // 6. Same operation_id with modified payload digest -> DigestMismatchRejected
    let tampered_payload = r#"{"comment":"Tampered payload"}"#.to_string();
    let tampered_op = LogicalOperation {
        payload_digest: LogicalOperation::compute_payload_digest("comment", &tampered_payload),
        payload_json: tampered_payload,
        ..op.clone()
    };
    let out3 = client.writeback(&tampered_op).unwrap();
    assert_eq!(out3, WritebackOutcome::DigestMismatchRejected);

    // 7. query_operation returns persisted outcome
    let queried = client.query_operation("op-gh-42-1").unwrap();
    assert!(matches!(
        queried,
        Some(WritebackOutcome::Applied { new_revision: 2, .. })
    ));

    // 8. Conditional revision mismatch on new operation_id -> Conflict
    let stale_payload = r#"{"comment":"Stale update"}"#.to_string();
    let stale_op = LogicalOperation {
        provider: "github".into(),
        account_scope: "acme".into(),
        external_id: "42".into(),
        operation_id: "op-gh-42-stale".into(),
        operation_kind: "comment".into(),
        payload_digest: LogicalOperation::compute_payload_digest("comment", &stale_payload),
        payload_json: stale_payload,
        expected_remote_revision: 1, // remote is now 2!
    };
    let out4 = client.writeback(&stale_op).unwrap();
    assert_eq!(out4, WritebackOutcome::Conflict { actual_revision: 2 });

    // 9. Composite writeback where comment POST succeeds but state PATCH fails MUST return Unknown (NEVER Applied — F-09)
    let composite_payload = r#"{"comment":"Closing issue","state":"closed"}"#.to_string();
    let composite_op = LogicalOperation {
        provider: "github".into(),
        account_scope: "acme".into(),
        external_id: "42".into(),
        operation_id: "op-gh-42-close".into(),
        operation_kind: "close".into(),
        payload_digest: LogicalOperation::compute_payload_digest("close", &composite_payload),
        payload_json: composite_payload,
        expected_remote_revision: 2,
    };
    let out5 = client.writeback(&composite_op).unwrap();
    assert_eq!(
        out5,
        WritebackOutcome::Unknown,
        "partial composite writeback (PATCH failure) MUST return Unknown"
    );

    // 10. Non-HTTPS non-loopback api_base_url MUST be rejected during initialize (F-10)
    let bad_init = JsonRpcTicketClient::spawn_and_initialize_with_params(
        Path::new(connector_bin),
        &["--ledger", ledger_path.to_str().unwrap()],
        json!({
            "protocol_version": "2.0",
            "auth_token": secret,
            "repo": "acme/tomo",
            "api_base_url": "http://evil.example.com",
        }),
    );
    assert!(bad_init.is_err(), "cleartext non-loopback api_base_url MUST be rejected");

    // 11. F-22: A second repo (`acme/other`) sharing the EXACT same ledger file & `operation_id`
    // MUST NOT collide with `acme/tomo`'s persisted entry!
    let mut other_client = JsonRpcTicketClient::spawn_and_initialize_with_params(
        Path::new(connector_bin),
        &["--ledger", ledger_path.to_str().unwrap()],
        json!({
            "protocol_version": "2.0",
            "auth_token": secret,
            "repo": "acme/other",
            "api_base_url": format!("http://127.0.0.1:{port}"),
        }),
    )
    .expect("spawn second repo connector");
    let other_payload = r#"{"comment":"Different payload on acme/other"}"#.to_string();
    let other_op = LogicalOperation {
        provider: "github".into(),
        account_scope: "acme".into(),
        external_id: "42".into(),
        operation_id: "op-gh-42-1".into(), // Same operation_id as acme/tomo!
        operation_kind: "comment".into(),
        payload_digest: LogicalOperation::compute_payload_digest("comment", &other_payload),
        payload_json: other_payload,
        expected_remote_revision: 1,
    };
    let other_out = other_client.writeback(&other_op).unwrap();
    assert!(
        matches!(other_out, WritebackOutcome::Applied { new_revision: 2, .. }),
        "different repo sharing ledger & operation_id MUST NOT collide: got {other_out:?}"
    );
}
