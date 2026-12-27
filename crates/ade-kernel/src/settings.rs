use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use ade_harness::{detect_installed_editors, parse_editor_spec};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use tracing::warn;

pub const ALLOWED_LANGUAGES: &[&str] = &[
    "auto", "en", "zh-CN", "zh-TW", "ja", "ko", "es", "fr", "de",
];
pub const ALLOWED_THEMES: &[&str] = &["dark", "light", "system"];
pub const ALLOWED_DRIVERS: &[&str] = &["claude", "codex", "compare", "mock"];
pub const ALLOWED_REVIEW_DRIVERS: &[&str] = &["auto", "claude", "codex", "mock"];
pub const ALLOWED_SANDBOX_TIERS: &[&str] = &["native", "local"];
pub const ALLOWED_WORKFLOW_MODES: &[&str] = &["single", "compare", "fullstack_dag"];
pub const MAX_WORKFLOWS: usize = 20;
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
fn unix_o_nofollow() -> i32 {
    #[cfg(target_os = "macos")]
    {
        0x0100
    }
    #[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
    {
        0o0100000
    }
    #[cfg(all(
        target_os = "linux",
        not(any(target_arch = "aarch64", target_arch = "arm"))
    ))]
    {
        0o0400000
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        0
    }
}

#[cfg(unix)]
fn unix_o_nonblock() -> i32 {
    #[cfg(target_os = "macos")]
    {
        0x0004
    }
    #[cfg(target_os = "linux")]
    {
        0o0004000
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        0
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

/// Returns exact literal + canonicalized paths for `settings.json` — and its dedicated private
/// `config/` parent directory when named `"config"` — to include in sandbox `denied_read_paths`
/// (F-02), covering BOTH the atomic-save `NamedTempFile` AND final `settings.json` without ever
/// denying `~/.tomo` as a whole.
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
        if parent.file_name().and_then(|n| n.to_str()) == Some("config") {
            push_unique(parent.to_path_buf());
            if let Some(canon_parent) = resolve_canonical_including_nonexistent(parent) {
                push_unique(canon_parent);
            }
        }
    }
    paths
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

/// Safely reads `UserSettings` from `path` using `O_NOFOLLOW | O_NONBLOCK` on Unix, verifying a
/// regular file on the opened fd and capping reads at `MAX_SETTINGS_BYTES` (F-06 / F-09).
/// Falls back cleanly to `UserSettings::default()` (logging a warning) on missing/invalid files.
pub fn load_settings(path: &Path) -> UserSettings {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(unix_o_nofollow() | unix_o_nonblock());
    }

    let file = match opts.open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return UserSettings::default();
        }
        Err(err) => {
            warn!(
                path = %path.display(),
                error = %err,
                "failed to safely open settings file (missing/symlink/unreadable); falling back to defaults"
            );
            return UserSettings::default();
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
    if let Err(err) = validate_settings(&parsed, validate_verify_program) {
        warn!(
            path = %path.display(),
            error = %err,
            "loaded settings failed validation; falling back to defaults"
        );
        return UserSettings::default();
    }
    parsed
}

#[cfg(unix)]
fn open_verified_non_symlink_dir(dir: &Path) -> Result<File, String> {
    if let Ok(meta) = std::fs::symlink_metadata(dir) {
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
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(unix_o_nofollow());
    }
    let f = opts.open(dir).map_err(|e| {
        format!(
            "failed to open verified settings parent directory '{}': {e}",
            dir.display()
        )
    })?;
    let meta = f
        .metadata()
        .map_err(|e| format!("failed to stat settings parent directory '{}': {e}", dir.display()))?;
    if !meta.is_dir() {
        return Err(format!(
            "settings parent path '{}' is not a directory",
            dir.display()
        ));
    }
    Ok(f)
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

/// Atomically persists `UserSettings` to `path` (F-06 / F-08 / F-09 / F-17 / F-18):
/// verifies parent directory and target are not symlinks, enforces `MAX_SETTINGS_BYTES`,
/// writes a same-directory temp file with `0600` permissions on Unix, calls `sync_all()` on the
/// temp file, atomically renames into place, and (on Unix) calls `sync_all()` on the verified
/// parent dir fd — returning `Ok(SaveSettingsOutcome::SavedWithoutDirSync(_))` if only the
/// post-rename directory sync fails after disk already reflects the new file.
pub fn save_settings_atomic_detailed(
    path: &Path,
    settings: &UserSettings,
) -> Result<SaveSettingsOutcome, String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("settings path '{}' has no parent directory", path.display()))?;

    // F-06: Reject symlinked parent directory BEFORE create_dir_all.
    if let Ok(meta) = std::fs::symlink_metadata(parent) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to write settings inside symbolic link directory '{}'",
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
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create settings dir '{}': {e}", parent.display()))?;
    }

    #[cfg(unix)]
    let parent_dir_file = open_verified_non_symlink_dir(parent)?;
    #[cfg(not(unix))]
    verify_non_symlink_dir(parent)?;

    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to write settings through symbolic link '{}'",
                path.display()
            ));
        }
    }

    let mut payload = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("failed to serialize settings: {e}"))?;
    payload.push('\n');
    if (payload.len() as u64) > MAX_SETTINGS_BYTES {
        return Err(format!(
            "serialized settings exceed maximum size ({MAX_SETTINGS_BYTES} bytes)"
        ));
    }

    let mut tmp = NamedTempFile::new_in(parent).map_err(|e| {
        format!(
            "failed to create temp settings file in '{}': {e}",
            parent.display()
        )
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("failed to chmod temp settings file: {e}"))?;
    }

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

    // F-08 & F-17 & F-18: Durably flush parent directory entry on Unix after atomic rename;
    // since persist() already succeeded on disk, surface sync failure as SavedWithoutDirSync.
    #[cfg(unix)]
    if let Err(e) = parent_dir_file.sync_all() {
        return Ok(SaveSettingsOutcome::SavedWithoutDirSync(format!(
            "failed to sync parent directory '{}' after persist: {e}",
            parent.display()
        )));
    }
    Ok(SaveSettingsOutcome::Saved)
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
    }
}
