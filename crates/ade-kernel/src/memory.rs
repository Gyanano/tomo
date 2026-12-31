use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Write};
use std::iter::Peekable;
use std::path::{Component, Path, PathBuf};
use std::str::Lines;
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::builtin_skills::{
    builtin_skills_dir, is_builtin_skill_name, is_reserved_skill_name, BUILTIN_SKILL_SOURCE,
};
use crate::memory_provenance::MemoryAuthor;
use crate::settings::{ensure_settings_config_dir, settings_path_overlaps_repo};

pub const MAX_BOT_MEMORY_BYTES: usize = 32 * 1024;
pub const MAX_MEMORY_PROMPT_CHARS: usize = 4096;
pub const MAX_DISCOVERED_SKILLS: usize = 64;
pub const MAX_SKILL_FILE_BYTES: usize = 64 * 1024;
pub const MAX_SKILL_PROMPT_BYTES: usize = 4 * 1024;
pub const MAX_TOTAL_SKILLS_PROMPT_BYTES: usize = 12 * 1024;

const MEMORY_OPEN_TAG: &str = "<tomo_memory>";
const MEMORY_CLOSE_TAG: &str = "</tomo_memory>";

const DENIED_SKILL_WRITABLE_PREFIXES: &[&str] = &[
    ".ssh",
    ".aws",
    ".gnupg",
    ".config/gh",
    ".tomo/config",
    ".local/bin",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredSkill {
    pub name: String,
    pub description: String,
    pub source: String,
    pub path: String,
    #[serde(default)]
    pub runtime_writable_dirs: Vec<String>,
}

/// Validates a skill name strictly to `[a-zA-Z0-9._-]{1,64}` (rejecting `.` and `..`).
pub fn validate_skill_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 64 {
        return Err("skill name must be 1..=64 characters".to_string());
    }
    if name == "." || name == ".." {
        return Err(format!("skill name '{name}' is forbidden"));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
    {
        return Err(format!(
            "skill name '{name}' must match [a-zA-Z0-9._-]{{1,64}}"
        ));
    }
    Ok(())
}

fn unquote_yaml_scalar(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].trim().to_string()
    } else {
        trimmed.to_string()
    }
}

/// Consumes the indented (or blank) lines of a YAML block scalar and returns its text.
/// Literal blocks keep line breaks; folded blocks join lines with a space and keep blank lines
/// as paragraph breaks. Trailing whitespace is always dropped, whatever the chomping indicator.
fn take_block_scalar(lines: &mut Peekable<Lines<'_>>, literal: bool) -> String {
    const INDENT: [char; 2] = [' ', '\t'];
    let mut block: Vec<&str> = Vec::new();
    while let Some(line) = lines.next_if(|l| l.trim().is_empty() || l.starts_with(INDENT)) {
        block.push(line);
    }

    if literal {
        let indent = block
            .iter()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.len() - l.trim_start_matches(INDENT).len())
            .min()
            .unwrap_or(0);
        let text = block
            .iter()
            .map(|l| if l.trim().is_empty() { "" } else { &l[indent..] })
            .collect::<Vec<_>>()
            .join("\n");
        return text.trim_start_matches('\n').trim_end().to_string();
    }

    let mut text = String::new();
    let mut blank_lines = 0;
    for line in block.iter().map(|l| l.trim()) {
        if line.is_empty() {
            blank_lines += 1;
            continue;
        }
        if !text.is_empty() {
            if blank_lines == 0 {
                text.push(' ');
            } else {
                text.push_str(&"\n".repeat(blank_lines));
            }
        }
        blank_lines = 0;
        text.push_str(line);
    }
    text
}

