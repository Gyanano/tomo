//! Bridge handlers for `spawn_workers` and `ask_teammate` (`docs/ade-spec.md` v2.2 B02/B19).

use ade_harness::{
    ActorHandler, ApiVendor, ClaudeCodeDriver, AgyDriver, CodexDriver, DirectApiDriver,
    DriverRole, OpenCodeDriver, PiDriver, SandboxProvider, TurnStartSpec,
};
use ade_policy::CapSet;
use ade_proto::{
    ActorEvent, ActorToolCaller, AttemptEpoch, BotId, InterruptionReason,
    SpawnWorkerItem, SpawnWorkersOutcome, SpawnWorkersRequest, SpecialistSpec, TrustLevel, TurnId,
};
use serde::Deserialize;
use tokio::task::JoinSet;

use super::*;

const MAX_CONSULT_QUESTION_CHARS: usize = 16_000;
const MAX_CONSULT_BOT_ID_CHARS: usize = 128;
const MAX_WORKER_PROMPT_CHARS: usize = 64_000;

#[derive(Debug, Deserialize)]
struct SpawnWorkerItemArgs {
    prompt: String,
    #[serde(default)]
    specialist: Option<SpecialistSpec>,
    #[serde(default)]
    persist_bot_proposal: bool,
    /// Name of the task the user sees.
    #[serde(default)]
    title: Option<String>,
    /// Teammate that takes the task. Its driver, model and instructions apply.
    #[serde(default)]
    bot_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SpawnWorkersToolArgs {
    workers: Vec<SpawnWorkerItemArgs>,
}

#[derive(Debug, Deserialize)]
struct AskTeammateToolArgs {
    bot_id: String,
    question: String,
}

/// Validates and parses `spawn_workers` tool arguments without mutating any state.
fn parse_spawn_workers_args(args: serde_json::Value) -> Result<Vec<SpawnWorkerItemArgs>, String> {
    let parsed: SpawnWorkersToolArgs =
        serde_json::from_value(args).map_err(|e| format!("invalid spawn_workers arguments: {e}"))?;
    if parsed.workers.is_empty() {
        return Err("spawn_workers requires a non-empty 'workers' array".to_string());
    }
    for (idx, item) in parsed.workers.iter().enumerate() {
        let prompt = item.prompt.trim();
        if prompt.is_empty() || prompt.contains('\0') {
            return Err(format!(
                "workers[{idx}].prompt must be non-empty and contain no NUL bytes"
            ));
        }
        if prompt.chars().count() > MAX_WORKER_PROMPT_CHARS {
            return Err(format!(
                "workers[{idx}].prompt exceeds {MAX_WORKER_PROMPT_CHARS} characters"
            ));
        }
    }
    Ok(parsed.workers)
}

/// Validates and parses `ask_teammate` tool arguments.
fn parse_ask_teammate_args(args: serde_json::Value) -> Result<(String, String), String> {
    let parsed: AskTeammateToolArgs =
        serde_json::from_value(args).map_err(|e| format!("invalid ask_teammate arguments: {e}"))?;
    let bot_id = parsed.bot_id.trim();
    if bot_id.is_empty() || bot_id.len() > MAX_CONSULT_BOT_ID_CHARS || bot_id.contains('\0') {
        return Err(format!(
            "bot_id must be 1..={MAX_CONSULT_BOT_ID_CHARS} characters without NUL bytes"
        ));
    }
    validate_bot_id(bot_id)?;
    let question = parsed.question.trim();
    if question.is_empty() || question.contains('\0') {
        return Err("question must be non-empty and contain no NUL bytes".to_string());
    }
    if question.chars().count() > MAX_CONSULT_QUESTION_CHARS {
        return Err(format!(
            "question exceeds {MAX_CONSULT_QUESTION_CHARS} characters"
        ));
    }
    Ok((bot_id.to_string(), question.to_string()))
}

struct PreparedChildLaunch {
    child_driver: String,
    child_prompt: String,
    child_sandbox: Box<dyn SandboxProvider>,
    validated_specialist: Option<SpecialistSpec>,
    persist_bot_proposal: bool,
    assignment: ChildAssignment,
}

fn validate_specialist_allowlist(
    specialist: &mut Option<SpecialistSpec>,
    creator_allowlist: &[String],
    idx: usize,
) -> Result<(), String> {
    if let Some(ref mut spec) = specialist {
        if !creator_allowlist.is_empty() {
            if spec.allowed_repo_paths.is_empty() {
                spec.allowed_repo_paths = creator_allowlist.to_vec();
            } else {
                spec.allowed_repo_paths
                    .retain(|p| creator_allowlist.contains(p));
                if spec.allowed_repo_paths.is_empty() {
                    return Err(format!(
                        "workers[{idx}] specialist allowed_repo_paths has empty intersection with creator allowlist (deny-all)"
                    ));
                }
            }
        }
    }
    Ok(())
}

fn format_child_prompt(prompt: &str, specialist: Option<&SpecialistSpec>) -> String {
    match specialist {
        Some(s) if !s.instructions.trim().is_empty() => format!(
            "Specialist Role: {} ({})\nInstructions:\n{}\n\nTask:\n{}",
            s.name, s.role, s.instructions, prompt
        ),
        _ => prompt.to_string(),
    }
}

/// Atomically admits sandbox tiers for every worker, calls `k.spawn_workers(...)`, and spawns
/// all children concurrently so the last finishing child calls `super::resume_parent_after_children`.
pub(super) async fn bridge_spawn_workers(
    bridge: &ServerKernelToolBridge,
    call_id: &str,
    args: serde_json::Value,
) -> Result<SpawnWorkersOutcome, String> {
    let trimmed_call_id = call_id.trim();
    if trimmed_call_id.is_empty() || trimmed_call_id.contains('\0') {
        return Err("call_id must be non-empty and contain no NUL bytes".to_string());
    }
    let raw_workers = parse_spawn_workers_args(args)?;

    let parent_trust = {
        let k = bridge.state.kernel.lock().await;
        k.attempts
            .get(&bridge.parent_attempt_id)
            .map(|a| a.execution_trust)
            .ok_or_else(|| format!("attempt {} not found", bridge.parent_attempt_id.0))?
    };

    let settings_snap = bridge.state.settings.read().await.clone();
    let creator_allowlist = bridge
        .parent_bot_id
        .as_deref()
        .and_then(|bid| settings_snap.bots.iter().find(|b| b.id == bid))
        .map(|b| b.allowed_repo_paths.clone())
        .unwrap_or_default();

    // Admit sandbox tier, validate driver, and enforce creator allowlist intersection for EVERY
    // worker BEFORE calling `k.spawn_workers` so any single failure rejects the entire batch atomically.
    let mut prepared_launches = Vec::with_capacity(raw_workers.len());
    let mut spawn_items = Vec::with_capacity(raw_workers.len());

    for (idx, item) in raw_workers.into_iter().enumerate() {
        let requested_tier = item.specialist.as_ref().map(|s| s.requested_tier);
        let child_sandbox =
            super::admit_child_sandbox(bridge.parent_sandbox_tier, requested_tier, parent_trust)
                .map_err(|e| format!("workers[{idx}]: {e}"))?;

        let mut validated_specialist = item.specialist;
        validate_specialist_allowlist(&mut validated_specialist, &creator_allowlist, idx)?;

        let bot = match item.bot_id.as_deref().and_then(non_empty_trimmed) {
            Some(id) => {
                let bot = settings_snap
                    .bots
                    .iter()
                    .find(|b| b.enabled && (b.id == id || b.name == id))
                    .cloned()
                    .ok_or_else(|| {
                        format!("workers[{idx}]: no enabled Bot '{id}'; call list_team first")
                    })?;
                check_bot_repo_allowed(&bot, &bridge.auth_repo)
                    .map_err(|e| format!("workers[{idx}]: {e}"))?;
                Some(bot)
            }
            None => None,
        };
        let title = item
            .title
            .as_deref()
            .and_then(non_empty_trimmed)
            .or_else(|| item.prompt.lines().find_map(non_empty_trimmed))
            .unwrap_or_else(|| bridge.parent_title.clone());
        let assignment = ChildAssignment {
            title: title.chars().take(72).collect(),
            bot,
        };

        let child_driver = match validated_specialist
            .as_ref()
            .and_then(|s| s.driver_override.as_deref())
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            Some(raw_driver) => {
                let canon = canonical_driver_id(raw_driver).to_string();
                validate_driver_name(&canon)
                    .map_err(|(_, msg)| format!("workers[{idx}]: {msg}"))?;
                canon
            }
            None => match &assignment.bot {
                Some(bot) => canonical_driver_id(&engine_now(&bridge.state, bot).await).to_string(),
                None => bridge.parent_driver_kind.clone(),
            },
        };

        let child_prompt = format_child_prompt(&item.prompt, validated_specialist.as_ref());
        spawn_items.push(SpawnWorkerItem {
            prompt: item.prompt,
            specialist: validated_specialist.clone(),
            persist_bot_proposal: item.persist_bot_proposal,
        });
        prepared_launches.push(PreparedChildLaunch {
            child_driver,
            child_prompt,
            child_sandbox,
            validated_specialist,
            persist_bot_proposal: item.persist_bot_proposal,
            assignment,
        });
    }

