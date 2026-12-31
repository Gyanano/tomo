//! Suggestions that a Bot hands in for the user to judge, each with a before, an after and a reason.
//! What the user accepts becomes one task. This is the review workbench of the plugin `ui-review`.

use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use super::now_ms;
use crate::memory::write_regular_atomic;
use crate::multi_repo::RepoPool;

type HttpError = (StatusCode, String);

const MAX_KEPT: usize = 200;
const MAX_ITEMS: usize = 40;
const MAX_TITLE: usize = 160;
const MAX_REASON: usize = 2_000;
const MAX_TEXT: usize = 8_000;
const MAX_IMAGE: u64 = 12 * 1024 * 1024;

/// One writer at a time for all reviews.
static WRITING: Mutex<()> = Mutex::const_new(());

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Verdict {
    #[default]
    Pending,
    Accepted,
    Ignored,
    /// A task carries it out.
    Sent,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Side {
    #[serde(default)]
    text: String,
    /// Name of a picture in the folder of the review.
    #[serde(default)]
    image: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Item {
    title: String,
    reason: String,
    #[serde(default)]
    place: String,
    #[serde(default)]
    before: Side,
    #[serde(default)]
    after: Side,
    #[serde(default)]
    verdict: Verdict,
    /// The task or plan that carries it out.
    #[serde(default)]
    task: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Review {
    id: u64,
    title: String,
    bot_id: String,
    channel_id: String,
    #[serde(default)]
    repo_path: Option<String>,
    #[serde(default)]
    project: Option<String>,
    created_at_ms: u64,
    items: Vec<Item>,
}

/// What a chat says about a review that still has something to decide.
#[derive(Clone, Debug, Serialize)]
pub(super) struct Open {
    id: u64,
    channel_id: String,
    bot_id: String,
    title: String,
    pending: usize,
    /// Accepted, but no task carries them out yet.
    accepted: usize,
}

/// Who hands a review in, and for what.
pub(super) struct From {
    pub(super) bot_id: String,
    pub(super) channel_id: String,
    pub(super) repo_path: Option<String>,
    pub(super) project: Option<String>,
}

pub(super) fn spec() -> Value {
    json!({
        "name": "submit_review",
        "description": "Hand in suggestions for the user to accept or ignore one by one in the review workbench. Only after the skill `ui-review` told you how. It changes nothing.",
        "inputSchema": { "type": "object", "properties": {
            "title": { "type": "string", "description": "What was reviewed, in the user's language" },
            "project": { "type": "string", "description": "In a main chat only: name or path of the project" },
            "items": { "type": "array", "items": { "type": "object", "properties": {
                "title": { "type": "string" },
                "reason": { "type": "string" },
                "where": { "type": "string", "description": "Page and file" },
                "before": { "type": "string", "description": "How it is now, in words" },
                "after": { "type": "string", "description": "How it should be, in words" },
                "before_image": { "type": "string", "description": "Path of a PNG, JPEG, WebP or GIF file" },
                "after_image": { "type": "string" }
            }, "required": ["title", "reason"] } }
        }, "required": ["title", "items"] }
    })
}

#[derive(Debug, Deserialize)]
struct NewItem {
    title: String,
    reason: String,
    #[serde(default, rename = "where")]
    place: String,
    #[serde(default)]
    before: String,
    #[serde(default)]
    after: String,
    #[serde(default)]
    before_image: String,
    #[serde(default)]
    after_image: String,
}

#[derive(Debug, Deserialize)]
struct NewReview {
    title: String,
    items: Vec<NewItem>,
}

fn folder(settings_path: &Path) -> PathBuf {
    let config = settings_path.parent().unwrap_or(Path::new("."));
    config.parent().unwrap_or(config).join("reviews")
}

fn read(settings_path: &Path) -> Vec<Review> {
    let raw = std::fs::read(folder(settings_path).join("index.json")).unwrap_or_default();
    serde_json::from_slice(&raw).unwrap_or_default()
}

fn save(settings_path: &Path, all: &[Review]) -> Result<(), String> {
    let raw = serde_json::to_vec(all).map_err(|e| e.to_string())?;
    let dir = folder(settings_path);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    write_regular_atomic(&dir, "index.json", &raw)
}

fn kind_of(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some(("png", "image/png")),
        [0xff, 0xd8, 0xff, ..] => Some(("jpg", "image/jpeg")),
        [b'G', b'I', b'F', b'8', ..] => Some(("gif", "image/gif")),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some(("webp", "image/webp")),
        _ => None,
    }
}

/// Keeps a review. `find` gives the real path of a file that the Bot may show.
pub(super) async fn submit(
    settings_path: &Path,
    from: From,
    raw: Value,
    find: impl Fn(&str) -> Result<PathBuf, String>,
) -> Result<Value, String> {
    let new: NewReview = serde_json::from_value(raw).map_err(|e| format!("invalid arguments: {e}"))?;
    if new.items.is_empty() || new.items.len() > MAX_ITEMS {
        return Err(format!("a review has 1 to {MAX_ITEMS} suggestions"));
    }
    let line = |field: &str, text: &str, max: usize, needed: bool| -> Result<String, String> {
        let text = text.trim();
        if (needed && text.is_empty()) || text.chars().count() > max || text.contains('\0') {
            return Err(format!("`{field}` must have at most {max} characters{}", if needed { " and not be empty" } else { "" }));
        }
        Ok(text.to_string())
    };
    let title = line("title", &new.title, MAX_TITLE, true)?;
    let _guard = WRITING.lock().await;
    let mut all = read(settings_path);
    let id = all.iter().map(|r| r.id).max().unwrap_or(0) + 1;
    let dir = folder(settings_path).join(id.to_string());
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let picture = |raw: &str, name: String| -> Result<Option<String>, String> {
        if raw.trim().is_empty() {
            return Ok(None);
        }
        let path = find(raw.trim())?;
        if std::fs::metadata(&path).map_err(|e| format!("'{raw}': {e}"))?.len() > MAX_IMAGE {
            return Err(format!("'{raw}' is larger than {} MB", MAX_IMAGE / 1024 / 1024));
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("'{raw}': {e}"))?;
        let (ending, _) = kind_of(&bytes).ok_or_else(|| format!("'{raw}' is not a PNG, JPEG, WebP or GIF picture"))?;
        let name = format!("{name}.{ending}");
        std::fs::write(dir.join(&name), bytes).map_err(|e| e.to_string())?;
        Ok(Some(name))
    };
    let items: Result<Vec<Item>, String> = new.items.iter().enumerate().map(|(n, i)| {
        Ok(Item {
            title: line("title", &i.title, MAX_TITLE, true)?,
            reason: line("reason", &i.reason, MAX_REASON, true)?,
            place: line("where", &i.place, 400, false)?,
            before: Side { text: line("before", &i.before, MAX_TEXT, false)?, image: picture(&i.before_image, format!("{n}-before"))? },
            after: Side { text: line("after", &i.after, MAX_TEXT, false)?, image: picture(&i.after_image, format!("{n}-after"))? },
            verdict: Verdict::Pending,
            task: None,
        })
    }).collect();
    let items = match items {
        Ok(items) => items,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
    };
    let count = items.len();
    all.push(Review {
        id,
        title,
        bot_id: from.bot_id,
        channel_id: from.channel_id,
        repo_path: from.repo_path,
        project: from.project,
        created_at_ms: now_ms(),
        items,
    });
    while all.len() > MAX_KEPT {
        let old = all.remove(0);
        let _ = std::fs::remove_dir_all(folder(settings_path).join(old.id.to_string()));
    }
    save(settings_path, &all)?;
    Ok(json!({ "handed_in": count, "note": "The user sees them in the review workbench and decides there. Say in one or two sentences how many there are and which one matters most." }))
}

/// Reviews with something left to decide.
pub(super) fn open(settings_path: &Path) -> Vec<Open> {
    let all = read(settings_path);
    let left = |r: &Review, v: Verdict| r.items.iter().filter(|i| i.verdict == v).count();
    all.into_iter().filter(|r| left(r, Verdict::Pending) + left(r, Verdict::Accepted) > 0).map(|r| Open {
        pending: left(&r, Verdict::Pending),
        accepted: left(&r, Verdict::Accepted),
        id: r.id,
        channel_id: r.channel_id,
        bot_id: r.bot_id,
        title: r.title,
    }).collect()
}

/// How a task that handed in suggestions goes on, for the Bot that reports it.
pub(super) fn after_task(settings_path: &Path, bot_id: &str, channel_id: &str, since_ms: u64) -> Option<String> {
    let all = read(settings_path);
    let mine = all.iter().rfind(|r| r.bot_id == bot_id && r.channel_id == channel_id && r.created_at_ms >= since_ms)?;
    Some(format!(
        "It handed in {} suggestions. The user sees a card for them below your answer. In the review workbench they accept or ignore each one, and a button there gives the accepted ones to the Bot as a task. So do not offer to start that task yourself.",
        mine.items.len()
    ))
}

pub(crate) async fn list(State(pool): State<RepoPool>, headers: HeaderMap) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let mut all = read(&pool.settings_path);
    all.reverse();
    Ok(Json(json!({ "reviews": all })))
}

fn unknown() -> HttpError {
    (StatusCode::NOT_FOUND, "this review does not exist any more".to_string())
}

fn internal(e: String) -> HttpError {
    (StatusCode::INTERNAL_SERVER_ERROR, e)
}

#[derive(Debug, Deserialize)]
pub(crate) struct Picture {
    item: usize,
    side: String,
}

pub(crate) async fn picture(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<u64>,
    Query(wanted): Query<Picture>,
) -> Result<Response, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let review = read(&pool.settings_path).into_iter().find(|r| r.id == id).ok_or_else(unknown)?;
    let item = review.items.get(wanted.item).ok_or_else(unknown)?;
    let side = if wanted.side == "after" { &item.after } else { &item.before };
    let name = side.image.as_deref().ok_or_else(unknown)?;
    let bytes = std::fs::read(folder(&pool.settings_path).join(id.to_string()).join(name)).map_err(|_| unknown())?;
    let (_, mime) = kind_of(&bytes).ok_or_else(unknown)?;
    Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .map_err(|e| internal(e.to_string()))
}

