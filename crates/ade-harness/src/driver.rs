use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ade_proto::{
    ActorEvent, ActorEventEnvelope, AttemptEpoch, AttemptId, HarnessCapabilities,
    IsolationCapabilities, ProcessState, RequestId, SandboxTier, SessionRef, TurnId,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::oneshot;

const MAX_LIVE_EVENT_QUEUE: usize = 1024;
const MAX_NDJSON_LINE_BYTES: usize = 256 * 1024;
pub const MAX_VERBATIM_ASSISTANT_BYTES: usize = 32 * 1024;
const MAX_TERMINAL_SUMMARY_BYTES: usize = 32 * 1024;
const MAX_THINKING_BLOCK_BYTES: usize = 8 * 1024;
const MAX_TOOL_BLOCK_BYTES: usize = 4 * 1024;
const MAX_ERROR_TEXT_BYTES: usize = 4 * 1024;
const MAX_UNPARSED_STDOUT_TAIL_BYTES: usize = 4 * 1024;

static NEXT_DRIVER_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

pub fn allocate_driver_instance_id() -> u64 {
    NEXT_DRIVER_INSTANCE_ID.fetch_add(1, Ordering::Relaxed)
}

use crate::limit::{is_quota_error, reset_after_ms};
use crate::sandbox::{select_sandbox_strict, CommandSpec, HarnessError, SandboxProvider};
use crate::supervisor::{ProcessIdentity, SupervisedProcess};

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
    /// Bot homes and skill directories this turn must not write (B18). Wins over every
    /// writable path.
    pub read_only_paths: Vec<PathBuf>,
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
    /// Optional reasoning effort (`off` | `low` | `medium` | `high` | `xhigh`) where supported.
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
        "xhigh" => Some("xhigh"),
        _ => None,
    }
}

fn thinking_arg(raw: Option<&str>, off: &'static str) -> Option<&'static str> {
    let value = raw?.trim();
    if value.eq_ignore_ascii_case("off") || value.eq_ignore_ascii_case("none") {
        Some(off)
    } else {
        sanitize_reasoning_effort_arg(Some(value))
    }
}

/// How much of a model's context a session fills, as its harness reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ContextSize {
    pub used: u64,
    /// Size of the whole context. `None` when the harness does not say.
    pub window: Option<u64>,
}

/// Prompt that makes Claude Code list what fills its context. It answers by itself, without a model
/// call. The session it looks at stays as it is.
pub const CLAUDE_CONTEXT_PROMPT: &str = "/context";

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
    /// What the sandbox of the running process enforces. `None` means nothing is known to be
    /// enforced.
    fn isolation(&self) -> Option<IsolationCapabilities> {
        None
    }
    /// When the harness last produced output of any kind. `None` when the handler cannot tell;
    /// only the overall turn limit applies then.
    fn last_activity(&self) -> Option<Instant> {
        None
    }
    /// Returns true ONLY when the underlying physical OS process has been confirmed stopped.
    fn is_process_stopped(&self) -> bool {
        true
    }
    /// Identity of the OS process behind this turn. `None` when the turn runs inside the host
    /// process.
    fn process_identity(&self) -> Option<ProcessIdentity> {
        None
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
    /// The last complete message of the assistant: its closing words, without earlier comments.
    fn final_message(&self) -> Option<String> {
        None
    }
    /// Tokens this turn used, taken from the structured usage report of the harness, never from
    /// text a model can write. `None` when the usage is unreported or incomplete.
    fn reported_tokens(&self) -> Option<u64> {
        None
    }
    /// How full the context was after the last model call of this turn.
    fn context_size(&self) -> Option<ContextSize> {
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
        ade_proto::os::has_program_ending(path)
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
        Some(std::ffi::OsStr::new(&crate::sandbox::effective_tool_path())),
        std::env::var_os("HOME").as_deref(),
    )
}

fn find_binary_in_search_paths(name: &str) -> Option<PathBuf> {
    cli_search_dirs()
        .into_iter()
        .flat_map(|dir| ade_proto::os::program_files(&dir, name))
        .find(|candidate| is_executable_file(candidate))
}

fn canonical_executable_path(source_label: &str, path: &Path) -> Result<String, HarnessError> {
    if !is_executable_file(path) {
        return Err(HarnessError::Driver(format!(
            "{source_label} binary is not executable or missing: {}",
            path.display()
        )));
    }
    let canonical = ade_proto::os::canonicalize(path).map_err(|e| {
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
            "{source_label} binary '{trimmed}' was not found on this computer. Install it, or set its full path in the settings"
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
            "{default_name} CLI was not found on this computer. Install it, or set its full path in the settings"
        ))
    })?;
    canonical_executable_path(default_name, &found)
}

/// Supported coding agent CLIs as `(driver id, binary override env var, default binary)`.
const CLI_PROVIDERS: &[(&str, &str, &str)] = &[
    ("claude", "ADE_CLAUDE_BIN", "claude"),
    ("codex", "ADE_CODEX_BIN", "codex"),
    ("agy", "ADE_AGY_BIN", "agy"),
    ("opencode", "ADE_OPENCODE_BIN", "opencode"),
    ("pi", "ADE_PI_BIN", "pi"),
    ("dsh", "ADE_DSH_BIN", "dsh"),
];

/// Path of the CLI of an engine, as a live turn would use it.
pub(crate) fn resolve_cli_binary(driver: &str, own: Option<&str>) -> Result<String, HarnessError> {
    if let Some(engine) = crate::engines::acp_engine(driver) {
        let env_var = format!("ADE_{}_BIN", driver.to_ascii_uppercase());
        let found = engine.bins.iter().map(|bin| resolve_driver_binary_with_override(own, &env_var, bin));
        return found.reduce(|first, next| first.or(next)).expect("an engine has a program");
    }
    let provider = CLI_PROVIDERS.iter().find(|(id, _, _)| *id == driver);
    let (_, env_var, bin) =
        provider.ok_or_else(|| HarnessError::Driver(format!("unknown engine '{driver}'")))?;
    resolve_driver_binary_with_override(own, env_var, bin)
}

/// Resolves every supported CLI exactly as a live turn would, returning `(driver id, absolute
/// path)` in canonical order. `overrides` maps driver IDs to user-configured binaries.
pub fn detect_installed_cli_paths(overrides: &BTreeMap<String, String>) -> Vec<(String, String)> {
    let known = CLI_PROVIDERS.iter().map(|(id, _, _)| *id);
    known
        .chain(crate::engines::acp_engines().iter().map(|e| e.id.as_str()))
        .filter_map(|id| {
            let path = resolve_cli_binary(id, overrides.get(id).map(String::as_str)).ok()?;
            Some((id.to_string(), path))
        })
        .collect()
}

/// Detects installed coding agent CLIs without user overrides, returning canonical driver IDs
/// (`claude`, `codex`, `agy`, `opencode`, `pi`).
pub fn detect_installed_clis() -> Vec<String> {
    detect_installed_cli_paths(&BTreeMap::new())
        .into_iter()
        .map(|(id, _)| id)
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
        || is_quota_error(msg)
        || has_word_boundary_match(&lower, "http 429")
        || has_word_boundary_match(&lower, "status 429")
        || lower.contains("status: 429")
        || lower.contains("status=429")
        || lower.contains("error 429")
        || lower.contains("code 429")
        || lower.trim() == "429";
    if is_rate_limit {
        return Some(ActorEvent::RateLimitedOrOffline {
            reason: bounded_block(msg, MAX_ERROR_TEXT_BYTES),
            retry_after_ms: reset_after_ms(msg),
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
            reason: bounded_block(msg, MAX_ERROR_TEXT_BYTES),
            retry_after_ms: None,
            auth_expired: true,
        });
    }
    None
}

pub(crate) fn classify_error_event(msg: &str) -> ActorEvent {
    classify_rate_limit_or_auth(msg).unwrap_or_else(|| ActorEvent::ClarificationNeeded {
        request_id: RequestId(0),
        question: bounded_block(msg, MAX_ERROR_TEXT_BYTES),
    })
}

/// Trims `s` and bounds it to `max_bytes`, keeping newlines and Markdown structure intact.
fn bounded_block(s: &str, max_bytes: usize) -> String {
    const MARKER: &str = "\n… [truncated]";
    let trimmed = s.trim();
    if trimmed.len() <= max_bytes {
        return trimmed.to_string();
    }
    let mut end = max_bytes.saturating_sub(MARKER.len());
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{MARKER}", &trimmed[..end])
}

/// Like [`format_prefixed`], but preserves newlines for multi-line Markdown, output, and errors.
fn format_prefixed_block(prefix: &str, body: &str, max_bytes: usize) -> String {
    let block = bounded_block(body, max_bytes);
    if block.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix} {block}")
    }
}

