//! Keeps Linear and the tasks of the main chats in step, so that another computer or a new member
//! can read there where a project stands.
//!
//! A project is synced only after the user turned it on. Its tasks and plans become tickets, and
//! their state and results follow. A ticket that is still open and carries the label `bot:<name>`
//! becomes a planned task of that Bot. TOMO has no public address, so it asks Linear regularly
//! instead of being told.

mod api;

use serde_json::{json, Value};

use self::api::{Api, Issue, LinearError, Workspace};
use super::im::{is_local, lock, Words};
use super::plans::Plan;
use super::*;

const URL: &str = "https://api.linear.app/graphql";
const FILE: &str = "linear.json";
const LOOK_EVERY: Duration = Duration::from_secs(3);
const PULL_EVERY: Duration = Duration::from_secs(60);
const WORKSPACE_LASTS: Duration = Duration::from_secs(1800);
/// A new ticket may be missing from an answer that Linear prepared before.
const SETTLED_AFTER_MS: u64 = 120_000;
const PAGE: usize = 100;
const MAX_WORDS: usize = 6_000;
const MAX_FOUND: usize = 20;
const LABEL: &str = "bot:";

/// The ticket of a task or a plan.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Ticket {
    /// Chosen here before the ticket exists, so that a repeated request does not create two.
    pub(super) id: String,
    /// Such as `ENG-12`. Empty until Linear has the ticket.
    #[serde(default)]
    pub(super) key: String,
    #[serde(default)]
    pub(super) url: String,
    /// It was there before the task.
    #[serde(default)]
    imported: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Project {
    team: String,
    /// Written before the title in brackets, because many teams keep several projects apart so.
    name: String,
    /// Tasks from before stay out of Linear.
    since_ms: u64,
}

/// What became of a plan that the user deleted here.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Dropped {
    ticket: Ticket,
    /// The ticket came from Linear, so it only loses its Bot. Otherwise it is canceled.
    imported: bool,
    bot: String,
}

/// What a Bot is called in Linear. No two Bots have the same handle, also when they share a name, and
/// the handle of a deleted Bot is not given to another one.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Tag {
    /// Name of the Bot when the handle was made.
    name: String,
    handle: String,
    #[serde(default)]
    label_id: Option<String>,
    /// Handle that the label in Linear shows.
    #[serde(default)]
    shown: String,
}