#[derive(Debug, Deserialize)]
pub(crate) struct Decide {
    item: usize,
    verdict: Verdict,
}

pub(crate) async fn decide(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<u64>,
    Json(req): Json<Decide>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let _guard = WRITING.lock().await;
    let mut all = read(&pool.settings_path);
    let item = all.iter_mut().find(|r| r.id == id).and_then(|r| r.items.get_mut(req.item)).ok_or_else(unknown)?;
    if item.verdict == Verdict::Sent || req.verdict == Verdict::Sent {
        return Err((StatusCode::CONFLICT, "a task carries this out already".to_string()));
    }
    item.verdict = req.verdict;
    save(&pool.settings_path, &all).map_err(internal)?;
    drop(_guard);
    pool.main_chats.changed();
    Ok(Json(json!({ "ok": true })))
}

fn side_words(name: &str, side: &Side, dir: &Path) -> String {
    let mut out = String::new();
    if !side.text.is_empty() {
        out.push_str(&format!("{name}: {}\n", side.text));
    }
    if let Some(image) = &side.image {
        out.push_str(&format!("{name}, picture: `{}`\n", dir.join(image).display()));
    }
    out
}

/// Brief of the task that carries the accepted suggestions out.
fn brief(review: &Review, dir: &Path) -> (String, Vec<usize>) {
    let mut out = format!("Carry out these suggestions from the review \"{}\". The user accepted each of them. Change nothing else. If it is something visual, look at the result yourself and hand over pictures of it; the skill `{REVIEW}` has the command that takes pictures in the sandbox.\n", review.title, REVIEW = super::plugins::REVIEW);
    let mut taken = Vec::new();
    for (n, item) in review.items.iter().enumerate().filter(|(_, i)| i.verdict == Verdict::Accepted) {
        let mut part = format!("\n{}. {}\nWhy: {}\n", taken.len() + 1, item.title, item.reason);
        if !item.place.is_empty() {
            part.push_str(&format!("Where: {}\n", item.place));
        }
        part.push_str(&side_words("Before", &item.before, dir));
        part.push_str(&side_words("After", &item.after, dir));
        if out.chars().count() + part.chars().count() > super::main_chat::MAX_PLAN_NOTE {
            break;
        }
        out.push_str(&part);
        taken.push(n);
    }
    (out, taken)
}

