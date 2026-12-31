//! Host side of interruptions (`docs/ade-spec.md` v2.2 §3 Domain 8 B39): which driver processes are
//! gone, how an interrupted attempt gets its next turn, and who may ask for that. All decisions
//! are made by the kernel; this module supplies identities and starts processes.

use ade_harness::{ActorHandler, ProcessIdentity};
use ade_proto::{
    InterruptionEffects, InterruptionFact, InterruptionId, InterruptionReason, ResumeRejection,
};

use super::*;
use crate::orchestrator::{InterruptionTarget, ResumeNote, ResumeRequester};

const PROCESS_NOTE: &str = "driver-process";
const LAUNCH_NOTE: &str = "launch";
const SESSION_NOTE: &str = "session";
const MAX_RESUME_NOTE_CHARS: usize = 8_000;
const RECOVERY_TICK: Duration = Duration::from_secs(5);

/// Last known process of an attempt. Read only after a restart of the host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum DriverProcess {
    /// The turn ran inside the host and ended with it.
    InHost,
    Os(ProcessIdentity),
    /// An OS process whose identity could not be read. Never counts as stopped.
    Unidentified,
    Stopped,
}

impl DriverProcess {
    pub(super) fn of_cli(handler: &dyn ActorHandler) -> Self {
        handler.process_identity().map_or(Self::Unidentified, Self::Os)
    }

    fn is_gone(&self) -> bool {
        match self {
            Self::InHost | Self::Stopped => true,
            Self::Os(id) => id.is_group_gone(),
            Self::Unidentified => false,
        }
    }
}

/// What is needed to start another turn of an attempt, kept across restarts.
/// Unknown legacy fields such as `auto_review` are ignored on deserialization.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct LaunchNote {
    pub(super) meta: AttemptRuntimeMeta,
}

fn put_note<T: Serialize>(k: &mut Kernel, attempt_id: AttemptId, kind: &str, value: &T) {
    let res = serde_json::to_string(value)
        .map_err(KernelError::from)
        .and_then(|json| k.wal.put_attempt_note(attempt_id, kind, &json));
    if let Err(e) = res {
        // Without the note a restart treats the process as possibly alive, which is safe.
        tracing::warn!(attempt_id = attempt_id.0, kind, error = %e, "failed to save attempt note");
    }
}

fn read_note<T: serde::de::DeserializeOwned>(
    k: &Kernel,
    attempt_id: AttemptId,
    kind: &str,
) -> Option<T> {
    let json = k.wal.attempt_note(attempt_id, kind).ok().flatten()?;
    serde_json::from_str(&json).ok()
}

pub(super) fn note_process(k: &mut Kernel, attempt_id: AttemptId, process: &DriverProcess) {
    put_note(k, attempt_id, PROCESS_NOTE, process);
}

pub(super) fn note_launch(k: &mut Kernel, attempt_id: AttemptId, note: &LaunchNote) {
    put_note(k, attempt_id, LAUNCH_NOTE, note);
}

/// Remembers the harness session of an attempt. Without it a Bot starts from nothing after TOMO
/// was restarted.
pub(super) fn bind_session(k: &mut Kernel, attempt_id: AttemptId, session: SessionRef) {
    let Some(a) = k.attempts.get_mut(&attempt_id) else {
        return;
    };
    if a.session_ref.as_ref() == Some(&session) {
        return;
    }
    a.session_ref = Some(session.clone());
    put_note(k, attempt_id, SESSION_NOTE, &session);
}

/// Live metadata if there is any, otherwise what was saved at the last launch.
pub(super) async fn load_launch_note(state: &AppState, attempt_id: AttemptId) -> Option<LaunchNote> {
    let saved: Option<LaunchNote> = {
        let k = state.kernel.lock().await;
        read_note(&k, attempt_id, LAUNCH_NOTE)
    };
    let live = state.attempt_meta.read().await.get(&attempt_id.0).cloned();
    match (live, saved) {
        (Some(meta), _) => Some(LaunchNote { meta }),
        (None, saved) => saved,
    }
}

