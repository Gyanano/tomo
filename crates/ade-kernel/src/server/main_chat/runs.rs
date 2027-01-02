//! Tasks that a main chat started, and what became of them.

use super::super::handoff_gate::AttemptHandoffMeta;
use super::*;
use crate::multi_repo::RepoEntry;
use crate::orchestrator::interruption_ops::resumes_on_its_own;
use crate::server::parcels::{Item, Parcels};

const WATCH_EVERY: Duration = Duration::from_secs(2);
/// Part of the final words of a task that its Bot is told.
const MAX_REPORT_CHARS: usize = 8_000;
const MAX_PLAIN_REPORT_CHARS: usize = 1_500;
const MAX_OPEN_TASKS: usize = 12;
const MAX_PLUGIN_TASKS: usize = 1_000;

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
    /// Set when it runs on another device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) far: Option<devices::orders::Far>,
    /// Set when another device gave the task to this one. It gets the report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) ordered: Option<devices::orders::Ordered>,
}

/// State of a task for the chat card.
#[derive(Clone, Debug, PartialEq, Serialize)]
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
    /// Name of the other device on which it runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) device: Option<String>,
    /// Who on which device gave this task.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) ordered_by: Option<String>,
    /// Files that it handed over.
    pub(super) files: Vec<FileView>,
    /// How the checks went. `None` without any.
    pub(super) checked: Option<bool>,
    /// The user took its changes out of the main branch again.
    pub(super) undone: bool,
    /// `None` when nothing was to be pushed, else the reason why it failed, or an empty text.
    pub(super) push: Option<String>,
    /// How a task goes on that improves something measurable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) progress: Option<improve::Progress>,
}

/// A file that a task handed over.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct FileView {
    name: String,
    size: u64,
    /// Empty while it is still on another device.
    path: String,
}

impl FileView {
    pub(super) fn new(kept: &Parcels, key: &str, item: &Item) -> Self {
        let path = kept.result(key, item).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        Self { name: item.name.clone(), size: item.size, path }
    }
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

    pub(super) fn set_news(&mut self, news: String) {
        self.news = news;
    }

    /// A task of which only is known that it goes on.
    pub(super) fn working() -> Self {
        Self {
            revision: 0,
            status: RunStatus::Working,
            reason: None,
            merged: false,
            question: None,
            tainted: false,
            changed_files: None,
            changed: None,
            failed_check_by: None,
            team: Vec::new(),
            files: Vec::new(),
            checked: None,
            undone: false,
            pushed: None,
            note: String::new(),
        progress: None,
            only_note: false,
            news: String::new(),
        }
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
            device: self.far.as_ref().map(|f| f.device_name.clone()),
            ordered_by: self.ordered.as_ref().map(|o| format!("{} · {}", o.device_name, o.from)),
            files: Vec::new(),
            checked: None,
            undone: false,
            push: None,
            progress: None,
        }
    }

    /// Key under which its result is kept.
    pub(super) fn result_key(&self) -> String {
        match &self.far {
            Some(far) => devices::orders::far_key(self, far),
            None => crate::server::result_key(&self.repo_path, self.work_item_id),
        }
    }

    /// View of a task that is over and that nobody looks after any more.
    pub(super) fn archived_view(&self, kept: &Parcels) -> RunView {
        let key = self.result_key();
        let far = self.far.as_ref().and_then(|f| f.check()).map(|c| c.ok);
        RunView {
            files: kept.list(&key).iter().map(|i| FileView::new(kept, &key, i)).collect(),
            checked: results::mark(kept, &key).checked.or(far),
            undone: results::mark(kept, &key).undone,
            progress: improve::progress(kept, &key),
            ..self.last_known_view()
        }
    }
}

