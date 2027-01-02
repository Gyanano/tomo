//! Skills, with the MCP servers that come along with them. The originals lie in the library, where no
//! Bot can write. Switching one on puts it on record and makes a link in the folder of the Bot, or
//! in the global one. Only the record counts: a Bot can make and replace links in its own folder.
//!
//! A source is a folder with a `SKILL.md`, or one in the format of Claude Code with several skills,
//! commands and MCP servers. It stays in one piece, because its skills refer to each other. Hooks
//! and other parts that belong to one engine are named, but do nothing here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use ade_harness::{validate_mcp_server_spec, McpServerSpec, McpTransport};
use ade_proto::os;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{code, now_ms, plugins};
use crate::builtin_skills::{builtin_skills_dir, is_reserved_skill_name, BUILTIN_SKILL_SOURCE};
use crate::memory::{
    discover_local_skills_in_roots, parse_skill_frontmatter, runtime_dirs, sanitize_runtime_writable_dir, shared_skill_roots,
    validate_skill_name, write_regular_atomic, BotWorkspaceStore,
};
use crate::multi_repo::RepoPool;
use crate::settings::{save_settings_atomic_detailed, UserSettings};

type HttpError = (StatusCode, String);

const MAX_FILES: usize = 5_000;
const MAX_BYTES: u64 = 200 * 1024 * 1024;
const MAX_SKILLS: usize = 200;
const MAX_TEXT: u64 = 256 * 1024;
/// Room for the skills in a prompt, in bytes.
const PROMPT_ROOM: usize = 10 * 1024;
/// A server on the web that takes longer to answer is taken as it is.
const ASK_FOR: Duration = Duration::from_secs(5);
/// What a source may have that only its own engine understands.
const FOREIGN: &[&str] = &["hooks", "agents", "output-styles", ".lsp.json"];
const RECORD: &str = "skills-lock.json";
const DATA: &str = "CLAUDE_PLUGIN_DATA";

