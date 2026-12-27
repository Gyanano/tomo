use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
#[cfg(not(unix))]
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};

use ade_harness::{detect_installed_editors, parse_editor_spec};
use serde::{Deserialize, Serialize};
#[cfg(not(unix))]
use tempfile::NamedTempFile;
use tracing::warn;

#[cfg(unix)]
static SETTINGS_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub const ALLOWED_LANGUAGES: &[&str] = &[
    "auto", "en", "zh-CN", "zh-TW", "ja", "ko", "es", "fr", "de",
];
pub const ALLOWED_THEMES: &[&str] = &["dark", "light", "system"];
pub const ALLOWED_DRIVERS: &[&str] = &["claude", "codex", "compare", "mock"];
pub const ALLOWED_REVIEW_DRIVERS: &[&str] = &["auto", "claude", "codex", "mock"];
pub const ALLOWED_SANDBOX_TIERS: &[&str] = &["native", "local"];
pub const ALLOWED_WORKFLOW_MODES: &[&str] = &["single", "compare", "fullstack_dag"];
pub const ALLOWED_BOT_AVATARS: &[&str] = &[
    "octopus-coral",
    "jelly-violet",
    "otter-sky",
    "fox-amber",
    "owl-emerald",
];
pub const ALLOWED_BOT_DRIVERS: &[&str] = &["claude", "codex", "mock"];
pub const MAX_WORKFLOWS: usize = 20;
pub const MAX_BOTS: usize = 20;
pub const MAX_SETTINGS_BYTES: u64 = 128 * 1024;

const FORBIDDEN_VERIFY_PROGRAMS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "fish",
    "ksh",
    "csh",
    "tcsh",
    "cmd",
    "cmd.exe",
    "powershell",
    "pwsh",
    "env",
    "true",
    "false",
    ":",
    "exec",
    "xargs",
    "nohup",
    "nice",
    "timeout",
    "stdbuf",
    "echo",
    "printf",
    "cat",
    "eval",
    "command",
    "python",
    "python3",
    "ruby",
    "perl",
    "awk",
    "sed",
];

#[cfg(unix)]
struct OwnedTempFileGuard<'a> {
    dir_fd: &'a std::os::fd::OwnedFd,
    name: String,
    armed: bool,
}