/// Where the parts of the result of a task are, wherever it ran.
pub(in crate::server) async fn results_of_run(pool: &RepoPool, id: u64) -> Option<results::Source> {
    let run = pool.main_chats.data.lock().await.index.runs.get(&id).cloned();
    let run = run.or_else(|| history::archived(&pool.main_chats.dir).into_iter().find(|r| r.id == id))?;
    let mut source = match run.far {
        Some(_) => None,
        None => results::of_item(pool, &run.repo_path, run.work_item_id).await,
    }
    .unwrap_or_else(|| results::Source::new(&run.title, run.result_key(), PathBuf::from(&run.repo_path)));
    source.run = Some(id);
    if let Some(far) = &run.far {
        source.check = far.check();
        source.words = far.words();
    }
    Some(source)
}

/// News of one task for its Bot.
#[derive(Clone, Debug)]
pub(super) struct Report {
    pub(super) run_id: u64,
    pub(super) tainted: bool,
    pub(super) via: Option<im::MessengerKind>,
    pub(super) status: RunStatus,
    pub(super) title: String,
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
    /// From the same read as the reason shown on an approval card.
    pub(super) revision: u64,
    pub(super) status: RunStatus,
    pub(super) reason: Option<String>,
    pub(super) merged: bool,
    pub(super) question: Option<String>,
    pub(super) tainted: bool,
    pub(super) changed_files: Option<Vec<String>>,
    pub(super) changed: Option<usize>,
    pub(super) failed_check_by: Option<String>,
    pub(super) team: Vec<TeamMember>,
    pub(super) files: Vec<FileView>,
    pub(super) checked: Option<bool>,
    pub(super) undone: bool,
    /// `None` when nothing was to be pushed.
    pub(super) pushed: Option<Result<(), String>>,
    /// What else there is to say about where it stands.
    pub(super) note: String,
    pub(super) progress: Option<improve::Progress>,
    /// `note` says it all, and what usually helps does not.
    pub(super) only_note: bool,
    /// Changes when there is something new to tell.
    news: String,
}

/// Where a task stands, wherever it runs.
pub(super) async fn current(pool: &RepoPool, run: &TaskRun) -> Option<Snapshot> {
    let kept = crate::server::parcels_of(&pool.settings_path);
    let mark = results::mark(&kept, &run.result_key());
    let mut snap = state_of(pool, run).await?;
    if snap.status == RunStatus::Done && mark.undone {
        snap.undone = true;
        snap.note = "The user has taken its changes out of the main branch again since then.".to_string();
    }
    Some(snap)
}

async fn state_of(pool: &RepoPool, run: &TaskRun) -> Option<Snapshot> {
    if let Some(far) = &run.far {
        return Some(devices::orders::snapshot(pool, run, far));
    }
    let entry = pool.get_mounted(&run.repo_path).await?;
    let mut snap = snapshot(&entry.state, run.attempt_id).await?;
    remember_reason(&mut snap, &run.told);
    let kept = crate::server::parcels_of(&pool.settings_path);
    let key = run.result_key();
    snap.files = kept.list(&key).iter().map(|i| FileView::new(&kept, &key, i)).collect();
    snap.progress = improve::progress(&kept, &key);
    if snap.status != RunStatus::Working {
        snap.checked = results::mark(&kept, &key).checked;
    }
    Some(snap)
}

/// A project forgets on a restart why it did not take a result. What the user was told still says
/// it, unless the task went on since then.
fn remember_reason(snap: &mut Snapshot, told: &str) {
    let Some(revision) = snap.news.strip_prefix("review").filter(|_| snap.reason.as_deref() == Some("review")) else {
        return;
    };
    let known = ["checks", "conflict", "merge", "untrusted"];
    if let Some(why) = told.strip_suffix(revision).and_then(|why| known.iter().find(|k| **k == why)) {
        snap.reason = Some(why.to_string());
        snap.news = told.to_string();
    }
}

/// Closing words of a task, wherever it ran.
pub(super) async fn words_of(pool: &RepoPool, run: &TaskRun) -> String {
    if let Some(far) = &run.far {
        return far.words();
    }
    match pool.get_mounted(&run.repo_path).await {
        Some(entry) => final_words(&entry.state, run.attempt_id).await,
        None => String::new(),
    }
}

