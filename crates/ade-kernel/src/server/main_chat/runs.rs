//! Tasks that a main chat started, and what became of them.

use super::super::handoff_gate::AttemptHandoffMeta;
use super::*;
use crate::multi_repo::RepoEntry;
use crate::orchestrator::interruption_ops::resumes_on_its_own;

const WATCH_EVERY: Duration = Duration::from_secs(2);
/// Part of the final words of a task that its Bot is told.
const MAX_REPORT_CHARS: usize = 8_000;
const MAX_PLAIN_REPORT_CHARS: usize = 1_500;
const MAX_OPEN_TASKS: usize = 12;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum RunStatus {
    #[default]
    Working,
    NeedsYou,
    Done,
    Failed,
    Stopped,
}

/// A task in a project that belongs to a main chat.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct TaskRun {
    pub(super) id: u64,
    pub(super) channel_id: String,
    pub(super) bot_id: String,
    /// Bot that leads the task.
    pub(super) lead_bot_id: String,
    pub(super) repo_path: String,
    pub(super) project: String,
    pub(super) title: String,
    pub(super) work_item_id: u64,
    pub(super) attempt_id: u64,
    pub(super) created_at_ms: u64,
    #[serde(default)]
    pub(super) status: RunStatus,
    #[serde(default)]
    pub(super) merged: bool,
    /// Kept here because the project forgets it on a restart. `None` when it was never known.
    #[serde(default)]
    pub(super) changed_files: Option<usize>,
    /// News the user knows about.
    #[serde(default)]
    pub(super) told: String,
    /// Messenger from which the user last gave the task something to do.
    #[serde(default)]
    pub(super) via: Option<im::MessengerKind>,
    /// When its status last changed.
    #[serde(default)]
    pub(super) updated_at_ms: u64,
    #[serde(default)]
    pub(super) ticket: Option<linear::Ticket>,
    /// What Linear was told last.
    #[serde(default)]
    pub(super) synced: String,
}

/// State of a task for the chat card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct RunView {
    pub(super) id: u64,
    pub(super) channel_id: String,
    pub(super) bot_id: String,
    pub(super) lead_bot_id: String,
    pub(super) repo_path: String,
    pub(super) project: String,
    pub(super) title: String,
    pub(super) work_item_id: u64,
    pub(super) attempt_id: u64,
    pub(super) created_at_ms: u64,
    pub(super) updated_at_ms: u64,
    pub(super) status: RunStatus,
    /// Why the task needs the user: `question`, `checks`, `conflict`, `merge`, `untrusted`,
    /// `interrupted` or `review`.
    pub(super) reason: Option<String>,
    pub(super) merged: bool,
    pub(super) changed_files: Option<usize>,
    pub(super) failed_check_by: Option<String>,
    pub(super) team: Vec<TeamMember>,
    pub(super) ticket: Option<linear::Ticket>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct TeamMember {
    attempt_id: u64,
    bot_id: Option<String>,
    title: String,
    state: String,
}

impl Snapshot {
    pub(super) fn news(&self) -> &str {
        &self.news
    }
}

impl TaskRun {
    pub(super) fn is_over(&self) -> bool {
        matches!(self.status, RunStatus::Done | RunStatus::Failed | RunStatus::Stopped)
    }

    pub(super) fn last_known_view(&self) -> RunView {
        RunView {
            id: self.id,
            channel_id: self.channel_id.clone(),
            bot_id: self.bot_id.clone(),
            lead_bot_id: self.lead_bot_id.clone(),
            repo_path: self.repo_path.clone(),
            project: self.project.clone(),
            title: self.title.clone(),
            work_item_id: self.work_item_id,
            attempt_id: self.attempt_id,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms.max(self.created_at_ms),
            status: self.status,
            reason: None,
            merged: self.merged,
            changed_files: self.changed_files,
            failed_check_by: None,
            team: Vec::new(),
            ticket: self.ticket.clone().filter(|t| !t.key.is_empty()),
        }
    }
}

/// News of one task for its Bot.
#[derive(Clone, Debug)]
pub(super) struct Report {
    pub(super) run_id: u64,
    pub(super) tainted: bool,
    pub(super) via: Option<im::MessengerKind>,
    title: String,
    project: String,
    outcome: String,
    words: String,
}

