use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::api_driver::{build_http_client, redact_secret};

pub const MAX_MCP_TOOL_OUTPUT_BYTES: usize = 24 * 1024;
pub const MAX_MCP_TOOLS_PER_SERVER: usize = 64;
const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpTransport {
    #[default]
    Stdio,
    Http,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerSpec {
    pub id: String,
    pub name: String,
    pub transport: McpTransport,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpToolInfo {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub input_schema: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpProbeResult {
    pub ok: bool,
    pub latency_ms: u64,
    #[serde(default)]
    pub tools: Vec<McpToolInfo>,
    pub message: String,
}

/// Returns true if an environment variable key looks like it stores a credential/secret.
pub fn is_secret_env_key(key: &str) -> bool {
    let upper = key.trim().to_ascii_uppercase();
    ["KEY", "TOKEN", "SECRET", "PASS", "AUTH", "CREDENTIAL"]
        .iter()
        .any(|needle| upper.contains(needle))
}

fn redact_env_values(text: &str, env: &BTreeMap<String, String>) -> String {
    let mut out = text.to_string();
    for (k, v) in env {
        if is_secret_env_key(k) && v.trim().len() >= 4 {
            out = redact_secret(&out, v);
        }
    }
    out
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = s[..end].to_string();
    out.push_str("\n...[truncated]");
    out
}

/// Headers of an HTTP server. They are kept as variables called `HEADER_<name>`.
fn headers(env: &BTreeMap<String, String>) -> impl Iterator<Item = (&str, &String)> {
    env.iter().filter_map(|(k, v)| Some((k.strip_prefix("HEADER_")?.trim(), v))).filter(|(k, _)| !k.is_empty())
}

pub fn validate_mcp_server_spec(spec: &McpServerSpec) -> Result<(), String> {
    let id = spec.id.trim();
    if id.is_empty()
        || id.len() > 48
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("MCP server id must be 1..=48 ASCII alphanumeric, '-', or '_' chars".into());
    }
    match spec.transport {
        McpTransport::Stdio => {
            let cmd = spec.command.trim();
            if cmd.is_empty() {
                return Err(format!("MCP server '{id}' is missing a stdio command"));
            }
            if cmd.contains('\0') || cmd.contains('\n') || cmd.contains('\r') {
                return Err(format!("MCP server '{id}' command contains invalid control characters"));
            }
            if spec.args.len() > 32 {
                return Err(format!("MCP server '{id}' exceeds max 32 arguments"));
            }
        }
        McpTransport::Http => {
            let url = spec.url.trim();
            let parsed = reqwest::Url::parse(url)
                .map_err(|e| format!("MCP server '{id}' has invalid URL: {e}"))?;
            let host = parsed.host_str().unwrap_or("");
            let is_loopback = matches!(host, "localhost" | "127.0.0.1" | "::1");
            if parsed.scheme() != "https" && !(parsed.scheme() == "http" && is_loopback) {
                return Err(format!(
                    "MCP server '{id}' HTTP URL must use https:// (or http:// for localhost)"
                ));
            }
        }
    }
    Ok(())
}

/// Id of the MCP server Tomo offers to a lead.
pub const TEAM_SERVER_ID: &str = "tomo-worker-bridge";
/// A question to a teammate or an approval by the user can take hours. Claude Code would give up
/// after 60 seconds.
const TEAM_CALL_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1000;

/// Builds the standard `{"mcpServers": {...}}` JSON structure consumed by Claude Code CLI.
pub fn build_mcp_config_json(servers: &[McpServerSpec]) -> Value {
    let mut map = serde_json::Map::new();
    for s in servers {
        if validate_mcp_server_spec(s).is_err() {
            continue;
        }
        let entry = match s.transport {
            McpTransport::Stdio => {
                let mut obj = serde_json::Map::new();
                // An engine on Windows starts no batch files such as `npx`.
                let path = cfg!(windows).then(crate::sandbox::effective_tool_path);
                let (command, first) = ade_proto::os::launch(s.command.trim(), path.as_deref());
                obj.insert("command".into(), Value::String(command));
                obj.insert(
                    "args".into(),
                    Value::Array(first.iter().chain(&s.args).map(|a| Value::String(a.clone())).collect()),
                );
                if !s.env.is_empty() {
                    let mut env_obj = serde_json::Map::new();
                    for (k, v) in &s.env {
                        if !k.trim().is_empty() {
                            env_obj.insert(k.trim().to_string(), Value::String(v.clone()));
                        }
                    }
                    obj.insert("env".into(), Value::Object(env_obj));
                }
                Value::Object(obj)
            }
            McpTransport::Http => {
                let mut obj = serde_json::Map::new();
                obj.insert("type".into(), Value::String("http".into()));
                obj.insert("url".into(), Value::String(s.url.trim().to_string()));
                let headers: serde_json::Map<String, Value> =
                    headers(&s.env).map(|(k, v)| (k.to_string(), Value::String(v.clone()))).collect();
                if !headers.is_empty() {
                    obj.insert("headers".into(), Value::Object(headers));
                }
                if s.id == TEAM_SERVER_ID {
                    obj.insert("timeout".into(), TEAM_CALL_TIMEOUT_MS.into());
                }
                Value::Object(obj)
            }
        };
        map.insert(s.id.trim().to_string(), entry);
    }
    json!({ "mcpServers": map })
}

/// The servers of such a config as options of Codex, and the variables that its process needs.
/// Other programs can see the options of a process, so secrets go into the variables.
pub(crate) fn codex_mcp_options(config: &Value) -> (Vec<String>, BTreeMap<String, String>) {
    let (mut options, mut vars) = (Vec::new(), BTreeMap::new());
    for (id, server) in config["mcpServers"].as_object().into_iter().flatten() {
        let mut set = |key: &str, value: String| options.extend(["-c".to_string(), format!("mcp_servers.{id}.{key}={value}")]);
        // Codex takes TOML. A JSON string is a TOML string too.
        let table = |all: &[(&String, String)]| {
            let all: Vec<String> = all.iter().map(|(k, v)| format!("{}={}", Value::from(k.as_str()), Value::from(v.as_str()))).collect();
            format!("{{{}}}", all.join(","))
        };
        let pairs = |key: &str| server[key].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k, v.as_str()?.to_string()))).collect::<Vec<_>>();
        if server["url"].is_string() {
            set("url", server["url"].to_string());
            let mut named = Vec::new();
            for (name, value) in pairs("headers") {
                let var = format!("TOMO_MCP_{}", vars.len());
                vars.insert(var.clone(), value);
                named.push((name, var));
            }
            if !named.is_empty() {
                set("env_http_headers", table(&named));
            }
            continue;
        }
        set("command", server["command"].to_string());
        set("args", server["args"].to_string());
        // Codex reads some secrets itself, so those must not become its own.
        let (secret, plain): (Vec<_>, Vec<_>) = pairs("env")
            .into_iter()
            .partition(|(k, _)| is_secret_env_key(k) && !k.starts_with("OPENAI_") && !k.starts_with("CODEX_") && !vars.contains_key(*k));
        if !plain.is_empty() {
            set("env", table(&plain));
        }
        if !secret.is_empty() {
            set("env_vars", Value::from(secret.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>()).to_string());
            vars.extend(secret.into_iter().map(|(k, v)| (k.clone(), v)));
        }
    }
    (options, vars)
}