/// Parses minimal YAML frontmatter (`name`, `description`, optional `runtime_writable_dirs`)
/// from a `SKILL.md` file (F-18: requires closed `---` delimiter and ignores nested/indented
/// YAML keys when extracting `runtime_writable_dirs`). Block scalars (`>` / `|`) are supported
/// for `name` and `description`.
pub fn parse_skill_frontmatter(raw: &str) -> (Option<String>, String, Vec<String>) {
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut lines = trimmed.lines().peekable();
    if lines.next().map(str::trim) != Some("---") {
        return (None, String::new(), Vec::new());
    }
    let mut name: Option<String> = None;
    let mut description = String::new();
    let mut writable_dirs: Vec<String> = Vec::new();
    let mut in_writable_list = false;
    let mut closed = false;

    while let Some(line) = lines.next() {
        let t = line.trim();
        if t == "---" {
            closed = true;
            break;
        }
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let is_indented = line.starts_with(' ') || line.starts_with('\t');
        if in_writable_list {
            if let Some(item) = t.strip_prefix('-') {
                let val = unquote_yaml_scalar(item);
                if !val.is_empty() {
                    writable_dirs.push(val);
                }
                continue;
            } else if !is_indented {
                in_writable_list = false;
            } else {
                continue;
            }
        }
        if is_indented {
            // Ignore nested YAML sub-blocks to avoid misreading unrelated keys.
            continue;
        }
        if let Some((key, val)) = t.split_once(':') {
            let k = key.trim();
            let v = val.trim();
            if matches!(v, ">" | ">-" | ">+" | "|" | "|-" | "|+") {
                let text = take_block_scalar(&mut lines, v.starts_with('|'));
                match k {
                    "name" if !text.is_empty() => name = Some(text),
                    "description" if !text.is_empty() => description = text,
                    _ => {}
                }
                continue;
            }
            match k {
                "name" => {
                    let parsed = unquote_yaml_scalar(v);
                    if !parsed.is_empty() {
                        name = Some(parsed);
                    }
                }
                "description" => {
                    let parsed = unquote_yaml_scalar(v);
                    if !parsed.is_empty() {
                        description = parsed;
                    }
                }
                "runtime_writable_dirs" => {
                    if v.is_empty() {
                        in_writable_list = true;
                    } else if let Some(inner) = v.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
                    {
                        for part in inner.split(',') {
                            let item = unquote_yaml_scalar(part);
                            if !item.is_empty() {
                                writable_dirs.push(item);
                            }
                        }
                    } else {
                        let item = unquote_yaml_scalar(v);
                        if !item.is_empty() {
                            writable_dirs.push(item);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    if !closed {
        return (None, String::new(), Vec::new());
    }
    (name, description, writable_dirs)
}

fn paths_overlap_case_aware(a: &Path, b: &Path) -> bool {
    let a_comps: Vec<String> = a
        .components()
        .map(|c| {
            let s = c.as_os_str().to_string_lossy().to_string();
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            {
                s.to_ascii_lowercase()
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                s
            }
        })
        .collect();
    let b_comps: Vec<String> = b
        .components()
        .map(|c| {
            let s = c.as_os_str().to_string_lossy().to_string();
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            {
                s.to_ascii_lowercase()
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                s
            }
        })
        .collect();
    let min_len = a_comps.len().min(b_comps.len());
    min_len > 0 && a_comps[..min_len] == b_comps[..min_len]
}

/// Strictly validates and expands a skill `runtime_writable_dirs` entry of the form `~/<rel>`
/// under `home` (F-08): walks every existing path component rejecting symlinks, applies
/// case-insensitive prefix checks on macOS/Windows, blocks credential/config/executable dirs,
/// and verifies canonical containment inside `home`.
pub fn sanitize_runtime_writable_dir(entry: &str, home: &Path) -> Option<PathBuf> {
    let trimmed = entry.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c == '\0') {
        return None;
    }
    let rel = trimmed.strip_prefix("~/")?;
    if rel.is_empty() || rel.contains('\\') {
        return None;
    }
    let mut clean_rel = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(seg) => clean_rel.push(seg),
            _ => return None,
        }
    }
    if clean_rel.as_os_str().is_empty() {
        return None;
    }
    for denied in DENIED_SKILL_WRITABLE_PREFIXES {
        let denied_path = Path::new(denied);
        if paths_overlap_case_aware(&clean_rel, denied_path) {
            return None;
        }
    }
    let home_meta = std::fs::symlink_metadata(home).ok()?;
    if home_meta.file_type().is_symlink() || !home_meta.is_dir() {
        return None;
    }
    let canon_home = ade_proto::os::canonicalize(home).ok()?;
    let mut walk = canon_home.clone();
    for comp in clean_rel.components() {
        let Component::Normal(seg) = comp else {
            return None;
        };
        walk.push(seg);
        if let Ok(meta) = std::fs::symlink_metadata(&walk) {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return None;
            }
            let canon_step = ade_proto::os::canonicalize(&walk).ok()?;
            if !canon_step.starts_with(&canon_home) || canon_step == canon_home {
                return None;
            }
        }
    }
    let candidate = canon_home.join(&clean_rel);
    if !candidate.starts_with(&canon_home) || candidate == canon_home {
        return None;
    }
    Some(candidate)
}

fn read_regular_file_capped(path: &Path, max_bytes: usize) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    let file = {
        use nix::fcntl::{openat, OFlag};
        use nix::sys::stat::Mode;
        let parent = path.parent()?;
        let name = path.file_name()?.to_str()?;
        let dir_fd = crate::settings::open_verified_dir_fd(parent).ok()?;
        let raw_fd = openat(
            &dir_fd,
            name,
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .ok()?;
        File::from(raw_fd)
    };
    #[cfg(not(unix))]
    let file = File::open(path).ok()?;

    let opened_meta = file.metadata().ok()?;
    if !opened_meta.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take((max_bytes as u64) + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > max_bytes {
        buf.truncate(max_bytes);
    }
    let mut end = buf.len();
    while end > 0 && std::str::from_utf8(&buf[..end]).is_err() {
        end -= 1;
    }
    std::str::from_utf8(&buf[..end]).ok().map(str::to_string)
}

fn binary_exists_on_path_or_local(bin: &str, home: &Path) -> bool {
    if ade_harness::find_on_effective_tool_path(bin).is_some() {
        return true;
    }
    home.join(".local").join("bin").join(bin).is_file()
}

/// Resolves a read-only skill directory entry safely. Allows symlinks ONLY when their
/// canonical target is a regular directory strictly inside canonical `$HOME` (outside
/// sensitive credential/config trees) OR inside a macOS `/Applications/*.app/Contents/`
/// bundle (e.g. `ego-browser` official installer). Never grants write permissions.
fn resolve_safe_skill_dir(entry: &Path, home: &Path) -> Option<PathBuf> {
    let meta = std::fs::symlink_metadata(entry).ok()?;
    if !meta.file_type().is_symlink() {
        return meta.is_dir().then(|| entry.to_path_buf());
    }
    let home_canon = ade_proto::os::canonicalize(home).ok()?;
    let target_canon = ade_proto::os::canonicalize(entry).ok()?;
    if !target_canon.is_dir() || target_canon == home_canon {
        return None;
    }
    if let Ok(rel) = target_canon.strip_prefix(&home_canon) {
        let rel_lower = rel.to_string_lossy().to_ascii_lowercase();
        for forbidden in [".ssh", ".aws", ".gnupg", ".config/gh", ".tomo/config"] {
            if rel_lower == forbidden || rel_lower.starts_with(&format!("{forbidden}/")) {
                return None;
            }
        }
        return Some(target_canon);
    }
    // Allow read-only skills bundled inside macOS `/Applications/<App>.app/Contents/...`
    #[cfg(target_os = "macos")]
    {
        if let Ok(app_rel) = target_canon.strip_prefix("/Applications") {
            let mut comps = app_rel.components();
            let first = comps.next()?.as_os_str().to_str()?;
            let second = comps.next()?.as_os_str().to_str()?;
            if first.ends_with(".app") && second == "Contents" {
                return Some(target_canon);
            }
        }
    }
    None
}

/// Scans the provided `(source, root_dir)` skill directories in priority order, deduplicating
/// by `name`, capped at `MAX_DISCOVERED_SKILLS` and `MAX_SKILL_FILE_BYTES` per `SKILL.md`.
/// The `tomo-` prefix is reserved: only the `"builtin"` root may provide such skills, and built-in
/// skills do not count toward the cap.
pub fn discover_local_skills_in_roots(
    roots: &[(&str, PathBuf)],
    home: &Path,
) -> Vec<DiscoveredSkill> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut user_skill_count = 0usize;

    for (source, root) in roots {
        let is_builtin_root = *source == BUILTIN_SKILL_SOURCE;
        if !is_builtin_root && user_skill_count >= MAX_DISCOVERED_SKILLS {
            continue;
        }
        let Ok(root_meta) = std::fs::symlink_metadata(root) else {
            continue;
        };
        if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        let mut subdirs: Vec<(PathBuf, PathBuf)> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter_map(|p| resolve_safe_skill_dir(&p, home).map(|resolved| (p, resolved)))
            .collect();
        subdirs.sort_by(|a, b| a.0.cmp(&b.0));

        for (entry_path, subdir) in subdirs {
            if !is_builtin_root && user_skill_count >= MAX_DISCOVERED_SKILLS {
                break;
            }
            let skill_md = subdir.join("SKILL.md");
            let Some(raw) = read_regular_file_capped(&skill_md, MAX_SKILL_FILE_BYTES) else {
                continue;
            };
            let (fm_name, description, raw_dirs) = parse_skill_frontmatter(&raw);
            let dir_name = entry_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            let skill_name = fm_name.unwrap_or_else(|| dir_name.to_string());
            if validate_skill_name(&skill_name).is_err() {
                continue;
            }
            let name_allowed = if is_builtin_root {
                is_builtin_skill_name(&skill_name)
            } else {
                !is_reserved_skill_name(&skill_name)
            };
            if !name_allowed || !seen.insert(skill_name.clone()) {
                continue;
            }
            if !is_builtin_root {
                user_skill_count += 1;
            }
            let mut runtime_writable_dirs: Vec<String> = raw_dirs
                .into_iter()
                .filter(|d| sanitize_runtime_writable_dir(d, home).is_some())
                .collect();
            // Built-in safe mapping for ego-browser skill runtime dir.
            if skill_name == "ego-browser"
                && runtime_writable_dirs.is_empty()
                && (home.join(".ego-browser").is_dir()
                    || binary_exists_on_path_or_local("ego-browser", home))
            {
                runtime_writable_dirs.push("~/.ego-browser".to_string());
            }
            let canon_path = ade_proto::os::canonicalize(&skill_md).unwrap_or(skill_md);
            out.push(DiscoveredSkill {
                name: skill_name,
                description: description.chars().take(400).collect(),
                source: (*source).to_string(),
                path: canon_path.to_string_lossy().to_string(),
                runtime_writable_dirs,
            });
        }
    }

    out
}

/// Discovers installed local Agent Skills in priority order. Built-in TOMO skills come first,
/// then the Bot's own `<bot_workspace>/skills/*/SKILL.md` directory (`"bot"` source) when given.
pub fn discover_local_skills_for_bot(bot_workspace_dir: Option<&Path>) -> Vec<DiscoveredSkill> {
    let Some(home_os) = std::env::var_os("HOME").filter(|v| !v.is_empty()) else {
        return Vec::new();
    };
    let home = PathBuf::from(home_os);
    if !home.is_absolute() {
        return Vec::new();
    }
    let mut roots: Vec<(&str, PathBuf)> = Vec::new();
    if let Some(dir) = builtin_skills_dir() {
        roots.push((BUILTIN_SKILL_SOURCE, dir));
    }
    if let Some(ws) = bot_workspace_dir {
        roots.push(("bot", ws.join("skills")));
    }
    roots.extend(shared_skill_roots(&home));
    discover_local_skills_in_roots(&roots, &home)
}

fn shared_skill_roots(home: &Path) -> [(&'static str, PathBuf); 4] {
    [
        ("tomo", home.join(".tomo/skills")),
        ("gemini", home.join(".gemini/config/skills")),
        ("agents", home.join(".agents/skills")),
        ("claude", home.join(".claude/skills")),
    ]
}

/// Homes of all Bots and every directory skills are loaded from. Whatever is written there
/// reaches the prompts of later tasks, so turns that must not leave anything behind get these
/// read-only (v2.2 B18).
pub fn persistent_bot_dirs(settings_path: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(store) = BotWorkspaceStore::from_settings_path(settings_path) {
        dirs.push(store.bots_root().to_path_buf());
        dirs.extend(crate::server::plugins::folders(settings_path));
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute()) {
        dirs.extend(shared_skill_roots(&home).map(|(_, dir)| dir));
        dirs.extend(builtin_skills_dir());
    }
    dirs
}

/// Discovers installed local Agent Skills in priority order:
/// 1. `~/.tomo/builtin-skills/*/SKILL.md` (`"builtin"`)
/// 2. `~/.tomo/skills/*/SKILL.md` (`"tomo"`)
/// 3. `~/.gemini/config/skills/*/SKILL.md` (`"gemini"`)
/// 4. `~/.agents/skills/*/SKILL.md` (`"agents"`)
/// 5. `~/.claude/skills/*/SKILL.md` (`"claude"`)
pub fn discover_local_skills() -> Vec<DiscoveredSkill> {
    discover_local_skills_for_bot(None)
}

/// Resolves enabled bot skills into a bounded `<enabled_skills>` prompt block (4 KiB/skill,
/// 12 KiB total including wrapper tags — F-18) and returns sanitized absolute
/// `runtime_writable_dirs` ONLY for skills whose body fit inside the prompt budget.
pub fn resolve_skills_prompt_and_writable_dirs(
    enabled_skills: &[String],
    discovered: &[DiscoveredSkill],
    home: &Path,
) -> (String, Vec<PathBuf>) {
    if enabled_skills.is_empty() || discovered.is_empty() {
        return (String::new(), Vec::new());
    }
    const OPEN: &str = "<enabled_skills>\n";
    const CLOSE: &str = "</enabled_skills>\n\n";
    let mut body_out = String::new();
    let mut writable_dirs: Vec<PathBuf> = Vec::new();
    let total_body_budget = MAX_TOTAL_SKILLS_PROMPT_BYTES.saturating_sub(OPEN.len() + CLOSE.len());

    for req_name in enabled_skills {
        // Built-in skills have their own `<tomo_skills>` block and never use this budget.
        let Some(skill) = discovered
            .iter()
            .find(|s| s.name == *req_name && s.source != BUILTIN_SKILL_SOURCE)
        else {
            continue;
        };
        let remaining = total_body_budget.saturating_sub(body_out.len());
        let prefix = format!(
            "<skill name=\"{}\" source=\"{}\" path=\"{}\">\n",
            skill.name, skill.source, skill.path
        );
        let suffix = "\n</skill>\n";
        let overhead = prefix.len() + suffix.len();
        if remaining <= overhead {
            continue;
        }
        let body_budget = MAX_SKILL_PROMPT_BYTES.min(remaining - overhead);
        if let Some(body) = read_regular_file_capped(Path::new(&skill.path), body_budget) {
            let trimmed_body = body.trim();
            if !trimmed_body.is_empty() && overhead + trimmed_body.len() <= remaining {
                body_out.push_str(&prefix);
                body_out.push_str(trimmed_body);
                body_out.push_str(suffix);
                for raw_dir in &skill.runtime_writable_dirs {
                    if let Some(expanded) = sanitize_runtime_writable_dir(raw_dir, home) {
                        if !writable_dirs.contains(&expanded) {
                            writable_dirs.push(expanded);
                        }
                    }
                }
            }
        }
    }

    if body_out.is_empty() {
        (String::new(), Vec::new())
    } else {
        (format!("{OPEN}{body_out}{CLOSE}"), writable_dirs)
    }
}

#[cfg(unix)]
static MEMORY_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub const MAX_WORKSPACE_TEXT_BYTES: usize = 256 * 1024;
pub const MAX_WORKSPACE_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_SOUL_PROMPT_CHARS: usize = 2048;
pub const MAX_USER_PROMPT_CHARS: usize = 1024;
pub const MAX_WORKSPACE_SEARCH_HITS: usize = 30;
const MAX_WORKSPACE_LIST_FILES: usize = 200;

const CORE_WORKSPACE_FILES: &[&str] = &["SOUL.md", "MEMORY.md", "USER.md"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotWorkspaceFileEntry {
    pub rel_path: String,
    /// `"core" | "memory" | "artifacts" | "skills"`
    pub category: String,
    pub name: String,
    pub bytes: u64,
    pub updated_at_ms: u64,
    pub is_image: bool,
    pub is_text: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotWorkspaceListing {
    pub bot_id: String,
    pub root_path: String,
    pub files: Vec<BotWorkspaceFileEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotWorkspaceFileContent {
    pub bot_id: String,
    pub rel_path: String,
    pub category: String,
    pub name: String,
    pub bytes: u64,
    pub updated_at_ms: u64,
    pub is_image: bool,
    pub is_text: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotWorkspaceSearchHit {
    pub rel_path: String,
    pub category: String,
    pub line: usize,
    pub snippet: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotWorkspaceSearchResult {
    pub bot_id: String,
    pub query: String,
    pub hits: Vec<BotWorkspaceSearchHit>,
}

/// Returns a case-collision-safe workspace directory name for `bot_id` on macOS/Windows.
/// Pure lowercase IDs keep `<bot_id>`; IDs with uppercase ASCII append `-h<fnv64>`.
pub fn bot_workspace_dir_name(bot_id: &str) -> String {
    if bot_id.bytes().any(|b| b.is_ascii_uppercase()) {
        format!("{}-h{}", bot_id.to_ascii_lowercase(), fnv1a_64_hex(bot_id))
    } else {
        bot_id.to_string()
    }
}

fn is_valid_workspace_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 96
        && !seg.starts_with('.')
        && seg != ".."
        && !seg.contains("..")
        && !seg
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | '\0'))
}

fn is_image_ext(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
}

fn is_text_ext(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        ".md", ".txt", ".json", ".csv", ".log", ".rs", ".ts", ".tsx", ".js", ".jsx", ".py",
        ".go", ".toml", ".yaml", ".yml", ".html", ".css", ".sql", ".sh",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

fn image_mime_for_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Validates a relative path inside a Bot's dedicated workspace.
/// Returns `(category, normalized_rel_path)` or an error message.
pub fn validate_workspace_rel_path(
    raw: &str,
    allow_write: bool,
) -> Result<(&'static str, String), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 160 {
        return Err("workspace file path must be 1..=160 characters".to_string());
    }
    if trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
    {
        return Err("workspace file path must be a safe relative path".to_string());
    }
    let parts: Vec<&str> = trimmed.split('/').collect();
    if parts.iter().any(|p| !is_valid_workspace_segment(p)) {
        return Err(format!("workspace file path '{trimmed}' contains invalid segment"));
    }
    if allow_write
        && matches!(
            parts.as_slice(),
            [name] if name.eq_ignore_ascii_case("AUTONOMY.md")
        )
        || allow_write
            && matches!(
                parts.as_slice(),
                ["memory", file] | ["artifacts", file] if file.eq_ignore_ascii_case("AUTONOMY.md")
            )
    {
        return Err("AUTONOMY.md is a read-only projection and cannot be written".to_string());
    }
    match parts.as_slice() {
        [name] if CORE_WORKSPACE_FILES.contains(name) => Ok(("core", (*name).to_string())),
        ["memory", file] => {
            if !file.to_ascii_lowercase().ends_with(".md") {
                return Err("notes under memory/ must use .md extension".to_string());
            }
            Ok(("memory", format!("memory/{file}")))
        }
        ["artifacts", file] => {
            if allow_write && !is_text_ext(file) {
                return Err("only text/code/markdown artifacts can be written directly".to_string());
            }
            if !is_text_ext(file) && !is_image_ext(file) {
                return Err("unsupported artifact file extension".to_string());
            }
            Ok(("artifacts", format!("artifacts/{file}")))
        }
        ["skills", skill, "SKILL.md"] if !allow_write => {
            validate_skill_name(skill)?;
            Ok(("skills", format!("skills/{skill}/SKILL.md")))
        }
        _ => Err(format!("path '{trimmed}' is outside allowed bot workspace areas")),
    }
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut chars = input.trim().chars();
    for _ in 0..max_chars {
        match chars.next() {
            Some(c) => out.push(c),
            None => return out,
        }
    }
    if chars.next().is_some() && max_chars > 1 {
        out.pop();
        out.push('…');
    }
    out
}

/// Builds the bounded prompt context block for a Bot's dedicated workspace (SOUL + MEMORY +
/// USER + workspace paths).
pub fn format_bot_context_prompt(
    soul: &str,
    memory: &str,
    user_prefs: &str,
    bot_home_path: Option<&Path>,
) -> String {
    let mut out = String::new();
    let s = truncate_chars(soul, MAX_SOUL_PROMPT_CHARS);
    if !s.is_empty() {
        out.push_str("[Bot Soul]\n");
        out.push_str(&s);
        out.push_str("\n[/Bot Soul]\n\n");
    }
    out.push_str(&format_memory_prompt_block(memory));
    let u = truncate_chars(user_prefs, MAX_USER_PROMPT_CHARS);
    if !u.is_empty() {
        out.push_str("[User Preferences]\n");
        out.push_str(&u);
        out.push_str("\n[/User Preferences]\n\n");
    }
    if let Some(home) = bot_home_path {
        out.push_str(&format!(
            "[Bot Workspace]\nYour dedicated workspace directory is `{}` (environment variable TOMO_BOT_HOME).\nStore topical notes in `memory/<topic>.md`, deliverables/reports/images in `artifacts/`, and keep `MEMORY.md` concise.\n[/Bot Workspace]\n\n",
            home.display()
        ));
    }
    out
}

pub(crate) fn ensure_private_dir(path: &Path) -> Result<PathBuf, String> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to use symbolic link as directory '{}'",
                path.display()
            ));
        }
        if !meta.is_dir() {
            return Err(format!("path '{}' is not a directory", path.display()));
        }
    } else {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(path)
            .map_err(|e| format!("failed to create directory '{}': {e}", path.display()))?;
    }
    #[cfg(unix)]
    {
        use nix::sys::stat::{fchmod, fstat, Mode};
        use std::os::unix::fs::MetadataExt;
        let dir_fd = crate::settings::open_verified_dir_fd(path)?;
        fchmod(&dir_fd, Mode::from_bits_truncate(0o700))
            .map_err(|e| format!("failed to chmod '{}' to 0700: {e}", path.display()))?;
        let canon = ade_proto::os::canonicalize(path)
            .map_err(|e| format!("failed to canonicalize '{}': {e}", path.display()))?;
        let canon_meta = std::fs::symlink_metadata(&canon)
            .map_err(|e| format!("failed to stat '{}': {e}", canon.display()))?;
        let st = fstat(&dir_fd)
            .map_err(|e| format!("failed to fstat '{}': {e}", path.display()))?;
        if canon_meta.file_type().is_symlink()
            || st.st_dev as u64 != canon_meta.dev()
            || st.st_ino as u64 != canon_meta.ino()
        {
            return Err(format!(
                "directory identity mismatch during verification for '{}'",
                path.display()
            ));
        }
        Ok(canon)
    }
    #[cfg(not(unix))]
    {
        ade_proto::os::canonicalize(path)
            .map_err(|e| format!("failed to canonicalize '{}': {e}", path.display()))
    }
}