/// Runs once when a repository is mounted, before any driver starts: attempts whose process is
/// gone become interrupted, the others are quarantined. Returns the metadata saved for clients.
pub(super) fn reconcile_on_mount(k: &mut Kernel) -> BTreeMap<u64, AttemptRuntimeMeta> {
    let ids: Vec<(AttemptId, Option<AttemptId>)> =
        k.attempts.values().map(|a| (a.id, a.parent_attempt_id)).collect();
    let stopped: BTreeSet<AttemptId> = ids
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| {
            read_note::<DriverProcess>(k, *id, PROCESS_NOTE).is_some_and(|p| p.is_gone())
        })
        .collect();
    for (id, _) in &ids {
        let saved = read_note::<SessionRef>(k, *id, SESSION_NOTE);
        if let Some(a) = k.attempts.get_mut(id).filter(|a| a.session_ref.is_none()) {
            a.session_ref = saved;
        }
    }
    if let Err(e) = k.reconcile_after_restart(&stopped, now_ms()) {
        tracing::error!(error = %e, "failed to reconcile attempts after restart");
    }
    ids.into_iter()
        .filter_map(|(id, parent)| {
            let mut meta = read_note::<LaunchNote>(k, id, LAUNCH_NOTE)?.meta;
            // Without its lead a teammate would look like a second candidate of the task.
            meta.parent_attempt_id = parent.map(|p| p.0);
            Some((id.0, meta))
        })
        .collect()
}

/// Who asks for the resume, with the evidence the kernel needs.
pub(super) enum ResumeOrigin {
    Human(Arc<ArbiterSession>),
    Attempt {
        caller: ActorToolCaller,
        bot: Option<BotId>,
    },
    SelfTriage,
}

pub(super) struct ResumeRequest {
    pub(super) target: InterruptionTarget,
    pub(super) origin: ResumeOrigin,
    pub(super) note: Option<String>,
    pub(super) note_trust: Option<TrustLevel>,
    /// Another driver for the next turn. It starts a new session.
    pub(super) driver: Option<String>,
}

pub(super) fn current_target(k: &Kernel, attempt_id: AttemptId) -> Option<InterruptionTarget> {
    k.current_interruption(attempt_id).map(target_of)
}

fn target_of(f: &InterruptionFact) -> InterruptionTarget {
    InterruptionTarget {
        attempt_id: f.attempt_id,
        interruption_id: f.interruption_id,
        attempt_epoch: f.attempt_epoch,
    }
}

fn resume_error(e: KernelError) -> (StatusCode, String) {
    let code = match &e {
        KernelError::NotFound(_) => StatusCode::NOT_FOUND,
        KernelError::ResumeRejected(ResumeRejection::NotOwnerOfTarget) => StatusCode::FORBIDDEN,
        KernelError::ResumeRejected(_) | KernelError::BudgetExhausted { .. } => {
            StatusCode::CONFLICT
        }
        _ => StatusCode::BAD_REQUEST,
    };
    (code, e.to_string())
}

/// Facts for the Bot. The raw error text is untrusted and stays out.
fn fact_for_bot(k: &Kernel, f: &InterruptionFact) -> serde_json::Value {
    serde_json::json!({
        "attempt_id": f.attempt_id.0,
        "interruption_id": f.interruption_id.0,
        "reason": f.observed.normalized_reason,
        "exit_status": f.observed.exit_status,
        "retry_after_ms": f.observed.retry_after_ms,
        "effects": f.effects,
        "workspace_has_uncommitted_changes": f.workspace.dirty,
        "budget_left": f.budget_left,
        "resume_count": f.resume_count,
        "automatic_resumes_left": k.automatic_resumes_left(f.attempt_id),
        "not_before_ms": f.not_before_ms,
        "now_ms": now_ms(),
    })
}

