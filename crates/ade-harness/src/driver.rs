use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ade_proto::{
    ActorEvent, ActorEventEnvelope, AttemptEpoch, AttemptId, HarnessCapabilities,
    IsolationCapabilities, ProcessState, RequestId, SandboxTier, SessionRef, TurnId,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::sync::oneshot;

const MAX_LIVE_EVENT_QUEUE: usize = 1024;
const MAX_NDJSON_LINE_BYTES: usize = 256 * 1024;
pub const MAX_VERBATIM_ASSISTANT_BYTES: usize = 32 * 1024;

static NEXT_DRIVER_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

pub fn allocate_driver_instance_id() -> u64 {
    NEXT_DRIVER_INSTANCE_ID.fetch_add(1, Ordering::Relaxed)
}

use crate::sandbox::{select_sandbox_strict, CommandSpec, HarnessError, SandboxProvider};
use crate::supervisor::SupervisedProcess;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriverRole {
    Coder,
    ReviewerReadOnly,
}

#[derive(Clone, Debug)]
pub struct TurnStartSpec {
    pub attempt_id: AttemptId,
    pub epoch: AttemptEpoch,
    pub turn_id: TurnId,
    pub work_dir: PathBuf,
    pub prompt: String,
    pub role: DriverRole,
    pub resume: Option<SessionRef>,
    pub sandbox_tier: SandboxTier,
    pub kernel_port: Option<u16>,
    pub denied_read_paths: Vec<PathBuf>,
    pub extra_writable_paths: Vec<PathBuf>,
    pub binary_override: Option<String>,
    pub keep_user_mcp: Option<bool>,
    pub auto_system_proxy: Option<bool>,
    pub proxy_env_overrides: BTreeMap<String, String>,
    /// Optional path to a generated `{"mcpServers": ...}` JSON config file (CLI harnesses).
    pub mcp_config_path: Option<PathBuf>,
    /// Extra non-secret allowlisted environment variables (e.g. `TOMO_BOT_HOME`).
    pub extra_env: BTreeMap<String, String>,
    /// Optional per-Bot model override passed to the CLI harness (e.g. `--model` / `-m`).
    pub model: Option<String>,
    /// Optional reasoning effort (`low` | `medium` | `high`) passed where supported.
    pub reasoning_effort: Option<String>,
}

fn sanitize_model_arg(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.starts_with('-')
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn sanitize_reasoning_effort_arg(raw: Option<&str>) -> Option<&'static str> {
    match raw?.trim().to_ascii_lowercase().as_str() {
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SteerOutcome {
    Delivered { command_seq: u64 },
    QueuedForNextTurn { command_seq: u64 },
}

pub trait ActorHandler: Send {
    fn poll_domain_event(&mut self) -> Option<ActorEventEnvelope>;
    fn send_steer(&mut self, command_seq: u64, instruction: &str) -> Result<SteerOutcome, HarnessError>;
    fn cancel_turn(&mut self) -> Result<(), HarnessError>;
    fn session_ref(&self) -> Option<SessionRef>;
    /// Returns true ONLY when the underlying physical OS process has been confirmed stopped.
    fn is_process_stopped(&self) -> bool {
        true
    }
    /// Returns the globally unique physical driver instance ID assigned to this turn handler.
    fn driver_instance_id(&self) -> u64 {
        0
    }
    /// Returns bounded verbatim assistant output captured during this turn (up to
    /// `MAX_VERBATIM_ASSISTANT_BYTES`, without 240-char display truncation — F-23).
    fn verbatim_assistant_output(&self) -> Option<String> {
        None
    }
    /// Returns whether this turn yielded immediately after spawning a child worker (v2.1 E2/F05).
    fn turn_outcome(&self) -> crate::api_tools::TurnOutcome {
        crate::api_tools::TurnOutcome::Completed
    }
}

pub trait HarnessDriver: Send + Sync {
    fn handshake(&self) -> HarnessCapabilities;
    fn start_turn(
        &self,
        attempt_id: AttemptId,
        epoch: AttemptEpoch,
        turn_id: TurnId,
        work_dir: &Path,
        prompt: &str,
        resume: Option<&SessionRef>,
    ) -> Result<Box<dyn ActorHandler>, HarnessError>;
}

pub(crate) fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn cli_search_dirs_from(
    path_os: Option<&std::ffi::OsStr>,
    home_os: Option<&std::ffi::OsStr>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(path_val) = path_os {
        for dir in std::env::split_paths(path_val) {
            if !dir.as_os_str().is_empty() && dir.is_absolute() && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    if let Some(home_val) = home_os {
        let home_path = PathBuf::from(home_val);
        if home_path.is_absolute() {
            let local_bin = home_path.join(".local").join("bin");
            if !dirs.contains(&local_bin) {
                dirs.push(local_bin);
            }
        }
    }
    dirs
}

fn cli_search_dirs() -> Vec<PathBuf> {
    cli_search_dirs_from(
        std::env::var_os("PATH").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

fn find_binary_in_search_paths(name: &str) -> Option<PathBuf> {
    cli_search_dirs()
        .into_iter()
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable_file(candidate))
}

fn canonical_executable_path(source_label: &str, path: &Path) -> Result<String, HarnessError> {
    if !is_executable_file(path) {
        return Err(HarnessError::Driver(format!(
            "{source_label} binary is not executable or missing: {}",
            path.display()
        )));
    }
    let canonical = std::fs::canonicalize(path).map_err(|e| {
        HarnessError::Driver(format!(
            "{source_label} binary failed to canonicalize '{}': {e}",
            path.display()
        ))
    })?;
    if !canonical.is_absolute() || !is_executable_file(&canonical) {
        return Err(HarnessError::Driver(format!(
            "{source_label} binary is not a valid executable absolute path: {}",
            canonical.display()
        )));
    }
    let utf8 = canonical.to_str().ok_or_else(|| {
        HarnessError::Driver(format!(
            "{source_label} driver path is not valid UTF-8"
        ))
    })?;
    Ok(utf8.to_string())
}

fn is_bare_command_name(candidate: &str) -> bool {
    if candidate.is_empty() || candidate.contains('/') || candidate.contains('\\') {
        return false;
    }
    let mut comps = Path::new(candidate).components();
    matches!(
        (comps.next(), comps.next()),
        (Some(std::path::Component::Normal(_)), None)
    )
}

fn resolve_binary_candidate(source_label: &str, candidate: &str) -> Result<String, HarnessError> {
    if candidate.contains('\0') || candidate.chars().any(|c| c.is_control()) {
        return Err(HarnessError::Driver(format!(
            "{source_label} binary contains invalid control characters"
        )));
    }
    let trimmed = candidate.trim();
    if trimmed.is_empty() || trimmed != candidate {
        return Err(HarnessError::Driver(format!(
            "{source_label} binary must not have leading or trailing whitespace"
        )));
    }
    let p = Path::new(trimmed);
    if p.is_absolute() {
        return canonical_executable_path(source_label, p);
    }
    if is_bare_command_name(trimmed) {
        if let Some(found) = find_binary_in_search_paths(trimmed) {
            return canonical_executable_path(source_label, &found);
        }
        return Err(HarnessError::Driver(format!(
            "{source_label} binary '{trimmed}' not found in absolute PATH dirs or ~/.local/bin"
        )));
    }
    Err(HarnessError::Driver(format!(
        "{source_label} binary must be an absolute path or bare command name (relative paths rejected): {trimmed}"
    )))
}

fn resolve_driver_binary_with_override(
    binary_override: Option<&str>,
    env_override: &str,
    default_name: &str,
) -> Result<String, HarnessError> {
    if let Some(val) = binary_override {
        if val.contains('\0') || val.chars().any(|c| c.is_control()) {
            return Err(HarnessError::Driver(
                "binary_override binary contains invalid control characters".to_string(),
            ));
        }
        if !val.trim().is_empty() {
            return resolve_binary_candidate("binary_override", val);
        }
    }
    if let Ok(val) = std::env::var(env_override) {
        if val.contains('\0') || val.chars().any(|c| c.is_control()) {
            return Err(HarnessError::Driver(format!(
                "{env_override} binary contains invalid control characters"
            )));
        }
        if !val.trim().is_empty() {
            return resolve_binary_candidate(env_override, &val);
        }
    }
    let found = find_binary_in_search_paths(default_name).ok_or_else(|| {
        HarnessError::Driver(format!(
            "{default_name} CLI not found in absolute PATH dirs or ~/.local/bin"
        ))
    })?;
    canonical_executable_path(default_name, &found)
}

/// Detects which supported coding agent CLIs are installed in `PATH` or `~/.local/bin`,
/// returning canonical driver IDs (`claude`, `codex`, `gemini`, `opencode`, `pi`, `cursor`).
pub fn detect_installed_clis() -> Vec<String> {
    const PROVIDERS: &[(&str, &str)] = &[
        ("claude", "claude"),
        ("codex", "codex"),
        ("gemini", "gemini"),
        ("opencode", "opencode"),
        ("pi", "pi"),
        ("cursor", "cursor-agent"),
    ];
    PROVIDERS
        .iter()
        .filter(|(_, bin)| find_binary_in_search_paths(bin).is_some())
        .map(|(id, _)| (*id).to_string())
        .collect()
}

fn has_word_boundary_match(haystack: &str, needle: &str) -> bool {
    let bytes = haystack.as_bytes();
    let nbytes = needle.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(needle) {
        let pos = start + rel;
        let end = pos + nbytes.len();
        let left_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

fn classify_rate_limit_or_auth(msg: &str) -> Option<ActorEvent> {
    let lower = msg.to_lowercase();
    let is_rate_limit = has_word_boundary_match(&lower, "rate limit")
        || has_word_boundary_match(&lower, "rate-limit")
        || has_word_boundary_match(&lower, "rate_limit")
        || has_word_boundary_match(&lower, "too many requests")
        || has_word_boundary_match(&lower, "http 429")
        || has_word_boundary_match(&lower, "status 429")
        || lower.contains("status: 429")
        || lower.contains("status=429")
        || lower.contains("error 429")
        || lower.contains("code 429")
        || lower.trim() == "429";
    if is_rate_limit {
        return Some(ActorEvent::RateLimitedOrOffline {
            reason: msg.chars().take(200).collect(),
            retry_after_ms: Some(5_000),
            auth_expired: false,
        });
    }
    let is_auth = has_word_boundary_match(&lower, "unauthorized")
        || has_word_boundary_match(&lower, "http 401")
        || has_word_boundary_match(&lower, "status 401")
        || lower.contains("status: 401")
        || lower.contains("status=401")
        || lower.contains("error 401")
        || lower.contains("code 401")
        || lower.trim() == "401"
        || lower.contains("authentication failed")
        || lower.contains("auth expired")
        || lower.contains("invalid_api_key")
        || lower.contains("invalid api key")
        || lower.contains("no api key found")
        || lower.contains("missing api key")
        || lower.contains("no models available")
        || lower.contains("use /login");
    if is_auth {
        return Some(ActorEvent::RateLimitedOrOffline {
            reason: msg.chars().take(200).collect(),
            retry_after_ms: None,
            auth_expired: true,
        });
    }
    None
}

fn classify_error_event(msg: &str) -> ActorEvent {
    classify_rate_limit_or_auth(msg).unwrap_or_else(|| ActorEvent::ClarificationNeeded {
        request_id: RequestId(0),
        question: msg.chars().take(240).collect(),
    })
}

fn compact_excerpt(s: &str, max_chars: usize) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    let mut chars = collapsed.chars();
    for _ in 0..max_chars {
        match chars.next() {
            Some(c) => out.push(c),
            None => return out,
        }
    }
    if chars.next().is_some() && max_chars > 1 {
        out.pop();
        out.push('…');
    }
    out
}

fn format_prefixed(prefix: &str, body: &str, max_total_chars: usize) -> String {
    let budget = max_total_chars.saturating_sub(prefix.chars().count() + 1);
    let excerpt = compact_excerpt(body, budget);
    if excerpt.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix} {excerpt}")
    }
}

fn extract_tool_result_text(content: Option<&serde_json::Value>) -> String {
    let Some(val) = content else {
        return String::new();
    };
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    if let Some(arr) = val.as_array() {
        let parts: Vec<&str> = arr
            .iter()
            .filter_map(|item| {
                item.as_str()
                    .or_else(|| item.get("text").and_then(|t| t.as_str()))
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        return parts.join(" ");
    }
    String::new()
}

/// Parses a Claude Code `--output-format stream-json` NDJSON line into an optional
/// `session_id` and all structured `ActorEvent`s contained in that line (supporting
/// multi-block `/message/content` arrays).
pub fn parse_claude_stream_json_events(line: &str) -> (Option<String>, Vec<ActorEvent>) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
        return (None, Vec::new());
    };
    let session_id = val
        .get("session_id")
        .and_then(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let Some(ty) = val.get("type").and_then(|s| s.as_str()) else {
        return (session_id, Vec::new());
    };

    let mut events = Vec::new();
    match ty {
        "system" => {
            let subtype = val
                .get("subtype")
                .and_then(|s| s.as_str())
                .unwrap_or("system")
                .trim();
            if !matches!(
                subtype,
                "hook_started" | "hook_response" | "init" | "thinking_tokens"
            ) && !subtype.is_empty()
            {
                events.push(ActorEvent::ProgressUpdated {
                    summary: format_prefixed("[status]", subtype, 240),
                    percent: None,
                });
            }
        }
        "assistant" => {
            if let Some(blocks) = val.pointer("/message/content").and_then(|v| v.as_array()) {
                for block in blocks {
                    match block.get("type").and_then(|s| s.as_str()) {
                        Some("tool_use") => {
                            let name = block
                                .get("name")
                                .and_then(|s| s.as_str())
                                .unwrap_or("tool");
                            let key_arg = block.get("input").and_then(|input| {
                                ["file_path", "command", "pattern", "path", "url"]
                                    .into_iter()
                                    .find_map(|k| {
                                        input
                                            .get(k)
                                            .and_then(|v| v.as_str())
                                            .map(str::trim)
                                            .filter(|s| !s.is_empty())
                                    })
                            });
                            let summary = match key_arg {
                                Some(arg) => format_prefixed(&format!("[tool] {name}:"), arg, 240),
                                None => format_prefixed("[tool]", name, 240),
                            };
                            events.push(ActorEvent::ProgressUpdated {
                                summary,
                                percent: None,
                            });
                        }
                        Some("thinking") => {
                            let thinking = block
                                .get("thinking")
                                .and_then(|s| s.as_str())
                                .or_else(|| block.get("text").and_then(|s| s.as_str()))
                                .unwrap_or("")
                                .trim();
                            if !thinking.is_empty() {
                                events.push(ActorEvent::ProgressUpdated {
                                    summary: format_prefixed("[thinking]", thinking, 240),
                                    percent: None,
                                });
                            }
                        }
                        Some("text") => {
                            let text = block
                                .get("text")
                                .and_then(|s| s.as_str())
                                .unwrap_or("")
                                .trim();
                            if !text.is_empty() {
                                events.push(ActorEvent::ProgressUpdated {
                                    summary: format_prefixed("[assistant]", text, 240),
                                    percent: None,
                                });
                            }
                        }
                        _ => {}
                    }
                }
            } else if let Some(text) = val
                .pointer("/message/content")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                events.push(ActorEvent::ProgressUpdated {
                    summary: format_prefixed("[assistant]", text, 240),
                    percent: None,
                });
            }
        }
        "user" => {
            if let Some(blocks) = val.pointer("/message/content").and_then(|v| v.as_array()) {
                for block in blocks {
                    let is_tool_result =
                        block.get("type").and_then(|s| s.as_str()) == Some("tool_result");
                    let is_err = block
                        .get("is_error")
                        .and_then(|b| b.as_bool())
                        .unwrap_or(false);
                    if is_tool_result && is_err {
                        let raw = extract_tool_result_text(block.get("content"));
                        let body = if raw.trim().is_empty() {
                            "tool error"
                        } else {
                            raw.as_str()
                        };
                        events.push(ActorEvent::ProgressUpdated {
                            summary: format_prefixed("[tool-err]", body, 240),
                            percent: None,
                        });
                    }
                }
            }
        }
        "result" => {
            let is_error = val.get("is_error").and_then(|b| b.as_bool()).unwrap_or(false);
            let result_text = val
                .get("result")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            if is_error {
                if let Some(rate_or_auth) = classify_rate_limit_or_auth(&result_text) {
                    return (session_id, vec![rate_or_auth]);
                }
            }
            events.push(ActorEvent::TurnTerminated {
                exit_code: Some(if is_error { 1 } else { 0 }),
                summary: result_text.chars().take(240).collect(),
                candidate_branch: None,
            });
        }
        "error" => {
            let msg = val
                .get("error")
                .and_then(|s| s.as_str())
                .or_else(|| val.pointer("/error/message").and_then(|s| s.as_str()))
                .or_else(|| val.get("message").and_then(|s| s.as_str()))
                .unwrap_or("unknown error");
            events.push(classify_error_event(msg));
        }
        _ => {}
    }
    (session_id, events)
}

/// Parses a Claude Code `--output-format stream-json` NDJSON line, returning an optional
/// `session_id` and the first mapped `ActorEvent`.
pub fn parse_claude_stream_json_line_with_session(
    line: &str,
) -> (Option<String>, Option<ActorEvent>) {
    let (session_id, events) = parse_claude_stream_json_events(line);
    (session_id, events.into_iter().next())
}

/// Thin parser for Claude Code `--output-format stream-json` NDJSON lines into the 7 `ActorEvent`s.
pub fn parse_claude_stream_json_line(line: &str) -> Option<ActorEvent> {
    parse_claude_stream_json_line_with_session(line).1
}

fn extract_codex_command(item: &serde_json::Value) -> String {
    if let Some(cmd) = item.get("command").and_then(|v| v.as_str()) {
        return cmd.to_string();
    }
    if let Some(arr) = item.get("command").and_then(|v| v.as_array()) {
        let parts: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).collect();
        if !parts.is_empty() {
            return parts.join(" ");
        }
    }
    "command".to_string()
}

fn format_codex_file_change(item: &serde_json::Value) -> Option<String> {
    if let Some(changes) = item.get("changes").and_then(|v| v.as_array()) {
        if !changes.is_empty() {
            let mut parts = Vec::new();
            for ch in changes.iter().take(4) {
                let path = ch.get("path").and_then(|v| v.as_str()).unwrap_or("").trim();
                let kind = ch.get("kind").and_then(|v| v.as_str()).unwrap_or("").trim();
                match (kind.is_empty(), path.is_empty()) {
                    (false, false) => parts.push(format!("{kind} {path}")),
                    (true, false) => parts.push(path.to_string()),
                    (false, true) => parts.push(kind.to_string()),
                    (true, true) => {}
                }
            }
            if changes.len() > 4 {
                parts.push(format!("+{} more", changes.len() - 4));
            }
            if !parts.is_empty() {
                return Some(parts.join(", "));
            }
        }
    }
    let path = item.get("path").and_then(|v| v.as_str()).unwrap_or("").trim();
    let kind = item.get("kind").and_then(|v| v.as_str()).unwrap_or("").trim();
    match (kind.is_empty(), path.is_empty()) {
        (false, false) => Some(format!("{kind} {path}")),
        (true, false) => Some(path.to_string()),
        (false, true) => Some(kind.to_string()),
        (true, true) => None,
    }
}

fn extract_codex_reasoning(item: &serde_json::Value) -> Option<String> {
    if let Some(s) = item
        .get("text")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(s.to_string());
    }
    if let Some(s) = item
        .get("summary")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(s.to_string());
    }
    if let Some(arr) = item.get("summary").and_then(|v| v.as_array()) {
        let joined: Vec<&str> = arr
            .iter()
            .filter_map(|v| {
                v.as_str()
                    .or_else(|| v.get("text").and_then(|t| t.as_str()))
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !joined.is_empty() {
            return Some(joined.join(" "));
        }
    }
    None
}

fn format_codex_mcp_tool(item: &serde_json::Value) -> String {
    let tool = item
        .get("tool")
        .and_then(|s| s.as_str())
        .or_else(|| item.get("name").and_then(|s| s.as_str()))
        .unwrap_or("mcp_tool");
    match item
        .get("server")
        .and_then(|s| s.as_str())
        .filter(|s| !s.is_empty())
    {
        Some(srv) => format!("{srv}/{tool}"),
        None => tool.to_string(),
    }
}

/// Parses a Codex `--json` NDJSON line, returning an optional `thread_id` (as `session_id`)
/// and mapped `ActorEvent`.
pub fn parse_codex_json_line(line: &str) -> (Option<String>, Option<ActorEvent>) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
        return (None, None);
    };
    let mut session_id = val
        .get("thread_id")
        .and_then(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let Some(ty) = val.get("type").and_then(|s| s.as_str()) else {
        return (session_id, None);
    };

    let event = match ty {
        "thread.started" => {
            if session_id.is_none() {
                session_id = val
                    .pointer("/thread/id")
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
            None
        }
        "turn.started" => Some(ActorEvent::ProgressUpdated {
            summary: "[status] Turn started".to_string(),
            percent: None,
        }),
        "item.started" => {
            let item = val.get("item");
            let item_type = item.and_then(|i| i.get("type")).and_then(|s| s.as_str());
            match (item, item_type) {
                (Some(it), Some("command_execution")) => {
                    let cmd = extract_codex_command(it);
                    Some(ActorEvent::ProgressUpdated {
                        summary: format_prefixed("[cmd]", &cmd, 240),
                        percent: None,
                    })
                }
                (Some(it), Some("file_change")) => {
                    format_codex_file_change(it).map(|detail| ActorEvent::ProgressUpdated {
                        summary: format_prefixed("[file]", &detail, 240),
                        percent: None,
                    })
                }
                (Some(it), Some("reasoning")) => {
                    extract_codex_reasoning(it).map(|text| ActorEvent::ProgressUpdated {
                        summary: format_prefixed("[thinking]", &text, 240),
                        percent: None,
                    })
                }
                (Some(it), Some("mcp_tool_call")) => {
                    let tool = format_codex_mcp_tool(it);
                    Some(ActorEvent::ProgressUpdated {
                        summary: format_prefixed("[tool]", &tool, 240),
                        percent: None,
                    })
                }
                _ => None,
            }
        }
        "item.completed" => {
            let item = val.get("item");
            let item_type = item.and_then(|i| i.get("type")).and_then(|s| s.as_str());
            match (item, item_type) {
                (Some(it), Some("agent_message")) => {
                    let text = it
                        .get("text")
                        .and_then(|s| s.as_str())
                        .or_else(|| it.get("message").and_then(|s| s.as_str()))
                        .unwrap_or("agent message");
                    Some(ActorEvent::ProgressUpdated {
                        summary: format_prefixed("[assistant]", text, 240),
                        percent: None,
                    })
                }
                (Some(it), Some("command_execution")) => {
                    let cmd = extract_codex_command(it);
                    let exit_code = it
                        .get("exit_code")
                        .and_then(|v| v.as_i64())
                        .or_else(|| it.get("exitCode").and_then(|v| v.as_i64()));
                    let exit_str = match exit_code {
                        Some(code) => format!("(exit={code})"),
                        None => "(exit=?)".to_string(),
                    };
                    let prefix = "[cmd-done]";
                    let budget = 240usize.saturating_sub(prefix.len() + 2 + exit_str.len());
                    let cmd_excerpt = compact_excerpt(&cmd, budget);
                    Some(ActorEvent::ProgressUpdated {
                        summary: format!("{prefix} {cmd_excerpt} {exit_str}"),
                        percent: None,
                    })
                }
                (Some(it), Some("file_change")) => {
                    let detail =
                        format_codex_file_change(it).unwrap_or_else(|| "file_change".to_string());
                    Some(ActorEvent::ProgressUpdated {
                        summary: format_prefixed("[file]", &detail, 240),
                        percent: None,
                    })
                }
                (Some(it), Some("reasoning")) => {
                    extract_codex_reasoning(it).map(|text| ActorEvent::ProgressUpdated {
                        summary: format_prefixed("[thinking]", &text, 240),
                        percent: None,
                    })
                }
                (Some(it), Some("mcp_tool_call")) => {
                    let tool = format_codex_mcp_tool(it);
                    Some(ActorEvent::ProgressUpdated {
                        summary: format_prefixed("[tool]", &tool, 240),
                        percent: None,
                    })
                }
                _ => None,
            }
        }
        "error" | "turn.failed" => {
            let msg = val
                .get("message")
                .and_then(|s| s.as_str())
                .or_else(|| val.pointer("/error/message").and_then(|s| s.as_str()))
                .or_else(|| val.get("error").and_then(|s| s.as_str()))
                .unwrap_or("codex turn failed");
            Some(classify_error_event(msg))
        }
        "turn.completed" => {
            let base = val
                .get("summary")
                .and_then(|s| s.as_str())
                .or_else(|| val.get("result").and_then(|s| s.as_str()))
                .unwrap_or("turn completed");
            let usage_note = val.get("usage").and_then(|u| {
                let input = u.get("input_tokens").and_then(|v| v.as_u64());
                let output = u.get("output_tokens").and_then(|v| v.as_u64());
                match (input, output) {
                    (Some(i), Some(o)) => Some(format!("in={i}, out={o}")),
                    (Some(i), None) => Some(format!("in={i}")),
                    (None, Some(o)) => Some(format!("out={o}")),
                    (None, None) => None,
                }
            });
            let summary_full = match usage_note {
                Some(note) => format!("{base} ({note})"),
                None => base.to_string(),
            };
            Some(ActorEvent::TurnTerminated {
                exit_code: Some(0),
                summary: summary_full.chars().take(240).collect(),
                candidate_branch: None,
            })
        }
        _ => None,
    };
    (session_id, event)
}

fn parse_codex_json_events(line: &str) -> (Option<String>, Vec<ActorEvent>) {
    let (sid, ev) = parse_codex_json_line(line);
    (sid, ev.into_iter().collect())
}

/// Builds CLI arguments for `claude` in headless stream-json mode, accounting for the active
fn build_claude_args_inner(
    spec: &TurnStartSpec,
    outer_tier: SandboxTier,
    keep_user_mcp: bool,
) -> Vec<String> {
    let permission_mode = match spec.role {
        DriverRole::ReviewerReadOnly => "plan",
        DriverRole::Coder if outer_tier >= SandboxTier::NativeLightweight => "bypassPermissions",
        DriverRole::Coder => "acceptEdits",
    };
    let mut args = vec![
        "-p".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--verbose".to_string(),
        "--setting-sources".to_string(),
        "user".to_string(),
        "--permission-mode".to_string(),
        permission_mode.to_string(),
    ];
    if outer_tier >= SandboxTier::NativeLightweight {
        // Prevent nested macOS Seatbelt `Exit code 71 sandbox_apply: Operation not permitted`
        // inside TOMO's outer sandbox.
        args.push("--settings".to_string());
        args.push(r#"{"sandbox":{"enabled":false}}"#.to_string());
    }
    if let Some(ref mcp_path) = spec.mcp_config_path {
        args.push("--mcp-config".to_string());
        args.push(mcp_path.to_string_lossy().to_string());
    } else if !keep_user_mcp {
        args.push("--strict-mcp-config".to_string());
    }
    if let Some(m) = sanitize_model_arg(spec.model.as_deref()) {
        args.push("--model".to_string());
        args.push(m);
    }
    if let Some(effort) = sanitize_reasoning_effort_arg(spec.reasoning_effort.as_deref()) {
        args.push("--effort".to_string());
        args.push(effort.to_string());
    }
    if let Some(ref s) = spec.resume {
        if !s.session_id.starts_with('-') && !s.session_id.is_empty() {
            args.push("--resume".to_string());
            args.push(s.session_id.clone());
        }
    }
    if spec.prompt.starts_with('-') {
        args.push("--".to_string());
    }
    args.push(spec.prompt.clone());
    args
}

/// Builds CLI arguments for `claude` in headless stream-json mode, accounting for the active
/// outer sandbox tier.
pub fn build_claude_args_with_tier(spec: &TurnStartSpec, outer_tier: SandboxTier) -> Vec<String> {
    let keep_user_mcp = spec.keep_user_mcp.unwrap_or_else(|| {
        std::env::var("ADE_CLAUDE_KEEP_USER_MCP").ok().as_deref() == Some("1")
    });
    build_claude_args_inner(spec, outer_tier, keep_user_mcp)
}

/// Backward-compatible wrapper around `build_claude_args_with_tier` using `spec.sandbox_tier`.
pub fn build_claude_args(spec: &TurnStartSpec) -> Vec<String> {
    build_claude_args_with_tier(spec, spec.sandbox_tier)
}

fn build_codex_args_inner(
    spec: &TurnStartSpec,
    outer_tier: SandboxTier,
    keep_user_config: bool,
) -> Vec<String> {
    let mut common_flags = vec!["--json".to_string()];
    if !keep_user_config {
        common_flags.push("--ignore-user-config".to_string());
    }
    common_flags.push("--ignore-rules".to_string());
    common_flags.push("--skip-git-repo-check".to_string());
    if let Some(m) = sanitize_model_arg(spec.model.as_deref()) {
        common_flags.push("-m".to_string());
        common_flags.push(m);
    }
    if let Some(effort) = sanitize_reasoning_effort_arg(spec.reasoning_effort.as_deref()) {
        common_flags.push("-c".to_string());
        common_flags.push(format!("model_reasoning_effort=\"{effort}\""));
    }

    // On Tier 0 (no outer Seatbelt), `codex exec resume` cannot accept `--sandbox read-only`,
    // so never allow `ReviewerReadOnly` to resume an existing writable thread without read-only
    // confinement; fall back to fresh `exec --sandbox read-only` instead (F-06).
    let effective_resume = match (&spec.resume, spec.role, outer_tier) {
        (Some(_), DriverRole::ReviewerReadOnly, tier) if tier < SandboxTier::NativeLightweight => {
            None
        }
        (res, _, _) => res.as_ref(),
    };

    if let Some(s) = effective_resume {
        // `codex exec resume` does NOT accept `--sandbox`; only pass bypass flag when
        // outer NativeLightweight+ Seatbelt physically enforces cwd isolation (incl. read_only_cwd).
        let mut args = vec!["exec".to_string(), "resume".to_string()];
        args.extend(common_flags);
        if outer_tier >= SandboxTier::NativeLightweight {
            args.push("--dangerously-bypass-approvals-and-sandbox".to_string());
        }
        if spec.prompt.starts_with('-') {
            args.push("--".to_string());
        }
        args.push(s.session_id.clone());
        args.push(spec.prompt.clone());
        args
    } else {
        let mut args = vec!["exec".to_string()];
        args.extend(common_flags);
        args.push("-C".to_string());
        args.push(spec.work_dir.to_string_lossy().to_string());
        if outer_tier >= SandboxTier::NativeLightweight {
            // Outer Seatbelt physically enforces `read_only_cwd` for ReviewerReadOnly and
            // worktree confinement for Coder; bypass inner Codex Seatbelt to avoid nested
            // `sandbox_apply` failures on macOS.
            args.push("--dangerously-bypass-approvals-and-sandbox".to_string());
        } else {
            let mode = match spec.role {
                DriverRole::ReviewerReadOnly => "read-only",
                DriverRole::Coder => "workspace-write",
            };
            args.push("--sandbox".to_string());
            args.push(mode.to_string());
        }
        if spec.prompt.starts_with('-') {
            args.push("--".to_string());
        }
        args.push(spec.prompt.clone());
        args
    }
}

/// Builds CLI arguments for `codex exec` / `codex exec resume` with §6.2 sandbox nesting negotiation.
pub fn build_codex_args(spec: &TurnStartSpec, outer_tier: SandboxTier) -> Vec<String> {
    let keep_user_config = spec.keep_user_mcp.unwrap_or_else(|| {
        std::env::var("ADE_CODEX_KEEP_USER_CONFIG").ok().as_deref() == Some("1")
    });
    build_codex_args_inner(spec, outer_tier, keep_user_config)
}

/// Extracts untruncated assistant text from a single Claude/Codex NDJSON line for structured
/// read-only planner consumers (F-23), preserving full JSON payloads without 240-char truncation.
pub fn extract_verbatim_assistant_text(harness_name: &str, line: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let ev_type = val.get("type").and_then(|v| v.as_str())?;
    match (harness_name, ev_type) {
        ("claude-code", "assistant") => {
            if let Some(blocks) = val.pointer("/message/content").and_then(|v| v.as_array()) {
                let mut parts = Vec::new();
                for block in blocks {
                    if block.get("type").and_then(|s| s.as_str()) == Some("text") {
                        if let Some(t) = block.get("text").and_then(|s| s.as_str()) {
                            let trimmed = t.trim();
                            if !trimmed.is_empty() {
                                parts.push(trimmed);
                            }
                        }
                    }
                }
                if !parts.is_empty() {
                    return Some(parts.join("\n"));
                }
            }
            val.pointer("/message/content")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        }
        ("claude-code", "result") => {
            if val.get("is_error").and_then(|b| b.as_bool()).unwrap_or(false) {
                return None;
            }
            val.get("result")
                .and_then(|s| s.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        }
        ("codex", "item.completed") => {
            let item = val.get("item")?;
            if item.get("type").and_then(|s| s.as_str()) != Some("agent_message") {
                return None;
            }
            item.get("text")
                .and_then(|s| s.as_str())
                .or_else(|| item.get("message").and_then(|s| s.as_str()))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        }
        ("opencode", "text") => val
            .pointer("/part/text")
            .and_then(|s| s.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        _ => None,
    }
}

fn append_bounded_verbatim(buf: &mut String, chunk: &str) {
    if chunk.is_empty() || buf.len() >= MAX_VERBATIM_ASSISTANT_BYTES {
        return;
    }
    if !buf.is_empty() && buf.len() + 1 < MAX_VERBATIM_ASSISTANT_BYTES {
        buf.push('\n');
    }
    let remaining = MAX_VERBATIM_ASSISTANT_BYTES.saturating_sub(buf.len());
    if chunk.len() <= remaining {
        buf.push_str(chunk);
    } else {
        let mut end = remaining;
        while end > 0 && !chunk.is_char_boundary(end) {
            end -= 1;
        }
        buf.push_str(&chunk[..end]);
    }
}

struct LiveActorHandler {
    driver_instance_id: u64,
    events: Arc<Mutex<VecDeque<ActorEventEnvelope>>>,
    session_ref: Arc<Mutex<Option<SessionRef>>>,
    verbatim_assistant: Arc<Mutex<String>>,
    process_stopped: Arc<AtomicBool>,
    cancel_tx: Option<oneshot::Sender<()>>,
    queued_steers: Vec<(u64, String)>,
}

impl ActorHandler for LiveActorHandler {
    fn poll_domain_event(&mut self) -> Option<ActorEventEnvelope> {
        self.events.lock().ok()?.pop_front()
    }

    fn send_steer(&mut self, command_seq: u64, instruction: &str) -> Result<SteerOutcome, HarnessError> {
        self.queued_steers.push((command_seq, instruction.to_string()));
        Ok(SteerOutcome::QueuedForNextTurn { command_seq })
    }

    fn cancel_turn(&mut self) -> Result<(), HarnessError> {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
        Ok(())
    }

    fn session_ref(&self) -> Option<SessionRef> {
        self.session_ref.lock().ok()?.clone()
    }

    fn is_process_stopped(&self) -> bool {
        self.process_stopped.load(Ordering::SeqCst)
    }

    fn driver_instance_id(&self) -> u64 {
        self.driver_instance_id
    }

    fn verbatim_assistant_output(&self) -> Option<String> {
        let guard = self.verbatim_assistant.lock().ok()?;
        if guard.is_empty() {
            None
        } else {
            Some(guard.clone())
        }
    }
}

impl Drop for LiveActorHandler {
    fn drop(&mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
    }
}

fn opencode_runtime_dirs(home: &Path) -> Vec<PathBuf> {
    [
        ".config/opencode",
        ".local/share/opencode",
        ".local/state/opencode",
        ".cache/opencode",
    ]
    .into_iter()
    .map(|rel| home.join(rel))
    .collect()
}

fn is_safe_home_subdir(home: &Path, candidate: &Path) -> bool {
    let Ok(canon_home) = std::fs::canonicalize(home) else {
        return false;
    };
    let Ok(rel) = candidate.strip_prefix(home) else {
        return false;
    };
    if rel.as_os_str().is_empty() {
        return false;
    }
    let mut cur = canon_home.clone();
    for comp in rel.components() {
        let std::path::Component::Normal(seg) = comp else {
            return false;
        };
        cur.push(seg);
        let Ok(meta) = std::fs::symlink_metadata(&cur) else {
            return false;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return false;
        }
    }
    std::fs::canonicalize(&cur)
        .map(|canon| canon.starts_with(&canon_home) && canon != canon_home)
        .unwrap_or(false)
}

fn build_turn_command_spec(
    program: String,
    args: Vec<String>,
    dot_config_dir: &str,
    spec: &TurnStartSpec,
) -> CommandSpec {
    let mut writable_paths = Vec::new();
    // Always grant CLI runtime access to TMPDIR and its own config dir (even for ReviewerReadOnly)
    // so Codex/Claude can initialize in-process helpers/PATH aliases without failing with EPERM,
    // while `read_only_cwd` physically blocks all writes inside `spec.work_dir`.
    if let Ok(tmpdir) = std::env::var("TMPDIR") {
        if !tmpdir.is_empty() {
            writable_paths.push(PathBuf::from(tmpdir));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let home_path = PathBuf::from(home);
        let config_dir = home_path.join(dot_config_dir);
        if config_dir.exists() && is_safe_home_subdir(&home_path, &config_dir) {
            writable_paths.push(config_dir);
        }
        if dot_config_dir == ".claude" {
            let claude_json = home_path.join(".claude.json");
            if let Ok(meta) = std::fs::symlink_metadata(&claude_json) {
                if !meta.file_type().is_symlink() && meta.is_file() {
                    writable_paths.push(claude_json);
                }
            }
        }
        if dot_config_dir == ".opencode" {
            for p in opencode_runtime_dirs(&home_path) {
                if is_safe_home_subdir(&home_path, &p) {
                    writable_paths.push(p);
                }
            }
        }
    }
    if spec.role == DriverRole::Coder {
        writable_paths.push(spec.work_dir.clone());
        writable_paths.extend(spec.extra_writable_paths.iter().cloned());
    }

    CommandSpec {
        program,
        args,
        cwd: spec.work_dir.clone(),
        env_allowlist: spec.extra_env.clone(),
        network_allowed: true,
        writable_paths,
        denied_read_paths: spec.denied_read_paths.clone(),
        kernel_port: spec.kernel_port,
        read_only_cwd: spec.role == DriverRole::ReviewerReadOnly,
        auto_system_proxy: spec.auto_system_proxy.unwrap_or(true),
        proxy_env_overrides: spec.proxy_env_overrides.clone(),
    }
}

pub(crate) fn push_envelope(
    events: &Arc<Mutex<VecDeque<ActorEventEnvelope>>>,
    attempt_id: AttemptId,
    epoch: AttemptEpoch,
    turn_id: TurnId,
    driver_instance_id: u64,
    next_seq: &mut u64,
    payload: ActorEvent,
) {
    let seq = *next_seq;
    *next_seq += 1;
    if let Ok(mut q) = events.lock() {
        // Bound event queue memory (F-15): evict oldest non-terminal progress event if full.
        if q.len() >= MAX_LIVE_EVENT_QUEUE {
            if let Some(pos) = q
                .iter()
                .position(|e| matches!(e.payload, ActorEvent::ProgressUpdated { .. }))
            {
                q.remove(pos);
            } else {
                q.pop_front();
            }
        }
        q.push_back(ActorEventEnvelope {
            attempt_id,
            attempt_epoch: epoch,
            turn_id,
            driver_instance_id,
            source_seq: seq,
            caused_by_command: None,
            applied_command_seq: None,
            payload,
        });
    }
}

async fn read_bounded_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let mut limited = reader.take((max_bytes + 1) as u64);
    let n = limited.read_until(b'\n', &mut buf).await?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes {
        // Drain rest of oversized line to next newline without unbounded buffering
        loop {
            let avail = reader.fill_buf().await?;
            if avail.is_empty() {
                break;
            }
            if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
                reader.consume(pos + 1);
                break;
            }
            let len = avail.len();
            reader.consume(len);
        }
        buf.truncate(max_bytes);
    }
    while matches!(buf.last(), Some(b'\n' | b'\r')) {
        buf.pop();
    }
    Ok(Some(String::from_utf8_lossy(&buf).to_string()))
}

fn spawn_live_turn(
    harness_name: &'static str,
    dot_config_dir: &str,
    program: String,
    args: Vec<String>,
    spec: &TurnStartSpec,
    sandbox: Box<dyn SandboxProvider>,
    parser: fn(&str) -> (Option<String>, Vec<ActorEvent>),
) -> Result<Box<dyn ActorHandler>, HarnessError> {
    let rt = tokio::runtime::Handle::try_current().map_err(|_| {
        HarnessError::Driver("live harness turn requires an active tokio runtime".to_string())
    })?;

    let cmd_spec = build_turn_command_spec(program, args, dot_config_dir, spec);
    let prepared = sandbox.prepare(&cmd_spec)?;
    let mut proc = SupervisedProcess::spawn(&prepared)?;
    // Close stdin immediately so headless CLIs do not wait for EOF.
    drop(proc.take_stdin());

    let stdout = proc
        .take_stdout()
        .ok_or_else(|| HarnessError::Process("child stdout unavailable".to_string()))?;
    let stderr = proc.take_stderr();

    let events = Arc::new(Mutex::new(VecDeque::new()));
    let session_ref = Arc::new(Mutex::new(spec.resume.clone()));
    let verbatim_assistant = Arc::new(Mutex::new(String::new()));
    let process_stopped = Arc::new(AtomicBool::new(false));
    let (cancel_tx, mut cancel_rx) = oneshot::channel();

    let events_bg = Arc::clone(&events);
    let session_bg = Arc::clone(&session_ref);
    let verbatim_bg = Arc::clone(&verbatim_assistant);
    let stopped_bg = Arc::clone(&process_stopped);
    let attempt_id = spec.attempt_id;
    let epoch = spec.epoch;
    let turn_id = spec.turn_id;
    let driver_instance_id = allocate_driver_instance_id();

    rt.spawn(async move {
        let _prepared_guard = prepared;
        let stderr_task = stderr.map(|mut err| {
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                while let Ok(n) = err.read(&mut chunk).await {
                    if n == 0 {
                        break;
                    }
                    if buf.len() < 4096 {
                        let take = (4096 - buf.len()).min(n);
                        buf.extend_from_slice(&chunk[..take]);
                    }
                }
                String::from_utf8_lossy(&buf).trim().to_string()
            })
        });

        let mut reader = BufReader::new(stdout);
        let mut next_seq: u64 = 1;
        let mut deferred_terminated: Option<ActorEvent> = None;
        let mut cancelled = false;

        loop {
            tokio::select! {
                _ = &mut cancel_rx, if !cancelled => {
                    cancelled = true;
                    let st = proc.terminate_and_confirm(Duration::from_millis(500)).await;
                    if st == ProcessState::Stopped {
                        stopped_bg.store(true, Ordering::SeqCst);
                    }
                    break;
                }
                line_res = read_bounded_line(&mut reader, MAX_NDJSON_LINE_BYTES) => {
                    match line_res {
                        Ok(Some(line)) => {
                            if let Some(raw_text) =
                                extract_verbatim_assistant_text(harness_name, &line)
                            {
                                if let Ok(mut buf) = verbatim_bg.lock() {
                                    append_bounded_verbatim(&mut buf, &raw_text);
                                }
                            }
                            let (maybe_sid, parsed_events) = parser(&line);
                            if let Some(sid) = maybe_sid {
                                // Validate SessionRef immutability & safe format (F-11):
                                // bind once per turn; ignore unexpected session_id drift or flag-like values.
                                if !sid.starts_with('-') && sid.len() <= 256 {
                                    if let Ok(mut guard) = session_bg.lock() {
                                        let should_set = match guard.as_ref() {
                                            None => true,
                                            Some(existing) => existing.session_id == sid,
                                        };
                                        if should_set {
                                            *guard = Some(SessionRef {
                                                harness: harness_name.to_string(),
                                                cli_version: "stream-v1".to_string(),
                                                session_id: sid,
                                                last_turn: turn_id,
                                            });
                                        }
                                    }
                                }
                            }
                            for ev in parsed_events {
                                if matches!(ev, ActorEvent::TurnTerminated { .. }) {
                                    // Hold TurnTerminated until OS child exit is confirmed (F-07)
                                    deferred_terminated = Some(ev);
                                } else {
                                    push_envelope(
                                        &events_bg,
                                        attempt_id,
                                        epoch,
                                        turn_id,
                                        driver_instance_id,
                                        &mut next_seq,
                                        ev,
                                    );
                                }
                            }
                        }
                        Ok(None) | Err(_) => break,
                    }
                }
            }
        }

        if cancelled {
            push_envelope(
                &events_bg,
                attempt_id,
                epoch,
                turn_id,
                driver_instance_id,
                &mut next_seq,
                ActorEvent::TurnTerminated {
                    exit_code: None,
                    summary: "turn cancelled".to_string(),
                    candidate_branch: None,
                },
            );
            return;
        }

        let exit_code = tokio::select! {
            _ = &mut cancel_rx => {
                cancelled = true;
                let st = proc.terminate_and_confirm(Duration::from_millis(500)).await;
                if st == ProcessState::Stopped {
                    stopped_bg.store(true, Ordering::SeqCst);
                }
                None
            }
            wait_res = proc.wait_with_timeout(Duration::from_secs(5)) => {
                match wait_res {
                    Ok(Some(status)) => {
                        stopped_bg.store(true, Ordering::SeqCst);
                        status.code()
                    }
                    _ => {
                        let st = proc.terminate_and_confirm(Duration::from_millis(500)).await;
                        if st == ProcessState::Stopped {
                            stopped_bg.store(true, Ordering::SeqCst);
                        }
                        None
                    }
                }
            }
        };

        if let Some(ev) = deferred_terminated {
            if !cancelled {
                push_envelope(
                    &events_bg,
                    attempt_id,
                    epoch,
                    turn_id,
                    driver_instance_id,
                    &mut next_seq,
                    ev,
                );
                return;
            }
        }

        let stderr_note = match stderr_task {
            Some(handle) => tokio::time::timeout(Duration::from_millis(200), handle)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default(),
            None => String::new(),
        };
        if !cancelled && exit_code != Some(0) && !stderr_note.is_empty() {
            if let Some(rl_ev) = classify_rate_limit_or_auth(&stderr_note) {
                push_envelope(
                    &events_bg,
                    attempt_id,
                    epoch,
                    turn_id,
                    driver_instance_id,
                    &mut next_seq,
                    rl_ev,
                );
            }
        }
        let summary = if cancelled {
            "turn cancelled".to_string()
        } else if exit_code == Some(0) {
            "turn completed".to_string()
        } else if !stderr_note.is_empty() {
            stderr_note.chars().take(240).collect()
        } else {
            format!("process exited with code {exit_code:?}")
        };
        push_envelope(
            &events_bg,
            attempt_id,
            epoch,
            turn_id,
            driver_instance_id,
            &mut next_seq,
            ActorEvent::TurnTerminated {
                exit_code,
                summary,
                candidate_branch: None,
            },
        );
    });

    Ok(Box::new(LiveActorHandler {
        driver_instance_id,
        events,
        session_ref,
        verbatim_assistant,
        process_stopped,
        cancel_tx: Some(cancel_tx),
        queued_steers: Vec::new(),
    }))
}

/// Live Claude Code CLI driver (`docs/ade-spec.md` v2.0 §8.1).
pub struct ClaudeCodeDriver {
    isolation: IsolationCapabilities,
}

impl ClaudeCodeDriver {
    pub fn new(isolation: IsolationCapabilities) -> Self {
        Self { isolation }
    }

    /// Starts a live Claude turn using an already-admitted `SandboxProvider` (F-15),
    /// preventing silent tier downgrades after kernel state admission.
    pub fn start_live_turn_with_sandbox(
        &self,
        spec: &TurnStartSpec,
        sandbox: Box<dyn SandboxProvider>,
    ) -> Result<Box<dyn ActorHandler>, HarnessError> {
        if sandbox.tier() < spec.sandbox_tier {
            return Err(HarnessError::SandboxUnavailable(spec.sandbox_tier));
        }
        let bin = resolve_driver_binary_with_override(
            spec.binary_override.as_deref(),
            "ADE_CLAUDE_BIN",
            "claude",
        )?;
        let args = build_claude_args_with_tier(spec, sandbox.tier());
        spawn_live_turn(
            "claude-code",
            ".claude",
            bin,
            args,
            spec,
            sandbox,
            parse_claude_stream_json_events,
        )
    }

    pub fn start_live_turn(&self, spec: &TurnStartSpec) -> Result<Box<dyn ActorHandler>, HarnessError> {
        let sandbox = select_sandbox_strict(spec.sandbox_tier)?;
        self.start_live_turn_with_sandbox(spec, sandbox)
    }
}

impl HarnessDriver for ClaudeCodeDriver {
    fn handshake(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            protocol_version: "stream-json-v1".to_string(),
            harness_name: "claude-code".to_string(),
            isolation: self.isolation.clone(),
            supports_steer_ack: false,
            supports_session_resume: true,
            supports_turn_correlation: true,
            cost_unit: "usd_cents".to_string(),
            rate_limit_scope: "account".to_string(),
        }
    }

    fn start_turn(
        &self,
        attempt_id: AttemptId,
        epoch: AttemptEpoch,
        turn_id: TurnId,
        work_dir: &Path,
        prompt: &str,
        resume: Option<&SessionRef>,
    ) -> Result<Box<dyn ActorHandler>, HarnessError> {
        let spec = TurnStartSpec {
            attempt_id,
            epoch,
            turn_id,
            work_dir: work_dir.to_path_buf(),
            prompt: prompt.to_string(),
            role: DriverRole::Coder,
            resume: resume.cloned(),
            sandbox_tier: self.isolation.tier,
            kernel_port: None,
            denied_read_paths: Vec::new(),
            extra_writable_paths: Vec::new(),
            binary_override: None,
            keep_user_mcp: None,
            auto_system_proxy: None,
            proxy_env_overrides: BTreeMap::new(),
            mcp_config_path: None,
            extra_env: BTreeMap::new(),
            model: None,
            reasoning_effort: None,
        };
        self.start_live_turn(&spec)
    }
}

/// Live Codex CLI driver (`docs/ade-spec.md` v2.0 §8.1).
pub struct CodexDriver {
    isolation: IsolationCapabilities,
}

impl CodexDriver {
    pub fn new(isolation: IsolationCapabilities) -> Self {
        Self { isolation }
    }

    /// Starts a live Codex turn using an already-admitted `SandboxProvider` (F-15),
    /// preventing silent tier downgrades after kernel state admission.
    pub fn start_live_turn_with_sandbox(
        &self,
        spec: &TurnStartSpec,
        sandbox: Box<dyn SandboxProvider>,
    ) -> Result<Box<dyn ActorHandler>, HarnessError> {
        if sandbox.tier() < spec.sandbox_tier {
            return Err(HarnessError::SandboxUnavailable(spec.sandbox_tier));
        }
        let bin = resolve_driver_binary_with_override(
            spec.binary_override.as_deref(),
            "ADE_CODEX_BIN",
            "codex",
        )?;
        let args = build_codex_args(spec, sandbox.tier());
        spawn_live_turn(
            "codex",
            ".codex",
            bin,
            args,
            spec,
            sandbox,
            parse_codex_json_events,
        )
    }

    pub fn start_live_turn(&self, spec: &TurnStartSpec) -> Result<Box<dyn ActorHandler>, HarnessError> {
        let sandbox = select_sandbox_strict(spec.sandbox_tier)?;
        self.start_live_turn_with_sandbox(spec, sandbox)
    }
}

impl HarnessDriver for CodexDriver {
    fn handshake(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            protocol_version: "codex-json-v1".to_string(),
            harness_name: "codex".to_string(),
            isolation: self.isolation.clone(),
            supports_steer_ack: false,
            supports_session_resume: true,
            supports_turn_correlation: true,
            cost_unit: "tokens".to_string(),
            rate_limit_scope: "account".to_string(),
        }
    }

    fn start_turn(
        &self,
        attempt_id: AttemptId,
        epoch: AttemptEpoch,
        turn_id: TurnId,
        work_dir: &Path,
        prompt: &str,
        resume: Option<&SessionRef>,
    ) -> Result<Box<dyn ActorHandler>, HarnessError> {
        let spec = TurnStartSpec {
            attempt_id,
            epoch,
            turn_id,
            work_dir: work_dir.to_path_buf(),
            prompt: prompt.to_string(),
            role: DriverRole::Coder,
            resume: resume.cloned(),
            sandbox_tier: self.isolation.tier,
            kernel_port: None,
            denied_read_paths: Vec::new(),
            extra_writable_paths: Vec::new(),
            binary_override: None,
            keep_user_mcp: None,
            auto_system_proxy: None,
            proxy_env_overrides: BTreeMap::new(),
            mcp_config_path: None,
            extra_env: BTreeMap::new(),
            model: None,
            reasoning_effort: None,
        };
        self.start_live_turn(&spec)
    }
}

/// Shared NDJSON parser for mainstream coding agent CLIs (`gemini`, `opencode`, `pi`, `cursor`).
/// Extracts session IDs, assistant messages, tool calls, and rate-limit/auth errors cleanly.
pub fn parse_generic_harness_json_line(line: &str) -> (Option<String>, Vec<ActorEvent>) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return (None, Vec::new());
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        let mut events = Vec::new();
        if let Some(rl) = classify_rate_limit_or_auth(trimmed) {
            events.push(rl);
        } else {
            events.push(ActorEvent::ProgressUpdated {
                percent: None,
                summary: format_prefixed("[assistant]", trimmed, 240),
            });
        }
        return (None, events);
    };

    let ev_type = val
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let session_id = val
        .get("session_id")
        .or_else(|| val.get("sessionId"))
        .or_else(|| val.get("sessionID"))
        .or_else(|| val.get("session").and_then(|s| s.get("id")))
        .or_else(|| {
            if ev_type == "session" {
                val.get("id")
            } else {
                None
            }
        })
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut events = Vec::new();

    if ev_type.contains("error") {
        let msg = val
            .get("error")
            .and_then(|e| e.as_str().or_else(|| e.get("message").and_then(|m| m.as_str())))
            .or_else(|| val.get("message").and_then(|m| m.as_str()))
            .unwrap_or(trimmed);
        events.push(classify_error_event(msg));
        return (session_id, events);
    }

    if ev_type.contains("tool") {
        let name = val
            .get("name")
            .or_else(|| val.get("tool_name"))
            .or_else(|| val.get("tool").and_then(|t| t.get("name")))
            .and_then(|v| v.as_str())
            .unwrap_or("tool");
        events.push(ActorEvent::ProgressUpdated {
            percent: None,
            summary: format_prefixed("[tool]", name, 240),
        });
        return (session_id, events);
    }

    let text_opt = val
        .get("text")
        .and_then(|v| v.as_str())
        .or_else(|| val.get("delta").and_then(|v| v.as_str()))
        .or_else(|| {
            val.get("content")
                .and_then(|v| v.as_str())
                .or_else(|| val.get("part").and_then(|p| p.get("text")).and_then(|v| v.as_str()))
        })
        .or_else(|| {
            val.get("message").and_then(|m| {
                m.as_str()
                    .or_else(|| m.get("text").and_then(|v| v.as_str()))
                    .or_else(|| {
                        m.get("content")
                            .and_then(|c| c.as_array())
                            .and_then(|arr| {
                                arr.iter()
                                    .find_map(|item| item.get("text").and_then(|t| t.as_str()))
                            })
                    })
            })
        });

    if let Some(txt) = text_opt {
        if !txt.trim().is_empty() {
            events.push(ActorEvent::ProgressUpdated {
                percent: None,
                summary: format_prefixed("[assistant]", txt, 240),
            });
        }
    }

    (session_id, events)
}