/// Whether an HTTP server lets nobody in without signing in.
pub async fn asks_to_sign_in(
    spec: &McpServerSpec,
    timeout: Duration,
    auto_system_proxy: bool,
    proxy_overrides: &BTreeMap<String, String>,
) -> bool {
    if spec.transport != McpTransport::Http {
        return false;
    }
    let found = probe_mcp_server(spec, timeout, auto_system_proxy, proxy_overrides).await;
    ["MCP HTTP 401", "MCP HTTP 403"].iter().any(|m| found.message.starts_with(m))
}

/// Writes `{"mcpServers": {...}}` with `0600` permissions on Unix, refusing symlink targets.
pub fn write_mcp_config_json(path: &Path, servers: &[McpServerSpec]) -> Result<(), String> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(format!("refusing to overwrite symlink {}", path.display()));
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create mcp config dir: {e}"))?;
    }
    let payload = serde_json::to_vec_pretty(&build_mcp_config_json(servers))
        .map_err(|e| format!("failed to serialize mcp config: {e}"))?;

    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .custom_flags(nix::fcntl::OFlag::O_NOFOLLOW.bits())
            .open(path)
            .map_err(|e| format!("failed to open mcp config {}: {e}", path.display()))?
    };

    #[cfg(not(unix))]
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(path)
        .map_err(|e| format!("failed to open mcp config {}: {e}", path.display()))?;

    file.write_all(&payload)
        .map_err(|e| format!("failed to write mcp config {}: {e}", path.display()))?;
    file.flush()
        .map_err(|e| format!("failed to flush mcp config {}: {e}", path.display()))?;
    Ok(())
}