/// Name of a project, with its parent folder when another one has the same name.
pub(super) fn project_label(path: &str, all: &[String]) -> String {
    let parts = |p: &str| {
        let p = FsPath::new(p);
        let name = |x: Option<&std::ffi::OsStr>| x.unwrap_or_default().to_string_lossy().into_owned();
        (name(p.parent().and_then(FsPath::file_name)), name(p.file_name()))
    };
    let (parent, name) = parts(path);
    let shared = all.iter().any(|other| other != path && parts(other).1 == name);
    let generic = matches!(name.as_str(), "app" | "src" | "web" | "server");
    if (shared || generic) && !parent.is_empty() {
        format!("{parent}/{name}")
    } else {
        name
    }
}

/// What one attempt looks like now, from everything the project knows about it.
pub(super) struct Snapshot {
    pub(super) status: RunStatus,
    pub(super) reason: Option<String>,
    pub(super) merged: bool,
    pub(super) question: Option<String>,
    pub(super) tainted: bool,
    pub(super) changed_files: Option<Vec<String>>,
    pub(super) failed_check_by: Option<String>,
    pub(super) team: Vec<TeamMember>,
    /// Changes when there is something new to tell.
    news: String,
}

pub(super) async fn snapshot(state: &AppState, attempt_id: u64) -> Option<Snapshot> {
    let aid = AttemptId(attempt_id);
    let handoff: AttemptHandoffMeta = state
        .attempt_handoffs
        .read()
        .await
        .get(&attempt_id)
        .cloned()
        .unwrap_or_default();
    let outputs = state.attempt_outputs.read().await.get(&attempt_id).cloned();
    let meta = state.attempt_meta.read().await.clone();
    let busy = state.attempt_ops.lock().ok()?.get(&aid).is_some_and(|op| {
        !matches!(op, AttemptOpState::Idle | AttemptOpState::UnknownQuarantined)
    });
    let k = state.kernel.lock().await;
    let a = k.attempts.get(&aid)?;
    let w = k.work_items.get(&a.work_item_id)?;
    let question = k
        .pending_question(aid)
        .filter(|q| k.is_clarification_open(aid, q.ask_id))
        .map(|q| (q.ask_id.0, q));
    let interruption = a.interruption.as_ref();
    let mut reason = None;
    let mut news = String::new();
    let merged = a.state == AttemptState::Integrated;
    let status = if merged || a.state == AttemptState::Returned || w.state == WorkState::Succeeded {
        RunStatus::Done
    } else if a.state == AttemptState::Cancelled || w.state == WorkState::Cancelled {
        RunStatus::Stopped
    } else if a.state == AttemptState::Failed || w.state == WorkState::Failed {
        RunStatus::Failed
    } else if busy || a.state != AttemptState::WaitingHuman {
        RunStatus::Working
    } else if let Some(f) = interruption {
        if resumes_on_its_own(f.observed.normalized_reason) {
            RunStatus::Working
        } else {
            reason = Some("interrupted".to_string());
            news = format!("i{}", f.interruption_id.0);
            RunStatus::NeedsYou
        }
    } else if let Some((ask, _)) = question {
        reason = Some("question".to_string());
        news = format!("q{ask}");
        RunStatus::NeedsYou
    } else if handoff.preflight.as_deref() == Some("running") {
        RunStatus::Working
    } else {
        let why = handoff.blocked_by.clone().unwrap_or_else(|| "review".to_string());
        news = format!("{why}{}", a.state_revision);
        reason = Some(why);
        RunStatus::NeedsYou
    };
    if news.is_empty() && status != RunStatus::Working {
        news = format!("{status:?}{}", a.state_revision);
    }
    let team = k
        .attempts
        .values()
        .filter(|c| c.parent_attempt_id == Some(aid))
        .map(|c| {
            let m = meta.get(&c.id.0);
            TeamMember {
                attempt_id: c.id.0,
                bot_id: m.and_then(|m| m.bot_id.clone()),
                title: m.map(|m| m.title.clone()).unwrap_or_default(),
                state: format!("{:?}", c.state),
            }
        })
        .collect();
    let trust = k.execution_trust(aid).unwrap_or(TrustLevel::UntrustedExternal);
    Some(Snapshot {
        status,
        reason,
        merged,
        question: question.map(|(_, q)| {
            let options: Vec<String> = q
                .options
                .iter()
                .map(|o| format!("- {}: {}", o.label, o.effect.as_deref().unwrap_or_default()))
                .collect();
            format!("{}\n{}", q.question, options.join("\n"))
        }),
        tainted: trust == TrustLevel::UntrustedExternal,
        changed_files: outputs.map(|o| o.changed_files),
        failed_check_by: handoff.failed_check_by,
        team,
        news,
    })
}