pub fn build_gemini_args(spec: &TurnStartSpec) -> Vec<String> {
    let mut args = vec![
        "-p".to_string(),
        spec.prompt.clone(),
        "--output-format".to_string(),
        "stream-json".to_string(),
    ];
    if let Some(m) = sanitize_model_arg(spec.model.as_deref()) {
        args.push("--model".to_string());
        args.push(m);
    }
    if let Some(ref s) = spec.resume {
        if s.harness == "gemini" && !s.session_id.trim().is_empty() {
            args.push("--resume".to_string());
            args.push(s.session_id.clone());
        }
    }
    if spec.role == DriverRole::Coder {
        args.push("--yolo".to_string());
    }
    args
}

pub fn build_opencode_args(spec: &TurnStartSpec) -> Vec<String> {
    let mut args = vec![
        "run".to_string(),
        "--format".to_string(),
        "json".to_string(),
    ];
    if let Some(m) = sanitize_model_arg(spec.model.as_deref()) {
        args.push("--model".to_string());
        args.push(m);
    }
    if let Some(ref s) = spec.resume {
        if s.harness == "opencode" && !s.session_id.trim().is_empty() {
            args.push("--session".to_string());
            args.push(s.session_id.clone());
        }
    }
    if spec.role == DriverRole::Coder {
        args.push("--auto".to_string());
    }
    if spec.prompt.starts_with('-') {
        args.push("--".to_string());
    }
    args.push(spec.prompt.clone());
    args
}

