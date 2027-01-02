//! Plugins of Tomo itself. They add pages and tools to the app. Skills are something else: they belong
//! to the Bots and live in the library, see `skills.rs`.
//!
//! A plugin is a folder with a `tomo-plugin.json`. Tomo starts no program of a plugin: its code only
//! runs in a page of its own, see `plugin_api.rs`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::skills::{inside, valid_name};
use crate::memory::write_regular_atomic;
use crate::multi_repo::RepoPool;

type HttpError = (StatusCode, String);

/// The plugin that brings the review workbench.
pub(super) const REVIEW: &str = "ui-review";

const BUILTIN: &[(&str, &[(&str, &str)])] = &[(
    REVIEW,
    &[
        (MANIFEST, include_str!("../../builtin-plugins/ui-review/tomo-plugin.json")),
        ("skills/ui-review/SKILL.md", include_str!("../../builtin-plugins/ui-review/skills/ui-review/SKILL.md")),
    ],
)];

const MANIFEST: &str = "tomo-plugin.json";
const MANIFEST_VERSION: u32 = 1;
const REGISTER: &str = "plugins.json";

// ---------------------------------------------------------------------------------------------
// The manifest
// ---------------------------------------------------------------------------------------------

/// What a page of a plugin may ask for. `plugin_api.rs` says what each one opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Capability {
    #[serde(rename = "bots:read")]
    BotsRead,
    #[serde(rename = "tasks:read")]
    TasksRead,
}