/// Gives every Bot its handle. A Bot with a new name gets a new handle. Returns whether any changed.
fn tag_bots(tags: &mut BTreeMap<String, Tag>, bots: &[BotProfile]) -> bool {
    let mut changed = false;
    for bot in bots {
        let name = bot.name.trim();
        if tags.get(&bot.id).is_some_and(|t| t.name == name) {
            continue;
        }
        let free = |handle: &str| {
            !tags.iter().any(|(id, t)| *id != bot.id && t.handle.to_lowercase() == handle.to_lowercase())
        };
        let numbered = (2..).map(|n| format!("{name}-{n}"));
        let handle = std::iter::once(name.to_string()).chain(numbered).find(|h| free(h));
        let tag = tags.entry(bot.id.clone()).or_default();
        (tag.name, tag.handle) = (name.to_string(), handle.unwrap_or_default());
        changed = true;
    }
    changed
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Book {
    /// By path of the repository.
    #[serde(default)]
    projects: BTreeMap<String, Project>,
    /// By ID of the Bot.
    #[serde(default)]
    tags: BTreeMap<String, Tag>,
    #[serde(default)]
    dropped: Vec<Dropped>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum SyncState {
    /// No project is synced, or Linear is turned off.
    #[default]
    Off,
    Ok,
    Offline,
    /// Linear does not accept the key.
    Login,
}

#[derive(Default)]
struct Now {
    state: SyncState,
    synced_at_ms: u64,
    workspace: Option<(Instant, Workspace)>,
    /// The next round asks Linear at once.
    hurry: bool,
}

pub(super) struct Linear {
    dir: PathBuf,
    book: std::sync::Mutex<Book>,
    now: std::sync::Mutex<Now>,
    pub(super) url: std::sync::Mutex<String>,
}

impl Linear {
    pub(super) fn load(dir: &FsPath) -> Self {
        let raw = std::fs::read(dir.join(FILE)).unwrap_or_default();
        // An address outside this computer is ignored: it would receive the key.
        let url = std::env::var("TOMO_LINEAR_URL").ok().filter(|u| is_local(u));
        Self {
            dir: dir.to_path_buf(),
            book: std::sync::Mutex::new(serde_json::from_slice(&raw).unwrap_or_default()),
            now: std::sync::Mutex::default(),
            url: std::sync::Mutex::new(url.unwrap_or_else(|| URL.to_string())),
        }
    }

    fn change<T>(&self, change: impl FnOnce(&mut Book) -> T) -> Result<T, String> {
        let mut book = lock(&self.book);
        let out = change(&mut book);
        let raw = serde_json::to_vec_pretty(&*book).map_err(|e| e.to_string())?;
        crate::memory::write_regular_atomic(&self.dir, FILE, &raw)?;
        Ok(out)
    }

    fn project(&self, repo_path: &str) -> Option<Project> {
        lock(&self.book).projects.get(repo_path).cloned()
    }

    /// How a task is synced, if at all. Whoever wrote a ticket hears of its task even when the
    /// ticket names no project.
    fn sync_of(&self, repo_path: &str, ticket: Option<&Ticket>, created_at_ms: u64) -> Option<Project> {
        if let Some(project) = self.project(repo_path) {
            return (ticket.is_some() || created_at_ms >= project.since_ms).then_some(project);
        }
        let (team, _) = ticket.filter(|t| t.imported)?.key.rsplit_once('-')?;
        let book = lock(&self.book);
        let same = book.projects.values().find(|p| p.team == team)?;
        Some(Project { name: String::new(), ..same.clone() })
    }

    /// Handles of the Bots, after giving one to every Bot that has none.
    fn tags(&self, settings: &UserSettings) -> BTreeMap<String, Tag> {
        let mut tags = lock(&self.book).tags.clone();
        if tag_bots(&mut tags, &settings.bots) {
            if let Err(e) = self.change(|book| tag_bots(&mut book.tags, &settings.bots)) {
                tracing::warn!(error = %e, "handles of Bots were not saved");
            }
        }
        tags
    }

    fn set_label(&self, bot_id: &str, label_id: Option<String>, shown: &str) {
        let saved = self.change(|book| {
            if let Some(tag) = book.tags.get_mut(bot_id) {
                (tag.label_id, tag.shown) = (label_id, shown.to_string());
            }
        });
        if let Err(e) = saved {
            tracing::warn!(error = %e, "the label of a Bot was not saved");
        }
    }

    fn is_on(&self) -> bool {
        !lock(&self.book).projects.is_empty()
    }

    /// Remembers what to do with the ticket of a plan that the user deleted.
    pub(super) fn drop_plan(&self, plan: &Plan) {
        let Some(ticket) = plan.ticket.clone().filter(|t| !t.key.is_empty()) else { return };
        let dropped = Dropped { ticket, imported: plan.imported, bot: plan.bot_id.clone() };
        if let Err(e) = self.change(|book| book.dropped.push(dropped)) {
            tracing::warn!(error = %e, "the ticket of a deleted plan stays as it is");
        }
    }

    fn set_state(&self, state: SyncState) -> bool {
        let mut now = lock(&self.now);
        let changed = now.state != state;
        now.state = state;
        changed
    }
}

async fn connect(pool: &RepoPool) -> Option<Api> {
    let settings = pool.settings.read().await.clone();
    if !settings.trackers.linear.enabled {
        return None;
    }
    let (_, key) = settings.resolve_linear_api_key()?;
    let url = lock(&pool.main_chats.linear.url).clone();
    let http = if is_local(&url) {
        reqwest::Client::builder().no_proxy().build().map_err(|e| e.to_string())
    } else {
        build_tracker_http_client(settings.auto_system_proxy, &settings.proxy_env_overrides())
    };
    Some(Api::new(http.ok()?, url, key))
}

async fn workspace(pool: &RepoPool, api: &Api) -> Result<Workspace, LinearError> {
    let linear = &pool.main_chats.linear;
    if let Some((at, known)) = &lock(&linear.now).workspace {
        if at.elapsed() < WORKSPACE_LASTS {
            return Ok(known.clone());
        }
    }
    let found = api.workspace().await?;
    lock(&linear.now).workspace = Some((Instant::now(), found.clone()));
    Ok(found)
}

/// ID of the label that stands for a Bot. The first use creates it. `None` for a deleted Bot that
/// never had one.
async fn label_of(
    pool: &RepoPool,
    api: &Api,
    settings: &UserSettings,
    bot_id: &str,
) -> Result<Option<String>, LinearError> {
    let linear = &pool.main_chats.linear;
    let Some(tag) = linear.tags(settings).remove(bot_id) else { return Ok(None) };
    if tag.label_id.is_some() {
        return Ok(tag.label_id);
    }
    let name = format!("{LABEL}{}", tag.handle);
    let known = workspace(pool, api).await?.labels.get(&name.to_lowercase()).cloned();
    let id = match known {
        Some(id) => id,
        None => api.create_label(&name).await?,
    };
    if let Some((_, workspace)) = &mut lock(&linear.now).workspace {
        workspace.labels.insert(name.to_lowercase(), id.clone());
    }
    linear.set_label(bot_id, Some(id.clone()), &tag.handle);
    Ok(Some(id))
}

/// Renames the labels of Bots that got a new name, so that their tickets stay theirs. A name that
/// somebody changed in Linear is left alone.
async fn rename_labels(pool: &RepoPool, api: &Api, settings: &UserSettings) -> Result<(), LinearError> {
    let linear = &pool.main_chats.linear;
    for (bot_id, tag) in linear.tags(settings) {
        let Some(id) = tag.label_id.filter(|_| tag.shown != tag.handle) else { continue };
        let kept = match api.rename_label(&id, &format!("{LABEL}{}", tag.handle)).await {
            Ok(()) => Some(id),
            // Such a label exists already, or this one was deleted.
            Err(LinearError::Refused(_)) => None,
            Err(e) => return Err(e),
        };
        linear.set_label(&bot_id, kept, &tag.handle);
        lock(&linear.now).workspace = None;
    }
    Ok(())
}

fn new_id() -> String {
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).expect("OS CSPRNG unavailable");
    uuid(raw)
}

fn uuid(mut raw: [u8; 16]) -> String {
    raw[6] = raw[6] & 0x0f | 0x40;
    raw[8] = raw[8] & 0x3f | 0x80;
    let hex = hex::encode(raw);
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

/// The same for the same words about the same ticket.
fn comment_id(ticket: &Ticket, mark: &str) -> String {
    let digest = Sha256::digest(format!("{}|{mark}", ticket.id));
    uuid(std::array::from_fn(|n| digest[n]))
}

/// Tickets are read by more people than the chat, so keys stay out of them.
fn scrub(text: &str) -> String {
    if text.contains("PRIVATE KEY-----") {
        return String::new();
    }
    const STARTS: [&str; 9] =
        ["sk-", "lin_api_", "lin_oauth_", "ghp_", "gho_", "github_pat_", "AIza", "AKIA", "xoxb-"];
    let token = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(token) {
        let (before, tail) = rest.split_at(at);
        let word = &tail[..tail.find(|c| !token(c)).unwrap_or(tail.len())];
        out.push_str(before);
        let secret = word.len() >= 16 && STARTS.iter().any(|s| word.starts_with(s));
        out.push_str(if secret { "[…]" } else { word });
        rest = &tail[word.len()..];
    }
    out.push_str(rest);
    out.chars().take(MAX_WORDS).collect()
}

fn titled(project: &Project, title: &str) -> String {
    if project.name.is_empty() {
        return title.to_string();
    }
    // Bots like to start a title with the project.
    let repeated = title.strip_prefix(&project.name).map(str::trim_start);
    let rest = repeated.and_then(|t| t.strip_prefix(['：', ':'])).map(str::trim_start);
    format!("[{}] {}", project.name, rest.filter(|t| !t.is_empty()).unwrap_or(title))
}

/// Splits `[project] title`.
fn untitled(title: &str) -> (Option<&str>, &str) {
    let split = title.trim().strip_prefix('[').and_then(|t| t.split_once(']'));
    match split {
        Some((name, rest)) if !rest.trim().is_empty() => (Some(name.trim()), rest.trim()),
        _ => (None, title.trim()),
    }
}

fn plan_mark(title: &str, note: &str) -> String {
    format!("plan:{}", &hex::encode(Sha256::digest(format!("{title}\n{note}")))[..16])
}

/// What Linear should know about a task. `None` while its state may be one in passing.
fn run_mark(run: &TaskRun) -> Option<String> {
    let settled = !run.told.is_empty();
    match run.status {
        RunStatus::Working => Some("working".to_string()),
        RunStatus::NeedsYou if settled => Some(format!("needs:{}", run.told)),
        RunStatus::Done if settled => Some("done".to_string()),
        RunStatus::Failed if settled => Some("failed".to_string()),
        RunStatus::Stopped => Some("stopped".to_string()),
        _ => None,
    }
}

fn bot_name(settings: &UserSettings, id: &str) -> String {
    let bot = settings.bots.iter().find(|b| b.id == id);
    bot.map_or_else(|| "TOMO".to_string(), |b| b.name.clone())
}

struct Say(bool);

impl Say {
    fn new(settings: &UserSettings, sample: &str) -> Self {
        Self(Words::pick(settings, sample).is_english())
    }

    fn pick<'a>(&self, zh: &'a str, en: &'a str) -> &'a str {
        if self.0 { en } else { zh }
    }

    fn signed(&self, body: &str, bot: &str) -> String {
        let from = self.pick("来自", "From");
        format!("{}\n\n{from} {bot} · TOMO", scrub(body).trim())
    }
}

/// Brings Linear up to date with the tasks and plans here.
async fn push(pool: &RepoPool, api: &Api) -> Result<(), LinearError> {
    let main = &pool.main_chats;
    let settings = pool.settings.read().await.clone();
    rename_labels(pool, api, &settings).await?;
    let wanted = |repo: &str, ticket: &Option<Ticket>, created: u64| {
        main.linear.sync_of(repo, ticket.as_ref(), created)
    };
    let (plans, runs) = {
        let data = main.data.lock().await;
        let plans: Vec<(Plan, Project)> = data
            .index
            .plans
            .values()
            .filter(|p| p.synced != plan_mark(&p.title, &p.note))
            .filter_map(|p| Some((p.clone(), wanted(p.repo_path.as_deref()?, &p.ticket, p.created_at_ms)?)))
            .collect();
        let runs: Vec<(TaskRun, Project, String)> = data
            .index
            .runs
            .values()
            .filter_map(|r| Some((r, run_mark(r)?)))
            .filter(|(r, mark)| r.synced != *mark)
            .filter_map(|(r, mark)| Some((r.clone(), wanted(&r.repo_path, &r.ticket, r.created_at_ms)?, mark)))
            .collect();
        (plans, runs)
    };
    for (plan, project) in plans {
        let ticket = own_ticket(pool, plan.id, &plan.ticket).await;
        let done = push_plan(pool, api, &settings, &plan, &project, &ticket).await;
        settle(pool, plan.id, &plan_mark(&plan.title, &plan.note), done).await?;
    }
    for (run, project, mark) in runs {
        let ticket = own_ticket(pool, run.id, &run.ticket).await;
        let done = push_run(pool, api, &settings, &run, &project, &ticket, &mark).await;
        settle(pool, run.id, &mark, done).await?;
    }
    let dropped = lock(&main.linear.book).dropped.clone();
    for gone in dropped {
        match drop_ticket(pool, api, &settings, &gone).await {
            Ok(()) | Err(LinearError::Refused(_)) => {}
            Err(e) => return Err(e),
        }
        let _ = main.linear.change(|b| b.dropped.retain(|d| d.ticket.id != gone.ticket.id));
    }
    Ok(())
}

/// The ticket of a task or plan. A new one is written down before Linear hears of it.
async fn own_ticket(pool: &RepoPool, id: u64, known: &Option<Ticket>) -> Ticket {
    if let Some(ticket) = known {
        return ticket.clone();
    }
    let ticket = Ticket { id: new_id(), ..Ticket::default() };
    keep(pool, id, |kept, _| *kept = Some(ticket.clone())).await;
    ticket
}

/// Changes ticket and mark of the task or plan `id`.
async fn keep(pool: &RepoPool, id: u64, change: impl FnOnce(&mut Option<Ticket>, &mut String)) {
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    if let Some(run) = data.index.runs.get_mut(&id) {
        change(&mut run.ticket, &mut run.synced);
    } else if let Some(plan) = data.index.plans.get_mut(&id) {
        change(&mut plan.ticket, &mut plan.synced);
    } else {
        return;
    }
    if let Err(e) = main.save_index(&mut data) {
        tracing::error!(error = %e, "failed to save the main chat index");
    }
    drop(data);
    main.changed();
}

/// Notes that Linear knows `mark`. What Linear refuses is not sent again.
async fn settle(
    pool: &RepoPool,
    id: u64,
    mark: &str,
    done: Result<Option<Ticket>, LinearError>,
) -> Result<(), LinearError> {
    let made = match done {
        Ok(made) => made,
        Err(LinearError::Refused(why)) => {
            tracing::warn!(id, why, "Linear refused a change of a ticket");
            None
        }
        Err(e) => return Err(e),
    };
    keep(pool, id, |ticket, synced| {
        if made.is_some() {
            *ticket = made;
        }
        *synced = mark.to_string();
    })
    .await;
    Ok(())
}

struct Draft<'a> {
    title: &'a str,
    body: &'a str,
    label: Option<String>,
    states: &'a [&'a str],
}