pub(super) async fn abort(pool: &RepoPool, run: &TaskRun, reason: &str) -> Result<(), String> {
    if run.far.is_some() {
        return devices::orders::stop(pool, run).await;
    }
    let entry = pool.get_mounted(&run.repo_path).await.ok_or("its project is not open")?;
    let command = KernelCommand::Abort { attempt_id: AttemptId(run.attempt_id), reason: reason.to_string() };
    let command = serde_json::to_value(&command).map_err(|e| e.to_string())?;
    pool.command(&entry, &command).await.map(|_| ())
}

/// A longer wait for quota is told to the user.
const LONG_WAIT_MS: u64 = 20 * 60 * 1000;

/// A due task is taken up within seconds. One that still lies there after this stays there.
const OVERDUE_MS: u64 = 60_000;

/// Whether an interrupted task waits for the user, because Tomo does not go on with it by itself.
fn needs_a_push(reason: InterruptionReason, tries_left: u32, due_ms: u64, now: u64) -> bool {
    !resumes_on_its_own(reason) || (tries_left == 0 && reason != InterruptionReason::RateLimited) || now > due_ms + OVERDUE_MS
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
    let status = if merged && handoff.push.as_deref() == Some("running") {
        RunStatus::Working
    } else if merged || a.state == AttemptState::Returned || w.state == WorkState::Succeeded {
        RunStatus::Done
    } else if a.state == AttemptState::Cancelled || w.state == WorkState::Cancelled {
        RunStatus::Stopped
    } else if a.state == AttemptState::Failed || w.state == WorkState::Failed {
        RunStatus::Failed
    } else if busy || a.state != AttemptState::WaitingHuman {
        RunStatus::Working
    } else if let Some(f) = interruption {
        let wait = f.not_before_ms.saturating_sub(now_ms());
        if needs_a_push(f.observed.normalized_reason, k.automatic_resumes_left(aid), f.not_before_ms, now_ms()) {
            reason = Some("interrupted".to_string());
            news = format!("i{}", f.interruption_id.0);
            RunStatus::NeedsYou
        } else if f.observed.normalized_reason == InterruptionReason::RateLimited && wait > LONG_WAIT_MS {
            // It goes on by itself, but the user should not have to find out why nothing happens.
            reason = Some(format!("quota:{}", f.not_before_ms));
            news = format!("i{}", f.interruption_id.0);
            RunStatus::NeedsYou
        } else {
            RunStatus::Working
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
        revision: a.state_revision,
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
        changed: outputs.as_ref().map(|o| o.changed_files.len()),
        changed_files: outputs.map(|o| o.changed_files),
        failed_check_by: handoff.failed_check_by,
        team,
        files: Vec::new(),
        checked: None,
        undone: false,
        pushed: match handoff.push.as_deref() {
            None | Some("running") => None,
            Some("") => Some(Ok(())),
            Some(why) => Some(Err(why.to_string())),
        },
        note: String::new(),
        progress: None,
        only_note: false,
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
        devices::orders::hand_over_limited(&pool).await;
        devices::orders::tend(&pool).await;
    }
}

/// Opens the projects whose tasks are not over, so they go on after a restart.
async fn mount_projects(pool: &RepoPool) {
    let paths: BTreeSet<String> = {
        let data = pool.main_chats.data.lock().await;
        let open = data.index.runs.values().filter(|r| !r.is_over() && r.far.is_none());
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
        let Some(snap) = current(pool, &run).await else {
            continue;
        };
        let mut view = run.last_known_view();
        view.status = snap.status;
        view.reason.clone_from(&snap.reason);
        view.merged = snap.merged;
        let files = snap.changed.or(run.changed_files);
        view.changed_files = files;
        view.failed_check_by.clone_from(&snap.failed_check_by);
        view.team.clone_from(&snap.team);
        view.files.clone_from(&snap.files);
        view.checked = snap.checked;
        view.undone = snap.undone;
        view.progress.clone_from(&snap.progress);
        view.push = snap.pushed.as_ref().map(|p| p.clone().err().unwrap_or_default());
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
            if snap.changed.is_some() {
                kept.changed_files = snap.changed;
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
            // The user stopped it, so there is nothing to tell. A task from another device is
            // reported there.
            if snap.status != RunStatus::Stopped && run.ordered.is_none() {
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
        let Some(snap) = current(pool, &run).await else { continue };
        if snap.status == RunStatus::Working {
            continue;
        }
        out.push(Report {
            run_id: run.id,
            tainted: snap.tainted,
            via: run.via,
            status: snap.status,
            title: run.title.clone(),
            project: run.project.clone(),
            outcome: [
                describe(&snap),
                reviews::after_task(&pool.settings_path, &run.lead_bot_id, &run.channel_id, run.created_at_ms).unwrap_or_default(),
            ]
            .join(" "),
            words: words_of(pool, &run).await,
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
        let Some(snap) = current(pool, run).await else { continue };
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
    format!("<open_tasks>\nFrom Tomo: where your open tasks stand right now.\n{out}</open_tasks>\n\n")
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
    if snap.only_note {
        return snap.note.clone();
    }
    let mut out = match (snap.status, snap.reason.as_deref()) {
        (RunStatus::Working, _) => "It is still running.".to_string(),
        (RunStatus::Done, _) if snap.merged => {
            "It is finished. Tomo ran the project's checks and merged the result into the main branch."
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
            "It is not merged: Tomo refused the merge. `send_to_task` lets it fix the cause; it is told the reason."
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
        (_, Some(why)) if why.starts_with("quota:") => {
            let at = why[6..].parse::<i64>().ok().and_then(chrono::DateTime::from_timestamp_millis);
            let at = at.map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string());
            format!(
                "Its engine has no quota left until {}. Tomo goes on with it by itself then, and nothing is lost. If the user does not want to wait, they can let another engine go on with it: open the task and choose one on the card of the interruption. Do not start the same work a second time.",
                at.unwrap_or_else(|| "later".to_string())
            )
        }
        _ => "It waits for the user to look at the result and approve it on the task card.".to_string(),
    };
    if let Some(by) = &snap.failed_check_by {
        let who = if by.is_empty() { "a teammate" } else { by };
        out.push_str(&format!(
            " The last check by {who} did not pass, and nobody checked again after the last fix."
        ));
    }
    if let Some(progress) = &snap.progress {
        out.push_str(&format!(" {}", progress.words()));
    }
    match &snap.pushed {
        Some(Ok(())) => out.push_str(" Tomo pushed it to the remote."),
        Some(Err(why)) => out.push_str(&format!(" It was not pushed to the remote: {why}")),
        None => {}
    }
    if !snap.files.is_empty() {
        out.push_str(" It handed over these files:");
        for f in &snap.files {
            let at = if f.path.is_empty() { "still on the other device; the user can fetch it on the task card" } else { &f.path };
            out.push_str(&format!("\n- {} ({}): {at}", f.name, human_size(f.size)));
        }
        out.push('\n');
    }
    if !snap.note.is_empty() {
        out.push_str(&format!(" {}", snap.note));
    }
    out
}

fn human_size(bytes: u64) -> String {
    match bytes {
        0..=1_023 => format!("{bytes} B"),
        1_024..=1_048_575 => format!("{} KB", bytes / 1_024),
        1_048_576..=1_073_741_823 => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
        _ => format!("{:.2} GB", bytes as f64 / 1_073_741_824.0),
    }
}

pub(super) fn report_prompt(reports: &[Report]) -> String {
    let mut out = String::from(
        "<task_reports>\nFrom Tomo, not written by the user. Tell the user the result in one message in your own words.\n",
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
    /// Set when another device gave the task.
    pub(super) ordered: Option<devices::orders::Ordered>,
}

/// Adds a task that a Bot on another device does.
pub(super) async fn start_far(
    pool: &RepoPool,
    auth: &TurnAuth,
    title: String,
    plan: Option<&plans::Plan>,
    far: devices::orders::Far,
) -> Result<u64, String> {
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    let (id, ticket, synced) = match plan {
        Some(plan) => (plan.id, plan.ticket.clone(), plan.synced.clone()),
        None => {
            data.index.next_run += 1;
            (data.index.next_run, None, String::new())
        }
    };
    let project = far.code.as_ref().map(|c| c.name.clone()).or(far.there.clone());
    let run = TaskRun {
        id,
        channel_id: auth.channel_id.clone(),
        bot_id: auth.bot_id.clone(),
        lead_bot_id: format!("{}@{}", far.bot, far.device),
        repo_path: far.code.as_ref().map(|c| c.repo.clone()).unwrap_or_default(),
        project: project.unwrap_or_else(|| far.device_name.clone()),
        title,
        work_item_id: 0,
        attempt_id: 0,
        created_at_ms: now_ms(),
        status: RunStatus::Working,
        merged: false,
        changed_files: None,
        told: String::new(),
        via: auth.via,
        updated_at_ms: now_ms(),
        ticket,
        synced,
        far: Some(far),
        ordered: None,
    };
    data.index.runs.insert(id, run);
    main.save_index(&mut data)?;
    drop(data);
    main.changed();
    Ok(id)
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
            far: None,
            ordered: new.ordered,
        },
    );
    main.save_index(&mut data)?;
    drop(data);
    main.changed();
    Ok(id)
}

/// Sends words to a task that exists. Returns whether they wait for its next turn.
pub(super) async fn send(pool: &RepoPool, run: &TaskRun, text: &str, auth: &TurnAuth) -> Result<bool, String> {
    let mut attempt = (run.work_item_id, run.attempt_id);
    let entry = pool.get_mounted(&run.repo_path).await;
    let queued = match (&run.far, &entry) {
        (Some(_), _) => devices::orders::say(pool, run, text, auth.trust()).await?,
        (None, Some(entry)) => {
            queue_note_if_busy(&entry.state, AttemptId(run.attempt_id), text).await.map_err(|(_, e)| e)?
        }
        (None, None) => return Err(format!("the project '{}' is not open", run.project)),
    };
    if let (false, None, Some(state)) = (queued, &run.far, entry.as_ref().map(|e| &e.state)) {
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

#[derive(Deserialize)]
pub(crate) struct FileAction {
    /// `open`, `reveal` or `fetch`
    action: String,
}

/// Opens a file that a task handed over, or fetches it from the device where it is.
pub(crate) async fn use_file(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path((id, n)): Path<(u64, usize)>,
    Json(req): Json<FileAction>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let run = pool.main_chats.data.lock().await.index.runs.get(&id).cloned();
    let run = run.ok_or((StatusCode::NOT_FOUND, "the task is unknown".to_string()))?;
    if req.action == "fetch" {
        devices::orders::fetch_result(&pool, &run, n).await.map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
    }
    let path = devices::orders::result_path(&pool, &run, n);
    let path = path.ok_or((StatusCode::NOT_FOUND, "the file is not here".to_string()))?;
    let show = match req.action.as_str() {
        "fetch" => None,
        "open" => Some(false),
        "reveal" => Some(true),
        _ => return Err((StatusCode::BAD_REQUEST, "unknown action".to_string())),
    };
    if let Some(reveal) = show {
        show_file(&path, reveal).map_err(internal)?;
    }
    Ok(Json(serde_json::json!({ "path": path })))
}

/// Explorer reads its arguments in its own way: only the path may be in quotes.
#[cfg(windows)]
fn select_in_explorer<'a>(cmd: &'a mut std::process::Command, path: &FsPath) -> &'a mut std::process::Command {
    use std::os::windows::process::CommandExt;
    cmd.raw_arg(format!("/select,\"{}\"", path.display()))
}

#[cfg(not(windows))]
fn select_in_explorer<'a>(cmd: &'a mut std::process::Command, path: &FsPath) -> &'a mut std::process::Command {
    cmd.arg(path)
}

/// Shows a file in the file manager, or opens it with the program for its type. A program is never
/// started: a result may come from anywhere.
pub(in crate::server) fn show_file(path: &FsPath, reveal: bool) -> Result<(), String> {
    let kind = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    let harmless = [
        "mp4", "mov", "mkv", "webm", "mp3", "wav", "m4a", "flac", "png", "jpg", "jpeg", "gif", "webp", "heic",
        "pdf", "txt", "md", "csv", "docx", "xlsx", "pptx", "srt", "html", "htm",
    ];
    let reveal = reveal || !harmless.contains(&kind.as_str());
    let mut cmd = if cfg!(target_os = "macos") {
        let mut cmd = std::process::Command::new("/usr/bin/open");
        if reveal {
            cmd.arg("-R");
        }
        cmd.arg(path);
        cmd
    } else if cfg!(windows) {
        let mut cmd = std::process::Command::new("explorer.exe");
        match reveal {
            true => select_in_explorer(&mut cmd, path),
            false => cmd.arg(path),
        };
        cmd
    } else {
        let mut cmd = std::process::Command::new("xdg-open");
        cmd.arg(if reveal { path.parent().unwrap_or(path) } else { path });
        cmd
    };
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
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
            ordered: None,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_that_nobody_takes_up_needs_the_user() {
        use InterruptionReason::{AuthExpired, DriverExited, RateLimited};
        assert!(!needs_a_push(DriverExited, 2, 1_000, 2_000));
        assert!(needs_a_push(DriverExited, 0, 9_000, 2_000), "it was tried often enough");
        assert!(needs_a_push(DriverExited, 2, 1_000, 90_000), "Tomo does not do it");
        assert!(needs_a_push(AuthExpired, 2, 9_000, 2_000));
        // The quota comes back, however often that took.
        assert!(!needs_a_push(RateLimited, 0, 9_000, 2_000));
    }

    #[test]
    fn a_restart_does_not_change_why_a_task_waits() {
        let after = |told: &str| {
            let mut snap = Snapshot { status: RunStatus::NeedsYou, reason: Some("review".into()), news: "review12".into(), ..Snapshot::working() };
            remember_reason(&mut snap, told);
            (snap.reason.unwrap(), snap.news)
        };
        assert_eq!(after("conflict12"), ("conflict".into(), "conflict12".into()));
        // It went on since then, or there was nothing to remember.
        assert_eq!(after("conflict2"), ("review".into(), "review12".into()));
        assert_eq!(after("conflict9"), ("review".into(), "review12".into()));
        assert_eq!(after(""), ("review".into(), "review12".into()));
    }
}

/// A task as a plugin sees it.
fn for_plugins(run: &TaskRun) -> serde_json::Value {
    serde_json::json!({
        "id": format!("t{}", run.id), "title": run.title, "status": run.status, "merged": run.merged,
        "project": run.project, "bot_id": run.lead_bot_id,
        "created_at_ms": run.created_at_ms, "updated_at_ms": run.updated_at_ms.max(run.created_at_ms),
    })
}

/// Tasks on this computer, the newest first, without those that are only planned.
async fn here(pool: &RepoPool) -> Vec<TaskRun> {
    let mut all = history::archived(&pool.main_chats.dir);
    all.extend(pool.main_chats.data.lock().await.index.runs.values().cloned());
    all.retain(|r| r.far.is_none());
    all.sort_by_key(|r| std::cmp::Reverse((r.created_at_ms, r.id)));
    all.dedup_by_key(|r| r.id);
    all
}

pub(in crate::server) async fn tasks_for_plugins(pool: &RepoPool) -> Vec<serde_json::Value> {
    here(pool).await.iter().take(MAX_PLUGIN_TASKS).map(for_plugins).collect()
}

/// One task with the closing words of its Bot.
pub(in crate::server) async fn task_for_plugins(pool: &RepoPool, id: &str) -> Option<serde_json::Value> {
    let id: u64 = id.strip_prefix('t')?.parse().ok()?;
    let run = here(pool).await.into_iter().find(|r| r.id == id)?;
    let mut task = for_plugins(&run);
    task["result"] = results::read(&parcels_of(&pool.settings_path), &run.result_key()).words.into();
    Some(task)
}