#[derive(Debug, Deserialize)]
pub(crate) struct Send {
    /// Starts the task now instead of only planning it.
    start: bool,
    /// Title of the task, in the user's language.
    title: String,
}

/// Makes one task of everything that the user accepted.
pub(crate) async fn send(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<u64>,
    Json(req): Json<Send>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let _guard = WRITING.lock().await;
    let mut all = read(&pool.settings_path);
    let review = all.iter_mut().find(|r| r.id == id).ok_or_else(unknown)?;
    let dir = folder(&pool.settings_path).join(id.to_string());
    let (note, taken) = brief(review, &dir);
    if taken.is_empty() {
        return Err((StatusCode::CONFLICT, "nothing is accepted yet".to_string()));
    }
    let task = super::main_chat::plan_for(&pool, &review.channel_id, &review.bot_id, &req.title, note, review.repo_path.clone())
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    for n in taken {
        (review.items[n].verdict, review.items[n].task) = (Verdict::Sent, Some(task));
    }
    save(&pool.settings_path, &all).map_err(internal)?;
    drop(_guard);
    // If it cannot start now, for example without a Bot, it stays in the list for later.
    let started = req.start && super::main_chat::start_planned(&pool, task).await.map_err(|(_, e)| tracing::warn!(error = %e, "a review task did not start")).is_ok();
    pool.main_chats.changed();
    Ok(Json(json!({ "task": task, "started": started })))
}

pub(crate) async fn remove(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<u64>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let _guard = WRITING.lock().await;
    let mut all = read(&pool.settings_path);
    let before = all.len();
    all.retain(|r| r.id != id);
    if all.len() == before {
        return Err(unknown());
    }
    save(&pool.settings_path, &all).map_err(internal)?;
    let _ = std::fs::remove_dir_all(folder(&pool.settings_path).join(id.to_string()));
    drop(_guard);
    pool.main_chats.changed();
    Ok(Json(json!({ "ok": true })))
}