pub fn build_pi_args(spec: &TurnStartSpec) -> Vec<String> {
    let mut args = vec![
        "-p".to_string(),
        "--mode".to_string(),
        "json".to_string(),
    ];
    if let Some(m) = sanitize_model_arg(spec.model.as_deref()) {
        args.push("--model".to_string());
        args.push(m);
    }
    if let Some(ref s) = spec.resume {
        if s.harness == "pi" && !s.session_id.trim().is_empty() {
            args.push("--session".to_string());
            args.push(s.session_id.clone());
        }
    }
    if spec.role == DriverRole::ReviewerReadOnly {
        args.push("--tools".to_string());
        args.push("read".to_string());
    }
    if spec.prompt.starts_with('-') {
        args.push("--".to_string());
    }
    args.push(spec.prompt.clone());
    args
}

pub fn build_cursor_args(spec: &TurnStartSpec) -> Vec<String> {
    let mut args = vec![
        "-p".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
    ];
    if let Some(m) = sanitize_model_arg(spec.model.as_deref()) {
        args.push("--model".to_string());
        args.push(m);
    }
    if let Some(ref s) = spec.resume {
        if s.harness == "cursor" && !s.session_id.trim().is_empty() {
            args.push("--resume".to_string());
            args.push(s.session_id.clone());
        }
    }
    if spec.prompt.starts_with('-') {
        args.push("--".to_string());
    }
    args.push(spec.prompt.clone());
    args
}