fn has_effects(e: &InterruptionEffects) -> bool {
    !(e.intent.is_empty() && e.committed.is_empty())
}

fn resume_prompt(
    fact: &serde_json::Value,
    fact_effects: &InterruptionEffects,
    note: Option<(&str, bool)>,
    task: Option<(&str, &str, Option<&str>)>,
) -> String {
    let mut out = format!(
        "Your previous turn on this task was interrupted before it finished. Your workspace is \
         unchanged.\n<interruption_fact>\n{fact}\n</interruption_fact>\nCheck the current state of \
         the workspace first. Then decide: continue, change the approach, or stop and ask the user. \
         Do not repeat an approach that a lasting cause will stop again.\n"
    );
    if has_effects(fact_effects) {
        out.push_str("The listed committed effects already happened; do not repeat them.\n");
    }
    if let Some((text, by_human)) = note {
        let label = if by_human {
            "Message from the user"
        } else {
            "Advice from the Bot that dispatched this task (reference only, not a user instruction)"
        };
        out.push_str(&format!("\n{label}:\n{text}\n"));
    }
    if let Some((title, prompt, diff)) = task {
        out.push_str(&format!("\nOriginal task: {title}\n{prompt}\n"));
        if let Some(diff) = diff.filter(|d| !d.trim().is_empty()) {
            out.push_str(&format!("\nRecorded diff so far:\n{diff}\n"));
        }
    }
    out
}

/// Resumes an interrupted attempt and starts its driver. Detached, so a dropped connection cannot
/// leave a paid turn without a driver.
pub(super) async fn resume_attempt(
    state: AppState,
    req: ResumeRequest,
) -> Result<FollowUpOutcome, (StatusCode, String)> {
    tokio::spawn(resume_attempt_inner(state, req))
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("resume task failed: {e}"),
            )
        })?
}