#[cfg(unix)]
impl<'a> OwnedTempFileGuard<'a> {
    fn new(dir_fd: &'a std::os::fd::OwnedFd, name: String) -> Self {
        Self {
            dir_fd,
            name,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

#[cfg(unix)]
impl Drop for OwnedTempFileGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = nix::unistd::unlinkat(
                self.dir_fd,
                self.name.as_str(),
                nix::unistd::UnlinkatFlags::NoRemoveDir,
            );
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowPreset {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub builtin: bool,
    pub mode: String,
    pub driver: String,
    #[serde(default)]
    pub auto_review: bool,
    #[serde(default)]
    pub prompt_prefix: String,
    #[serde(default)]
    pub second_stage_title: String,
    #[serde(default)]
    pub second_stage_prompt_prefix: String,
    #[serde(default)]
    pub verify_program: String,
    #[serde(default)]
    pub verify_args: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotProfile {
    pub id: String,
    pub name: String,
    pub role: String,
    pub avatar: String,
    pub driver: String,
    pub sandbox_tier: String,
    #[serde(default)]
    pub persona_prompt: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub builtin: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserSettings {
    pub language: String,
    pub theme: String,
    pub editor: String,
    pub auto_open_diff: bool,
    pub default_driver: String,
    pub default_review_driver: String,
    pub default_sandbox_tier: String,
    pub max_concurrency: usize,
    pub claude_bin: String,
    pub codex_bin: String,
    pub claude_keep_user_mcp: bool,
    pub codex_keep_user_mcp: bool,
    pub auto_system_proxy: bool,
    pub http_proxy: String,
    pub https_proxy: String,
    pub all_proxy: String,
    pub no_proxy: String,
    pub default_verify_program: String,
    pub default_verify_args: Vec<String>,
    pub workflows: Vec<WorkflowPreset>,
    #[serde(default = "default_bots")]
    pub bots: Vec<BotProfile>,
}

fn default_editor_command() -> String {
    detect_installed_editors()
        .into_iter()
        .find(|e| e.available && !e.command.trim().is_empty())
        .map(|e| e.command)
        .unwrap_or_else(|| "code".to_string())
}

pub fn default_workflows() -> Vec<WorkflowPreset> {
    vec![
        WorkflowPreset {
            id: "spec-grill".to_string(),
            name: "Spec Grill".to_string(),
            description: "Audit requirements, invariants, and edge cases before making minimal changes.".to_string(),
            enabled: false,
            builtin: true,
            mode: "single".to_string(),
            driver: "claude".to_string(),
            auto_review: false,
            prompt_prefix: "Before editing code, inspect assumptions, invariants, edge cases, and failure modes, then implement the minimal clean fix.\n\n".to_string(),
            second_stage_title: String::new(),
            second_stage_prompt_prefix: String::new(),
            verify_program: String::new(),
            verify_args: Vec::new(),
        },
        WorkflowPreset {
            id: "dual-compare".to_string(),
            name: "Dual Compare".to_string(),
            description: "Run Claude and Codex side by side in isolated workspaces to compare solutions.".to_string(),
            enabled: false,
            builtin: true,
            mode: "compare".to_string(),
            driver: "compare".to_string(),
            auto_review: false,
            prompt_prefix: String::new(),
            second_stage_title: String::new(),
            second_stage_prompt_prefix: String::new(),
            verify_program: String::new(),
            verify_args: Vec::new(),
        },
        WorkflowPreset {
            id: "strict-review".to_string(),
            name: "Strict Auto-Review".to_string(),
            description: "Automatically launch an opposite-model read-only cross-review after the coding turn completes.".to_string(),
            enabled: false,
            builtin: true,
            mode: "single".to_string(),
            driver: "claude".to_string(),
            auto_review: true,
            prompt_prefix: "Implement cleanly with focused tests covering both happy and failure paths.\n\n".to_string(),
            second_stage_title: String::new(),
            second_stage_prompt_prefix: String::new(),
            verify_program: String::new(),
            verify_args: Vec::new(),
        },
        WorkflowPreset {
            id: "fullstack-dag".to_string(),
            name: "Full-Stack DAG".to_string(),
            description: "Two-stage pipeline: Backend API first, then Frontend UI auto-starts after Backend merges.".to_string(),
            enabled: false,
            builtin: true,
            mode: "fullstack_dag".to_string(),
            driver: "claude".to_string(),
            auto_review: true,
            prompt_prefix: "[Stage 1: Backend] Implement the backend API, strict validation, and tests first.\n\n".to_string(),
            second_stage_title: "Frontend integration".to_string(),
            second_stage_prompt_prefix: "[Stage 2: Frontend] Build the UI against the merged backend API contract and verify typecheck/build.\n\n".to_string(),
            verify_program: String::new(),
            verify_args: Vec::new(),
        },
        WorkflowPreset {
            id: "ui-antislop".to_string(),
            name: "UI Craft".to_string(),
            description: "Enforce crisp visual hierarchy, symmetric padding, accessible contrast, and zero generic UI slop.".to_string(),
            enabled: false,
            builtin: true,
            mode: "single".to_string(),
            driver: "claude".to_string(),
            auto_review: false,
            prompt_prefix: "Follow minimalist, high-contrast UI craft: zero decorative bloat, symmetric spacing, responsive layout, and accessible keyboard/focus states.\n\n".to_string(),
            second_stage_title: String::new(),
            second_stage_prompt_prefix: String::new(),
            verify_program: String::new(),
            verify_args: Vec::new(),
        },
    ]
}

pub fn default_bots() -> Vec<BotProfile> {
    vec![
        BotProfile {
            id: "bot-arch".to_string(),
            name: "阿克".to_string(),
            role: "架构工程师".to_string(),
            avatar: "otter-sky".to_string(),
            driver: "claude".to_string(),
            sandbox_tier: "native".to_string(),
            persona_prompt: "Focus on clean architecture, invariants, edge cases, and minimal modular changes.".to_string(),
            enabled: true,
            builtin: true,
        },
        BotProfile {
            id: "bot-codex".to_string(),
            name: "柯德".to_string(),
            role: "后端与严审官".to_string(),
            avatar: "octopus-coral".to_string(),
            driver: "codex".to_string(),
            sandbox_tier: "native".to_string(),
            persona_prompt: "Prioritize backend correctness, concurrency safety, strict validation, and rigorous code review.".to_string(),
            enabled: true,
            builtin: true,
        },
        BotProfile {
            id: "bot-ui".to_string(),
            name: "小艺".to_string(),
            role: "界面工程师".to_string(),
            avatar: "jelly-violet".to_string(),
            driver: "claude".to_string(),
            sandbox_tier: "native".to_string(),
            persona_prompt: "Craft minimalist, high-contrast, accessible UI with symmetric spacing and fluid physical motion.".to_string(),
            enabled: true,
            builtin: true,
        },
        BotProfile {
            id: "bot-mock".to_string(),
            name: "演练".to_string(),
            role: "离线助手".to_string(),
            avatar: "owl-emerald".to_string(),
            driver: "mock".to_string(),
            sandbox_tier: "native".to_string(),
            persona_prompt: "Offline mock teammate for rapid workflow rehearsals and sandbox verification.".to_string(),
            enabled: true,
            builtin: true,
        },
    ]
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            language: "auto".to_string(),
            theme: "dark".to_string(),
            editor: default_editor_command(),
            auto_open_diff: true,
            default_driver: "claude".to_string(),
            default_review_driver: "auto".to_string(),
            default_sandbox_tier: "native".to_string(),
            max_concurrency: 4,
            claude_bin: String::new(),
            codex_bin: String::new(),
            claude_keep_user_mcp: false,
            codex_keep_user_mcp: false,
            auto_system_proxy: true,
            http_proxy: String::new(),
            https_proxy: String::new(),
            all_proxy: String::new(),
            no_proxy: String::new(),
            default_verify_program: String::new(),
            default_verify_args: Vec::new(),
            workflows: default_workflows(),
            bots: default_bots(),
        }
    }
}

/// Masks userinfo credentials inside a proxy URL (`http://user:pass@host:port` -> `http://***@host:port`).
pub fn redact_proxy_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return "***".to_string();
    };
    let authority_end = rest
        .find(['/', '?', '#'])
        .unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let suffix = &rest[authority_end..];
    if let Some((_, host_port)) = authority.rsplit_once('@') {
        format!("{scheme}://***@{host_port}{suffix}")
    } else {
        trimmed.to_string()
    }
}

impl UserSettings {
    /// Returns a normalized copy with trimmed `BotProfile` text fields (`id`, `name`, `role`,
    /// `persona_prompt`) so validated and persisted data stay strictly consistent (F-10).
    pub fn normalized(&self) -> Self {
        let mut copy = self.clone();
        for bot in &mut copy.bots {
            bot.id = bot.id.trim().to_string();
            bot.name = bot.name.trim().to_string();
            bot.role = bot.role.trim().to_string();
            bot.persona_prompt = bot.persona_prompt.trim().to_string();
        }
        copy
    }

    /// Returns a redacted copy safe for unauthenticated read-only query endpoints (F-01):
    /// masks proxy URL userinfo credentials (`user:pass@`) so local unauthenticated callers
    /// can never read embedded proxy passwords.
    pub fn redacted_for_public(&self) -> Self {
        let mut copy = self.clone();
        copy.http_proxy = redact_proxy_url(&self.http_proxy);
        copy.https_proxy = redact_proxy_url(&self.https_proxy);
        copy.all_proxy = redact_proxy_url(&self.all_proxy);
        copy
    }

    /// Builds uppercase and lowercase proxy environment entries from non-empty user proxy fields.
    pub fn proxy_env_overrides(&self) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        let entries = [
            ("HTTP_PROXY", "http_proxy", self.http_proxy.trim()),
            ("HTTPS_PROXY", "https_proxy", self.https_proxy.trim()),
            ("ALL_PROXY", "all_proxy", self.all_proxy.trim()),
            ("NO_PROXY", "no_proxy", self.no_proxy.trim()),
        ];
        for (upper, lower, val) in entries {
            if !val.is_empty() {
                map.insert(upper.to_string(), val.to_string());
                map.insert(lower.to_string(), val.to_string());
            }
        }
        map
    }
}

/// Resolves the global user settings file path inside a dedicated private `config/` subdirectory
/// (`~/.tomo/config/settings.json`, honoring `TOMO_HOME` / `ADE_HOME`) so sandboxes can deny
/// read/write to the entire `config/` dir (covering both temp files during atomic save and final
/// `settings.json`) without denying `~/.tomo` as a whole (F-02).
pub fn default_settings_path() -> PathBuf {
    if let Some(p) = std::env::var_os("TOMO_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(p).join("config").join("settings.json");
    }
    if let Some(p) = std::env::var_os("ADE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(p).join("config").join("settings.json");
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home)
            .join(".tomo")
            .join("config")
            .join("settings.json");
    }
    std::env::temp_dir()
        .join("tomo-config")
        .join("settings.json")
}