async fn create(
    pool: &RepoPool,
    api: &Api,
    project: &Project,
    ticket: &Ticket,
    draft: Draft<'_>,
) -> Result<Ticket, LinearError> {
    let space = workspace(pool, api).await?;
    let team = space.teams.get(&project.team);
    let team = team.ok_or_else(|| LinearError::Refused(format!("there is no team {}", project.team)))?;
    let input = json!({
        "id": ticket.id,
        "teamId": team.id,
        "title": titled(project, draft.title),
        "description": draft.body,
        "stateId": team.state(draft.states),
        "labelIds": draft.label.iter().collect::<Vec<_>>(),
    });
    let made = match api.create(input).await {
        // An earlier request may have arrived although its answer did not.
        Err(LinearError::Refused(why)) => {
            api.issue(&ticket.id).await?.ok_or(LinearError::Refused(why))?
        }
        other => other?,
    };
    Ok(Ticket { id: made.id, key: made.key, url: made.url, imported: false })
}

async fn push_plan(
    pool: &RepoPool,
    api: &Api,
    settings: &UserSettings,
    plan: &Plan,
    project: &Project,
    ticket: &Ticket,
) -> Result<Option<Ticket>, LinearError> {
    let bot = bot_name(settings, &plan.bot_id);
    if ticket.key.is_empty() {
        let body = Say::new(settings, &plan.title).signed(&plan.note, &bot);
        let label = label_of(pool, api, settings, &plan.bot_id).await?;
        let draft = Draft { title: &plan.title, body: &body, label, states: &["backlog", "unstarted"] };
        return create(pool, api, project, ticket, draft).await.map(Some);
    }
    let input = json!({ "title": titled(project, &plan.title), "description": scrub(&plan.note) });
    api.update(&ticket.id, input).await.map(|()| None)
}

