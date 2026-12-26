use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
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

use crate::sandbox::{auto_select_sandbox, CommandSpec, HarnessError, SandboxProvider};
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

fn is_executable_file(path: &Path) -> bool {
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

fn cli_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(path_os) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path_os));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let local_bin = PathBuf::from(home).join(".local").join("bin");
        if !dirs.contains(&local_bin) {
            dirs.push(local_bin);
        }
    }
    dirs
}

fn find_binary_in_search_paths(name: &str) -> Option<PathBuf> {
    cli_search_dirs()
        .into_iter()
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable_file(candidate))
}

fn resolve_driver_binary(env_override: &str, default_name: &str) -> Result<String, HarnessError> {
    if let Ok(val) = std::env::var(env_override) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            let p = Path::new(trimmed);
            if p.components().count() > 1 {
                if is_executable_file(p) {
                    return Ok(trimmed.to_string());
                }
                return Err(HarnessError::Driver(format!(
                    "{env_override} binary is not executable or missing: {trimmed}"
                )));
            }
            if let Some(found) = find_binary_in_search_paths(trimmed) {
                return Ok(found.to_string_lossy().to_string());
            }
            return Err(HarnessError::Driver(format!(
                "{env_override} binary '{trimmed}' not found in PATH or ~/.local/bin"
            )));
        }
    }
    find_binary_in_search_paths(default_name)
        .map(|p| p.to_string_lossy().to_string())
        .ok_or_else(|| {
            HarnessError::Driver(format!(
                "{default_name} CLI not found in PATH or ~/.local/bin"
            ))
        })
}

/// Detects which supported coding agent CLIs (`claude`, `codex`) are installed in `PATH` or `~/.local/bin`.
pub fn detect_installed_clis() -> Vec<String> {
    ["claude", "codex"]
        .into_iter()
        .filter(|name| find_binary_in_search_paths(name).is_some())
        .map(str::to_string)
        .collect()
}

fn classify_rate_limit_or_auth(msg: &str) -> Option<ActorEvent> {
    let lower = msg.to_lowercase();
    if msg.contains("429")
        || lower.contains("rate limit")
        || lower.contains("rate-limit")
        || lower.contains("rate_limit")
    {
        return Some(ActorEvent::RateLimitedOrOffline {
            reason: msg.chars().take(200).collect(),
            retry_after_ms: Some(5_000),
            auth_expired: false,
        });
    }
    if msg.contains("401") || lower.contains("auth") {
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

/// Parses a Claude Code `--output-format stream-json` NDJSON line, returning an optional
/// `session_id` and mapped `ActorEvent`.
pub fn parse_claude_stream_json_line_with_session(
    line: &str,
) -> (Option<String>, Option<ActorEvent>) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
        return (None, None);
    };
    let session_id = val
        .get("session_id")
        .and_then(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let Some(ty) = val.get("type").and_then(|s| s.as_str()) else {
        return (session_id, None);
    };
    let event = match ty {
        "system" => Some(ActorEvent::ProgressUpdated {
            summary: val
                .get("subtype")
                .and_then(|s| s.as_str())
                .unwrap_or("system")
                .to_string(),
            percent: None,
        }),
        "assistant" => {
            let text = val
                .pointer("/message/content/0/text")
                .and_then(|s| s.as_str())
                .unwrap_or("assistant step")
                .to_string();
            Some(ActorEvent::ProgressUpdated {
                summary: text.chars().take(240).collect(),
                percent: None,
            })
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
                    return (session_id, Some(rate_or_auth));
                }
            }
            Some(ActorEvent::TurnTerminated {
                exit_code: Some(if is_error { 1 } else { 0 }),
                summary: result_text.chars().take(240).collect(),
                candidate_branch: None,
            })
        }
        "error" => {
            let msg = val
                .get("error")
                .and_then(|s| s.as_str())
                .or_else(|| val.pointer("/error/message").and_then(|s| s.as_str()))
                .or_else(|| val.get("message").and_then(|s| s.as_str()))
                .unwrap_or("unknown error");
            Some(classify_error_event(msg))
        }
        _ => None,
    };
    (session_id, event)
}