pub(crate) fn read_regular_bytes_capped(
    dir_path: &Path,
    file_name: &str,
    max_bytes: usize,
) -> Result<Option<(Vec<u8>, u64)>, String> {
    #[cfg(unix)]
    {
        use nix::errno::Errno;
        use nix::fcntl::{openat, OFlag};
        use nix::sys::stat::Mode;
        let dir_fd = crate::settings::open_verified_dir_fd(dir_path)?;
        let raw_fd = match openat(
            &dir_fd,
            file_name,
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => fd,
            Err(Errno::ENOENT) => return Ok(None),
            Err(Errno::ELOOP) => {
                return Err(format!("refusing to read symlinked file '{file_name}'"));
            }
            Err(e) => return Err(format!("failed to open '{file_name}': {e}")),
        };
        let file = File::from(raw_fd);
        let meta = file
            .metadata()
            .map_err(|e| format!("failed to stat '{file_name}': {e}"))?;
        if !meta.is_file() {
            return Err(format!("refusing to read non-regular file '{file_name}'"));
        }
        if meta.len() > max_bytes as u64 {
            return Err(format!("file '{file_name}' exceeds maximum size ({max_bytes} bytes)"));
        }
        let updated_at_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let mut buf = Vec::new();
        file.take((max_bytes as u64) + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("failed to read '{file_name}': {e}"))?;
        if buf.len() > max_bytes {
            return Err(format!("file '{file_name}' exceeds maximum size ({max_bytes} bytes)"));
        }
        Ok(Some((buf, updated_at_ms)))
    }
    #[cfg(not(unix))]
    {
        let path = dir_path.join(file_name);
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("failed to stat '{file_name}': {e}")),
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(format!("refusing to read non-regular file '{file_name}'"));
        }
        if meta.len() > max_bytes as u64 {
            return Err(format!("file '{file_name}' exceeds maximum size ({max_bytes} bytes)"));
        }
        let updated_at_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let mut buf = Vec::new();
        File::open(&path)
            .map_err(|e| format!("failed to open '{file_name}': {e}"))?
            .take((max_bytes as u64) + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("failed to read '{file_name}': {e}"))?;
        if buf.len() > max_bytes {
            return Err(format!("file '{file_name}' exceeds maximum size ({max_bytes} bytes)"));
        }
        Ok(Some((buf, updated_at_ms)))
    }
}