impl Capability {
    fn name(self) -> String {
        json!(self).as_str().unwrap_or_default().to_string()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Manifest {
    manifest_version: u32,
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    version: String,
    engines: Engines,
    contributes: Contributes,
    #[serde(default)]
    capabilities: Vec<Capability>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Engines {
    tomo: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Contributes {
    panels: Vec<Panel>,
    tools: Vec<Tool>,
    /// Folders with a `SKILL.md` that tells the Bots how to work with the plugin.
    skills: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Panel {
    pub(super) id: String,
    title: String,
    /// Name of one of the icons that the app has. Another name gives the icon of plugins.
    #[serde(default)]
    icon: String,
    #[serde(default)]
    pub(super) entry: String,
    #[serde(default)]
    placement: Placement,
    /// Page that is part of the app itself. Only for plugins that come with Tomo.
    #[serde(default)]
    native: String,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Placement {
    #[default]
    Page,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Tool {
    name: String,
    description: String,
    input_schema: Value,
    /// Tomo itself answers it. Only for plugins that come with Tomo.
    #[serde(default)]
    native: bool,
}

/// Why a folder cannot be a plugin: a code for the app, and the words for who writes the plugin.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Problem {
    code: &'static str,
    detail: String,
}

fn problem(code: &'static str, detail: impl Into<String>) -> Problem {
    Problem { code, detail: detail.into() }
}

fn version(raw: &str) -> Option<[u64; 3]> {
    let parts: Vec<u64> = raw.trim().split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

impl Manifest {
    fn read(dir: &Path, builtin: bool) -> Result<Self, Problem> {
        let raw = std::fs::read(dir.join(MANIFEST)).map_err(|e| problem("manifest", e.to_string()))?;
        // A newer format may have fields that are unknown here, so its version is looked at first.
        let about: Value = serde_json::from_slice(&raw).map_err(|e| problem("manifest", e.to_string()))?;
        let wanted = about["engines"]["tomo"].as_str().unwrap_or_default();
        let least = wanted.strip_prefix(">=").and_then(version);
        let least = least.ok_or_else(|| problem("manifest", "`engines.tomo` has to look like `>=1.2.3`"))?;
        if Some(least) > version(env!("CARGO_PKG_VERSION")) || about["manifestVersion"].as_u64() > Some(MANIFEST_VERSION.into()) {
            return Err(problem("newer_tomo", wanted));
        }
        let manifest: Self = serde_json::from_value(about).map_err(|e| problem("manifest", e.to_string()))?;
        manifest.check(dir, builtin).map_err(|e| problem("manifest", e))?;
        Ok(manifest)
    }

    fn check(&self, dir: &Path, builtin: bool) -> Result<(), String> {
        let Contributes { panels, tools, skills } = &self.contributes;
        if !valid_name(&self.id) || dir.file_name().is_none_or(|n| *n != *self.id) {
            return Err(format!("`id` is '{}', but it has to be the name of the folder", self.id));
        }
        if self.name.trim().is_empty() || self.name.chars().count() > 60 || version(&self.version).is_none() {
            return Err("`name` has to have 1 to 60 characters, and `version` has to look like `1.2.3`".to_string());
        }
        if panels.is_empty() && tools.is_empty() && skills.is_empty() {
            return Err("`contributes` is empty".to_string());
        }
        if !builtin && (panels.iter().any(|p| !p.native.is_empty()) || tools.iter().any(|t| t.native)) {
            return Err("`native` is only for plugins that come with Tomo".to_string());
        }
        for panel in panels.iter().filter(|p| p.native.is_empty()) {
            let page = panel.entry.ends_with(".html") && inside(dir, &panel.entry).is_some_and(|p| p.is_file());
            if !page || !valid_name(&panel.id) {
                return Err(format!("the panel '{}' needs an `id` and an `entry` that is an HTML file of the plugin", panel.id));
            }
        }
        if let Some(tool) = tools.iter().find(|t| !t.native) {
            return Err(format!("the tool '{}' cannot be offered to Bots yet", tool.name));
        }
        let missing = |s: &&String| inside(dir, s).is_none_or(|d| !d.join("SKILL.md").is_file());
        match skills.iter().find(missing) {
            Some(skill) => Err(format!("there is no `SKILL.md` in '{skill}'")),
            None => Ok(()),
        }
    }

    /// What the user agrees to when they switch the plugin on.
    fn grants(&self) -> Vec<String> {
        let tools = self.contributes.tools.iter().map(|t| format!("tool:{}", t.name));
        let skills = self.contributes.skills.iter().map(|s| format!("skill:{s}"));
        self.capabilities.iter().map(|c| c.name()).chain(tools).chain(skills).collect()
    }
}

// ---------------------------------------------------------------------------------------------
// The register
// ---------------------------------------------------------------------------------------------

/// What the user decided about a plugin.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    enabled: bool,
    #[serde(default = "yes")]
    sidebar: bool,
    /// Bots that have it. Empty means all.
    #[serde(default)]
    bots: Vec<String>,
    /// What the user agreed to, see `Manifest::grants`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    approved: Vec<String>,
}

fn yes() -> bool {
    true
}

pub(super) struct Plugin {
    manifest: Manifest,
    pub(super) dir: PathBuf,
    builtin: bool,
    entry: Entry,
}

impl Plugin {
    /// It wants more than the user agreed to. Until they do, it is off.
    fn asks(&self) -> bool {
        !self.builtin && self.manifest.grants().iter().any(|g| !self.entry.approved.contains(g))
    }

    pub(super) fn is_on(&self) -> bool {
        self.entry.enabled && !self.asks()
    }

    fn is_for(&self, bot: Option<&str>) -> bool {
        self.is_on() && (self.entry.bots.is_empty() || bot.is_some_and(|b| self.entry.bots.iter().any(|x| x == b)))
    }

    pub(super) fn may(&self, what: Capability) -> bool {
        self.manifest.capabilities.contains(&what)
    }

    pub(super) fn panel(&self, id: &str) -> Option<&Panel> {
        self.manifest.contributes.panels.iter().find(|p| p.id == id && p.native.is_empty())
    }
}

fn config(settings_path: &Path) -> &Path {
    settings_path.parent().unwrap_or(Path::new("."))
}

fn home(settings_path: &Path) -> &Path {
    let config = config(settings_path);
    config.parent().unwrap_or(config)
}

fn unpacked(settings_path: &Path) -> PathBuf {
    home(settings_path).join("builtin-plugins")
}

/// Plugins that the user added.
fn added(settings_path: &Path) -> PathBuf {
    home(settings_path).join("plugins")
}

/// What the plugins themselves keep.
pub(super) fn data(settings_path: &Path) -> PathBuf {
    home(settings_path).join("plugin-data")
}

/// Folders that no Bot may write to.
pub(crate) fn folders(settings_path: &Path) -> Vec<PathBuf> {
    vec![unpacked(settings_path), added(settings_path), data(settings_path)]
}

fn entries(config: &Path) -> BTreeMap<String, Entry> {
    serde_json::from_slice(&std::fs::read(config.join(REGISTER)).unwrap_or_default()).unwrap_or_default()
}

fn save(config: &Path, entries: &BTreeMap<String, Entry>) -> Result<(), String> {
    let raw = serde_json::to_vec_pretty(entries).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(config).map_err(|e| e.to_string())?;
    write_regular_atomic(config, REGISTER, &raw)
}

pub(super) fn is_ours(id: &str) -> bool {
    BUILTIN.iter().any(|(n, _)| *n == id)
}

/// Keeps how a plugin was set in version 0.1.1, unless the user has set it since.
pub(super) fn take_over(config: &Path, id: &str, enabled: bool, bots: Vec<String>) -> Result<(), String> {
    let mut entries = entries(config);
    if entries.contains_key(id) {
        return Ok(());
    }
    entries.insert(id.to_string(), Entry { enabled, sidebar: true, bots, approved: Vec::new() });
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

fn load(settings_path: &Path, id: &str, known: &BTreeMap<String, Entry>) -> Result<Plugin, Problem> {
    let builtin = is_ours(id);
    let dir = if builtin { unpacked(settings_path) } else { added(settings_path) }.join(id);
    let manifest = Manifest::read(&dir, builtin)?;
    // What comes with Tomo is on. Everything else waits for the user.
    let fresh = Entry { enabled: builtin, sidebar: true, bots: Vec::new(), approved: Vec::new() };
    Ok(Plugin { manifest, dir, builtin, entry: known.get(id).cloned().unwrap_or(fresh) })
}

/// Every plugin, by the name of its folder: those of Tomo first.
fn all(settings_path: &Path) -> Vec<(String, Result<Plugin, Problem>)> {
    let known = entries(config(settings_path));
    let folders = std::fs::read_dir(added(settings_path)).into_iter().flatten().flatten().map(|e| e.path());
    let mut theirs: Vec<String> = folders
        .filter(|d| d.join(MANIFEST).is_file())
        .map(|d| d.file_name().unwrap_or_default().to_string_lossy().into_owned())
        .filter(|id| valid_name(id) && !is_ours(id))
        .collect();
    theirs.sort();
    let ids = BUILTIN.iter().map(|(n, _)| (*n).to_string()).chain(theirs);
    ids.map(|id| (id.clone(), load(settings_path, &id, &known))).collect()
}

fn working(settings_path: &Path) -> Vec<Plugin> {
    all(settings_path).into_iter().filter_map(|(_, p)| p.ok()).filter(Plugin::is_on).collect()
}

pub(super) fn find(settings_path: &Path, id: &str) -> Option<Plugin> {
    valid_name(id).then(|| load(settings_path, id, &entries(config(settings_path))).ok()).flatten()
}

/// Whether a plugin is switched on for anyone.
pub(super) fn is_on(settings_path: &Path, id: &str) -> bool {
    find(settings_path, id).is_some_and(|p| p.is_on())
}

/// Whether a Bot has a plugin that is switched on.
pub(super) fn has(settings_path: &Path, bot: Option<&str>, id: &str) -> bool {
    find(settings_path, id).is_some_and(|p| p.is_for(bot))
}

/// What plugins tell a Bot about working with them: the name of the plugin and the folder.
pub(super) fn skills_for(settings_path: &Path, bot: Option<&str>) -> Vec<(String, PathBuf)> {
    let theirs = working(settings_path).into_iter().filter(|p| p.is_for(bot));
    theirs.flat_map(|p| p.manifest.contributes.skills.iter().map(|s| (p.manifest.id.clone(), p.dir.join(s))).collect::<Vec<_>>()).collect()
}

/// Tools that the plugins offer to Bots.
pub(super) fn tools(settings_path: &Path) -> Vec<Value> {
    let all = working(settings_path).into_iter().flat_map(|p| p.manifest.contributes.tools);
    all.map(|t| json!({ "name": t.name, "description": t.description, "inputSchema": t.input_schema })).collect()
}

// ---------------------------------------------------------------------------------------------
// The plugin centre
// ---------------------------------------------------------------------------------------------

pub(crate) async fn list(State(pool): State<RepoPool>, headers: HeaderMap) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let one = |(id, plugin): (String, Result<Plugin, Problem>)| match plugin {
        Ok(p) => {
            let m = &p.manifest;
            json!({
                "id": id, "name": m.name, "description": m.description, "version": m.version, "builtin": p.builtin,
                "panels": m.contributes.panels, "tools": m.contributes.tools.iter().map(|t| &t.name).collect::<Vec<_>>(),
                "skills": m.contributes.skills.len(), "capabilities": m.capabilities, "grants": m.grants(),
                "enabled": p.is_on(), "asks": p.asks(), "sidebar": p.entry.sidebar, "bots": p.entry.bots,
            })
        }
        Err(problem) => json!({ "id": id, "name": id, "problem": problem }),
    };
    Ok(Json(json!({ "plugins": all(&pool.settings_path).into_iter().map(one).collect::<Vec<_>>() })))
}

#[derive(Debug, Deserialize)]
pub(crate) struct Change {
    enabled: Option<bool>,
    sidebar: Option<bool>,
    bots: Option<Vec<String>>,
    /// The `grants` that the user was shown and agreed to.
    approve: Option<Vec<String>>,
}

pub(crate) async fn change(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(req): Json<Change>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let _write_guard = pool.settings_write_lock.lock().await;
    let mut plugin = find(&pool.settings_path, &id).ok_or((StatusCode::NOT_FOUND, "there is no such plugin".to_string()))?;
    plugin.entry.approved = req.approve.unwrap_or(plugin.entry.approved);
    plugin.entry.sidebar = req.sidebar.unwrap_or(plugin.entry.sidebar);
    plugin.entry.bots = req.bots.unwrap_or(plugin.entry.bots);
    plugin.entry.enabled = req.enabled.unwrap_or(plugin.entry.enabled);
    if req.enabled == Some(true) && plugin.asks() {
        return Err((StatusCode::CONFLICT, "the user has not agreed to all that this plugin wants".to_string()));
    }
    if !plugin.is_on() {
        super::preview::close_plugin(&plugin.dir);
    }
    let config = config(&pool.settings_path);
    let mut all = entries(config);
    all.insert(id, plugin.entry);
    save(config, &all).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    pool.main_chats.changed();
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(change: impl FnOnce(&mut Value)) -> Result<Manifest, Problem> {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("notes");
        std::fs::create_dir_all(dir.join("skills/notes")).unwrap();
        std::fs::write(dir.join("index.html"), "<p>").unwrap();
        std::fs::write(home.path().join("other.html"), "<p>").unwrap();
        let mut about = json!({
            "manifestVersion": 1, "id": "notes", "name": "Notes", "version": "1.0.0", "engines": { "tomo": ">=0.1.0" },
            "contributes": { "panels": [{ "id": "main", "title": "Notes", "entry": "index.html", "placement": "page" }] },
            "capabilities": ["tasks:read"]
        });
        change(&mut about);
        std::fs::write(dir.join(MANIFEST), about.to_string()).unwrap();
        Manifest::read(&dir, false)
    }

    #[test]
    fn a_manifest_says_what_is_wrong_with_it() {
        assert_eq!(read(|_| {}).unwrap().grants(), ["tasks:read"]);
        let code = |change: fn(&mut Value)| read(change).unwrap_err().code;
        assert_eq!(code(|m| m["engines"]["tomo"] = json!(">=99.0.0")), "newer_tomo");
        // The version counts first, so a field of a later format does not look like a mistake.
        assert_eq!(code(|m| { m["engines"]["tomo"] = json!(">=99.0.0"); m["themes"] = json!([]) }), "newer_tomo");
        assert_eq!(code(|m| m["manifestVersion"] = json!(2)), "newer_tomo");
        let detail = |change: fn(&mut Value)| read(change).unwrap_err().detail;
        assert!(detail(|m| m["main"] = json!("run.js")).contains("unknown field `main`"));
        assert!(detail(|m| m["capabilities"] = json!(["secrets:read"])).contains("secrets:read"));
        assert!(detail(|m| m["engines"] = json!({ "tomo": "0.1" })).contains("engines.tomo"));
        assert!(detail(|m| m["id"] = json!("other")).contains("name of the folder"));
        assert!(detail(|m| m["contributes"] = json!({})).contains("empty"));
        assert!(detail(|m| m["contributes"]["panels"][0]["entry"] = json!("../other.html")).contains("entry"));
        assert!(detail(|m| m["contributes"]["panels"][0]["native"] = json!("review")).contains("native"));
        assert!(detail(|m| m["contributes"]["skills"] = json!(["skills/notes"])).contains("SKILL.md"));
        assert!(detail(|m| m["contributes"]["tools"] = json!([{ "name": "x", "description": "x", "inputSchema": {} }])).contains("yet"));
    }
}