/// Resolves a path lexically + canonicalizing existing prefixes (handling nonexistent leaf files
/// and `..` components) so containment checks compare canonicalized paths cleanly (F-06).
fn resolve_canonical_including_nonexistent(path: &Path) -> Option<PathBuf> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::Prefix(p) => normalized.push(p.as_os_str()),
            Component::RootDir => normalized.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if normalized.exists() {
                    if let Ok(c) = std::fs::canonicalize(&normalized) {
                        normalized = c;
                    }
                }
                if !normalized.pop() {
                    return None;
                }
            }
            Component::Normal(seg) => {
                normalized.push(seg);
                if normalized.exists() {
                    if let Ok(c) = std::fs::canonicalize(&normalized) {
                        normalized = c;
                    }
                }
            }
        }
    }
    Some(normalized)
}

/// Returns true if `settings_path` (canonicalized) falls inside or overlaps `canonical_repo`.
pub fn settings_path_overlaps_repo(settings_path: &Path, canonical_repo: &Path) -> bool {
    let repo_canon = std::fs::canonicalize(canonical_repo)
        .unwrap_or_else(|_| canonical_repo.to_path_buf());
    let Some(resolved) = resolve_canonical_including_nonexistent(settings_path) else {
        return true;
    };
    resolved.starts_with(&repo_canon) || repo_canon.starts_with(&resolved)
}

fn is_dedicated_config_dir(dir: &Path) -> bool {
    matches!(
        dir.file_name().and_then(|n| n.to_str()),
        Some("config" | "tomo-config")
    )
}

/// Returns exact literal + canonicalized paths for `settings.json` — and its dedicated private
/// parent directory when named `"config"` or `"tomo-config"` — to include in sandbox
/// `denied_read_paths` (F-02), covering BOTH the atomic-save `NamedTempFile` AND final
/// `settings.json` without ever denying `~/.tomo` as a whole.
pub fn canonical_settings_deny_paths(settings_path: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::with_capacity(4);
    let mut push_unique = |p: PathBuf| {
        if !paths.contains(&p) {
            paths.push(p);
        }
    };
    push_unique(settings_path.to_path_buf());
    if let Some(canon) = resolve_canonical_including_nonexistent(settings_path) {
        push_unique(canon);
    }
    if let Some(parent) = settings_path.parent() {
        if is_dedicated_config_dir(parent) {
            push_unique(parent.to_path_buf());
            if let Some(canon_parent) = resolve_canonical_including_nonexistent(parent) {
                push_unique(canon_parent);
            }
        }
    }
    paths
}