    let namespaced_call_id = format!(
        "a{}:t{}:d{}:{trimmed_call_id}",
        bridge.parent_attempt_id.0, bridge.turn_id.0, bridge.driver_instance_id
    );
    let req = SpawnWorkersRequest {
        caller: ActorToolCaller {
            attempt_id: bridge.parent_attempt_id,
            attempt_epoch: bridge.attempt_epoch,
            turn_id: bridge.turn_id,
            driver_instance_id: bridge.driver_instance_id,
            call_id: namespaced_call_id,
        },
        workers: spawn_items,
    };

    let outcome = {
        let mut k = bridge.state.kernel.lock().await;
        k.spawn_workers(req, now_ms()).map_err(|e| e.to_string())?
    };

    // Persist bot proposals only after atomic kernel spawn succeeds.
    let mut added_proposal = false;
    {
        let mut proposals = Vec::new();
        for (&child_id, prep) in outcome.child_attempt_ids.iter().zip(&prepared_launches) {
            if prep.persist_bot_proposal {
                if let Some(spec) = prep.validated_specialist.clone() {
                    let proposal_id = format!("prop-{}-{}", now_ms(), child_id.0);
                    let summary = format!("{}: {}", spec.name.trim(), spec.role.trim());
                    proposals.push(crate::chat::BotProposalRecord {
                        id: proposal_id,
                        specialist: spec,
                        summary,
                        confirmed: false,
                        created_bot_id: None,
                        creator_bot_id: bridge.parent_bot_id.clone(),
                        created_at_ms: now_ms(),
                        repo_path: None,
                    });
                }
            }
        }
        if !proposals.is_empty() {
            let mut store = bridge.state.chat_store.lock().await;
            for prop in proposals {
                store.add_bot_proposal(prop);
            }
            let _ = store.save();
            added_proposal = true;
        }
    }
    if added_proposal {
        let _ = bridge.state.chat_events.send("updated".to_string());
    }