/// Closing words of an attempt.
pub(super) async fn final_words(state: &AppState, attempt_id: u64) -> String {
    let kept = state
        .attempt_outputs
        .read()
        .await
        .get(&attempt_id)
        .and_then(|o| o.last_output_excerpt.clone());
    if let Some(words) = kept.filter(|w| !w.trim().is_empty()) {
        return words;
    }
    let events = state.attempt_events.read().await;
    events
        .get(&attempt_id)
        .into_iter()
        .flatten()
        .rev()
        .find(|e| e.kind.contains("assistant"))
        .map(|e| e.detail.clone())
        .unwrap_or_default()
}

/// Looks at every task regularly, keeps the cards current, and queues news for the Bots.
pub(super) async fn watch(pool: RepoPool) {
    mount_projects(&pool).await;
    wake_waiting(&pool).await;
    let mut seen_once: BTreeMap<u64, String> = BTreeMap::new();
    loop {
        tokio::time::sleep(WATCH_EVERY).await;
        if pool.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        look(&pool, &mut seen_once).await;
    }
}

/// Opens the projects whose tasks are not over, so they go on after a restart.
async fn mount_projects(pool: &RepoPool) {
    let paths: BTreeSet<String> = {
        let data = pool.main_chats.data.lock().await;
        let open = data.index.runs.values().filter(|r| !r.is_over());
        open.map(|r| r.repo_path.clone()).collect()
    };
    for path in paths {
        if pool.get_mounted(&path).await.is_none() {
            if let Err((_, e)) = pool.open_or_mount(PathBuf::from(&path), false, false).await {
                tracing::warn!(path, error = %e, "cannot open the project of a running task");
            }
        }
    }
}

/// Goes on with messages and reports that a restart interrupted.
async fn wake_waiting(pool: &RepoPool) {
    let channels: BTreeSet<String> = {
        let data = pool.main_chats.data.lock().await;
        let waiting = data.index.waiting.iter().filter(|(_, ids)| !ids.is_empty());
        let reports = data.index.reports.iter().filter(|(_, ids)| !ids.is_empty());
        waiting.chain(reports).map(|(c, _)| c.clone()).collect()
    };
    for channel in channels {
        let holds = pool.main_chats.holds.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if holds.get(&channel).is_some_and(|until| Instant::now() < *until) {
            continue;
        }
        turn::wake(pool, &channel);
    }
}

async fn look(pool: &RepoPool, seen_once: &mut BTreeMap<u64, String>) {
    let main = &pool.main_chats;
    let runs: Vec<TaskRun> = main.data.lock().await.index.runs.values().cloned().collect();
    let mut changed = false;
    let mut news: Vec<(TaskRun, Snapshot)> = Vec::new();
    for run in runs {
        let Some(entry) = pool.get_mounted(&run.repo_path).await else {
            continue;
        };
        let Some(snap) = snapshot(&entry.state, run.attempt_id).await else {
            continue;
        };
        let mut view = run.last_known_view();
        view.status = snap.status;
        view.reason.clone_from(&snap.reason);
        view.merged = snap.merged;
        let files = snap.changed_files.as_ref().map(Vec::len).or(run.changed_files);
        view.changed_files = files;
        view.failed_check_by.clone_from(&snap.failed_check_by);
        view.team.clone_from(&snap.team);
        {
            let mut views = main.views.lock().unwrap_or_else(|e| e.into_inner());
            if views.get(&run.id) != Some(&view) {
                views.insert(run.id, view);
                changed = true;
            }
        }
        let untold = !snap.news.is_empty() && snap.news != run.told;
        let differs = snap.status != run.status
            || snap.merged != run.merged
            || files != run.changed_files;
        if differs || untold {
            news.push((run, snap));
        }
    }
    if !news.is_empty() {
        let mut data = main.data.lock().await;
        for (run, snap) in news {
            let Some(kept) = data.index.runs.get_mut(&run.id) else { continue };
            // The Bot may have sent something to the task meanwhile.
            if kept.attempt_id != run.attempt_id || kept.told != run.told {
                continue;
            }
            if kept.status != snap.status {
                kept.updated_at_ms = now_ms();
            }
            kept.status = snap.status;
            kept.merged = snap.merged;
            if let Some(files) = &snap.changed_files {
                kept.changed_files = Some(files.len());
            }
            if snap.news.is_empty() || snap.news == run.told {
                continue;
            }
            // A state that lasts two looks is real; one in passing, such as the moment between the
            // last turn and the merge, is not.
            if seen_once.get(&run.id) != Some(&snap.news) {
                seen_once.insert(run.id, snap.news);
                continue;
            }
            seen_once.remove(&run.id);
            kept.told = snap.news;
            // The user stopped it, so there is nothing to tell.
            if snap.status != RunStatus::Stopped {
                let reports = data.index.reports.entry(run.channel_id.clone()).or_default();
                if !reports.contains(&run.id) {
                    reports.push(run.id);
                }
            }
        }
        if let Err(e) = main.save_index(&mut data) {
            tracing::error!(error = %e, "failed to save the main chat index");
        }
    }
    wake_waiting(pool).await;
    if changed {
        main.changed();
    }
}