/// Rejects a symlinked `.tomo` base directory immediately above a dedicated `config/` dir
/// before creating directories or opening files (F-02).
fn reject_symlinked_dedicated_base(parent: &Path) -> Result<(), String> {
    if is_dedicated_config_dir(parent) {
        if let Some(base) = parent.parent() {
            if base.file_name().and_then(|n| n.to_str()) == Some(".tomo") {
                if let Ok(meta) = std::fs::symlink_metadata(base) {
                    if meta.file_type().is_symlink() {
                        return Err(format!(
                            "refusing to use symbolic link as TOMO home directory '{}'",
                            base.display()
                        ));
                    }
                    if !meta.is_dir() {
                        return Err(format!(
                            "TOMO home path '{}' is not a directory",
                            base.display()
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Eagerly creates and verifies the parent directory of `settings_path` (applying `0700`
/// permissions on Unix for dedicated `config` / `tomo-config` directories, verifying `(dev, ino)`
/// identity against the `O_NOFOLLOW` dir fd, and always refusing symbolic links). Calling this on
/// startup and before spawning any sandbox guarantees the dedicated config directory exists on disk
/// so Seatbelt always compiles `(deny file-read* (subpath "..."))` and
/// `(deny file-write* (subpath "..."))` even before the user's first `PUT /settings` (F-02).
pub fn ensure_settings_config_dir(settings_path: &Path) -> Result<PathBuf, String> {
    let parent = settings_path.parent().ok_or_else(|| {
        format!(
            "settings path '{}' has no parent directory",
            settings_path.display()
        )
    })?;
    reject_symlinked_dedicated_base(parent)?;

    if let Ok(meta) = std::fs::symlink_metadata(parent) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to use symbolic link as settings directory '{}'",
                parent.display()
            ));
        }
        if !meta.is_dir() {
            return Err(format!(
                "settings parent path '{}' is not a directory",
                parent.display()
            ));
        }
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            if is_dedicated_config_dir(parent) {
                builder.mode(0o700);
            }
            builder.create(parent).map_err(|e| {
                format!("failed to create settings dir '{}': {e}", parent.display())
            })?;
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(parent).map_err(|e| {
                format!("failed to create settings dir '{}': {e}", parent.display())
            })?;
        }
    }

    #[cfg(unix)]
    {
        use nix::sys::stat::{fchmod, fstat, Mode};
        use std::os::unix::fs::MetadataExt;
        let dir_fd = open_verified_dir_fd(parent)?;
        if is_dedicated_config_dir(parent) {
            fchmod(&dir_fd, Mode::from_bits_truncate(0o700)).map_err(|e| {
                format!(
                    "failed to chmod settings dir '{}' to 0700: {e}",
                    parent.display()
                )
            })?;
        }
        let fd_stat = fstat(&dir_fd).map_err(|e| {
            format!(
                "failed to fstat verified settings dir '{}': {e}",
                parent.display()
            )
        })?;
        let canon = std::fs::canonicalize(parent).map_err(|e| {
            format!(
                "failed to canonicalize settings dir '{}': {e}",
                parent.display()
            )
        })?;
        let path_meta = std::fs::symlink_metadata(&canon).map_err(|e| {
            format!(
                "failed to stat canonical settings dir '{}': {e}",
                canon.display()
            )
        })?;
        if path_meta.file_type().is_symlink()
            || path_meta.dev() != fd_stat.st_dev as u64
            || path_meta.ino() != fd_stat.st_ino as u64
        {
            return Err(format!(
                "settings directory identity changed during verification for '{}'",
                parent.display()
            ));
        }
        Ok(canon)
    }
    #[cfg(not(unix))]
    {
        verify_non_symlink_dir(parent)?;
        Ok(std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf()))
    }
}

fn find_on_absolute_path(name: &str) -> Option<PathBuf> {
    let path_os = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_os) {
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn is_forbidden_verify_basename(path: &Path) -> bool {
    let Some(base) = path.file_name().and_then(|n| n.to_str()) else {
        return true;
    };
    let lower = base.to_ascii_lowercase();
    FORBIDDEN_VERIFY_PROGRAMS.contains(&lower.as_str())
}

/// Shared strict validator for verification executables (F-01 / F-05):
/// forbids empty names, candidate-relative paths, control characters, shells, trampolines,
/// no-op/shell-equivalent interpreters, and symlinks resolving to forbidden basenames.
pub fn validate_verify_program(program: &str) -> Result<(), String> {
    let prog = program.trim();
    if prog.is_empty() {
        return Err("verify_recipe.program must not be empty".to_string());
    }
    if prog.chars().any(|c| c.is_control() || c == '\0') {
        return Err("verify_recipe.program contains invalid control characters".to_string());
    }
    let prog_path = Path::new(prog);
    if !prog_path.is_absolute() && (prog.contains('/') || prog.contains('\\')) {
        return Err(format!(
            "verify_recipe.program '{prog}' must be an absolute host path or bare PATH executable (candidate-relative paths forbidden)"
        ));
    }
    if is_forbidden_verify_basename(prog_path) {
        return Err(format!(
            "verify_recipe.program '{prog}' is forbidden (no shells, trampolines, interpreters, or no-op commands)"
        ));
    }
    // F-05: Also inspect canonical symlink target when absolute or present on PATH.
    let candidate = if prog_path.is_absolute() {
        Some(prog_path.to_path_buf())
    } else {
        find_on_absolute_path(prog)
    };
    if let Some(cand) = candidate {
        if let Ok(resolved) = std::fs::canonicalize(&cand) {
            if is_forbidden_verify_basename(&resolved) {
                return Err(format!(
                    "verify_recipe.program '{prog}' resolves via symlink to forbidden executable '{}'",
                    resolved.display()
                ));
            }
        }
    }
    Ok(())
}

fn has_shell_metachars(val: &str) -> bool {
    val.chars().any(|c| {
        matches!(c, ';' | '|' | '&' | '$' | '`' | '\n' | '\r' | '\0') || c.is_control()
    })
}

fn validate_driver_bin_field(field: &str, raw: &str) -> Result<(), String> {
    if raw.is_empty() {
        return Ok(());
    }
    if raw != raw.trim() || raw.trim().is_empty() {
        return Err(format!(
            "{field} must not have leading or trailing whitespace"
        ));
    }
    if has_shell_metachars(raw) {
        return Err(format!(
            "{field} contains forbidden shell metacharacters or control characters"
        ));
    }
    let p = Path::new(raw);
    if !p.is_absolute() && (raw.contains('/') || raw.contains('\\')) {
        return Err(format!(
            "{field} '{raw}' must be an absolute host path or bare PATH executable name"
        ));
    }
    Ok(())
}

fn validate_proxy_url(field: &str, raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if raw.chars().any(|c| c.is_control() || c == '\0')
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!(
            "{field} must not contain whitespace or control characters"
        ));
    }
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .or_else(|| trimmed.strip_prefix("socks5://"))
        .or_else(|| trimmed.strip_prefix("socks5h://"))
        .ok_or_else(|| {
            format!(
                "{field} must start with http://, https://, socks5://, or socks5h://"
            )
        })?;
    if rest.is_empty() {
        return Err(format!("{field} must include a host after the scheme"));
    }
    Ok(())
}

pub fn validate_settings(
    settings: &UserSettings,
    recipe_validator: impl Fn(&str) -> Result<(), String>,
) -> Result<(), String> {
    if !ALLOWED_LANGUAGES.contains(&settings.language.as_str()) {
        return Err(format!(
            "invalid language '{}' (expected one of: {})",
            settings.language,
            ALLOWED_LANGUAGES.join(", ")
        ));
    }
    if !ALLOWED_THEMES.contains(&settings.theme.as_str()) {
        return Err(format!(
            "invalid theme '{}' (expected dark, light, or system)",
            settings.theme
        ));
    }
    if !ALLOWED_DRIVERS.contains(&settings.default_driver.as_str()) {
        return Err(format!(
            "invalid default_driver '{}' (expected claude, codex, compare, or mock)",
            settings.default_driver
        ));
    }
    if !ALLOWED_REVIEW_DRIVERS.contains(&settings.default_review_driver.as_str()) {
        return Err(format!(
            "invalid default_review_driver '{}' (expected auto, claude, codex, or mock)",
            settings.default_review_driver
        ));
    }
    if !ALLOWED_SANDBOX_TIERS.contains(&settings.default_sandbox_tier.as_str()) {
        return Err(format!(
            "invalid default_sandbox_tier '{}' (expected native or local)",
            settings.default_sandbox_tier
        ));
    }
    if !(1..=8).contains(&settings.max_concurrency) {
        return Err(format!(
            "invalid max_concurrency {} (expected 1..=8)",
            settings.max_concurrency
        ));
    }

    // F-10: Validate non-empty editor strictly via shared ade_harness::parse_editor_spec.
    if !settings.editor.is_empty() {
        parse_editor_spec(&settings.editor).map_err(|e| format!("editor: {e}"))?;
    }
    validate_driver_bin_field("claude_bin", &settings.claude_bin)?;
    validate_driver_bin_field("codex_bin", &settings.codex_bin)?;

    validate_proxy_url("http_proxy", &settings.http_proxy)?;
    validate_proxy_url("https_proxy", &settings.https_proxy)?;
    validate_proxy_url("all_proxy", &settings.all_proxy)?;
    if settings.no_proxy.chars().any(|c| c.is_control() || c == '\0') {
        return Err("no_proxy must not contain control characters".to_string());
    }

    if !settings.default_verify_program.trim().is_empty() {
        recipe_validator(settings.default_verify_program.trim())?;
    }
    for arg in &settings.default_verify_args {
        if arg.contains('\0') {
            return Err("default_verify_args must not contain NUL bytes".to_string());
        }
    }

    if settings.workflows.len() > MAX_WORKFLOWS {
        return Err(format!(
            "too many workflows ({}); maximum allowed is {MAX_WORKFLOWS}",
            settings.workflows.len()
        ));
    }

    let mut seen_ids = BTreeSet::new();
    for wf in &settings.workflows {
        let id = wf.id.trim();
        if id.is_empty() || id.len() > 64 {
            return Err("workflow id must be 1..=64 characters".to_string());
        }
        if id.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(format!("workflow id '{id}' contains invalid characters"));
        }
        if !seen_ids.insert(id.to_string()) {
            return Err(format!("duplicate workflow id '{id}'"));
        }
        let name = wf.name.trim();
        if name.is_empty() || name.len() > 120 {
            return Err(format!("workflow '{id}' name must be 1..=120 characters"));
        }
        if !ALLOWED_WORKFLOW_MODES.contains(&wf.mode.as_str()) {
            return Err(format!(
                "workflow '{id}' has invalid mode '{}' (expected single, compare, or fullstack_dag)",
                wf.mode
            ));
        }
        if !ALLOWED_DRIVERS.contains(&wf.driver.as_str()) {
            return Err(format!(
                "workflow '{id}' has invalid driver '{}' (expected claude, codex, compare, or mock)",
                wf.driver
            ));
        }
        if !wf.verify_program.trim().is_empty() {
            recipe_validator(wf.verify_program.trim())
                .map_err(|e| format!("workflow '{id}': {e}"))?;
        }
        for arg in &wf.verify_args {
            if arg.contains('\0') {
                return Err(format!("workflow '{id}' verify_args contains NUL byte"));
            }
        }
    }

    if settings.bots.len() > MAX_BOTS {
        return Err(format!(
            "too many bots ({}); maximum allowed is {MAX_BOTS}",
            settings.bots.len()
        ));
    }

    let mut seen_bot_ids = BTreeSet::new();
    for bot in &settings.bots {
        if bot.id != bot.id.trim() {
            return Err(format!(
                "bot id '{}' must not have leading or trailing whitespace",
                bot.id
            ));
        }
        let id = bot.id.as_str();
        if id.is_empty() || id.len() > 64 {
            return Err("bot id must be 1..=64 characters".to_string());
        }
        if id.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(format!("bot id '{id}' contains invalid characters"));
        }
        if !seen_bot_ids.insert(id.to_string()) {
            return Err(format!("duplicate bot id '{id}'"));
        }
        let name = bot.name.trim();
        if name.is_empty() || name.len() > 80 {
            return Err(format!("bot '{id}' name must be 1..=80 characters"));
        }
        if name.chars().any(|c| c.is_control()) {
            return Err(format!("bot '{id}' name contains control characters"));
        }
        let role = bot.role.trim();
        if role.len() > 120 || role.chars().any(|c| c.is_control()) {
            return Err(format!(
                "bot '{id}' role must be <= 120 characters without control characters"
            ));
        }
        if !ALLOWED_BOT_AVATARS.contains(&bot.avatar.as_str()) {
            return Err(format!(
                "bot '{id}' has invalid avatar '{}' (expected one of: {})",
                bot.avatar,
                ALLOWED_BOT_AVATARS.join(", ")
            ));
        }
        if !ALLOWED_BOT_DRIVERS.contains(&bot.driver.as_str()) {
            return Err(format!(
                "bot '{id}' has invalid driver '{}' (expected claude, codex, or mock)",
                bot.driver
            ));
        }
        if !ALLOWED_SANDBOX_TIERS.contains(&bot.sandbox_tier.as_str()) {
            return Err(format!(
                "bot '{id}' has invalid sandbox_tier '{}' (expected native or local)",
                bot.sandbox_tier
            ));
        }
        let persona = bot.persona_prompt.trim();
        if persona.contains('\0') || persona.len() > 8192 {
            return Err(format!(
                "bot '{id}' persona_prompt must be <= 8192 bytes without NUL bytes"
            ));
        }
    }

    // F-09: Enforce consistent serialized byte budget for both PUT and load.
    let encoded_len = serde_json::to_vec(settings)
        .map_err(|e| format!("failed to serialize settings: {e}"))?
        .len() as u64;
    if encoded_len > MAX_SETTINGS_BYTES {
        return Err(format!(
            "settings payload too large ({encoded_len} bytes; maximum is {MAX_SETTINGS_BYTES} bytes)"
        ));
    }

    Ok(())
}