// ---------------------------------------------------------------------------------------------
// What a folder brings along
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Skill {
    pub(super) name: String,
    pub(super) description: String,
    #[serde(skip)]
    pub(super) path: PathBuf,
    /// Folders in the home of the user that it asks to write to.
    #[serde(skip)]
    writable: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Server {
    name: String,
    /// The command or address, for the user to judge.
    runs: String,
    /// Environment variables that it wants and that are not set.
    needs: Vec<String>,
    /// It lets nobody in without signing in, which a connector does.
    signs_in: bool,
    /// The user saw it as it is now and agreed.
    approved: bool,
    #[serde(skip)]
    digest: String,
    #[serde(skip)]
    spec: McpServerSpec,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Content {
    name: String,
    version: String,
    description: String,
    pub(super) skills: Vec<Skill>,
    servers: Vec<Server>,
    /// Parts that do nothing in Tomo.
    ignored: Vec<String>,
    /// Folder in which the user has to install packages first.
    lacks_packages: Option<String>,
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
    validate_skill_name(name).is_ok() && !name.starts_with(['.', '-'])
}

/// A path that a source names, if it stays inside of its folder.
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
    let (name, description, dirs) = parse_skill_frontmatter(&text(file)?);
    let name = one_line(name.as_deref().unwrap_or(fallback), 64);
    let writable = home_of_user().map(|h| runtime_dirs(&name, dirs, &h)).unwrap_or_default();
    (!is_reserved_skill_name(&name)).then(|| Skill { name, description: one_line(&description, 300), path: file.to_path_buf(), writable })
}

fn stem(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

fn children(dir: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    all.sort();
    all
}

fn skills_of(root: &Path, fallback: &str, manifest: &Value) -> Vec<Skill> {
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
    add(skill_at(&root.join("SKILL.md"), fallback));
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

/// Fills in the folders of the source and variables of the environment.
fn fill(raw: &str, root: &str, data: &str, needs: &mut Vec<String>) -> String {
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
            ("CLAUDE_PLUGIN_ROOT" | "PLUGIN_ROOT" | "CLAUDE_SKILL_DIR", _) => out.push_str(root),
            (DATA, _) => out.push_str(data),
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

fn servers_of(root: &Path, data: &str, name: &str, manifest: &Value, ignored: &mut Vec<String>) -> Vec<Server> {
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
        let mut get = |v: &Value| fill(v.as_str().unwrap_or_default(), &folder, data, &mut needs);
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
        let digest = hex::encode(&Sha256::digest(format!("{server}\n{def}").as_bytes())[..16]);
        out.push(Server { name: server, runs, needs, signs_in: false, approved: true, digest, spec });
    }
    out
}

/// Name for a source that does not say its own: the last part of its folder or address.
fn name_from(source: &str, path: &str) -> String {
    let all = format!("{source}/{path}");
    let last = all.split(['/', '\\', ':']).rfind(|p| !p.is_empty() && *p != ".").unwrap_or_default();
    fit(last.trim_end_matches(".git"))
}

/// The same name in the letters that the name of a folder may have.
fn fit(name: &str) -> String {
    let name = name.trim().to_lowercase();
    name.chars().take(64).map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>().trim_matches('-').to_string()
}

/// A folder whose packages are named, but not there.
fn lacks_packages(dir: &Path) -> bool {
    let named = json(&dir.join("package.json")).is_some_and(|p| p["dependencies"].as_object().is_some_and(|d| !d.is_empty()));
    named && !dir.join("node_modules").exists()
}

/// Reads what a folder brings along. `data` stands for the folder in which a Bot keeps its data.
pub(super) fn read(root: &Path, fallback: &str, data: &str) -> Result<Content, String> {
    let manifest = [".claude-plugin/plugin.json", ".codex-plugin/plugin.json"].iter().find_map(|p| json(&root.join(p)));
    let bare = manifest.is_none();
    let manifest = manifest.unwrap_or_default();
    let skills = skills_of(root, fallback, &manifest);
    let alone = skills.first().filter(|s| bare && s.path == root.join("SKILL.md"));
    let said = manifest["name"].as_str().or(alone.map(|s| s.name.as_str())).unwrap_or(fallback);
    let name = if valid_name(said) { said.to_string() } else { fit(said) };
    if !valid_name(&name) {
        return Err(format!("'{said}' cannot be the name of a skill"));
    }
    let mut ignored: Vec<String> = FOREIGN.iter().filter(|p| root.join(p).exists()).map(|p| p.trim_start_matches('.').to_string()).collect();
    let servers = servers_of(root, data, &name, &manifest, &mut ignored);
    if skills.is_empty() && servers.is_empty() {
        return Err(match bare {
            true => "there is no skill here: neither a `SKILL.md` nor a folder `skills` with some".to_string(),
            false => "nothing in here works in Tomo: it has no skills, commands or MCP servers".to_string(),
        });
    }
    let folder = root.to_string_lossy();
    let runs_here = servers.iter().any(|s| s.spec.transport == McpTransport::Stdio && s.runs.contains(&*folder));
    let own = skills.iter().filter_map(|s| s.path.parent()).filter(|dir| dir.join("SKILL.md").is_file());
    let mut places = own.flat_map(|dir| [dir.to_path_buf(), dir.join("scripts")]).chain(runs_here.then(|| root.to_path_buf()));
    let lacks_packages = places.find(|dir| lacks_packages(dir)).map(|dir| dir.to_string_lossy().into_owned());
    let line = |key: &str, max| one_line(manifest[key].as_str().unwrap_or_default(), max);
    let description = alone.map_or_else(|| line("description", 400), |s| s.description.clone());
    Ok(Content { name, version: line("version", 40), description, skills, servers, ignored, lacks_packages })
}

// ---------------------------------------------------------------------------------------------
// The library, the record and the links
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Entry {
    /// Folder or address it came from.
    source: String,
    /// Folder in the source.
    #[serde(skip_serializing_if = "String::is_empty")]
    skill_path: String,
    /// `github`, `git` or `local`.
    source_type: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    commit: String,
    computed_hash: String,
    installed_at_ms: u64,
    /// It belongs to another tool and stays there. `source` is its folder.
    linked: bool,
    /// All Bots have it, those of later too.
    global: bool,
    bots: Vec<String>,
    /// Bots that have a copy of their own, which they may change.
    copies: Vec<String>,
    /// Digests of the MCP servers that the user agreed to. No other is started.
    servers: Vec<String>,
    /// Servers that want the user to sign in.
    sign_in: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Record {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    skills: BTreeMap<String, Entry>,
}

struct Shelf {
    home: PathBuf,
    config: PathBuf,
    /// Home of the user, where other tools keep their skills.
    user: Option<PathBuf>,
    store: Option<BotWorkspaceStore>,
}

/// A source in the library, or a skill of another tool.
#[derive(Serialize)]
pub(crate) struct Unit {
    id: String,
    /// `library`, or the tool that it belongs to.
    origin: String,
    #[serde(flatten)]
    content: Content,
    source: String,
    path: String,
    global: bool,
    bots: Vec<String>,
    copies: Vec<String>,
    /// Bots for which it kept something.
    with_data: Vec<String>,
    #[serde(skip)]
    dir: PathBuf,
}

impl Shelf {
    fn new(settings_path: &Path) -> Self {
        let config = settings_path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let store = BotWorkspaceStore::from_settings_path(settings_path).ok();
        let home = store.as_ref().and_then(|s| s.bots_root().parent()).unwrap_or(&config).to_path_buf();
        Self { home, config, user: home_of_user(), store }
    }

    fn library(&self) -> PathBuf {
        self.home.join("skills")
    }

    fn global(&self) -> PathBuf {
        self.home.join("global/skills")
    }

    fn drafts(&self) -> PathBuf {
        self.library().join(".drafts")
    }

    fn record(&self) -> Result<Record, String> {
        match std::fs::read(self.config.join(RECORD)) {
            Ok(raw) => serde_json::from_slice(&raw).map_err(|e| format!("cannot read {RECORD}: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Record::default()),
            Err(e) => Err(format!("cannot read {RECORD}: {e}")),
        }
    }

    /// What is on record, or nothing if that cannot be read. Then no Bot gets a skill.
    fn known(&self) -> Record {
        self.record().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "no skills are available");
            Record::default()
        })
    }

    fn save(&self, record: &Record) -> Result<(), String> {
        let record = Record { version: 1, skills: record.skills.clone() };
        let raw = serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&self.config).map_err(|e| e.to_string())?;
        write_regular_atomic(&self.config, RECORD, &raw)
    }

    /// Folder in the home of a Bot. None if the Bot put a link in its place, which may lead anywhere.
    fn of_bot(&self, bot: &str, folder: &str) -> Option<PathBuf> {
        let mut at = self.store.as_ref()?.bot_dir(bot);
        for part in folder.split('/') {
            std::fs::create_dir_all(&at).ok()?;
            at.push(part);
            if os::is_link(&at) {
                return None;
            }
        }
        std::fs::create_dir_all(&at).ok()?;
        Some(at)
    }

    fn data(&self, bot: &str, id: &str) -> Option<PathBuf> {
        Some(self.store.as_ref()?.bot_dir(bot).join("data").join(id))
    }

    /// Skills that other tools keep in the home of the user.
    fn elsewhere(&self) -> Vec<(String, String, PathBuf)> {
        let Some(user) = &self.user else { return Vec::new() };
        let found = discover_local_skills_in_roots(&shared_skill_roots(user), user);
        let dir = |path: &str| Path::new(path).parent().map(Path::to_path_buf);
        found.into_iter().filter(|s| valid_name(&s.name)).filter_map(|s| Some((s.name, s.source, dir(&s.path)?))).collect()
    }

    fn unit(&self, id: String, origin: String, dir: PathBuf, entry: &Entry) -> Option<Unit> {
        let mut content = match read(&dir, &id, &format!("${{{DATA}}}")) {
            Ok(content) => content,
            Err(e) => {
                tracing::warn!(id, error = %e, "cannot read a skill");
                return None;
            }
        };
        mark(&mut content, entry);
        let source = if entry.skill_path.is_empty() { entry.source.clone() } else { format!("{}#{}", entry.source, entry.skill_path) };
        let Entry { global, bots, copies, .. } = entry.clone();
        Some(Unit { id, origin, content, source, path: dir.to_string_lossy().into_owned(), global, bots, copies, with_data: Vec::new(), dir })
    }

    /// Everything that can be switched on: the library first, then what other tools have.
    fn units(&self) -> Vec<Unit> {
        let record = self.known();
        let none = Entry::default();
        let mut out: Vec<Unit> = Vec::new();
        for dir in children(&self.library()).into_iter().filter(|d| d.is_dir()) {
            let id = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let entry = record.skills.get(&id).filter(|e| !e.linked).unwrap_or(&none);
            if valid_name(&id) {
                out.extend(self.unit(id, "library".to_string(), dir, entry));
            }
        }
        for (id, tool, dir) in self.elsewhere() {
            if !out.iter().any(|u| u.id == id) {
                let entry = record.skills.get(&id).filter(|e| e.linked && Path::new(&e.source) == dir).unwrap_or(&none);
                out.extend(self.unit(id, tool, dir, entry));
            }
        }
        out
    }

    /// Skills that a Bot wrote into its own folder. The user switches them on in its settings.
    fn own(&self, bot: &str) -> Vec<Skill> {
        let Some(dir) = self.of_bot(bot, "skills") else { return Vec::new() };
        let record = self.known();
        let copied = |dir: &Path| {
            let id = dir.file_name().unwrap_or_default().to_string_lossy();
            record.skills.get(&*id).is_some_and(|e| e.copies.iter().any(|b| b == bot))
        };
        let real = children(&dir).into_iter().filter(|d| !os::is_link(d) && !copied(d));
        let mut out: Vec<Skill> = Vec::new();
        for skill in real.filter_map(|d| skill_at(&d.join("SKILL.md"), &stem(&d))) {
            if validate_skill_name(&skill.name).is_ok() && !out.iter().any(|s| s.name == skill.name) {
                out.push(skill);
            }
        }
        out
    }

    fn original(&self, id: &str, entry: &Entry) -> PathBuf {
        if entry.linked { PathBuf::from(&entry.source) } else { self.library().join(id) }
    }

    /// Makes the links agree with the record. A link that cannot be made costs nothing but itself.
    fn relink(&self, record: &Record, bots: &[String]) {
        let on = |wanted: &dyn Fn(&Entry) -> bool| -> BTreeMap<String, PathBuf> {
            let chosen = record.skills.iter().filter(|(_, e)| wanted(e));
            chosen.map(|(id, e)| (id.clone(), self.original(id, e))).filter(|(_, dir)| dir.is_dir()).collect()
        };
        let all = on(&|e| e.global);
        if !all.is_empty() || self.global().is_dir() {
            let _ = std::fs::create_dir_all(self.global());
            self.project(&self.global(), &all);
        }
        for bot in bots {
            if let Some(dir) = self.of_bot(bot, "skills") {
                self.project(&dir, &on(&|e| e.bots.contains(bot) && !e.copies.contains(bot)));
            }
        }
    }

    fn project(&self, dir: &Path, wanted: &BTreeMap<String, PathBuf>) {
        let real = |p: &Path| os::canonicalize(p).ok();
        for link in children(dir).into_iter().filter(|p| os::is_link(p)) {
            let id = link.file_name().unwrap_or_default().to_string_lossy();
            if wanted.get(&*id).is_some_and(|w| real(w) == real(&link)) {
                continue;
            }
            if let Err(e) = os::unlink_dir(&link) {
                tracing::warn!(link = %link.display(), error = %e, "cannot remove the link to a skill");
            }
        }
        for (id, original) in wanted {
            let link = dir.join(id);
            if std::fs::symlink_metadata(&link).is_err() {
                if let Err(e) = os::link_dir(original, &link) {
                    tracing::warn!(link = %link.display(), error = %e, "cannot make the link to a skill");
                }
            }
        }
    }
}

/// Marks the servers that the user agreed to, and those that want a sign-in.
fn mark(content: &mut Content, entry: &Entry) {
    for server in &mut content.servers {
        server.approved = entry.servers.contains(&server.digest);
        server.signs_in = entry.sign_in.contains(&server.name);
    }
}

fn ids(settings: &UserSettings) -> Vec<String> {
    settings.bots.iter().map(|b| b.id.clone()).collect()
}

// ---------------------------------------------------------------------------------------------
// What a Bot has in a turn
// ---------------------------------------------------------------------------------------------

/// What the skills of a Bot add to a turn.
#[derive(Default)]
pub(crate) struct Kit {
    /// Tells the Bot which skills it has. It reads a skill itself when it needs it.
    pub(crate) prompt: String,
    pub(crate) servers: Vec<McpServerSpec>,
    /// Folders of the skills, for engines whose file tools stay in the workspace otherwise.
    pub(crate) readable: Vec<PathBuf>,
    /// Folders in the home of the user that the skills ask to write to.
    pub(crate) writable: Vec<PathBuf>,
}

pub(crate) fn kit(settings_path: &Path, settings: &UserSettings, bot: Option<&str>) -> Kit {
    let shelf = Shelf::new(settings_path);
    let mut out = Kit::default();
    let mut lines: Vec<(String, Skill)> = Vec::new();
    for (name, dir) in plugins::folders_of(settings_path, bot) {
        if let Ok(content) = read(&dir, &name, "") {
            lines.extend(content.skills.into_iter().map(|s| (name.clone(), s)));
            out.readable.push(dir);
        }
    }
    let record = shelf.known();
    for (id, entry) in &record.skills {
        if !entry.global && !bot.is_some_and(|b| entry.bots.iter().any(|x| x == b)) {
            continue;
        }
        let original = shelf.original(id, entry);
        let data = bot.and_then(|b| shelf.data(b, id));
        let Ok(mut content) = read(&original, id, &data.as_deref().unwrap_or(Path::new("")).to_string_lossy()) else { continue };
        mark(&mut content, entry);
        for server in content.servers.into_iter().filter(|s| s.approved && s.needs.is_empty() && !s.signs_in) {
            // Its data has a place, unless the Bot put a link there.
            let keeps = data.as_ref().is_some_and(|d| server.runs.contains(&*d.to_string_lossy()) || server.spec.env.values().any(|v| v.contains(&*d.to_string_lossy())));
            if !keeps || bot.and_then(|b| shelf.of_bot(b, &format!("data/{id}"))).is_some() {
                out.servers.push(server.spec);
            }
        }
        // Only the text of a copy counts. Its programs are never started from here.
        let copy = bot.filter(|b| entry.copies.iter().any(|x| x == b)).and_then(|b| shelf.of_bot(b, "skills")).map(|d| d.join(id));
        let copy = copy.filter(|d| d.is_dir() && !os::is_link(d));
        let skills = copy.as_ref().and_then(|d| read(d, id, "").ok()).map_or(content.skills, |c| c.skills);
        lines.extend(skills.into_iter().map(|s| (id.clone(), s)));
        out.readable.push(copy.unwrap_or(original));
    }
    let on = settings.bots.iter().find(|b| Some(b.id.as_str()) == bot).map(|b| b.skills.as_slice()).unwrap_or_default();
    if let Some(bot) = bot.filter(|_| !on.is_empty()) {
        for skill in shelf.own(bot).into_iter().filter(|s| on.contains(&s.name)) {
            out.readable.extend(skill.path.parent().map(Path::to_path_buf));
            lines.push((String::new(), skill));
        }
    }
    if let Some(home) = &shelf.user {
        let asked: BTreeSet<&String> = lines.iter().flat_map(|(_, s)| &s.writable).collect();
        out.writable = asked.into_iter().filter_map(|d| sanitize_runtime_writable_dir(d, home)).collect();
    }
    let data = bot.and_then(|b| Some(shelf.store.as_ref()?.bot_dir(b).join("data")));
    out.prompt = tell(&lines, data.as_deref());
    out
}

fn tell(skills: &[(String, Skill)], data: Option<&Path>) -> String {
    let mut out = String::new();
    let mut left_out = 0;
    for (source, skill) in skills {
        let from = if source.is_empty() { String::new() } else { format!(" ({source})") };
        let line = format!("- {}{from}: {} (`{}`)\n", skill.name, one_line(&skill.description, 220), skill.path.display());
        if out.len() + line.len() > PROMPT_ROOM {
            left_out += 1;
            continue;
        }
        out.push_str(&line);
    }
    if out.is_empty() {
        return out;
    }
    if left_out > 0 {
        out.push_str(&format!("{left_out} more did not fit here; they lie next to the ones above.\n"));
    }
    let data = data.map(|d| format!(" The folders of skills are read-only. What a skill has to keep goes to `${{{DATA}}}`, which is `{}` followed by the name in brackets. Create it when you need it.", d.join("").display()));
    format!(
        "<skills>\nSkills that you have. When one fits the work, read its file first and follow it. In it, `${{CLAUDE_SKILL_DIR}}` is the folder of that file, and `${{CLAUDE_PLUGIN_ROOT}}` is the folder that holds `skills` or `commands`, if there is one.{}\n{out}</skills>\n\n",
        data.unwrap_or_default()
    )
}

/// Names of the skills that a Bot has, for the other Bots.
pub(super) fn names(settings_path: &Path, bot: &crate::settings::BotProfile) -> Vec<String> {
    let record = Shelf::new(settings_path).known();
    let has = record.skills.into_iter().filter(|(_, e)| e.global || e.bots.contains(&bot.id));
    bot.skills.iter().cloned().chain(has.map(|(id, _)| id)).collect()
}

/// Folders that later prompts are made from.
pub(crate) fn folders(settings_path: &Path) -> Vec<PathBuf> {
    let shelf = Shelf::new(settings_path);
    vec![shelf.library(), shelf.global()]
}

// ---------------------------------------------------------------------------------------------
// At the start
// ---------------------------------------------------------------------------------------------

/// Takes over what earlier versions left, and repairs the links. Says whether the settings changed.
pub(crate) fn start(settings_path: &Path, settings: &mut UserSettings) -> bool {
    let shelf = Shelf::new(settings_path);
    if let Err(e) = shelf.move_old_plugins() {
        tracing::warn!(error = %e, "the plugins of an earlier version stay where they are");
    }
    let changed = adopt(settings_path, settings);
    shelf.relink(&shelf.known(), &ids(settings));
    changed
}

/// Puts skills on record that the settings of a Bot name and that are not its own.
pub(super) fn adopt(settings_path: &Path, settings: &mut UserSettings) -> bool {
    let shelf = Shelf::new(settings_path);
    let strange = |bot: &crate::settings::BotProfile| -> Vec<String> {
        if bot.skills.is_empty() {
            return Vec::new();
        }
        let own = shelf.own(&bot.id);
        bot.skills.iter().filter(|n| !own.iter().any(|s| s.name == **n)).cloned().collect()
    };
    let wanted: Vec<(usize, Vec<String>)> = settings.bots.iter().map(strange).enumerate().filter(|(_, names)| !names.is_empty()).collect();
    if wanted.is_empty() {
        return false;
    }
    let Ok(mut record) = shelf.record() else { return false };
    let units = shelf.units();
    let mut taken: Vec<(usize, String)> = Vec::new();
    for (bot, names) in wanted {
        for name in names {
            let Some(unit) = units.iter().find(|u| u.id == name || matches!(&u.content.skills[..], [only] if only.name == name)) else { continue };
            let entry = shelf.entry(&mut record, unit);
            entry.bots.push(settings.bots[bot].id.clone());
            entry.bots.dedup();
            taken.push((bot, name));
        }
    }
    if taken.is_empty() || shelf.save(&record).is_err() {
        return false;
    }
    for (bot, name) in taken {
        settings.bots[bot].skills.retain(|n| *n != name);
    }
    true
}

impl Shelf {
    /// The entry of a unit, made if there is none.
    fn entry<'a>(&self, record: &'a mut Record, unit: &Unit) -> &'a mut Entry {
        let linked = unit.origin != "library";
        let stale = record.skills.get(&unit.id).is_some_and(|e| e.linked != linked || (linked && Path::new(&e.source) != unit.dir));
        if stale {
            record.skills.remove(&unit.id);
        }
        record.skills.entry(unit.id.clone()).or_insert_with(|| Entry {
            source: if linked { unit.path.clone() } else { String::new() },
            source_type: "local".to_string(),
            installed_at_ms: now_ms(),
            linked,
            ..Entry::default()
        })
    }

    /// Plugins of version 0.1.1 were what are sources of skills now.
    fn move_old_plugins(&self) -> Result<(), String> {
        #[derive(Deserialize)]
        #[serde(default)]
        #[derive(Default)]
        struct Old {
            enabled: bool,
            bots: Vec<String>,
            from: String,
            installed_at_ms: u64,
            sign_in: Vec<String>,
        }
        let old = self.home.join("plugins");
        let Ok(raw) = std::fs::read(old.join("installed.json")) else { return Ok(()) };
        let plugins: BTreeMap<String, Old> = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
        let mut record = self.record()?;
        for (name, plugin) in plugins {
            if plugins::is_ours(&name) {
                plugins::take_over(&self.config, &name, plugin.enabled, plugin.bots)?;
                continue;
            }
            let dir = old.join(&name);
            let there = |id: &str| self.library().join(id).exists();
            let moved = |id: &str| there(id) && record.skills.get(id).is_some_and(|e| e.installed_at_ms == plugin.installed_at_ms);
            if !dir.is_dir() || !valid_name(&name) || moved(&name) || moved(&format!("{name}-2")) {
                continue;
            }
            let id = if there(&name) { format!("{name}-2") } else { name };
            let content = self.put(&dir, &id)?;
            let (source, skill_path) = plugin.from.split_once('#').unwrap_or((&plugin.from, ""));
            let everyone = plugin.bots.is_empty();
            record.skills.insert(id, Entry {
                source: source.to_string(),
                skill_path: skill_path.to_string(),
                source_type: kind(source).to_string(),
                installed_at_ms: plugin.installed_at_ms,
                global: plugin.enabled && everyone,
                bots: if plugin.enabled { plugin.bots } else { Vec::new() },
                servers: content.servers.iter().map(|s| s.digest.clone()).collect(),
                sign_in: plugin.sign_in,
                ..Entry::default()
            });
            self.save(&record)?;
        }
        let free = (1..).map(|n| self.home.join(format!("plugins-v0.1.1-backup{}", if n == 1 { String::new() } else { format!("-{n}") })));
        let to = free.into_iter().find(|p| !p.exists()).ok_or("no name is free")?;
        std::fs::rename(&old, to).map_err(|e| e.to_string())
    }

    /// Puts a folder into the library, in place of what was there.
    fn put(&self, from: &Path, id: &str) -> Result<Content, String> {
        let library = self.library();
        let (new, gone, target) = (library.join(format!(".new-{id}")), library.join(format!(".old-{id}")), library.join(id));
        for left in [&new, &gone] {
            let _ = std::fs::remove_dir_all(left);
        }
        let content = copy(from, &new).and_then(|()| read(&new, id, ""));
        if content.is_err() {
            let _ = std::fs::remove_dir_all(&new);
            return content;
        }
        let words = |e: std::io::Error| e.to_string();
        if target.exists() {
            std::fs::rename(&target, &gone).map_err(words)?;
        }
        std::fs::rename(&new, &target).map_err(words)?;
        let _ = std::fs::remove_dir_all(&gone);
        content
    }
}