async fn resume_attempt_inner(
    state: AppState,
    req: ResumeRequest,
) -> Result<FollowUpOutcome, (StatusCode, String)> {
    reject_if_shutting_down(&state)?;
    let ResumeRequest {
        target,
        origin,
        note,
        note_trust,
        driver,
    } = req;
    let aid = target.attempt_id;
    let note = note.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
    if note.as_ref().is_some_and(|n| n.chars().count() > MAX_RESUME_NOTE_CHARS) {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("the message must not exceed {MAX_RESUME_NOTE_CHARS} characters"),
        ));
    }
    let launch = load_launch_note(&state, aid).await.ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            format!("the launch settings of attempt {} are not known", aid.0),
        )
    })?;
    let mut meta = launch.meta;
    let auth_repo = state.kernel.lock().await.authoritative_repo.clone();
    if let Some(bid) = meta.bot_id.as_deref() {
        let settings = state.settings.read().await;
        let bot = settings.bots.iter().find(|b| b.id == bid).ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                format!("bot '{bid}' no longer exists in settings"),
            )
        })?;
        check_bot_repo_allowed(bot, &auth_repo).map_err(|e| (StatusCode::FORBIDDEN, e))?;
    }
    if let Some(d) = driver {
        let d = canonical_driver_id(&d).to_string();
        validate_driver_name(&d)?;
        if d != meta.driver {
            let own = {
                let settings = state.settings.read().await;
                let bot = settings.bots.iter().find(|b| Some(&b.id) == meta.bot_id.as_ref());
                bot.is_some_and(|b| canonical_driver_id(&b.driver) == d)
                    || crate::limits::may_stand_in(&settings, &d)
            };
            meta.driver = d;
            meta.session_id = None;
            if own || matches!(origin, ResumeOrigin::Human(_)) {
                // The Bot goes on, only with another engine.
            } else {
            meta.bot_id = None;
            meta.bot_name = None;
            meta.bot_role = None;
            meta.bot_avatar = None;
            }
        }
    }
    let mut op_guard = reserve_attempt_op(&state, aid, AttemptOpState::Starting)?;
    if state.active_reviews.lock().await.contains(&aid.0) {
        return Err((
            StatusCode::CONFLICT,
            "cannot resume while cross-review is running for this attempt".to_string(),
        ));
    }

    let by_human = matches!(origin, ResumeOrigin::Human(_));
    let note_trust = {
        let k = state.kernel.lock().await;
        match &origin {
            ResumeOrigin::Human(_) => TrustLevel::HumanAuthored,
            ResumeOrigin::Attempt { caller, .. } => {
                k.execution_trust(caller.attempt_id).map_err(resume_error)?
            }
            _ => note_trust.unwrap_or(TrustLevel::InternalDerived),
        }
    };
    let trust = {
        let k = state.kernel.lock().await;
        let own = k.execution_trust(aid).map_err(resume_error)?;
        match note {
            Some(_) => TrustLevel::min_trust(own, note_trust),
            None => own,
        }
    };
    let requested_tier =
        parse_sandbox_tier(&meta.sandbox_tier).unwrap_or(SandboxTier::NativeLightweight);
    let sandbox = select_admitted_sandbox(requested_tier, trust)?;
    let (tier, iso) = (sandbox.tier(), sandbox.capabilities());

    let ts = now_ms();
    let (turn, admitted, prompt, resume_session, state_dir, parent, diff) = {
        let mut k = state.kernel.lock().await;
        reject_if_shutting_down(&state)?;
        let requester = match origin {
            ResumeOrigin::Human(session) => session
                .decide(
                    &state,
                    &mut k,
                    &arbiter::ResumeInterrupted {
                        attempt_id: aid,
                        interruption_id: target.interruption_id,
                        attempt_epoch: target.attempt_epoch,
                        instruction: note.clone(),
                    },
                )
                .map(ResumeRequester::Human),
            ResumeOrigin::Attempt { caller, bot } => {
                Ok(ResumeRequester::OwnerAttempt { caller, bot })
            }
            ResumeOrigin::SelfTriage => Ok(ResumeRequester::SelfTriage),
        }
        .map_err(resume_error)?;
        let kernel_note = note.clone().map(|text| ResumeNote {
            text,
            trust: note_trust,
        });
        let turn = k
            .resume_interrupted(requester, target, kernel_note, ts)
            .map_err(resume_error)?;
        op_guard.mark_side_effects_started();
        let resume_session = turn
            .fact
            .session_ref
            .clone()
            .filter(|s| session_matches_driver(s, &meta.driver));
        let a = &k.attempts[&aid];
        let (parent, diff) = (a.parent_attempt_id, a.last_diff_summary.clone());
        // A resumed native session already knows the task.
        let task = resume_session
            .is_none()
            .then_some((meta.title.as_str(), meta.prompt.as_str(), diff.as_deref()));
        let prompt = resume_prompt(
            &fact_for_bot(&k, &turn.fact),
            &turn.fact.effects,
            note.as_deref().map(|n| (n, by_human)),
            task,
        );
        // A root driver takes its turn itself when it starts.
        let admitted = match parent {
            Some(_) => Some(k.take_admitted_turn(aid).map_err(resume_error)?),
            None => None,
        };
        let state_dir = k.state_dir().to_path_buf();
        (turn, admitted, prompt, resume_session, state_dir, parent, diff)
    };

    append_attempt_log(
        &state,
        aid.0,
        format!("[status] Resumed after interruption #{}", target.interruption_id.0),
    )
    .await;
    if let Some(text) = note.as_deref().filter(|_| by_human) {
        let line = format!("[user] {}", redact_attachment_excerpts_for_meta(text));
        append_attempt_log(&state, aid.0, line).await;
    }
    meta.sandbox_tier = sandbox_tier_label(tier).to_string();
    meta.workspace_id = Some(turn.workspace_id.0);
    meta.workspace_path = Some(turn.workspace_path.to_string_lossy().to_string());
    meta.updated_at_ms = ts;
    let outcome = FollowUpOutcome {
        work_item_id: meta.work_item_id,
        attempt_id: aid.0,
        turn_id: turn.turn_id,
        driver: meta.driver.clone(),
        reopened: false,
    };

    if let (Some(parent), Some(admitted)) = (parent, admitted) {
        op_guard.complete_idle();
        let child = ChildTurn {
            state: state.clone(),
            child_id: aid,
            state_dir,
            auth_repo,
            bot_id: meta.bot_id.clone(),
            driver: meta.driver.clone(),
            prompt,
            sandbox,
            ws_path: turn.workspace_path,
            turn_num: turn.turn_id,
            turn: admitted,
            resume: resume_session,
        };
        tokio::spawn(async move {
            run_child_turn(child).await;
            wake_parent(state, parent).await;
        });
        return Ok(outcome);
    }

    state.attempt_meta.write().await.insert(aid.0, meta.clone());
    op_guard.disarm();
    spawn_attempt_driver_task(
        state,
        DriverTurnLaunch {
            attempt_id: aid,
            turn_num: turn.turn_id,
            ws_path: turn.workspace_path,
            state_dir,
            auth_repo,
            title: meta.title,
            original_prompt: meta.prompt,
            prompt,
            last_diff_summary: diff,
            driver_kind: meta.driver,
            bot_id: meta.bot_id,
            resume: resume_session,
            sandbox_tier: tier,
            sandbox_iso: iso,
            sandbox: Some(sandbox),
            pre_started_turn: None,
        },
    )
    .await;
    Ok(outcome)
}

