use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use ade_proto::{
    ConnectorCapabilities, ExternalTicketSnapshot, JsonRpcRequest, JsonRpcResponse,
    LogicalOperation, TrustLevel, WritebackOutcome,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const MAX_RPC_LINE_BYTES: usize = 1024 * 1024;
const MAX_HTTP_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_COMMENT_PAGES: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct LogicalOpFingerprint {
    #[serde(default)]
    repo: String,
    provider: String,
    account_scope: String,
    external_id: String,
    operation_kind: String,
    payload_digest: Vec<u8>,
    expected_remote_revision: u64,
}

impl LogicalOpFingerprint {
    fn from_op(repo: &str, op: &LogicalOperation) -> Self {
        Self {
            repo: repo.to_string(),
            provider: op.provider.clone(),
            account_scope: op.account_scope.clone(),
            external_id: op.external_id.clone(),
            operation_kind: op.operation_kind.clone(),
            payload_digest: op.payload_digest.to_vec(),
            expected_remote_revision: op.expected_remote_revision,
        }
    }
}

fn ledger_key(repo: &str, operation_id: &str) -> String {
    format!("{repo}::{operation_id}")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LedgerEntry {
    fingerprint: LogicalOpFingerprint,
    outcome: WritebackOutcome,
}

#[derive(Default, Serialize, Deserialize)]
struct OpLedger {
    ops: BTreeMap<String, LedgerEntry>,
}

struct LedgerLockGuard {
    lock_path: PathBuf,
}

impl Drop for LedgerLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}

fn acquire_ledger_lock(ledger_path: &Path) -> Result<LedgerLockGuard, String> {
    if let Some(parent) = ledger_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create ledger dir failed: {e}"))?;
    }
    let lock_path = ledger_path.with_extension("json.lock");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match OpenOptions::new().write(true).create_new(true).open(&lock_path) {
            Ok(mut f) => {
                let _ = writeln!(f, "pid={}", std::process::id());
                return Ok(LedgerLockGuard { lock_path });
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if Instant::now() >= deadline {
                    return Err("timed out acquiring GitHub connector ledger lock".to_string());
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(format!("ledger lock failed: {e}")),
        }
    }
}

fn load_ledger_strict(path: &Path) -> Result<OpLedger, String> {
    if !path.exists() {
        return Ok(OpLedger::default());
    }
    let text = fs::read_to_string(path).map_err(|e| format!("failed to read ledger: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("corrupt ledger JSON: {e}"))
}

fn save_ledger_atomic(path: &Path, ledger: &OpLedger) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create ledger dir failed: {e}"))?;
    }
    let json_str =
        serde_json::to_string_pretty(ledger).map_err(|e| format!("serialize ledger failed: {e}"))?;
    let tmp_path = path.with_extension(format!("json.tmp.{}", std::process::id()));
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp_path)
        .map_err(|e| format!("open temp ledger failed: {e}"))?;
    f.write_all(json_str.as_bytes())
        .and_then(|_| f.sync_all())
        .map_err(|e| format!("write temp ledger failed: {e}"))?;
    drop(f);
    fs::rename(&tmp_path, path).map_err(|e| format!("atomic rename ledger failed: {e}"))
}

fn default_external_ledger_path() -> PathBuf {
    if let Ok(tomo_home) = std::env::var("TOMO_HOME") {
        if !tomo_home.is_empty() {
            return PathBuf::from(tomo_home)
                .join("state")
                .join("github-connector-ledger.json");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home)
                .join(".tomo")
                .join("state")
                .join("github-connector-ledger.json");
        }
    }
    std::env::temp_dir().join("tomo-github-connector-ledger.json")
}

/// Validates auth token strictly: rejects CR, LF, NUL, quote, and backslash characters
/// so `curl -K -` config lines cannot be injected or misinterpreted.
fn validate_auth_token(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("empty auth_token".to_string());
    }
    if raw
        .chars()
        .any(|c| matches!(c, '\r' | '\n' | '\0' | '"' | '\\'))
    {
        return Err("auth_token contains forbidden control/quote/escape characters".to_string());
    }
    Ok(raw.to_string())
}