async fn push_run(
    pool: &RepoPool,
    api: &Api,
    settings: &UserSettings,
    run: &TaskRun,
    project: &Project,
    ticket: &Ticket,
    mark: &str,
) -> Result<Option<Ticket>, LinearError> {
    let say = Say::new(settings, &run.title);
    let bot = bot_name(settings, &run.lead_bot_id);
    let states: &[&str] = match run.status {
        RunStatus::Working | RunStatus::NeedsYou => &["started"],
        RunStatus::Done => &["completed"],
        // Somebody else may take it over.
        RunStatus::Failed => &["unstarted", "backlog"],
        RunStatus::Stopped => &["canceled"],
    };
    let label = label_of(pool, api, settings, &run.lead_bot_id).await?;
    let entry = pool.get_mounted(&run.repo_path).await;
    let state = entry.as_ref().map(|e| &e.state);
    let made = if ticket.key.is_empty() {
        let prompt = match state {
            Some(s) => s.attempt_meta.read().await.get(&run.attempt_id).map(|m| m.prompt.clone()),
            None => None,
        };
        let body = say.signed(&prompt.unwrap_or_default(), &bot);
        let draft = Draft { title: &run.title, body: &body, label, states };
        Some(create(pool, api, project, ticket, draft).await?)
    } else {
        let space = workspace(pool, api).await?;
        let state_id = space.teams.get(&project.team).and_then(|t| t.state(states));
        let labels: Vec<String> = label.into_iter().collect();
        api.update(&ticket.id, json!({ "stateId": state_id, "addedLabelIds": labels })).await?;
        None
    };
    let words = match state {
        Some(s) => runs::final_words(s, run.attempt_id).await,
        None => String::new(),
    };
    let body = match run.status {
        RunStatus::Working => None,
        RunStatus::NeedsYou => {
            let snap = match state {
                Some(s) => runs::snapshot(s, run.attempt_id).await,
                None => None,
            };
            let question = snap.and_then(|s| s.question);
            Some(match question {
                Some(q) => format!("{}\n\n{q}", say.pick("需要用户决定：", "This needs a decision of the user:")),
                None => say
                    .pick("需要用户在 TOMO 里处理，任务才能继续。", "This waits for the user in TOMO.")
                    .to_string(),
            })
        }
        RunStatus::Done if run.merged && run.changed_files != Some(0) => {
            Some(format!("{}\n\n{words}", say.pick("已完成，检查通过，已合入本地主分支。", "Done. The checks passed and it is merged into the local main branch.")))
        }
        RunStatus::Done => Some(format!("{}\n\n{words}", say.pick("已完成，没有改动文件。", "Done. No files changed."))),
        RunStatus::Failed => Some(format!("{}\n\n{words}", say.pick("没有做成。", "This failed."))),
        RunStatus::Stopped => Some(say.pick("用户停止了这个任务。", "The user stopped this task.").to_string()),
    };
    if let Some(body) = body {
        let ticket = made.as_ref().unwrap_or(ticket);
        // The attempt tells the end of a continued task from the end before.
        let id = comment_id(ticket, &format!("{mark}|{}", run.attempt_id));
        api.comment(&id, &ticket.id, &say.signed(&body, &bot)).await?;
    }
    Ok(made)
}