    // Launch all children concurrently and resume the parent once ALL children finish (including
    // if any child task panics), ensuring `resume_parent_after_children` runs exactly once.
    let bridge_coord = bridge.clone();
    let child_pairs: Vec<(AttemptId, PreparedChildLaunch)> = outcome
        .child_attempt_ids
        .iter()
        .copied()
        .zip(prepared_launches)
        .collect();

    tokio::spawn(async move {
        let mut join_set = JoinSet::new();
        for (child_id, prep) in child_pairs {
            let bridge_child = bridge_coord.clone();
            join_set.spawn(async move {
                super::run_child_worker(
                    &bridge_child,
                    child_id,
                    prep.child_driver,
                    prep.child_prompt,
                    prep.child_sandbox,
                    prep.assignment,
                )
                .await;
            });
        }
        while let Some(res) = join_set.join_next().await {
            if let Err(err) = res {
                tracing::error!(error = %err, "child worker task panicked before completion");
            }
        }
        super::resume_parent_after_children(bridge_coord).await;
    });

    Ok(outcome)
}

/// Guaranteed cleanup guard for an admitted `ask_teammate` consultation (`F-09`).
/// If the MCP handler future is dropped (e.g., client disconnect) before `finish_consult`
/// settles, spawns a tokio task to close the consult fail-closed so `finished: false`
/// never persists and future `ask_teammate` calls are never locked out.
struct ConsultCleanupGuard {
    kernel: Arc<Mutex<Kernel>>,
    consult_id: ade_proto::ConsultId,
    started_at: Instant,
    armed: bool,
}

impl ConsultCleanupGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ConsultCleanupGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let kernel = self.kernel.clone();
        let consult_id = self.consult_id;
        let wall_ms = self.started_at.elapsed().as_millis() as u64;
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut k = kernel.lock().await;
                if k.consult(consult_id).is_some_and(|c| !c.finished) {
                    let usage = TurnUsage {
                        tokens: Some(0),
                        active_wall_ms: wall_ms,
                        tree_oid: None,
                    };
                    // The asker never saw an answer, so nothing can have changed its trust.
                    if let Err(err) = k.finish_consult(
                        consult_id,
                        false,
                        TrustLevel::InternalDerived,
                        usage,
                        now_ms(),
                    ) {
                        tracing::error!(
                            consult_id = consult_id.0,
                            error = %err,
                            "failed to close dropped teammate consultation"
                        );
                    }
                }
            });
        }
    }
}