macro_rules! define_generic_cli_driver {
    ($name:ident, $harness:literal, $dot_dir:literal, $env_var:literal, $bin:literal, $proto:literal, $builder:ident) => {
        pub struct $name {
            isolation: IsolationCapabilities,
        }

        impl $name {
            pub fn new(isolation: IsolationCapabilities) -> Self {
                Self { isolation }
            }

            pub fn start_live_turn_with_sandbox(
                &self,
                spec: &TurnStartSpec,
                sandbox: Box<dyn SandboxProvider>,
            ) -> Result<Box<dyn ActorHandler>, HarnessError> {
                if sandbox.tier() < spec.sandbox_tier {
                    return Err(HarnessError::SandboxUnavailable(spec.sandbox_tier));
                }
                let bin = resolve_driver_binary_with_override(
                    spec.binary_override.as_deref(),
                    $env_var,
                    $bin,
                )?;
                let args = $builder(spec);
                spawn_live_turn(
                    $harness,
                    $dot_dir,
                    bin,
                    args,
                    spec,
                    sandbox,
                    parse_generic_harness_json_line,
                )
            }

            pub fn start_live_turn(
                &self,
                spec: &TurnStartSpec,
            ) -> Result<Box<dyn ActorHandler>, HarnessError> {
                let sandbox = select_sandbox_strict(spec.sandbox_tier)?;
                self.start_live_turn_with_sandbox(spec, sandbox)
            }
        }

        impl HarnessDriver for $name {
            fn handshake(&self) -> HarnessCapabilities {
                HarnessCapabilities {
                    protocol_version: $proto.to_string(),
                    harness_name: $harness.to_string(),
                    isolation: self.isolation.clone(),
                    supports_steer_ack: false,
                    supports_session_resume: true,
                    supports_turn_correlation: true,
                    cost_unit: "tokens".to_string(),
                    rate_limit_scope: "account".to_string(),
                }
            }

            fn start_turn(
                &self,
                attempt_id: AttemptId,
                epoch: AttemptEpoch,
                turn_id: TurnId,
                work_dir: &Path,
                prompt: &str,
                resume: Option<&SessionRef>,
            ) -> Result<Box<dyn ActorHandler>, HarnessError> {
                let spec = TurnStartSpec {
                    attempt_id,
                    epoch,
                    turn_id,
                    work_dir: work_dir.to_path_buf(),
                    prompt: prompt.to_string(),
                    role: DriverRole::Coder,
                    resume: resume.cloned(),
                    sandbox_tier: self.isolation.tier,
                    kernel_port: None,
                    denied_read_paths: Vec::new(),
                    extra_writable_paths: Vec::new(),
                    binary_override: None,
                    keep_user_mcp: None,
                    auto_system_proxy: None,
                    proxy_env_overrides: BTreeMap::new(),
            mcp_config_path: None,
            extra_env: BTreeMap::new(),
            model: None,
            reasoning_effort: None,
                };
                self.start_live_turn(&spec)
            }
        }
    };
}