fn parse_tools_list_result(result: &Value) -> Vec<McpToolInfo> {
    let Some(arr) = result.get("tools").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut tools = Vec::new();
    for item in arr.iter().take(MAX_MCP_TOOLS_PER_SERVER) {
        let Some(name) = item.get("name").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let description = item
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let input_schema = item
            .get("inputSchema")
            .cloned()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
        tools.push(McpToolInfo {
            name: name.to_string(),
            description,
            input_schema,
        });
    }
    tools
}

fn extract_tool_call_text(result: &Value) -> String {
    if let Some(arr) = result.get("content").and_then(|v| v.as_array()) {
        let mut parts = Vec::new();
        for item in arr {
            if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                parts.push(t.to_string());
            } else {
                parts.push(item.to_string());
            }
        }
        if !parts.is_empty() {
            return truncate_utf8_bytes(&parts.join("\n"), MAX_MCP_TOOL_OUTPUT_BYTES);
        }
    }
    truncate_utf8_bytes(&result.to_string(), MAX_MCP_TOOL_OUTPUT_BYTES)
}

fn parse_json_or_sse_response(body: &str, expected_id: u64) -> Result<Value, String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err("empty MCP HTTP response".into());
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if let Some(err) = val.get("error") {
            return Err(format!("MCP error: {err}"));
        }
        return Ok(val.get("result").cloned().unwrap_or(val));
    }
    // Parse SSE `data:` lines.
    for line in trimmed.lines() {
        let Some(data) = line.trim().strip_prefix("data:") else {
            continue;
        };
        let payload = data.trim();
        if payload.is_empty() || payload == "[DONE]" {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(payload) {
            let id_matches = val
                .get("id")
                .and_then(|v| v.as_u64())
                .map(|id| id == expected_id)
                .unwrap_or(true);
            if !id_matches {
                continue;
            }
            if let Some(err) = val.get("error") {
                return Err(format!("MCP error: {err}"));
            }
            if let Some(res) = val.get("result") {
                return Ok(res.clone());
            }
        }
    }
    Err("could not parse MCP HTTP JSON-RPC response".into())
}