// ---------------------------------------------------------------------------------------------
// Installing
// ---------------------------------------------------------------------------------------------

/// Files of a folder, by their path in it. Links that lead out of it are left out.
fn files_of(from: &Path) -> Result<BTreeMap<PathBuf, PathBuf>, String> {
    let root = os::canonicalize(from).map_err(|e| e.to_string())?;
    let (mut out, mut bytes) = (BTreeMap::new(), 0u64);
    let mut open = vec![(root.clone(), PathBuf::new(), 0)];
    while let Some((dir, at, depth)) = open.pop() {
        for path in children(&dir) {
            let name = path.file_name().unwrap_or_default();
            let Ok(real) = os::canonicalize(&path) else { continue };
            if name == ".git" || !real.starts_with(&root) {
                continue;
            }
            if real.is_dir() {
                if depth < 24 {
                    open.push((real, at.join(name), depth + 1));
                }
                continue;
            }
            bytes += std::fs::metadata(&real).map_or(0, |m| m.len());
            out.insert(at.join(name), real);
            if out.len() > MAX_FILES || bytes > MAX_BYTES {
                return Err("this folder is too large".to_string());
            }
        }
    }
    Ok(out)
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    for (path, real) in files_of(from)? {
        let target = to.join(&path);
        let made = target.parent().map_or(Ok(()), std::fs::create_dir_all);
        made.and_then(|()| std::fs::copy(&real, &target)).map_err(|e| format!("cannot copy '{}': {e}", path.display()))?;
    }
    Ok(())
}