fn escape_curl_config_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' | '\n' | '\0' => {}
            other => out.push(other),
        }
    }
    out
}

fn validate_api_base_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.starts_with("https://")
        || trimmed.starts_with("http://127.0.0.1:")
        || trimmed.starts_with("http://localhost:")
    {
        if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err("api_base_url contains forbidden whitespace or control chars".to_string());
        }
        return Ok(trimmed.to_string());
    }
    Err(
        "api_base_url must use https:// (or loopback http://127.0.0.1:<port> / http://localhost:<port> for testing)"
            .to_string(),
    )
}

fn validate_repo_slug(repo: &str) -> Result<String, String> {
    let mut parts = repo.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err("repo must be in `<owner>/<name>` format".to_string());
    };
    let valid_part = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if !valid_part(owner) || !valid_part(name) {
        return Err("repo contains invalid path characters".to_string());
    }
    Ok(repo.to_string())
}

fn validate_issue_id(external_id: &str) -> Result<(), String> {
    if external_id.is_empty() || !external_id.chars().all(|c| c.is_ascii_digit()) {
        return Err("GitHub external_id must be a numeric issue number".to_string());
    }
    Ok(())
}

fn read_capped_sync<R: Read>(mut reader: R, cap: usize) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    let mut limited = reader.by_ref().take((cap + 1) as u64);
    limited
        .read_to_end(&mut buf)
        .map_err(|e| format!("read failed: {e}"))?;
    if buf.len() > cap {
        return Err(format!("HTTP response exceeded {cap} byte limit"));
    }
    Ok(buf)
}

/// Invokes `curl` with `-K -` so BOTH the GitHub auth token AND request payload pass strictly
/// via stdin pipe (NEVER in argv or env vars) with hard connect/total timeouts and size bounds.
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

    cmd.args([
        "-sS",
        "--connect-timeout",
        "10",
        "--max-time",
        "30",
        "-w",
        "\n%{http_code}",
        "-K",
        "-",
        "-X",
        method,
        url,
    ]);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn curl: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        let mut cfg = String::new();
        cfg.push_str("header = \"Accept: application/vnd.github+json\"\n");
        cfg.push_str("header = \"User-Agent: tomo-github-connector/2.0\"\n");
        cfg.push_str("header = \"Content-Type: application/json\"\n");
        if let Some(tok) = auth_token {
            let escaped = escape_curl_config_value(tok);
            if !escaped.is_empty() {
                cfg.push_str(&format!("header = \"Authorization: Bearer {escaped}\"\n"));
            }
        }
        if let Some(body) = body_json {
            let escaped_body = escape_curl_config_value(body);
            cfg.push_str(&format!("data-raw = \"{escaped_body}\"\n"));
        }
        stdin
            .write_all(cfg.as_bytes())
            .map_err(|e| format!("failed to write curl config to stdin: {e}"))?;
    }

    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| "missing curl stdout".to_string())?;
    let stderr_pipe = child.stderr.take();
    let stderr_handle = stderr_pipe.map(|err| {
        thread::spawn(move || {
            read_capped_sync(err, 8 * 1024)
                .map(|b| String::from_utf8_lossy(&b).trim().to_string())
                .unwrap_or_default()
        })
    });

    let stdout_bytes = read_capped_sync(stdout_pipe, MAX_HTTP_RESPONSE_BYTES)?;
    let status = child
        .wait()
        .map_err(|e| format!("curl wait failed: {e}"))?;
    let stderr_text = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    if !status.success() {
        let short_err: String = stderr_text.chars().take(180).collect();
        return Err(format!("curl exited with {status}: {short_err}"));
    }

    let raw = String::from_utf8_lossy(&stdout_bytes).to_string();
    let (body, code_str) = match raw.rsplit_once('\n') {
        Some((b, c)) => (b.to_string(), c.trim()),
        None => (String::new(), raw.trim()),
    };
    let code = code_str
        .parse::<u16>()
        .map_err(|_| format!("invalid HTTP status from curl: {code_str:?}"))?;
    Ok((code, body))
}

