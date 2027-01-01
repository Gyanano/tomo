//! What a task leaves for the user to look at: its check, its changes and the files it handed over.
//! The record is kept next to the files, so it outlives a restart and the workspace of the task.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use ade_proto::{AttemptId, GitOpClass, KernelDomainEvent, WorkItemId};
use ade_workspace::{git_stdout, run_safe_git};
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use serde::{Deserialize, Serialize};

use super::main_chat::{self, results_of_run};
use super::code::{self, Range, Reversed};
use super::improve;
use super::preview::{self, Site};
use super::parcels::{Item, Parcels};
use super::{now_ms, parcels_of, result_key, AppState};
use crate::multi_repo::RepoPool;

type HttpError = (StatusCode, String);

/// Output of a check that is kept, from its end.
const MAX_OUTPUT: usize = 8 * 1024;
const MAX_DIFF: usize = 400 * 1024;
const MAX_CHANGED: usize = 500;
/// Larger files open in another program instead.
const MAX_PREVIEW: u64 = 48 * 1024 * 1024;

/// How the checks of the project went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Check {
    pub(super) command: String,
    pub(super) ok: bool,
    pub(super) output: String,
    pub(super) at_ms: u64,
}

impl Check {
    pub(super) fn new(command: &str, ok: bool, output: &str) -> Self {
        let output = crate::verify::tail_excerpt(output.trim(), MAX_OUTPUT).to_string();
        Self { command: command.to_string(), ok, output, at_ms: now_ms() }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Outcome {
    #[serde(default)]
    pub(super) check: Option<Check>,
    /// The commits around the work of the task.
    #[serde(default)]
    pub(super) range: Option<Range>,
    /// Closing words of the Bot.
    #[serde(default)]
    pub(super) words: String,
    /// What its work moved the default branch from and to, where the project does not know it.
    #[serde(default)]
    pub(super) landed: Vec<Range>,
    /// Set while its work is taken out of the default branch.
    #[serde(default)]
    pub(super) undone: Option<Range>,
    /// Why taking it out was not pushed.
    #[serde(default)]
    pub(super) unpushed: Option<String>,
}

impl Outcome {
    /// For new work in the project itself, which notes what is merged.
    pub(super) fn start_anew(&mut self) {
        self.landed.clear();
        self.undone = None;
        self.unpushed = None;
    }

    /// For new work that came from another device.
    pub(super) fn landed_again(&mut self, range: Range) {
        if self.undone.is_some() {
            self.start_anew();
        }
        self.landed.push(range);
    }
}

/// What a card says about the result of a task.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ResultMark {
    /// `None` without a check.
    pub checked: Option<bool>,
    pub files: usize,
    /// Its work was taken out of the default branch again.
    pub undone: bool,
}

fn outcome_dir(kept: &Parcels) -> PathBuf {
    kept.root().join("outcomes")
}

pub(super) fn read(kept: &Parcels, key: &str) -> Outcome {
    let raw = std::fs::read(outcome_dir(kept).join(format!("{key}.json")));
    raw.ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
}

pub(super) fn note(kept: &Parcels, key: &str, change: impl FnOnce(&mut Outcome)) {
    let mut outcome = read(kept, key);
    change(&mut outcome);
    let dir = outcome_dir(kept);
    let saved = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|()| {
        let raw = serde_json::to_vec(&outcome).map_err(|e| e.to_string())?;
        crate::memory::write_regular_atomic(&dir, &format!("{key}.json"), &raw)
    });
    if let Err(e) = saved {
        tracing::warn!(error = %e, "cannot keep the result of a task");
    }
}

/// Notes something about a task of this project.
pub(super) async fn note_for(state: &AppState, item: WorkItemId, change: impl FnOnce(&mut Outcome)) {
    let repo = state.kernel.lock().await.authoritative_repo.to_string_lossy().into_owned();
    note(&parcels_of(&state.settings_path), &result_key(&repo, item.0), change);
}