/// Takes the queued news of a channel. News that is out of date by now is dropped.
pub(super) async fn take_reports(pool: &RepoPool, channel_id: &str, ids: &[u64]) -> Vec<Report> {
    let main = &pool.main_chats;
    let runs: Vec<TaskRun> = {
        let mut data = main.data.lock().await;
        if let Some(waiting) = data.index.reports.get_mut(channel_id) {
            waiting.retain(|id| !ids.contains(id));
        }
        data.index.reports.retain(|_, ids| !ids.is_empty());
        let _ = main.save_index(&mut data);
        ids.iter().filter_map(|id| data.index.runs.get(id).cloned()).collect()
    };
    let mut out = Vec::new();
    for run in runs {
        let Some(entry) = pool.get_mounted(&run.repo_path).await else { continue };
        let Some(snap) = snapshot(&entry.state, run.attempt_id).await else { continue };
        if snap.status == RunStatus::Working {
            continue;
        }
        out.push(Report {
            run_id: run.id,
            tainted: snap.tainted,
            via: run.via,
            title: run.title.clone(),
            project: run.project.clone(),
            outcome: describe(&snap),
            words: final_words(&entry.state, run.attempt_id).await,
        });
    }
    out
}

/// Where the open tasks of a chat stand at the start of a turn. The user can act on a task card
/// without a word in the chat, so the Bot must not rely on what was said before.
pub(super) async fn open_tasks(pool: &RepoPool, channel_id: &str, skip: &[Report]) -> String {
    let runs: Vec<TaskRun> = {
        let data = pool.main_chats.data.lock().await;
        let mine = data.index.runs.values().filter(|r| r.channel_id == channel_id && !r.is_over());
        mine.filter(|r| skip.iter().all(|s| s.run_id != r.id)).cloned().collect()
    };
    let mut out = String::new();
    for run in runs.iter().rev().take(MAX_OPEN_TASKS) {
        let Some(entry) = pool.get_mounted(&run.repo_path).await else { continue };
        let Some(snap) = snapshot(&entry.state, run.attempt_id).await else { continue };
        out.push_str(&format!(
            "- t{} “{}” in {}: {}\n",
            run.id,
            run.title,
            run.project,
            describe(&snap)
        ));
    }
    if out.is_empty() {
        return out;
    }
    format!("<open_tasks>\nFrom TOMO: where your open tasks stand right now.\n{out}</open_tasks>\n\n")
}

/// Queues news again whose turn did not run.
pub(super) async fn put_back(pool: &RepoPool, channel_id: &str, reports: &[Report]) {
    if reports.is_empty() {
        return;
    }
    let mut data = pool.main_chats.data.lock().await;
    let waiting = data.index.reports.entry(channel_id.to_string()).or_default();
    waiting.extend(reports.iter().map(|r| r.run_id));
    let _ = pool.main_chats.save_index(&mut data);
}

