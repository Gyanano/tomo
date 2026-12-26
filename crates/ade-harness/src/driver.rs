use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};

use ade_proto::{
    ActorEvent, ActorEventEnvelope, AttemptEpoch, AttemptId, HarnessCapabilities,
    IsolationCapabilities, RequestId, SessionRef, TurnId,
};

use crate::sandbox::HarnessError;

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

/// Thin parser for Claude Code `--output-format stream-json` NDJSON lines into the 7 `ActorEvent`s.
pub fn parse_claude_stream_json_line(line: &str) -> Option<ActorEvent> {
    let val: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let ty = val.get("type")?.as_str()?;
    match ty {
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
            if is_error && (result_text.contains("429") || result_text.to_lowercase().contains("rate limit")) {
                return Some(ActorEvent::RateLimitedOrOffline {
                    reason: result_text.chars().take(200).collect(),
                    retry_after_ms: Some(5_000),
                    auth_expired: false,
                });
            }
            if is_error && (result_text.contains("401") || result_text.to_lowercase().contains("auth")) {
                return Some(ActorEvent::RateLimitedOrOffline {
                    reason: result_text.chars().take(200).collect(),
                    retry_after_ms: None,
                    auth_expired: true,
                });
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
                .unwrap_or("unknown error");
            if msg.contains("429") || msg.to_lowercase().contains("rate") {
                Some(ActorEvent::RateLimitedOrOffline {
                    reason: msg.to_string(),
                    retry_after_ms: Some(5_000),
                    auth_expired: false,
                })
            } else {
                Some(ActorEvent::ClarificationNeeded {
                    request_id: RequestId(0),
                    question: msg.to_string(),
                })
            }
        }
        _ => None,
    }
}

/// Thin Claude Code CLI driver skeleton (`docs/ade-spec.md` v2.0 §8.1).
pub struct ClaudeCodeDriver {
    isolation: IsolationCapabilities,
}

impl ClaudeCodeDriver {
    pub fn new(isolation: IsolationCapabilities) -> Self {
        Self { isolation }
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
        _attempt_id: AttemptId,
        _epoch: AttemptEpoch,
        _turn_id: TurnId,
        _work_dir: &Path,
        _prompt: &str,
        _resume: Option<&SessionRef>,
    ) -> Result<Box<dyn ActorHandler>, HarnessError> {
        Err(HarnessError::Driver(
            "live Claude CLI invocation requires explicit external CLI runtime opt-in".to_string(),
        ))
    }
}

/// Thin Codex CLI driver skeleton (`docs/ade-spec.md` v2.0 §8.1).
pub struct CodexDriver {
    isolation: IsolationCapabilities,
}

impl CodexDriver {
    pub fn new(isolation: IsolationCapabilities) -> Self {
        Self { isolation }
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
        _attempt_id: AttemptId,
        _epoch: AttemptEpoch,
        _turn_id: TurnId,
        _work_dir: &Path,
        _prompt: &str,
        _resume: Option<&SessionRef>,
    ) -> Result<Box<dyn ActorHandler>, HarnessError> {
        Err(HarnessError::Driver(
            "live Codex CLI invocation requires explicit external CLI runtime opt-in".to_string(),
        ))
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