/// Keeps the closing words of a task. Teammates only report to the Bot that leads it.
pub(super) async fn note_words(state: &AppState, attempt: AttemptId) {
    let item = {
        let k = state.kernel.lock().await;
        k.attempts.get(&attempt).filter(|a| a.parent_attempt_id.is_none()).map(|a| a.work_item_id)
    };
    let words = state.attempt_outputs.read().await.get(&attempt.0).and_then(|o| o.last_output_excerpt.clone());
    if let (Some(item), Some(words)) = (item, words) {
        note_for(state, item, |o| o.words = words).await;
    }
}

pub(super) fn mark(kept: &Parcels, key: &str) -> ResultMark {
    type Known = HashMap<PathBuf, (SystemTime, Option<bool>, bool)>;
    /// Views ask for all marks again and again, and the files seldom change.
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
    let path = outcome_dir(kept).join(format!("{key}.json"));
    let seen = std::fs::metadata(&path).and_then(|m| m.modified()).ok().map(|at| {
        let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
        let known = known.get_or_insert_with(HashMap::new);
        match known.get(&path) {
            Some((then, checked, undone)) if *then == at => (*checked, *undone),
            _ => {
                let outcome = read(kept, key);
                let (checked, undone) = (outcome.check.map(|c| c.ok), outcome.undone.is_some());
                known.insert(path.clone(), (at, checked, undone));
                (checked, undone)
            }
        }
    });
    let (checked, undone) = seen.unwrap_or_default();
    ResultMark { checked, files: kept.list(key).len(), undone }
}

/// Marks of the tasks of a project that have something to show: `items` tells which are done.
pub(super) fn marks(settings_path: &Path, repo: &str, items: Vec<(u64, bool)>) -> BTreeMap<u64, ResultMark> {
    let kept = parcels_of(settings_path);
    let all = items.into_iter().map(|(id, done)| (id, done, mark(&kept, &result_key(repo, id))));
    all.filter(|(_, done, m)| *done || *m != ResultMark::default()).map(|(id, _, m)| (id, m)).collect()
}

/// Kind of a file, as far as Tomo can show it.
fn kind(name: &str) -> &'static str {
    let ending = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ending.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" => "image",
        "mp4" | "mov" | "webm" | "m4v" => "video",
        "mp3" | "wav" | "m4a" | "flac" => "audio",
        "html" | "htm" => "html",
        "md" | "markdown" => "markdown",
        "csv" | "tsv" => "table",
        "txt" | "log" | "json" | "jsonl" | "yml" | "yaml" | "toml" | "xml" | "srt" | "js" | "ts" | "tsx" | "jsx"
        | "mjs" | "cjs" | "css" | "rs" | "py" | "go" | "java" | "kt" | "swift" | "c" | "h" | "cpp" | "cs" | "rb"
        | "php" | "sh" | "sql" | "ini" | "conf" | "svg" => "text",
        _ => "other",
    }
}

fn mime(name: &str) -> &'static str {
    let ending = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ending.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        // Never a type that a browser would run.
        _ => match kind(name) {
            "other" => "application/octet-stream",
            _ => "text/plain; charset=utf-8",
        },
    }
}

/// A task by its number in the chats, or by its project and its number there.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Target {
    run: Option<u64>,
    repo: Option<String>,
    item: Option<u64>,
}

/// Where the parts of a result are.
pub(super) struct Source {
    pub(super) title: String,
    pub(super) key: String,
    /// Projects that may have the commits, the best one first.
    pub(super) repos: Vec<PathBuf>,
    /// For tasks from before results were kept.
    pub(super) range: Option<Range>,
    /// What the project notes about merging it.
    pub(super) merged: Vec<Range>,
    /// Its number in the chats.
    pub(super) run: Option<u64>,
    /// What the device tells on which it ran.
    pub(super) check: Option<Check>,
    pub(super) words: String,
}