async fn drop_ticket(
    pool: &RepoPool,
    api: &Api,
    settings: &UserSettings,
    gone: &Dropped,
) -> Result<(), LinearError> {
    let Some(issue) = api.issue(&gone.ticket.id).await? else { return Ok(()) };
    if !issue.is_open() {
        return Ok(());
    }
    if gone.imported {
        let Some(label) = label_of(pool, api, settings, &gone.bot).await? else { return Ok(()) };
        return api.update(&issue.id, json!({ "removedLabelIds": [label] })).await;
    }
    let state = workspace(pool, api).await?.teams.get(&issue.team).and_then(|t| t.state(&["canceled"]));
    api.update(&issue.id, json!({ "stateId": state })).await
}

/// Takes open tickets with the label of a Bot into its plan.
async fn pull(pool: &RepoPool, api: &Api) -> Result<(), LinearError> {
    let main = &pool.main_chats;
    let projects = lock(&main.linear.book).projects.clone();
    let teams: BTreeSet<&String> = projects.values().map(|p| &p.team).collect();
    let filter = json!({
        "team": { "key": { "in": teams } },
        "labels": { "some": { "name": { "startsWith": LABEL } } },
        "state": { "type": { "in": ["triage", "backlog", "unstarted"] } },
    });
    let (issues, all) = api.issues(filter, PAGE).await?;
    let settings = pool.settings.read().await.clone();
    let tags = main.linear.tags(&settings);
    let repos = pool.repo_paths().await;
    let dropped: BTreeSet<String> =
        lock(&main.linear.book).dropped.iter().map(|d| d.ticket.id.clone()).collect();
    let mut data = main.data.lock().await;
    let mut taken: BTreeSet<String> = history::archived(&main.dir)
        .iter()
        .chain(data.index.runs.values())
        .filter_map(|r| r.ticket.as_ref().map(|t| t.id.clone()))
        .collect();
    taken.extend(dropped);
    let mut changed = false;
    for issue in &issues {
        if taken.contains(&issue.id) {
            continue;
        }
        let Some(bot) = bot_of(&settings, &tags, issue) else { continue };
        let (name, title) = untitled(&issue.title);
        let title: String = title.chars().take(plans::MAX_TITLE_CHARS).collect();
        let note: String = issue.description.chars().take(plans::MAX_NOTE_CHARS).collect();
        let mark = plan_mark(&title, &note);
        let ticket = Ticket {
            id: issue.id.clone(),
            key: issue.key.clone(),
            url: issue.url.clone(),
            imported: true,
        };
        let known = data.index.plans.values_mut().find(|p| p.ticket.as_ref().is_some_and(|t| t.id == issue.id));
        if let Some(plan) = known {
            // A change that was made here and is not in Linear yet wins.
            if plan.imported && plan.synced == plan_mark(&plan.title, &plan.note) && plan.synced != mark {
                (plan.title, plan.note, plan.synced) = (title, note, mark);
                plan.outside |= !issue.mine;
                changed = true;
            }
            continue;
        }
        let repo = projects.iter().find(|(path, p)| {
            p.team == issue.team
                && name.is_some_and(|n| n.eq_ignore_ascii_case(&p.name))
                && repos.contains(path)
        });
        let repo_path = repo.map(|(path, _)| path.clone());
        data.index.next_run += 1;
        let id = data.index.next_run;
        let plan = Plan {
            id,
            channel_id: format!("bot:{}", bot.id),
            bot_id: bot.id.clone(),
            title: if repo_path.is_some() { title.clone() } else { issue.title.chars().take(plans::MAX_TITLE_CHARS).collect() },
            note: note.clone(),
            project: repo_path.as_deref().map(|p| runs::project_label(p, &repos)),
            repo_path,
            created_at_ms: now_ms(),
            ticket: Some(ticket),
            synced: String::new(),
            imported: true,
            outside: !issue.mine,
        };
        let synced = plan_mark(&plan.title, &plan.note);
        data.index.plans.insert(id, Plan { synced, ..plan });
        changed = true;
    }
    if all {
        // Started on another computer, finished, or given to somebody else.
        let open: BTreeSet<&String> = issues.iter().map(|i| &i.id).collect();
        let settled = now_ms().saturating_sub(SETTLED_AFTER_MS);
        let before = data.index.plans.len();
        data.index.plans.retain(|_, p| match &p.ticket {
            Some(t) if !t.key.is_empty() => open.contains(&t.id) || p.created_at_ms > settled,
            _ => true,
        });
        changed |= before != data.index.plans.len();
    }
    if changed {
        main.save_index(&mut data).map_err(LinearError::Offline)?;
        drop(data);
        main.changed();
    }
    Ok(())
}