fn digest_of(dir: &Path) -> Result<String, String> {
    let mut all = Sha256::new();
    for (path, real) in files_of(dir)? {
        let body = std::fs::read(&real).map_err(|e| e.to_string())?;
        all.update(os::with_slashes(&path).as_bytes());
        all.update(Sha256::digest(&body));
    }
    Ok(hex::encode(all.finalize()))
}

fn kind(source: &str) -> &'static str {
    match address(source) {
        _ if Path::new(source).is_absolute() || source.starts_with("~/") => "local",
        Some(url) if url.contains("github.com") => "github",
        Some(_) => "git",
        None => "local",
    }
}

/// `owner/repo` means GitHub. Everything else has to be an address that Git may talk to.
fn address(source: &str) -> Option<String> {
    let short = source.split('/').count() == 2
        && source.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
        && !source.starts_with(['.', '/', '-']);
    let url = if short { format!("https://github.com/{source}.git") } else { source.to_string() };
    code::may_fetch(&url).then_some(url)
}

fn home_of_user() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute())
}

/// Folder of a source on this computer. An address is fetched first, or taken as it was looked at.
async fn fetch(pool: &RepoPool, shelf: &Shelf, source: &str, again: bool) -> Result<PathBuf, String> {
    let folder = match source.strip_prefix("~/") {
        Some(rest) => home_of_user().ok_or("there is no home folder")?.join(rest),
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

/// One of several that a source offers.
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
async fn ask_servers(pool: &RepoPool, content: &mut Content) {
    let settings = pool.settings.read().await.clone();
    let proxy = settings.proxy_env_overrides();
    let asked = content.servers.iter().map(|s| ade_harness::asks_to_sign_in(&s.spec, ASK_FOR, settings.auto_system_proxy, &proxy));
    let answers = futures_util::future::join_all(asked).await;
    content.servers.iter_mut().zip(answers).for_each(|(s, a)| s.signs_in = a);
}

#[derive(Debug, Deserialize)]
pub(crate) struct Wanted {
    /// Folder, Git address or `owner/repo`.
    source: String,
    /// Folder in it.
    #[serde(default)]
    path: String,
    /// Fetches the source again, to see whether it is newer.
    #[serde(default)]
    fresh: bool,
    /// Bot that gets it when it is installed.
    #[serde(default)]
    bot: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Look {
    skill: Option<Content>,
    /// Set when there are several to choose from.
    offers: Vec<Offer>,
    /// It is in the library already.
    installed: bool,
    /// And nothing about it changed.
    same: bool,
    /// The user has not agreed to all of its programs yet.
    asks: bool,
    /// Whether programs are kept in a sandbox on this computer.
    sandbox: bool,
}

/// Shows what a source would bring along. Nothing is installed or started.
pub(crate) async fn look(State(pool): State<RepoPool>, headers: HeaderMap, Json(req): Json<Wanted>) -> Result<Json<Look>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let shelf = Shelf::new(&pool.settings_path);
    let source = req.source.trim();
    let dir = fetch(&pool, &shelf, source, req.fresh || req.path.is_empty()).await.map_err(bad)?;
    let several = if req.path.is_empty() { offers(source, &dir) } else { Vec::new() };
    let (at, fallback) = match &several[..] {
        [] => (at(&dir, &req.path)?, name_from(source, &req.path)),
        [only] if only.source == source => (at(&dir, &only.path)?, only.name.clone()),
        _ => return Ok(Json(Look { skill: None, offers: several, installed: false, same: false, asks: false, sandbox: cfg!(unix) })),
    };
    let mut skill = read(&at, &fallback, &format!("${{{DATA}}}")).map_err(bad)?;
    ask_servers(&pool, &mut skill).await;
    let record = shelf.known();
    let known = record.skills.get(&skill.name).filter(|e| !e.linked && shelf.library().join(&skill.name).is_dir());
    let same = known.is_some_and(|e| digest_of(&at).is_ok_and(|d| d == e.computed_hash));
    let asks = skill.servers.iter().any(|s| !known.is_some_and(|e| e.servers.contains(&s.digest)));
    Ok(Json(Look { installed: known.is_some(), same, asks, skill: Some(skill), offers: several, sandbox: cfg!(unix) }))
}

fn broken(e: impl ToString) -> HttpError {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

async fn known_bot(pool: &RepoPool, bot: &str) -> Result<(), HttpError> {
    let known = pool.settings.read().await.bots.iter().any(|b| b.id == bot);
    known.then_some(()).ok_or((StatusCode::NOT_FOUND, "this Bot does not exist".to_string()))
}

/// Saves the record and makes the links agree with it.
async fn keep(pool: &RepoPool, shelf: &Shelf, record: &Record) -> Result<(), HttpError> {
    shelf.save(record).map_err(broken)?;
    shelf.relink(record, &ids(&*pool.settings.read().await));
    pool.main_chats.changed();
    Ok(())
}

/// Puts a source that the user looked at into the library, or a newer version of it.
pub(crate) async fn install(State(pool): State<RepoPool>, headers: HeaderMap, Json(req): Json<Wanted>) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let shelf = Shelf::new(&pool.settings_path);
    if let Some(bot) = &req.bot {
        known_bot(&pool, bot).await?;
    }
    let source = req.source.trim();
    let root = fetch(&pool, &shelf, source, false).await.map_err(bad)?;
    let dir = at(&root, &req.path)?;
    let mut skill = read(&dir, &name_from(source, &req.path), "").map_err(bad)?;
    ask_servers(&pool, &mut skill).await;
    let _write_guard = pool.settings_write_lock.lock().await;
    let mut record = shelf.record().map_err(broken)?;
    let id = skill.name.clone();
    shelf.put(&dir, &id).map_err(bad)?;
    let head = os::git().args(["rev-parse", "HEAD"]).current_dir(&root).output().ok().filter(|o| o.status.success());
    let kind = kind(source);
    let before = record.skills.remove(&id).unwrap_or_default();
    let mut bots = before.bots;
    bots.extend(req.bot.filter(|b| !bots.contains(b)));
    record.skills.insert(id.clone(), Entry {
        source: source.to_string(),
        skill_path: req.path.clone(),
        source_type: kind.to_string(),
        commit: head.filter(|_| kind != "local").map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default(),
        computed_hash: digest_of(&dir).map_err(bad)?,
        installed_at_ms: now_ms(),
        linked: false,
        global: before.global,
        bots,
        copies: before.copies,
        servers: skill.servers.iter().map(|s| s.digest.clone()).collect(),
        sign_in: skill.servers.iter().filter(|s| s.signs_in).map(|s| s.name.clone()).collect(),
    });
    keep(&pool, &shelf, &record).await?;
    Ok(Json(serde_json::json!({ "id": id })))
}

/// Plugins that the user has in Claude Code and that would work here too.
fn in_claude_code(have: &[Unit]) -> Vec<Offer> {
    let Some(list) = home_of_user().and_then(|h| json(&h.join(".claude/plugins/installed_plugins.json"))) else { return Vec::new() };
    let mut out: Vec<Offer> = Vec::new();
    for found in list["plugins"].as_object().into_iter().flatten().filter_map(|(_, v)| v.get(0).or(Some(v))) {
        let Some(path) = found["installPath"].as_str() else { continue };
        let Ok(content) = read(Path::new(path), "", "") else { continue };
        let known = have.iter().any(|u| u.id == content.name) || out.iter().any(|o| o.name == content.name);
        if !known {
            out.push(Offer { name: content.name, description: content.description, source: path.to_string(), path: String::new() });
        }
    }
    out
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct Whose {
    #[serde(default)]
    bot_id: Option<String>,
}

/// All skills one by one, as a Bot has them, and the sources that can be switched on.
pub(crate) async fn list(State(pool): State<RepoPool>, headers: HeaderMap, Query(q): Query<Whose>) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let shelf = Shelf::new(&pool.settings_path);
    let settings = pool.settings.read().await.clone();
    let found = tokio::task::spawn_blocking(move || {
        let bot = settings.bots.iter().find(|b| Some(&b.id) == q.bot_id.as_ref());
        let mut units = shelf.units();
        let known = ids(&settings);
        for unit in &mut units {
            unit.bots.retain(|b| known.contains(b));
            let has = |bot: &&String| shelf.data(bot, &unit.id).is_some_and(|d| !children(&d).is_empty());
            unit.with_data = known.iter().filter(has).cloned().collect();
        }
        let line = |name: &str, description: &str, source: &str, enabled: bool| serde_json::json!({ "name": name, "description": description, "source": source, "enabled": enabled });
        let roots: Vec<_> = builtin_skills_dir().map(|d| (BUILTIN_SKILL_SOURCE, d)).into_iter().collect();
        let builtin = discover_local_skills_in_roots(&roots, shelf.user.as_deref().unwrap_or(Path::new("/")));
        let off = bot.map(|b| b.disabled_builtin_skills.as_slice()).unwrap_or_default();
        let mut skills: Vec<Value> = builtin.iter().map(|s| line(&s.name, &s.description, BUILTIN_SKILL_SOURCE, !off.contains(&s.name))).collect();
        if let Some(bot) = bot {
            skills.extend(shelf.own(&bot.id).iter().map(|s| line(&s.name, &s.description, "bot", bot.skills.contains(&s.name))));
        }
        for unit in &units {
            let on = unit.global || bot.is_some_and(|b| unit.bots.contains(&b.id));
            skills.extend(unit.content.skills.iter().map(|s| line(&s.name, &s.description, &unit.origin, on)));
        }
        let more = in_claude_code(&units);
        let stuck = shelf.home.join("plugins/installed.json").is_file();
        serde_json::json!({ "skills": skills, "library": units, "in_claude_code": more, "old_plugins_stuck": stuck })
    });
    found.await.map(Json).map_err(broken)
}

#[derive(Debug, Deserialize)]
pub(crate) struct Change {
    /// All Bots have it.
    global: Option<bool>,
    /// The user agrees to its programs as they are now.
    #[serde(default)]
    approve: bool,
}

fn find(shelf: &Shelf, id: &str) -> Result<Unit, HttpError> {
    shelf.units().into_iter().find(|u| u.id == id).ok_or((StatusCode::NOT_FOUND, "this skill is not here".to_string()))
}

pub(crate) async fn change(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(req): Json<Change>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let shelf = Shelf::new(&pool.settings_path);
    let _write_guard = pool.settings_write_lock.lock().await;
    let mut unit = find(&shelf, &id)?;
    let mut record = shelf.record().map_err(broken)?;
    if req.approve {
        ask_servers(&pool, &mut unit.content).await;
    }
    let entry = shelf.entry(&mut record, &unit);
    entry.global = req.global.unwrap_or(entry.global);
    if req.approve {
        entry.servers = unit.content.servers.iter().map(|s| s.digest.clone()).collect();
        entry.sign_in = unit.content.servers.iter().filter(|s| s.signs_in).map(|s| s.name.clone()).collect();
    }
    keep(&pool, &shelf, &record).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum To {
    On,
    Off,
    /// A copy of its own, which the Bot may change.
    Copy,
    /// The one in the library again. The copy stays under another name.
    Original,
    /// Puts a skill that the Bot wrote into the library.
    Library,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Switch {
    to: To,
}

pub(crate) async fn switch(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    UrlPath((bot, id)): UrlPath<(String, String)>,
    Json(req): Json<Switch>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    known_bot(&pool, &bot).await?;
    let shelf = Shelf::new(&pool.settings_path);
    let _write_guard = pool.settings_write_lock.lock().await;
    let mut record = shelf.record().map_err(broken)?;
    let own = shelf.of_bot(&bot, "skills").ok_or_else(|| broken("the folder `skills` of this Bot is a link"))?;
    if req.to == To::Library {
        let skill = shelf.own(&bot).into_iter().find(|s| s.name == id).ok_or((StatusCode::NOT_FOUND, "the Bot has no such skill".to_string()))?;
        let dir = skill.path.parent().unwrap_or(&own).to_path_buf();
        let name = if valid_name(&id) { id.clone() } else { fit(&id) };
        if shelf.library().join(&name).exists() {
            return Err((StatusCode::CONFLICT, format!("the library has a skill called '{name}' already")));
        }
        shelf.put(&dir, &name).map_err(bad)?;
        std::fs::remove_dir_all(&dir).map_err(broken)?;
        let mut settings = pool.settings.read().await.clone();
        let mut on = false;
        for b in settings.bots.iter_mut().filter(|b| b.id == bot) {
            on = b.skills.contains(&id);
            b.skills.retain(|n| *n != id);
        }
        if on {
            save_settings_atomic_detailed(&pool.settings_path, &settings).map_err(broken)?;
            *pool.settings.write().await = settings;
        }
        // Its programs wait until the user agrees to them.
        let bots = if on { vec![bot] } else { Vec::new() };
        record.skills.insert(name.clone(), Entry { source_type: "local".to_string(), installed_at_ms: now_ms(), bots, ..Entry::default() });
        keep(&pool, &shelf, &record).await?;
        return Ok(Json(serde_json::json!({ "id": name })));
    }
    let unit = find(&shelf, &id)?;
    let place = own.join(&id);
    let entry = shelf.entry(&mut record, &unit);
    match req.to {
        To::On if !entry.bots.contains(&bot) => entry.bots.push(bot),
        To::Off => entry.bots.retain(|b| *b != bot),
        To::Copy => {
            if os::is_link(&place) {
                os::unlink_dir(&place).map_err(broken)?;
            } else if place.exists() {
                return Err((StatusCode::CONFLICT, format!("the Bot has a skill called '{id}' of its own")));
            }
            copy(&unit.dir, &place).map_err(bad)?;
            entry.copies.push(bot.clone());
            if !entry.global && !entry.bots.contains(&bot) {
                entry.bots.push(bot);
            }
        }
        To::Original if entry.copies.contains(&bot) => {
            if place.is_dir() && !os::is_link(&place) {
                let to = (1..).map(|n| own.join(format!("{id}-copy-{n}"))).find(|p| !p.exists()).unwrap_or_else(|| place.clone());
                std::fs::rename(&place, to).map_err(broken)?;
            }
            entry.copies.retain(|b| *b != bot);
        }
        _ => {}
    }
    keep(&pool, &shelf, &record).await?;
    Ok(Json(serde_json::json!({ "id": id })))
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct Removal {
    /// Also what it kept for the Bots.
    #[serde(default)]
    data: bool,
}

pub(crate) async fn remove(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Query(req): Query<Removal>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let shelf = Shelf::new(&pool.settings_path);
    let _write_guard = pool.settings_write_lock.lock().await;
    let unit = find(&shelf, &id)?;
    if unit.origin != "library" {
        return Err(bad("this skill belongs to another tool".to_string()));
    }
    let mut record = shelf.record().map_err(broken)?;
    record.skills.remove(&id);
    keep(&pool, &shelf, &record).await?;
    let gone = if os::is_link(&unit.dir) { os::unlink_dir(&unit.dir) } else { std::fs::remove_dir_all(&unit.dir) };
    gone.map_err(broken)?;
    if req.data {
        for bot in ids(&*pool.settings.read().await) {
            if let Some(dir) = shelf.of_bot(&bot, "data").map(|d| d.join(&id)).filter(|d| d.is_dir() && !os::is_link(d)) {
                std::fs::remove_dir_all(dir).map_err(broken)?;
            }
        }
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
pub(crate) struct Opened {
    /// Opens what the skill kept for this Bot instead of the skill.
    #[serde(default)]
    bot: Option<String>,
}

/// Shows a folder in the file manager.
pub(crate) async fn open(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(req): Json<Opened>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let shelf = Shelf::new(&pool.settings_path);
    let unit = find(&shelf, &id)?;
    let dir = match req.bot {
        Some(bot) => {
            known_bot(&pool, &bot).await?;
            shelf.of_bot(&bot, &format!("data/{id}")).ok_or_else(|| broken("this folder cannot be opened"))?
        }
        None => unit.dir,
    };
    super::show_folder(&dir).map_err(broken)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}