/// Safely reads `UserSettings` from `path` using a verified `O_NOFOLLOW | O_DIRECTORY` dirfd
/// and relative `openat(dir_fd, file_name, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)` on
/// Unix, verifying a regular file on the opened fd and capping reads at `MAX_SETTINGS_BYTES`
/// (F-02 / F-06 / F-09). Falls back cleanly to `UserSettings::default()` on missing/invalid files.
pub fn load_settings(path: &Path) -> UserSettings {
    let Some(parent) = path.parent() else {
        warn!(path = %path.display(), "settings path has no parent directory; falling back to defaults");
        return UserSettings::default();
    };
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        warn!(path = %path.display(), "settings path has invalid file name; falling back to defaults");
        return UserSettings::default();
    };

    if is_dedicated_config_dir(parent) {
        if let Err(err) = ensure_settings_config_dir(path) {
            warn!(
                path = %path.display(),
                error = %err,
                "failed to ensure private settings config directory; falling back to defaults"
            );
            return UserSettings::default();
        }
    } else if let Err(err) = reject_symlinked_dedicated_base(parent) {
        warn!(path = %path.display(), error = %err, "settings parent base rejected; falling back to defaults");
        return UserSettings::default();
    }

    #[cfg(unix)]
    let file = {
        use nix::errno::Errno;
        use nix::fcntl::{openat, OFlag};
        use nix::sys::stat::Mode;

        match std::fs::symlink_metadata(parent) {
            Ok(meta) if meta.file_type().is_symlink() => {
                warn!(
                    path = %path.display(),
                    "refusing to read settings from symlinked parent directory; falling back to defaults"
                );
                return UserSettings::default();
            }
            Ok(meta) if !meta.is_dir() => {
                warn!(
                    path = %path.display(),
                    "settings parent path is not a directory; falling back to defaults"
                );
                return UserSettings::default();
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return UserSettings::default();
            }
            Err(err) => {
                warn!(
                    path = %path.display(),
                    error = %err,
                    "failed to stat settings parent directory; falling back to defaults"
                );
                return UserSettings::default();
            }
            Ok(_) => {}
        }

        let dir_fd = match open_verified_dir_fd(parent) {
            Ok(fd) => fd,
            Err(err) => {
                warn!(
                    path = %path.display(),
                    error = %err,
                    "settings parent directory failed dirfd verification; falling back to defaults"
                );
                return UserSettings::default();
            }
        };

        match openat(
            &dir_fd,
            file_name,
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => File::from(fd),
            Err(Errno::ENOENT) => return UserSettings::default(),
            Err(err) => {
                warn!(
                    path = %path.display(),
                    error = %err,
                    "failed to safely open settings file via dirfd openat; falling back to defaults"
                );
                return UserSettings::default();
            }
        }
    };

    #[cfg(not(unix))]
    let file = {
        let _ = file_name;
        if parent.exists() || std::fs::symlink_metadata(parent).is_ok() {
            if let Err(err) = verify_non_symlink_dir(parent) {
                warn!(
                    path = %path.display(),
                    error = %err,
                    "settings parent directory failed non-symlink verification; falling back to defaults"
                );
                return UserSettings::default();
            }
        }
        match OpenOptions::new().read(true).open(path) {
            Ok(f) => f,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return UserSettings::default();
            }
            Err(err) => {
                warn!(
                    path = %path.display(),
                    error = %err,
                    "failed to safely open settings file; falling back to defaults"
                );
                return UserSettings::default();
            }
        }
    };

    match file.metadata() {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => {
            warn!(
                path = %path.display(),
                "settings path is not a regular file; falling back to defaults"
            );
            return UserSettings::default();
        }
        Err(err) => {
            warn!(
                path = %path.display(),
                error = %err,
                "failed to stat opened settings fd; falling back to defaults"
            );
            return UserSettings::default();
        }
    }

    let mut buf = Vec::new();
    let read_res = file.take(MAX_SETTINGS_BYTES + 1).read_to_end(&mut buf);
    if let Err(err) = read_res {
        warn!(
            path = %path.display(),
            error = %err,
            "failed to read settings file; falling back to defaults"
        );
        return UserSettings::default();
    }
    if (buf.len() as u64) > MAX_SETTINGS_BYTES {
        warn!(
            path = %path.display(),
            max_bytes = MAX_SETTINGS_BYTES,
            "settings file exceeds maximum allowed size; falling back to defaults"
        );
        return UserSettings::default();
    }

    let parsed: UserSettings = match serde_json::from_slice(&buf) {
        Ok(s) => s,
        Err(err) => {
            warn!(
                path = %path.display(),
                error = %err,
                "failed to parse settings JSON; falling back to defaults"
            );
            return UserSettings::default();
        }
    };
    let normalized = parsed.normalized();
    if let Err(err) = validate_settings(&normalized, validate_verify_program) {
        warn!(
            path = %path.display(),
            error = %err,
            "loaded settings failed validation; falling back to defaults"
        );
        return UserSettings::default();
    }
    normalized
}