impl Source {
    pub(super) fn new(title: &str, key: String, repo: PathBuf) -> Self {
        Self { title: title.to_string(), key, repos: vec![repo], range: None, merged: Vec::new(), run: None, check: None, words: String::new() }
    }
}

async fn source(pool: &RepoPool, target: &Target) -> Result<Source, HttpError> {
    let unknown = || (StatusCode::NOT_FOUND, "the task is unknown".to_string());
    if let Some(id) = target.run {
        return results_of_run(pool, id).await.ok_or_else(unknown);
    }
    let (Some(repo), Some(item)) = (&target.repo, target.item) else { return Err(unknown()) };
    of_item(pool, repo, item).await.ok_or_else(unknown)
}

pub(super) async fn of_item(pool: &RepoPool, repo: &str, item: u64) -> Option<Source> {
    let entry = pool.get_mounted(repo).await?;
    let k = entry.state.kernel.lock().await;
    let work = k.work_items.get(&WorkItemId(item))?;
    let last = || k.attempts.values().filter(|a| a.work_item_id == work.id && a.parent_attempt_id.is_none()).map(|a| a.id).max_by_key(|id| id.0);
    let attempt = work.winner_attempt_id.or_else(last).and_then(|id: AttemptId| k.attempts.get(&id));
    let workspace = attempt.and_then(|a| a.workspace_id).and_then(|id| k.workspaces.path(id));
    let repo = k.authoritative_repo.to_string_lossy().into_owned();
    let mut source = Source::new(&work.title, result_key(&repo, item), k.authoritative_repo.clone());
    source.repos.extend(workspace.map(Path::to_path_buf));
    let of_task = |a: AttemptId| k.attempts.get(&a).is_some_and(|a| a.work_item_id == work.id);
    source.merged = k.event_log().iter().filter(|e| e.attempt_id.is_some_and(of_task)).filter_map(|e| match &e.payload {
        KernelDomainEvent::MergeCasCommitted { old_oid, new_oid, .. } => Some((old_oid.clone(), new_oid.clone())),
        _ => None,
    }).collect();
    source.range = attempt.and_then(|a| Some((a.base_oid.clone()?, a.candidate_oid.clone()?)));
    Some(source)
}

#[derive(Serialize)]
pub(crate) struct Changed {
    path: String,
    /// `added`, `changed` or `deleted`
    change: &'static str,
    kind: &'static str,
}

#[derive(Serialize)]
pub(crate) struct Handed {
    name: String,
    size: u64,
    /// `false` while it is still on another device.
    here: bool,
    kind: &'static str,
    preview: bool,
}

#[derive(Serialize)]
pub(crate) struct ResultView {
    title: String,
    /// Its number in the chats, to fetch files from another device.
    run: Option<u64>,
    words: String,
    check: Option<Check>,
    files: Vec<Handed>,
    changed: Vec<Changed>,
    diff: String,
    diff_cut: bool,
    /// `None` when there is nothing in the default branch that could be taken out.
    undo: Option<UndoView>,
    goal: Option<GoalView>,
}

/// How a task went on that improved something measurable.
#[derive(Serialize)]
struct GoalView {
    name: String,
    command: String,
    unit: String,
    lower: bool,
    target: Option<f64>,
    best: f64,
    locked: Vec<String>,
    tries: Vec<improve::Try>,
}