/// Runs ONE synchronous, strictly read-only teammate consultation (`B19`):
/// - Admitted via `k.admit_consult(...)` (depth limit 1, `CAP_READ_REPO` bound, budget reservation).
/// - Executed as `DriverRole::ReviewerReadOnly` with NO `KernelToolBridge`, NO MCP servers,
///   NO memory write, and NO writable bot home mount.
/// - Always settled via `k.finish_consult(...)` (even on error or timeout).
pub(super) async fn bridge_ask_teammate(
    bridge: &ServerKernelToolBridge,
    call_id: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let trimmed_call_id = call_id.trim();
    if trimmed_call_id.is_empty() || trimmed_call_id.contains('\0') {
        return Err("call_id must be non-empty and contain no NUL bytes".to_string());
    }
    let (bot_id, question) = parse_ask_teammate_args(args)?;

    let settings_snap = bridge.state.settings.read().await.clone();
    let bot = settings_snap
        .bots
        .iter()
        .find(|b| b.id == bot_id)
        .cloned()
        .ok_or_else(|| format!("unknown teammate bot '{bot_id}'"))?;
    if !bot.enabled {
        return Err(format!("teammate bot '{bot_id}' is disabled"));
    }
    check_bot_repo_allowed(&bot, &bridge.auth_repo)?;

    let answerer_driver = canonical_driver_id(&engine_now(&bridge.state, &bot).await).to_string();
    validate_driver_name(&answerer_driver).map_err(|(_, msg)| msg)?;

    let (asker_trust, work_trust) = {
        let k = bridge.state.kernel.lock().await;
        let a = k
            .attempts
            .get(&bridge.parent_attempt_id)
            .ok_or_else(|| format!("attempt {} not found", bridge.parent_attempt_id.0))?;
        let w_trust = k
            .work_items
            .get(&a.work_item_id)
            .map_or(a.execution_trust, |w| w.trust);
        (a.execution_trust, w_trust)
    };
    let parent_trust = TrustLevel::min_trust(asker_trust, work_trust);

    let sandbox =
        super::admit_child_sandbox(bridge.parent_sandbox_tier, None, parent_trust)?;
    let sandbox_tier = sandbox.tier();
    let sandbox_iso = sandbox.capabilities();

    ensure_settings_config_dir(&bridge.state.settings_path)?;

    // Admit read-only consultation in kernel (`CAP_READ_REPO ⊓ Cap(asker) ⊓ Cap(answerer)`).
    let (consult_id, admitted_turn, effective_cap) = {
        let mut k = bridge.state.kernel.lock().await;
        k.admit_consult(
            bridge.parent_attempt_id,
            BotId(bot_id.clone()),
            CapSet::CAP_READ_REPO,
            now_ms(),
        )
        .map_err(|e| e.to_string())?
    };

    let started_at = Instant::now();
    let mut consult_guard = ConsultCleanupGuard {
        kernel: bridge.state.kernel.clone(),
        consult_id,
        started_at,
        armed: true,
    };
    // F-12: Fail closed if the computed effective capability does not include CAP_READ_REPO.
    if !effective_cap.contains(CapSet::CAP_READ_REPO) {
        let usage = TurnUsage {
            tokens: Some(0),
            active_wall_ms: 0,
            tree_oid: None,
        };
        let mut k = bridge.state.kernel.lock().await;
        if k.finish_consult(
            consult_id,
            false,
            TrustLevel::InternalDerived,
            usage,
            now_ms(),
        )
        .is_ok()
        {
            consult_guard.disarm();
        }
        return Err(
            "teammate consultation denied: effective capability missing CAP_READ_REPO".to_string(),
        );
    }

    let mut watch = turn_watch::TurnWatch::new(admitted_turn.wall_ms, &settings_snap.automation);

    let mut denied_read_paths = vec![bridge.state_dir.clone(), bridge.auth_repo.clone()];
    for p in canonical_settings_deny_paths(&bridge.state.settings_path) {
        if !denied_read_paths.contains(&p) {
            denied_read_paths.push(p);
        }
    }

    let (model, reasoning_effort) =
        bot_model_for_driver(&settings_snap, Some(&bot.id), &answerer_driver);
    let (binary_override, _keep_user_mcp, auto_system_proxy, proxy_env_overrides) =
        driver_overrides_from_settings(&settings_snap, &answerer_driver);

    let role_prefix = if bot.persona_prompt.trim().is_empty() {
        format!("You are {} ({}), answering a read-only teammate consultation.", bot.name, bot.role)
    } else {
        format!(
            "You are {} ({}). {}\nAnswer this read-only teammate consultation.",
            bot.name,
            bot.role,
            bot.persona_prompt.trim()
        )
    };
    let consult_prompt = format!(
        "{role_prefix}\nDo NOT edit files, do NOT run destructive commands, do NOT write memory.\n\nQuestion:\n{question}"
    );

    // Explicitly NO writable bot home mount, NO read-only bot home mount, NO MCP config,
    // NO keep_user_mcp, and strictly `DriverRole::ReviewerReadOnly`.
    let spec = TurnStartSpec {
        attempt_id: bridge.parent_attempt_id,
        epoch: AttemptEpoch(bridge.attempt_epoch.0),
        turn_id: TurnId(bridge.turn_id.0),
        work_dir: bridge.parent_ws_path.clone(),
        prompt: consult_prompt,
        role: DriverRole::ReviewerReadOnly,
        resume: None,
        sandbox_tier,
        kernel_port: None,
        denied_read_paths,
        extra_writable_paths: Vec::new(),
        read_only_paths: Vec::new(),
        binary_override,
        keep_user_mcp: Some(false),
        auto_system_proxy,
        proxy_env_overrides,
        mcp_config_path: None,
        extra_env: BTreeMap::new(),
        model,
        reasoning_effort,
    };

    let mut answer = String::new();
    let mut succeeded = false;
    let mut tokens_used: Option<u64> = Some(0);

    if answerer_driver == "mock" {
        answer = format!(
            "[consult {} from {}] read-only mock answer: {}",
            consult_id.0,
            bot.id,
            question.chars().take(120).collect::<String>()
        );
        succeeded = true;
    } else {
        let handler_res: Result<Box<dyn ActorHandler>, ade_harness::HarnessError> =
            if ApiVendor::from_driver_id(&answerer_driver).is_some() {
                match build_api_turn_config(
                    &settings_snap,
                    &answerer_driver,
                    Some(&bot.id),
                    Some(
                        "You are answering a strictly read-only teammate consultation. Do not modify files or memory."
                            .to_string(),
                    ),
                    true,
                    Vec::new(),
                ) {
                    Ok(mut api_cfg) => {
                        // Fail-closed: strictly NO KernelToolBridge and NO MCP tools inside consults.
                        api_cfg.kernel_bridge = None;
                        api_cfg.driver_instance_id_override = None;
                        api_cfg.mcp_servers.clear();
                        DirectApiDriver::new().start_api_turn(&spec, api_cfg)
                    }
                    Err(msg) => Err(ade_harness::HarnessError::Driver(msg)),
                }
            } else {
                match answerer_driver.as_str() {
                    "claude" => ClaudeCodeDriver::new(sandbox_iso)
                        .start_live_turn_with_sandbox(&spec, sandbox),
                    "codex" => CodexDriver::new(sandbox_iso)
                        .start_live_turn_with_sandbox(&spec, sandbox),
                    "agy" => AgyDriver::new(sandbox_iso)
                        .start_live_turn_with_sandbox(&spec, sandbox),
                    "opencode" => OpenCodeDriver::new(sandbox_iso)
                        .start_live_turn_with_sandbox(&spec, sandbox),
                    "pi" => PiDriver::new(sandbox_iso)
                        .start_live_turn_with_sandbox(&spec, sandbox),
                    other => Err(ade_harness::HarnessError::Driver(format!(
                        "unsupported teammate driver '{other}'"
                    ))),
                }
            };

        match handler_res {
            Ok(mut handler) => {
                let mut terminated = false;
                let mut err_reason: Option<InterruptionReason> = None;
                while watch.stuck(handler.as_ref()).is_none() {
                    while let Some(ev) = handler.poll_domain_event() {
                        watch.observe(&ev.payload);
                        match ev.payload {
                            ActorEvent::RateLimitedOrOffline { auth_expired, .. } => {
                                err_reason = Some(if auth_expired {
                                    InterruptionReason::AuthExpired
                                } else {
                                    InterruptionReason::RateLimited
                                });
                            }
                            ActorEvent::TurnTerminated {
                                exit_code, summary, ..
                            } => {
                                succeeded = exit_code == Some(0);
                                if answer.is_empty() {
                                    answer = summary;
                                }
                                terminated = true;
                            }
                            _ => {}
                        }
                    }
                    if terminated {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                if !terminated {
                    let _ = handler.cancel_turn();
                    answer = match err_reason {
                        Some(InterruptionReason::AuthExpired) => {
                            "teammate consultation failed: authentication expired".to_string()
                        }
                        Some(InterruptionReason::RateLimited) => {
                            "teammate consultation failed: rate limited".to_string()
                        }
                        _ => "teammate consultation timed out".to_string(),
                    };
                }
                for _ in 0..40 {
                    if handler.is_process_stopped() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                tokens_used = handler.reported_tokens();
                if succeeded {
                    if let Some(v) = handler.verbatim_assistant_output() {
                        if !v.trim().is_empty() {
                            answer = v;
                        }
                    }
                }
            }
            Err(err) => {
                answer = format!("teammate driver '{answerer_driver}' failed to start: {err}");
            }
        }
    }

    // F-12: Consult output is LLM-derived content: never elevate trust above InternalDerived,
    // and fold any lower asker or work-item trust.
    let read_trust = TrustLevel::min_trust(
        TrustLevel::InternalDerived,
        TrustLevel::min_trust(asker_trust, work_trust),
    );
    let usage = TurnUsage {
        tokens: tokens_used,
        active_wall_ms: started_at.elapsed().as_millis() as u64,
        tree_oid: None,
    };

    let final_trust = {
        let mut k = bridge.state.kernel.lock().await;
        let res = k.finish_consult(consult_id, succeeded, read_trust, usage, now_ms());
        if res.is_ok() {
            consult_guard.disarm();
        }
        res.map_err(|e| e.to_string())?
    };

    if !succeeded {
        return Err(if answer.trim().is_empty() {
            format!("teammate consultation {} failed", consult_id.0)
        } else {
            answer
        });
    }

    Ok(serde_json::json!({
        "consult_id": consult_id.0,
        "answer": answer,
        "trust": final_trust,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_spawn_workers_rejects_empty_and_nul() {
        assert!(parse_spawn_workers_args(serde_json::json!({ "workers": [] })).is_err());
        assert!(parse_spawn_workers_args(serde_json::json!({
            "workers": [{ "prompt": "   " }]
        }))
        .is_err());
        assert!(parse_spawn_workers_args(serde_json::json!({
            "workers": [{ "prompt": "ok" }, { "prompt": "bad\0prompt" }]
        }))
        .is_err());
        assert!(parse_spawn_workers_args(serde_json::json!({})).is_err());
        let ok = parse_spawn_workers_args(serde_json::json!({
            "workers": [{ "prompt": "task 1" }, { "prompt": "task 2" }]
        }))
        .unwrap();
        assert_eq!(ok.len(), 2);
    }

    #[test]
    fn parse_ask_teammate_rejects_invalid_inputs() {
        assert!(parse_ask_teammate_args(serde_json::json!({
            "bot_id": "",
            "question": "hi"
        }))
        .is_err());
        assert!(parse_ask_teammate_args(serde_json::json!({
            "bot_id": "../evil",
            "question": "hi"
        }))
        .is_err());
        assert!(parse_ask_teammate_args(serde_json::json!({
            "bot_id": "planner",
            "question": "   "
        }))
        .is_err());
        let (bot_id, question) = parse_ask_teammate_args(serde_json::json!({
            "bot_id": "planner",
            "question": "Should we split this module?"
        }))
        .unwrap();
        assert_eq!(bot_id, "planner");
        assert_eq!(question, "Should we split this module?");
    }

    #[test]
    fn allowlist_intersection_denies_disjoint_specialist() {
        let mut spec = Some(SpecialistSpec {
            name: "sec".into(),
            role: "reviewer".into(),
            instructions: "check".into(),
            skills: vec![],
            materials: vec![],
            requested_cap_bits: CapSet::CAP_READ_REPO.0,
            requested_tier: SandboxTier::NativeLightweight,
            allowed_repo_paths: vec!["/repo/b".into()],
            driver_override: None,
        });
        assert!(validate_specialist_allowlist(&mut spec, &["/repo/a".into()], 0).is_err());
    }

    fn init_git_repo(repo: &std::path::Path) {
        std::fs::create_dir_all(repo).unwrap();
        for args in [
            vec!["init", "-b", "main"],
            vec!["config", "user.name", "Test"],
            vec!["config", "user.email", "test@local"],
        ] {
            let ok = std::process::Command::new("git")
                .current_dir(repo)
                .args(args)
                .status()
                .unwrap()
                .success();
            assert!(ok);
        }
        std::fs::write(repo.join("app.txt"), "base\n").unwrap();
        assert!(std::process::Command::new("git")
            .current_dir(repo)
            .args(["add", "."])
            .status()
            .unwrap()
            .success());
        assert!(std::process::Command::new("git")
            .current_dir(repo)
            .args(["commit", "-m", "base"])
            .status()
            .unwrap()
            .success());
    }

    fn make_bridge_fixture(
        tmp: &tempfile::TempDir,
        trust: TrustLevel,
    ) -> (AppState, ServerKernelToolBridge, ade_proto::WorkItemId, AttemptId) {
        let repo = tmp.path().join("repo");
        init_git_repo(&repo);
        let state_dir = tmp.path().join("state");
        let mut kernel = Kernel::new(
            ade_proto::RepoId(1),
            repo.clone(),
            &state_dir,
            ade_workspace::CloneStrategy::CowLocalNoHardlinks,
            2,
        )
        .unwrap();
        let wid = kernel
            .create_work_item(
                "delegation flow",
                ade_proto::TargetRef("refs/heads/main".into()),
                trust,
                vec![],
                3,
                10,
            )
            .unwrap();
        let aid = kernel
            .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11)
            .unwrap();
        let (_ws_id, ws_path) = kernel.start_attempt(aid, 12).unwrap();
        // Bind active turn and driver instance on parent so spawn_workers accepts caller.
        let (turn_id, driver_instance_id, epoch) = {
            let a = kernel.attempts.get_mut(&aid).unwrap();
            a.active_turn_id = Some(TurnId(1));
            a.active_driver_instance_id = Some(42);
            (TurnId(1), 42u64, a.epoch)
        };
        let settings_path = state_dir.join("config").join("settings.json");
        let mut settings = crate::settings::UserSettings::default();
        settings.bots.push(crate::settings::BotProfile {
            id: "mock-teammate".into(),
            name: "Mock Mate".into(),
            role: "reviewer".into(),
            avatar: "default".into(),
            driver: "mock".into(),
            sandbox_tier: "local".into(),
            persona_prompt: String::new(),
            enabled: true,
            builtin: false,
            default_repo_path: None,
            allowed_repo_paths: vec![],
            skills: vec![],
            model_override: String::new(),
            reasoning_effort: String::new(),
            soft_context_budget: None,
            disabled_builtin_skills: vec![],
        });
        settings.bots.push(crate::settings::BotProfile {
            id: "disabled-mate".into(),
            name: "Off Mate".into(),
            role: "reviewer".into(),
            avatar: "default".into(),
            driver: "mock".into(),
            sandbox_tier: "local".into(),
            persona_prompt: String::new(),
            enabled: false,
            builtin: false,
            default_repo_path: None,
            allowed_repo_paths: vec![],
            skills: vec![],
            model_override: String::new(),
            reasoning_effort: String::new(),
            soft_context_budget: None,
            disabled_builtin_skills: vec![],
        });
        settings.bots.push(crate::settings::BotProfile {
            id: "restricted-parent".into(),
            name: "Parent".into(),
            role: "coder".into(),
            avatar: "default".into(),
            driver: "mock".into(),
            sandbox_tier: "local".into(),
            persona_prompt: String::new(),
            enabled: true,
            builtin: false,
            default_repo_path: None,
            allowed_repo_paths: vec![repo.to_string_lossy().to_string()],
            skills: vec![],
            model_override: String::new(),
            reasoning_effort: String::new(),
            soft_context_budget: None,
            disabled_builtin_skills: vec![],
        });
        let state = AppState::new_with_settings(
            kernel,
            generate_session_token(),
            0,
            String::new(),
            "alice".to_string(),
            settings,
            settings_path,
        );
        let bridge = ServerKernelToolBridge {
            state: state.clone(),
            parent_attempt_id: aid,
            attempt_epoch: epoch,
            turn_id,
            driver_instance_id,
            state_dir,
            auth_repo: repo,
            parent_title: "delegation flow".into(),
            parent_original_prompt: "do work".into(),
            parent_driver_kind: "mock".into(),
            parent_bot_id: Some("restricted-parent".into()),
            parent_sandbox_tier: SandboxTier::LocalTrusted,
            parent_sandbox_iso: ade_proto::IsolationCapabilities::tier0_local("test", "test"),
            parent_ws_path: ws_path,
        };
        (state, bridge, wid, aid)
    }

    /// Adds a finished teammate that ended its report with `ending`.
    async fn add_report(state: &AppState, lead: AttemptId, id: u64, round: u64, ending: &str) {
        let text = format!("Report of teammate {id}\n{ending}");
        let artifact = ArtifactRef {
            id: ArtifactId(format!("worker-return-{id}")),
            version: 1,
            content_hash: Sha256::digest(text.as_bytes()).into(),
        };
        let mut k = state.kernel.lock().await;
        k.publish_artifact(
            artifact.clone(),
            "worker_report",
            Principal::Attempt(lead),
            Vec::new(),
            &text,
            TrustLevel::InternalDerived,
            20 + id,
        )
        .unwrap();
        let mut child = k.attempts[&lead].clone();
        child.id = AttemptId(id);
        child.parent_attempt_id = Some(lead);
        child.child_delegation_gen = Some(ade_proto::DelegationGen(round));
        child.state = AttemptState::Returned;
        child.return_evidence_ref = Some(artifact);
        k.attempts.insert(child.id, child);
    }

    #[tokio::test]
    async fn the_hand_off_names_a_last_check_that_did_not_pass() {
        const FAILED: &str = "**TOMO_REVIEW_VERDICT: changes_requested**";
        const PASSED: &str = "TOMO_REVIEW_VERDICT: approved";
        let tmp = tempfile::tempdir().unwrap();
        let (state, _bridge, _wid, lead) = make_bridge_fixture(&tmp, TrustLevel::InternalDerived);
        let noted = || async {
            finish::note_failed_check(&state, lead).await;
            let all = state.attempt_handoffs.read().await;
            all.get(&lead.0).and_then(|h| h.failed_check_by.clone())
        };

        add_report(&state, lead, 101, 1, "Wrote the server.").await;
        add_report(&state, lead, 102, 2, FAILED).await;
        assert_eq!(noted().await, None, "the lead still works");

        let set_state = |s| {
            let state = state.clone();
            async move { state.kernel.lock().await.attempts.get_mut(&lead).unwrap().state = s }
        };
        set_state(AttemptState::WaitingHuman).await;
        assert_eq!(noted().await.as_deref(), Some(""), "no name is known");

        // A later round that only fixed things is not a check.
        add_report(&state, lead, 103, 3, "Fixed it.").await;
        assert!(noted().await.is_some());

        // Two checks in one round: one that did not pass is enough.
        add_report(&state, lead, 104, 4, PASSED).await;
        add_report(&state, lead, 105, 4, FAILED).await;
        assert!(noted().await.is_some());

        add_report(&state, lead, 106, 5, PASSED).await;
        assert_eq!(noted().await, None, "the newest check passed");
    }

    #[tokio::test]
    async fn bridge_spawn_workers_validates_and_rejects_atomically() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (state, bridge, wid, aid) = make_bridge_fixture(&tmp, TrustLevel::HumanAuthored);
        let spawns_before = state.kernel.lock().await.root_budget(wid).spawns;

        // 1. Unsupported ContainerOrRemote tier on 2nd worker rejects entire batch atomically.
        let err = bridge_spawn_workers(
            &bridge,
            "call-sandbox-fail",
            serde_json::json!({
                "workers": [
                    { "prompt": "worker 1 ok" },
                    {
                        "prompt": "worker 2 bad tier",
                        "specialist": {
                            "name": "Iso",
                            "role": "sec",
                            "instructions": "audit",
                            "requested_cap_bits": 1,
                            "requested_tier": "ContainerOrRemote"
                        }
                    }
                ]
            }),
        )
        .await
        .unwrap_err();
        assert!(err.contains("ContainerOrRemote"), "unexpected err: {err}");

        // 2. Disjoint allowlist on 2nd worker rejects entire batch and saves zero proposals.
        let err = bridge_spawn_workers(
            &bridge,
            "call-allowlist-fail",
            serde_json::json!({
                "workers": [
                    {
                        "prompt": "worker 1 ok",
                        "persist_bot_proposal": true,
                        "specialist": {
                            "name": "Good",
                            "role": "dev",
                            "instructions": "help",
                            "requested_cap_bits": 7,
                            "requested_tier": "LocalTrusted"
                        }
                    },
                    {
                        "prompt": "worker 2 disjoint",
                        "specialist": {
                            "name": "Bad",
                            "role": "dev",
                            "instructions": "escape",
                            "requested_cap_bits": 1,
                            "requested_tier": "LocalTrusted",
                            "allowed_repo_paths": ["/some/other/repo"]
                        }
                    }
                ]
            }),
        )
        .await
        .unwrap_err();
        assert!(err.contains("deny-all"), "unexpected err: {err}");

        // 3. Invalid driver_override on 2nd worker rejects atomically.
        let err = bridge_spawn_workers(
            &bridge,
            "call-driver-fail",
            serde_json::json!({
                "workers": [
                    { "prompt": "worker 1 ok" },
                    {
                        "prompt": "worker 2 bad driver",
                        "specialist": {
                            "name": "Bad",
                            "role": "dev",
                            "instructions": "x",
                            "requested_cap_bits": 1,
                            "requested_tier": "LocalTrusted",
                            "driver_override": "not-a-driver"
                        }
                    }
                ]
            }),
        )
        .await
        .unwrap_err();
        assert!(err.contains("invalid driver"), "unexpected err: {err}");

        // Verify zero children created, parent still Executing, budget untouched, zero proposals.
        {
            let k = state.kernel.lock().await;
            assert_eq!(k.attempts.len(), 1);
            assert_eq!(k.attempts[&aid].state, ade_proto::AttemptState::Executing);
            assert_eq!(k.root_budget(wid).spawns, spawns_before);
        }
        assert!(state.chat_store.lock().await.bot_proposals().is_empty());

        // 4. Positive atomic batch spawn of 2 mock workers.
        let out = bridge_spawn_workers(
            &bridge,
            "call-ok-batch",
            serde_json::json!({
                "workers": [
                    { "prompt": "subtask alpha" },
                    { "prompt": "subtask beta" }
                ]
            }),
        )
        .await
        .unwrap();
        assert_eq!(out.child_attempt_ids.len(), 2);
        assert_ne!(out.child_attempt_ids[0], out.child_attempt_ids[1]);
        assert_eq!(
            state.kernel.lock().await.attempts[&aid].state,
            ade_proto::AttemptState::WaitingChildren
        );
    }

    #[tokio::test]
    async fn bridge_ask_teammate_enforces_readonly_and_trust_floor() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (state, bridge, wid, _aid) = make_bridge_fixture(&tmp, TrustLevel::UntrustedExternal);
        let ws_path = bridge.parent_ws_path.clone();
        let before = std::fs::read_to_string(ws_path.join("app.txt")).unwrap();

        // Unknown and disabled teammates are rejected cleanly before admit_consult.
        assert!(bridge_ask_teammate(
            &bridge,
            "c-unknown",
            serde_json::json!({ "bot_id": "ghost", "question": "hi?" })
        )
        .await
        .is_err());
        assert!(bridge_ask_teammate(
            &bridge,
            "c-disabled",
            serde_json::json!({ "bot_id": "disabled-mate", "question": "hi?" })
        )
        .await
        .is_err());

        // Positive mock consultation stays read-only, preserves UntrustedExternal floor,
        // and settles teammate_calls = 1 with zero open consults remaining.
        let calls_before = state.kernel.lock().await.root_budget(wid).teammate_calls;
        let resp = bridge_ask_teammate(
            &bridge,
            "c-ok",
            serde_json::json!({
                "bot_id": "mock-teammate",
                "question": "What does app.txt do?"
            }),
        )
        .await
        .unwrap();
        let cid = ade_proto::ConsultId(resp["consult_id"].as_u64().unwrap());
        assert!(resp["answer"].as_str().unwrap().contains("mock answer"));
        let trust: TrustLevel = serde_json::from_value(resp["trust"].clone()).unwrap();
        assert_eq!(trust, TrustLevel::UntrustedExternal);

        // Workspace untouched & consult settled.
        assert_eq!(std::fs::read_to_string(ws_path.join("app.txt")).unwrap(), before);
        let k = state.kernel.lock().await;
        let rec = k.consult(cid).expect("consult recorded");
        assert!(rec.finished);
        assert_eq!(rec.succeeded, Some(true));
        assert_eq!(rec.effective_cap_bits, CapSet::CAP_READ_REPO.0 & k.cap_tree.effective_cap(bridge.parent_attempt_id).unwrap().0);
        assert_eq!(k.root_budget(wid).teammate_calls, calls_before - 1);
    }

    #[tokio::test]
    async fn consult_cleanup_guard_closes_open_consult_on_drop() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (state, bridge, _wid, aid) = make_bridge_fixture(&tmp, TrustLevel::HumanAuthored);

        let cid = {
            let mut k = state.kernel.lock().await;
            let (cid, _, _) = k
                .admit_consult(aid, BotId("mock-teammate".into()), CapSet::CAP_READ_REPO, 100)
                .unwrap();
            cid
        };
        assert!(!state.kernel.lock().await.consult(cid).unwrap().finished);

        // Simulate handler future dropped between admit_consult and finish_consult.
        {
            let _guard = ConsultCleanupGuard {
                kernel: state.kernel.clone(),
                consult_id: cid,
                started_at: Instant::now(),
                armed: true,
            };
        }

        // Wait briefly for the spawned cleanup task to settle the consult.
        let mut settled = false;
        for _ in 0..50 {
            if state
                .kernel
                .lock()
                .await
                .consult(cid)
                .is_some_and(|c| c.finished)
            {
                settled = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(settled, "dropped ConsultCleanupGuard must close open consult");
        assert_eq!(
            state.kernel.lock().await.consult(cid).unwrap().succeeded,
            Some(false)
        );
        assert_eq!(
            state.kernel.lock().await.attempts[&aid].execution_trust,
            TrustLevel::InternalDerived
        );

        // Subsequent ask_teammate succeeds once the dropped consult is closed.
        let resp = bridge_ask_teammate(
            &bridge,
            "c-after-drop",
            serde_json::json!({
                "bot_id": "mock-teammate",
                "question": "Can we retry after disconnect?"
            }),
        )
        .await
        .unwrap();
        assert!(resp["answer"].as_str().unwrap().contains("mock answer"));
    }

    #[tokio::test]
    async fn bridge_ask_teammate_denies_when_effective_cap_lacks_read_repo() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (state, bridge, wid, _aid) = make_bridge_fixture(&tmp, TrustLevel::HumanAuthored);
        // Spawn a fresh attempt with zero CAP_READ_REPO.
        let no_read_aid = {
            let mut k = state.kernel.lock().await;
            let a = k
                .spawn_attempt(wid, None, CapSet(0), 200)
                .unwrap();
            k.start_attempt(a, 201).unwrap();
            a
        };
        let mut restricted_bridge = bridge.clone();
        restricted_bridge.parent_attempt_id = no_read_aid;

        let err = bridge_ask_teammate(
            &restricted_bridge,
            "c-no-read-cap",
            serde_json::json!({
                "bot_id": "mock-teammate",
                "question": "Should fail closed"
            }),
        )
        .await
        .unwrap_err();
        assert!(
            err.contains("CAP_READ_REPO"),
            "expected CAP_READ_REPO denial, got: {err}"
        );
        // Ensure consult was cleanly closed (not left finished: false).
        let k = state.kernel.lock().await;
        assert!(k.consult(ade_proto::ConsultId(1)).unwrap().finished);
        assert_eq!(k.consult(ade_proto::ConsultId(1)).unwrap().succeeded, Some(false));
    }
}