async fn stdio_exchange(
    spec: &McpServerSpec,
    requests: Vec<(u64, Value)>,
    timeout: Duration,
) -> Result<BTreeMap<u64, Value>, String> {
    let path = crate::sandbox::effective_tool_path();
    let (program, first) = ade_proto::os::launch(spec.command.trim(), Some(&path));
    let mut cmd = Command::from(ade_proto::os::command(program));
    cmd.args(first)
        .args(&spec.args)
        .env("PATH", path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    for (k, v) in &spec.env {
        if !k.trim().is_empty() {
            cmd.env(k.trim(), v);
        }
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn MCP stdio command '{}': {e}", spec.command.trim()))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "MCP stdio stdin unavailable".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "MCP stdio stdout unavailable".to_string())?;
    let mut reader = BufReader::new(stdout).lines();

    let mut responses = BTreeMap::new();
    let deadline = tokio::time::Instant::now() + timeout;

    for (req_id, payload) in requests {
        let mut line = serde_json::to_string(&payload)
            .map_err(|e| format!("failed to encode MCP request: {e}"))?;
        line.push('\n');
        tokio::time::timeout_at(deadline, stdin.write_all(line.as_bytes()))
            .await
            .map_err(|_| "MCP stdio write timed out".to_string())?
            .map_err(|e| format!("MCP stdio write failed: {e}"))?;
        tokio::time::timeout_at(deadline, stdin.flush())
            .await
            .map_err(|_| "MCP stdio flush timed out".to_string())?
            .map_err(|e| format!("MCP stdio flush failed: {e}"))?;

        if req_id == 0 {
            continue;
        }
        // Read lines until matching JSON-RPC response arrives.
        loop {
            let next_line = tokio::time::timeout_at(deadline, reader.next_line())
                .await
                .map_err(|_| format!("MCP stdio response timed out waiting for id={req_id}"))?
                .map_err(|e| format!("MCP stdio read failed: {e}"))?;
            let Some(raw) = next_line else {
                return Err("MCP stdio server closed stdout unexpectedly".into());
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if val.get("id").and_then(|v| v.as_u64()) != Some(req_id) {
                continue;
            }
            if let Some(err) = val.get("error") {
                return Err(format!("MCP error: {err}"));
            }
            responses.insert(req_id, val.get("result").cloned().unwrap_or(Value::Null));
            break;
        }
    }

    let _ = child.kill().await;
    Ok(responses)
}

async fn http_jsonrpc(
    spec: &McpServerSpec,
    payload: &Value,
    expected_id: u64,
    session_id: Option<&str>,
    timeout: Duration,
    auto_system_proxy: bool,
    proxy_overrides: &BTreeMap<String, String>,
) -> Result<(Value, Option<String>), String> {
    // A proxy of the user has no way to this computer.
    let here = ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"].iter().any(|h| spec.url.trim().starts_with(h));
    let client = match here {
        true => build_http_client(timeout, false, &BTreeMap::new())?,
        false => build_http_client(timeout, auto_system_proxy, proxy_overrides)?,
    };
    let mut req = client
        .post(spec.url.trim())
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .json(payload);
    if let Some(sid) = session_id {
        if !sid.is_empty() {
            req = req.header("mcp-session-id", sid);
        }
    }
    for (k, v) in headers(&spec.env) {
        req = req.header(k, v);
    }
    let mut resp = req
        .send()
        .await
        .map_err(|e| format!("MCP HTTP request failed: {e}"))?;
    let next_sid = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let status = resp.status();
    let streams = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t.starts_with("text/event-stream"));
    let mut raw = Vec::new();
    while let Some(part) = resp.chunk().await.map_err(|e| format!("MCP HTTP read failed: {e}"))? {
        raw.extend_from_slice(&part);
        // Some servers keep the stream open after the answer.
        if streams && raw.ends_with(b"\n") {
            let answer = parse_json_or_sse_response(&String::from_utf8_lossy(&raw), expected_id);
            if let Ok(answer) = answer {
                return Ok((answer, next_sid));
            }
        }
    }
    let body = String::from_utf8_lossy(&raw);
    if !status.is_success() {
        return Err(format!(
            "MCP HTTP {status}: {}",
            truncate_utf8_bytes(&body, 2_000)
        ));
    }
    let parsed = parse_json_or_sse_response(&body, expected_id)?;
    Ok((parsed, next_sid))
}

fn initialize_payload() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "tomo", "version": env!("CARGO_PKG_VERSION") }
        }
    })
}

fn initialized_notification() -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    })
}

fn tools_list_payload() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {}
    })
}

/// Probes an MCP server (stdio or HTTP) and returns its discovered tool list.
pub async fn probe_mcp_server(
    spec: &McpServerSpec,
    timeout: Duration,
    auto_system_proxy: bool,
    proxy_overrides: &BTreeMap<String, String>,
) -> McpProbeResult {
    let start = Instant::now();
    if let Err(e) = validate_mcp_server_spec(spec) {
        return McpProbeResult {
            ok: false,
            latency_ms: start.elapsed().as_millis() as u64,
            tools: Vec::new(),
            message: redact_env_values(&e, &spec.env),
        };
    }

    let result = match spec.transport {
        McpTransport::Stdio => stdio_exchange(
            spec,
            vec![
                (1, initialize_payload()),
                (0, initialized_notification()),
                (2, tools_list_payload()),
            ],
            timeout,
        )
        .await
        .map(|mut map| map.remove(&2).unwrap_or(Value::Null)),
        McpTransport::Http => async {
            let (_, sid) = http_jsonrpc(
                spec,
                &initialize_payload(),
                1,
                None,
                timeout,
                auto_system_proxy,
                proxy_overrides,
            )
            .await?;
            let _ = http_jsonrpc(
                spec,
                &initialized_notification(),
                0,
                sid.as_deref(),
                timeout,
                auto_system_proxy,
                proxy_overrides,
            )
            .await;
            let (tools_res, _) = http_jsonrpc(
                spec,
                &tools_list_payload(),
                2,
                sid.as_deref(),
                timeout,
                auto_system_proxy,
                proxy_overrides,
            )
            .await?;
            Ok::<Value, String>(tools_res)
        }
        .await,
    };

    let latency_ms = start.elapsed().as_millis() as u64;
    match result {
        Ok(val) => {
            let tools = parse_tools_list_result(&val);
            McpProbeResult {
                ok: true,
                latency_ms,
                message: format!("Connected ({} tools)", tools.len()),
                tools,
            }
        }
        Err(e) => McpProbeResult {
            ok: false,
            latency_ms,
            tools: Vec::new(),
            message: redact_env_values(&e, &spec.env),
        },
    }
}