/// One plain sentence about where a task stands.
pub(super) fn describe(snap: &Snapshot) -> String {
    let mut out = match (snap.status, snap.reason.as_deref()) {
        (RunStatus::Working, _) => "It is still running.".to_string(),
        (RunStatus::Done, _) if snap.merged => {
            "It is finished. TOMO ran the project's checks and merged the result into the main branch."
                .to_string()
        }
        (RunStatus::Done, _) => "It is finished. It changed no files in the project.".to_string(),
        (RunStatus::Failed, _) => "It failed.".to_string(),
        (RunStatus::Stopped, _) => "It was stopped.".to_string(),
        (_, Some("question")) => format!(
            "It waits for an answer of the user:\n{}",
            snap.question.as_deref().unwrap_or_default()
        ),
        (_, Some("checks")) => {
            "It is not merged: the project's checks failed. `send_to_task` lets it fix them; it is told the reason."
                .to_string()
        }
        (_, Some("conflict")) => {
            "It is not merged: it conflicts with the main branch. `send_to_task` lets it resolve the conflict."
                .to_string()
        }
        (_, Some("merge")) => {
            "It is not merged: TOMO refused the merge. `send_to_task` lets it fix the cause; it is told the reason."
                .to_string()
        }
        (_, Some("untrusted")) => {
            "It is not merged: it read text from an outside source, so the user has to look at the changes and approve them on the task card."
                .to_string()
        }
        (_, Some("interrupted")) => {
            "It was interrupted and cannot go on by itself, for example because the sign-in of its engine expired. The user can continue it on the task card."
                .to_string()
        }
        _ => "It waits for the user to look at the result and approve it on the task card.".to_string(),
    };
    if let Some(by) = &snap.failed_check_by {
        let who = if by.is_empty() { "a teammate" } else { by };
        out.push_str(&format!(
            " The last check by {who} did not pass, and nobody checked again after the last fix."
        ));
    }
    out
}

pub(super) fn report_prompt(reports: &[Report]) -> String {
    let mut out = String::from(
        "<task_reports>\nFrom TOMO, not written by the user. Tell the user the result in one message in your own words.\n",
    );
    for r in reports {
        out.push_str(&format!(
            "\n## Task t{} “{}” in {}\n{}\n",
            r.run_id, r.title, r.project, r.outcome
        ));
        if !r.words.trim().is_empty() {
            let words: String = r.words.chars().take(MAX_REPORT_CHARS).collect();
            out.push_str(&format!("Its closing message:\n{words}\n"));
        }
    }
    out.push_str("</task_reports>\n");
    out
}

/// What the user reads when the Bot could not write a message about its tasks.
pub(super) fn plain_report(reports: &[Report]) -> String {
    let lines: Vec<String> = reports
        .iter()
        .map(|r| {
            let words: String = r.words.chars().take(MAX_PLAIN_REPORT_CHARS).collect();
            format!("**{}** ({})\n\n{words}", r.title, r.project)
        })
        .collect();
    lines.join("\n\n")
}

pub(super) struct NewTask {
    /// Plan that this task carries out. The task keeps its ID and ticket.
    pub(super) plan: Option<plans::Plan>,
    pub(super) channel_id: String,
    pub(super) bot_id: String,
    pub(super) lead: BotProfile,
    pub(super) title: String,
    pub(super) prompt: String,
    pub(super) trust: TrustLevel,
    pub(super) via: Option<im::MessengerKind>,
}

/// Creates a task in a project and adds it to the main chat.
pub(super) async fn start(pool: &RepoPool, entry: &RepoEntry, new: NewTask) -> Result<u64, String> {
    let settings = pool.settings.read().await.clone();
    let force_mock = new.lead.driver == "mock";
    let req = CreateTaskRequest {
        title: new.title.clone(),
        prompt: new.prompt,
        driver: None,
        drivers: None,
        bot_ids: Some(vec![new.lead.id.clone()]),
        best_of_n: 1,
        sandbox_tier: default_chat_sandbox_tier(&new.lead.sandbox_tier, force_mock),
        depends_on: Vec::new(),
        verify_recipe: default_verify_recipe(&entry.state, &settings).await,
        trust: Some(new.trust),
        external_source: None,
    };
    let channel = format!("bot:{}", new.lead.id);
    let made = create_task_internal(&entry.state, req, force_mock, Some(&channel), None, None)
        .await
        .map_err(|(_, e)| e)?;
    let attempt_id = *made
        .attempt_ids
        .first()
        .ok_or_else(|| "the task could not start".to_string())?;
    let all = pool.repo_paths().await;
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    let (id, ticket, synced) = match new.plan {
        Some(plan) => (plan.id, plan.ticket, plan.synced),
        None => {
            data.index.next_run += 1;
            (data.index.next_run, None, String::new())
        }
    };
    data.index.runs.insert(
        id,
        TaskRun {
            id,
            channel_id: new.channel_id,
            bot_id: new.bot_id,
            lead_bot_id: new.lead.id,
            repo_path: entry.repo_path.clone(),
            project: project_label(&entry.repo_path, &all),
            title: new.title,
            work_item_id: made.work_item_id,
            attempt_id,
            created_at_ms: now_ms(),
            status: RunStatus::Working,
            merged: false,
            changed_files: None,
            told: String::new(),
            via: new.via,
            updated_at_ms: now_ms(),
            ticket,
            synced,
        },
    );
    main.save_index(&mut data)?;
    drop(data);
    main.changed();
    Ok(id)
}