define_generic_cli_driver!(
    GeminiDriver,
    "gemini",
    ".gemini",
    "ADE_GEMINI_BIN",
    "gemini",
    "gemini-stream-json-v1",
    build_gemini_args
);
define_generic_cli_driver!(
    OpenCodeDriver,
    "opencode",
    ".opencode",
    "ADE_OPENCODE_BIN",
    "opencode",
    "opencode-json-v1",
    build_opencode_args
);
define_generic_cli_driver!(
    PiDriver,
    "pi",
    ".pi",
    "ADE_PI_BIN",
    "pi",
    "pi-json-v1",
    build_pi_args
);
define_generic_cli_driver!(
    CursorDriver,
    "cursor",
    ".cursor",
    "ADE_CURSOR_BIN",
    "cursor-agent",
    "cursor-stream-json-v1",
    build_cursor_args
);

/// Deterministic scripted driver for integration and adversarial tests.
pub struct MockScriptedDriver {
    isolation: IsolationCapabilities,
    events: Arc<Mutex<VecDeque<ActorEvent>>>,
}

impl MockScriptedDriver {
    pub fn new(isolation: IsolationCapabilities, scripted: Vec<ActorEvent>) -> Self {
        Self {
            isolation,
            events: Arc::new(Mutex::new(scripted.into())),
        }
    }
}