#[cfg(unix)]
fn open_verified_dir_fd(dir: &Path) -> Result<std::os::fd::OwnedFd, String> {
    use nix::fcntl::{open, openat, OFlag};
    use nix::sys::stat::{fstat, Mode, SFlag};

    // F-02: Step-wise O_NOFOLLOW traversal without pre-open path re-resolution so neither
    // `.tomo` nor its dedicated `config/` leaf can be swapped via symlinks between checks.
    let dir_fd = if is_dedicated_config_dir(dir) {
        if let (Some(base), Some(leaf)) = (dir.parent(), dir.file_name()) {
            if base.file_name().and_then(|n| n.to_str()) == Some(".tomo") {
                let base_fd = open(
                    base,
                    OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|e| {
                    format!(
                        "refusing symlinked or invalid TOMO home directory '{}': {e}",
                        base.display()
                    )
                })?;
                let base_stat = fstat(&base_fd).map_err(|e| {
                    format!(
                        "failed to fstat TOMO home directory '{}': {e}",
                        base.display()
                    )
                })?;
                if !SFlag::from_bits_truncate(base_stat.st_mode).contains(SFlag::S_IFDIR) {
                    return Err(format!(
                        "TOMO home path '{}' is not a directory",
                        base.display()
                    ));
                }
                openat(
                    &base_fd,
                    leaf,
                    OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|e| {
                    format!(
                        "refusing symlinked or invalid config directory '{}': {e}",
                        dir.display()
                    )
                })?
            } else {
                open(
                    dir,
                    OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|e| {
                    format!(
                        "failed to open verified settings parent directory '{}': {e}",
                        dir.display()
                    )
                })?
            }
        } else {
            open(
                dir,
                OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(|e| {
                format!(
                    "failed to open verified settings parent directory '{}': {e}",
                    dir.display()
                )
            })?
        }
    } else {
        open(
            dir,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| {
            format!(
                "failed to open verified settings parent directory '{}': {e}",
                dir.display()
            )
        })?
    };

    let fd_stat = fstat(&dir_fd).map_err(|e| {
        format!(
            "failed to fstat settings parent directory '{}': {e}",
            dir.display()
        )
    })?;
    if !SFlag::from_bits_truncate(fd_stat.st_mode).contains(SFlag::S_IFDIR) {
        return Err(format!(
            "settings parent path '{}' is not a directory",
            dir.display()
        ));
    }
    Ok(dir_fd)
}

#[cfg(not(unix))]
fn verify_non_symlink_dir(dir: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(dir).map_err(|e| {
        format!(
            "failed to stat settings parent directory '{}': {e}",
            dir.display()
        )
    })?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "refusing to use symbolic link as settings directory '{}'",
            dir.display()
        ));
    }
    if !meta.is_dir() {
        return Err(format!(
            "settings parent path '{}' is not a directory",
            dir.display()
        ));
    }
    Ok(())
}

/// Distinguishes full durable persistence from a post-rename parent-directory `sync_all()` error
/// so callers never leave disk and in-memory settings out of sync (F-17).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveSettingsOutcome {
    Saved,
    SavedWithoutDirSync(String),
}