fn progress(summary: String) -> ActorEvent {
    ActorEvent::ProgressUpdated {
        summary,
        percent: None,
    }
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

/// Maps a finished tool call to `[tool-err]` or `[tool-out]`. Successful empty output is dropped.
fn tool_result_event(raw: &str, is_error: bool) -> Option<ActorEvent> {
    let (prefix, body) = match (is_error, raw.trim().is_empty()) {
        (true, true) => ("[tool-err]", "tool error"),
        (true, false) => ("[tool-err]", raw),
        (false, true) => return None,
        (false, false) => ("[tool-out]", raw),
    };
    Some(progress(format_prefixed_block(
        prefix,
        body,
        MAX_TOOL_BLOCK_BYTES,
    )))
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
        return parts.join("\n");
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
            // Allowlist: every other subtype (task_started, task_progress, hooks, init, ...) is
            // internal lifecycle noise.
            if subtype == "compact_boundary" {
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
                                Some(arg) => format_prefixed_block(
                                    &format!("[tool] {name}:"),
                                    arg,
                                    MAX_TOOL_BLOCK_BYTES,
                                ),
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
                                    summary: format_prefixed_block(
                                        "[thinking]",
                                        thinking,
                                        MAX_THINKING_BLOCK_BYTES,
                                    ),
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
                                    summary: format_prefixed_block(
                                        "[assistant]",
                                        text,
                                        MAX_VERBATIM_ASSISTANT_BYTES,
                                    ),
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
                    summary: format_prefixed_block(
                        "[assistant]",
                        text,
                        MAX_VERBATIM_ASSISTANT_BYTES,
                    ),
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
                    if !is_tool_result {
                        continue;
                    }
                    let raw = extract_tool_result_text(block.get("content"));
                    if let Some(ev) = tool_result_event(&raw, is_err) {
                        events.push(ev);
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
                summary: bounded_block(&result_text, MAX_TERMINAL_SUMMARY_BYTES),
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
        // Says when the quota is back. The error that follows says it in words.
        "rate_limit_event" => {
            let info = &val["rate_limit_info"];
            let refused = info["status"].as_str() == Some("rejected");
            if refused && info["isUsingOverage"].as_bool() != Some(true) {
                let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
                let wait = info["resetsAt"].as_u64().map(|at| at.saturating_sub(now) * 1000);
                events.push(ActorEvent::RateLimitedOrOffline {
                    reason: "Claude usage limit reached".to_string(),
                    retry_after_ms: wait.filter(|w| *w > 0),
                    auth_expired: false,
                });
            }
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
            return Some(joined.join("\n\n"));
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
        "item.started" => {
            let item = val.get("item");
            let item_type = item.and_then(|i| i.get("type")).and_then(|s| s.as_str());
            match (item, item_type) {
                (Some(it), Some("command_execution")) => {
                    let cmd = extract_codex_command(it);
                    Some(ActorEvent::ProgressUpdated {
                        summary: format_prefixed_block("[cmd]", &cmd, MAX_TOOL_BLOCK_BYTES),
                        percent: None,
                    })
                }
                (Some(it), Some("file_change")) => {
                    format_codex_file_change(it).map(|detail| ActorEvent::ProgressUpdated {
                        summary: format_prefixed("[file]", &detail, 1024),
                        percent: None,
                    })
                }
                (Some(it), Some("reasoning")) => {
                    extract_codex_reasoning(it).map(|text| ActorEvent::ProgressUpdated {
                        summary: format_prefixed_block(
                            "[thinking]",
                            &text,
                            MAX_THINKING_BLOCK_BYTES,
                        ),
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
                        summary: format_prefixed_block(
                            "[assistant]",
                            text,
                            MAX_VERBATIM_ASSISTANT_BYTES,
                        ),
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
                    let cmd_block =
                        format_prefixed_block("[cmd-done]", &cmd, MAX_TOOL_BLOCK_BYTES);
                    Some(ActorEvent::ProgressUpdated {
                        summary: format!("{cmd_block} {exit_str}"),
                        percent: None,
                    })
                }
                (Some(it), Some("file_change")) => {
                    let detail =
                        format_codex_file_change(it).unwrap_or_else(|| "file_change".to_string());
                    Some(ActorEvent::ProgressUpdated {
                        summary: format_prefixed("[file]", &detail, 1024),
                        percent: None,
                    })
                }
                (Some(it), Some("reasoning")) => {
                    extract_codex_reasoning(it).map(|text| ActorEvent::ProgressUpdated {
                        summary: format_prefixed_block(
                            "[thinking]",
                            &text,
                            MAX_THINKING_BLOCK_BYTES,
                        ),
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
            // Bound the text first so the usage suffix always survives.
            let bounded = bounded_block(base, MAX_TERMINAL_SUMMARY_BYTES);
            let summary = match usage_note {
                Some(note) => format!("{bounded} ({note})"),
                None => bounded,
            };
            Some(ActorEvent::TurnTerminated {
                exit_code: Some(0),
                summary,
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
    let only_context = spec.prompt == CLAUDE_CONTEXT_PROMPT;
    let mut settings = serde_json::Map::new();
    if outer_tier >= SandboxTier::NativeLightweight {
        // Prevent nested macOS Seatbelt `Exit code 71 sandbox_apply: Operation not permitted`
        // inside TOMO's outer sandbox.
        settings.insert("sandbox".to_string(), serde_json::json!({ "enabled": false }));
    }
    if only_context {
        // Hooks may take long and have nothing to do here.
        settings.insert("disableAllHooks".to_string(), true.into());
        args.push("--fork-session".to_string());
        args.push("--no-session-persistence".to_string());
    }
    if !settings.is_empty() {
        args.push("--settings".to_string());
        args.push(serde_json::Value::Object(settings).to_string());
    }
    if let Some(ref mcp_path) = spec.mcp_config_path {
        args.push("--mcp-config".to_string());
        args.push(mcp_path.to_string_lossy().to_string());
    }
    if !keep_user_mcp {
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
    // `--mcp-config` takes any number of values and would swallow a bare prompt.
    args.push("--".to_string());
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
    // Research needs current pages, not only the search cache.
    common_flags.push("--web-search".to_string());
    common_flags.push("live".to_string());
    common_flags.push("--ignore-rules".to_string());
    common_flags.push("--skip-git-repo-check".to_string());
    if let Some(m) = sanitize_model_arg(spec.model.as_deref()) {
        common_flags.push("-m".to_string());
        common_flags.push(m);
    }
    if let Some(effort) = sanitize_reasoning_effort_arg(spec.reasoning_effort.as_deref()) {
        common_flags.push("--effort".to_string());
        common_flags.push(effort.to_string());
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

/// Joins the assistant `text` blocks of a pi `message_end` payload.
fn pi_message_text(val: &serde_json::Value) -> Option<String> {
    let msg = val.get("message")?;
    if msg.get("role").and_then(|r| r.as_str()) != Some("assistant") {
        return None;
    }
    let text = match msg.get("content")? {
        serde_json::Value::String(s) => s.trim().to_string(),
        serde_json::Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
            .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

/// Extracts untruncated assistant text from a single CLI harness NDJSON line for structured
/// read-only planner consumers (F-23), preserving full JSON payloads without 240-char truncation.
pub fn extract_verbatim_assistant_text(harness_name: &str, line: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let ev_type = non_empty_str(val.get("type")).or_else(|| {
        non_empty_str(val.get("event")).filter(|_| harness_name == "agy")
    })?;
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
        // The terminal `result` carries the complete reply; `step_update` only streams deltas.
        ("agy", "result") => {
            let payload = agy_event_payload(&val, ev_type);
            if agy_result_failed(payload) || agy_result_failed(&val) {
                return None;
            }
            non_empty_str(payload.get("response"))
                .or_else(|| non_empty_str(val.get("response")))
                .map(str::to_string)
        }
        ("pi", "message_end") => pi_message_text(&val),
        _ => None,
    }
}

fn append_bounded_verbatim(buf: &mut String, chunk: &str) {
    if chunk.is_empty() || buf.len() >= MAX_VERBATIM_ASSISTANT_BYTES {
        return;
    }
    // Claude repeats its last assistant message in the terminal `result` line.
    if buf.ends_with(chunk) {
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

/// Sums the usage of a terminal CLI event (`result` or `turn.completed`). Cache reads are not
/// counted: Claude lists them separately and Codex includes them in `input_tokens`.
fn terminal_usage_tokens(line: &str) -> Option<u64> {
    let val: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let is_terminal = |key: &str| {
        matches!(
            val.get(key).and_then(|v| v.as_str()),
            Some("result" | "turn.completed")
        )
    };
    if !is_terminal("type") && !is_terminal("event") {
        return None;
    }
    let usage = val.get("usage").or_else(|| val.pointer("/result/usage"))?;
    let field = |key: &str| usage.get(key).and_then(|v| v.as_u64());
    let input = field("input_tokens")?.saturating_sub(field("cached_input_tokens").unwrap_or(0));
    Some(
        input
            .saturating_add(field("cache_creation_input_tokens").unwrap_or(0))
            .saturating_add(field("output_tokens")?),
    )
}

/// Context size in one line of a harness, taken from its last model call. `turn.completed` of Codex
/// sums up all calls, so [`codex_context_size`] reads its session file instead.
fn context_size_in(line: &str) -> Option<ContextSize> {
    let val: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let kind = val.get("type").or_else(|| val.get("event"));
    let kind = kind.or_else(|| val.pointer("/params/update/sessionUpdate"))?.as_str()?;
    let number = |v: &serde_json::Value, key: &str| v.get(key).and_then(serde_json::Value::as_u64);
    let used = match kind {
        // A subagent has a context of its own.
        "assistant" if val.get("parent_tool_use_id").is_none_or(serde_json::Value::is_null) => {
            let usage = val.pointer("/message/usage")?;
            let cached = ["cache_creation_input_tokens", "cache_read_input_tokens"];
            let cached: u64 = cached.iter().filter_map(|key| number(usage, key)).sum();
            number(usage, "input_tokens")? + cached + number(usage, "output_tokens")?
        }
        "step_update" => {
            let usage = val.pointer("/step_update/usage")?;
            number(usage, "input_tokens")? + number(usage, "output_tokens")?
        }
        "step_finish" => val.pointer("/part/tokens/total")?.as_u64()?,
        "message_end" => val.pointer("/message/usage/totalTokens")?.as_u64()?,
        "usage_update" => {
            let update = val.pointer("/params/update")?;
            let window = number(update, "size").filter(|w| *w > 0);
            return Some(ContextSize { used: number(update, "used").filter(|u| *u > 0)?, window });
        }
        _ => return None,
    };
    (used > 0).then_some(ContextSize { used, window: None })
}

/// Size of the context that Claude names with its result.
fn context_window_in(line: &str) -> Option<u64> {
    let val: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let models = val.get("modelUsage")?.as_object()?;
    // Small helper models are listed too. The one that read most is the one that talks.
    let read = |m: &serde_json::Value| -> u64 {
        ["inputTokens", "cacheReadInputTokens", "cacheCreationInputTokens"]
            .iter()
            .filter_map(|key| m.get(key).and_then(serde_json::Value::as_u64))
            .sum()
    };
    models.values().max_by_key(|m| read(m))?.get("contextWindow")?.as_u64()
}

/// Reads the last context size from the session file that Codex keeps.
fn codex_context_size(home: &Path, session_id: &str) -> Option<ContextSize> {
    fn newest_first(dir: &Path) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        let mut paths: Vec<PathBuf> = entries.map(|e| e.path()).collect();
        paths.sort();
        paths.reverse();
        paths
    }
    if session_id.is_empty() {
        return None;
    }
    let ending = format!("{session_id}.jsonl");
    let days = newest_first(&home.join("sessions"))
        .into_iter()
        .flat_map(|year| newest_first(&year))
        .flat_map(|month| newest_first(&month));
    let file = days
        .flat_map(|day| newest_first(&day))
        .find(|f| f.file_name().is_some_and(|n| n.to_string_lossy().ends_with(&ending)))?;
    let mut file = std::fs::File::open(file).ok()?;
    let len = file.metadata().ok()?.len();
    let mut tail = Vec::new();
    {
        use std::io::{Read, Seek, SeekFrom};
        file.seek(SeekFrom::Start(len.saturating_sub(512 * 1024))).ok()?;
        file.read_to_end(&mut tail).ok()?;
    }
    String::from_utf8_lossy(&tail).lines().rev().find_map(|line| {
        if !line.contains("\"token_count\"") {
            return None;
        }
        let val: serde_json::Value = serde_json::from_str(line).ok()?;
        let info = val.pointer("/payload/info")?;
        Some(ContextSize {
            used: info.pointer("/last_token_usage/total_tokens")?.as_u64()?,
            window: info.get("model_context_window").and_then(serde_json::Value::as_u64),
        })
    })
}

struct LiveActorHandler {
    context_size: Arc<Mutex<Option<ContextSize>>>,
    last_activity: Arc<Mutex<Instant>>,
    final_message: Arc<Mutex<String>>,
    process_identity: Option<ProcessIdentity>,
    reported_tokens: Arc<Mutex<Option<u64>>>,
    driver_instance_id: u64,
    events: Arc<Mutex<VecDeque<ActorEventEnvelope>>>,
    session_ref: Arc<Mutex<Option<SessionRef>>>,
    isolation: IsolationCapabilities,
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

    fn final_message(&self) -> Option<String> {
        let text = self.final_message.lock().ok()?;
        (!text.trim().is_empty()).then(|| text.clone())
    }

    fn last_activity(&self) -> Option<Instant> {
        self.last_activity.lock().ok().map(|t| *t)
    }

    fn isolation(&self) -> Option<IsolationCapabilities> {
        Some(self.isolation.clone())
    }

    fn session_ref(&self) -> Option<SessionRef> {
        self.session_ref.lock().ok()?.clone()
    }

    fn process_identity(&self) -> Option<ProcessIdentity> {
        self.process_identity.clone()
    }

    fn is_process_stopped(&self) -> bool {
        self.process_stopped.load(Ordering::SeqCst)
    }

    fn reported_tokens(&self) -> Option<u64> {
        self.reported_tokens.lock().ok().and_then(|t| *t)
    }

    fn context_size(&self) -> Option<ContextSize> {
        let session = self.session_ref()?;
        if session.harness == "codex" {
            let home = std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".codex")))?;
            return codex_context_size(&home, &session.session_id);
        }
        *self.context_size.lock().ok()?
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

/// Download caches of common toolchains. Without them an install either fails or puts a private
/// store into the worktree.
fn package_cache_dirs(home: &Path) -> Vec<PathBuf> {
    [
        ".npm",
        ".cache",
        ".bun/install/cache",
        ".cargo/registry",
        ".cargo/git",
        "go/pkg/mod",
        ".local/share/pnpm",
        ".local/share/uv",
        "Library/Caches",
        "Library/pnpm",
    ]
    .into_iter()
    .map(|rel| home.join(rel))
    .collect()
}

/// Package caches that keep Git repositories of dependencies, or mark their folders with `.git`.
pub(crate) fn caches_with_repositories() -> Vec<PathBuf> {
    let Ok(home) = std::env::var("HOME") else {
        return Vec::new();
    };
    let home = PathBuf::from(home);
    [
        ".cache/uv",
        ".cache/pip",
        ".cargo/git",
        ".local/share/uv",
        "go/pkg/mod",
        "Library/Caches/uv",
        "Library/Caches/pip",
        "Library/Caches/org.swift.swiftpm",
    ]
    .into_iter()
    .map(|rel| home.join(rel))
    .filter(|p| is_safe_home_subdir(&home, p))
    .collect()
}

/// The package caches that exist on this machine and may be written by a sandboxed turn.
pub(crate) fn writable_package_caches() -> Vec<PathBuf> {
    let Ok(home) = std::env::var("HOME") else {
        return Vec::new();
    };
    let home = PathBuf::from(home);
    package_cache_dirs(&home)
        .into_iter()
        .filter(|p| is_safe_home_subdir(&home, p))
        .collect()
}

fn is_safe_home_subdir(home: &Path, candidate: &Path) -> bool {
    let Ok(canon_home) = ade_proto::os::canonicalize(home) else {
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
    ade_proto::os::canonicalize(&cur)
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
        let mut runtime_dirs = match dot_config_dir {
            ".opencode" => opencode_runtime_dirs(&home_path),
            ".gemini" => vec![home_path.join("Library/Application Support/antigravity")],
            other => {
                let engine = crate::engines::acp_engines().iter().find(|e| e.dot_folder() == other);
                engine.map(|e| e.homes(&home_path)).unwrap_or_default()
            }
        };
        if spec.role == DriverRole::Coder {
            runtime_dirs.extend(package_cache_dirs(&home_path));
        }
        for p in runtime_dirs {
            if is_safe_home_subdir(&home_path, &p) {
                writable_paths.push(p);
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
        read_only_paths: spec.read_only_paths.clone(),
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

type StatelessLineParser = fn(&str) -> (Option<String>, Vec<ActorEvent>);

/// Maps one CLI's NDJSON stdout stream into domain events across a whole turn.
pub(crate) trait TurnStreamParser: Send {
    fn push_line(&mut self, line: &str) -> (Option<String>, Vec<ActorEvent>);
    /// Lines to write to the engine now.
    fn take_input(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// Whether the engine still waits for lines. Its stdin is closed otherwise.
    fn keeps_stdin(&self) -> bool {
        false
    }
    /// Complete messages of the assistant that `extract_verbatim_assistant_text` cannot see,
    /// because they arrived in pieces.
    fn take_messages(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// Flushes text buffered from streaming deltas once stdout closes.
    fn finish(&mut self) -> Vec<ActorEvent> {
        Vec::new()
    }
}

impl TurnStreamParser for StatelessLineParser {
    fn push_line(&mut self, line: &str) -> (Option<String>, Vec<ActorEvent>) {
        self(line)
    }
}

fn touch(at: &Mutex<Instant>) {
    if let Ok(mut t) = at.lock() {
        *t = Instant::now();
    }
}

fn append_unparsed_tail(tail: &mut String, line: &str) {
    let line = line.trim();
    if line.is_empty() || line.starts_with('{') {
        return;
    }
    if !tail.is_empty() {
        tail.push('\n');
    }
    tail.push_str(line);
    if tail.len() > MAX_UNPARSED_STDOUT_TAIL_BYTES {
        let mut cut = tail.len() - MAX_UNPARSED_STDOUT_TAIL_BYTES;
        while !tail.is_char_boundary(cut) {
            cut += 1;
        }
        tail.drain(..cut);
    }
}

/// Takes the prompt out of the arguments of an engine and returns what its stdin must get instead.
/// Windows limits a whole command line to 32,767 characters.
fn prompt_for_stdin(harness_name: &str, args: &mut Vec<String>, prompt: &str) -> Option<String> {
    if !matches!(harness_name, "claude-code" | "codex" | "opencode" | "pi" | "agy") {
        return None;
    }
    args.pop();
    if args.last().is_some_and(|a| a == "--" || (a == "-p" && harness_name == "agy")) {
        args.pop();
    }
    match harness_name {
        "codex" => args.push("-".to_string()),
        "agy" => {
            args.extend(["--input-format", "stream-json", "--print="].map(str::to_string));
            let line = serde_json::json!({ "event": "user", "message": { "role": "user", "content": prompt } });
            return Some(format!("{line}\n"));
        }
        _ => {}
    }
    Some(prompt.to_string())
}

fn spawn_live_turn(
    harness_name: &'static str,
    dot_config_dir: &str,
    program: String,
    mut args: Vec<String>,
    spec: &TurnStartSpec,
    sandbox: Box<dyn SandboxProvider>,
    mut parser: Box<dyn TurnStreamParser>,
) -> Result<Box<dyn ActorHandler>, HarnessError> {
    let rt = tokio::runtime::Handle::try_current().map_err(|_| {
        HarnessError::Driver("live harness turn requires an active tokio runtime".to_string())
    })?;

    let typed = if cfg!(windows) { prompt_for_stdin(harness_name, &mut args, &spec.prompt) } else { None };
    let cmd_spec = build_turn_command_spec(program, args, dot_config_dir, spec);
    let isolation = sandbox.enforced_for(&cmd_spec);
    let prepared = sandbox.prepare(&cmd_spec)?;
    let mut proc = SupervisedProcess::spawn(&prepared)?;
    let process_identity = proc.identity().cloned();
    // Headless CLIs would wait for the end of an open stdin.
    let mut stdin = proc.take_stdin().filter(|_| parser.keeps_stdin() || typed.is_some());

    let stdout = proc
        .take_stdout()
        .ok_or_else(|| HarnessError::Process("child stdout unavailable".to_string()))?;
    let stderr = proc.take_stderr();

    let events = Arc::new(Mutex::new(VecDeque::new()));
    let session_ref = Arc::new(Mutex::new(spec.resume.clone()));
    let verbatim_assistant = Arc::new(Mutex::new(String::new()));
    let process_stopped = Arc::new(AtomicBool::new(false));
    let (cancel_tx, mut cancel_rx) = oneshot::channel();

    let last_activity = Arc::new(Mutex::new(Instant::now()));
    let activity_bg = Arc::clone(&last_activity);
    let final_message = Arc::new(Mutex::new(String::new()));
    let final_bg = Arc::clone(&final_message);
    let reported_tokens = Arc::new(Mutex::new(None::<u64>));
    let tokens_bg = Arc::clone(&reported_tokens);
    let context_size = Arc::new(Mutex::new(None::<ContextSize>));
    let context_bg = Arc::clone(&context_size);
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
        let activity_err = Arc::clone(&activity_bg);
        let (quota_tx, mut quota_rx) = tokio::sync::mpsc::channel::<String>(1);
        let stderr_task = stderr.map(|mut err| {
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut line = Vec::new();
                let mut chunk = [0u8; 1024];
                while let Ok(n) = err.read(&mut chunk).await {
                    if n == 0 {
                        break;
                    }
                    touch(&activity_err);
                    if buf.len() < 4096 {
                        let take = (4096 - buf.len()).min(n);
                        buf.extend_from_slice(&chunk[..take]);
                    }
                    for &b in &chunk[..n] {
                        if b != b'\n' {
                            if line.len() < MAX_ERROR_TEXT_BYTES {
                                line.push(b);
                            }
                            continue;
                        }
                        let text = String::from_utf8_lossy(&line);
                        if let Some(error) = exhausted_quota(harness_name, &text) {
                            let _ = quota_tx.try_send(error);
                        }
                        line.clear();
                    }
                }
                String::from_utf8_lossy(&buf).trim().to_string()
            })
        });

        let mut reader = BufReader::new(stdout);
        let mut next_seq: u64 = 1;
        let mut deferred_terminated: Option<ActorEvent> = None;
        let mut cancelled = false;
        let mut unparsed_tail = String::new();
        let mut quota_error: Option<String> = None;
        if let (Some(pipe), Some(prompt)) = (stdin.as_mut(), &typed) {
            // A process that is gone is noticed when its output ends.
            let _ = pipe.write_all(prompt.as_bytes()).await;
        }

        loop {
            for text in parser.take_messages() {
                if let (Ok(mut all), Ok(mut last)) = (verbatim_bg.lock(), final_bg.lock()) {
                    append_bounded_verbatim(&mut all, &text);
                    last.clear();
                    append_bounded_verbatim(&mut last, &text);
                }
            }
            if let Some(pipe) = stdin.as_mut() {
                for line in parser.take_input() {
                    // A process that is gone is noticed when its output ends.
                    let _ = pipe.write_all(format!("{line}\n").as_bytes()).await;
                }
                let _ = pipe.flush().await;
            }
            if !parser.keeps_stdin() {
                stdin = None;
            }
            tokio::select! {
                Some(error) = quota_rx.recv() => {
                    quota_error = Some(error);
                    proc.terminate_and_confirm(Duration::from_millis(500)).await;
                    break;
                }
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
                            touch(&activity_bg);
                            if let Some(raw_text) =
                                extract_verbatim_assistant_text(harness_name, &line)
                            {
                                if let Ok(mut buf) = verbatim_bg.lock() {
                                    append_bounded_verbatim(&mut buf, &raw_text);
                                }
                                if let Ok(mut last) = final_bg.lock() {
                                    if harness_name != "agy" || last.is_empty() {
                                        last.clear();
                                        append_bounded_verbatim(&mut last, &raw_text);
                                    }
                                }
                            }
                            if let Some(tokens) = terminal_usage_tokens(&line) {
                                if let Ok(mut slot) = tokens_bg.lock() {
                                    *slot = Some(slot.unwrap_or(0).saturating_add(tokens));
                                }
                            }
                            if let Ok(mut slot) = context_bg.lock() {
                                if let Some(size) = context_size_in(&line) {
                                    let window = slot.and_then(|s| s.window);
                                    *slot = Some(ContextSize { window: size.window.or(window), ..size });
                                }
                                if let (Some(size), Some(window)) =
                                    (slot.as_mut(), context_window_in(&line))
                                {
                                    size.window = Some(window);
                                }
                            }
                            // Plain-text stdout is not a chat event, but it is often the only
                            // explanation when a CLI exits with an error and an empty stderr.
                            append_unparsed_tail(&mut unparsed_tail, &line);
                            let (maybe_sid, parsed_events) = parser.push_line(&line);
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
                                // The closing `result` of agy repeats every message of the turn.
                                if let ActorEvent::ProgressUpdated { summary, .. } = &ev {
                                    let said = summary.strip_prefix("[assistant]");
                                    if let (true, Some(said), Ok(mut last)) =
                                        (harness_name == "agy", said, final_bg.lock())
                                    {
                                        *last = said.trim().to_string();
                                    }
                                }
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

        for ev in parser.finish() {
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
            _ if quota_error.is_some() => quota_error.unwrap_or_default(),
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
            stderr_note
        } else if !unparsed_tail.is_empty() {
            unparsed_tail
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
        last_activity,
        final_message,
        process_identity,
        isolation,
        context_size,
        reported_tokens,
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
            Box::new(parse_claude_stream_json_events as StatelessLineParser),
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
            read_only_paths: Vec::new(),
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
        // Only the sandbox of Codex itself keeps a reviewer from writing on Windows.
        let bare = cfg!(windows) && spec.role == DriverRole::ReviewerReadOnly;
        let mut args = build_codex_args(spec, if bare { SandboxTier::LocalTrusted } else { sandbox.tier() });
        let mut spec = spec.clone();
        let servers = spec.mcp_config_path.take().and_then(|p| std::fs::read(p).ok());
        if let Some(config) = servers.and_then(|raw| serde_json::from_slice(&raw).ok()) {
            let (options, vars) = crate::mcp_hub::codex_mcp_options(&config);
            args.splice(0..0, options);
            spec.extra_env.extend(vars);
        }
        let spec = &spec;
        spawn_live_turn(
            "codex",
            ".codex",
            bin,
            args,
            spec,
            sandbox,
            Box::new(parse_codex_json_events as StatelessLineParser),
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
            read_only_paths: Vec::new(),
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

fn non_empty_str(val: Option<&serde_json::Value>) -> Option<&str> {
    val.and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Real `agy` lines wrap the payload under the event name (`{"event":"result","result":{..}}`);
/// flat `{"type":..}` lines are their own payload.
fn agy_event_payload<'a>(val: &'a serde_json::Value, ev_type: &str) -> &'a serde_json::Value {
    if non_empty_str(val.get("type")).is_some() {
        return val;
    }
    val.get(ev_type).filter(|v| v.is_object()).unwrap_or(val)
}

fn agy_result_failed(val: &serde_json::Value) -> bool {
    val.get("is_error").and_then(|b| b.as_bool()).unwrap_or(false)
        || non_empty_str(val.get("status")).is_some_and(|s| {
            let s = s.to_ascii_lowercase();
            s.contains("error") || s.contains("fail")
        })
}

/// Picks the most descriptive argument of a tool call, falling back to compact JSON.
fn summarize_generic_tool_input(input: Option<&serde_json::Value>) -> Option<String> {
    let input = input?;
    if let Some(s) = input.as_str() {
        return Some(s.trim().to_string()).filter(|s| !s.is_empty());
    }
    let obj = input.as_object().filter(|o| !o.is_empty())?;
    // Tool argument names differ per CLI in case and separators (`filePath`, `file_path`,
    // `CommandLine`), so compare them normalized.
    let find = |wanted: &str| {
        obj.iter().find_map(|(k, v)| {
            let norm: String = k
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .map(|c| c.to_ascii_lowercase())
                .collect();
            (norm == wanted).then(|| non_empty_str(Some(v))).flatten()
        })
    };
    [
        "command", "commandline", "filepath", "absolutepath", "targetfile", "path", "pattern",
        "query", "url",
    ]
    .into_iter()
    .find_map(find)
    .map(str::to_string)
    .or_else(|| Some(input.to_string()))
}

fn generic_tool_output(val: Option<&serde_json::Value>) -> String {
    match val {
        Some(serde_json::Value::Object(obj)) => ["content", "output", "text", "error", "message"]
            .into_iter()
            .map(|k| extract_tool_result_text(obj.get(k)))
            .find(|s| !s.trim().is_empty())
            .unwrap_or_default(),
        other => extract_tool_result_text(other),
    }
}

fn generic_error_text(val: &serde_json::Value) -> Option<String> {
    let err = val.get("error");
    non_empty_str(err)
        .or_else(|| non_empty_str(val.pointer("/error/message")))
        .or_else(|| non_empty_str(val.pointer("/error/data/message")))
        .or_else(|| non_empty_str(val.get("message")))
        .or_else(|| non_empty_str(val.pointer("/error/name")))
        .map(str::to_string)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeltaKind {
    Text,
    Thinking,
}

/// Stateful NDJSON parser shared by the `agy`, `opencode`, and `pi` CLIs.
///
/// These CLIs repeat themselves: streaming deltas precede the complete message, and one tool call
/// spans start/update/end events. The parser buffers deltas into whole messages and reports each
/// tool call and each tool result exactly once.
#[derive(Default)]
pub struct GenericStreamParser {
    pending: Option<(DeltaKind, String, String)>,
    started_tools: BTreeSet<String>,
    finished_tools: BTreeSet<String>,
    emitted_assistant_text: bool,
}

impl GenericStreamParser {
    fn flush_pending(&mut self, events: &mut Vec<ActorEvent>) {
        if let Some((kind, _, text)) = self.pending.take() {
            self.emit_text(kind, &text, events);
        }
    }

    fn emit_text(&mut self, kind: DeltaKind, text: &str, events: &mut Vec<ActorEvent>) {
        if text.trim().is_empty() {
            return;
        }
        events.push(progress(match kind {
            DeltaKind::Text => {
                self.emitted_assistant_text = true;
                format_prefixed_block("[assistant]", text, MAX_VERBATIM_ASSISTANT_BYTES)
            }
            DeltaKind::Thinking => {
                format_prefixed_block("[thinking]", text, MAX_THINKING_BLOCK_BYTES)
            }
        }));
    }

    fn push_delta(
        &mut self,
        kind: DeltaKind,
        step: &str,
        delta: &str,
        events: &mut Vec<ActorEvent>,
    ) {
        let same_step = self
            .pending
            .as_ref()
            .is_some_and(|(k, s, _)| *k == kind && s == step);
        if !same_step {
            self.flush_pending(events);
            self.pending = Some((kind, step.to_string(), String::new()));
        }
        if let Some((_, _, buf)) = self.pending.as_mut() {
            if buf.len() < MAX_VERBATIM_ASSISTANT_BYTES {
                buf.push_str(delta);
            }
        }
    }

    fn start_tool(
        &mut self,
        id: Option<&str>,
        name: &str,
        input: Option<&serde_json::Value>,
        events: &mut Vec<ActorEvent>,
    ) {
        if let Some(id) = id {
            if !self.started_tools.insert(id.to_string()) {
                return;
            }
        }
        events.push(progress(match summarize_generic_tool_input(input) {
            Some(arg) => {
                format_prefixed_block(&format!("[tool] {name}:"), &arg, MAX_TOOL_BLOCK_BYTES)
            }
            None => format_prefixed("[tool]", name, 240),
        }));
    }

    fn finish_tool(
        &mut self,
        id: Option<&str>,
        output: &str,
        is_error: bool,
        events: &mut Vec<ActorEvent>,
    ) {
        if let Some(id) = id {
            if !self.finished_tools.insert(id.to_string()) {
                return;
            }
        }
        events.extend(tool_result_event(output, is_error));
    }

    /// `agy` `step_update`: `text_delta` streams text, `tool_info` describes a tool call.
    fn push_agy_step(&mut self, val: &serde_json::Value, events: &mut Vec<ActorEvent>) {
        let step = val
            .get("step_index")
            .map(ToString::to_string)
            .unwrap_or_default();
        let step_type = non_empty_str(val.get("step_type"))
            .unwrap_or("")
            .to_ascii_lowercase();
        if step_type.contains("user") {
            return;
        }
        let info = val.get("tool_info").filter(|v| v.is_object());
        let tool_name = non_empty_str(val.get("tool_name")).or_else(|| {
            let info = info?;
            non_empty_str(info.get("name")).or_else(|| non_empty_str(info.get("tool_name")))
        });
        if let Some(name) = tool_name {
            self.flush_pending(events);
            let field = |keys: &[&str]| {
                info.and_then(|i| keys.iter().find_map(|k| i.get(k)))
                    .filter(|v| !v.is_null())
            };
            let id = non_empty_str(field(&["id", "call_id"]))
                .map(str::to_string)
                .unwrap_or_else(|| format!("{step}:{name}"));
            self.start_tool(
                Some(&id),
                name,
                field(&["parameters", "args", "input"]),
                events,
            );
            let error = field(&["error"]).map(|e| match e.as_str() {
                Some(s) => s.to_string(),
                None => generic_tool_output(Some(e)),
            });
            let status = non_empty_str(val.get("status"))
                .or_else(|| non_empty_str(val.get("state")))
                .unwrap_or("")
                .to_ascii_lowercase();
            if let Some(err) = error.filter(|e| !e.trim().is_empty()) {
                self.finish_tool(Some(&id), &err, true, events);
            } else {
                let output = generic_tool_output(field(&["output", "result"]));
                let failed = status.contains("error") || status.contains("fail");
                let still_running = status.contains("running")
                    || status.contains("progress")
                    || status.contains("pending")
                    || status.contains("active");
                if failed || (!still_running && !output.trim().is_empty()) {
                    self.finish_tool(Some(&id), &output, failed, events);
                }
            }
            return;
        }
        let kind = if step_type.contains("think") || step_type.contains("reason") {
            DeltaKind::Thinking
        } else {
            DeltaKind::Text
        };
        if let Some(delta) = val.get("text_delta").and_then(|v| v.as_str()) {
            self.push_delta(kind, &step, delta, events);
        }
        if let Some(delta) = val
            .get("thinking_delta")
            .or_else(|| val.get("thinking"))
            .and_then(|v| v.as_str())
        {
            self.push_delta(DeltaKind::Thinking, &step, delta, events);
        }
    }

    /// `agy` terminal `result` event.
    fn push_agy_result(&mut self, val: &serde_json::Value, events: &mut Vec<ActorEvent>) {
        self.flush_pending(events);
        let failed = agy_result_failed(val);
        let response = non_empty_str(val.get("response"))
            .or_else(|| non_empty_str(val.get("result")))
            .unwrap_or("");
        if failed {
            let msg = generic_error_text(val)
                .or_else(|| Some(response.to_string()).filter(|s| !s.is_empty()))
                .unwrap_or_else(|| "agent run failed".to_string());
            events.push(
                classify_rate_limit_or_auth(&msg).unwrap_or_else(|| ActorEvent::TurnTerminated {
                    exit_code: Some(1),
                    summary: bounded_block(&msg, MAX_TERMINAL_SUMMARY_BYTES),
                    candidate_branch: None,
                }),
            );
            return;
        }
        if !self.emitted_assistant_text {
            self.emit_text(DeltaKind::Text, response, events);
        }
        let usage = |key: &str| val.pointer(&format!("/usage/{key}")).and_then(|v| v.as_u64());
        let mut summary = if response.is_empty() {
            "turn completed".to_string()
        } else {
            bounded_block(response, MAX_TERMINAL_SUMMARY_BYTES)
        };
        if let (Some(i), Some(o)) = (usage("input_tokens"), usage("output_tokens")) {
            summary.push_str(&format!(" (in={i}, out={o})"));
        }
        events.push(ActorEvent::TurnTerminated {
            exit_code: Some(0),
            summary,
            candidate_branch: None,
        });
    }

    /// Tool lifecycle events: pi `tool_execution_*`, opencode `tool_use` with `part.state`, and
    /// flat `tool_use` / `tool_call` / `tool_result` lines.
    fn push_tool_event(
        &mut self,
        ev_type: &str,
        val: &serde_json::Value,
        events: &mut Vec<ActorEvent>,
    ) {
        self.flush_pending(events);
        let part = val.get("part");
        let state = part.and_then(|p| p.get("state"));
        let name = [
            val.get("name"),
            val.get("toolName"),
            val.get("tool_name"),
            val.get("tool"),
            val.pointer("/tool/name"),
            part.and_then(|p| p.get("tool")),
            part.and_then(|p| p.get("name")),
        ]
        .into_iter()
        .find_map(non_empty_str)
        .unwrap_or("tool");
        let id = [
            val.get("toolCallId"),
            val.get("tool_call_id"),
            val.get("call_id"),
            val.get("tool_id"),
            part.and_then(|p| p.get("callID")),
        ]
        .into_iter()
        .find_map(non_empty_str);
        let is_result = ev_type.ends_with("_end") || ev_type.contains("result");
        if ev_type.ends_with("_update") {
            return;
        }
        if !is_result {
            let input = [
                val.get("args"),
                val.get("input"),
                val.get("parameters"),
                val.get("arguments"),
                state.and_then(|s| s.get("input")),
            ]
            .into_iter()
            .flatten()
            .next();
            self.start_tool(id, name, input, events);
        }
        let status = non_empty_str(state.and_then(|s| s.get("status")))
            .or_else(|| non_empty_str(val.get("status")))
            .unwrap_or("");
        let is_error = [val.get("isError"), val.get("is_error")]
            .into_iter()
            .flatten()
            .any(|b| b.as_bool() == Some(true))
            || status == "error";
        if is_result || is_error || status == "completed" {
            let output = [
                val.get("result"),
                val.get("output"),
                val.get("content"),
                val.get("error"),
                state.and_then(|s| s.get("error")),
                state.and_then(|s| s.get("output")),
            ]
            .into_iter()
            .map(generic_tool_output)
            .find(|s| !s.trim().is_empty())
            .unwrap_or_default();
            self.finish_tool(id, &output, is_error, events);
        }
    }

    /// Complete (non-streaming) message content: a string or an array of typed blocks.
    fn push_message_content(
        &mut self,
        content: &serde_json::Value,
        events: &mut Vec<ActorEvent>,
    ) {
        if let Some(text) = content.as_str() {
            self.emit_text(DeltaKind::Text, text, events);
            return;
        }
        for block in content.as_array().into_iter().flatten() {
            let text = non_empty_str(block.get("text"));
            match block.get("type").and_then(|t| t.as_str()) {
                Some("thinking" | "reasoning") => {
                    let thinking = non_empty_str(block.get("thinking")).or(text);
                    self.emit_text(DeltaKind::Thinking, thinking.unwrap_or(""), events);
                }
                Some("text" | "output_text") | None => {
                    self.emit_text(DeltaKind::Text, text.unwrap_or(""), events);
                }
                // Tool blocks are reported by their own lifecycle events.
                _ => {}
            }
        }
    }

    pub fn push(&mut self, line: &str) -> (Option<String>, Vec<ActorEvent>) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return (None, Vec::new());
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            // Plain-text banners and progress bars are not assistant output.
            return (None, classify_rate_limit_or_auth(trimmed).into_iter().collect());
        };
        let raw_type = non_empty_str(val.get("type"))
            .or_else(|| non_empty_str(val.get("event")))
            .unwrap_or("");
        let payload = agy_event_payload(&val, raw_type);
        let ev_type = raw_type.to_ascii_lowercase();
        let session_id = [
            val.get("session_id"),
            val.get("sessionId"),
            val.get("sessionID"),
            val.get("conversation_id"),
            payload.get("conversation_id"),
            val.pointer("/session/id"),
            val.get("id").filter(|_| ev_type == "session"),
        ]
        .into_iter()
        .find_map(non_empty_str)
        .map(str::to_string);

        let mut events = Vec::new();
        self.push_value(&ev_type, payload, trimmed, &mut events);
        (session_id, events)
    }

    fn push_value(
        &mut self,
        ev_type: &str,
        val: &serde_json::Value,
        raw: &str,
        events: &mut Vec<ActorEvent>,
    ) {
        if ev_type == "step_update" {
            return self.push_agy_step(val, events);
        }
        if ev_type == "result" {
            return self.push_agy_result(val, events);
        }
        if ev_type.contains("error") {
            self.flush_pending(events);
            let msg = generic_error_text(val).unwrap_or_else(|| raw.to_string());
            events.push(classify_error_event(&msg));
            return;
        }
        if ev_type.contains("tool") {
            return self.push_tool_event(ev_type, val, events);
        }

        let role = non_empty_str(val.get("role"))
            .or_else(|| non_empty_str(val.pointer("/message/role")));
        if role.is_some_and(|r| r != "assistant" && r != "model") {
            return;
        }
        // pi echoes complete messages in `message_start`, `turn_end`, and `agent_end`;
        // `message_end` is the single authoritative copy.
        if matches!(ev_type, "message_start" | "turn_end" | "agent_end" | "init" | "session") {
            return;
        }
        if ev_type == "message_update" {
            if let Some(ev) = val.get("assistantMessageEvent") {
                let kind = match ev.get("type").and_then(|t| t.as_str()) {
                    Some("text_delta") => DeltaKind::Text,
                    Some("thinking_delta") => DeltaKind::Thinking,
                    _ => return,
                };
                let step = ev
                    .get("contentIndex")
                    .map(ToString::to_string)
                    .unwrap_or_default();
                if let Some(delta) = ev.get("delta").and_then(|d| d.as_str()) {
                    // Buffer only: `message_end` replaces the buffer with the full message, and
                    // the buffer surfaces only when the stream dies first.
                    let mut unused = Vec::new();
                    self.push_delta(kind, &step, delta, &mut unused);
                }
            }
            return;
        }
        if ev_type == "message_end" {
            self.pending = None;
            if let Some(content) = val.pointer("/message/content") {
                self.push_message_content(content, events);
            }
            let stopped_on_error =
                val.pointer("/message/stopReason").and_then(|s| s.as_str()) == Some("error");
            if let Some(err) =
                non_empty_str(val.pointer("/message/errorMessage")).filter(|_| stopped_on_error)
            {
                events.push(classify_error_event(err));
            }
            return;
        }

        let kind = if ev_type.contains("think") || ev_type.contains("reason") {
            DeltaKind::Thinking
        } else {
            DeltaKind::Text
        };
        let delta = val
            .get("delta")
            .and_then(|d| d.as_str().or_else(|| d.get("text").and_then(|t| t.as_str())));
        if let Some(delta) = delta {
            self.push_delta(kind, "", delta, events);
            return;
        }
        let text = [
            val.get("text"),
            val.get("thinking"),
            val.pointer("/part/text"),
            val.pointer("/message/text"),
            val.get("message"),
        ]
        .into_iter()
        .find_map(non_empty_str);
        if let Some(text) = text {
            self.flush_pending(events);
            self.emit_text(kind, text, events);
        } else if let Some(content) = val
            .get("content")
            .or_else(|| val.pointer("/message/content"))
        {
            self.flush_pending(events);
            self.push_message_content(content, events);
        }
    }
}

impl TurnStreamParser for GenericStreamParser {
    fn push_line(&mut self, line: &str) -> (Option<String>, Vec<ActorEvent>) {
        self.push(line)
    }

    fn finish(&mut self) -> Vec<ActorEvent> {
        let mut events = Vec::new();
        self.flush_pending(&mut events);
        events
    }
}

/// Parses a single NDJSON line in isolation. Live turns use [`GenericStreamParser`] so that
/// deltas and repeated tool events are merged across lines.
pub fn parse_generic_harness_json_line(line: &str) -> (Option<String>, Vec<ActorEvent>) {
    let mut parser = GenericStreamParser::default();
    let (session_id, mut events) = parser.push(line);
    events.extend(parser.finish());
    (session_id, events)
}

/// Split only known legacy presets, preserving custom IDs ending in an effort name.
pub fn split_legacy_agy_model(model: &str) -> Option<(&str, &str)> {
    let (base, suffix) = model.rsplit_once('-')?;
    match (base, suffix) {
        (
            "gemini-4-neon" | "gemini-4-carbon" | "gemini-helium" | "gemini-4-hydrogen",
            "low" | "medium" | "high" | "xhigh",
        ) => Some((base, suffix)),
        _ => None,
    }
}

/// Builds CLI arguments for `agy` (Antigravity CLI) print mode.
pub fn build_agy_args(spec: &TurnStartSpec) -> Vec<String> {
    let mode = match spec.role {
        DriverRole::ReviewerReadOnly => "plan",
        DriverRole::Coder => "accept-edits",
    };
    let mut args = vec![
        // A shared server would run tools outside this process tree and escape the sandbox.
        "--no-server".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--mode".to_string(),
        mode.to_string(),
    ];
    if spec.role == DriverRole::Coder && spec.sandbox_tier >= SandboxTier::NativeLightweight {
        // Same rule as Claude and Codex: the outer Seatbelt confines the turn, and headless mode
        // has nobody to answer a permission prompt.
        args.push("--dangerously-skip-permissions".to_string());
        // A second Seatbelt inside this one makes every command fail with exit code 71.
        args.push("--settings".to_string());
        args.push(r#"{"enableTerminalSandbox":false}"#.to_string());
    }
    let model = sanitize_model_arg(spec.model.as_deref());
    let (model, suffix) = match model.as_deref().and_then(split_legacy_agy_model) {
        Some((base, suffix)) => (Some(base), Some(suffix)),
        None => (model.as_deref(), None),
    };
    let effort = spec
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(suffix);
    if let Some(m) = model {
        args.push("--model".to_string());
        args.push(m.to_string());
    }
    let effort = match (model, thinking_arg(effort, "none")) {
        (Some(m), _) if m.starts_with("gemini-pro-orchestrator") => None,
        (Some("gemini-4-carbon"), Some("xhigh")) => Some("high"),
        (_, level) => level,
    };
    if let Some(effort) = effort {
        args.push("--effort".to_string());
        args.push(effort.to_string());
    }
    if let Some(ref s) = spec.resume {
        let sid = s.session_id.trim();
        if s.harness == "agy" && !sid.is_empty() && !sid.starts_with('-') {
            args.push("--resume".to_string());
            args.push(sid.to_string());
        }
    }
    // `-p` takes the prompt as its value, so it must come last; `=` keeps a prompt that starts
    // with `-` from being read as another flag.
    if spec.prompt.starts_with('-') {
        args.push(format!("--print={}", spec.prompt));
    } else {
        args.push("-p".to_string());
        args.push(spec.prompt.clone());
    }
    args
}

/// opencode retries without a word when the quota of the account is used up. Its log line is the
/// only sign, so the turn can end at once instead of waiting for the idle limit.
fn exhausted_quota(harness: &str, log_line: &str) -> Option<String> {
    let relevant = harness == "opencode"
        && log_line.contains("small=false")
        && log_line.contains("usage limit reached");
    let (_, error) = log_line.split_once("error.error=").filter(|_| relevant)?;
    Some(error.trim().trim_matches('"').to_string())
}

pub fn build_opencode_args(spec: &TurnStartSpec) -> Vec<String> {
    let mut args = vec![
        "run".to_string(),
        "--format".to_string(),
        "json".to_string(),
        // Errors only reach the log: see `exhausted_quota`.
        "--print-logs".to_string(),
        "--log-level".to_string(),
        "ERROR".to_string(),
    ];
    if let Some(m) = sanitize_model_arg(spec.model.as_deref()) {
        args.push("--model".to_string());
        args.push(m);
    }
    if let Some(effort) = sanitize_reasoning_effort_arg(spec.reasoning_effort.as_deref()) {
        args.push("--variant".to_string());
        args.push(effort.to_string());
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
    if let Some(effort) = thinking_arg(spec.reasoning_effort.as_deref(), "off") {
        args.push("--thinking".to_string());
        args.push(effort.to_string());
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
                    Box::new(GenericStreamParser::default()),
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
                    read_only_paths: Vec::new(),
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

/// Starts a turn of a CLI engine by its driver ID.
pub fn start_cli_turn(
    driver: &str,
    isolation: IsolationCapabilities,
    spec: &TurnStartSpec,
    sandbox: Box<dyn SandboxProvider>,
) -> Result<Box<dyn ActorHandler>, HarnessError> {
    match driver {
        "claude" => ClaudeCodeDriver::new(isolation).start_live_turn_with_sandbox(spec, sandbox),
        "codex" => CodexDriver::new(isolation).start_live_turn_with_sandbox(spec, sandbox),
        "agy" => AgyDriver::new(isolation).start_live_turn_with_sandbox(spec, sandbox),
        "opencode" => OpenCodeDriver::new(isolation).start_live_turn_with_sandbox(spec, sandbox),
        "pi" => PiDriver::new(isolation).start_live_turn_with_sandbox(spec, sandbox),
        "dsh" => start_dsh_turn(spec, sandbox),
        other => match crate::engines::acp_engine(other) {
            Some(engine) => {
                let bin = resolve_cli_binary(other, spec.binary_override.as_deref())?;
                let extras = crate::acp::Extras { auth: &engine.auth, login: &engine.login, ..Default::default() };
                start_acp_turn(&engine.id, &engine.dot_folder(), bin, engine.args.clone(), extras, spec, sandbox)
            }
            None => Err(HarnessError::Driver(format!("unsupported driver '{other}'"))),
        },
    }
}

pub(crate) const DSH_ARGS: [&str; 2] = ["--profile", "acp"];

fn start_dsh_turn(
    spec: &TurnStartSpec,
    sandbox: Box<dyn SandboxProvider>,
) -> Result<Box<dyn ActorHandler>, HarnessError> {
    let bin = resolve_driver_binary_with_override(spec.binary_override.as_deref(), "ADE_DSH_BIN", "dsh")?;
    let mut spec = spec.clone();
    // Its own sandbox cannot start inside the one of TOMO, which sets the limits here.
    spec.extra_env.insert("DSH_PERMISSION_MODE".to_string(), "danger-full-access".to_string());
    let args = DSH_ARGS.map(str::to_string).to_vec();
    start_acp_turn("dsh", ".dsh", bin, args, crate::acp::Extras::default(), &spec, sandbox)
}

/// One turn of an engine that speaks the Agent Client Protocol.
fn start_acp_turn(
    harness: &'static str,
    dot_folder: &str,
    bin: String,
    args: Vec<String>,
    mut extras: crate::acp::Extras,
    spec: &TurnStartSpec,
    sandbox: Box<dyn SandboxProvider>,
) -> Result<Box<dyn ActorHandler>, HarnessError> {
    if sandbox.tier() < spec.sandbox_tier {
        return Err(HarnessError::SandboxUnavailable(spec.sandbox_tier));
    }
    let servers = spec.mcp_config_path.as_ref().and_then(|p| std::fs::read(p).ok());
    extras.servers = servers.and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
    let resume = spec.resume.as_ref().filter(|s| s.harness == harness && !s.session_id.trim().is_empty());
    let turn = crate::acp::AcpTurn::new(
        spec.work_dir.to_string_lossy().into_owned(),
        spec.prompt.clone(),
        resume.map(|s| s.session_id.clone()),
        spec.model.clone().filter(|m| !m.trim().is_empty()),
        spec.reasoning_effort.clone().filter(|e| !e.trim().is_empty()),
        extras,
    );
    spawn_live_turn(harness, dot_folder, bin, args, spec, sandbox, Box::new(turn))
}

define_generic_cli_driver!(
    AgyDriver,
    "agy",
    ".gemini",
    "ADE_AGY_BIN",
    "agy",
    "agy-stream-json-v1",
    build_agy_args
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

    #[test]
    fn usage_comes_only_from_terminal_events_with_complete_usage() {
        let tokens = terminal_usage_tokens;
        assert_eq!(
            tokens(r#"{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":60,"output_tokens":9}}"#),
            Some(49)
        );
        assert_eq!(
            tokens(r#"{"type":"result","usage":{"input_tokens":3,"cache_creation_input_tokens":4,"cache_read_input_tokens":500,"output_tokens":5}}"#),
            Some(12)
        );
        assert_eq!(
            tokens(r#"{"event":"result","result":{"usage":{"input_tokens":5,"output_tokens":6}}}"#),
            Some(11)
        );
        for unreported in [
            r#"{"type":"result","result":"done (in=0, out=0)"}"#,
            r#"{"type":"result","usage":{"input_tokens":5}}"#,
            r#"{"type":"assistant","usage":{"input_tokens":0,"output_tokens":0}}"#,
            "done (in=0, out=0)",
        ] {
            assert_eq!(tokens(unreported), None, "{unreported}");
        }
    }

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
            read_only_paths: Vec::new(),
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
    fn a_prompt_moves_from_the_arguments_to_stdin() {
        let args = |list: &[&str]| list.iter().map(|a| (*a).to_string()).collect::<Vec<_>>();
        for (engine, before, after) in [
            ("claude-code", args(&["-p", "--", "- hi"]), args(&["-p"])),
            ("codex", args(&["exec", "--json", "--", "- hi"]), args(&["exec", "--json", "-"])),
            ("codex", args(&["exec", "resume", "id", "- hi"]), args(&["exec", "resume", "id", "-"])),
            ("opencode", args(&["run", "--auto", "- hi"]), args(&["run", "--auto"])),
            ("pi", args(&["-p", "--mode", "json", "--", "- hi"]), args(&["-p", "--mode", "json"])),
        ] {
            let mut list = before;
            assert_eq!(prompt_for_stdin(engine, &mut list, "- hi").as_deref(), Some("- hi"));
            assert_eq!(list, after, "{engine}");
        }
        for mut list in [args(&["--no-server", "-p", "a\nb"]), args(&["--no-server", "--print=a\nb"])] {
            let line = prompt_for_stdin("agy", &mut list, "a\nb").unwrap();
            assert_eq!(list, ["--no-server", "--input-format", "stream-json", "--print="]);
            assert_eq!(line.lines().count(), 1);
            assert!(line.contains(r#""content":"a\nb""#));
        }
        assert_eq!(prompt_for_stdin("dsh", &mut args(&["acp"]), "x"), None);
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
        let expected_canon = ade_proto::os::canonicalize(&ok_bin)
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
    fn generic_harness_arg_builders_and_json_parser_cover_three_providers() {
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
            read_only_paths: Vec::new(),
            binary_override: None,
            keep_user_mcp: None,
            auto_system_proxy: None,
            proxy_env_overrides: BTreeMap::new(),
            mcp_config_path: None,
            extra_env: BTreeMap::new(),
            model: None,
            reasoning_effort: None,
        };

        // Looking at the context leaves the session alone.
        let mut look = mk_spec(DriverRole::Coder, "claude", "s1");
        assert!(!build_claude_args(&look).contains(&"--fork-session".to_string()));
        look.prompt = CLAUDE_CONTEXT_PROMPT.to_string();
        let args = build_claude_args(&look);
        for flag in ["--fork-session", "--no-session-persistence"] {
            assert!(args.contains(&flag.to_string()), "{args:?}");
        }
        assert!(args.iter().any(|a| a.contains("disableAllHooks")), "{args:?}");


        let mut agy_spec = mk_spec(DriverRole::Coder, "agy", "g-123");
        agy_spec.reasoning_effort = Some("off".to_string());
        assert_eq!(
            build_agy_args(&agy_spec),
            vec![
                "--no-server",
                "--output-format",
                "stream-json",
                "--mode",
                "accept-edits",
                "--dangerously-skip-permissions",
                "--settings",
                r#"{"enableTerminalSandbox":false}"#,
                "--effort",
                "none",
                "--resume",
                "g-123",
                "-p",
                "refactor sidebar",
            ]
        );
        agy_spec.role = DriverRole::ReviewerReadOnly;
        agy_spec.prompt = "--flag-like prompt".to_string();
        // A session from another harness must never be resumed.
        agy_spec.resume = mk_spec(DriverRole::Coder, "gemini", "old").resume;
        let ro_args = build_agy_args(&agy_spec);
        assert!(ro_args.windows(2).any(|w| w == ["--mode", "plan"]));
        assert!(!ro_args.contains(&"--resume".to_string()));
        assert_eq!(
            ro_args.last().map(String::as_str),
            Some("--print=--flag-like prompt")
        );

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
    fn the_context_size_is_that_of_the_last_call() {
        let used = |line: &str| context_size_in(line).map(|s| s.used);
        assert_eq!(used(r#"{"type":"assistant","parent_tool_use_id":null,"message":{"usage":{"input_tokens":2,"cache_creation_input_tokens":30,"cache_read_input_tokens":400,"output_tokens":5}}}"#), Some(437));
        assert_eq!(used(r#"{"type":"assistant","parent_tool_use_id":"x","message":{"usage":{"input_tokens":2,"output_tokens":5}}}"#), None);
        // What Claude writes by itself used no context.
        assert_eq!(used(r#"{"type":"assistant","message":{"usage":{"input_tokens":0,"output_tokens":0}}}"#), None);
        assert_eq!(used(r#"{"event":"step_update","step_update":{"usage":{"input_tokens":29875,"output_tokens":93}}}"#), Some(29968));
        assert_eq!(used(r#"{"type":"step_finish","part":{"tokens":{"total":26098}}}"#), Some(26098));
        assert_eq!(used(r#"{"type":"turn.completed","usage":{"input_tokens":9,"output_tokens":9}}"#), None);
        let models = r#"{"type":"result","modelUsage":{"small":{"inputTokens":9,"contextWindow":200000},"big":{"inputTokens":1,"cacheReadInputTokens":90,"contextWindow":1000000}}}"#;
        assert_eq!(context_window_in(models), Some(1_000_000));

        let home = tempfile::tempdir().unwrap();
        let day = home.path().join("sessions/2026/12/30");
        std::fs::create_dir_all(&day).unwrap();
        let line = |used: u64| format!(r#"{{"type":"event_msg","payload":{{"type":"token_count","info":{{"last_token_usage":{{"total_tokens":{used}}},"model_context_window":258400}}}}}}"#);
        std::fs::write(day.join("rollout-2026-abc.jsonl"), format!("{}\n{}\n{{}}\n", line(5), line(16367))).unwrap();
        assert_eq!(
            codex_context_size(home.path(), "abc"),
            Some(ContextSize { used: 16367, window: Some(258_400) })
        );
        assert_eq!(codex_context_size(home.path(), "other"), None);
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
    fn opencode_quota_errors_are_found_in_its_log() {
        let line = r#"timestamp=2026-12-30T11:28:20.174Z level=ERROR message="stream error" providerID=opencode-go small=false agent=build error.error="AI_APICallError: OpenCode Go usage limit reached (monthly, resets in 7d 8h).""#;
        let error = exhausted_quota("opencode", line).unwrap();
        assert!(error.starts_with("AI_APICallError") && error.ends_with("8h)."), "{error}");
        assert!(matches!(
            classify_rate_limit_or_auth(&error),
            Some(ActorEvent::RateLimitedOrOffline { auth_expired: false, .. })
        ));
        // The title model may be another one, and other harnesses report the limit themselves.
        assert!(exhausted_quota("opencode", &line.replace("small=false", "small=true")).is_none());
        assert!(exhausted_quota("codex", line).is_none());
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
    fn agy_normalizes_legacy_models_and_applies_model_effort_limits() {
        let mut spec = sample_spec(DriverRole::Coder, None);
        for (id, effort, model, expected) in [
            ("gemini-4-neon", "xhigh", "gemini-4-neon", Some("xhigh")),
            ("gemini-4-neon", "off", "gemini-4-neon", Some("none")),
            ("gemini-4-carbon", "xhigh", "gemini-4-carbon", Some("high")),
            ("gemini-pro-orchestrator-neon", "high", "gemini-pro-orchestrator-neon", None),
            ("gemini-pro-orchestrator", "off", "gemini-pro-orchestrator", None),
            ("gemini-helium-high", "", "gemini-helium", Some("high")),
            ("gemini-4-carbon-xhigh", " ", "gemini-4-carbon", Some("high")),
            ("gemini-4-hydrogen-medium", "low", "gemini-4-hydrogen", Some("low")),
            ("custom-high", "none", "custom-high", Some("none")),
        ] {
            spec.model = Some(id.into());
            spec.reasoning_effort = (!effort.is_empty()).then(|| effort.into());
            let args = build_agy_args(&spec);
            assert!(args.windows(2).any(|w| w == ["--model", model]), "{id}");
            let levels: Vec<_> = args
                .windows(2)
                .filter(|w| w[0] == "--effort")
                .map(|w| w[1].as_str())
                .collect();
            assert_eq!(levels, expected.as_slice(), "{id}");
        }
    }

    #[test]
    fn cli_builders_forward_provider_specific_efforts() {
        let mut spec = sample_spec(DriverRole::Coder, None);
        spec.reasoning_effort = Some("xhigh".into());
        assert!(build_claude_args(&spec).windows(2).any(|w| w == ["--effort", "xhigh"]));
        let fresh = build_codex_args(&spec, SandboxTier::NativeLightweight);
        assert_eq!(fresh[0], "exec");
        assert!(fresh.windows(2).any(|w| w == ["--effort", "xhigh"]));
        spec.resume = Some(SessionRef {
            harness: "codex".into(),
            cli_version: "stream-v1".into(),
            session_id: "thr-1".into(),
            last_turn: TurnId(1),
        });
        let resumed = build_codex_args(&spec, SandboxTier::NativeLightweight);
        assert_eq!(&resumed[..2], ["exec", "resume"]);
        assert!(resumed.windows(2).any(|w| w == ["--effort", "xhigh"]));

        spec.resume = None;
        spec.reasoning_effort = Some("high".into());
        assert!(build_opencode_args(&spec).windows(2).any(|w| w == ["--variant", "high"]));
        for (effort, expected) in [("off", "off"), ("none", "off"), ("xhigh", "xhigh")] {
            spec.reasoning_effort = Some(effort.into());
            assert!(build_pi_args(&spec).windows(2).any(|w| w == ["--thinking", expected]));
        }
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
        assert!(codex.windows(2).any(|w| w == ["--effort", "medium"]));

        spec.model = Some("gemini-2.5-pro".to_string());
        assert!(build_agy_args(&spec)
            .windows(2)
            .any(|w| w == ["--model", "gemini-2.5-pro"]));
        assert!(build_opencode_args(&spec)
            .windows(2)
            .any(|w| w == ["--model", "gemini-2.5-pro"]));
        assert!(build_pi_args(&spec)
            .windows(2)
            .any(|w| w == ["--model", "gemini-2.5-pro"]));

        spec.model = Some("--dangerously-skip".to_string());
        spec.reasoning_effort = Some("invalid".to_string());
        let bad = build_claude_args_inner(&spec, SandboxTier::NativeLightweight, false);
        assert!(!bad.contains(&"--model".to_string()));
        assert!(!bad.contains(&"--effort".to_string()));
        let bad_codex = build_codex_args_inner(&spec, SandboxTier::NativeLightweight, false);
        assert!(!bad_codex.contains(&"-m".to_string()));
        assert!(!bad_codex.contains(&"--effort".to_string()));
    }

    fn summaries(events: Vec<ActorEvent>) -> Vec<String> {
        events
            .into_iter()
            .map(|e| match e {
                ActorEvent::ProgressUpdated { summary, .. } => summary,
                other => format!("{other:?}"),
            })
            .collect()
    }

    fn run_stream(lines: &[&str]) -> Vec<String> {
        let mut parser = GenericStreamParser::default();
        let mut events = Vec::new();
        for line in lines {
            events.extend(parser.push(line).1);
        }
        events.extend(parser.finish());
        summaries(events)
    }

    #[test]
    fn long_markdown_and_errors_keep_newlines_beyond_240_chars() {
        let md = format!("# Plan\n\n- one\n- two\n\n```rust\n{}\n```", "let x = 1;\n".repeat(60));
        let line = serde_json::json!({
            "type": "assistant",
            "message": { "content": [{ "type": "text", "text": md }] }
        })
        .to_string();
        let (_, evs) = parse_claude_stream_json_events(&line);
        assert_eq!(summaries(evs), vec![format!("[assistant] {md}")]);

        let done = serde_json::json!({
            "type": "turn.completed",
            "summary": "x".repeat(MAX_TERMINAL_SUMMARY_BYTES * 2),
            "usage": { "input_tokens": 7, "output_tokens": 9 }
        })
        .to_string();
        let Some(ActorEvent::TurnTerminated { summary, .. }) = parse_codex_json_line(&done).1
        else {
            panic!("expected TurnTerminated");
        };
        assert!(summary.ends_with("(in=7, out=9)"), "usage suffix must survive bounding");
        assert!(summary.len() <= MAX_TERMINAL_SUMMARY_BYTES + 32);

        let err = format!("line one\n{}\nlast line", "detail ".repeat(100));
        assert!(matches!(
            classify_error_event(&err),
            ActorEvent::ClarificationNeeded { question, .. } if question == err
        ));

        // Bounding never splits a multi-byte character.
        let bounded = bounded_block(&"汉".repeat(100), 64);
        assert!(bounded.len() <= 64 && bounded.ends_with("[truncated]"));
    }

    #[test]
    fn claude_system_lifecycle_noise_is_suppressed_by_allowlist() {
        for subtype in ["task_started", "task_progress", "task_notification", "status", "future"] {
            let line = format!(r#"{{"type":"system","subtype":"{subtype}"}}"#);
            assert!(parse_claude_stream_json_events(&line).1.is_empty(), "{subtype}");
        }
    }

    #[test]
    fn verbatim_buffer_skips_repeated_terminal_result() {
        let mut buf = String::new();
        append_bounded_verbatim(&mut buf, "checking");
        append_bounded_verbatim(&mut buf, "All done.");
        append_bounded_verbatim(&mut buf, "All done.");
        assert_eq!(buf, "checking\nAll done.");
    }

    #[test]
    fn agy_stream_merges_deltas_and_reports_each_tool_once() {
        let out = run_stream(&[
            r#"{"type":"init","conversation_id":"c-1"}"#,
            r#"{"type":"step_update","step_index":0,"step_type":"user_input","text_delta":"the prompt"}"#,
            r#"{"type":"step_update","step_index":1,"step_type":"thinking","text_delta":"plan "}"#,
            r#"{"type":"step_update","step_index":1,"step_type":"thinking","text_delta":"it"}"#,
            r#"{"type":"step_update","step_index":2,"step_type":"agent_response","text_delta":"Hello\n"}"#,
            r#"{"type":"step_update","step_index":2,"step_type":"agent_response","text_delta":"world"}"#,
            r#"{"type":"step_update","step_index":3,"step_type":"tool_call","tool_name":"run_command","status":"running","tool_info":{"name":"run_command","parameters":{"CommandLine":"cargo test"}}}"#,
            r#"{"type":"step_update","step_index":3,"step_type":"tool_call","tool_name":"run_command","status":"done","tool_info":{"name":"run_command","parameters":{"CommandLine":"cargo test"},"output":"3 passed"}}"#,
            r#"{"type":"result","status":"SUCCESS","response":"Hello\nworld","usage":{"input_tokens":5,"output_tokens":6},"conversation_id":"c-1"}"#,
        ]);
        assert_eq!(
            out[..5],
            [
                "[thinking] plan it",
                "[assistant] Hello\nworld",
                "[tool] run_command: cargo test",
                "[tool-out] 3 passed",
                out[4].as_str(),
            ]
        );
        assert_eq!(out.len(), 5, "the result must not repeat the assistant text: {out:?}");
        assert!(out[4].contains("TurnTerminated") && out[4].contains("(in=5, out=6)"));

        let (sid, _) = parse_generic_harness_json_line(r#"{"type":"init","conversation_id":"c-1"}"#);
        assert_eq!(sid.as_deref(), Some("c-1"));
        assert_eq!(
            extract_verbatim_assistant_text("agy", r#"{"type":"result","response":"a\nb"}"#)
                .as_deref(),
            Some("a\nb")
        );
        let (_, failed) = parse_generic_harness_json_line(
            r#"{"type":"result","status":"ERROR","error":"model not found"}"#,
        );
        assert!(matches!(
            failed.as_slice(),
            [ActorEvent::TurnTerminated { exit_code: Some(1), summary, .. }]
                if summary == "model not found"
        ));
    }

    #[test]
    fn agy_wrapped_event_stream_extracts_text_and_session() {
        const SID: &str = "62f5f545-7a5e-4678-847b-30308f689a3d";
        let init = r#"{"event":"init","conversation_id":"62f5f545-7a5e-4678-847b-30308f689a3d","init":{"cwd":"/tmp","tools":["run_command"]}}"#;
        let active = r#"{"event":"step_update","step_update":{"conversation_id":"62f5f545-7a5e-4678-847b-30308f689a3d","step_index":2,"state":"ACTIVE","step_type":"agent_response","text_delta":"HELLO_PROBE"}}"#;
        let result = r#"{"event":"result","result":{"conversation_id":"62f5f545-7a5e-4678-847b-30308f689a3d","status":"SUCCESS","response":"HELLO_PROBE\n","duration_seconds":4.92,"num_turns":1,"usage":{"input_tokens":29875,"output_tokens":93}}}"#;
        let out = run_stream(&[
            init,
            r#"{"event":"step_update","step_update":{"conversation_id":"62f5f545-7a5e-4678-847b-30308f689a3d","step_index":0,"state":"DONE","step_type":"user_input"}}"#,
            active,
            r#"{"event":"step_update","step_update":{"conversation_id":"62f5f545-7a5e-4678-847b-30308f689a3d","step_index":2,"state":"DONE","step_type":"agent_response","text_delta":"\n","duration_seconds":3.46,"usage":{"input_tokens":29875,"output_tokens":93,"thinking_tokens":89}}}"#,
            result,
        ]);
        assert_eq!(out.len(), 2, "{out:?}");
        assert_eq!(out[0].trim_end(), "[assistant] HELLO_PROBE");
        assert!(out[1].contains("TurnTerminated"));
        assert!(out[1].contains("HELLO_PROBE (in=29875, out=93)"));

        for line in [init, active, result] {
            assert_eq!(parse_generic_harness_json_line(line).0.as_deref(), Some(SID));
        }
        assert_eq!(
            extract_verbatim_assistant_text("agy", result).as_deref(),
            Some("HELLO_PROBE")
        );

        let failed = r#"{"event":"result","result":{"status":"ERROR","response":"partial","error":"model not found"}}"#;
        assert_eq!(extract_verbatim_assistant_text("agy", failed), None);
        assert!(matches!(
            parse_generic_harness_json_line(failed).1.as_slice(),
            [ActorEvent::TurnTerminated { exit_code: Some(1), summary, .. }]
                if summary == "model not found"
        ));
    }

    #[test]
    fn pi_stream_ignores_user_echo_and_deduplicates_messages_and_tools() {
        let end = r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hmm"},{"type":"text","text":"Done **now**"},{"type":"toolCall","id":"t1","name":"bash","arguments":{}}]}}"#;
        let out = run_stream(&[
            r#"{"type":"message_start","message":{"role":"user","content":[{"type":"text","text":"prompt"}]}}"#,
            r#"{"type":"message_end","message":{"role":"user","content":[{"type":"text","text":"prompt"}]}}"#,
            r#"{"type":"message_update","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_delta","contentIndex":1,"delta":"Done"}}"#,
            end,
            r#"{"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"ls"}}"#,
            r#"{"type":"tool_execution_update","toolCallId":"t1","toolName":"bash","args":{"command":"ls"}}"#,
            r#"{"type":"tool_execution_end","toolCallId":"t1","toolName":"bash","result":{"content":[{"type":"text","text":"no such dir"}]},"isError":true}"#,
            r#"{"type":"turn_end","message":{"role":"assistant","content":[{"type":"text","text":"Done **now**"}]}}"#,
        ]);
        assert_eq!(
            out,
            vec![
                "[thinking] hmm",
                "[assistant] Done **now**",
                "[tool] bash: ls",
                "[tool-err] no such dir",
            ]
        );
        assert_eq!(
            extract_verbatim_assistant_text("pi", end).as_deref(),
            Some("Done **now**")
        );
        // A stream that dies before `message_end` still surfaces what was generated.
        assert_eq!(
            run_stream(&[
                r#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"par"}}"#,
                r#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"tial"}}"#,
            ]),
            vec!["[assistant] partial"]
        );
    }

    #[test]
    fn opencode_tool_part_and_plain_stdout_are_handled() {
        let out = run_stream(&[
            "Downloading model 42%",
            r#"{"type":"tool_use","part":{"type":"tool","tool":"read","callID":"c1","state":{"status":"completed","input":{"filePath":"src/lib.rs"},"output":"fn main() {}"}}}"#,
            r#"{"type":"reasoning","part":{"type":"reasoning","text":"think"}}"#,
        ]);
        assert_eq!(
            out,
            vec!["[tool] read: src/lib.rs", "[tool-out] fn main() {}", "[thinking] think"]
        );
        let mut tail = String::new();
        append_unparsed_tail(&mut tail, "fatal: bad config");
        append_unparsed_tail(&mut tail, r#"{"type":"text"}"#);
        assert_eq!(tail, "fatal: bad config");
    }

    #[cfg(unix)]
    #[test]
    fn detect_cli_paths_honors_user_override() {
        let overrides = BTreeMap::from([
            ("agy".to_string(), "/bin/ls".to_string()),
            ("claude".to_string(), "/definitely/missing".to_string()),
        ]);
        let found = detect_installed_cli_paths(&overrides);
        let agy = found.iter().find(|(id, _)| id == "agy").expect("agy override resolves");
        assert!(Path::new(&agy.1).is_absolute() && agy.1.ends_with("/ls"));
        assert!(!found.iter().any(|(id, _)| id == "claude" || id == "gemini" || id == "cursor"));
    }
}