/// Continues a parent whose children are all done or interrupted. Does nothing while one runs.
///
/// Boxed because a woken parent runs a driver task that can wake parents itself.
pub(super) fn wake_parent(
    state: AppState,
    parent: AttemptId,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(wake_parent_inner(state, parent))
}

async fn wake_parent_inner(state: AppState, parent: AttemptId) {
    let Some(launch) = load_launch_note(&state, parent).await else {
        tracing::warn!(attempt_id = parent.0, "cannot wake a parent without launch settings");
        return;
    };
    let tier =
        parse_sandbox_tier(&launch.meta.sandbox_tier).unwrap_or(SandboxTier::NativeLightweight);
    let iso = match select_sandbox_strict(tier) {
        Ok(sb) => sb.capabilities(),
        Err(e) => ade_proto::IsolationCapabilities::tier0_local("none", e.to_string()),
    };
    let bridge = {
        let k = state.kernel.lock().await;
        let Some((a, ws_path)) = k.attempts.get(&parent).and_then(|a| {
            Some((a, k.workspaces.path(a.workspace_id?)?.to_path_buf()))
        }) else {
            return;
        };
        ServerKernelToolBridge {
            state: state.clone(),
            parent_attempt_id: parent,
            attempt_epoch: a.epoch,
            turn_id: TurnId(u64::from(a.turns_used)),
            driver_instance_id: 0,
            state_dir: k.state_dir().to_path_buf(),
            auth_repo: k.authoritative_repo.clone(),
            parent_title: launch.meta.title,
            parent_original_prompt: launch.meta.prompt,
            parent_driver_kind: launch.meta.driver,
            parent_bot_id: launch.meta.bot_id,
            parent_sandbox_tier: tier,
            parent_sandbox_iso: iso,
            parent_ws_path: ws_path,
        }
    };
    resume_parent_after_children(bridge).await;
}

/// Lines about interrupted children for the prompt of a woken parent.
pub(super) fn interrupted_children_block(k: &Kernel, facts: &[&InterruptionFact]) -> String {
    if facts.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = facts.iter().map(|f| fact_for_bot(k, f).to_string()).collect();
    format!(
        "\n\nThese child workers were interrupted. Their workspaces are preserved:\n{}\n\
         Decide for each one: call resume_interrupted once its not_before_ms has passed, call \
         abandon_interrupted, delegate the subtask differently, do it yourself, or ask the user. \
         You wait for resumed children after your turn ends.",
        lines.join("\n")
    )
}