/// Atomically persists `UserSettings` to `path` (F-02 / F-06 / F-08 / F-09 / F-10 / F-17 / F-18):
/// normalizes text fields, verifies parent directory via `O_NOFOLLOW | O_DIRECTORY` dirfd, binds
/// target check (`fstatat`), temp creation (`openat(O_CREAT | O_EXCL | O_NOFOLLOW, 0600)`),
/// `fchmod(0600)`, `renameat`, and `fsync(dir_fd)` directly to the verified `dir_fd` with zero
/// post-rename path-based `chmod` — returning `Ok(SaveSettingsOutcome::SavedWithoutDirSync(_))`
/// if only the post-rename directory sync fails after disk already reflects the new file.
pub fn save_settings_atomic_detailed(
    path: &Path,
    settings: &UserSettings,
) -> Result<SaveSettingsOutcome, String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("settings path '{}' has no parent directory", path.display()))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && *n != "." && *n != ".." && !n.contains('/') && !n.contains('\\'))
        .ok_or_else(|| format!("settings path '{}' has invalid filename", path.display()))?;

    let normalized = settings.normalized();
    let mut payload = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("failed to serialize settings: {e}"))?;
    payload.push('\n');
    if (payload.len() as u64) > MAX_SETTINGS_BYTES {
        return Err(format!(
            "serialized settings exceed maximum size ({MAX_SETTINGS_BYTES} bytes)"
        ));
    }

    let canon_dir = ensure_settings_config_dir(path)?;

    #[cfg(unix)]
    {
        use nix::errno::Errno;
        use nix::fcntl::{openat, renameat, AtFlags, OFlag};
        use nix::sys::stat::{fchmod, fstatat, Mode, SFlag};
        use nix::unistd::fsync;

        let dir_fd = open_verified_dir_fd(&canon_dir)?;
        if is_dedicated_config_dir(parent) {
            fchmod(&dir_fd, Mode::from_bits_truncate(0o700)).map_err(|e| {
                format!(
                    "failed to chmod settings dir '{}' to 0700: {e}",
                    canon_dir.display()
                )
            })?;
        }

        // Refuse to overwrite an existing symlink or non-regular target relative to dir_fd.
        match fstatat(&dir_fd, file_name, AtFlags::AT_SYMLINK_NOFOLLOW) {
            Ok(st) => {
                let kind = SFlag::from_bits_truncate(st.st_mode);
                if kind.contains(SFlag::S_IFLNK) || !kind.contains(SFlag::S_IFREG) {
                    return Err(format!(
                        "refusing to write settings through symbolic link or non-regular file '{}'",
                        path.display()
                    ));
                }
            }
            Err(Errno::ENOENT) => {}
            Err(e) => {
                return Err(format!(
                    "failed to inspect existing settings file '{}': {e}",
                    path.display()
                ));
            }
        }

        let seq = SETTINGS_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(".{file_name}.tmp.{}.{seq}", std::process::id());

        let tmp_fd = openat(
            &dir_fd,
            tmp_name.as_str(),
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::from_bits_truncate(0o600),
        )
        .map_err(|e| {
            format!(
                "failed to create temp settings file '{tmp_name}' in '{}': {e}",
                canon_dir.display()
            )
        })?;
        let mut tmp_guard = OwnedTempFileGuard::new(&dir_fd, tmp_name.clone());

        fchmod(&tmp_fd, Mode::from_bits_truncate(0o600))
            .map_err(|e| format!("failed to chmod temp settings file '{tmp_name}': {e}"))?;

        let mut tmp_file = File::from(tmp_fd);
        tmp_file
            .write_all(payload.as_bytes())
            .map_err(|e| format!("failed to write temp settings file: {e}"))?;
        tmp_file
            .sync_all()
            .map_err(|e| format!("failed to sync temp settings file: {e}"))?;
        drop(tmp_file);

        // Atomic dirfd-relative rename — zero post-rename path-based chmod!
        renameat(&dir_fd, tmp_name.as_str(), &dir_fd, file_name).map_err(|e| {
            format!(
                "failed to persist settings to '{}': {e}",
                path.display()
            )
        })?;
        tmp_guard.disarm();

        // F-08 & F-17 & F-18: Durably flush parent directory entry on Unix after atomic rename;
        // since renameat() already succeeded on disk, surface sync failure as SavedWithoutDirSync.
        if let Err(e) = fsync(&dir_fd) {
            return Ok(SaveSettingsOutcome::SavedWithoutDirSync(format!(
                "failed to sync parent directory '{}' after persist: {e}",
                canon_dir.display()
            )));
        }
        Ok(SaveSettingsOutcome::Saved)
    }

    #[cfg(not(unix))]
    {
        let _ = (parent, file_name);
        verify_non_symlink_dir(&canon_dir)?;
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "refusing to write settings through symbolic link '{}'",
                    path.display()
                ));
            }
        }
        let mut tmp = NamedTempFile::new_in(&canon_dir).map_err(|e| {
            format!(
                "failed to create temp settings file in '{}': {e}",
                canon_dir.display()
            )
        })?;
        tmp.as_file_mut()
            .write_all(payload.as_bytes())
            .map_err(|e| format!("failed to write temp settings file: {e}"))?;
        tmp.as_file_mut()
            .sync_all()
            .map_err(|e| format!("failed to sync temp settings file: {e}"))?;
        tmp.persist(path).map_err(|e| {
            format!(
                "failed to persist settings to '{}': {}",
                path.display(),
                e.error
            )
        })?;
        Ok(SaveSettingsOutcome::Saved)
    }
}