fn bot_of<'a>(
    settings: &'a UserSettings,
    tags: &BTreeMap<String, Tag>,
    issue: &Issue,
) -> Option<&'a BotProfile> {
    let names: Vec<String> = issue
        .labels
        .iter()
        .filter_map(|l| l.to_lowercase().strip_prefix(LABEL).map(|n| n.trim().to_string()))
        .collect();
    settings.bots.iter().filter(|b| b.enabled).find(|b| {
        tags.get(&b.id).is_some_and(|tag| {
            tag.label_id.as_ref().is_some_and(|id| issue.label_ids.contains(id))
                || names.contains(&tag.handle.to_lowercase())
        })
    })
}

/// Whether the ticket of a plan may be started here. Another computer may have been faster.
pub(super) async fn check_free(pool: &RepoPool, plan: &Plan) -> Result<(), String> {
    let Some(ticket) = plan.ticket.as_ref().filter(|t| !t.key.is_empty()) else { return Ok(()) };
    let Some(api) = connect(pool).await else { return Ok(()) };
    match api.issue(&ticket.id).await {
        Ok(Some(issue)) if !issue.is_open() => Err(format!(
            "{} is “{}” in Linear already, so somebody else works on it or it is over",
            ticket.key, issue.state
        )),
        // Work must go on without Linear.
        _ => Ok(()),
    }
}