fn has(repo: &Path, commit: &str) -> bool {
    run_safe_git(repo, GitOpClass::ReadOnly, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_ok()
}

/// The project that has both commits, and the commits.
fn commits(source: &Source, outcome: &Outcome) -> Option<(PathBuf, String, String)> {
    let merged = source.merged.last().cloned();
    let known = [merged, outcome.range.clone(), source.range.clone()].into_iter().flatten();
    known.into_iter().find_map(|(base, head)| {
        let repo = source.repos.iter().find(|r| has(r, &base) && has(r, &head))?;
        Some((repo.clone(), base, head))
    })
}

fn changed(repo: &Path, base: &str, head: &str) -> Vec<Changed> {
    let args = ["diff", "--name-status", "--no-renames", "-z", base, head];
    let list = git_stdout(repo, GitOpClass::ReadOnly, &args).unwrap_or_default();
    let mut parts = list.split('\0').filter(|p| !p.is_empty());
    let mut out = Vec::new();
    while let (Some(how), Some(path)) = (parts.next(), parts.next()) {
        let change = match how.chars().next() {
            Some('A') => "added",
            Some('D') => "deleted",
            _ => "changed",
        };
        out.push(Changed { path: path.to_string(), change, kind: kind(path) });
        if out.len() == MAX_CHANGED {
            break;
        }
    }
    out
}

pub(crate) async fn show(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Query(target): Query<Target>,
) -> Result<Json<ResultView>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    view(&pool, source(&pool, &target).await?).await.map(Json)
}

/// Everything there is to see of a result.
pub(super) async fn view(pool: &RepoPool, source: Source) -> Result<ResultView, HttpError> {
    let kept = parcels_of(&pool.settings_path);
    let view = tokio::task::spawn_blocking(move || {
        let outcome = read(&kept, &source.key);
        let files = kept.list(&source.key).into_iter().map(|item: Item| {
            let here = kept.result(&source.key, &item).is_some();
            let kind = kind(&item.name);
            Handed { here, kind, preview: item.size <= MAX_PREVIEW, size: item.size, name: item.name }
        });
        let files = files.collect();
        let (mut list, mut diff) = (Vec::new(), String::new());
        if let Some((repo, base, head)) = commits(&source, &outcome) {
            list = changed(&repo, &base, &head);
            diff = ade_workspace::diff_between_trees(&repo, &base, &head).unwrap_or_default();
        }
        let diff_cut = diff.len() > MAX_DIFF;
        if diff_cut {
            let mut end = MAX_DIFF;
            while !diff.is_char_boundary(end) {
                end -= 1;
            }
            diff.truncate(end);
        }
        let undo = undo_view(&source, &kept);
        let goal = improve::read(&kept, &source.key).map(|g| GoalView {
            name: g.name, command: g.command, unit: g.unit, lower: g.lower, target: g.target, best: g.best,
            locked: g.locked, tries: g.tries,
        });
        ResultView {
            undo,
            goal,
            title: source.title,
            run: source.run,
            words: if outcome.words.is_empty() { source.words } else { outcome.words },
            check: source.check.or(outcome.check),
            files,
            changed: list,
            diff,
            diff_cut,
        }
    });
    view.await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

/// A file that the task handed over, by number, or one that it changed, by path.
#[derive(Debug, Deserialize)]
pub(crate) struct Which {
    file: Option<usize>,
    path: Option<String>,
    /// What a try changed that was put back, by its number.
    #[serde(rename = "try")]
    tried: Option<usize>,
}

/// The largest file that a phone gets.
pub(super) const PHONE_PREVIEW: u64 = 8 * 1024 * 1024;

/// Bytes of a file for a preview. The page puts them together itself, so nothing is opened by its
/// address and no type that a browser would run is named.
pub(crate) async fn content(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Query(target): Query<Target>,
    Query(which): Query<Which>,
) -> Result<Response, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    bytes(&pool, source(&pool, &target).await?, which, MAX_PREVIEW).await
}

