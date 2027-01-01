//! Tasks that a Bot gives to a Bot on another device.
//!
//! Here such a task looks like any other: it has a card, a state and a report. The work happens
//! over there. Every step is noted before the next one, so a lost connection or a restart only
//! delays it. The code of a project goes along when the task needs it, and comes back merged.

use std::path::Path as StdPath;

use super::super::runs::{self, FileView, NewTask, RunStatus, Snapshot, TaskRun};
use super::super::tools::Tools;
use super::link::{call_within, FILE_LIMIT};
use super::*;
use crate::server::code::{self, Landed};
use crate::server::parcels::{self, Item, Parcels};
use crate::server::results::{self, Check};

/// Results up to this size are fetched at once, whatever the connection.
const FETCH_AT_ONCE: u64 = 64 * 1024 * 1024;
const MAX_WORDS: usize = 8_000;
/// How long a finished task stays among the news for the other device.
const REMEMBER_MS: u64 = 14 * 24 * 60 * 60 * 1000;
/// A quota that is back this soon is waited for.
const WORTH_WAITING_MS: u64 = 15 * 60 * 1000;

/// How the other device gets the code of the project.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in super::super) enum Way {
    /// From the remote when that is up to date, else from here.
    #[default]
    Auto,
    Github,
    Send,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in super::super) struct HomeCode {
    pub(in super::super) repo: String,
    pub(in super::super) name: String,
    #[serde(default)]
    pub(in super::super) way: Way,
    /// Unfinished work from which the task goes on.
    #[serde(default)]
    pub(in super::super) start: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in super::super) enum Home {
    Merged,
    Conflict(Vec<String>),
    Checks(String),
}

/// The part of a task that concerns the other device.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in super::super) struct Far {
    pub(in super::super) device: String,
    pub(in super::super) device_name: String,
    /// ID of the Bot over there.
    pub(in super::super) bot: String,
    pub(in super::super) request: String,
    pub(in super::super) from: String,
    pub(in super::super) prompt: String,
    pub(in super::super) trust: TrustLevel,
    #[serde(default)]
    pub(in super::super) code: Option<HomeCode>,
    /// Name of a project that only the other device has.
    #[serde(default)]
    pub(in super::super) there: Option<String>,
    #[serde(default)]
    pub(in super::super) materials: Vec<PathBuf>,
    /// Its ID over there, once it was accepted.
    #[serde(default)]
    pub(in super::super) run: Option<u64>,
    #[serde(default)]
    news: Option<OrderNews>,
    #[serde(default)]
    landed: Option<Home>,
    /// `None` without the switch, else what became of the push.
    #[serde(default)]
    pushed: Option<Result<(), String>>,
    #[serde(default)]
    files_settled: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    stopped: bool,
    /// Messages that followed the first one.
    #[serde(default)]
    says: u32,
}

/// Who gave this device a task.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in super::super) struct Ordered {
    pub(in super::super) device: String,
    pub(in super::super) device_name: String,
    pub(in super::super) from: String,
    request: String,
    #[serde(default)]
    says: u32,
}

