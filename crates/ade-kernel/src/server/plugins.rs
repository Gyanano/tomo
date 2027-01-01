//! Plugins: folders with skills and MCP servers, in the format of Claude Code. Tomo copies them into
//! its own folder and tells every engine about them, so they work with all of them. Hooks and other
//! parts that belong to one engine are named, but do nothing here.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use ade_harness::{validate_mcp_server_spec, McpServerSpec, McpTransport};
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{code, now_ms};
use crate::memory::{parse_skill_frontmatter, write_regular_atomic};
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

const MAX_FILES: usize = 5_000;
const MAX_BYTES: u64 = 200 * 1024 * 1024;
const MAX_SKILLS: usize = 200;
const MAX_TEXT: u64 = 256 * 1024;
/// Room for the plugins in a prompt, in bytes.
const PROMPT_ROOM: usize = 10 * 1024;
/// A server on the web that takes longer to answer is taken as it is.
const ASK_FOR: Duration = Duration::from_secs(5);
/// What a plugin may have that only its own engine understands.
const FOREIGN: &[&str] = &["hooks", "agents", "output-styles", ".lsp.json"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Skill {
    name: String,
    description: String,
    #[serde(skip)]
    path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Server {
    name: String,
    /// The command or address, for the user to judge.
    runs: String,
    /// Environment variables that it wants and that are not set.
    needs: Vec<String>,
    /// It lets nobody in without signing in, which Tomo cannot do.
    signs_in: bool,
    #[serde(skip)]
    spec: McpServerSpec,
}

/// What a folder brings along.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Plugin {
    name: String,
    version: String,
    description: String,
    skills: Vec<Skill>,
    servers: Vec<Server>,
    /// Parts that do nothing in Tomo.
    ignored: Vec<String>,
    /// Page of Tomo that belongs to it.
    view: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Entry {
    enabled: bool,
    /// Bots that have it. Empty means all.
    #[serde(default)]
    bots: Vec<String>,
    /// Folder or address it came from.
    #[serde(default)]
    from: String,
    #[serde(default)]
    installed_at_ms: u64,
    /// Servers that wanted the user to sign in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sign_in: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct Installed {
    #[serde(flatten)]
    plugin: Plugin,
    builtin: bool,
    #[serde(flatten)]
    entry: Entry,
}

fn text(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file() && m.len() <= MAX_TEXT)?;
    let _ = meta;
    std::fs::read_to_string(path).ok()
}

fn json(path: &Path) -> Option<Value> {
    serde_json::from_str(text(path)?.trim_start_matches('\u{feff}')).ok()
}

fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && !name.starts_with('-')
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A path that the plugin names, if it stays inside of its folder.
fn inside(root: &Path, raw: &str) -> Option<PathBuf> {
    let rel = Path::new(raw.trim());
    let plain = rel.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    let path = ade_proto::os::canonicalize(root.join(rel)).ok()?;
    let root = ade_proto::os::canonicalize(root).ok()?;
    (plain && path.starts_with(root)).then_some(path)
}

fn one_line(text: &str, max: usize) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

fn skill_at(file: &Path, fallback: &str) -> Option<Skill> {
    let (name, description, _) = parse_skill_frontmatter(&text(file)?);
    let name = one_line(name.as_deref().unwrap_or(fallback), 64);
    Some(Skill { name, description: one_line(&description, 300), path: file.to_path_buf() })
}

fn stem(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

fn children(dir: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    all.sort();
    all
}

fn skills_of(root: &Path, manifest: &Value) -> Vec<Skill> {
    let listed = |key: &str| -> Vec<String> {
        match &manifest[key] {
            Value::String(one) => vec![one.clone()],
            Value::Array(all) => all.iter().filter_map(|p| p.as_str().map(str::to_string)).collect(),
            _ => Vec::new(),
        }
    };
    let mut out: Vec<Skill> = Vec::new();
    let mut add = |skill: Option<Skill>| {
        let Some(skill) = skill else { return };
        if out.len() < MAX_SKILLS && !out.iter().any(|s| s.name == skill.name || s.path == skill.path) {
            out.push(skill);
        }
    };
    let mut places = vec!["skills".to_string()];
    places.extend(listed("skills"));
    for dir in places.iter().filter_map(|p| inside(root, p)) {
        if dir.join("SKILL.md").is_file() {
            add(skill_at(&dir.join("SKILL.md"), &stem(&dir)));
            continue;
        }
        for one in children(&dir) {
            add(skill_at(&one.join("SKILL.md"), &stem(&one)));
        }
    }
    let mut places = vec!["commands".to_string()];
    places.extend(listed("commands"));
    for place in places.iter().filter_map(|p| inside(root, p)) {
        let files = if place.is_file() { vec![place] } else { children(&place) };
        for file in files.iter().filter(|f| f.extension().is_some_and(|e| e == "md")) {
            add(skill_at(file, &stem(file)));
        }
    }
    out
}

/// Fills in the folder of the plugin and variables of the environment.
fn fill(raw: &str, root: &str, needs: &mut Vec<String>) -> String {
    let mut out = String::new();
    let mut rest = raw;
    while let Some(at) = rest.find("${") {
        let Some(end) = rest[at..].find('}').map(|e| at + e) else { break };
        out.push_str(&rest[..at]);
        let (name, default) = match rest[at + 2..end].split_once(":-") {
            Some((name, default)) => (name, Some(default)),
            None => (&rest[at + 2..end], None),
        };
        match (name, std::env::var(name).ok().or(default.map(str::to_string))) {
            ("CLAUDE_PLUGIN_ROOT" | "PLUGIN_ROOT", _) => out.push_str(root),
            (_, Some(value)) => out.push_str(&value),
            (name, None) => {
                if !needs.contains(&name.to_string()) {
                    needs.push(name.to_string());
                }
            }
        }
        rest = &rest[end + 1..];
    }
    out + rest
}

fn servers_of(root: &Path, name: &str, manifest: &Value, ignored: &mut Vec<String>) -> Vec<Server> {
    let mut found = serde_json::Map::new();
    let mut take = |value: Value| {
        let all = if value["mcpServers"].is_object() { value["mcpServers"].clone() } else { value };
        if let Value::Object(all) = all {
            found.extend(all);
        }
    };
    take(json(&root.join(".mcp.json")).unwrap_or_default());
    match &manifest["mcpServers"] {
        Value::String(path) => take(inside(root, path).and_then(|p| json(&p)).unwrap_or_default()),
        value => take(value.clone()),
    }
    let folder = root.to_string_lossy();
    let mut out = Vec::new();
    for (server, def) in found {
        let mut needs = Vec::new();
        let mut get = |v: &Value| fill(v.as_str().unwrap_or_default(), &folder, &mut needs);
        let (command, url) = (get(&def["command"]), get(&def["url"]));
        let args: Vec<String> = def["args"].as_array().into_iter().flatten().map(&mut get).collect();
        let http = command.is_empty();
        let named = def[if http { "headers" } else { "env" }].as_object().into_iter().flatten();
        let env = named.map(|(k, v)| (if http { format!("HEADER_{k}") } else { k.clone() }, get(v))).collect();
        let id: String = format!("{name}-{server}").chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).take(48).collect();
        let runs = if http { url.clone() } else { [&[command.clone()][..], &args].concat().join(" ") };
        let spec = McpServerSpec {
            id,
            name: server.clone(),
            transport: if http { McpTransport::Http } else { McpTransport::Stdio },
            command,
            args,
            url,
            env,
        };
        if def["type"] == "sse" || validate_mcp_server_spec(&spec).is_err() {
            ignored.push(format!("MCP: {server}"));
            continue;
        }
        out.push(Server { name: server, runs, needs, signs_in: false, spec });
    }
    out
}

/// Name for a plugin that does not say its own: the last part of its folder or address.
fn name_from(source: &str, path: &str) -> String {
    let all = format!("{source}/{path}");
    let last = all.split(['/', '\\', ':']).rfind(|p| !p.is_empty() && *p != ".").unwrap_or_default();
    let last = last.trim_end_matches(".git").to_lowercase();
    last.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>().trim_matches('-').to_string()
}

/// Reads what a folder brings along.
fn read(root: &Path, fallback: &str) -> Result<Plugin, String> {
    let manifest = [".claude-plugin/plugin.json", ".codex-plugin/plugin.json"].iter().find_map(|p| json(&root.join(p)));
    let bare = manifest.is_none();
    let manifest = manifest.unwrap_or_default();
    let name = manifest["name"].as_str().unwrap_or(fallback).trim().to_string();
    if !valid_name(&name) {
        return Err(format!("'{name}' is not a name for a plugin"));
    }
    let mut ignored: Vec<String> = FOREIGN.iter().filter(|p| root.join(p).exists()).map(|p| p.trim_start_matches('.').to_string()).collect();
    let servers = servers_of(root, &name, &manifest, &mut ignored);
    let skills = skills_of(root, &manifest);
    let view = json(&root.join("tomo.json")).and_then(|v| v["view"].as_str().map(str::to_string));
    if skills.is_empty() && servers.is_empty() {
        return Err(match bare {
            true => "this is not a plugin: it has no `.claude-plugin/plugin.json` and no skills".to_string(),
            false => "nothing in this plugin works in Tomo: it has no skills, commands or MCP servers".to_string(),
        });
    }
    let line = |key: &str, max| one_line(manifest[key].as_str().unwrap_or_default(), max);
    Ok(Plugin { name, version: line("version", 40), description: line("description", 400), skills, servers, ignored, view })
}

struct Shelf {
    home: PathBuf,
}

impl Shelf {
    fn new(settings_path: &Path) -> Self {
        let config = settings_path.parent().unwrap_or(Path::new("."));
        Self { home: config.parent().unwrap_or(config).to_path_buf() }
    }

    fn own(&self) -> PathBuf {
        self.home.join("plugins")
    }

    fn builtin(&self) -> PathBuf {
        self.home.join("builtin-plugins")
    }

    fn drafts(&self) -> PathBuf {
        self.home.join("plugins").join(".drafts")
    }

    fn entries(&self) -> BTreeMap<String, Entry> {
        let raw = std::fs::read(self.own().join("installed.json")).unwrap_or_default();
        serde_json::from_slice(&raw).unwrap_or_default()
    }

    fn save(&self, entries: &BTreeMap<String, Entry>) -> Result<(), String> {
        let raw = serde_json::to_vec_pretty(entries).map_err(|e| e.to_string())?;
        write_regular_atomic(&self.own(), "installed.json", &raw)
    }

    fn dir(&self, name: &str) -> (PathBuf, bool) {
        let builtin = BUILTIN.iter().any(|(n, _)| *n == name);
        (if builtin { self.builtin() } else { self.own() }.join(name), builtin)
    }

    /// All plugins, those of Tomo first.
    fn all(&self) -> Vec<Installed> {
        let entries = self.entries();
        let builtin = BUILTIN.iter().map(|(n, _)| (*n).to_string());
        let own = entries.keys().filter(|n| !self.dir(n).1).cloned();
        let read = builtin.chain(own).filter_map(|name| {
            let (dir, builtin) = self.dir(&name);
            let entry = entries.get(&name).cloned().unwrap_or(Entry { enabled: builtin, ..Entry::default() });
            match read(&dir, &name) {
                Ok(mut plugin) => {
                    plugin.servers.iter_mut().for_each(|s| s.signs_in = entry.sign_in.contains(&s.name));
                    Some(Installed { plugin, builtin, entry })
                }
                Err(e) => {
                    tracing::warn!(name, error = %e, "cannot read a plugin");
                    None
                }
            }
        });
        read.collect()
    }

    fn of_bot(&self, bot: Option<&str>) -> Vec<Installed> {
        let may = |i: &Installed| i.entry.bots.is_empty() || bot.is_some_and(|b| i.entry.bots.iter().any(|x| x == b));
        self.all().into_iter().filter(|i| i.entry.enabled && may(i)).collect()
    }
}

/// Writes the plugins that come with Tomo into its folder.
pub(crate) fn unpack_builtin(settings_path: &Path) {
    let shelf = Shelf::new(settings_path);
    for (name, files) in BUILTIN {
        for (file, body) in *files {
            let path = shelf.builtin().join(name).join(file);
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

/// Whether a plugin is switched on for anyone.
pub(super) fn is_on(settings_path: &Path, name: &str) -> bool {
    Shelf::new(settings_path).entries().get(name).map_or(BUILTIN.iter().any(|(n, _)| *n == name), |e| e.enabled)
}

/// Whether a Bot has a plugin that is switched on.
pub(super) fn has(settings_path: &Path, bot: Option<&str>, name: &str) -> bool {
    Shelf::new(settings_path).of_bot(bot).iter().any(|i| i.plugin.name == name)
}

/// MCP servers that the plugins of a Bot bring along.
pub(super) fn servers(settings_path: &Path, bot: Option<&str>) -> Vec<McpServerSpec> {
    let all = Shelf::new(settings_path).of_bot(bot);
    all.into_iter().flat_map(|i| i.plugin.servers).filter(|s| s.needs.is_empty() && !s.signs_in).map(|s| s.spec).collect()
}

/// Folders of the plugins, which later prompts are made from.
pub(crate) fn folders(settings_path: &Path) -> Vec<PathBuf> {
    let shelf = Shelf::new(settings_path);
    vec![shelf.own(), shelf.builtin()]
}

/// Tells a Bot which skills its plugins have. The skill itself is read when it is needed.
pub(super) fn prompt(settings_path: &Path, bot: Option<&str>) -> String {
    let mut out = String::new();
    let mut left_out = 0;
    for Installed { plugin, .. } in Shelf::new(settings_path).of_bot(bot) {
        for skill in &plugin.skills {
            let line = format!("- {} ({}): {} (`{}`)\n", skill.name, plugin.name, one_line(&skill.description, 220), skill.path.display());
            if out.len() + line.len() > PROMPT_ROOM {
                left_out += 1;
                continue;
            }
            out.push_str(&line);
        }
    }
    if out.is_empty() {
        return out;
    }
    if left_out > 0 {
        out.push_str(&format!("{left_out} more did not fit here; they lie next to the ones above.\n"));
    }
    format!("<plugin_skills>\nSkills of the plugins that the user installed. When one fits the work, read its file first and follow it. `${{CLAUDE_PLUGIN_ROOT}}` in it is the folder of the plugin.\n{out}</plugin_skills>\n\n")
}

// ---------------------------------------------------------------------------------------------
// Installing
// ---------------------------------------------------------------------------------------------

/// Copies a folder. Links that lead out of it are left out.
fn copy(from: &Path, to: &Path) -> Result<(), String> {
    let root = ade_proto::os::canonicalize(from).map_err(|e| e.to_string())?;
    let (mut files, mut bytes) = (0usize, 0u64);
    let mut open = vec![(root.clone(), to.to_path_buf(), 0)];
    while let Some((dir, target, depth)) = open.pop() {
        std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
        for path in children(&dir) {
            let name = path.file_name().unwrap_or_default();
            let Ok(real) = ade_proto::os::canonicalize(&path) else { continue };
            if name == ".git" || !real.starts_with(&root) {
                continue;
            }
            if real.is_dir() {
                if depth < 24 {
                    open.push((real, target.join(name), depth + 1));
                }
                continue;
            }
            files += 1;
            bytes += std::fs::metadata(&real).map_or(0, |m| m.len());
            if files > MAX_FILES || bytes > MAX_BYTES {
                return Err("the plugin is too large".to_string());
            }
            std::fs::copy(&real, target.join(name)).map_err(|e| format!("cannot copy '{}': {e}", path.display()))?;
        }
    }
    Ok(())
}

/// `owner/repo` means GitHub. Everything else has to be an address that Git may talk to.
fn address(source: &str) -> Option<String> {
    let short = source.split('/').count() == 2
        && source.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
        && !source.starts_with(['.', '/', '-']);
    let url = if short { format!("https://github.com/{source}.git") } else { source.to_string() };
    code::may_fetch(&url).then_some(url)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute())
}

/// Folder of a source on this computer. An address is fetched first, or taken as it was looked at.
async fn fetch(pool: &RepoPool, shelf: &Shelf, source: &str, again: bool) -> Result<PathBuf, String> {
    let folder = match source.strip_prefix("~/") {
        Some(rest) => home().ok_or("there is no home folder")?.join(rest),
        None => PathBuf::from(source),
    };
    if folder.is_absolute() {
        return if folder.is_dir() { Ok(folder) } else { Err("this folder does not exist".to_string()) };
    }
    let url = address(source).ok_or("this is neither a folder nor the address of a Git repository")?;
    let draft = shelf.drafts().join(hex::encode(&Sha256::digest(url.as_bytes())[..8]));
    if draft.is_dir() && !again {
        return Ok(draft);
    }
    let _ = std::fs::remove_dir_all(&draft);
    std::fs::create_dir_all(shelf.drafts()).map_err(|e| e.to_string())?;
    let settings = pool.settings.read().await.clone();
    let target = draft.to_string_lossy();
    code::net(&settings, &shelf.drafts(), &["clone", "-q", "--depth", "1", "--", &url, &target]).await?;
    Ok(draft)
}

/// A plugin that a source offers.
#[derive(Debug, Serialize)]
pub(crate) struct Offer {
    name: String,
    description: String,
    source: String,
    path: String,
}

fn offers(source: &str, dir: &Path) -> Vec<Offer> {
    let Some(list) = json(&dir.join(".claude-plugin/marketplace.json")) else { return Vec::new() };
    let base = list["metadata"]["pluginRoot"].as_str().unwrap_or_default().to_string();
    let all = list["plugins"].as_array().into_iter().flatten().filter_map(|p| {
        let (source, path) = match &p["source"] {
            Value::String(path) if path.starts_with("./") => (source.to_string(), path.clone()),
            Value::String(path) if !base.is_empty() => (source.to_string(), format!("{base}/{path}")),
            Value::String(path) => (source.to_string(), path.clone()),
            other => {
                let from = other["repo"].as_str().or(other["url"].as_str())?;
                (from.to_string(), other["path"].as_str().unwrap_or_default().to_string())
            }
        };
        let line = |key: &str, max| one_line(p[key].as_str().unwrap_or_default(), max);
        Some(Offer { name: line("name", 64), description: line("description", 300), source, path })
    });
    all.take(300).collect()
}

#[derive(Debug, Deserialize)]
pub(crate) struct Wanted {
    /// Folder, Git address or `owner/repo`.
    source: String,
    /// Folder in it.
    #[serde(default)]
    path: String,
}

#[derive(Serialize)]
pub(crate) struct Look {
    plugin: Option<Plugin>,
    /// Set when the source has several plugins.
    offers: Vec<Offer>,
    /// It replaces one that is installed.
    replaces: bool,
}

fn bad(e: String) -> HttpError {
    (StatusCode::BAD_REQUEST, e)
}

fn at(dir: &Path, path: &str) -> Result<PathBuf, HttpError> {
    match path.trim().trim_start_matches("./") {
        "" => Ok(dir.to_path_buf()),
        path => inside(dir, path).ok_or_else(|| bad("this folder is not in the source".to_string())),
    }
}

/// Asks the servers on the web whether they want the user to sign in.
async fn ask_servers(pool: &RepoPool, plugin: &mut Plugin) {
    let settings = pool.settings.read().await.clone();
    let proxy = settings.proxy_env_overrides();
    let asked = plugin.servers.iter().map(|s| ade_harness::asks_to_sign_in(&s.spec, ASK_FOR, settings.auto_system_proxy, &proxy));
    let answers = futures_util::future::join_all(asked).await;
    plugin.servers.iter_mut().zip(answers).for_each(|(s, a)| s.signs_in = a);
}

/// Shows what a source would bring along. Nothing is installed or started.
pub(crate) async fn look(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<Wanted>,
) -> Result<Json<Look>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let shelf = Shelf::new(&pool.settings_path);
    let source = req.source.trim();
    let dir = fetch(&pool, &shelf, source, req.path.is_empty()).await.map_err(bad)?;
    if req.path.is_empty() {
        let offers = offers(source, &dir);
        if offers.len() > 1 {
            return Ok(Json(Look { plugin: None, offers, replaces: false }));
        }
        if let [only] = &offers[..] {
            if only.source == source {
                let mut plugin = read(&at(&dir, &only.path)?, &only.name).map_err(bad)?;
                ask_servers(&pool, &mut plugin).await;
                let replaces = shelf.entries().contains_key(&plugin.name);
                return Ok(Json(Look { plugin: Some(plugin), offers, replaces }));
            }
        }
    }
    let mut plugin = read(&at(&dir, &req.path)?, &name_from(source, &req.path)).map_err(bad)?;
    ask_servers(&pool, &mut plugin).await;
    let replaces = shelf.entries().contains_key(&plugin.name);
    Ok(Json(Look { plugin: Some(plugin), offers: Vec::new(), replaces }))
}

/// Installs a plugin that the user looked at.
pub(crate) async fn install(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<Wanted>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let shelf = Shelf::new(&pool.settings_path);
    let source = req.source.trim();
    let dir = at(&fetch(&pool, &shelf, source, false).await.map_err(bad)?, &req.path)?;
    let mut plugin = read(&dir, &name_from(source, &req.path)).map_err(bad)?;
    ask_servers(&pool, &mut plugin).await;
    let sign_in = plugin.servers.iter().filter(|s| s.signs_in).map(|s| s.name.clone()).collect();
    let (target, builtin) = shelf.dir(&plugin.name);
    if builtin {
        return Err(bad(format!("Tomo has a plugin called '{}' already", plugin.name)));
    }
    let _write_guard = pool.settings_write_lock.lock().await;
    let new = shelf.own().join(format!(".new-{}", plugin.name));
    let _ = std::fs::remove_dir_all(&new);
    let copied = copy(&dir, &new).and_then(|()| read(&new, &plugin.name).map(|_| ()));
    if let Err(e) = copied {
        let _ = std::fs::remove_dir_all(&new);
        return Err(bad(e));
    }
    let _ = std::fs::remove_dir_all(&target);
    std::fs::rename(&new, &target).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let mut entries = shelf.entries();
    let before = entries.remove(&plugin.name);
    let from = if req.path.is_empty() { source.to_string() } else { format!("{source}#{}", req.path) };
    let bots = before.map(|e| e.bots).unwrap_or_default();
    entries.insert(plugin.name.clone(), Entry { enabled: true, bots, from, installed_at_ms: now_ms(), sign_in });
    shelf.save(&entries).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(serde_json::json!({ "name": plugin.name })))
}

/// Plugins that the user has in Claude Code and that would work here too.
fn elsewhere(have: &[Installed]) -> Vec<Offer> {
    let Some(list) = home().and_then(|h| json(&h.join(".claude/plugins/installed_plugins.json"))) else { return Vec::new() };
    let mut out: Vec<Offer> = Vec::new();
    for found in list["plugins"].as_object().into_iter().flatten().filter_map(|(_, v)| v.get(0).or(Some(v))) {
        let Some(path) = found["installPath"].as_str() else { continue };
        let Ok(plugin) = read(Path::new(path), "") else { continue };
        let known = have.iter().any(|i| i.plugin.name == plugin.name) || out.iter().any(|o| o.name == plugin.name);
        if !known {
            out.push(Offer { name: plugin.name, description: plugin.description, source: path.to_string(), path: String::new() });
        }
    }
    out
}

pub(crate) async fn list(State(pool): State<RepoPool>, headers: HeaderMap) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let shelf = Shelf::new(&pool.settings_path);
    let found = tokio::task::spawn_blocking(move || {
        let plugins = shelf.all();
        let elsewhere = elsewhere(&plugins);
        serde_json::json!({ "plugins": plugins, "in_claude_code": elsewhere })
    });
    found.await.map(Json).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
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
    let shelf = Shelf::new(&pool.settings_path);
    let _write_guard = pool.settings_write_lock.lock().await;
    let known = shelf.all().into_iter().find(|i| i.plugin.name == name);
    let mut entry = known.ok_or((StatusCode::NOT_FOUND, "this plugin is not installed".to_string()))?.entry;
    entry.enabled = req.enabled.unwrap_or(entry.enabled);
    entry.bots = req.bots.unwrap_or(entry.bots);
    let mut entries = shelf.entries();
    entries.insert(name, entry);
    std::fs::create_dir_all(shelf.own()).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    shelf.save(&entries).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    pool.main_chats.changed();
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub(crate) async fn remove(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    UrlPath(name): UrlPath<String>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let shelf = Shelf::new(&pool.settings_path);
    let _write_guard = pool.settings_write_lock.lock().await;
    let mut entries = shelf.entries();
    let (dir, builtin) = shelf.dir(&name);
    if builtin || !valid_name(&name) || entries.remove(&name).is_none() {
        return Err((StatusCode::NOT_FOUND, "this plugin cannot be removed".to_string()));
    }
    shelf.save(&entries).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    std::fs::remove_dir_all(&dir).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}