/// Thin parser for Claude Code `--output-format stream-json` NDJSON lines into the 7 `ActorEvent`s.
pub fn parse_claude_stream_json_line(line: &str) -> Option<ActorEvent> {
    parse_claude_stream_json_line_with_session(line).1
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
        "item.completed" => {
            let item_type = val.pointer("/item/type").and_then(|s| s.as_str());
            if item_type == Some("agent_message") {
                let text = val
                    .pointer("/item/text")
                    .and_then(|s| s.as_str())
                    .or_else(|| val.pointer("/item/message").and_then(|s| s.as_str()))
                    .unwrap_or("agent message");
                Some(ActorEvent::ProgressUpdated {
                    summary: text.chars().take(240).collect(),
                    percent: None,
                })
            } else {
                None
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
            let summary = val
                .get("summary")
                .and_then(|s| s.as_str())
                .or_else(|| val.get("result").and_then(|s| s.as_str()))
                .unwrap_or("turn completed")
                .chars()
                .take(240)
                .collect();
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

/// Builds CLI arguments for `claude` in headless stream-json mode.
pub fn build_claude_args(spec: &TurnStartSpec) -> Vec<String> {
    let permission_mode = match spec.role {
        DriverRole::ReviewerReadOnly => "plan",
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

/// Builds CLI arguments for `codex exec` with §6.2 sandbox nesting negotiation.
pub fn build_codex_args(spec: &TurnStartSpec, outer_tier: SandboxTier) -> Vec<String> {
    let mut nesting_flags = Vec::new();
    // Never bypass sandbox/approvals for ReviewerReadOnly; always enforce read-only sandbox!
    if outer_tier >= SandboxTier::NativeLightweight && spec.role == DriverRole::Coder {
        nesting_flags.push("--dangerously-bypass-approvals-and-sandbox".to_string());
    } else {
        let mode = match spec.role {
            DriverRole::ReviewerReadOnly => "read-only",
            DriverRole::Coder => "workspace-write",
        };
        nesting_flags.push("--sandbox".to_string());
        nesting_flags.push(mode.to_string());
    }

    if let Some(ref s) = spec.resume {
        let mut args = vec![
            "exec".to_string(),
            "resume".to_string(),
            s.session_id.clone(),
        ];
        if spec.prompt.starts_with('-') {
            args.push("--json".to_string());
            args.extend(nesting_flags);
            args.push("--".to_string());
            args.push(spec.prompt.clone());
        } else {
            args.push(spec.prompt.clone());
            args.push("--json".to_string());
            args.extend(nesting_flags);
        }
        args
    } else {
        let mut args = vec![
            "exec".to_string(),
            "--json".to_string(),
            "--ignore-rules".to_string(),
            "-C".to_string(),
            spec.work_dir.to_string_lossy().to_string(),
        ];
        args.extend(nesting_flags);
        if spec.prompt.starts_with('-') {
            args.push("--".to_string());
        }
        args.push(spec.prompt.clone());
        args
    }
}

struct LiveActorHandler {
    events: Arc<Mutex<VecDeque<ActorEventEnvelope>>>,
    session_ref: Arc<Mutex<Option<SessionRef>>>,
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
}

impl Drop for LiveActorHandler {
    fn drop(&mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
    }
}

fn build_turn_command_spec(
    program: String,
    args: Vec<String>,
    dot_config_dir: &str,
    spec: &TurnStartSpec,
) -> CommandSpec {
    let mut writable_paths = Vec::new();
    if spec.role == DriverRole::Coder {
        writable_paths.push(spec.work_dir.clone());
        if let Ok(tmpdir) = std::env::var("TMPDIR") {
            if !tmpdir.is_empty() {
                writable_paths.push(PathBuf::from(tmpdir));
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            let home_path = PathBuf::from(home);
            let config_dir = home_path.join(dot_config_dir);
            if config_dir.exists() {
                writable_paths.push(config_dir);
            }
            if dot_config_dir == ".claude" {
                let claude_json = home_path.join(".claude.json");
                if claude_json.exists() {
                    writable_paths.push(claude_json);
                }
            }
        }
        writable_paths.extend(spec.extra_writable_paths.iter().cloned());
    }

    CommandSpec {
        program,
        args,
        cwd: spec.work_dir.clone(),
        env_allowlist: BTreeMap::new(),
        network_allowed: true,
        writable_paths,
        denied_read_paths: spec.denied_read_paths.clone(),
        kernel_port: spec.kernel_port,
    }
}

fn push_envelope(
    events: &Arc<Mutex<VecDeque<ActorEventEnvelope>>>,
    attempt_id: AttemptId,
    epoch: AttemptEpoch,
    turn_id: TurnId,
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
            driver_instance_id: turn_id.0,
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
    parser: fn(&str) -> (Option<String>, Option<ActorEvent>),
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
    let process_stopped = Arc::new(AtomicBool::new(false));
    let (cancel_tx, mut cancel_rx) = oneshot::channel();

    let events_bg = Arc::clone(&events);
    let session_bg = Arc::clone(&session_ref);
    let stopped_bg = Arc::clone(&process_stopped);
    let attempt_id = spec.attempt_id;
    let epoch = spec.epoch;
    let turn_id = spec.turn_id;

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
                            let (maybe_sid, maybe_ev) = parser(&line);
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
                            if let Some(ev) = maybe_ev {
                                if matches!(ev, ActorEvent::TurnTerminated { .. }) {
                                    // Hold TurnTerminated until OS child exit is confirmed (F-07)
                                    deferred_terminated = Some(ev);
                                } else {
                                    push_envelope(
                                        &events_bg,
                                        attempt_id,
                                        epoch,
                                        turn_id,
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
            &mut next_seq,
            ActorEvent::TurnTerminated {
                exit_code,
                summary,
                candidate_branch: None,
            },
        );
    });

    Ok(Box::new(LiveActorHandler {
        events,
        session_ref,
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

    pub fn start_live_turn(&self, spec: &TurnStartSpec) -> Result<Box<dyn ActorHandler>, HarnessError> {
        let bin = resolve_driver_binary("ADE_CLAUDE_BIN", "claude")?;
        let sandbox = auto_select_sandbox(spec.sandbox_tier);
        let args = build_claude_args(spec);
        spawn_live_turn(
            "claude-code",
            ".claude",
            bin,
            args,
            spec,
            sandbox,
            parse_claude_stream_json_line_with_session,
        )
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

    pub fn start_live_turn(&self, spec: &TurnStartSpec) -> Result<Box<dyn ActorHandler>, HarnessError> {
        let bin = resolve_driver_binary("ADE_CODEX_BIN", "codex")?;
        let sandbox = auto_select_sandbox(spec.sandbox_tier);
        let args = build_codex_args(spec, sandbox.tier());
        spawn_live_turn(
            "codex",
            ".codex",
            bin,
            args,
            spec,
            sandbox,
            parse_codex_json_line,
        )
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
        };
        self.start_live_turn(&spec)
    }
}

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
            driver_instance_id: turn_id.0,
            next_seq: 1,
            events: Arc::clone(&self.events),
            queued_steers: Vec::new(),
        }))
    }
}