/// Calls a single tool on an MCP server and returns a bounded text representation.
pub async fn call_mcp_tool(
    spec: &McpServerSpec,
    tool_name: &str,
    arguments: Value,
    timeout: Duration,
    auto_system_proxy: bool,
    proxy_overrides: &BTreeMap<String, String>,
) -> Result<String, String> {
    validate_mcp_server_spec(spec)?;
    let call_payload = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": arguments
        }
    });
    let res = match spec.transport {
        McpTransport::Stdio => {
            let mut map = stdio_exchange(
                spec,
                vec![
                    (1, initialize_payload()),
                    (0, initialized_notification()),
                    (3, call_payload),
                ],
                timeout,
            )
            .await
            .map_err(|e| redact_env_values(&e, &spec.env))?;
            map.remove(&3).unwrap_or(Value::Null)
        }
        McpTransport::Http => {
            let (_, sid) = http_jsonrpc(
                spec,
                &initialize_payload(),
                1,
                None,
                timeout,
                auto_system_proxy,
                proxy_overrides,
            )
            .await
            .map_err(|e| redact_env_values(&e, &spec.env))?;
            let _ = http_jsonrpc(
                spec,
                &initialized_notification(),
                0,
                sid.as_deref(),
                timeout,
                auto_system_proxy,
                proxy_overrides,
            )
            .await;
            let (out, _) = http_jsonrpc(
                spec,
                &call_payload,
                3,
                sid.as_deref(),
                timeout,
                auto_system_proxy,
                proxy_overrides,
            )
            .await
            .map_err(|e| redact_env_values(&e, &spec.env))?;
            out
        }
    };
    Ok(redact_env_values(&extract_tool_call_text(&res), &spec.env))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_config_json_serializes_stdio_and_http_and_skips_invalid() {
        let mut env = BTreeMap::new();
        env.insert("API_TOKEN".into(), "secret-123".into());
        let servers = vec![
            McpServerSpec {
                id: "fs".into(),
                name: "Filesystem".into(),
                transport: McpTransport::Stdio,
                command: "npx".into(),
                args: vec!["-y".into(), "@modelcontextprotocol/server-filesystem".into()],
                url: String::new(),
                env,
            },
            McpServerSpec {
                id: "remote".into(),
                name: "Remote".into(),
                transport: McpTransport::Http,
                command: String::new(),
                args: vec![],
                url: "https://example.com/mcp".into(),
                env: BTreeMap::new(),
            },
            McpServerSpec {
                id: TEAM_SERVER_ID.into(),
                name: "Team".into(),
                transport: McpTransport::Http,
                command: String::new(),
                args: vec![],
                url: "http://127.0.0.1:1/mcp".into(),
                env: BTreeMap::new(),
            },
            McpServerSpec {
                id: "bad id".into(),
                name: "Bad".into(),
                transport: McpTransport::Stdio,
                command: "echo".into(),
                args: vec![],
                url: String::new(),
                env: BTreeMap::new(),
            },
        ];
        let val = build_mcp_config_json(&servers);
        let obj = val.get("mcpServers").and_then(|v| v.as_object()).unwrap();
        assert!(obj.contains_key("fs"));
        assert!(obj.contains_key("remote"));
        assert!(!obj.contains_key("bad id"));
        if cfg!(windows) {
            // The program behind the batch file.
            let args = obj["fs"]["args"].as_array().unwrap();
            assert!(obj["fs"]["command"].as_str().unwrap().ends_with("node.exe"), "{}", obj["fs"]);
            assert!(args[0].as_str().unwrap().ends_with("npx-cli.js"), "{}", obj["fs"]);
        } else {
            assert_eq!(obj["fs"]["command"], "npx");
        }
        assert_eq!(obj["remote"]["url"], "https://example.com/mcp");
        assert!(obj["remote"].get("timeout").is_none());
        assert_eq!(obj[TEAM_SERVER_ID]["timeout"], TEAM_CALL_TIMEOUT_MS);
    }

    #[test]
    fn validate_mcp_rejects_bad_urls_and_empty_command() {
        let empty = McpServerSpec {
            id: "empty".into(),
            name: "Empty".into(),
            transport: McpTransport::Stdio,
            command: "".into(),
            args: vec![],
            url: "".into(),
            env: BTreeMap::new(),
        };
        assert!(validate_mcp_server_spec(&empty).is_err());

        let insecure = McpServerSpec {
            id: "insecure".into(),
            name: "Insecure".into(),
            transport: McpTransport::Http,
            command: "".into(),
            args: vec![],
            url: "http://evil.example.com/mcp".into(),
            env: BTreeMap::new(),
        };
        assert!(validate_mcp_server_spec(&insecure).is_err());

        let local = McpServerSpec {
            id: "local".into(),
            name: "Local".into(),
            transport: McpTransport::Http,
            command: "".into(),
            args: vec![],
            url: "http://127.0.0.1:8080/mcp".into(),
            env: BTreeMap::new(),
        };
        assert!(validate_mcp_server_spec(&local).is_ok());
    }

    #[test]
    fn secret_env_redaction_masks_sensitive_keys() {
        let mut env = BTreeMap::new();
        env.insert("LINEAR_API_KEY".into(), "lin_secret_abcdef".into());
        env.insert("DEBUG".into(), "true".into());
        assert!(is_secret_env_key("LINEAR_API_KEY"));
        assert!(!is_secret_env_key("DEBUG"));
        let out = redact_env_values("error with lin_secret_abcdef and true", &env);
        assert_eq!(out, "error with [REDACTED] and true");
    }

    #[test]
    fn codex_gets_servers_as_options_and_secrets_as_variables() {
        let env = |all: &[(&str, &str)]| all.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let spec = |id: &str, transport, env| McpServerSpec {
            id: id.into(),
            name: id.into(),
            transport,
            command: "node".into(),
            args: vec!["a \"b\".js".into()],
            url: "https://example.com/mcp".into(),
            env,
        };
        let servers = [
            spec("local", McpTransport::Stdio, env(&[("API_TOKEN", "s3cret"), ("OPENAI_API_KEY", "own"), ("MODE", "x")])),
            spec("web", McpTransport::Http, env(&[("HEADER_Authorization", "Bearer s3cret"), ("OTHER", "x")])),
        ];
        let config = build_mcp_config_json(&servers);
        assert_eq!(config["mcpServers"]["web"]["headers"], json!({ "Authorization": "Bearer s3cret" }));
        let (options, vars) = codex_mcp_options(&config);
        let options = options.join(" ");
        assert!(!options.contains("s3cret"), "{options}");
        for part in [
            r#"mcp_servers.local.args=["a \"b\".js"]"#,
            r#"mcp_servers.local.env={"MODE"="x","OPENAI_API_KEY"="own"}"#,
            r#"mcp_servers.local.env_vars=["API_TOKEN"]"#,
            r#"mcp_servers.web.url="https://example.com/mcp""#,
            r#"mcp_servers.web.env_http_headers={"Authorization"="TOMO_MCP_1"}"#,
        ] {
            assert!(options.contains(part), "{part} in {options}");
        }
        assert_eq!(vars["API_TOKEN"], "s3cret");
        assert_eq!(vars["TOMO_MCP_1"], "Bearer s3cret");
        assert!(!vars.contains_key("OPENAI_API_KEY"));
    }

    #[test]
    fn write_mcp_config_refuses_symlink_and_writes_file() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("mcp.json");
        let spec = McpServerSpec {
            id: "s1".into(),
            name: "S1".into(),
            transport: McpTransport::Stdio,
            command: "node".into(),
            args: vec!["server.js".into()],
            url: String::new(),
            env: BTreeMap::new(),
        };
        write_mcp_config_json(&target, std::slice::from_ref(&spec)).unwrap();
        assert!(target.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            let link = tmp.path().join("link.json");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert!(write_mcp_config_json(&link, &[spec]).is_err());
        }
    }
}