pub(super) async fn run(pool: RepoPool) {
    let linear = &pool.main_chats.linear;
    let mut pulled: Option<Instant> = None;
    while !pool.shutting_down.load(Ordering::SeqCst) {
        tokio::time::sleep(LOOK_EVERY).await;
        let api = if linear.is_on() { connect(&pool).await } else { None };
        let Some(api) = api else {
            linear.set_state(SyncState::Off);
            continue;
        };
        let due = std::mem::take(&mut lock(&linear.now).hurry)
            || pulled.is_none_or(|at| at.elapsed() >= PULL_EVERY);
        let done = async {
            push(&pool, &api).await?;
            if due {
                pull(&pool, &api).await?;
            }
            Ok(())
        };
        let (state, wait) = match done.await {
            Ok(()) => {
                if due {
                    pulled = Some(Instant::now());
                    lock(&linear.now).synced_at_ms = now_ms();
                }
                (SyncState::Ok, 0)
            }
            Err(LinearError::Limit(secs)) => (SyncState::Offline, secs.clamp(10, 3600)),
            Err(LinearError::Login) => (SyncState::Login, 60),
            Err(e) => {
                tracing::warn!(error = %e, "Linear is not up to date");
                (SyncState::Offline, 30)
            }
        };
        if linear.set_state(state) {
            pool.main_chats.changed();
        }
        for _ in 0..wait {
            if pool.shutting_down.load(Ordering::SeqCst) || lock(&linear.now).hurry {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

// Tools of a Bot.

async fn tool_api(pool: &RepoPool) -> Result<Api, String> {
    connect(pool).await.ok_or_else(|| "Linear is not connected in the settings of TOMO".to_string())
}

fn synced_teams(pool: &RepoPool) -> Result<BTreeSet<String>, String> {
    let book = lock(&pool.main_chats.linear.book);
    let teams: BTreeSet<String> = book.projects.values().map(|p| p.team.clone()).collect();
    match teams.is_empty() {
        true => Err("the user has not turned on the Linear sync for any project".to_string()),
        false => Ok(teams),
    }
}

fn short(issue: &Issue) -> Value {
    json!({ "ticket": issue.key, "title": issue.title, "state": issue.state, "labels": issue.labels, "url": issue.url })
}

pub(super) async fn find(pool: &RepoPool, words: &str, open_only: bool) -> Result<(Value, bool), String> {
    let api = tool_api(pool).await?;
    let mut filter = json!({ "team": { "key": { "in": synced_teams(pool)? } } });
    let words: Vec<Value> = words
        .split_whitespace()
        .map(|w| {
            json!({ "or": [
                { "title": { "containsIgnoreCase": w } },
                { "description": { "containsIgnoreCase": w } },
            ] })
        })
        .collect();
    if !words.is_empty() {
        filter["and"] = json!(words);
    }
    if open_only {
        filter["state"] = json!({ "type": { "nin": ["completed", "canceled", "duplicate"] } });
    }
    let (issues, all) = api.issues(filter, MAX_FOUND).await.map_err(|e| e.to_string())?;
    let outside = issues.iter().any(|i| !i.mine);
    let list: Vec<Value> = issues.iter().map(short).collect();
    Ok((json!({ "tickets": list, "more": !all }), outside))
}

/// The ticket `key`, if it is in a team that the user synced.
async fn ticket(pool: &RepoPool, api: &Api, key: &str) -> Result<Issue, String> {
    let key = key.trim().to_uppercase();
    let issue = api.issue(&key).await.map_err(|e| e.to_string())?;
    let issue = issue.ok_or_else(|| format!("there is no ticket {key}"))?;
    if !synced_teams(pool)?.contains(&issue.team) {
        return Err(format!("the user has not turned on the Linear sync for the team {}", issue.team));
    }
    Ok(issue)
}

pub(super) async fn read(pool: &RepoPool, key: &str) -> Result<(Value, bool), String> {
    let api = tool_api(pool).await?;
    let issue = ticket(pool, &api, key).await?;
    let comments = api.comments(&issue.id).await.map_err(|e| e.to_string())?;
    let outside = !issue.mine || comments.iter().any(|(_, mine, _)| !mine);
    let said: Vec<Value> = comments
        .iter()
        .map(|(name, _, body)| json!({ "by": name, "text": body.chars().take(MAX_WORDS).collect::<String>() }))
        .collect();
    let mut out = short(&issue);
    out["description"] = json!(issue.description.chars().take(MAX_WORDS * 2).collect::<String>());
    out["comments"] = json!(said);
    Ok((out, outside))
}

#[derive(Debug, Deserialize)]
pub(super) struct TicketChange {
    ticket: String,
    #[serde(default)]
    comment: Option<String>,
    /// `backlog`, `todo`, `in_progress`, `done` or `canceled`.
    #[serde(default)]
    state: Option<String>,
}

pub(super) async fn update(pool: &RepoPool, bot_id: &str, wanted: TicketChange) -> Result<Value, String> {
    let api = tool_api(pool).await?;
    let settings = pool.settings.read().await.clone();
    let issue = ticket(pool, &api, &wanted.ticket).await?;
    let comment = wanted.comment.as_deref().map(str::trim).filter(|c| !c.is_empty());
    if comment.is_none() && wanted.state.is_none() {
        return Err("give a comment or a state".to_string());
    }
    if let Some(state) = wanted.state.as_deref() {
        let kinds: &[&str] = match state {
            "backlog" => &["backlog"],
            "todo" => &["unstarted"],
            "in_progress" => &["started"],
            "done" => &["completed"],
            "canceled" => &["canceled"],
            _ => return Err("state must be backlog, todo, in_progress, done or canceled".to_string()),
        };
        let space = workspace(pool, &api).await.map_err(|e| e.to_string())?;
        let id = space.teams.get(&issue.team).and_then(|t| t.state(kinds));
        let id = id.ok_or_else(|| format!("the team has no state for {state}"))?;
        api.update(&issue.id, json!({ "stateId": id })).await.map_err(|e| e.to_string())?;
    }
    if let Some(comment) = comment {
        let body = Say::new(&settings, comment).signed(comment, &bot_name(&settings, bot_id));
        api.comment(&new_id(), &issue.id, &body).await.map_err(|e| e.to_string())?;
    }
    Ok(json!({ "ticket": issue.key, "status": "updated" }))
}

// Settings page.

async fn view(pool: &RepoPool) -> Value {
    let linear = &pool.main_chats.linear;
    let connected = connect(pool).await;
    let mut teams = Vec::new();
    let mut state = lock(&linear.now).state;
    if let Some(api) = &connected {
        match workspace(pool, api).await {
            Ok(space) => {
                teams = space.teams.iter().map(|(key, t)| json!({ "key": key, "name": t.name })).collect();
            }
            Err(LinearError::Login) => state = SyncState::Login,
            Err(_) => state = SyncState::Offline,
        }
    }
    let repos = pool.repo_paths().await;
    let projects = lock(&linear.book).projects.clone();
    let list: Vec<Value> = repos
        .iter()
        .map(|path| {
            let on = projects.get(path);
            let label = runs::project_label(path, &repos);
            json!({
                "repo_path": path,
                "project": label,
                "synced": on.is_some(),
                "team": on.map(|p| p.team.clone()),
                "name": on.map_or(label, |p| p.name.clone()),
            })
        })
        .collect();
    let synced_at_ms = lock(&linear.now).synced_at_ms;
    let settings = pool.settings.read().await.clone();
    let tags = linear.tags(&settings);
    let enabled = settings.bots.iter().filter(|b| b.enabled);
    let labels: Vec<String> =
        enabled.filter_map(|b| Some(format!("{LABEL}{}", tags.get(&b.id)?.handle))).collect();
    json!({ "labels": labels, "connected": connected.is_some(), "state": state, "synced_at_ms": synced_at_ms, "teams": teams, "projects": list })
}

pub(crate) async fn get_sync(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    Ok(Json(view(&pool).await))
}

#[derive(Debug, Deserialize)]
pub(crate) struct SyncRequest {
    repo_path: String,
    /// `None` turns the sync off.
    team: Option<String>,
    #[serde(default)]
    name: String,
}

pub(crate) async fn set_sync(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<SyncRequest>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let bad = |e: &str| (StatusCode::BAD_REQUEST, e.to_string());
    let name = req.name.trim().to_string();
    if name.chars().count() > 60 || name.contains(['[', ']', '\n', '\0']) {
        return Err(bad("the name must be short and without brackets"));
    }
    if !pool.repo_paths().await.contains(&req.repo_path) {
        return Err(bad("this project is not open"));
    }
    if let Some(team) = &req.team {
        let api = connect(&pool).await.ok_or_else(|| bad("Linear is not connected"))?;
        let space = workspace(&pool, &api).await;
        let space = space.map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
        if !space.teams.contains_key(team) {
            return Err(bad("this team does not exist"));
        }
    }
    let linear = &pool.main_chats.linear;
    linear
        .change(|book| match req.team {
            Some(team) => {
                let since_ms = book.projects.get(&req.repo_path).map_or_else(now_ms, |p| p.since_ms);
                book.projects.insert(req.repo_path, Project { team, name, since_ms });
            }
            None => {
                book.projects.remove(&req.repo_path);
            }
        })
        .map_err(internal)?;
    lock(&linear.now).hurry = true;
    Ok(Json(view(&pool).await))
}

#[cfg(test)]
mod tests;