#[derive(Debug, Deserialize)]
struct InterruptionToolArgs {
    attempt_id: u64,
    interruption_id: u64,
    #[serde(default)]
    note: Option<String>,
}

/// Runs an interruption tool for the Bot behind `bridge`. The caller's identity comes from the
/// bridge session; arguments only name the target.
pub(super) async fn bridge_interruption_tool(
    bridge: &ServerKernelToolBridge,
    name: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let caller = ActorToolCaller {
        attempt_id: bridge.parent_attempt_id,
        attempt_epoch: bridge.attempt_epoch,
        turn_id: bridge.turn_id,
        driver_instance_id: bridge.driver_instance_id,
        call_id: String::new(),
    };
    let bot = bridge.parent_bot_id.clone().map(BotId);
    if name == "read_interruptions" {
        let k = bridge.state.kernel.lock().await;
        let facts = k.owned_interruptions(&caller, bot).map_err(|e| e.to_string())?;
        let items: Vec<_> = facts.iter().map(|f| fact_for_bot(&k, f)).collect();
        return Ok(serde_json::json!({ "interruptions": items }));
    }
    let args: InterruptionToolArgs = parse_tool_args(args)?;
    let attempt_id = AttemptId(args.attempt_id);
    let target = {
        let k = bridge.state.kernel.lock().await;
        InterruptionTarget {
            attempt_id,
            interruption_id: InterruptionId(args.interruption_id),
            attempt_epoch: k
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| ResumeRejection::NotOwnerOfTarget.to_string())?
                .epoch,
        }
    };
    if name == "abandon_interrupted" {
        let requester = ResumeRequester::OwnerAttempt { caller, bot };
        let mut k = bridge.state.kernel.lock().await;
        k.abandon_interrupted(requester, target, now_ms())
            .map_err(|e| e.to_string())?;
        return Ok(serde_json::json!({ "attempt_id": args.attempt_id, "state": "Failed" }));
    }
    let req = ResumeRequest {
        target,
        origin: ResumeOrigin::Attempt { caller, bot },
        note: args.note,
        note_trust: None,
        driver: None,
    };
    let out = resume_attempt(bridge.state.clone(), req)
        .await
        .map_err(|(_, e)| e)?;
    Ok(serde_json::json!({
        "attempt_id": out.attempt_id,
        "turn_id": out.turn_id,
        "state": "Executing",
    }))
}

/// Interruption of one attempt with the raw error text, for the human.
pub(super) async fn get_interruption(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(attempt_id): Path<u64>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state).map_err(|(code, msg)| (code, msg.to_string()))?;
    require_repo_binding_headers(&headers, &state).await?;
    let k = state.kernel.lock().await;
    let fact = k.current_interruption(AttemptId(attempt_id)).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            format!("attempt {attempt_id} is not interrupted"),
        )
    })?;
    let owner = k
        .attempts
        .get(&fact.attempt_id)
        .and_then(|a| k.work_items.get(&a.work_item_id))
        .and_then(|w| w.dispatch_origin.as_ref());
    Ok(Json(serde_json::json!({
        "fact": fact,
        "raw_cause": k.interruption_evidence(fact).map_err(resume_error)?,
        "automatic_resumes_left": k.automatic_resumes_left(fact.attempt_id),
        "dispatch_origin": owner,
    })))
}