/// Convenience wrapper over [`save_settings_atomic_detailed`] returning `Result<(), String>`.
pub fn save_settings_atomic(path: &Path, settings: &UserSettings) -> Result<(), String> {
    match save_settings_atomic_detailed(path, settings)? {
        SaveSettingsOutcome::Saved => Ok(()),
        SaveSettingsOutcome::SavedWithoutDirSync(msg) => Err(msg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn default_settings_are_valid_and_seed_five_builtins() {
        let s = UserSettings::default();
        assert_eq!(s.language, "auto");
        assert_eq!(s.theme, "dark");
        assert!(s.auto_open_diff);
        assert_eq!(s.default_driver, "claude");
        assert_eq!(s.default_review_driver, "auto");
        assert_eq!(s.default_sandbox_tier, "native");
        assert_eq!(s.max_concurrency, 4);
        assert!(s.auto_system_proxy);
        assert_eq!(s.workflows.len(), 5);
        let ids: Vec<&str> = s.workflows.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "spec-grill",
                "dual-compare",
                "strict-review",
                "fullstack-dag",
                "ui-antislop"
            ]
        );
        assert_eq!(s.workflows[1].mode, "compare");
        assert!(s.workflows[2].auto_review);
        assert_eq!(s.workflows[3].mode, "fullstack_dag");
        assert_eq!(s.bots.len(), 4);
        let bot_ids: Vec<&str> = s.bots.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(
            bot_ids,
            vec!["bot-arch", "bot-codex", "bot-ui", "bot-mock"]
        );
        validate_settings(&s, validate_verify_program).expect("defaults must validate");
    }

    #[test]
    fn save_atomic_and_load_roundtrip_and_fallback() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("nested").join("settings.json");

        // F-02: canonical_settings_deny_paths includes `config/` parent dir when named "config"
        // (covering temp files during atomic save), without ever denying ~/.tomo as a whole!
        let cfg_path = tmp.path().join("config").join("settings.json");
        let deny = canonical_settings_deny_paths(&cfg_path);
        assert!(deny.contains(&cfg_path));
        assert!(deny.contains(&tmp.path().join("config")));
        assert!(!deny.contains(&tmp.path().to_path_buf()));

        // Missing file -> default
        let missing = load_settings(&path);
        assert_eq!(missing.language, "auto");

        let custom = UserSettings {
            language: "zh-CN".to_string(),
            theme: "light".to_string(),
            max_concurrency: 6,
            http_proxy: "http://alice:s3cr3t@127.0.0.1:7890".to_string(),
            no_proxy: "localhost,127.0.0.1".to_string(),
            ..Default::default()
        };
        save_settings_atomic(&path, &custom).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "settings.json must be chmod 0600");
        }

        let reloaded = load_settings(&path);
        assert_eq!(reloaded, custom);

        // F-10: Normalized bot fields (trimmed name/role/persona_prompt) are persisted cleanly.
        let mut unnormalized = custom.clone();
        unnormalized.bots[0].name = "  阿克  ".to_string();
        unnormalized.bots[0].role = "  架构工程师  ".to_string();
        unnormalized.bots[0].persona_prompt = "  Keep changes minimal.  ".to_string();
        save_settings_atomic(&path, &unnormalized).unwrap();
        let reloaded_norm = load_settings(&path);
        assert_eq!(reloaded_norm.bots[0].name, "阿克");
        assert_eq!(reloaded_norm.bots[0].role, "架构工程师");
        assert_eq!(reloaded_norm.bots[0].persona_prompt, "Keep changes minimal.");
        // Restore custom for remaining assertions
        save_settings_atomic(&path, &custom).unwrap();

        // F-01: Public redaction masks proxy userinfo while preserving host:port
        let public = reloaded.redacted_for_public();
        assert_eq!(public.http_proxy, "http://***@127.0.0.1:7890");
        assert!(!public.http_proxy.contains("s3cr3t"));

        let proxy_map = reloaded.proxy_env_overrides();
        assert_eq!(
            proxy_map.get("HTTP_PROXY").map(String::as_str),
            Some("http://alice:s3cr3t@127.0.0.1:7890")
        );
        assert_eq!(
            proxy_map.get("http_proxy").map(String::as_str),
            Some("http://alice:s3cr3t@127.0.0.1:7890")
        );
        assert_eq!(
            proxy_map.get("NO_PROXY").map(String::as_str),
            Some("localhost,127.0.0.1")
        );
        assert_eq!(
            proxy_map.get("no_proxy").map(String::as_str),
            Some("localhost,127.0.0.1")
        );
        assert!(!proxy_map.contains_key("HTTPS_PROXY"));

        // Corrupt JSON -> warns and falls back cleanly to default
        std::fs::write(&path, "{not-valid-json").unwrap();
        let fallback = load_settings(&path);
        assert_eq!(fallback.language, "auto");

        // F-09: Oversized file -> rejected and falls back cleanly to default
        let huge = format!("{{\"language\":\"zh-CN\",\"http_proxy\":\"{}\"}}", "a".repeat((MAX_SETTINGS_BYTES as usize) + 64));
        std::fs::write(&path, huge).unwrap();
        let fallback_huge = load_settings(&path);
        assert_eq!(fallback_huge.language, "auto");
    }

    #[cfg(unix)]
    #[test]
    fn load_and_save_refuse_symlinks_and_verify_rejects_symlinked_shell() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().unwrap();
        let real_file = tmp.path().join("real-settings.json");
        let custom = UserSettings {
            language: "ja".to_string(),
            ..Default::default()
        };
        save_settings_atomic(&real_file, &custom).unwrap();

        // Symlinked settings file: load MUST refuse (returns default) & save MUST error
        let sym_file = tmp.path().join("sym-settings.json");
        symlink(&real_file, &sym_file).unwrap();
        assert_eq!(load_settings(&sym_file).language, "auto");
        assert!(save_settings_atomic(&sym_file, &custom).is_err());

        // Symlinked parent dir: save MUST error
        let real_dir = tmp.path().join("real-dir");
        std::fs::create_dir_all(&real_dir).unwrap();
        let sym_dir = tmp.path().join("sym-dir");
        symlink(&real_dir, &sym_dir).unwrap();
        assert!(save_settings_atomic(&sym_dir.join("settings.json"), &custom).is_err());

        // F-05: Symlink pointing to /bin/sh MUST be rejected by validate_verify_program
        let fake_runner = tmp.path().join("my-custom-runner");
        symlink("/bin/sh", &fake_runner).unwrap();
        assert!(validate_verify_program(fake_runner.to_str().unwrap()).is_err());
    }

    #[test]
    fn validation_rejects_bad_inputs() {
        for bad_prog in ["/bin/sh", "./verify", "echo", "python3", "perl", "awk", "sed"] {
            let s = UserSettings {
                default_verify_program: bad_prog.to_string(),
                ..Default::default()
            };
            assert!(
                validate_settings(&s, validate_verify_program).is_err(),
                "expected '{bad_prog}' to be rejected"
            );
        }
        for good_prog in ["cargo", "node", "pnpm", "npm", "pytest", "go", "rustc", "test"] {
            let s = UserSettings {
                default_verify_program: good_prog.to_string(),
                ..Default::default()
            };
            assert!(
                validate_settings(&s, validate_verify_program).is_ok(),
                "expected '{good_prog}' to be allowed"
            );
        }

        for bad_editor in ["app:../Evil", "app:-n", " code", "code\n"] {
            let s = UserSettings {
                editor: bad_editor.to_string(),
                ..Default::default()
            };
            assert!(
                validate_settings(&s, validate_verify_program).is_err(),
                "expected editor '{bad_editor}' to be rejected"
            );
        }

        for bad_bin in ["/usr/bin/claude;rm -rf /", "./claude", "bin/claude", " claude"] {
            let s = UserSettings {
                claude_bin: bad_bin.to_string(),
                ..Default::default()
            };
            assert!(
                validate_settings(&s, validate_verify_program).is_err(),
                "expected claude_bin '{bad_bin}' to be rejected"
            );
        }

        let s = UserSettings {
            http_proxy: "ftp://127.0.0.1:8080".to_string(),
            ..Default::default()
        };
        assert!(validate_settings(&s, validate_verify_program).is_err());

        let s = UserSettings {
            max_concurrency: 0,
            ..Default::default()
        };
        assert!(validate_settings(&s, validate_verify_program).is_err());

        let s = UserSettings {
            max_concurrency: 9,
            ..Default::default()
        };
        assert!(validate_settings(&s, validate_verify_program).is_err());

        // BotProfile validation
        let mut bad_avatar = UserSettings::default();
        bad_avatar.bots[0].avatar = "alien-neon".to_string();
        assert!(validate_settings(&bad_avatar, validate_verify_program).is_err());

        let mut bad_driver = UserSettings::default();
        bad_driver.bots[0].driver = "compare".to_string();
        assert!(validate_settings(&bad_driver, validate_verify_program).is_err());

        let mut bad_tier = UserSettings::default();
        bad_tier.bots[0].sandbox_tier = "container".to_string();
        assert!(validate_settings(&bad_tier, validate_verify_program).is_err());

        let mut empty_name = UserSettings::default();
        empty_name.bots[0].name = "   ".to_string();
        assert!(validate_settings(&empty_name, validate_verify_program).is_err());

        let too_many_bots = UserSettings {
            bots: (0..21)
                .map(|i| BotProfile {
                    id: format!("bot-{i}"),
                    name: format!("Bot {i}"),
                    role: "Dev".to_string(),
                    avatar: "otter-sky".to_string(),
                    driver: "mock".to_string(),
                    sandbox_tier: "native".to_string(),
                    persona_prompt: String::new(),
                    enabled: true,
                    builtin: false,
                })
                .collect(),
            ..Default::default()
        };
        assert!(validate_settings(&too_many_bots, validate_verify_program).is_err());
    }
}