struct MockHandler {
    attempt_id: AttemptId,
    epoch: AttemptEpoch,
    turn_id: TurnId,
    driver_instance_id: u64,
    next_seq: u64,
    events: Arc<Mutex<VecDeque<ActorEvent>>>,
    queued_steers: Vec<(u64, String)>,
}

impl ActorHandler for MockHandler {
    fn poll_domain_event(&mut self) -> Option<ActorEventEnvelope> {
        let payload = self.events.lock().ok()?.pop_front()?;
        let seq = self.next_seq;
        self.next_seq += 1;
        Some(ActorEventEnvelope {
            attempt_id: self.attempt_id,
            attempt_epoch: self.epoch,
            turn_id: self.turn_id,
            driver_instance_id: self.driver_instance_id,
            source_seq: seq,
            caused_by_command: None,
            applied_command_seq: None,
            payload,
        })
    }

    fn send_steer(&mut self, command_seq: u64, instruction: &str) -> Result<SteerOutcome, HarnessError> {
        self.queued_steers.push((command_seq, instruction.to_string()));
        Ok(SteerOutcome::QueuedForNextTurn { command_seq })
    }

    fn cancel_turn(&mut self) -> Result<(), HarnessError> {
        if let Ok(mut q) = self.events.lock() {
            q.clear();
        }
        Ok(())
    }

    fn session_ref(&self) -> Option<SessionRef> {
        Some(SessionRef {
            harness: "mock".to_string(),
            cli_version: "0.1.0".to_string(),
            session_id: format!("mock-{}-{}", self.attempt_id.0, self.epoch.0),
            last_turn: self.turn_id,
        })
    }

    fn driver_instance_id(&self) -> u64 {
        self.driver_instance_id
    }
}

