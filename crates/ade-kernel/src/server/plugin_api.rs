//! What a page of a plugin can ask of Tomo.
//!
//! The page runs on a port of its own and has neither the token nor the address of the kernel. The
//! app passes its calls on, and every one is checked here: the plugin is on, the user agreed to what
//! the call needs, and its parameters are right. No method sends, approves, merges or deletes.

use std::path::Path;
use std::sync::Mutex;

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::plugins::{self, Capability, Plugin};
use super::{main_chat, preview};
use crate::memory::write_regular_atomic;
use crate::multi_repo::RepoPool;

type HttpError = (StatusCode, String);

const STORAGE: &str = "storage.json";
/// All that a plugin keeps.
const MAX_STORAGE: usize = 5 * 1024 * 1024;
/// Body of one call: all of the storage in one value, and what goes around it.
pub(crate) const MAX_CALL: usize = MAX_STORAGE + 64 * 1024;
const MAX_KEY: usize = 200;

const METHODS: &[(&str, Option<Capability>)] = &[
    ("storage.get", None),
    ("storage.set", None),
    ("storage.delete", None),
    ("storage.keys", None),
    ("bots.list", Some(Capability::BotsRead)),
    ("tasks.list", Some(Capability::TasksRead)),
    ("tasks.read", Some(Capability::TasksRead)),
];

/// An error for the page. Its first word is the `code` that the page gets.
fn refuse(status: StatusCode, code: &str, words: impl std::fmt::Display) -> HttpError {
    (status, format!("{code}: {words}"))
}

fn plugin(pool: &RepoPool, id: &str) -> Result<Plugin, HttpError> {
    plugins::find(&pool.settings_path, id)
        .filter(Plugin::is_on)
        .ok_or_else(|| refuse(StatusCode::NOT_FOUND, "not_permitted", "this plugin is switched off"))
}

#[derive(Debug, Deserialize)]
pub(crate) struct Wanted {
    panel: String,
}

/// Opens a page of a plugin and says which methods it may call.
pub(crate) async fn page(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(req): Json<Wanted>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let plugin = plugin(&pool, &id)?;
    let panel = plugin.panel(&req.panel).ok_or((StatusCode::NOT_FOUND, "there is no such page".to_string()))?;
    let site = preview::Site::Plugin { root: plugin.dir.clone(), start: panel.entry.trim_start_matches("./").to_string() };
    let url = preview::open(site).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let methods: Vec<&str> = METHODS.iter().filter(|(_, needs)| needs.is_none_or(|c| plugin.may(c))).map(|(m, _)| *m).collect();
    Ok(Json(json!({ "url": url, "methods": methods })))
}

#[derive(Debug, Deserialize)]
pub(crate) struct Call {
    method: String,
    #[serde(default)]
    params: Value,
}

pub(crate) async fn call(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(req): Json<Call>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let plugin = plugin(&pool, &id)?;
    let Some((_, needs)) = METHODS.iter().find(|(m, _)| *m == req.method) else {
        return Err(refuse(StatusCode::NOT_FOUND, "unknown_method", format!("Tomo has no method `{}`", req.method)));
    };
    if let Some(needs) = needs.filter(|c| !plugin.may(*c)) {
        return Err(refuse(StatusCode::FORBIDDEN, "not_permitted", format!("`{}` needs the capability {}", req.method, json!(needs))));
    }
    let result = match req.method.as_str() {
        "bots.list" => {
            params::<Nothing>(req.params)?;
            let settings = pool.settings.read().await;
            let bots = settings.bots.iter().filter(|b| b.enabled);
            json!(bots.map(|b| json!({ "id": b.id, "name": b.name, "role": b.role })).collect::<Vec<_>>())
        }
        "tasks.list" => {
            params::<Nothing>(req.params)?;
            json!(main_chat::tasks_for_plugins(&pool).await)
        }
        "tasks.read" => {
            let One { id } = params(req.params)?;
            main_chat::task_for_plugins(&pool, &id).await.ok_or_else(|| refuse(StatusCode::NOT_FOUND, "invalid_params", format!("there is no task `{id}`")))?
        }
        method => storage(&plugins::data(&pool.settings_path).join(&id), method, req.params)?,
    };
    Ok(Json(json!({ "result": result })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct One {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    key: String,
    value: Value,
}

fn params<T: DeserializeOwned>(raw: Value) -> Result<T, HttpError> {
    let raw = if raw.is_null() { json!({}) } else { raw };
    serde_json::from_value(raw).map_err(|e| refuse(StatusCode::BAD_REQUEST, "invalid_params", e))
}

/// Reads and changes what a plugin keeps. One call at a time, so that none undoes another.
fn storage(dir: &Path, method: &str, raw: Value) -> Result<Value, HttpError> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let broken = |e: String| refuse(StatusCode::INTERNAL_SERVER_ERROR, "action_failed", e);
    let mut kept: Map<String, Value> = match std::fs::read(dir.join(STORAGE)) {
        Ok(raw) => serde_json::from_slice(&raw).map_err(|e| broken(e.to_string()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Map::new(),
        Err(e) => return Err(broken(e.to_string())),
    };
    match method {
        "storage.keys" => {
            params::<Nothing>(raw)?;
            return Ok(json!(kept.keys().collect::<Vec<_>>()));
        }
        "storage.get" => return Ok(kept.remove(&params::<Key>(raw)?.key).unwrap_or_default()),
        "storage.delete" => {
            if kept.remove(&params::<Key>(raw)?.key).is_none() {
                return Ok(Value::Null);
            }
        }
        _ => {
            let Pair { key, value } = params(raw)?;
            if key.is_empty() || key.len() > MAX_KEY {
                return Err(refuse(StatusCode::BAD_REQUEST, "invalid_params", format!("a key has 1 to {MAX_KEY} bytes")));
            }
            kept.insert(key, value);
        }
    }
    let raw = serde_json::to_vec(&kept).map_err(|e| broken(e.to_string()))?;
    if raw.len() > MAX_STORAGE {
        return Err(refuse(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "a plugin can keep 5 MB"));
    }
    std::fs::create_dir_all(dir).map_err(|e| broken(e.to_string()))?;
    write_regular_atomic(dir, STORAGE, &raw).map_err(broken)?;
    Ok(Value::Null)
}