/// Sends words to a task that exists. Returns whether they wait for its next turn.
pub(super) async fn send(pool: &RepoPool, run: &TaskRun, text: &str, auth: &TurnAuth) -> Result<bool, String> {
    let entry = pool
        .get_mounted(&run.repo_path)
        .await
        .ok_or_else(|| format!("the project '{}' is not open", run.project))?;
    let state = &entry.state;
    let queued = queue_note_if_busy(state, AttemptId(run.attempt_id), text)
        .await
        .map_err(|(_, e)| e)?;
    let mut attempt = (run.work_item_id, run.attempt_id);
    if !queued {
        let session = ArbiterSession::by_setting(state, "main-chat").await;
        let derived = (auth.trust() == TrustLevel::UntrustedExternal).then_some(auth.trust());
        let sent = followup_attempt_internal(
            state.clone(),
            run.attempt_id,
            text.to_string(),
            None,
            derived,
            Arc::new(session),
        )
        .await
        .map_err(|(_, e)| e)?;
        attempt = (sent.work_item_id, sent.attempt_id);
    }
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    if let Some(kept) = data.index.runs.get_mut(&run.id) {
        (kept.work_item_id, kept.attempt_id) = attempt;
        kept.via = auth.via;
        if !queued {
            kept.status = RunStatus::Working;
            kept.merged = false;
            kept.changed_files = None;
            kept.told.clear();
            kept.updated_at_ms = now_ms();
        }
    }
    main.save_index(&mut data)?;
    drop(data);
    main.changed();
    Ok(queued)
}

/// Starts the task of a schedule and shows it in the main chat of its Bot.
pub(crate) async fn start_scheduled_task(
    pool: &RepoPool,
    entry: &RepoEntry,
    bot_id: Option<&str>,
    title: &str,
    prompt: &str,
    force_mock: bool,
) -> Result<(u64, u64), String> {
    let settings = pool.settings.read().await.clone();
    let installed = pool.installed_clis.read().await.clone();
    let enabled: Vec<BotProfile> = settings.bots.iter().filter(|b| b.enabled).cloned().collect();
    let lead = match bot_id {
        Some(id) => enabled.iter().find(|b| b.id == id).cloned(),
        None => addressed_bots(&enabled, &installed, "").into_iter().next(),
    }
    .ok_or_else(|| "the Bot of this schedule is not enabled".to_string())?;
    let lead = if force_mock { BotProfile { driver: "mock".to_string(), ..lead } } else { lead };
    let channel_id = format!("bot:{}", lead.id);
    let id = start(
        pool,
        entry,
        NewTask {
            plan: None,
            channel_id: channel_id.clone(),
            bot_id: lead.id.clone(),
            lead: lead.clone(),
            title: title.to_string(),
            prompt: prompt.to_string(),
            trust: TrustLevel::HumanAuthored,
            via: None,
        },
    )
    .await?;
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    let work_item = data.index.runs.get(&id).map_or(0, |r| r.work_item_id);
    let store = main.chat(&mut data, &channel_id)?;
    let message = store.append_system_event(
        channel_id,
        ChatSystemEvent::ScheduleStarted { name: title.to_string() },
        String::new(),
        now_ms(),
    );
    if let Some(m) = store.get_message_mut(message.id) {
        m.runs = vec![id];
    }
    store.save()?;
    drop(data);
    main.changed();
    Ok((work_item, message.id))
}