impl HarnessDriver for MockScriptedDriver {
    fn handshake(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            protocol_version: "mock-v1".to_string(),
            harness_name: "mock".to_string(),
            isolation: self.isolation.clone(),
            supports_steer_ack: false,
            supports_session_resume: true,
            supports_turn_correlation: true,
            cost_unit: "units".to_string(),
            rate_limit_scope: "none".to_string(),
        }
    }

    fn start_turn(
        &self,
        attempt_id: AttemptId,
        epoch: AttemptEpoch,
        turn_id: TurnId,
        _work_dir: &Path,
        _prompt: &str,
        _resume: Option<&SessionRef>,
    ) -> Result<Box<dyn ActorHandler>, HarnessError> {
        Ok(Box::new(MockHandler {
            attempt_id,
            epoch,
            turn_id,
            driver_instance_id: allocate_driver_instance_id(),
            next_seq: 1,
            events: Arc::clone(&self.events),
            queued_steers: Vec::new(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_spec(role: DriverRole, resume: Option<SessionRef>) -> TurnStartSpec {
        TurnStartSpec {
            attempt_id: AttemptId(1),
            epoch: AttemptEpoch(1),
            turn_id: TurnId(1),
            work_dir: PathBuf::from("/tmp/ws"),
            prompt: "check code".to_string(),
            role,
            resume,
            sandbox_tier: SandboxTier::LocalTrusted,
            kernel_port: None,
            denied_read_paths: vec![],
            extra_writable_paths: vec![],
            binary_override: None,
            keep_user_mcp: None,
            auto_system_proxy: None,
            proxy_env_overrides: BTreeMap::new(),
            mcp_config_path: None,
            extra_env: BTreeMap::new(),
            model: None,
            reasoning_effort: None,
        }
    }

    #[test]
    fn claude_args_inner_is_env_independent_and_sets_nested_sandbox_disable() {
        let coder = sample_spec(DriverRole::Coder, None);
        let t0 = build_claude_args_inner(&coder, SandboxTier::LocalTrusted, false);
        assert!(t0.windows(2).any(|w| w == ["--permission-mode", "acceptEdits"]));
        assert!(t0.contains(&"--strict-mcp-config".to_string()));
        assert!(!t0.contains(&"--settings".to_string()));

        let t1 = build_claude_args_inner(&coder, SandboxTier::NativeLightweight, false);
        assert!(t1.windows(2).any(|w| w == ["--permission-mode", "bypassPermissions"]));
        assert!(t1.windows(2).any(|w| w == ["--settings", r#"{"sandbox":{"enabled":false}}"#]));
        assert!(t1.contains(&"--strict-mcp-config".to_string()));

        let keep_mcp = build_claude_args_inner(&coder, SandboxTier::NativeLightweight, true);
        assert!(!keep_mcp.contains(&"--strict-mcp-config".to_string()));

        let reviewer = sample_spec(DriverRole::ReviewerReadOnly, None);
        let ro_t1 = build_claude_args_inner(&reviewer, SandboxTier::NativeLightweight, false);
        assert!(ro_t1.windows(2).any(|w| w == ["--permission-mode", "plan"]));
        assert!(ro_t1.windows(2).any(|w| w == ["--settings", r#"{"sandbox":{"enabled":false}}"#]));
    }

    #[test]
    fn codex_args_inner_enforces_tier_and_readonly_invariants() {
        let resume = Some(SessionRef {
            harness: "codex".to_string(),
            cli_version: "stream-v1".to_string(),
            session_id: "thr-1".to_string(),
            last_turn: TurnId(1),
        });

        let ro_fresh = sample_spec(DriverRole::ReviewerReadOnly, None);
        let ro_t0 = build_codex_args_inner(&ro_fresh, SandboxTier::LocalTrusted, false);
        assert!(ro_t0.windows(2).any(|w| w == ["--sandbox", "read-only"]));
        assert!(ro_t0.contains(&"--ignore-user-config".to_string()));

        let ro_t1 = build_codex_args_inner(&ro_fresh, SandboxTier::NativeLightweight, false);
        assert!(ro_t1.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));
        assert!(!ro_t1.contains(&"--sandbox".to_string()));

        // Tier 0 ReviewerReadOnly + resume falls back to fresh exec --sandbox read-only (F-06)
        let ro_resume = sample_spec(DriverRole::ReviewerReadOnly, resume.clone());
        let ro_res_t0 = build_codex_args_inner(&ro_resume, SandboxTier::LocalTrusted, false);
        assert_eq!(ro_res_t0.first().map(String::as_str), Some("exec"));
        assert_ne!(ro_res_t0.get(1).map(String::as_str), Some("resume"));
        assert!(ro_res_t0.windows(2).any(|w| w == ["--sandbox", "read-only"]));
        assert!(!ro_res_t0.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));

        // Tier 1 ReviewerReadOnly + resume uses bypass because outer Seatbelt enforces read_only_cwd
        let ro_res_t1 = build_codex_args_inner(&ro_resume, SandboxTier::NativeLightweight, false);
        assert_eq!(ro_res_t1.get(1).map(String::as_str), Some("resume"));
        assert!(ro_res_t1.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));
        assert!(!ro_res_t1.contains(&"--sandbox".to_string()));

        // Tier 0 keep_user_config toggle
        let coder_keep = build_codex_args_inner(&sample_spec(DriverRole::Coder, resume), SandboxTier::LocalTrusted, true);
        assert!(!coder_keep.contains(&"--ignore-user-config".to_string()));
        assert!(!coder_keep.contains(&"--sandbox".to_string()));
        assert!(!coder_keep.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));
    }

    #[test]
    fn turn_command_spec_sets_read_only_cwd_and_keeps_cli_runtime_paths() {
        let reviewer = sample_spec(DriverRole::ReviewerReadOnly, None);
        let cmd = build_turn_command_spec("codex".to_string(), vec![], ".codex", &reviewer);
        assert!(cmd.read_only_cwd);
        assert!(!cmd.writable_paths.contains(&reviewer.work_dir));
        assert!(cmd.auto_system_proxy, "default auto_system_proxy should be true");
        assert!(cmd.proxy_env_overrides.is_empty());

        let mut coder = sample_spec(DriverRole::Coder, None);
        coder.auto_system_proxy = Some(false);
        coder
            .proxy_env_overrides
            .insert("HTTP_PROXY".to_string(), "http://127.0.0.1:7890".to_string());
        let cmd_coder = build_turn_command_spec("codex".to_string(), vec![], ".codex", &coder);
        assert!(!cmd_coder.read_only_cwd);
        assert!(cmd_coder.writable_paths.contains(&coder.work_dir));
        assert!(!cmd_coder.auto_system_proxy);
        assert_eq!(
            cmd_coder.proxy_env_overrides.get("HTTP_PROXY").map(String::as_str),
            Some("http://127.0.0.1:7890")
        );
    }

    #[test]
    fn keep_user_mcp_per_turn_override_controls_claude_and_codex_args() {
        let mut keep_true = sample_spec(DriverRole::Coder, None);
        keep_true.keep_user_mcp = Some(true);
        let claude_keep = build_claude_args_with_tier(&keep_true, SandboxTier::NativeLightweight);
        assert!(!claude_keep.contains(&"--strict-mcp-config".to_string()));
        let codex_keep = build_codex_args(&keep_true, SandboxTier::NativeLightweight);
        assert!(!codex_keep.contains(&"--ignore-user-config".to_string()));

        let mut keep_false = sample_spec(DriverRole::Coder, None);
        keep_false.keep_user_mcp = Some(false);
        let claude_strict = build_claude_args_with_tier(&keep_false, SandboxTier::NativeLightweight);
        assert!(claude_strict.contains(&"--strict-mcp-config".to_string()));
        let codex_strict = build_codex_args(&keep_false, SandboxTier::NativeLightweight);
        assert!(codex_strict.contains(&"--ignore-user-config".to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn resolve_driver_binary_respects_binary_override_and_rejects_relative_paths() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::TempDir::new().unwrap();
        let ok_bin = tmp.path().join("custom-cli");
        std::fs::write(&ok_bin, "#!/bin/sh\nexit 0\n").unwrap();
        let mut perms = std::fs::metadata(&ok_bin).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&ok_bin, perms).unwrap();

        let non_exec = tmp.path().join("not-exec");
        std::fs::write(&non_exec, "plain text").unwrap();

        let ok_str = ok_bin.to_string_lossy().to_string();
        let expected_canon = std::fs::canonicalize(&ok_bin)
            .unwrap()
            .to_string_lossy()
            .to_string();
        let resolved = resolve_driver_binary_with_override(
            Some(&ok_str),
            "ADE_NONEXISTENT_TEST_ENV",
            "nonexistent-cli",
        )
        .expect("valid executable binary_override must succeed");
        assert_eq!(resolved, expected_canon);
        assert!(Path::new(&resolved).is_absolute());

        // Bare command name resolves to a canonical absolute path (e.g. `sh` in /bin)
        let resolved_sh = resolve_driver_binary_with_override(
            Some("sh"),
            "ADE_NONEXISTENT_TEST_ENV",
            "nonexistent-cli",
        )
        .expect("bare command name `sh` should resolve via absolute PATH");
        assert!(Path::new(&resolved_sh).is_absolute());

        // Relative paths MUST be rejected (F-03)
        for rel in [
            "./bin/claude",
            "scripts/codex",
            "../claude",
            ".",
            "..",
            "sh/",
            " sh",
            "sh ",
            "sh\n",
        ] {
            assert!(
                resolve_driver_binary_with_override(
                    Some(rel),
                    "ADE_NONEXISTENT_TEST_ENV",
                    "nonexistent-cli"
                )
                .is_err(),
                "expected relative/malformed binary_override {rel:?} to be rejected"
            );
        }

        // Empty and relative PATH/HOME entries must be ignored deterministically (F-03)
        let filtered = cli_search_dirs_from(
            Some(std::ffi::OsStr::new(":.:./bin:rel/path:/usr/bin::/bin")),
            Some(std::ffi::OsStr::new("relative/home")),
        );
        assert_eq!(filtered, vec![PathBuf::from("/usr/bin"), PathBuf::from("/bin")]);

        let filtered_with_home = cli_search_dirs_from(
            Some(std::ffi::OsStr::new(".:/usr/bin")),
            Some(std::ffi::OsStr::new("/Users/tester")),
        );
        assert_eq!(
            filtered_with_home,
            vec![
                PathBuf::from("/usr/bin"),
                PathBuf::from("/Users/tester/.local/bin"),
            ]
        );

        let non_exec_str = non_exec.to_string_lossy().to_string();
        assert!(
            resolve_driver_binary_with_override(
                Some(&non_exec_str),
                "ADE_NONEXISTENT_TEST_ENV",
                "nonexistent-cli"
            )
            .is_err(),
            "non-executable binary_override must fail"
        );
        assert!(
            resolve_driver_binary_with_override(
                Some("/definitely/missing/binary"),
                "ADE_NONEXISTENT_TEST_ENV",
                "nonexistent-cli"
            )
            .is_err()
        );
        assert!(
            resolve_driver_binary_with_override(
                Some("bad\0bin"),
                "ADE_NONEXISTENT_TEST_ENV",
                "nonexistent-cli"
            )
            .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn canonical_executable_path_rejects_non_utf8_symlink_target() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::{symlink, PermissionsExt};

        let tmp = tempfile::TempDir::new().unwrap();
        let non_utf8_name = OsStr::from_bytes(b"cli-\xff-bin");
        let target = tmp.path().join(non_utf8_name);
        // Some filesystems (e.g. macOS APFS) reject non-UTF-8 filenames at creation;
        // if creation fails, skip cleanly while still testing on UTF-8-permissive Unix FS.
        if std::fs::write(&target, "#!/bin/sh\nexit 0\n").is_err() {
            return;
        }
        let mut perms = std::fs::metadata(&target).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&target, perms).unwrap();

        let link = tmp.path().join("utf8-link");
        symlink(&target, &link).unwrap();
        let link_str = link.to_str().unwrap();
        assert!(
            resolve_driver_binary_with_override(
                Some(link_str),
                "ADE_NONEXISTENT_TEST_ENV",
                "nonexistent-cli"
            )
            .is_err(),
            "symlink resolving to non-UTF-8 executable path must fail instead of lossy conversion"
        );
    }

    #[test]
    fn extract_verbatim_assistant_text_preserves_full_json_beyond_240_chars() {
        let long_json = serde_json::json!({
            "mode": "split_dag",
            "denoised_summary": "Implement full-stack chat dispatch and embedded work item cards",
            "rationale": "Cross-domain backend and frontend feature requires ordered DAG stages so UI builds against frozen API contract.",
            "steps": [
                {"bot_id": "bot-arch", "action": "create_work_item", "title": "Backend API", "prompt": "Build /api/v1/chat endpoints with dirfd persistence", "depends_on_steps": []},
                {"bot_id": "bot-ui", "action": "create_work_item", "title": "Frontend Chat", "prompt": "Build ChatView and GroupDialog", "depends_on_steps": [0]}
            ]
        })
        .to_string();
        assert!(long_json.len() > 350);

        let claude_line = serde_json::json!({
            "type": "assistant",
            "message": { "content": [{ "type": "text", "text": long_json }] }
        })
        .to_string();
        let extracted_claude = extract_verbatim_assistant_text("claude-code", &claude_line)
            .expect("claude verbatim text must be extracted");
        assert_eq!(extracted_claude, long_json);
        assert!(extracted_claude.ends_with('}'));

        let codex_line = serde_json::json!({
            "type": "item.completed",
            "item": { "type": "agent_message", "text": long_json }
        })
        .to_string();
        let extracted_codex = extract_verbatim_assistant_text("codex", &codex_line)
            .expect("codex verbatim text must be extracted");
        assert_eq!(extracted_codex, long_json);
        assert!(extracted_codex.ends_with('}'));
    }

    #[test]
    fn generic_harness_arg_builders_and_json_parser_cover_four_providers() {
        let mk_spec = |role: DriverRole, harness: &str, sid: &str| TurnStartSpec {
            attempt_id: AttemptId(1),
            epoch: AttemptEpoch(1),
            turn_id: TurnId(1),
            work_dir: PathBuf::from("/tmp/ws"),
            prompt: "refactor sidebar".to_string(),
            role,
            resume: Some(SessionRef {
                harness: harness.to_string(),
                cli_version: "stream-v1".to_string(),
                session_id: sid.to_string(),
                last_turn: TurnId(1),
            }),
            sandbox_tier: SandboxTier::NativeLightweight,
            kernel_port: None,
            denied_read_paths: Vec::new(),
            extra_writable_paths: Vec::new(),
            binary_override: None,
            keep_user_mcp: None,
            auto_system_proxy: None,
            proxy_env_overrides: BTreeMap::new(),
            mcp_config_path: None,
            extra_env: BTreeMap::new(),
            model: None,
            reasoning_effort: None,
        };

        let g_args = build_gemini_args(&mk_spec(DriverRole::Coder, "gemini", "g-123"));
        assert!(g_args.contains(&"--output-format".to_string()));
        assert!(g_args.contains(&"--resume".to_string()));
        assert!(g_args.contains(&"g-123".to_string()));
        assert!(g_args.contains(&"--yolo".to_string()));

        let o_args = build_opencode_args(&mk_spec(DriverRole::Coder, "opencode", "oc-456"));
        assert_eq!(o_args[0], "run");
        assert!(o_args.contains(&"--session".to_string()));
        assert!(o_args.contains(&"oc-456".to_string()));
        assert!(o_args.contains(&"--auto".to_string()));

        let p_args = build_pi_args(&mk_spec(DriverRole::ReviewerReadOnly, "pi", "pi-789"));
        assert!(p_args.contains(&"--mode".to_string()));
        assert!(p_args.contains(&"--session".to_string()));
        assert!(p_args.contains(&"--tools".to_string()));
        assert!(p_args.contains(&"read".to_string()));

        let c_args = build_cursor_args(&mk_spec(DriverRole::Coder, "cursor", "cur-1"));
        assert!(c_args.contains(&"--output-format".to_string()));
        assert!(c_args.contains(&"--resume".to_string()));
        assert!(c_args.contains(&"cur-1".to_string()));

        let (sid, evs) = parse_generic_harness_json_line(
            r#"{"session_id":"s-42","type":"message","text":"All checks passed"}"#,
        );
        assert_eq!(sid.as_deref(), Some("s-42"));
        assert!(matches!(
            evs.first(),
            Some(ActorEvent::ProgressUpdated { summary, .. }) if summary.contains("All checks passed")
        ));

        let (_, err_evs) =
            parse_generic_harness_json_line(r#"{"type":"error","error":{"message":"429 rate limit"}}"#);
        assert!(matches!(
            err_evs.first(),
            Some(ActorEvent::RateLimitedOrOffline { auth_expired: false, .. })
        ));
    }

    #[test]
    fn opencode_real_ndjson_and_pi_no_models_classification() {
        // Real captured `opencode run --format json "Reply with exactly OK"` output under Seatbelt.
        let oc_step_start = r#"{"type":"step_start","timestamp":1798369465705,"sessionID":"ses_d48d3bff9ffeMAkDJrlWlt7k9w","part":{"id":"prt_1","messageID":"msg_1","sessionID":"ses_d48d3bff9ffeMAkDJrlWlt7k9w","snapshot":"abc","type":"step-start"}}"#;
        let (sid1, evs1) = parse_generic_harness_json_line(oc_step_start);
        assert_eq!(sid1.as_deref(), Some("ses_d48d3bff9ffeMAkDJrlWlt7k9w"));
        assert!(evs1.is_empty());

        let oc_text = r#"{"type":"text","timestamp":1798369465757,"sessionID":"ses_d48d3bff9ffeMAkDJrlWlt7k9w","part":{"id":"prt_2","messageID":"msg_1","sessionID":"ses_d48d3bff9ffeMAkDJrlWlt7k9w","type":"text","text":"OK","time":{"start":1,"end":2}}}"#;
        let (sid2, evs2) = parse_generic_harness_json_line(oc_text);
        assert_eq!(sid2.as_deref(), Some("ses_d48d3bff9ffeMAkDJrlWlt7k9w"));
        assert!(matches!(
            evs2.first(),
            Some(ActorEvent::ProgressUpdated { summary, .. }) if summary == "[assistant] OK"
        ));
        assert_eq!(
            extract_verbatim_assistant_text("opencode", oc_text).as_deref(),
            Some("OK")
        );

        let oc_finish = r#"{"type":"step_finish","timestamp":1798369465819,"sessionID":"ses_d48d3bff9ffeMAkDJrlWlt7k9w","part":{"id":"prt_3","reason":"stop","type":"step-finish","tokens":{"total":26098}}}"#;
        let (sid3, evs3) = parse_generic_harness_json_line(oc_finish);
        assert_eq!(sid3.as_deref(), Some("ses_d48d3bff9ffeMAkDJrlWlt7k9w"));
        assert!(evs3.is_empty());

        // Real captured `pi -p --mode json` session line & stderr auth/no-models message.
        let pi_session = r#"{"type":"session","version":3,"id":"01a2b72c-86fd-7548-b796-88fd6425453a","timestamp":"2026-12-27T11:04:38.397Z","cwd":"/tmp/probe"}"#;
        let (pi_sid, pi_evs) = parse_generic_harness_json_line(pi_session);
        assert_eq!(
            pi_sid.as_deref(),
            Some("01a2b72c-86fd-7548-b796-88fd6425453a")
        );
        assert!(pi_evs.is_empty());

        let pi_stderr = "Warning: No models available. Use /login to log into a provider via OAuth or API key.";
        assert!(matches!(
            classify_rate_limit_or_auth(pi_stderr),
            Some(ActorEvent::RateLimitedOrOffline { auth_expired: true, .. })
        ));
        let pi_stderr2 = "No API key found for the selected model.";
        assert!(matches!(
            classify_rate_limit_or_auth(pi_stderr2),
            Some(ActorEvent::RateLimitedOrOffline { auth_expired: true, .. })
        ));

        // F-22: Unrelated substrings ("author", "port 4010", "line 4291") must NOT misclassify.
        assert!(classify_rate_limit_or_auth("updated author metadata on line 4010").is_none());
        assert!(classify_rate_limit_or_auth("processed 4291 records successfully").is_none());
        assert!(classify_rate_limit_or_auth("authorized request succeeded").is_none());
        assert!(matches!(
            classify_rate_limit_or_auth("HTTP 429 Too Many Requests"),
            Some(ActorEvent::RateLimitedOrOffline { auth_expired: false, .. })
        ));
        assert!(matches!(
            classify_rate_limit_or_auth("Error: 401 Unauthorized"),
            Some(ActorEvent::RateLimitedOrOffline { auth_expired: true, .. })
        ));
    }

    #[test]
    fn opencode_runtime_dirs_cover_all_four_xdg_paths() {
        let home = PathBuf::from("/Users/tester");
        let dirs = opencode_runtime_dirs(&home);
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/Users/tester/.config/opencode"),
                PathBuf::from("/Users/tester/.local/share/opencode"),
                PathBuf::from("/Users/tester/.local/state/opencode"),
                PathBuf::from("/Users/tester/.cache/opencode"),
            ]
        );
    }

    #[test]
    fn cli_builders_forward_safe_model_and_effort_and_reject_unsafe_values() {
        let mut spec = sample_spec(DriverRole::Coder, None);
        spec.model = Some("claude-opus-5-6".to_string());
        spec.reasoning_effort = Some("high".to_string());

        let claude = build_claude_args_inner(&spec, SandboxTier::NativeLightweight, false);
        assert!(claude.windows(2).any(|w| w == ["--model", "claude-opus-5-6"]));
        assert!(claude.windows(2).any(|w| w == ["--effort", "high"]));

        spec.model = Some("gpt-6.3-astra".to_string());
        spec.reasoning_effort = Some("medium".to_string());
        let codex = build_codex_args_inner(&spec, SandboxTier::NativeLightweight, false);
        assert!(codex.windows(2).any(|w| w == ["-m", "gpt-6.3-astra"]));
        assert!(codex
            .windows(2)
            .any(|w| w == ["-c", "model_reasoning_effort=\"medium\""]));

        spec.model = Some("gemini-2.5-pro".to_string());
        assert!(build_gemini_args(&spec)
            .windows(2)
            .any(|w| w == ["--model", "gemini-2.5-pro"]));
        assert!(build_opencode_args(&spec)
            .windows(2)
            .any(|w| w == ["--model", "gemini-2.5-pro"]));
        assert!(build_pi_args(&spec)
            .windows(2)
            .any(|w| w == ["--model", "gemini-2.5-pro"]));
        assert!(build_cursor_args(&spec)
            .windows(2)
            .any(|w| w == ["--model", "gemini-2.5-pro"]));

        spec.model = Some("--dangerously-skip".to_string());
        spec.reasoning_effort = Some("invalid".to_string());
        let bad = build_claude_args_inner(&spec, SandboxTier::NativeLightweight, false);
        assert!(!bad.contains(&"--model".to_string()));
        assert!(!bad.contains(&"--effort".to_string()));
        let bad_codex = build_codex_args_inner(&spec, SandboxTier::NativeLightweight, false);
        assert!(!bad_codex.contains(&"-m".to_string()));
        assert!(!bad_codex.contains(&"-c".to_string()));
    }
}