fn extract_issue_revision(issue: &Value) -> Option<u64> {
    if let Some(rev) = issue.get("remote_revision").and_then(|v| v.as_u64()) {
        return Some(rev);
    }
    issue
        .get("comments")
        .and_then(|v| v.as_u64())
        .map(|c| c.saturating_add(1))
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

/// Paginated remote marker check: returns `Err` (which caller maps to `Unknown`) if ANY page
/// fails to fetch or parse, so network/API errors are NEVER misread as "marker absent".
fn query_remote_marker_paginated(
    api_base_url: &str,
    repo: &str,
    external_id: &str,
    auth_token: Option<&str>,
    operation_id: &str,
    digest16: &str,
) -> Result<Option<(bool, String)>, String> {
    for page in 1..=MAX_COMMENT_PAGES {
        let url = format!(
            "{api_base_url}/repos/{repo}/issues/{external_id}/comments?per_page=100&page={page}"
        );
        let (status, body) = curl_github_request("GET", &url, auth_token, None)?;
        if !(200..300).contains(&status) {
            return Err(format!("comments query HTTP {status}"));
        }
        let comments: Vec<Value> = serde_json::from_str(&body)
            .map_err(|e| format!("invalid comments JSON: {e}"))?;
        if let Some(found) = find_remote_marker_status(&comments, operation_id, digest16) {
            return Ok(Some(found));
        }
        if comments.len() < 100 {
            return Ok(None);
        }
    }
    Err("comments exceeded pagination scan limit; cannot prove absence of marker".to_string())
}

fn read_bounded_stdin_line<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    let mut buf = Vec::new();
    let mut limited = reader.take((MAX_RPC_LINE_BYTES + 1) as u64);
    let n = limited.read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > MAX_RPC_LINE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "JSON-RPC request line exceeded 1 MiB limit",
        ));
    }
    Ok(Some(String::from_utf8_lossy(&buf).to_string()))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let ledger_path = args
        .windows(2)
        .find(|w| w[0] == "--ledger" || w[0] == "--store")
        .map(|w| PathBuf::from(&w[1]))
        .unwrap_or_else(default_external_ledger_path);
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

    let mut auth_token: Option<String> = None;

    let stdin = io::stdin();
    let mut stdin_lock = stdin.lock();
    let mut stdout = io::stdout();

    loop {
        let line = match read_bounded_stdin_line(&mut stdin_lock) {
            Ok(Some(l)) => l,
            Ok(None) => break,
            Err(e) => {
                let err = JsonRpcResponse::err(0, -32600, format!("frame error: {e}"));
                let _ = writeln!(stdout, "{}", serde_json::to_string(&err).unwrap());
                let _ = stdout.flush();
                break;
            }
        };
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
                let init_res: Result<ConnectorCapabilities, String> = (|| {
                    if let Some(tok) = req.params.get("auth_token").and_then(|v| v.as_str()) {
                        auth_token = Some(validate_auth_token(tok)?);
                    }
                    if let Some(r) = req.params.get("repo").and_then(|v| v.as_str()) {
                        if !r.is_empty() {
                            repo = validate_repo_slug(r)?;
                        }
                    } else if !repo.is_empty() {
                        repo = validate_repo_slug(&repo)?;
                    }
                    if let Some(base) = req.params.get("api_base_url").and_then(|v| v.as_str()) {
                        if !base.is_empty() {
                            api_base_url = validate_api_base_url(base)?;
                        }
                    } else {
                        api_base_url = validate_api_base_url(&api_base_url)?;
                    }
                    Ok(ConnectorCapabilities {
                        protocol_version: "2.0".to_string(),
                        provider: "github".to_string(),
                        supports_idempotency_key: true,
                        supports_query_result: true,
                        supports_conditional_update: true,
                    })
                })();
                match init_res {
                    Ok(caps) => JsonRpcResponse::ok(req.id, serde_json::to_value(caps).unwrap()),
                    Err(e) => JsonRpcResponse::err(req.id, -32602, e),
                }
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
                                                remote_revision: extract_issue_revision(&it)
                                                    .unwrap_or(1),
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
                        Ok((status, _)) => JsonRpcResponse::err(
                            req.id,
                            -32001,
                            format!("GitHub API request failed with HTTP {status}"),
                        ),
                        Err(e) => JsonRpcResponse::err(req.id, -32002, e),
                    }
                }
            }
            "writeback" => match serde_json::from_value::<LogicalOperation>(req.params) {
                Ok(op) => {
                    if let Err(e) = validate_issue_id(&op.external_id) {
                        JsonRpcResponse::err(req.id, -32602, e)
                    } else if repo.is_empty() {
                        JsonRpcResponse::ok(
                            req.id,
                            serde_json::to_value(WritebackOutcome::Unknown).unwrap(),
                        )
                    } else {
                        match acquire_ledger_lock(&ledger_path) {
                            Err(_) => JsonRpcResponse::ok(
                                req.id,
                                serde_json::to_value(WritebackOutcome::Unknown).unwrap(),
                            ),
                            Ok(_guard) => {
                                let outcome = execute_writeback_locked(
                                    &ledger_path,
                                    &api_base_url,
                                    &repo,
                                    auth_token.as_deref(),
                                    &op,
                                );
                                JsonRpcResponse::ok(
                                    req.id,
                                    serde_json::to_value(outcome).unwrap(),
                                )
                            }
                        }
                    }
                }
                Err(e) => JsonRpcResponse::err(req.id, -32602, format!("invalid op: {e}")),
            },
            "query_operation" => {
                let op_id = req
                    .params
                    .get("operation_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let key = ledger_key(&repo, op_id);
                match load_ledger_strict(&ledger_path) {
                    Ok(ledger) => {
                        let found = ledger.ops.get(&key).map(|e| e.outcome.clone());
                        JsonRpcResponse::ok(req.id, serde_json::to_value(found).unwrap())
                    }
                    Err(e) => JsonRpcResponse::err(req.id, -32003, e),
                }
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

fn execute_writeback_locked(
    ledger_path: &Path,
    api_base_url: &str,
    repo: &str,
    auth_token: Option<&str>,
    op: &LogicalOperation,
) -> WritebackOutcome {
    let Ok(mut ledger) = load_ledger_strict(ledger_path) else {
        return WritebackOutcome::Unknown;
    };

    let fp = LogicalOpFingerprint::from_op(repo, op);
    let key = ledger_key(repo, &op.operation_id);
    if let Some(prev) = ledger.ops.get(&key) {
        if prev.fingerprint == fp {
            return match &prev.outcome {
                WritebackOutcome::Applied {
                    receipt_id,
                    new_revision,
                } => WritebackOutcome::AlreadyApplied {
                    receipt_id: receipt_id.clone(),
                    revision: *new_revision,
                },
                other => other.clone(),
            };
        }
        return WritebackOutcome::DigestMismatchRejected;
    }

    let digest_hex = hex::encode(op.payload_digest);
    let digest16 = &digest_hex[..16];
    let marker = format!("<!-- tomo-op:{}:{digest16} -->", op.operation_id);

    // 1. Fail-closed paginated remote marker reconciliation
    let remote_match = match query_remote_marker_paginated(
        api_base_url,
        repo,
        &op.external_id,
        auth_token,
        &op.operation_id,
        digest16,
    ) {
        Ok(m) => m,
        Err(_) => return WritebackOutcome::Unknown,
    };

    let payload_val = serde_json::from_str::<Value>(&op.payload_json).ok();
    let requested_state = payload_val
        .as_ref()
        .and_then(|v| {
            v.get("state")
                .or_else(|| v.get("status"))
                .and_then(|s| s.as_str())
        })
        .filter(|st| *st == "closed" || *st == "open")
        .map(str::to_string);

    if let Some((matches_digest, cid)) = remote_match {
        if !matches_digest {
            return WritebackOutcome::DigestMismatchRejected;
        }
        // If composite op also requested a state change, verify issue state matches before claiming AlreadyApplied.
        if let Some(ref want_state) = requested_state {
            let issue_url = format!("{api_base_url}/repos/{repo}/issues/{}", op.external_id);
            let state_ok = match curl_github_request("GET", &issue_url, auth_token, None) {
                Ok((status, body)) if (200..300).contains(&status) => {
                    serde_json::from_str::<Value>(&body)
                        .ok()
                        .and_then(|v| v.get("state").and_then(|s| s.as_str()).map(str::to_string))
                        .as_deref()
                        == Some(want_state.as_str())
                }
                _ => false,
            };
            if !state_ok {
                return WritebackOutcome::Unknown;
            }
        }
        let out = WritebackOutcome::AlreadyApplied {
            receipt_id: format!("gh-comment-{cid}"),
            revision: op.expected_remote_revision.saturating_add(1),
        };
        ledger.ops.insert(
            key,
            LedgerEntry {
                fingerprint: fp,
                outcome: out.clone(),
            },
        );
        if save_ledger_atomic(ledger_path, &ledger).is_err() {
            return WritebackOutcome::Unknown;
        }
        return out;
    }

    // 2. Conditional revision check on issue (fail-closed on HTTP/parse error)
    let issue_url = format!("{api_base_url}/repos/{repo}/issues/{}", op.external_id);
    let actual_rev = match curl_github_request("GET", &issue_url, auth_token, None) {
        Ok((status, body)) if (200..300).contains(&status) => {
            let Ok(v) = serde_json::from_str::<Value>(&body) else {
                return WritebackOutcome::Unknown;
            };
            let Some(rev) = extract_issue_revision(&v) else {
                return WritebackOutcome::Unknown;
            };
            rev
        }
        _ => return WritebackOutcome::Unknown,
    };

    if op.expected_remote_revision > 0 && actual_rev != op.expected_remote_revision {
        return WritebackOutcome::Conflict {
            actual_revision: actual_rev,
        };
    }

    // 3. Post comment with embedded idempotency marker
    let text = payload_val
        .as_ref()
        .and_then(|v| {
            v.get("comment")
                .or_else(|| v.get("body"))
                .and_then(|s| s.as_str())
        })
        .unwrap_or(&op.payload_json);
    let comment_body = json!({ "body": format!("{text}\n\n{marker}") }).to_string();
    let comments_url = format!(
        "{api_base_url}/repos/{repo}/issues/{}/comments",
        op.external_id
    );

    let cid = match curl_github_request("POST", &comments_url, auth_token, Some(&comment_body)) {
        Ok((c_status, c_body)) if (200..300).contains(&c_status) => {
            serde_json::from_str::<Value>(&c_body)
                .ok()
                .and_then(|v| v.get("id").map(|id| id.to_string().trim_matches('"').to_string()))
                .unwrap_or_else(|| op.operation_id.clone())
        }
        Ok((409 | 412, c_body)) => {
            let rev = serde_json::from_str::<Value>(&c_body)
                .ok()
                .and_then(|v| v.get("actual_revision").and_then(|r| r.as_u64()))
                .unwrap_or(actual_rev);
            return WritebackOutcome::Conflict {
                actual_revision: rev,
            };
        }
        _ => return WritebackOutcome::Unknown,
    };

    // 4. If composite state PATCH is requested, verify it succeeds; NEVER report Applied on partial failure!
    if let Some(ref st) = requested_state {
        let patch_body = json!({ "state": st }).to_string();
        match curl_github_request("PATCH", &issue_url, auth_token, Some(&patch_body)) {
            Ok((p_status, _)) if (200..300).contains(&p_status) => {}
            _ => {
                ledger.ops.insert(
                    key,
                    LedgerEntry {
                        fingerprint: fp,
                        outcome: WritebackOutcome::Unknown,
                    },
                );
                let _ = save_ledger_atomic(ledger_path, &ledger);
                return WritebackOutcome::Unknown;
            }
        }
    }

    let new_rev = actual_rev.saturating_add(1);
    let out = WritebackOutcome::Applied {
        receipt_id: format!("gh-comment-{cid}"),
        new_revision: new_rev,
    };
    ledger.ops.insert(
        key,
        LedgerEntry {
            fingerprint: fp,
            outcome: out.clone(),
        },
    );
    if save_ledger_atomic(ledger_path, &ledger).is_err() {
        return WritebackOutcome::Unknown;
    }
    out
}