pub(crate) fn write_regular_atomic(dir_path: &Path, file_name: &str, bytes: &[u8]) -> Result<(), String> {
    let canon_dir = ensure_private_dir(dir_path)?;
    #[cfg(unix)]
    {
        use nix::errno::Errno;
        use nix::fcntl::{openat, renameat, AtFlags, OFlag};
        use nix::sys::stat::{fchmod, fstatat, Mode, SFlag};
        use nix::unistd::fsync;

        let dir_fd = crate::settings::open_verified_dir_fd(&canon_dir)?;
        match fstatat(&dir_fd, file_name, AtFlags::AT_SYMLINK_NOFOLLOW) {
            Ok(st) => {
                let kind = SFlag::from_bits_truncate(st.st_mode);
                if kind.contains(SFlag::S_IFLNK) || !kind.contains(SFlag::S_IFREG) {
                    return Err(format!(
                        "refusing to write through symlink or non-regular file '{file_name}'"
                    ));
                }
            }
            Err(Errno::ENOENT) => {}
            Err(e) => return Err(format!("failed to inspect existing file '{file_name}': {e}")),
        }

        let seq = MEMORY_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(".{file_name}.tmp.{}.{seq}", std::process::id());
        let tmp_fd = openat(
            &dir_fd,
            tmp_name.as_str(),
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::from_bits_truncate(0o600),
        )
        .map_err(|e| format!("failed to create temp file '{tmp_name}': {e}"))?;
        let mut tmp_guard = crate::settings::OwnedTempFileGuard::new(&dir_fd, tmp_name.clone());
        fchmod(&tmp_fd, Mode::from_bits_truncate(0o600))
            .map_err(|e| format!("failed to chmod temp file '{tmp_name}': {e}"))?;
        let mut f = File::from(tmp_fd);
        f.write_all(bytes)
            .and_then(|()| f.sync_all())
            .map_err(|e| format!("failed to write temp file '{tmp_name}': {e}"))?;
        drop(f);

        renameat(&dir_fd, tmp_name.as_str(), &dir_fd, file_name)
            .map_err(|e| format!("failed to persist file '{file_name}': {e}"))?;
        tmp_guard.disarm();
        let _ = fsync(&dir_fd);
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let target = canon_dir.join(file_name);
        if let Ok(meta) = std::fs::symlink_metadata(&target) {
            if meta.file_type().is_symlink() {
                return Err(format!("refusing to write through symlink '{file_name}'"));
            }
        }
        let mut tmp = tempfile::NamedTempFile::new_in(&canon_dir)
            .map_err(|e| format!("failed to create temp file: {e}"))?;
        tmp.as_file_mut()
            .write_all(bytes)
            .and_then(|()| tmp.as_file_mut().sync_all())
            .map_err(|e| format!("failed to write temp file: {e}"))?;
        tmp.persist(&target)
            .map_err(|e| format!("failed to persist file: {}", e.error))?;
        Ok(())
    }
}

/// Alma / Orca / OpenClaw-style dedicated workspace store for each digital-employee Bot.
/// Layout: `<tomo_root>/bots/<safe_bot_key>/{SOUL.md, MEMORY.md, USER.md, memory/, artifacts/, skills/}`.
/// Strictly externalized from all target repositories (`0700` dirs / `0600` files, `O_NOFOLLOW`).
#[derive(Clone, Debug)]
pub struct BotWorkspaceStore {
    bots_root: PathBuf,
    legacy_memory_dir: PathBuf,
    provenance_dir: PathBuf,
    settings_path: PathBuf,
}

impl BotWorkspaceStore {
    pub fn from_settings_path(settings_path: &Path) -> Result<Self, String> {
        let config_dir = settings_path.parent().ok_or_else(|| {
            format!(
                "settings path '{}' has no parent directory",
                settings_path.display()
            )
        })?;
        // If settings_path is `<tomo_root>/config/settings.json`, place bots at `<tomo_root>/bots/`.
        let tomo_root = if config_dir.file_name().and_then(|n| n.to_str()) == Some("config") {
            config_dir.parent().unwrap_or(config_dir)
        } else {
            config_dir
        };
        Ok(Self {
            bots_root: tomo_root.join("bots"),
            legacy_memory_dir: config_dir.join("memory"),
            provenance_dir: config_dir.join("memory-provenance"),
            settings_path: settings_path.to_path_buf(),
        })
    }

    pub fn bots_root(&self) -> &Path {
        &self.bots_root
    }

    pub(crate) fn provenance_dir(&self) -> &Path {
        &self.provenance_dir
    }

    pub fn bot_dir(&self, bot_id: &str) -> PathBuf {
        self.bots_root.join(bot_workspace_dir_name(bot_id))
    }

    pub fn ensure_safe_for_repo(&self, repo_path: &Path) -> Result<(), String> {
        if settings_path_overlaps_repo(&self.settings_path, repo_path)
            || settings_path_overlaps_repo(&self.bots_root, repo_path)
        {
            return Err(
                "bot workspace directory overlaps target repository; refusing access".to_string(),
            );
        }
        Ok(())
    }

    fn ensure_bot_dirs_and_seed_unlocked(
        &self,
        bot_id: &str,
        persona_prompt: Option<&str>,
    ) -> Result<PathBuf, String> {
        let _ = ensure_settings_config_dir(&self.settings_path)?;
        let _ = ensure_private_dir(&self.bots_root)?;
        let root = ensure_private_dir(&self.bot_dir(bot_id))?;
        let _ = ensure_private_dir(&root.join("memory"))?;
        let _ = ensure_private_dir(&root.join("artifacts"))?;
        let _ = ensure_private_dir(&root.join("skills"))?;

        // Transparent migration of legacy `<settings_dir>/memory/<file>` into `MEMORY.md`
        let memory_file = root.join("MEMORY.md");
        if std::fs::symlink_metadata(&memory_file).is_err() {
            let legacy_name = bot_memory_file_name(bot_id);
            if let Ok(Some((legacy_bytes, _))) =
                read_regular_bytes_capped(&self.legacy_memory_dir, &legacy_name, MAX_BOT_MEMORY_BYTES)
            {
                if std::str::from_utf8(&legacy_bytes).is_ok() {
                    let _ = write_regular_atomic(&root, "MEMORY.md", &legacy_bytes);
                }
            }
        }

        // Seed `SOUL.md` from `persona_prompt` ONLY if `SOUL.md` does not exist yet
        if let Some(persona) = persona_prompt.map(str::trim).filter(|s| !s.is_empty()) {
            let soul_file = root.join("SOUL.md");
            if std::fs::symlink_metadata(&soul_file).is_err() {
                let seed = format!("{persona}\n");
                if write_regular_atomic(&root, "SOUL.md", seed.as_bytes()).is_ok() {
                    // The persona comes from the settings, which only the human edits.
                    self.record_memory_change(
                        bot_id,
                        "SOUL.md",
                        b"",
                        seed.as_bytes(),
                        &MemoryAuthor::Human,
                    )?;
                }
            }
        }

        Ok(root)
    }

    pub fn ensure_workspace(
        &self,
        bot_id: &str,
        persona_prompt: Option<&str>,
    ) -> Result<PathBuf, String> {
        validate_bot_id(bot_id)?;
        let lock = bot_memory_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        self.ensure_bot_dirs_and_seed_unlocked(bot_id, persona_prompt)
    }

    pub fn list_files(
        &self,
        bot_id: &str,
        persona_prompt: Option<&str>,
    ) -> Result<BotWorkspaceListing, String> {
        validate_bot_id(bot_id)?;
        let lock = bot_memory_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let root = self.ensure_bot_dirs_and_seed_unlocked(bot_id, persona_prompt)?;
        let mut files: Vec<BotWorkspaceFileEntry> = Vec::new();

        for name in CORE_WORKSPACE_FILES {
            let p = root.join(name);
            let (bytes, updated_at_ms) = match std::fs::symlink_metadata(&p) {
                Ok(m) if !m.file_type().is_symlink() && m.is_file() => (
                    m.len(),
                    m.modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0),
                ),
                _ => (0, 0),
            };
            files.push(BotWorkspaceFileEntry {
                rel_path: (*name).to_string(),
                category: "core".to_string(),
                name: (*name).to_string(),
                bytes,
                updated_at_ms,
                is_image: false,
                is_text: true,
            });
        }