pub(super) async fn bytes(pool: &RepoPool, source: Source, which: Which, limit: u64) -> Result<Response, HttpError> {
    let kept = parcels_of(&pool.settings_path);
    let missing = || (StatusCode::NOT_FOUND, "the file is not here".to_string());
    let large = || (StatusCode::PAYLOAD_TOO_LARGE, "the file is too large for a preview".to_string());
    let found = tokio::task::spawn_blocking(move || -> Result<(String, Vec<u8>), HttpError> {
        if let Some(n) = which.file {
            let item = kept.list(&source.key).into_iter().nth(n).ok_or_else(missing)?;
            let path = kept.result(&source.key, &item).ok_or_else(missing)?;
            if item.size > limit {
                return Err(large());
            }
            return Ok((item.name, std::fs::read(path).map_err(|_| missing())?));
        }
        if let Some(n) = which.tried {
            let patch = improve::patch(&kept, &source.key, n).ok_or_else(missing)?;
            return Ok((format!("{n}.diff"), patch.into_bytes()));
        }
        let path = which.path.ok_or_else(missing)?;
        let (repo, base, head) = commits(&source, &read(&kept, &source.key)).ok_or_else(missing)?;
        if !changed(&repo, &base, &head).iter().any(|c| c.path == path && c.change != "deleted") {
            return Err(missing());
        }
        let blob = format!("{head}:{path}");
        let size = git_stdout(&repo, GitOpClass::ReadOnly, &["cat-file", "-s", &blob]).map_err(|_| missing())?;
        if size.trim().parse::<u64>().map_or(true, |size| size > limit) {
            return Err(large());
        }
        let out = run_safe_git(&repo, GitOpClass::ReadOnly, &["cat-file", "blob", &blob]).map_err(|_| missing())?;
        Ok((path, out.stdout))
    });
    let (name, bytes) = found.await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Response::builder()
        .header(header::CONTENT_TYPE, mime(&name))
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

#[derive(Debug, Deserialize)]
pub(crate) struct Preview {
    #[serde(flatten)]
    target: Target,
    #[serde(flatten)]
    which: Which,
}

/// Opens a page or a film of a result so that the app can show it in place.
pub(crate) async fn preview(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<Preview>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let source = source(&pool, &req.target).await?;
    let kept = parcels_of(&pool.settings_path);
    let missing = || (StatusCode::NOT_FOUND, "the file is not here".to_string());
    let found = tokio::task::spawn_blocking(move || -> Result<(Site, Option<String>), HttpError> {
        if let Some(n) = req.which.file {
            let all = kept.list(&source.key);
            let start = all.get(n).ok_or_else(missing)?.name.clone();
            let files: Vec<(String, PathBuf)> =
                all.iter().filter_map(|i| Some((i.name.clone(), kept.result(&source.key, i)?))).collect();
            let path = files.iter().find(|(name, _)| *name == start).ok_or_else(missing)?.1.clone();
            let page = (kind(&start) == "html").then(|| std::fs::read(path).ok()).flatten();
            return Ok((Site::Files { files, start }, page.map(|p| String::from_utf8_lossy(&p).into_owned())));
        }
        let start = req.which.path.ok_or_else(missing)?;
        let (repo, base, head) = commits(&source, &read(&kept, &source.key)).ok_or_else(missing)?;
        if !changed(&repo, &base, &head).iter().any(|c| c.path == start && c.change != "deleted") {
            return Err(missing());
        }
        let text = || git_stdout(&repo, GitOpClass::ReadOnly, &["cat-file", "blob", &format!("{head}:{start}")]).ok();
        let page = (kind(&start) == "html").then(text).flatten();
        Ok((Site::Tree { repo, commit: head, start }, page))
    });
    let (site, page) = found.await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    if page.is_some_and(|p| preview::needs_build(&p)) {
        return Ok(Json(serde_json::json!({ "needs_build": true })));
    }
    let url = preview::open(site).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(serde_json::json!({ "url": url })))
}

/// How far taking the work of a task out of the default branch is.
#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct UndoView {
    undone: bool,
    running: bool,
    /// Why it did not work: `conflict`, `dirty`, `checks`, `gone`, `nothing` or `error`.
    why: Option<&'static str>,
    detail: String,
    /// Why it was not pushed.
    unpushed: Option<String>,
}

/// Tasks whose work is being taken out or brought back, and those for which that failed.
static UNDOING: Mutex<BTreeMap<String, UndoView>> = Mutex::new(BTreeMap::new());

