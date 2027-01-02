//! Plugins of Tomo itself. They add pages and tools to the app. Skills are something else: they belong
//! to the Bots and live in the library, see `skills.rs`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::memory::write_regular_atomic;
use crate::multi_repo::RepoPool;

type HttpError = (StatusCode, String);

/// The plugin that brings the review workbench.
pub(super) const REVIEW: &str = "ui-review";

const BUILTIN: &[(&str, &[(&str, &str)])] = &[(
    REVIEW,
    &[
        (".claude-plugin/plugin.json", include_str!("../../builtin-plugins/ui-review/.claude-plugin/plugin.json")),
        ("tomo.json", include_str!("../../builtin-plugins/ui-review/tomo.json")),
        ("skills/ui-review/SKILL.md", include_str!("../../builtin-plugins/ui-review/skills/ui-review/SKILL.md")),
    ],
)];

const SWITCHES: &str = "plugins.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    enabled: bool,
    /// Bots that have it. Empty means all.
    #[serde(default)]
    bots: Vec<String>,
}

impl Default for Entry {
    fn default() -> Self {
        Self { enabled: true, bots: Vec::new() }
    }
}

#[derive(Serialize)]
pub(crate) struct Installed {
    name: &'static str,
    /// Page of Tomo that belongs to it.
    view: String,
    #[serde(flatten)]
    entry: Entry,
}

fn config(settings_path: &Path) -> &Path {
    settings_path.parent().unwrap_or(Path::new("."))
}

fn unpacked(settings_path: &Path) -> PathBuf {
    let config = config(settings_path);
    config.parent().unwrap_or(config).join("builtin-plugins")
}

fn entries(config: &Path) -> BTreeMap<String, Entry> {
    serde_json::from_slice(&std::fs::read(config.join(SWITCHES)).unwrap_or_default()).unwrap_or_default()
}

fn save(config: &Path, entries: &BTreeMap<String, Entry>) -> Result<(), String> {
    let raw = serde_json::to_vec_pretty(entries).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(config).map_err(|e| e.to_string())?;
    write_regular_atomic(config, SWITCHES, &raw)
}

pub(super) fn is_ours(name: &str) -> bool {
    BUILTIN.iter().any(|(n, _)| *n == name)
}

/// Keeps how a plugin was set in version 0.1.1, unless the user has set it since.
pub(super) fn take_over(config: &Path, name: &str, enabled: bool, bots: Vec<String>) -> Result<(), String> {
    let mut entries = entries(config);
    if entries.contains_key(name) {
        return Ok(());
    }
    entries.insert(name.to_string(), Entry { enabled, bots });
    save(config, &entries)
}

/// Writes the plugins that come with Tomo into its folder.
pub(crate) fn unpack_builtin(settings_path: &Path) {
    for (name, files) in BUILTIN {
        for (file, body) in *files {
            let path = unpacked(settings_path).join(name).join(file);
            if std::fs::read(&path).is_ok_and(|b| b == body.as_bytes()) {
                continue;
            }
            let (dir, file) = (path.parent().unwrap_or(&path), path.file_name().unwrap_or_default().to_string_lossy());
            let written = std::fs::create_dir_all(dir).map_err(|e| e.to_string()).and_then(|()| write_regular_atomic(dir, &file, body.as_bytes()));
            if let Err(e) = written {
                tracing::warn!(name, error = %e, "cannot unpack a plugin of Tomo");
            }
        }
    }
}

fn entry(settings_path: &Path, name: &str) -> Option<Entry> {
    is_ours(name).then(|| entries(config(settings_path)).remove(name).unwrap_or_default())
}

/// Whether a plugin is switched on for anyone.
pub(super) fn is_on(settings_path: &Path, name: &str) -> bool {
    entry(settings_path, name).is_some_and(|e| e.enabled)
}

/// Whether a Bot has a plugin that is switched on.
pub(super) fn has(settings_path: &Path, bot: Option<&str>, name: &str) -> bool {
    let may = |e: &Entry| e.bots.is_empty() || bot.is_some_and(|b| e.bots.iter().any(|x| x == b));
    entry(settings_path, name).is_some_and(|e| e.enabled && may(&e))
}

/// Folders of the plugins that a Bot has, whose skills it gets.
pub(super) fn folders_of(settings_path: &Path, bot: Option<&str>) -> Vec<(String, PathBuf)> {
    let names = BUILTIN.iter().map(|(n, _)| *n).filter(|n| has(settings_path, bot, n));
    names.map(|n| (n.to_string(), unpacked(settings_path).join(n))).collect()
}

/// Folder that later prompts are made from.
pub(crate) fn folder(settings_path: &Path) -> PathBuf {
    unpacked(settings_path)
}

pub(crate) async fn list(State(pool): State<RepoPool>, headers: HeaderMap) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let all = BUILTIN.iter().filter_map(|(name, files)| {
        let about: Value = files.iter().find(|(f, _)| *f == "tomo.json").and_then(|(_, body)| serde_json::from_str(body).ok())?;
        Some(Installed { name, view: about["view"].as_str().unwrap_or_default().to_string(), entry: entry(&pool.settings_path, name)? })
    });
    Ok(Json(serde_json::json!({ "plugins": all.collect::<Vec<_>>() })))
}

#[derive(Debug, Deserialize)]
pub(crate) struct Change {
    enabled: Option<bool>,
    bots: Option<Vec<String>>,
}

pub(crate) async fn change(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    UrlPath(name): UrlPath<String>,
    Json(req): Json<Change>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let _write_guard = pool.settings_write_lock.lock().await;
    let mut now = entry(&pool.settings_path, &name).ok_or((StatusCode::NOT_FOUND, "there is no such plugin".to_string()))?;
    now.enabled = req.enabled.unwrap_or(now.enabled);
    now.bots = req.bots.unwrap_or(now.bots);
    let config = config(&pool.settings_path);
    let mut all = entries(config);
    all.insert(name, now);
    save(config, &all).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    pool.main_chats.changed();
    Ok(Json(serde_json::json!({ "ok": true })))
}