        for (cat, subdir) in [("memory", "memory"), ("artifacts", "artifacts")] {
            if let Ok(entries) = std::fs::read_dir(root.join(subdir)) {
                let mut rows: Vec<BotWorkspaceFileEntry> = Vec::new();
                for ent in entries.filter_map(Result::ok) {
                    let fname_os = ent.file_name();
                    let Some(fname) = fname_os.to_str() else {
                        continue;
                    };
                    if !is_valid_workspace_segment(fname) {
                        continue;
                    }
                    let Ok(meta) = std::fs::symlink_metadata(ent.path()) else {
                        continue;
                    };
                    if meta.file_type().is_symlink() || !meta.is_file() {
                        continue;
                    }
                    let is_img = cat == "artifacts" && is_image_ext(fname);
                    let is_txt = if cat == "memory" {
                        fname.to_ascii_lowercase().ends_with(".md")
                    } else {
                        is_text_ext(fname)
                    };
                    if !is_img && !is_txt {
                        continue;
                    }
                    rows.push(BotWorkspaceFileEntry {
                        rel_path: format!("{subdir}/{fname}"),
                        category: cat.to_string(),
                        name: fname.to_string(),
                        bytes: meta.len(),
                        updated_at_ms: meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0),
                        is_image: is_img,
                        is_text: is_txt,
                    });
                }
                rows.sort_by(|a, b| {
                    b.updated_at_ms
                        .cmp(&a.updated_at_ms)
                        .then_with(|| a.name.cmp(&b.name))
                });
                files.extend(rows);
            }
        }

        if let Ok(entries) = std::fs::read_dir(root.join("skills")) {
            let mut skill_rows: Vec<BotWorkspaceFileEntry> = Vec::new();
            for ent in entries.filter_map(Result::ok) {
                let sname_os = ent.file_name();
                let Some(sname) = sname_os.to_str() else {
                    continue;
                };
                if validate_skill_name(sname).is_err() {
                    continue;
                }
                let skill_md = ent.path().join("SKILL.md");
                let Ok(meta) = std::fs::symlink_metadata(&skill_md) else {
                    continue;
                };
                if meta.file_type().is_symlink() || !meta.is_file() {
                    continue;
                }
                skill_rows.push(BotWorkspaceFileEntry {
                    rel_path: format!("skills/{sname}/SKILL.md"),
                    category: "skills".to_string(),
                    name: sname.to_string(),
                    bytes: meta.len(),
                    updated_at_ms: meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0),
                    is_image: false,
                    is_text: true,
                });
            }
            skill_rows.sort_by(|a, b| a.name.cmp(&b.name));
            files.extend(skill_rows);
        }

        files.truncate(MAX_WORKSPACE_LIST_FILES);
        Ok(BotWorkspaceListing {
            bot_id: bot_id.to_string(),
            root_path: root.to_string_lossy().to_string(),
            files,
        })
    }

    pub fn read_file(
        &self,
        bot_id: &str,
        raw_rel_path: &str,
        persona_prompt: Option<&str>,
    ) -> Result<BotWorkspaceFileContent, String> {
        validate_bot_id(bot_id)?;
        let (category, rel_path) = validate_workspace_rel_path(raw_rel_path, false)?;
        let lock = bot_memory_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let root = self.ensure_bot_dirs_and_seed_unlocked(bot_id, persona_prompt)?;

        let (parent_dir, file_name_owned) = {
            let parts: Vec<&str> = rel_path.split('/').collect();
            match parts.as_slice() {
                [f] => (root.clone(), (*f).to_string()),
                [d, f] => (root.join(d), (*f).to_string()),
                [d1, d2, f] => (root.join(d1).join(d2), (*f).to_string()),
                _ => return Err("invalid workspace path".to_string()),
            }
        };
        let file_name = file_name_owned.as_str();

        let is_img = category == "artifacts" && is_image_ext(file_name);
        let max_bytes = if is_img {
            MAX_WORKSPACE_IMAGE_BYTES
        } else {
            MAX_WORKSPACE_TEXT_BYTES
        };

        match read_regular_bytes_capped(&parent_dir, file_name, max_bytes)? {
            None if category == "core" => Ok(BotWorkspaceFileContent {
                bot_id: bot_id.to_string(),
                rel_path: rel_path.clone(),
                category: category.to_string(),
                name: file_name.to_string(),
                bytes: 0,
                updated_at_ms: 0,
                is_image: false,
                is_text: true,
                content: Some(String::new()),
                data_url: None,
            }),
            None => Err(format!("workspace file '{rel_path}' not found")),
            Some((bytes, updated_at_ms)) if is_img => {
                let mime = image_mime_for_magic(&bytes)
                    .ok_or_else(|| "artifact file does not match PNG/JPEG/WebP signature".to_string())?;
                let data_url = format!("data:{mime};base64,{}", base64_encode(&bytes));
                Ok(BotWorkspaceFileContent {
                    bot_id: bot_id.to_string(),
                    rel_path,
                    category: category.to_string(),
                    name: file_name.to_string(),
                    bytes: bytes.len() as u64,
                    updated_at_ms,
                    is_image: true,
                    is_text: false,
                    content: None,
                    data_url: Some(data_url),
                })
            }
            Some((bytes, updated_at_ms)) => {
                let text = String::from_utf8(bytes)
                    .map_err(|_| format!("workspace file '{rel_path}' is not valid UTF-8"))?;
                Ok(BotWorkspaceFileContent {
                    bot_id: bot_id.to_string(),
                    rel_path,
                    category: category.to_string(),
                    name: file_name.to_string(),
                    bytes: text.len() as u64,
                    updated_at_ms,
                    is_image: false,
                    is_text: true,
                    content: Some(text),
                    data_url: None,
                })
            }
        }
    }

    /// Replaces a file on behalf of the human, who thereby vouches for its whole content.
    /// Attempts write through [`Self::append_memory`] or the sandbox.
    pub fn write_text_file(
        &self,
        bot_id: &str,
        raw_rel_path: &str,
        content: &str,
    ) -> Result<BotWorkspaceFileContent, String> {
        self.edit_text_file(bot_id, raw_rel_path, &MemoryAuthor::Human, true, |_| {
            content.to_string()
        })
    }

    /// Appends notes to `MEMORY.md`. Existing notes keep their own provenance.
    pub fn append_memory(
        &self,
        bot_id: &str,
        notes: &[String],
        author: &MemoryAuthor,
    ) -> Result<BotWorkspaceFileContent, String> {
        let added = notes
            .iter()
            .map(|n| n.trim())
            .filter(|n| !n.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        if added.is_empty() {
            return Err("memory note must not be empty".to_string());
        }
        self.edit_text_file(bot_id, "MEMORY.md", author, false, |current| {
            if current.trim().is_empty() {
                format!("{added}\n")
            } else {
                format!("{}\n\n{added}\n", current.trim_end())
            }
        })
    }

    fn edit_text_file(
        &self,
        bot_id: &str,
        raw_rel_path: &str,
        author: &MemoryAuthor,
        replaces_all: bool,
        edit: impl FnOnce(&str) -> String,
    ) -> Result<BotWorkspaceFileContent, String> {
        validate_bot_id(bot_id)?;
        let (_, rel_path) = validate_workspace_rel_path(raw_rel_path, true)?;
        let max_bytes = if rel_path == "MEMORY.md" {
            MAX_BOT_MEMORY_BYTES
        } else {
            MAX_WORKSPACE_TEXT_BYTES
        };
        {
            let lock = bot_memory_lock(bot_id);
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            let root = self.ensure_bot_dirs_and_seed_unlocked(bot_id, None)?;
            let parts: Vec<&str> = rel_path.split('/').collect();
            let (parent_dir, file_name) = match parts.as_slice() {
                [f] => (root.clone(), *f),
                [d, f] => (root.join(d), *f),
                _ => return Err("cannot write to this workspace path".to_string()),
            };
            let before = if replaces_all {
                Vec::new()
            } else {
                read_regular_bytes_capped(&parent_dir, file_name, MAX_WORKSPACE_TEXT_BYTES)?
                    .map_or_else(Vec::new, |(bytes, _)| bytes)
            };
            let current = std::str::from_utf8(&before)
                .map_err(|_| format!("workspace file '{rel_path}' is not valid UTF-8"))?;
            let content = edit(current);
            if content.contains('\0') {
                return Err("workspace file content must not contain NUL bytes".to_string());
            }
            if content.len() > max_bytes {
                return Err(format!("workspace file exceeds maximum size ({max_bytes} bytes)"));
            }
            write_regular_atomic(&parent_dir, file_name, content.as_bytes())?;
            self.record_memory_change(bot_id, &rel_path, &before, content.as_bytes(), author)?;
        }
        self.read_file(bot_id, &rel_path, None)
    }

    pub fn delete_file(&self, bot_id: &str, raw_rel_path: &str) -> Result<String, String> {
        validate_bot_id(bot_id)?;
        let (category, rel_path) = validate_workspace_rel_path(raw_rel_path, false)?;
        if category != "memory" && category != "artifacts" {
            return Err("only files under memory/ and artifacts/ can be deleted".to_string());
        }
        let lock = bot_memory_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let root = self.ensure_bot_dirs_and_seed_unlocked(bot_id, None)?;
        let parts: Vec<&str> = rel_path.split('/').collect();
        let [subdir, file_name] = parts.as_slice() else {
            return Err("invalid deletable workspace path".to_string());
        };
        let parent_dir = root.join(subdir);
        #[cfg(unix)]
        {
            use nix::errno::Errno;
            use nix::unistd::{unlinkat, UnlinkatFlags};
            let dir_fd = crate::settings::open_verified_dir_fd(&parent_dir)?;
            match unlinkat(&dir_fd, *file_name, UnlinkatFlags::NoRemoveDir) {
                Ok(()) => Ok(rel_path),
                Err(Errno::ENOENT) => Err(format!("workspace file '{rel_path}' not found")),
                Err(e) => Err(format!("failed to delete '{rel_path}': {e}")),
            }
        }
        #[cfg(not(unix))]
        {
            let target = parent_dir.join(file_name);
            std::fs::remove_file(&target)
                .map_err(|e| format!("failed to delete '{rel_path}': {e}"))?;
            Ok(rel_path)
        }
    }

    pub fn append_daily_log(
        &self,
        bot_id: &str,
        date_yyyy_mm_dd: &str,
        entry_line: &str,
        author: &MemoryAuthor,
    ) -> Result<(), String> {
        validate_bot_id(bot_id)?;
        if date_yyyy_mm_dd.len() != 10
            || !date_yyyy_mm_dd
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'-')
        {
            return Err("invalid date format for daily log".to_string());
        }
        let trimmed = entry_line.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return Ok(());
        }
        let file_name = format!("{date_yyyy_mm_dd}.md");
        let lock = bot_memory_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let root = self.ensure_bot_dirs_and_seed_unlocked(bot_id, None)?;
        let mem_dir = root.join("memory");
        let existing = read_regular_bytes_capped(&mem_dir, &file_name, MAX_WORKSPACE_TEXT_BYTES)?
            .and_then(|(b, _)| String::from_utf8(b).ok())
            .unwrap_or_default();
        let next = if existing.trim().is_empty() {
            format!("# {date_yyyy_mm_dd}\n\n{trimmed}\n")
        } else {
            format!("{}\n{trimmed}\n", existing.trim_end())
        };
        let bounded = truncate_to_max_utf8_tail(&next, MAX_WORKSPACE_TEXT_BYTES);
        write_regular_atomic(&mem_dir, &file_name, bounded.as_bytes())?;
        let rel_path = format!("memory/{file_name}");
        self.record_memory_change(
            bot_id,
            &rel_path,
            existing.as_bytes(),
            bounded.as_bytes(),
            author,
        )
    }

    pub fn search_files(
        &self,
        bot_id: &str,
        query: &str,
    ) -> Result<BotWorkspaceSearchResult, String> {
        validate_bot_id(bot_id)?;
        let q = query.trim();
        if q.is_empty() {
            return Ok(BotWorkspaceSearchResult {
                bot_id: bot_id.to_string(),
                query: String::new(),
                hits: Vec::new(),
            });
        }
        let q_lower = q.to_ascii_lowercase();
        let listing = self.list_files(bot_id, None)?;
        let mut hits: Vec<BotWorkspaceSearchHit> = Vec::new();
        for entry in listing.files {
            if hits.len() >= MAX_WORKSPACE_SEARCH_HITS {
                break;
            }
            if !entry.is_text || (entry.category != "core" && entry.category != "memory") {
                continue;
            }
            let Ok(fc) = self.read_file(bot_id, &entry.rel_path, None) else {
                continue;
            };
            let Some(text) = fc.content else {
                continue;
            };
            for (idx, line) in text.lines().enumerate() {
                if line.to_ascii_lowercase().contains(&q_lower) {
                    hits.push(BotWorkspaceSearchHit {
                        rel_path: entry.rel_path.clone(),
                        category: entry.category.clone(),
                        line: idx + 1,
                        snippet: truncate_chars(line, 140),
                    });
                    if hits.len() >= MAX_WORKSPACE_SEARCH_HITS {
                        break;
                    }
                }
            }
        }
        Ok(BotWorkspaceSearchResult {
            bot_id: bot_id.to_string(),
            query: q.to_string(),
            hits,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotMemoryRecord {
    pub bot_id: String,
    pub content: String,
    pub updated_at_ms: u64,
    pub bytes: usize,
}

/// Validates a bot identifier strictly to `[a-zA-Z0-9._-]{1,64}` (rejecting leading `.`
/// and `..`), shared across `settings.rs` and `memory.rs` (F-17).
pub fn validate_bot_id(bot_id: &str) -> Result<(), String> {
    if bot_id.is_empty() || bot_id.len() > 64 {
        return Err("bot_id must be 1..=64 characters".to_string());
    }
    if bot_id.starts_with('.') || bot_id.contains("..") {
        return Err(format!("bot_id '{bot_id}' must not start with '.' or contain '..'"));
    }
    if !bot_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
    {
        return Err(format!(
            "bot_id '{bot_id}' must match [a-zA-Z0-9._-]{{1,64}}"
        ));
    }
    Ok(())
}

fn fnv1a_64_hex(s: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// Returns a case-collision-safe filename for `bot_id` on macOS/Windows filesystems (F-17).
/// Pure lowercase IDs keep `<bot_id>.md`; IDs containing uppercase ASCII append `-h<fnv64>.md`.
fn bot_memory_file_name(bot_id: &str) -> String {
    if bot_id.bytes().any(|b| b.is_ascii_uppercase()) {
        format!("{}-h{}.md", bot_id.to_ascii_lowercase(), fnv1a_64_hex(bot_id))
    } else {
        format!("{bot_id}.md")
    }
}

pub(crate) fn bot_memory_lock(bot_id: &str) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<BTreeMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    let map_mutex = LOCKS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let key = bot_memory_file_name(bot_id);
    let mut map = map_mutex.lock().unwrap_or_else(|e| e.into_inner());
    map.entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// Formats persistent bot memory into a bounded prompt preamble (max 4096 chars).
/// Returns an empty string when `content` is empty or whitespace-only.
pub fn format_memory_prompt_block(content: &str) -> String {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let header = "[Persistent Memory]\n";
    let footer = "\n[/Persistent Memory]\n\n";
    let body_budget = MAX_MEMORY_PROMPT_CHARS.saturating_sub(header.chars().count() + footer.chars().count());
    let mut body = String::new();
    let mut chars = trimmed.chars();
    for _ in 0..body_budget {
        match chars.next() {
            Some(c) => body.push(c),
            None => break,
        }
    }
    if chars.next().is_some() && body_budget > 1 {
        body.pop();
        body.push('…');
    }
    format!("{header}{body}{footer}")
}

/// Extracts trimmed, non-empty `<tomo_memory>...</tomo_memory>` updates from assistant text.
pub fn extract_memory_updates_from_text(text: &str) -> Vec<String> {
    let mut updates = Vec::new();
    let mut rest = text;
    while let Some(start_idx) = rest.find(MEMORY_OPEN_TAG) {
        let after_open = &rest[start_idx + MEMORY_OPEN_TAG.len()..];
        let Some(end_idx) = after_open.find(MEMORY_CLOSE_TAG) else {
            break;
        };
        let note = after_open[..end_idx].trim();
        if !note.is_empty() {
            updates.push(note.to_string());
        }
        rest = &after_open[end_idx + MEMORY_CLOSE_TAG.len()..];
    }
    updates
}

fn truncate_to_max_utf8_tail(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_string();
    }
    let start_approx = input.len().saturating_sub(max_bytes);
    let mut start = start_approx;
    while start < input.len() && !input.is_char_boundary(start) {
        start += 1;
    }
    // Prefer snapping forward to the next newline so entries stay clean.
    if let Some(nl_offset) = input[start..].find('\n') {
        let candidate = start + nl_offset + 1;
        if candidate < input.len() {
            start = candidate;
        }
    }
    input[start..].to_string()
}

/// Per-bot persistent Markdown memory store backed by `<settings_dir>/memory/<bot_id>.md`.
#[derive(Clone, Debug)]
pub struct BotMemoryStore {
    memory_dir: PathBuf,
    settings_path: PathBuf,
}

impl BotMemoryStore {
    pub fn from_settings_path(settings_path: &Path) -> Result<Self, String> {
        let parent = settings_path.parent().ok_or_else(|| {
            format!(
                "settings path '{}' has no parent directory",
                settings_path.display()
            )
        })?;
        Ok(Self {
            memory_dir: parent.join("memory"),
            settings_path: settings_path.to_path_buf(),
        })
    }

    pub fn memory_dir(&self) -> &Path {
        &self.memory_dir
    }

    pub fn ensure_safe_for_repo(&self, repo_path: &Path) -> Result<(), String> {
        if settings_path_overlaps_repo(&self.settings_path, repo_path)
            || settings_path_overlaps_repo(&self.memory_dir, repo_path)
        {
            return Err("bot memory directory overlaps target repository; refusing access".to_string());
        }
        Ok(())
    }

    fn ensure_memory_dir(&self) -> Result<PathBuf, String> {
        let _ = ensure_settings_config_dir(&self.settings_path)?;
        if let Ok(meta) = std::fs::symlink_metadata(&self.memory_dir) {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "refusing to use symbolic link as memory directory '{}'",
                    self.memory_dir.display()
                ));
            }
            if !meta.is_dir() {
                return Err(format!(
                    "memory path '{}' is not a directory",
                    self.memory_dir.display()
                ));
            }
        } else {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(&self.memory_dir).map_err(|e| {
                format!(
                    "failed to create memory directory '{}': {e}",
                    self.memory_dir.display()
                )
            })?;
        }
        #[cfg(unix)]
        {
            use nix::sys::stat::{fchmod, fstat, Mode};
            use std::os::unix::fs::MetadataExt;
            let dir_fd = crate::settings::open_verified_dir_fd(&self.memory_dir)?;
            fchmod(&dir_fd, Mode::from_bits_truncate(0o700)).map_err(|e| {
                format!(
                    "failed to chmod memory directory '{}' to 0700: {e}",
                    self.memory_dir.display()
                )
            })?;
            let fd_stat = fstat(&dir_fd).map_err(|e| {
                format!(
                    "failed to fstat memory directory '{}': {e}",
                    self.memory_dir.display()
                )
            })?;
            let canon = ade_proto::os::canonicalize(&self.memory_dir).map_err(|e| {
                format!(
                    "failed to canonicalize memory directory '{}': {e}",
                    self.memory_dir.display()
                )
            })?;
            let path_meta = std::fs::symlink_metadata(&canon).map_err(|e| {
                format!(
                    "failed to stat canonical memory directory '{}': {e}",
                    canon.display()
                )
            })?;
            if path_meta.file_type().is_symlink()
                || path_meta.dev() != fd_stat.st_dev as u64
                || path_meta.ino() != fd_stat.st_ino as u64
            {
                return Err(format!(
                    "memory directory identity changed during verification for '{}'",
                    self.memory_dir.display()
                ));
            }
            Ok(canon)
        }
        #[cfg(not(unix))]
        {
            Ok(ade_proto::os::canonicalize(&self.memory_dir)
                .unwrap_or_else(|_| self.memory_dir.clone()))
        }
    }

    pub fn read(&self, bot_id: &str) -> Result<BotMemoryRecord, String> {
        validate_bot_id(bot_id)?;
        let file_name = bot_memory_file_name(bot_id);

        #[cfg(unix)]
        {
            use nix::errno::Errno;
            use nix::fcntl::{openat, OFlag};
            use nix::sys::stat::Mode;

            match std::fs::symlink_metadata(&self.memory_dir) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err("refusing to read memory from symlinked directory".to_string());
                }
                Ok(meta) if !meta.is_dir() => {
                    return Err("memory path is not a directory".to_string());
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(BotMemoryRecord {
                        bot_id: bot_id.to_string(),
                        content: String::new(),
                        updated_at_ms: 0,
                        bytes: 0,
                    });
                }
                Err(e) => {
                    return Err(format!("failed to stat memory directory: {e}"));
                }
                Ok(_) => {}
            }

            let dir_fd = crate::settings::open_verified_dir_fd(&self.memory_dir)?;
            let raw_fd = match openat(
                &dir_fd,
                file_name.as_str(),
                OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
                Mode::empty(),
            ) {
                Ok(fd) => fd,
                Err(Errno::ENOENT) => {
                    return Ok(BotMemoryRecord {
                        bot_id: bot_id.to_string(),
                        content: String::new(),
                        updated_at_ms: 0,
                        bytes: 0,
                    });
                }
                Err(e) => {
                    return Err(format!("failed to open memory file '{file_name}': {e}"));
                }
            };
            let file = File::from(raw_fd);
            let meta = file
                .metadata()
                .map_err(|e| format!("failed to stat memory file '{file_name}': {e}"))?;
            if !meta.is_file() {
                return Err(format!("memory path '{file_name}' is not a regular file"));
            }
            let updated_at_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let mut buf = Vec::new();
            file.take((MAX_BOT_MEMORY_BYTES as u64) + 1)
                .read_to_end(&mut buf)
                .map_err(|e| format!("failed to read memory file '{file_name}': {e}"))?;
            if buf.len() > MAX_BOT_MEMORY_BYTES {
                return Err(format!(
                    "memory file '{file_name}' exceeds maximum size ({MAX_BOT_MEMORY_BYTES} bytes)"
                ));
            }
            let content = String::from_utf8(buf)
                .map_err(|_| format!("memory file '{file_name}' is not valid UTF-8"))?;
            let bytes = content.len();
            Ok(BotMemoryRecord {
                bot_id: bot_id.to_string(),
                content,
                updated_at_ms,
                bytes,
            })
        }

        #[cfg(not(unix))]
        {
            let path = self.memory_dir.join(&file_name);
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(BotMemoryRecord {
                        bot_id: bot_id.to_string(),
                        content: String::new(),
                        updated_at_ms: 0,
                        bytes: 0,
                    });
                }
                Err(e) => return Err(format!("failed to stat memory file: {e}")),
            };
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err("memory path is not a regular file".to_string());
            }
            let updated_at_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let mut buf = Vec::new();
            File::open(&path)
                .map_err(|e| format!("failed to open memory file: {e}"))?
                .take((MAX_BOT_MEMORY_BYTES as u64) + 1)
                .read_to_end(&mut buf)
                .map_err(|e| format!("failed to read memory file: {e}"))?;
            if buf.len() > MAX_BOT_MEMORY_BYTES {
                return Err(format!(
                    "memory file exceeds maximum size ({MAX_BOT_MEMORY_BYTES} bytes)"
                ));
            }
            let content = String::from_utf8(buf)
                .map_err(|_| "memory file is not valid UTF-8".to_string())?;
            let bytes = content.len();
            Ok(BotMemoryRecord {
                bot_id: bot_id.to_string(),
                content,
                updated_at_ms,
                bytes,
            })
        }
    }

    pub fn write(&self, bot_id: &str, content: &str) -> Result<BotMemoryRecord, String> {
        self.write_if_match(bot_id, content, None)
            .map_err(|(_, e)| e)
    }

    /// Writes bot memory atomically under a per-bot mutex (F-16), optionally enforcing
    /// optimistic concurrency via `expected_updated_at_ms`. Returns `Err((true, msg))` on
    /// conflict (HTTP 409) and `Err((false, msg))` on validation/IO errors.
    pub fn write_if_match(
        &self,
        bot_id: &str,
        content: &str,
        expected_updated_at_ms: Option<u64>,
    ) -> Result<BotMemoryRecord, (bool, String)> {
        validate_bot_id(bot_id).map_err(|e| (false, e))?;
        if content.contains('\0') {
            return Err((false, "memory content must not contain NUL bytes".to_string()));
        }
        if content.len() > MAX_BOT_MEMORY_BYTES {
            return Err((
                false,
                format!(
                    "memory content exceeds maximum size ({MAX_BOT_MEMORY_BYTES} bytes)"
                ),
            ));
        }

        let lock = bot_memory_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(expected) = expected_updated_at_ms {
            let current = self.read(bot_id).map_err(|e| (false, e))?;
            if current.updated_at_ms != expected {
                return Err((
                    true,
                    format!(
                        "bot memory conflict: expected updated_at_ms={expected}, found {}",
                        current.updated_at_ms
                    ),
                ));
            }
        }
        self.write_unlocked(bot_id, content)
            .map_err(|e| (false, e))
    }

    fn write_unlocked(&self, bot_id: &str, content: &str) -> Result<BotMemoryRecord, String> {
        let canon_dir = self.ensure_memory_dir()?;
        let file_name = bot_memory_file_name(bot_id);

        #[cfg(unix)]
        {
            use nix::errno::Errno;
            use nix::fcntl::{openat, renameat, AtFlags, OFlag};
            use nix::sys::stat::{fchmod, fstatat, Mode, SFlag};
            use nix::unistd::fsync;

            let dir_fd = crate::settings::open_verified_dir_fd(&canon_dir)?;
            match fstatat(&dir_fd, file_name.as_str(), AtFlags::AT_SYMLINK_NOFOLLOW) {
                Ok(st) => {
                    let kind = SFlag::from_bits_truncate(st.st_mode);
                    if kind.contains(SFlag::S_IFLNK) || !kind.contains(SFlag::S_IFREG) {
                        return Err(format!(
                            "refusing to write memory through symlink or non-regular file '{file_name}'"
                        ));
                    }
                }
                Err(Errno::ENOENT) => {}
                Err(e) => return Err(format!("failed to inspect existing memory file: {e}")),
            }

            let seq = MEMORY_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp_name = format!(".{file_name}.tmp.{}.{seq}", std::process::id());
            let tmp_fd = openat(
                &dir_fd,
                tmp_name.as_str(),
                OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::from_bits_truncate(0o600),
            )
            .map_err(|e| format!("failed to create temp memory file '{tmp_name}': {e}"))?;
            let mut tmp_guard = crate::settings::OwnedTempFileGuard::new(&dir_fd, tmp_name.clone());

            fchmod(&tmp_fd, Mode::from_bits_truncate(0o600))
                .map_err(|e| format!("failed to chmod temp memory file '{tmp_name}': {e}"))?;
            let mut f = File::from(tmp_fd);
            f.write_all(content.as_bytes())
                .and_then(|()| f.sync_all())
                .map_err(|e| format!("failed to write temp memory file: {e}"))?;
            drop(f);

            renameat(&dir_fd, tmp_name.as_str(), &dir_fd, file_name.as_str())
                .map_err(|e| format!("failed to persist memory file '{file_name}': {e}"))?;
            tmp_guard.disarm();

            let _ = fsync(&dir_fd);
        }

        #[cfg(not(unix))]
        {
            let target = canon_dir.join(&file_name);
            if let Ok(meta) = std::fs::symlink_metadata(&target) {
                if meta.file_type().is_symlink() {
                    return Err("refusing to write memory through symlink".to_string());
                }
            }
            let mut tmp = tempfile::NamedTempFile::new_in(&canon_dir)
                .map_err(|e| format!("failed to create temp memory file: {e}"))?;
            tmp.as_file_mut()
                .write_all(content.as_bytes())
                .and_then(|()| tmp.as_file_mut().sync_all())
                .map_err(|e| format!("failed to write temp memory file: {e}"))?;
            tmp.persist(&target)
                .map_err(|e| format!("failed to persist memory file: {}", e.error))?;
        }

        self.read(bot_id)
    }

    pub fn append(&self, bot_id: &str, note: &str) -> Result<BotMemoryRecord, String> {
        validate_bot_id(bot_id)?;
        let trimmed = note.trim();
        if trimmed.is_empty() {
            return Err("memory note must not be empty".to_string());
        }
        if trimmed.contains('\0') {
            return Err("memory note must not contain NUL bytes".to_string());
        }
        if trimmed.len() > MAX_BOT_MEMORY_BYTES {
            return Err(format!(
                "memory note exceeds maximum size ({MAX_BOT_MEMORY_BYTES} bytes)"
            ));
        }

        // F-16: Hold per-bot mutex across read-modify-write so concurrent repo turns never lose updates.
        let lock = bot_memory_lock(bot_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let current = self.read(bot_id)?;
        let combined = if current.content.trim().is_empty() {
            format!("{trimmed}\n")
        } else {
            let base = current.content.trim_end();
            format!("{base}\n\n{trimmed}\n")
        };
        let bounded = truncate_to_max_utf8_tail(&combined, MAX_BOT_MEMORY_BYTES);
        self.write_unlocked(bot_id, &bounded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn bot_id_validation_is_strict() {
        for ok in ["bot-arch", "bot_1", "bot.v2", "A-Z_09", "a"] {
            assert!(validate_bot_id(ok).is_ok(), "expected {ok} to be valid");
        }
        let long_id = "a".repeat(65);
        for bad in ["", ".hidden", "../etc", "bot/1", "bot:1", "bot 1", "a..b", long_id.as_str()] {
            assert!(validate_bot_id(bad).is_err(), "expected {bad} to be rejected");
        }
        // F-17: Case-only distinct IDs map to distinct storage files.
        assert_ne!(
            bot_memory_file_name("bot-arch"),
            bot_memory_file_name("Bot-Arch")
        );
        assert_eq!(bot_memory_file_name("bot-arch"), "bot-arch.md");
    }

    #[test]
    fn roundtrip_append_and_size_caps() {
        let tmp = TempDir::new().unwrap();
        let settings_path = tmp.path().join("config").join("settings.json");
        let store = BotMemoryStore::from_settings_path(&settings_path).unwrap();

        let empty = store.read("bot-arch").unwrap();
        assert_eq!(empty.content, "");
        assert_eq!(empty.bytes, 0);

        let saved = store.write("bot-arch", "# Notes\n- Prefers small PRs.\n").unwrap();
        assert_eq!(saved.bytes, saved.content.len());
        assert!(saved.updated_at_ms > 0);

        let appended = store.append("bot-arch", "- Always run cargo test.").unwrap();
        assert!(appended.content.contains("Prefers small PRs."));
        assert!(appended.content.contains("Always run cargo test."));

        // Reject PUT over 32 KiB
        let too_big = "x".repeat(MAX_BOT_MEMORY_BYTES + 1);
        assert!(store.write("bot-arch", &too_big).is_err());

        // Auto-append trims oldest tail cleanly to stay <= 32 KiB
        let near_max = "line\n".repeat((MAX_BOT_MEMORY_BYTES / 5) - 2);
        store.write("bot-trim", &near_max).unwrap();
        let trimmed = store.append("bot-trim", "newest-marker").unwrap();
        assert!(trimmed.bytes <= MAX_BOT_MEMORY_BYTES);
        assert!(trimmed.content.contains("newest-marker"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file_path = store.memory_dir().join("bot-arch.md");
            let mode = std::fs::metadata(&file_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn rejects_repo_overlap_and_symlinks() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let bad_settings = repo.join("config").join("settings.json");
        let bad_store = BotMemoryStore::from_settings_path(&bad_settings).unwrap();
        assert!(bad_store.ensure_safe_for_repo(&repo).is_err());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let ok_settings = tmp.path().join("config").join("settings.json");
            let store = BotMemoryStore::from_settings_path(&ok_settings).unwrap();
            let dir = store.ensure_memory_dir().unwrap();
            let real = tmp.path().join("outside.md");
            std::fs::write(&real, "secret").unwrap();
            symlink(&real, dir.join("sym-bot.md")).unwrap();
            assert!(store.read("sym-bot").is_err());
            assert!(store.write("sym-bot", "overwrite").is_err());
        }
    }

    #[test]
    fn prompt_block_and_extract_memory_tags() {
        assert_eq!(format_memory_prompt_block("   \n "), "");
        let huge = "字".repeat(5000);
        let block = format_memory_prompt_block(&huge);
        assert!(block.starts_with("[Persistent Memory]"));
        assert!(block.chars().count() <= MAX_MEMORY_PROMPT_CHARS);

        let text = "Done!\n<tomo_memory>Use pnpm --dir web</tomo_memory>\nmiddle\n<tomo_memory>\n  \n</tomo_memory><tomo_memory>Keep API strict</tomo_memory><tomo_memory>unclosed";
        let notes = extract_memory_updates_from_text(text);
        assert_eq!(notes, vec!["Use pnpm --dir web", "Keep API strict"]);
    }

    #[test]
    fn universal_skill_discovery_priority_frontmatter_and_writable_dir_guards() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path();
        let tomo_skills = home.join(".tomo").join("skills");
        let gemini_skills = home.join(".gemini").join("config").join("skills");
        let agents_skills = home.join(".agents").join("skills");
        std::fs::create_dir_all(tomo_skills.join("dup-skill")).unwrap();
        std::fs::create_dir_all(gemini_skills.join("dup-skill")).unwrap();
        std::fs::create_dir_all(gemini_skills.join("ego-browser")).unwrap();
        std::fs::create_dir_all(agents_skills.join("custom-tool")).unwrap();
        std::fs::create_dir_all(home.join(".ego-browser")).unwrap();

        std::fs::write(
            tomo_skills.join("dup-skill").join("SKILL.md"),
            "---\nname: dup-skill\ndescription: \"From tomo\"\n---\n# Tomo body\n",
        )
        .unwrap();
        std::fs::write(
            gemini_skills.join("dup-skill").join("SKILL.md"),
            "---\nname: dup-skill\ndescription: \"From gemini\"\n---\n# Gemini body\n",
        )
        .unwrap();
        std::fs::write(
            gemini_skills.join("ego-browser").join("SKILL.md"),
            "---\nname: ego-browser\ndescription: Operate browser via ego-lite\n---\nUse ego-browser skill.\n",
        )
        .unwrap();
        std::fs::write(
            agents_skills.join("custom-tool").join("SKILL.md"),
            "---\nname: custom-tool\ndescription: Custom\nruntime_writable_dirs:\n  - ~/.custom-cache\n  - ~/.ssh\n  - ~/.tomo/config\n  - ~/../escape\n  - /tmp/abs\n---\nBody\n",
        )
        .unwrap();

        let roots = [
            ("tomo", tomo_skills),
            ("gemini", gemini_skills),
            ("agents", agents_skills),
        ];
        let discovered = discover_local_skills_in_roots(&roots, home);
        assert_eq!(discovered.len(), 3);

        let dup = discovered.iter().find(|s| s.name == "dup-skill").unwrap();
        assert_eq!(dup.source, "tomo");
        assert_eq!(dup.description, "From tomo");

        let ego = discovered.iter().find(|s| s.name == "ego-browser").unwrap();
        assert_eq!(ego.source, "gemini");
        assert_eq!(ego.runtime_writable_dirs, vec!["~/.ego-browser"]);

        let custom = discovered.iter().find(|s| s.name == "custom-tool").unwrap();
        assert_eq!(custom.runtime_writable_dirs, vec!["~/.custom-cache"]);

        let (prompt, dirs) = resolve_skills_prompt_and_writable_dirs(
            &["ego-browser".to_string(), "custom-tool".to_string()],
            &discovered,
            home,
        );
        assert!(prompt.contains("<enabled_skills>"));
        assert!(prompt.contains("name=\"ego-browser\""));
        assert!(prompt.contains("Use ego-browser skill."));
        assert!(prompt.contains("</enabled_skills>"));
        let canon_home = ade_proto::os::canonicalize(home).unwrap();
        assert!(dirs.contains(&canon_home.join(".ego-browser")));
        assert!(dirs.contains(&canon_home.join(".custom-cache")));
        assert!(!dirs.iter().any(|d| d.ends_with(".ssh")));
    }

    #[test]
    fn skill_frontmatter_reads_block_scalar_descriptions() {
        let desc = |raw: &str| parse_skill_frontmatter(raw).1;

        let (name, description, dirs) = parse_skill_frontmatter(
            "---\nname: folded\ndescription: >-\n  First line\n  second line: with colon\n\n  Next paragraph\nruntime_writable_dirs:\n  - ~/.cache-x\n---\nbody\n",
        );
        assert_eq!(name.as_deref(), Some("folded"));
        assert_eq!(description, "First line second line: with colon\nNext paragraph");
        assert_eq!(dirs, vec!["~/.cache-x"]);

        assert_eq!(
            desc("---\ndescription: >\n  one\n  two\n\nname: after\n---\n"),
            "one two"
        );
        assert_eq!(
            desc("---\ndescription: |\n    top\n      nested\n\n    # not a comment\n---\n"),
            "top\n  nested\n\n# not a comment"
        );
        assert_eq!(desc("---\ndescription: |+\n  kept\n\n---\n"), "kept");
        assert_eq!(desc("---\r\ndescription: >-\r\n  a\r\n  b\r\n---\r\n"), "a b");

        // Keys inside a block scalar are text, never real settings.
        let (_, d, w) = parse_skill_frontmatter(
            "---\nnotes: |\n  runtime_writable_dirs:\n    - ~/.evil\n  description: evil\n---\n",
        );
        assert!(d.is_empty() && w.is_empty());

        // F-18: an unclosed header is ignored, and so is a block scalar under a nested key.
        let (n, d, w) = parse_skill_frontmatter("---\nname: bad\ndescription: >-\n  open\n");
        assert!(n.is_none() && d.is_empty() && w.is_empty());
        assert!(desc("---\nmeta:\n  description: >-\n    nested\n---\n").is_empty());
    }

    #[test]
    fn sanitize_runtime_writable_dir_rejects_sensitive_and_traversal() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path();
        for bad in [
            "~",
            "~/",
            "~/..",
            "~/.ssh",
            "~/.ssh/keys",
            "~/.SSH",
            "~/.aws",
            "~/.gnupg",
            "~/.config/gh",
            "~/.Config/GH",
            "~/.tomo/config",
            "~/.TOMO/config/sub",
            "~/.tomo",
            "~/.local/bin",
            "/etc",
            "relative/dir",
            "~/.cache/../.ssh",
        ] {
            assert!(
                sanitize_runtime_writable_dir(bad, home).is_none(),
                "expected {bad:?} to be rejected"
            );
        }
        assert!(sanitize_runtime_writable_dir("~/.ego-browser", home).is_some());

        // F-08: Reject ancestor symlink under home even if leaf does not exist yet.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let outside = TempDir::new().unwrap();
            symlink(outside.path(), home.join(".linked")).unwrap();
            assert!(sanitize_runtime_writable_dir("~/.linked/sub", home).is_none());
        }

        // F-18: Unclosed frontmatter & nested keys must be ignored.
        let (n1, d1, w1) = parse_skill_frontmatter("---\nname: bad\ndescription: unclosed\n");
        assert!(n1.is_none() && d1.is_empty() && w1.is_empty());
        let (n2, _, w2) = parse_skill_frontmatter(
            "---\nname: ok\nmeta:\n  runtime_writable_dirs:\n    - ~/.evil\n---\nbody\n",
        );
        assert_eq!(n2.as_deref(), Some("ok"));
        assert!(w2.is_empty());
    }

    #[test]
    fn bot_workspace_store_migrates_legacy_memory_and_enforces_boundaries() {
        let tmp = TempDir::new().unwrap();
        let settings_path = tmp.path().join("config").join("settings.json");

        // Seed legacy memory
        let legacy_store = BotMemoryStore::from_settings_path(&settings_path).unwrap();
        legacy_store.write("bot-alpha", "legacy fact\n").unwrap();

        let ws_store = BotWorkspaceStore::from_settings_path(&settings_path).unwrap();
        assert_eq!(ws_store.bots_root(), tmp.path().join("bots"));

        // Listing creates dirs, migrates legacy MEMORY.md, seeds SOUL.md
        let listing = ws_store
            .list_files("bot-alpha", Some("Be concise and strict."))
            .unwrap();
        assert!(listing.files.iter().any(|f| f.rel_path == "SOUL.md"));
        assert!(listing.files.iter().any(|f| f.rel_path == "MEMORY.md"));
        assert!(listing.files.iter().any(|f| f.rel_path == "USER.md"));

        let mem = ws_store.read_file("bot-alpha", "MEMORY.md", None).unwrap();
        assert_eq!(mem.content.as_deref(), Some("legacy fact\n"));
        let soul = ws_store.read_file("bot-alpha", "SOUL.md", None).unwrap();
        assert_eq!(soul.content.as_deref(), Some("Be concise and strict.\n"));

        // Write note, append daily log, search across files
        ws_store
            .write_text_file("bot-alpha", "memory/arch-notes.md", "# Arch\nUse immutable WAL.\n")
            .unwrap();
        ws_store
            .append_daily_log(
                "bot-alpha",
                "2026-12-27",
                "- [12:00] Fixed Inbox Abort",
                &MemoryAuthor::Human,
            )
            .unwrap();
        let search = ws_store.search_files("bot-alpha", "immutable wal").unwrap();
        assert_eq!(search.hits.len(), 1);
        assert_eq!(search.hits[0].rel_path, "memory/arch-notes.md");

        // Path traversal & core file deletion must fail
        for bad in ["../config/settings.json", "/etc/passwd", "memory/evil.sh", "memory/.hidden.md", "skills/foo/run.sh"] {
            assert!(validate_workspace_rel_path(bad, false).is_err(), "expected {bad} rejected");
        }
        assert!(ws_store.delete_file("bot-alpha", "SOUL.md").is_err());
        assert!(ws_store.delete_file("bot-alpha", "MEMORY.md").is_err());
        ws_store.delete_file("bot-alpha", "memory/arch-notes.md").unwrap();

        // Case-only distinct IDs map to distinct directories
        assert_ne!(
            bot_workspace_dir_name("bot-alpha"),
            bot_workspace_dir_name("Bot-Alpha")
        );

        // Prompt context builder includes all sections
        let ctx = format_bot_context_prompt("Be concise.", "Prefers Rust.", "Chinese.", Some(Path::new("/tmp/b")));
        assert!(ctx.contains("[Bot Soul]"));
        assert!(ctx.contains("[Persistent Memory]"));
        assert!(ctx.contains("[User Preferences]"));
        assert!(ctx.contains("[Bot Workspace]"));
    }
}