fn undoing() -> std::sync::MutexGuard<'static, BTreeMap<String, UndoView>> {
    UNDOING.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the work of a task moved the default branch from and to.
fn landed(source: &Source, outcome: &Outcome) -> Vec<Range> {
    if outcome.landed.is_empty() { source.merged.clone() } else { outcome.landed.clone() }
}

fn undo_view(source: &Source, kept: &Parcels) -> Option<UndoView> {
    let repo = &source.repos[0];
    // In this order: when it is no longer running, its outcome is written.
    let now = undoing().get(&source.key).cloned().unwrap_or_default();
    let outcome = &read(kept, &source.key);
    if outcome.undone.is_none() {
        let ranges = landed(source, outcome);
        let tip = code::default_ref(repo).ok().and_then(|target| code::oid(repo, &target))?;
        if ranges.is_empty() || !ranges.iter().all(|(_, to)| code::contains(repo, &tip, to)) {
            return None;
        }
    }
    Some(UndoView { undone: outcome.undone.is_some(), unpushed: outcome.unpushed.clone(), ..now })
}

#[derive(Debug, Deserialize)]
pub(crate) struct Undo {
    #[serde(flatten)]
    target: Target,
    /// Brings the work back instead.
    #[serde(default)]
    redo: bool,
    /// Does not care whether the checks pass.
    #[serde(default)]
    force: bool,
}