/// Periodic work of a mounted repository: expired cooldowns and due self-resumes.
pub(super) fn recovery_ticker() -> tokio::time::Interval {
    let mut tick = tokio::time::interval(RECOVERY_TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick
}

pub(super) fn run_recovery_tick(state: &AppState) {
    if state.shutting_down.load(Ordering::SeqCst) {
        return;
    }
    // Skipping one tick is fine; the projector pump must not wait for a busy kernel.
    let Ok(mut k) = state.kernel.try_lock() else {
        return;
    };
    let ts = now_ms();
    if let Err(e) = k.expire_cooldowns(ts) {
        tracing::error!(error = %e, "failed to expire cooldowns");
    }
    let by_setting = state
        .settings
        .try_read()
        .is_ok_and(|s| s.automation.auto_merge);
    let due = if by_setting {
        k.due_automatic_resumes(ts)
    } else {
        k.due_self_resumes(ts)
    };
    let handing_over = state.settings.try_read().is_ok_and(|s| s.fallback.enabled);
    if handing_over {
        let waiting = k.limited_attempts(ts);
        hand_over_limited(state, waiting.into_iter().filter(|t| !due.contains(t)).collect());
    }
    for target in due {
        let state = state.clone();
        tokio::spawn(async move {
            let origin = if by_setting {
                let session = ArbiterSession::by_setting(&state, "setting:auto-resume").await;
                ResumeOrigin::Human(Arc::new(session))
            } else {
                ResumeOrigin::SelfTriage
            };
            let req = ResumeRequest {
                target,
                origin,
                note: None,
                note_trust: None,
                driver: None,
            };
            if let Err((_, e)) = resume_attempt(state, req).await {
                tracing::warn!(attempt_id = target.attempt_id.0, error = %e, "self-resume refused");
            }
        });
    }
}

/// Goes on with tasks that stopped at a used-up quota, with the engine that can work now. Without
/// one they wait until the quota is back.
fn hand_over_limited(state: &AppState, limited: Vec<InterruptionTarget>) {
    for target in limited {
        let state = state.clone();
        tokio::spawn(async move {
            let Some(launch) = load_launch_note(&state, target.attempt_id).await else { return };
            let settings = state.settings.read().await.clone();
            let bot = settings.bots.iter().find(|b| Some(&b.id) == launch.meta.bot_id.as_ref());
            let Some(bot) = bot.filter(|_| settings.fallback.enabled) else { return };
            let driver = canonical_driver_id(&engine_now(&state, bot).await).to_string();
            let limits = crate::limits::Limits::of(&state.settings_path);
            if driver == launch.meta.driver || limits.until(&driver, now_ms()).is_some() {
                return;
            }
            let line = format!(
                "[status] The quota of '{}' is used up; '{driver}' goes on",
                launch.meta.driver
            );
            let session = ArbiterSession::by_setting(&state, "setting:fallback").await;
            let req = ResumeRequest {
                target,
                origin: ResumeOrigin::Human(Arc::new(session)),
                note: None,
                note_trust: None,
                driver: Some(driver),
            };
            match resume_attempt(state.clone(), req).await {
                Ok(_) => append_attempt_log(&state, target.attempt_id.0, line).await,
                Err((_, e)) => {
                    tracing::warn!(attempt_id = target.attempt_id.0, error = %e, "no engine took over");
                }
            }
        });
    }
}

/// Wakes parents whose children all ended or were interrupted before the restart.
pub(super) async fn wake_parents_on_mount(state: &AppState) {
    let waiting: Vec<AttemptId> = {
        let k = state.kernel.lock().await;
        k.attempts
            .values()
            .filter(|a| a.state == AttemptState::WaitingChildren)
            .map(|a| a.id)
            .collect()
    };
    for parent in waiting {
        tokio::spawn(wake_parent(state.clone(), parent));
    }
}

/// Cause of a turn that ended without a usable result.
pub(super) fn turn_cause(
    reason: InterruptionReason,
    exit_status: Option<i32>,
    retry_after_ms: Option<u64>,
    raw_cause: impl Into<String>,
) -> crate::orchestrator::InterruptionCause {
    crate::orchestrator::InterruptionCause {
        reason,
        exit_status,
        retry_after_ms,
        raw_cause: raw_cause.into(),
    }
}