/// State of an ordered task, for the device that ordered it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct OrderNews {
    status: RunStatus,
    reason: Option<String>,
    merged: bool,
    changed_files: Option<usize>,
    question: Option<String>,
    tainted: bool,
    failed_check_by: Option<String>,
    words: String,
    mark: String,
    files: Vec<Item>,
    says: u32,
    #[serde(default)]
    pushed: Option<Result<(), String>>,
    /// How the checks over there went.
    #[serde(default)]
    check: Option<Check>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Order {
    request: String,
    bot: String,
    title: String,
    prompt: String,
    trust: TrustLevel,
    from: String,
    code: Option<CodeOrder>,
    there: Option<String>,
    materials: Vec<Item>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CodeOrder {
    /// Tells the projects of the other device apart.
    key: String,
    name: String,
    branch: String,
    remote: Option<String>,
    /// The code is to come from the remote.
    github: bool,
    head: String,
    start: Option<String>,
    parcel: Option<Item>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Placed {
    Run(u64),
    /// The code is not there yet. Holds the commits that are.
    NeedsCode(Vec<String>),
}

#[derive(Serialize, Deserialize)]
pub(super) struct Say {
    text: String,
    trust: TrustLevel,
    /// Number of the message, so that a repeated one is not said twice.
    n: u32,
}

#[derive(Serialize, Deserialize)]
pub(super) struct CodeBack {
    tip: String,
    parcel: Option<Item>,
}

fn parcels(pool: &RepoPool) -> Parcels {
    crate::server::parcels_of(&pool.settings_path)
}

/// Key of the results of a task that runs elsewhere.
pub(in super::super) fn far_key(run: &TaskRun, far: &Far) -> String {
    format!("{}-t{}", far.device, run.id)
}

// ---------------------------------------------------------------------------------------------
// The side that orders
// ---------------------------------------------------------------------------------------------

impl Far {
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn new(
        (device, device_name): (String, String),
        bot: String,
        from: String,
        prompt: String,
        trust: TrustLevel,
        code: Option<HomeCode>,
        there: Option<String>,
        materials: Vec<PathBuf>,
    ) -> Result<Self, String> {
        Ok(Self {
            device, device_name, bot, from, prompt, trust, code, there, materials,
            request: random_hex(12)?,
            run: None,
            news: None,
            landed: None,
            pushed: None,
            files_settled: false,
            error: None,
            stopped: false,
            says: 0,
        })
    }

    /// The latest news, unless they are from before the last message to the task.
    fn current(&self) -> Option<&OrderNews> {
        self.news.as_ref().filter(|n| n.says == self.says)
    }

    pub(in super::super) fn words(&self) -> String {
        self.current().map(|n| n.words.clone()).unwrap_or_default()
    }

    /// How the checks went, first of all the ones that ran here.
    pub(in super::super) fn check(&self) -> Option<Check> {
        if let Some(Home::Checks(out)) = &self.landed {
            let (command, output) = out.split_once('\n').unwrap_or((out, ""));
            return Some(Check::new(command, false, output));
        }
        self.current()?.check.clone()
    }

    /// Whether something is left to do here.
    fn is_open(&self) -> bool {
        if self.stopped || self.error.is_some() {
            return false;
        }
        let Some(news) = self.current() else { return self.run.is_none() };
        news.status == RunStatus::Done && (self.wants_code(news) || !self.files_settled)
    }

    fn wants_code(&self, news: &OrderNews) -> bool {
        self.code.is_some() && news.merged && self.landed.is_none()
    }
}

/// What such a task looks like now, in the form of a task of this device.
pub(in super::super) fn snapshot(pool: &RepoPool, run: &TaskRun, far: &Far) -> Snapshot {
    let devices = &pool.main_chats.devices;
    let away = devices.condition(&far.device);
    let name = &far.device_name;
    let mut snap = Snapshot::working();
    snap.note = format!("It runs on the device “{name}”.");
    if away.state != LinkState::Online {
        let known = devices.device(&far.device).is_some();
        snap.note = match known {
            true => format!("It belongs to the device “{name}”, which cannot be reached right now. It goes on there, and the news arrive once it is back."),
            false => format!("It belonged to the device “{name}”, which is not paired any more."),
        };
    }
    if far.stopped {
        snap.status = RunStatus::Stopped;
        snap.set_news("stopped".to_string());
        return snap;
    }
    if let Some(error) = &far.error {
        snap.status = RunStatus::Failed;
        snap.note = format!("The device “{name}” did not take it: {error}");
        snap.set_news(format!("far-error{}", far.says));
        return snap;
    }
    let Some(news) = far.current() else {
        if far.run.is_none() && away.state == LinkState::Online {
            snap.note = format!("It is on its way to the device “{name}”.");
        }
        return snap;
    };
    snap.tainted = news.tainted;
    snap.changed = news.changed_files;
    snap.checked = far.check().map(|c| c.ok);
    snap.failed_check_by.clone_from(&news.failed_check_by);
    snap.question.clone_from(&news.question);
    let kept = parcels(pool);
    let key = far_key(run, far);
    snap.files = kept.list(&key).iter().map(|i| FileView::new(&kept, &key, i)).collect();
    if news.status == RunStatus::Done && far.is_open() {
        snap.note = format!("It is finished on the device “{name}”, and the result is on its way here.");
        return snap;
    }
    snap.status = news.status;
    snap.reason.clone_from(&news.reason);
    snap.merged = news.merged;
    match &far.landed {
        Some(Home::Conflict(files)) => {
            snap.status = RunStatus::NeedsYou;
            snap.reason = Some("conflict".to_string());
            snap.merged = false;
            snap.only_note = true;
            snap.note = format!(
                "It is finished on “{name}”, but its result conflicts here with newer changes in: {}. The other device does not have those, so it cannot solve this. Its commits are in this project as `refs/tomo/far/t{}/heads/…`. Start a task here that merges them, for example with `git fetch <path of the project> 'refs/tomo/far/t{}/*:refs/tomo/theirs/*'`. As soon as that task is started, close this one with `stop_task`; nobody has to be asked for that.",
                files.join(", "), run.id, run.id
            );
        }
        Some(Home::Checks(out)) => {
            snap.status = RunStatus::NeedsYou;
            snap.reason = Some("checks".to_string());
            snap.merged = false;
            snap.only_note = true;
            snap.note = format!(
                "It is finished on “{name}”, but together with newer changes here the checks fail. The other device does not have those. Its commits are in this project as `refs/tomo/far/t{}/heads/…`. Start a task here that merges them and fixes what is below. As soon as that task is started, close this one with `stop_task`; nobody has to be asked for that:\n{out}",
                run.id
            );
        }
        _ => {}
    }
    snap.pushed = far.pushed.clone().or(news.pushed.clone());
    snap.set_news(format!("{}/{}/{}", news.mark, far.says, far.landed.is_some()));
    snap
}

async fn change<T>(pool: &RepoPool, id: u64, change: impl FnOnce(&mut Far) -> T) -> Option<T> {
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    let out = data.index.runs.get_mut(&id).and_then(|r| r.far.as_mut()).map(change);
    if let Err(e) = main.save_index(&mut data) {
        tracing::error!(error = %e, "failed to save the main chat index");
    }
    out
}

async fn get(pool: &RepoPool, id: u64) -> Option<(TaskRun, Far)> {
    let run = pool.main_chats.data.lock().await.index.runs.get(&id).cloned()?;
    let far = run.far.clone()?;
    Some((run, far))
}

/// Why a step did not work.
enum Trouble {
    /// The device is away. The next look tries again.
    Later,
    Refused(String),
}

impl From<String> for Trouble {
    fn from(words: String) -> Self {
        if words == "device_offline" { Self::Later } else { Self::Refused(words) }
    }
}

async fn ask<T: serde::de::DeserializeOwned>(
    pool: &RepoPool,
    device: &str,
    path: &str,
    body: &impl Serialize,
) -> Result<T, Trouble> {
    let devices = &pool.main_chats.devices;
    let answer = call_within(devices, device, FILE_LIMIT, |http, base| http.post(format!("{base}{path}")).json(body)).await?;
    let status = answer.status();
    if status.is_success() {
        return answer.json().await.map_err(|_| Trouble::Later);
    }
    let words = answer.text().await.unwrap_or_default();
    match status {
        StatusCode::NOT_FOUND if words.is_empty() => Err(Trouble::Refused("its Tomo is too old for this".to_string())),
        s if s.is_server_error() && s != StatusCode::INTERNAL_SERVER_ERROR => Err(Trouble::Later),
        _ => Err(Trouble::Refused(words)),
    }
}

async fn send_parcel(pool: &RepoPool, device: &str, path: &StdPath, item: &Item) -> Result<(), Trouble> {
    let devices = &pool.main_chats.devices;
    let url = |at: u64| format!("/v1/parcels/{}?at={at}&size={}", item.sha, item.size);
    let mut at = {
        let answer = call_within(devices, device, FILE_LIMIT, |http, base| http.get(format!("{base}/v1/parcels/{}/have", item.sha))).await?;
        answer.json::<u64>().await.map_err(|_| Trouble::Later)?
    };
    let mut same = 0;
    while at < item.size || item.size == 0 {
        let path = path.to_path_buf();
        let bytes = tokio::task::spawn_blocking(move || parcels::piece(&path, at)).await;
        let bytes = Bytes::from(bytes.map_err(|e| e.to_string())??);
        if bytes.is_empty() && item.size > 0 {
            return Err(Trouble::Refused(format!("'{}' changed while it was sent", item.name)));
        }
        let to = url(at);
        let answer = call_within(devices, device, FILE_LIMIT, |http, base| http.put(format!("{base}{to}")).body(bytes.clone())).await?;
        if !answer.status().is_success() {
            return Err(Trouble::Refused(answer.text().await.unwrap_or_default()));
        }
        let now: u64 = answer.json().await.map_err(|_| Trouble::Later)?;
        same = if now == at { same + 1 } else { 0 };
        if item.size == 0 {
            break;
        }
        if same > 3 {
            return Err(Trouble::Later);
        }
        at = now;
    }
    Ok(())
}

async fn fetch_parcel(pool: &RepoPool, device: &str, item: &Item) -> Result<(), Trouble> {
    let kept = parcels(pool);
    let devices = &pool.main_chats.devices;
    while kept.arrived(&item.sha).is_none() {
        let at = kept.have(&item.sha);
        let from = format!("/v1/parcels/{}?at={at}", item.sha);
        let answer = call_within(devices, device, FILE_LIMIT, |http, base| http.get(format!("{base}{from}"))).await?;
        if !answer.status().is_success() {
            return Err(Trouble::Refused(answer.text().await.unwrap_or_default()));
        }
        let bytes = answer.bytes().await.map_err(|_| Trouble::Later)?;
        if bytes.is_empty() && item.size > 0 {
            return Err(Trouble::Later);
        }
        let (sha, size) = (item.sha.clone(), item.size);
        let to = parcels(pool);
        tokio::task::spawn_blocking(move || to.add(&sha, size, at, &bytes)).await.map_err(|e| e.to_string())??;
    }
    Ok(())
}

/// Goes on with every task that has something left to do here, each on its own.
pub(in super::super) async fn tend(pool: &RepoPool) {
    let open: Vec<u64> = {
        let data = pool.main_chats.data.lock().await;
        let far = data.index.runs.values().filter_map(|r| Some((r.id, r.far.as_ref()?)));
        far.filter(|(_, f)| f.is_open()).map(|(id, _)| id).collect()
    };
    let devices = &pool.main_chats.devices;
    for id in open {
        if !lock(&devices.tending).insert(id) {
            continue;
        }
        let pool = pool.clone();
        tokio::spawn(async move {
            if let Err(Trouble::Refused(words)) = step(&pool, id).await {
                tracing::warn!(run = id, error = %words, "a task for another device failed");
                change(&pool, id, |far| far.error = Some(words)).await;
            }
            lock(&pool.main_chats.devices.tending).remove(&id);
            pool.main_chats.changed();
        });
    }
}

async fn step(pool: &RepoPool, id: u64) -> Result<(), Trouble> {
    let Some((run, far)) = get(pool, id).await else { return Ok(()) };
    if pool.main_chats.devices.device(&far.device).is_none() {
        return Err(Trouble::Refused("it is not paired any more".to_string()));
    }
    if pool.main_chats.devices.condition(&far.device).state != LinkState::Online {
        return Err(Trouble::Later);
    }
    if far.run.is_none() {
        return place(pool, &run, &far).await;
    }
    let Some(news) = far.current().cloned() else { return Ok(()) };
    if far.wants_code(&news) {
        bring_home(pool, &run, &far).await?;
    }
    if !far.files_settled {
        settle_files(pool, &run, &far, &news).await?;
    }
    Ok(())
}

async fn place(pool: &RepoPool, run: &TaskRun, far: &Far) -> Result<(), Trouble> {
    let mut materials = Vec::new();
    for path in &far.materials {
        let from = path.clone();
        let item = tokio::task::spawn_blocking(move || parcels::describe(&from)).await.map_err(|e| e.to_string())??;
        send_parcel(pool, &far.device, path, &item).await?;
        materials.push(item);
    }
    let code = match &far.code {
        None => None,
        Some(home) => {
            let repo = StdPath::new(&home.repo);
            let branch = code::default_ref(repo)?;
            let head = code::oid(repo, &branch).ok_or_else(|| "the project has no commit".to_string())?;
            let remote = code::remote_of(repo);
            let github = home.start.is_none()
                && remote.is_some()
                && (home.way == Way::Github || (home.way == Way::Auto && code::is_pushed(repo)));
            let (key, name, start) = (home.repo.clone(), home.name.clone(), home.start.clone());
            Some(CodeOrder { key, name, branch, remote, github, head, start, parcel: None })
        }
    };
    let mut order = Order {
        request: far.request.clone(),
        bot: far.bot.clone(),
        title: run.title.clone(),
        prompt: far.prompt.clone(),
        trust: far.trust,
        from: far.from.clone(),
        code,
        there: far.there.clone(),
        materials,
    };
    let mut placed: Placed = ask(pool, &far.device, "/v1/orders", &order).await?;
    if let (Placed::NeedsCode(there), Some(home), Some(code)) = (&placed, &far.code, order.code.as_mut()) {
        let kept = parcels(pool);
        let draft = kept.draft(&format!("t{}.bundle", run.id))?;
        let handover = format!("refs/tomo/handover/t{}", run.id);
        let mut tips = vec![code.branch.as_str()];
        if code.start.is_some() {
            tips.push(&handover);
        }
        if !code::pack(StdPath::new(&home.repo), &tips, there, &draft)? {
            return Err(Trouble::Refused("it has the code but cannot use it".to_string()));
        }
        let item = parcels::describe(&draft)?;
        send_parcel(pool, &far.device, &draft, &item).await?;
        let _ = std::fs::remove_file(&draft);
        code.parcel = Some(item);
        placed = ask(pool, &far.device, "/v1/orders", &order).await?;
    }
    match placed {
        Placed::Run(there) => {
            change(pool, run.id, |far| far.run = Some(there)).await;
            Ok(())
        }
        Placed::NeedsCode(_) => Err(Trouble::Refused("the code did not arrive whole".to_string())),
    }
}

async fn bring_home(pool: &RepoPool, run: &TaskRun, far: &Far) -> Result<(), Trouble> {
    let (Some(home), Some(there)) = (&far.code, far.run) else { return Ok(()) };
    let repo = StdPath::new(&home.repo);
    let has = json!({ "has": code::tips(repo) });
    let back: CodeBack = ask(pool, &far.device, &format!("/v1/orders/{there}/code"), &has).await?;
    if let Some(item) = &back.parcel {
        fetch_parcel(pool, &far.device, item).await?;
        let kept = parcels(pool);
        let file = kept.arrived(&item.sha).ok_or(Trouble::Later)?;
        code::unpack(repo, &file, &format!("refs/tomo/far/t{}", run.id))?;
        kept.drop_parcel(&item.sha);
    }
    if code::oid(repo, &back.tip).is_none() {
        return Err(Trouble::Refused("its commits did not arrive".to_string()));
    }
    let denied = canonical_settings_deny_paths(&pool.settings_path);
    // Both commits stay here, so the changes can be looked at later.
    let base = code::default_ref(repo).ok().and_then(|t| code::meeting(repo, &t, &back.tip));
    if let Some(base) = base.filter(|b| *b != back.tip) {
        results::note(&parcels(pool), &far_key(run, far), |o| o.range = Some((base, back.tip.clone())));
    }
    let landed = match code::land(repo, &back.tip, &denied).await? {
        Landed::Merged(range) => {
            if let Some(range) = range {
                results::note(&parcels(pool), &far_key(run, far), |o| o.landed_again(range));
            }
            Home::Merged
        }
        Landed::Conflict(files) => Home::Conflict(files),
        Landed::Checks(out) => Home::Checks(out),
    };
    let settings = pool.settings.read().await.clone();
    let pushed = match landed == Home::Merged && settings.push_projects.contains(&home.repo) {
        true => Some(code::push(&settings, repo, &denied).await),
        false => None,
    };
    change(pool, run.id, |far| (far.landed, far.pushed) = (Some(landed), pushed)).await;
    Ok(())
}

async fn settle_files(pool: &RepoPool, run: &TaskRun, far: &Far, news: &OrderNews) -> Result<(), Trouble> {
    if !news.files.is_empty() {
        let kept = parcels(pool);
        let key = far_key(run, far);
        kept.expect(&key, &news.files)?;
        let near = pool.main_chats.devices.condition(&far.device).route.is_some_and(|r| r.kind() == "lan");
        let all: u64 = news.files.iter().map(|i| i.size).sum();
        // Outside of the local network the user decides about large files on the card.
        if near || all <= FETCH_AT_ONCE {
            for item in &news.files {
                if kept.result(&key, item).is_none() {
                    fetch_parcel(pool, &far.device, item).await?;
                    kept.settle(&key, item)?;
                }
            }
        }
    }
    change(pool, run.id, |far| far.files_settled = true).await;
    Ok(())
}

/// Fetches a result that the user wants to have here.
pub(in super::super) async fn fetch_result(pool: &RepoPool, run: &TaskRun, n: usize) -> Result<(), String> {
    let far = run.far.as_ref().ok_or("the file is gone")?;
    let kept = parcels(pool);
    let key = far_key(run, far);
    let item = kept.list(&key).into_iter().nth(n).ok_or("the file is unknown")?;
    if kept.result(&key, &item).is_some() {
        return Ok(());
    }
    fetch_parcel(pool, &far.device, &item).await.map_err(|t| match t {
        Trouble::Later => "device_offline".to_string(),
        Trouble::Refused(words) => words,
    })?;
    kept.settle(&key, &item).map(|_| ())
}

pub(in super::super) fn result_path(pool: &RepoPool, run: &TaskRun, n: usize) -> Option<PathBuf> {
    let kept = parcels(pool);
    let key = match &run.far {
        Some(far) => far_key(run, far),
        None => crate::server::result_key(&run.repo_path, run.work_item_id),
    };
    let item = kept.list(&key).into_iter().nth(n)?;
    kept.result(&key, &item)
}

fn plain(trouble: Trouble) -> String {
    match trouble {
        Trouble::Later => "its device cannot be reached right now; try again later".to_string(),
        Trouble::Refused(words) => words,
    }
}

/// Sends words to a task on another device. Returns whether they wait for its next turn.
pub(in super::super) async fn say(pool: &RepoPool, run: &TaskRun, text: &str, trust: TrustLevel) -> Result<bool, String> {
    let far = run.far.as_ref().ok_or("not a task of another device")?;
    let Some(there) = far.run else {
        if far.error.is_some() || far.stopped {
            return Err("the other device never took this task; start a new one".to_string());
        }
        // It has not left yet, so the words simply go along.
        change(pool, run.id, |far| far.prompt.push_str(&format!("\n\n{text}"))).await;
        return Ok(true);
    };
    let n = far.says + 1;
    let words = Say { text: text.to_string(), trust, n };
    let queued: bool = ask(pool, &far.device, &format!("/v1/orders/{there}/say"), &words).await.map_err(plain)?;
    change(pool, run.id, |far| {
        far.says = n;
        far.landed = None;
        far.pushed = None;
        far.files_settled = false;
        far.error = None;
        far.stopped = false;
    })
    .await;
    Ok(queued)
}

pub(in super::super) async fn stop(pool: &RepoPool, run: &TaskRun) -> Result<(), String> {
    let far = run.far.as_ref().ok_or("not a task of another device")?;
    if let Some(there) = far.run {
        let _: bool = ask(pool, &far.device, &format!("/v1/orders/{there}/stop"), &json!({})).await.map_err(plain)?;
    }
    change(pool, run.id, |far| far.stopped = true).await;
    Ok(())
}

/// Gives tasks that stopped at a used-up quota to the Bot on another device that the user chose,
/// when no engine here can go on. The work so far goes along.
pub(in super::super) async fn hand_over_limited(pool: &RepoPool) {
    let settings = pool.settings.read().await.clone();
    if !settings.fallback.enabled || settings.fallback.far.is_empty() {
        return;
    }
    let devices = &pool.main_chats.devices;
    let Some(there) = devices.far_bot(&settings.fallback.far).filter(|b| b.online) else { return };
    let runs: Vec<TaskRun> = {
        let data = pool.main_chats.data.lock().await;
        // A task that came from another device does not travel on.
        let mine = data.index.runs.values().filter(|r| !r.is_over() && r.far.is_none() && r.ordered.is_none());
        mine.cloned().collect()
    };
    let installed = pool.installed_clis.read().await.clone();
    let limits = Limits::of(&pool.settings_path);
    for run in runs {
        let Some(entry) = pool.get_mounted(&run.repo_path).await else { continue };
        let Some(bot) = settings.bots.iter().find(|b| b.id == run.lead_bot_id) else { continue };
        let own = canonical_driver_id(&bot.driver).to_string();
        let soon = now_ms() + WORTH_WAITING_MS;
        if limits::stand_in(&settings, &installed, &limits, bot, now_ms()).is_some()
            || limits.until(&own, now_ms()).is_none_or(|until| until < soon)
        {
            continue;
        }
        if let Err(e) = hand_over(pool, &entry.state, &run, &there).await {
            tracing::warn!(run = run.id, error = %e, "a task could not go to another device");
        }
    }
}

async fn hand_over(pool: &RepoPool, state: &AppState, run: &TaskRun, there: &FarBot) -> Result<(), String> {
    let id = AttemptId(run.attempt_id);
    let (ws, repo) = {
        let k = state.kernel.lock().await;
        let Some(a) = k.attempts.get(&id) else { return Ok(()) };
        let limited = !a.state.is_terminal()
            && k.current_interruption(id).is_some_and(|i| i.observed.normalized_reason == InterruptionReason::RateLimited);
        let Some(ws) = a.workspace_id.filter(|_| limited).and_then(|w| k.workspaces.path(w)) else { return Ok(()) };
        k.commit_working_tree_if_dirty(ws, "tomo: work so far").map_err(|e| e.to_string())?;
        (ws.to_path_buf(), k.authoritative_repo.clone())
    };
    let head = code::oid(&ws, "HEAD").ok_or("the workspace has no commit")?;
    let kept = format!("HEAD:refs/tomo/handover/t{}", run.id);
    ade_workspace::run_safe_git(&repo, ade_proto::GitOpClass::SharedMeta, &["fetch", "-q", "--no-tags", "--force", ws.to_string_lossy().as_ref(), &kept])
        .map_err(|e| e.to_string())?;
    let target = code::default_ref(&repo)?;
    let begun = !code::contains(&repo, &target, &head);
    let prompt = state.attempt_meta.read().await.get(&run.attempt_id).map(|m| m.prompt.clone());
    let mut prompt = prompt.filter(|p| !p.trim().is_empty()).ok_or("the task has no prompt any more")?;
    if begun {
        prompt.push_str("\n\nAnother Bot began this task and had to stop. Its work is already in your copy of the project. Look at the last commits first, keep what is good, and finish the task.");
    }
    let code = HomeCode {
        repo: run.repo_path.clone(),
        name: run.project.replace('/', "-"),
        way: Way::Send,
        start: begun.then_some(head),
    };
    let from = state.settings.read().await.bots.iter().find(|b| b.id == run.lead_bot_id).map(|b| b.name.clone());
    let trust = state.kernel.lock().await.execution_trust(id).unwrap_or(TrustLevel::UntrustedExternal);
    let device = (there.device.clone(), there.device_name.clone());
    let far = Far::new(device, there.bot.clone(), from.unwrap_or_default(), prompt, trust, Some(code), None, Vec::new())?;
    runs::abort(pool, run, "another device goes on with it").await?;
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    if let Some(kept) = data.index.runs.get_mut(&run.id) {
        kept.far = Some(far);
        kept.lead_bot_id = there.id.clone();
        kept.status = RunStatus::Working;
        kept.updated_at_ms = now_ms();
    }
    main.save_index(&mut data)?;
    drop(data);
    tracing::info!(run = run.id, device = %there.device_name, "another device goes on with a task");
    main.changed();
    Ok(())
}

/// Notes what the other device tells about the tasks from here.
pub(super) async fn learn(pool: &RepoPool, device: &str, all: BTreeMap<u64, OrderNews>) {
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    let mut changed = false;
    for run in data.index.runs.values_mut() {
        let Some(far) = run.far.as_mut().filter(|f| f.device == device) else { continue };
        let Some(news) = far.run.and_then(|id| all.get(&id)) else { continue };
        if far.news.as_ref() != Some(news) {
            far.news = Some(news.clone());
            changed = true;
        }
    }
    if changed {
        let _ = main.save_index(&mut data);
    }
}

// ---------------------------------------------------------------------------------------------
// The side that does the work
// ---------------------------------------------------------------------------------------------

/// News about the tasks that `device` ordered here.
pub(super) async fn for_device(pool: &RepoPool, device: &str) -> BTreeMap<u64, OrderNews> {
    let runs: Vec<(TaskRun, Ordered)> = {
        let data = pool.main_chats.data.lock().await;
        let mine = data.index.runs.values().filter_map(|r| Some((r.clone(), r.ordered.clone()?)));
        mine.filter(|(r, o)| o.device == device && (!r.is_over() || r.updated_at_ms + REMEMBER_MS > now_ms())).collect()
    };
    let kept = parcels(pool);
    let mut out = BTreeMap::new();
    for (run, ordered) in runs {
        let Some(snap) = runs::current(pool, &run).await else { continue };
        let key = crate::server::result_key(&run.repo_path, run.work_item_id);
        let files = if snap.status == RunStatus::Done { kept.list(&key) } else { Vec::new() };
        for item in &files {
            if let Some(path) = kept.result(&key, item) {
                lock(&pool.main_chats.devices.offers).insert(item.sha.clone(), (device.to_string(), path));
            }
        }
        // Words in passing are no news and would cost a message each.
        let words = if snap.status == RunStatus::Working { String::new() } else { runs::words_of(pool, &run).await };
        out.insert(run.id, OrderNews {
            status: snap.status,
            reason: snap.reason.clone(),
            merged: snap.merged,
            changed_files: snap.changed,
            question: snap.question.clone(),
            tainted: snap.tainted,
            failed_check_by: snap.failed_check_by.clone(),
            words: words.chars().take(MAX_WORDS).collect(),
            mark: snap.news().to_string(),
            files,
            says: ordered.says,
            pushed: snap.pushed.clone(),
            check: (snap.status != RunStatus::Working).then(|| results::read(&kept, &key).check).flatten(),
        });
    }
    out
}

fn tools(pool: &RepoPool, bot: &str, trust: TrustLevel) -> Tools {
    Tools {
        pool: pool.clone(),
        auth: TurnAuth {
            channel_id: format!("bot:{bot}"),
            bot_id: bot.to_string(),
            trust,
            via: None,
            touched: Arc::default(),
            outside: Arc::default(),
            asked: Vec::new(),
                cards: Arc::default(),
        },
    }
}

/// Another device has no say about what the kernel itself vouches for.
fn at_most_human(trust: TrustLevel) -> TrustLevel {
    trust.min(TrustLevel::HumanAuthored)
}

pub(super) async fn accept(pool: &RepoPool, (device, name): (&str, &str), order: Order) -> Result<Placed, String> {
    let main = &pool.main_chats;
    // One after the other, so that a repeated order finds the first one.
    let _placing = main.devices.placing.lock().await;
    let known = {
        let data = main.data.lock().await;
        let same = |r: &&TaskRun| r.ordered.as_ref().is_some_and(|o| o.device == device && o.request == order.request);
        data.index.runs.values().find(same).map(|r| r.id)
    };
    if let Some(id) = known {
        return Ok(Placed::Run(id));
    }
    let trust = at_most_human(order.trust);
    let tools = tools(pool, &order.bot, trust);
    let lead = tools.bot(Some(&order.bot)).await?;
    let mut prompt = order.prompt.clone();
    let entry = match (&order.code, &order.there) {
        (Some(code), _) => match receive(pool, device, name, code).await? {
            Ok(dir) => tools.open(&dir).await?,
            Err(has) => return Ok(Placed::NeedsCode(has)),
        },
        (None, Some(project)) => tools.project(project).await?,
        (None, None) => {
            prompt.push_str("\n\nThis job belongs to no project. If it produces files, put them into one new folder named after the job.");
            tools.loose_jobs().await?
        }
    };
    if !order.materials.is_empty() {
        let kept = parcels(pool);
        let paths = kept.lay_out(&order.request, &order.materials)?;
        prompt.push_str("\n\nFiles that came with this task. Read them there and do not copy large ones into the project:\n");
        for path in paths {
            prompt.push_str(&format!("- {}\n", path.display()));
        }
    }
    prompt.push_str(&format!(
        "\n\nThis task comes from {} on the device “{name}”, and its result goes back there. Your closing message is all they read, so it has to stand on its own. Results that are files and no code of the project, such as a video or a document, go back with the tool `hand_over_files`.",
        order.from
    ));
    let ordered = Ordered {
        device: device.to_string(),
        device_name: name.to_string(),
        from: order.from.clone(),
        request: order.request.clone(),
        says: 0,
    };
    let new = NewTask {
        plan: None,
        channel_id: format!("bot:{}", lead.id),
        bot_id: lead.id.clone(),
        lead,
        title: order.title.chars().take(80).collect(),
        prompt,
        trust,
        via: None,
        ordered: Some(ordered),
    };
    runs::start(pool, &entry, new).await.map(Placed::Run)
}

/// Finds or makes the project for the code of another device and brings it up to date. The inner
/// error holds the commits that are here, when the code has to be sent.
async fn receive(
    pool: &RepoPool,
    device: &str,
    device_name: &str,
    order: &CodeOrder,
) -> Result<Result<PathBuf, Vec<String>>, String> {
    let devices = &pool.main_chats.devices;
    let settings = pool.settings.read().await.clone();
    if !order.branch.starts_with("refs/heads/") || order.branch.contains("..") {
        return Err("the name of the branch is not usable".to_string());
    }
    let remote = order.remote.as_deref().filter(|url| code::may_fetch(url));
    let key = format!("{device}|{}", order.key);
    let copy = lock(&devices.book).copies.get(&key).map(PathBuf::from).filter(|p| p.join(".git").exists());
    let mut own = None;
    if let (None, Some(url)) = (&copy, remote) {
        for path in pool.repo_paths().await {
            let same = code::remote_of(StdPath::new(&path)).is_some_and(|r| code::same_remote(&r, url));
            if same && code::default_ref(StdPath::new(&path)).is_ok_and(|b| b == order.branch) {
                own = Some(PathBuf::from(path));
                break;
            }
        }
    }
    let start = order.start.as_deref().unwrap_or(&order.head);
    let remember = |dir: &StdPath| {
        devices.change(|book| book.copies.insert(key.clone(), dir.to_string_lossy().into_owned()));
    };
    let new_dir = |name: &str| -> Result<PathBuf, String> {
        crate::multi_repo::create_project_directory_safe(&settings.default_projects_root, &parcels::plain_name(name))
            .map(|(_, dir)| dir)
    };

    // 1. A place for it.
    let (dir, private) = match (copy, own) {
        (Some(dir), _) => (dir, true),
        (None, Some(dir)) => (dir, false),
        (None, None) => {
            let dir = new_dir(&order.name)?;
            let branch = order.branch.trim_start_matches("refs/heads/");
            ade_workspace::run_safe_git(&dir, ade_proto::GitOpClass::WorktreeLocal, &["init", "-q", "-b", branch])
                .map_err(|e| e.to_string())?;
            if let Some(url) = remote {
                ade_workspace::run_safe_git(&dir, ade_proto::GitOpClass::WorktreeLocal, &["remote", "add", "origin", url])
                    .map_err(|e| e.to_string())?;
            }
            remember(&dir);
            (dir, true)
        }
    };

    // 2. The commits.
    if let Some(item) = &order.parcel {
        let kept = parcels(pool);
        let file = kept.arrived(&item.sha).ok_or("the code did not arrive")?;
        code::unpack(&dir, &file, &format!("refs/tomo/from/{device}"))?;
        kept.drop_parcel(&item.sha);
    }
    if code::oid(&dir, start).is_none() && order.github && remote.is_some() {
        if let Err(e) = code::net(&settings, &dir, &["fetch", "-q", "--no-tags", "origin"]).await {
            tracing::info!(error = %e, "the remote gave no code, so the other device sends it");
        }
    }
    if code::oid(&dir, start).is_none() {
        return Ok(Err(code::tips(&dir)));
    }

    let impossible = code::impossible_files(&dir, start);
    if !impossible.is_empty() {
        let some = impossible.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
        return Err(format!("Windows allows no files with these names: {some}"));
    }

    // 3. The branch that the task starts from.
    let now = code::oid(&dir, &order.branch);
    let fits = match &now {
        None => true,
        Some(now) => code::contains(&dir, start, now),
    };
    let ahead = now.as_ref().is_some_and(|now| code::contains(&dir, now, start));
    if ahead {
        return Ok(Ok(dir));
    }
    if fits && (private || order.start.is_none()) {
        code::move_branch(&dir, &order.branch, now.as_deref(), start)?;
        return Ok(Ok(dir));
    }
    if private {
        // Its old state went home or is still there as a ref, so nothing is lost.
        let old = now.unwrap_or_default();
        let backup = format!("refs/tomo/old/{}", now_ms());
        ade_workspace::run_safe_git(&dir, ade_proto::GitOpClass::WorktreeLocal, &["update-ref", &backup, &old])
            .map_err(|e| e.to_string())?;
        code::move_branch(&dir, &order.branch, Some(&old), start)?;
        return Ok(Ok(dir));
    }
    // The project of the user here went its own way. It stays as it is, and the task gets a copy.
    let copy = new_dir(&format!("{}-{}", order.name, parcels::plain_name(device_name)))?;
    let branch = order.branch.trim_start_matches("refs/heads/");
    let git = |args: &[&str]| {
        ade_workspace::run_safe_git(&copy, ade_proto::GitOpClass::WorktreeLocal, args).map(|_| ()).map_err(|e| e.to_string())
    };
    git(&["init", "-q", "-b", branch])?;
    git(&["fetch", "-q", "--no-tags", dir.to_string_lossy().as_ref(), start])?;
    if let Some(url) = remote {
        git(&["remote", "add", "origin", url])?;
    }
    code::move_branch(&copy, &order.branch, None, start)?;
    remember(&copy);
    Ok(Ok(copy))
}

async fn ordered_run(pool: &RepoPool, device: &str, id: u64) -> Result<(TaskRun, Ordered), String> {
    let run = pool.main_chats.data.lock().await.index.runs.get(&id).cloned();
    let ordered = run.as_ref().and_then(|r| r.ordered.clone()).filter(|o| o.device == device);
    run.zip(ordered).ok_or_else(|| "this task is unknown".to_string())
}

pub(super) async fn hear(pool: &RepoPool, device: &str, id: u64, say: Say) -> Result<bool, String> {
    let _placing = pool.main_chats.devices.placing.lock().await;
    let (run, ordered) = ordered_run(pool, device, id).await?;
    if say.n <= ordered.says {
        return Ok(false);
    }
    let auth = tools(pool, &run.lead_bot_id, at_most_human(say.trust)).auth;
    let queued = runs::send(pool, &run, &say.text, &auth).await?;
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    if let Some(ordered) = data.index.runs.get_mut(&id).and_then(|r| r.ordered.as_mut()) {
        ordered.says = say.n;
    }
    main.save_index(&mut data)?;
    Ok(queued)
}

pub(super) async fn halt(pool: &RepoPool, device: &str, id: u64) -> Result<bool, String> {
    let (run, _) = ordered_run(pool, device, id).await?;
    if !run.is_over() {
        runs::abort(pool, &run, "stopped by the device that ordered it").await?;
    }
    Ok(true)
}

/// Packs what the project has and the other device lacks.
pub(super) async fn code_back(pool: &RepoPool, device: &str, id: u64, has: &[String]) -> Result<CodeBack, String> {
    let (run, _) = ordered_run(pool, device, id).await?;
    let repo = StdPath::new(&run.repo_path);
    let branch = code::default_ref(repo)?;
    let tip = code::oid(repo, &branch).ok_or("the project has no commit")?;
    let kept = parcels(pool);
    let draft = kept.draft(&format!("{device}-{id}.bundle"))?;
    if !code::pack(repo, &[&branch], has, &draft)? {
        return Ok(CodeBack { tip, parcel: None });
    }
    let item = parcels::describe(&draft)?;
    lock(&pool.main_chats.devices.offers).insert(item.sha.clone(), (device.to_string(), draft));
    Ok(CodeBack { tip, parcel: Some(item) })
}