/// Starts to take the work of a task out of the default branch. The checks run first, so the page
/// asks again how it went.
pub(crate) async fn undo(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<Undo>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let source = source(&pool, &req.target).await?;
    reverse(&pool, source, req.redo, req.force)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Takes the work out of the default branch, or brings it back (`redo`).
pub(super) fn reverse(pool: &RepoPool, source: Source, redo: bool, force: bool) -> Result<(), HttpError> {
    let pool = pool.clone();
    let kept = parcels_of(&pool.settings_path);
    let outcome = read(&kept, &source.key);
    let ranges = match (&outcome.undone, redo) {
        (Some(range), true) => vec![range.clone()],
        (None, false) => landed(&source, &outcome),
        _ => Vec::new(),
    };
    if ranges.is_empty() {
        return Err((StatusCode::CONFLICT, "there is nothing to undo".to_string()));
    }
    {
        let mut all = undoing();
        if all.get(&source.key).is_some_and(|u| u.running) {
            return Err((StatusCode::CONFLICT, "it is being undone already".to_string()));
        }
        all.insert(source.key.clone(), UndoView { running: true, ..UndoView::default() });
    }
    tokio::spawn(async move {
        let repo = source.repos[0].clone();
        let denied = super::canonical_settings_deny_paths(&pool.settings_path);
        let message = match redo {
            true => format!("tomo: bring back \"{}\"", source.title),
            false => format!("tomo: undo \"{}\"", source.title),
        };
        let files = |files: Vec<String>| files.join("\n");
        let (why, detail) = match code::reverse(&repo, &ranges, &message, force, &denied).await {
            Ok(Reversed::Done(range)) => {
                note(&kept, &source.key, |o| {
                    o.unpushed = None;
                    match redo {
                        true => (o.landed, o.undone) = (vec![range], None),
                        false => o.undone = Some(range),
                    }
                });
                let settings = pool.settings.read().await.clone();
                if settings.push_projects.iter().any(|p| Path::new(p) == repo) {
                    let unpushed = code::push(&settings, &repo, &denied).await.err();
                    note(&kept, &source.key, |o| o.unpushed = unpushed);
                }
                undoing().remove(&source.key);
                pool.main_chats.changed();
                return;
            }
            Ok(Reversed::Nothing) => ("nothing", String::new()),
            Ok(Reversed::Gone) => ("gone", String::new()),
            Ok(Reversed::Conflict(list)) => ("conflict", files(list)),
            Ok(Reversed::Dirty(list)) => ("dirty", files(list)),
            Ok(Reversed::Checks(out)) => ("checks", out),
            Err(e) => ("error", e),
        };
        undoing().insert(source.key, UndoView { why: Some(why), detail, ..UndoView::default() });
    });
    Ok(())
}

#[derive(Debug, Deserialize)]
pub(crate) struct Open {
    #[serde(flatten)]
    target: Target,
    #[serde(flatten)]
    which: Which,
    /// Shows it in its folder instead.
    #[serde(default)]
    reveal: bool,
}

/// Opens a file of the result with the program for its type.
pub(crate) async fn open(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<Open>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let source = source(&pool, &req.target).await?;
    let kept = parcels_of(&pool.settings_path);
    let missing = || (StatusCode::NOT_FOUND, "the file is not here".to_string());
    let path = if let Some(n) = req.which.file {
        let item = kept.list(&source.key).into_iter().nth(n).ok_or_else(missing)?;
        kept.result(&source.key, &item).ok_or_else(missing)?
    } else {
        // The project has its newest version, which may be another one than the task made.
        let inside = |repo: &Path| {
            let repo = ade_proto::os::canonicalize(repo).ok()?;
            let path = ade_proto::os::canonicalize(repo.join(req.which.path.as_ref()?)).ok()?;
            (path.starts_with(&repo) && path.is_file()).then_some(path)
        };
        source.repos.iter().find_map(|r| inside(r)).ok_or_else(missing)?
    };
    main_chat::show_file(&path, req.reveal).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(serde_json::json!({ "path": path })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outcome_is_kept_and_marked() {
        let dir = tempfile::tempdir().unwrap();
        let kept = Parcels::new(dir.path());
        assert_eq!(mark(&kept, "a-w1"), ResultMark::default());
        note(&kept, "a-w1", |o| o.check = Some(Check::new("npm test", false, "1 failed")));
        assert_eq!(mark(&kept, "a-w1").checked, Some(false));
        std::thread::sleep(std::time::Duration::from_millis(20));
        note(&kept, "a-w1", |o| o.check = Some(Check::new("npm test", true, "ok")));
        note(&kept, "a-w1", |o| o.range = Some(("a".into(), "b".into())));
        let outcome = read(&kept, "a-w1");
        assert!(outcome.check.unwrap().ok && outcome.range.is_some());
        assert_eq!(mark(&kept, "a-w1").checked, Some(true));
    }

    #[test]
    fn no_file_gets_a_type_that_a_browser_runs() {
        for name in ["a.html", "b.svg", "c.js", "d.xml", "e.HTM", "f", "g.exe"] {
            assert!(!["html", "svg", "javascript", "xml"].iter().any(|t| mime(name).contains(t)), "{name}");
        }
        assert_eq!((mime("x.PNG"), kind("报告.md"), kind("a.tar.gz")), ("image/png", "markdown", "other"));
    }

    #[test]
    fn changes_are_listed_with_their_kind() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| run_safe_git(dir.path(), GitOpClass::WorktreeLocal, args).unwrap();
        let commit = |words: &str| {
            git(&["add", "-A"]);
            git(&["-c", "user.name=T", "-c", "user.email=t@local", "commit", "-qm", words]);
            git_stdout(dir.path(), GitOpClass::ReadOnly, &["rev-parse", "HEAD"]).unwrap().trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.path().join("旧.txt"), "x").unwrap();
        let base = commit("a");
        std::fs::remove_file(dir.path().join("旧.txt")).unwrap();
        std::fs::write(dir.path().join("月 报.html"), "<p>").unwrap();
        let head = commit("b");
        let list: Vec<_> = changed(dir.path(), &base, &head).into_iter().map(|c| (c.path, c.change, c.kind)).collect();
        assert_eq!(list, [("旧.txt".to_string(), "deleted", "text"), ("月 报.html".to_string(), "added", "html")]);
    }
}
