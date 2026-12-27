use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ade_proto::{IsolationCapabilities, SandboxTier};
use tempfile::TempPath;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HarnessError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("sandbox error: {0}")]
    Sandbox(String),
    #[error("process error: {0}")]
    Process(String),
    #[error("envelope rejected: {0}")]
    EnvelopeRejected(String),
    #[error("driver error: {0}")]
    Driver(String),
    #[error("no available sandbox provider for tier {0:?}")]
    SandboxUnavailable(SandboxTier),
}

#[derive(Clone, Debug)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env_allowlist: BTreeMap<String, String>,
    pub network_allowed: bool,
    pub writable_paths: Vec<PathBuf>,
    pub denied_read_paths: Vec<PathBuf>,
    pub kernel_port: Option<u16>,
    /// When `true`, the sandbox physically denies all writes inside `cwd`
    /// (even if `cwd` lies under a writable parent such as `TMPDIR` or `/private/tmp`).
    pub read_only_cwd: bool,
    /// When `true` (and `network_allowed == true`), bridges macOS system proxy via `scutil --proxy`
    /// unless proxy vars are already present or `ADE_DISABLE_SYSTEM_PROXY=1`.
    pub auto_system_proxy: bool,
    /// Per-command allowlisted proxy environment overrides (`HTTP_PROXY`, `HTTPS_PROXY`,
    /// `ALL_PROXY`, `NO_PROXY`, and lowercase equivalents). Strictly ignored when
    /// `network_allowed == false`.
    pub proxy_env_overrides: BTreeMap<String, String>,
}

/// Prepared command keeping any temporary sandbox profile file alive until execution ends.
pub struct PreparedCommand {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
    pub _profile_guard: Option<TempPath>,
}

pub trait SandboxProvider: Send + Sync {
    fn tier(&self) -> SandboxTier;
    fn capabilities(&self) -> IsolationCapabilities;
    fn is_available(&self) -> bool;
    fn prepare(&self, spec: &CommandSpec) -> Result<PreparedCommand, HarnessError>;
}

const SAFE_BASE_ENV_KEYS: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_ALL",
    "TMPDIR",
    "TERM",
    // Windows minimal required environment keys (spec §6.3)
    "SystemRoot",
    "PATHEXT",
    "TEMP",
    "TMP",
    "APPDATA",
    "LOCALAPPDATA",
];

const NETWORK_CLI_ENV_KEYS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "PI_CODING_AGENT_DIR",
    "PI_CODING_AGENT_SESSION_DIR",
    "OPENCODE_CONFIG_DIR",
    "EGO_BROWSER_BIN",
];

const PROXY_ENV_KEYS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
];

const ALLOWED_PROXY_OVERRIDE_KEYS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

fn proxy_case_counterpart(key: &str) -> Option<&'static str> {
    match key {
        "HTTP_PROXY" => Some("http_proxy"),
        "http_proxy" => Some("HTTP_PROXY"),
        "HTTPS_PROXY" => Some("https_proxy"),
        "https_proxy" => Some("HTTPS_PROXY"),
        "ALL_PROXY" => Some("all_proxy"),
        "all_proxy" => Some("ALL_PROXY"),
        "NO_PROXY" => Some("no_proxy"),
        "no_proxy" => Some("NO_PROXY"),
        _ => None,
    }
}

fn format_proxy_authority(host: &str, port: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Pure parser for macOS `scutil --proxy` stdout into standard proxy environment variables.
///
/// Emits `HTTP_PROXY`/`http_proxy`, `HTTPS_PROXY`/`https_proxy`, `ALL_PROXY`/`all_proxy`, and
/// (whenever at least one proxy is active) `NO_PROXY`/`no_proxy` including `localhost,127.0.0.1`.
pub fn parse_scutil_proxy_output(output: &str) -> BTreeMap<String, String> {
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    let mut exceptions: Vec<String> = Vec::new();
    let mut in_exceptions = false;

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if in_exceptions {
            if line.starts_with('}') {
                in_exceptions = false;
                continue;
            }
            if let Some((_, val)) = line.split_once(':') {
                let entry = val.trim();
                if !entry.is_empty() {
                    exceptions.push(entry.to_string());
                }
            }
            continue;
        }
        if line.starts_with("ExceptionsList") && line.contains('{') {
            in_exceptions = true;
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if !key.is_empty() && !val.is_empty() && !val.starts_with('<') {
                fields.insert(key.to_string(), val.to_string());
            }
        }
    }

    let valid_endpoint = |enable_key: &str, host_key: &str, port_key: &str| -> Option<String> {
        if fields.get(enable_key).map(String::as_str) != Some("1") {
            return None;
        }
        let host = fields.get(host_key).map(|s| s.trim()).filter(|s| !s.is_empty())?;
        let port = fields
            .get(port_key)
            .map(|s| s.trim())
            .filter(|s| s.parse::<u16>().is_ok_and(|p| p > 0))?;
        Some(format_proxy_authority(host, port))
    };

    let mut out = BTreeMap::new();
    if let Some(authority) = valid_endpoint("HTTPEnable", "HTTPProxy", "HTTPPort") {
        let url = format!("http://{authority}");
        out.insert("HTTP_PROXY".to_string(), url.clone());
        out.insert("http_proxy".to_string(), url);
    }
    if let Some(authority) = valid_endpoint("HTTPSEnable", "HTTPSProxy", "HTTPSPort") {
        let url = format!("http://{authority}");
        out.insert("HTTPS_PROXY".to_string(), url.clone());
        out.insert("https_proxy".to_string(), url);
    }
    if let Some(authority) = valid_endpoint("SOCKSEnable", "SOCKSProxy", "SOCKSPort") {
        let url = format!("socks5://{authority}");
        out.insert("ALL_PROXY".to_string(), url.clone());
        out.insert("all_proxy".to_string(), url);
    }

    if !out.is_empty() {
        let mut no_proxy_entries: Vec<String> = Vec::new();
        for item in exceptions {
            if !no_proxy_entries
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&item))
            {
                no_proxy_entries.push(item);
            }
        }
        for required in ["localhost", "127.0.0.1"] {
            if !no_proxy_entries
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(required))
            {
                no_proxy_entries.push(required.to_string());
            }
        }
        let joined = no_proxy_entries.join(",");
        out.insert("NO_PROXY".to_string(), joined.clone());
        out.insert("no_proxy".to_string(), joined);
    }

    out
}

#[cfg(target_os = "macos")]
fn detect_macos_system_proxy() -> &'static BTreeMap<String, String> {
    static CACHED: std::sync::OnceLock<BTreeMap<String, String>> = std::sync::OnceLock::new();
    CACHED.get_or_init(|| {
        let Ok(output) = std::process::Command::new("/usr/sbin/scutil")
            .arg("--proxy")
            .output()
        else {
            return BTreeMap::new();
        };
        if !output.status.success() {
            return BTreeMap::new();
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        parse_scutil_proxy_output(&stdout)
    })
}

fn augment_path_with_user_bins(
    existing_path: Option<&str>,
    home: Option<&str>,
    dir_exists: impl Fn(&Path) -> bool,
) -> Option<String> {
    let mut parts: Vec<PathBuf> = existing_path
        .map(|p| {
            std::env::split_paths(p)
                .filter(|d| !d.as_os_str().is_empty())
                .collect()
        })
        .unwrap_or_default();

    let mut candidates = Vec::with_capacity(2);
    candidates.push(PathBuf::from("/opt/homebrew/bin"));
    if let Some(h) = home.map(str::trim).filter(|s| !s.is_empty()) {
        let hp = PathBuf::from(h);
        if hp.is_absolute() {
            candidates.push(hp.join(".local").join("bin"));
        }
    }

    let mut changed = false;
    for cand in candidates {
        if cand.is_absolute() && dir_exists(&cand) && !parts.contains(&cand) {
            parts.push(cand);
            changed = true;
        }
    }

    if !changed {
        return existing_path.map(str::to_string);
    }
    std::env::join_paths(parts)
        .ok()
        .map(|s| s.to_string_lossy().to_string())
}

fn build_sanitized_env_inner(
    allowlist: &BTreeMap<String, String>,
    network_allowed: bool,
    auto_system_proxy: bool,
    proxy_env_overrides: &BTreeMap<String, String>,
    system_proxy_disabled: bool,
    host_env: impl Fn(&str) -> Option<String>,
    system_proxy: impl FnOnce() -> BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for key in SAFE_BASE_ENV_KEYS {
        if let Some(val) = host_env(key) {
            env.insert((*key).to_string(), val);
        }
    }
    // Ensure GUI launches (e.g. macOS TOMO.app with minimal /usr/bin:/bin PATH) can resolve
    // Homebrew and ~/.local/bin CLIs — ONLY when network_allowed == true so offline verification
    // PATH stays identical to validate_verify_program() (F-09).
    if network_allowed {
        if let Some(augmented) = augment_path_with_user_bins(
            env.get("PATH").map(String::as_str),
            env.get("HOME").map(String::as_str),
            |p| p.is_dir(),
        ) {
            env.insert("PATH".to_string(), augmented);
        }
    }
    if network_allowed {
        for key in NETWORK_CLI_ENV_KEYS {
            if let Some(val) = host_env(key) {
                env.insert((*key).to_string(), val);
            }
        }
    }
    // Copy explicit non-secret allowlist entries; block known credential env vars defensively,
    // and strip any proxy keys whenever network_allowed == false (F-14).
    for (k, v) in allowlist {
        let up = k.to_ascii_uppercase();
        if up.contains("TOKEN")
            || up.contains("SECRET")
            || up.contains("API_KEY")
            || up.contains("PASSWORD")
            || up.starts_with("AWS_")
            || up.starts_with("GITHUB_")
            || up.starts_with("GH_")
        {
            continue;
        }
        if !network_allowed
            && matches!(
                up.as_str(),
                "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY" | "NO_PROXY"
            )
        {
            continue;
        }
        env.insert(k.clone(), v.clone());
    }
    // Per-turn proxy overrides and macOS system proxy auto-bridge:
    // STRICTLY ignored whenever network_allowed == false.
    if network_allowed {
        let mut valid_overrides: BTreeMap<String, String> = BTreeMap::new();
        for (k, v) in proxy_env_overrides {
            if !ALLOWED_PROXY_OVERRIDE_KEYS.contains(&k.as_str()) {
                continue;
            }
            let trimmed = v.trim();
            if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
                continue;
            }
            valid_overrides.insert(k.clone(), trimmed.to_string());
        }
        for (k, v) in &valid_overrides {
            env.insert(k.clone(), v.clone());
        }
        for (k, v) in &valid_overrides {
            if let Some(counterpart) = proxy_case_counterpart(k) {
                if !valid_overrides.contains_key(counterpart) {
                    env.insert(counterpart.to_string(), v.clone());
                }
            }
        }

        if auto_system_proxy && !system_proxy_disabled {
            let has_proxy = PROXY_ENV_KEYS
                .iter()
                .any(|k| env.get(*k).is_some_and(|v| !v.trim().is_empty()));
            if !has_proxy {
                for (k, v) in system_proxy() {
                    env.entry(k).or_insert(v);
                }
            }
        }
    }
    env
}

pub fn detect_system_proxy_env() -> BTreeMap<String, String> {
    #[cfg(target_os = "macos")]
    {
        detect_macos_system_proxy().clone()
    }
    #[cfg(not(target_os = "macos"))]
    {
        BTreeMap::new()
    }
}

fn redact_proxy_userinfo(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return "***".to_string();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let auth = &rest[..end];
    let suffix = &rest[end..];
    if let Some((_, host)) = auth.rsplit_once('@') {
        format!("{scheme}://***@{host}{suffix}")
    } else {
        trimmed.to_string()
    }
}

/// Computes a redacted human-readable summary of the effective proxy configuration
/// shared by CLI sandboxes and Direct API / Tracker HTTP clients.
pub fn describe_effective_proxy(
    auto_system_proxy: bool,
    manual: &BTreeMap<String, String>,
    include_process_env: bool,
) -> String {
    let pick = |keys: &[&str]| -> Option<String> {
        for k in keys {
            if let Some(v) = manual.get(*k) {
                let t = v.trim();
                if !t.is_empty() {
                    return Some(redact_proxy_userinfo(t));
                }
            }
        }
        None
    };
    let http = pick(&["HTTP_PROXY", "http_proxy"]);
    let https = pick(&["HTTPS_PROXY", "https_proxy"]);
    let all = pick(&["ALL_PROXY", "all_proxy"]);
    if http.is_some() || https.is_some() || all.is_some() {
        let mut parts = Vec::new();
        if let Some(h) = https {
            parts.push(format!("HTTPS={h}"));
        }
        if let Some(h) = http {
            parts.push(format!("HTTP={h}"));
        }
        if let Some(a) = all {
            parts.push(format!("ALL={a}"));
        }
        return format!("manual ({})", parts.join(", "));
    }
    if include_process_env {
        let mut proc_parts = Vec::new();
        for (label, k1, k2) in [
            ("HTTPS", "HTTPS_PROXY", "https_proxy"),
            ("HTTP", "HTTP_PROXY", "http_proxy"),
            ("ALL", "ALL_PROXY", "all_proxy"),
        ] {
            if let Some(v) = std::env::var(k1).ok().or_else(|| std::env::var(k2).ok()) {
                let t = v.trim();
                if !t.is_empty() {
                    proc_parts.push(format!("{label}={}", redact_proxy_userinfo(t)));
                }
            }
        }
        if !proc_parts.is_empty() {
            return format!("env ({})", proc_parts.join(", "));
        }
    }
    if auto_system_proxy {
        let sys = detect_system_proxy_env();
        if !sys.is_empty() {
            let mut parts = Vec::new();
            for (label, k) in [("HTTPS", "HTTPS_PROXY"), ("HTTP", "HTTP_PROXY"), ("ALL", "ALL_PROXY")] {
                if let Some(v) = sys.get(k) {
                    parts.push(format!("{label}={}", redact_proxy_userinfo(v)));
                }
            }
            if !parts.is_empty() {
                return format!("system ({})", parts.join(", "));
            }
        }
    }
    "direct".to_string()
}

fn build_sanitized_env(
    allowlist: &BTreeMap<String, String>,
    network_allowed: bool,
    auto_system_proxy: bool,
    proxy_env_overrides: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let host_env = |key: &str| std::env::var(key).ok();
    #[cfg(target_os = "macos")]
    {
        let disabled = std::env::var("ADE_DISABLE_SYSTEM_PROXY").ok().as_deref() == Some("1");
        build_sanitized_env_inner(
            allowlist,
            network_allowed,
            auto_system_proxy,
            proxy_env_overrides,
            disabled,
            host_env,
            || detect_macos_system_proxy().clone(),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        build_sanitized_env_inner(
            allowlist,
            network_allowed,
            auto_system_proxy,
            proxy_env_overrides,
            true,
            host_env,
            BTreeMap::new,
        )
    }
}

/// Tier 0: zero-friction local dev sandbox (env scrubbing + process tree supervision).
#[derive(Default)]
pub struct LocalTrustedSandbox;

impl SandboxProvider for LocalTrustedSandbox {
    fn tier(&self) -> SandboxTier {
        SandboxTier::LocalTrusted
    }

    fn capabilities(&self) -> IsolationCapabilities {
        IsolationCapabilities::tier0_local(
            "LocalTrusted",
            "Process tree supervision + env allowlist; no OS FS/network confinement",
        )
    }

    fn is_available(&self) -> bool {
        true
    }

    fn prepare(&self, spec: &CommandSpec) -> Result<PreparedCommand, HarnessError> {
        Ok(PreparedCommand {
            program: spec.program.clone(),
            args: spec.args.clone(),
            cwd: spec.cwd.clone(),
            env: build_sanitized_env(
                &spec.env_allowlist,
                spec.network_allowed,
                spec.auto_system_proxy,
                &spec.proxy_env_overrides,
            ),
            _profile_guard: None,
        })
    }
}

/// Escape a canonical path string for inclusion inside an SBPL double-quoted string.
#[cfg(target_os = "macos")]
fn escape_sbpl_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(target_os = "macos")]
fn canonicalize_existing_or_parent(p: &Path) -> Result<PathBuf, HarnessError> {
    if p.exists() {
        return Ok(std::fs::canonicalize(p)?);
    }
    if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
        if parent.exists() {
            return Ok(std::fs::canonicalize(parent)?.join(name));
        }
    }
    Ok(p.to_path_buf())
}

/// Tier 1 macOS lightweight sandbox backed by `sandbox-exec` (Seatbelt SBPL).
/// ALWAYS canonicalizes paths (`realpath`) because macOS `/var` -> `/private/var` symlinks
/// otherwise break SBPL `(subpath ...)` matching (verified in Phase 0 Probe P3).
#[cfg(target_os = "macos")]
#[derive(Default)]
pub struct MacOsSeatbeltSandbox;

#[cfg(target_os = "macos")]
impl MacOsSeatbeltSandbox {
    pub fn build_profile(&self, spec: &CommandSpec) -> Result<String, HarnessError> {
        let mut lines = vec![
            "(version 1)".to_string(),
            "(allow default)".to_string(),
            // Deny all writes globally, then allow only canonical writable worktrees/temp dirs/devices.
            "(deny file-write* (subpath \"/\"))".to_string(),
            "(allow file-write* (literal \"/dev/null\"))".to_string(),
            "(allow file-write* (literal \"/dev/zero\"))".to_string(),
            "(allow file-write* (literal \"/dev/tty\"))".to_string(),
            "(allow file-write* (literal \"/dev/ptmx\"))".to_string(),
            "(allow file-write* (subpath \"/dev/fd\"))".to_string(),
            "(allow file-write* (subpath \"/private/tmp\"))".to_string(),
        ];

        let cwd_real = canonicalize_existing_or_parent(&spec.cwd)?;
        if !spec.read_only_cwd {
            lines.push(format!(
                "(allow file-write* (subpath \"{}\"))",
                escape_sbpl_str(&cwd_real.to_string_lossy())
            ));
        }
        for wp in &spec.writable_paths {
            let real = canonicalize_existing_or_parent(wp)?;
            let real_str = real.to_string_lossy();
            let escaped = escape_sbpl_str(&real_str);
            let is_file_like = real.is_file() || real_str.ends_with(".json");
            if is_file_like {
                lines.push(format!("(allow file-write* (literal \"{escaped}\"))"));
                // Allow atomic lock/temp siblings for `~/.claude.json`
                if real_str.ends_with("/.claude.json") {
                    let regex_escaped = real_str
                        .replace('\\', "\\\\")
                        .replace('.', "\\.")
                        .replace('"', "\\\"");
                    lines.push(format!(
                        "(allow file-write* (regex #\"^{regex_escaped}\\.\"))"
                    ));
                }
            } else {
                lines.push(format!("(allow file-write* (subpath \"{escaped}\"))"));
            }
        }
        // Emit explicit deny AFTER writable_paths so overlapping parents (e.g. TMPDIR or
        // /private/tmp) can never re-enable writes inside a read-only workspace (F-06).
        if spec.read_only_cwd {
            lines.push(format!(
                "(deny file-write* (subpath \"{}\"))",
                escape_sbpl_str(&cwd_real.to_string_lossy())
            ));
        }

        // Deny read AND write to standard credential directories in canonical HOME (F-08).
        if let Ok(home) = std::env::var("HOME") {
            let home_real = canonicalize_existing_or_parent(Path::new(&home))?;
            for rel in [".ssh", ".aws", ".gnupg", ".config/gh"] {
                let target = home_real.join(rel);
                let escaped = escape_sbpl_str(&target.to_string_lossy());
                lines.push(format!("(deny file-read* (subpath \"{escaped}\"))"));
                lines.push(format!("(deny file-write* (subpath \"{escaped}\"))"));
            }
        }
        for dp in &spec.denied_read_paths {
            let real = canonicalize_existing_or_parent(dp)?;
            let escaped = escape_sbpl_str(&real.to_string_lossy());
            if real.is_dir() {
                lines.push(format!("(deny file-read* (subpath \"{escaped}\"))"));
                lines.push(format!("(deny file-write* (subpath \"{escaped}\"))"));
            } else {
                lines.push(format!("(deny file-read* (literal \"{escaped}\"))"));
                lines.push(format!("(deny file-write* (literal \"{escaped}\"))"));
            }
        }

        if !spec.network_allowed {
            lines.push("(deny network-outbound (remote ip))".to_string());
        } else if let Some(port) = spec.kernel_port {
            // macOS SBPL only accepts `*` or `localhost` (rejects literal "127.0.0.1" with exit 65);
            // `localhost:<port>` blocks both 127.0.0.1:<port> and localhost:<port>.
            lines.push(format!(
                "(deny network-outbound (remote tcp \"localhost:{port}\"))"
            ));
        }
        Ok(lines.join("\n"))
    }
}

#[cfg(target_os = "macos")]
fn tmpdir_is_writable_in_seatbelt(tmpdir: &str, spec: &CommandSpec) -> bool {
    let trimmed = tmpdir.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(tmpdir_real) = canonicalize_existing_or_parent(Path::new(trimmed)) else {
        return false;
    };
    let Ok(cwd_real) = canonicalize_existing_or_parent(&spec.cwd) else {
        return false;
    };
    if spec.read_only_cwd && tmpdir_real.starts_with(&cwd_real) {
        return false;
    }
    for dp in &spec.denied_read_paths {
        if let Ok(dp_real) = canonicalize_existing_or_parent(dp) {
            if tmpdir_real.starts_with(&dp_real) {
                return false;
            }
        }
    }
    if tmpdir_real.starts_with(Path::new("/private/tmp")) {
        return true;
    }
    if !spec.read_only_cwd && tmpdir_real.starts_with(&cwd_real) {
        return true;
    }
    for wp in &spec.writable_paths {
        if let Ok(wp_real) = canonicalize_existing_or_parent(wp) {
            let is_file_like =
                wp_real.is_file() || wp_real.to_string_lossy().ends_with(".json");
            if !is_file_like && tmpdir_real.starts_with(&wp_real) {
                return true;
            }
        }
    }
    false
}

#[cfg(target_os = "macos")]
impl SandboxProvider for MacOsSeatbeltSandbox {
    fn tier(&self) -> SandboxTier {
        SandboxTier::NativeLightweight
    }

    fn capabilities(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            tier: SandboxTier::NativeLightweight,
            restricts_fs_write: true,
            denies_credential_read: true,
            denies_egress: true,
            denies_kernel_port: true,
            kills_process_tree: true,
            provider_name: "MacOsSeatbelt".to_string(),
            detail: "macOS sandbox-exec SBPL with mandatory realpath normalization".to_string(),
        }
    }

    fn is_available(&self) -> bool {
        Path::new("/usr/bin/sandbox-exec").exists()
    }

    fn prepare(&self, spec: &CommandSpec) -> Result<PreparedCommand, HarnessError> {
        use std::io::Write;
        if !self.is_available() {
            return Err(HarnessError::SandboxUnavailable(
                SandboxTier::NativeLightweight,
            ));
        }
        let profile = self.build_profile(spec)?;
        let mut tmp = tempfile::NamedTempFile::new()?;
        tmp.write_all(profile.as_bytes())?;
        tmp.flush()?;
        let temp_path = tmp.into_temp_path();

        let mut env = build_sanitized_env(
            &spec.env_allowlist,
            spec.network_allowed,
            spec.auto_system_proxy,
            &spec.proxy_env_overrides,
        );
        let tmpdir_ok = env
            .get("TMPDIR")
            .is_some_and(|td| tmpdir_is_writable_in_seatbelt(td, spec));
        if !tmpdir_ok {
            env.insert("TMPDIR".to_string(), "/private/tmp".to_string());
        }

        let mut args = vec![
            "-f".to_string(),
            temp_path.to_string_lossy().to_string(),
            spec.program.clone(),
        ];
        args.extend(spec.args.clone());
        Ok(PreparedCommand {
            program: "/usr/bin/sandbox-exec".to_string(),
            args,
            cwd: spec.cwd.clone(),
            env,
            _profile_guard: Some(temp_path),
        })
    }
}

/// Placeholder capability declaration for Linux Tier 1 (`bwrap` / Landlock) runner.
#[derive(Default)]
pub struct LinuxLightweightProvider;

impl SandboxProvider for LinuxLightweightProvider {
    fn tier(&self) -> SandboxTier {
        SandboxTier::NativeLightweight
    }

    fn capabilities(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            tier: SandboxTier::NativeLightweight,
            restricts_fs_write: true,
            denies_credential_read: true,
            denies_egress: true,
            denies_kernel_port: true,
            kills_process_tree: true,
            provider_name: "LinuxBwrapLandlock".to_string(),
            detail: "Stub awaiting Linux target runner verification".to_string(),
        }
    }

    fn is_available(&self) -> bool {
        false
    }

    fn prepare(&self, _spec: &CommandSpec) -> Result<PreparedCommand, HarnessError> {
        Err(HarnessError::SandboxUnavailable(
            SandboxTier::NativeLightweight,
        ))
    }
}

/// Placeholder capability declaration for Windows Tier 1 (AppContainer / WSL2) runner.
#[derive(Default)]
pub struct WindowsLightweightProvider;

impl SandboxProvider for WindowsLightweightProvider {
    fn tier(&self) -> SandboxTier {
        SandboxTier::NativeLightweight
    }

    fn capabilities(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            tier: SandboxTier::NativeLightweight,
            restricts_fs_write: true,
            denies_credential_read: true,
            denies_egress: true,
            denies_kernel_port: true,
            kills_process_tree: true,
            provider_name: "WindowsAppContainer".to_string(),
            detail: "Stub awaiting Windows target runner verification".to_string(),
        }
    }

    fn is_available(&self) -> bool {
        false
    }

    fn prepare(&self, _spec: &CommandSpec) -> Result<PreparedCommand, HarnessError> {
        Err(HarnessError::SandboxUnavailable(
            SandboxTier::NativeLightweight,
        ))
    }
}

/// Tier 2 Container/Remote relay anchor (Phase 3 implementation).
#[derive(Default)]
pub struct ContainerOrRemoteProvider;

impl SandboxProvider for ContainerOrRemoteProvider {
    fn tier(&self) -> SandboxTier {
        SandboxTier::ContainerOrRemote
    }

    fn capabilities(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            tier: SandboxTier::ContainerOrRemote,
            restricts_fs_write: true,
            denies_credential_read: true,
            denies_egress: true,
            denies_kernel_port: true,
            kills_process_tree: true,
            provider_name: "ContainerOrRemote".to_string(),
            detail: "Tier 2 relay interface (Phase 3)".to_string(),
        }
    }

    fn is_available(&self) -> bool {
        false
    }

    fn prepare(&self, _spec: &CommandSpec) -> Result<PreparedCommand, HarnessError> {
        Err(HarnessError::SandboxUnavailable(
            SandboxTier::ContainerOrRemote,
        ))
    }
}

/// Selects the strongest available sandbox up to `preferred` (graceful Tier 1 -> Tier 0 fallback).
pub fn auto_select_sandbox(preferred: SandboxTier) -> Box<dyn SandboxProvider> {
    if preferred >= SandboxTier::NativeLightweight {
        #[cfg(target_os = "macos")]
        {
            let p = MacOsSeatbeltSandbox;
            if p.is_available() {
                return Box::new(p);
            }
        }
        let _ = (LinuxLightweightProvider, WindowsLightweightProvider, ContainerOrRemoteProvider);
    }
    Box::new(LocalTrustedSandbox)
}

/// Strictly selects a sandbox meeting at least `required` tier; returns
/// `HarnessError::SandboxUnavailable(required)` instead of silently downgrading to Tier 0.
pub fn select_sandbox_strict(required: SandboxTier) -> Result<Box<dyn SandboxProvider>, HarnessError> {
    let selected = auto_select_sandbox(required);
    if selected.tier() < required {
        return Err(HarnessError::SandboxUnavailable(required));
    }
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_scutil_proxy_all_enabled_with_exceptions() {
        let sample = r#"
<dictionary> {
  ExceptionsList : <array> {
    0 : 127.0.0.1
    1 : 192.168.0.0/16
    2 : *.local
  }
  HTTPEnable : 1
  HTTPPort : 6152
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 6152
  HTTPSProxy : 127.0.0.1
  SOCKSEnable : 1
  SOCKSPort : 6153
  SOCKSProxy : 127.0.0.1
}
"#;
        let map = parse_scutil_proxy_output(sample);
        assert_eq!(map.get("HTTP_PROXY").map(String::as_str), Some("http://127.0.0.1:6152"));
        assert_eq!(map.get("http_proxy").map(String::as_str), Some("http://127.0.0.1:6152"));
        assert_eq!(map.get("HTTPS_PROXY").map(String::as_str), Some("http://127.0.0.1:6152"));
        assert_eq!(map.get("https_proxy").map(String::as_str), Some("http://127.0.0.1:6152"));
        assert_eq!(map.get("ALL_PROXY").map(String::as_str), Some("socks5://127.0.0.1:6153"));
        assert_eq!(map.get("all_proxy").map(String::as_str), Some("socks5://127.0.0.1:6153"));
        let no_proxy = map.get("NO_PROXY").expect("expected NO_PROXY");
        assert_eq!(map.get("no_proxy").map(String::as_str), Some(no_proxy.as_str()));
        let entries: Vec<&str> = no_proxy.split(',').collect();
        assert!(entries.contains(&"127.0.0.1"));
        assert!(entries.contains(&"localhost"));
        assert!(entries.contains(&"192.168.0.0/16"));
        assert!(entries.contains(&"*.local"));
        // Ensure no duplicate 127.0.0.1
        assert_eq!(entries.iter().filter(|&&e| e == "127.0.0.1").count(), 1);
    }

    #[test]
    fn parse_scutil_proxy_all_disabled_returns_empty() {
        let sample = r#"
<dictionary> {
  ExceptionsList : <array> {
    0 : *.local
    1 : 169.254/16
  }
  HTTPEnable : 0
  HTTPPort : 6152
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 0
  HTTPSPort : 6152
  HTTPSProxy : 127.0.0.1
  SOCKSEnable : 0
  SOCKSPort : 6153
  SOCKSProxy : 127.0.0.1
}
"#;
        let map = parse_scutil_proxy_output(sample);
        assert!(map.is_empty(), "disabled proxies should emit no env vars, got {map:?}");
    }

    #[test]
    fn parse_scutil_proxy_partial_https_only_and_default_no_proxy() {
        let sample = r#"
<dictionary> {
  HTTPEnable : 0
  HTTPSEnable : 1
  HTTPSPort : 7890
  HTTPSProxy : 127.0.0.1
  SOCKSEnable : 0
}
"#;
        let map = parse_scutil_proxy_output(sample);
        assert!(!map.contains_key("HTTP_PROXY"));
        assert!(!map.contains_key("ALL_PROXY"));
        assert_eq!(map.get("HTTPS_PROXY").map(String::as_str), Some("http://127.0.0.1:7890"));
        assert_eq!(map.get("https_proxy").map(String::as_str), Some("http://127.0.0.1:7890"));
        assert_eq!(map.get("NO_PROXY").map(String::as_str), Some("localhost,127.0.0.1"));
        assert_eq!(map.get("no_proxy").map(String::as_str), Some("localhost,127.0.0.1"));
    }

    #[test]
    fn parse_scutil_proxy_socks_only() {
        let sample = r#"
<dictionary> {
  SOCKSEnable : 1
  SOCKSPort : 1080
  SOCKSProxy : 127.0.0.1
}
"#;
        let map = parse_scutil_proxy_output(sample);
        assert_eq!(map.get("ALL_PROXY").map(String::as_str), Some("socks5://127.0.0.1:1080"));
        assert_eq!(map.get("all_proxy").map(String::as_str), Some("socks5://127.0.0.1:1080"));
        assert!(!map.contains_key("HTTP_PROXY"));
        assert!(!map.contains_key("HTTPS_PROXY"));
        assert_eq!(map.get("NO_PROXY").map(String::as_str), Some("localhost,127.0.0.1"));
    }

    #[test]
    fn build_sanitized_env_never_injects_proxy_when_network_disallowed() {
        let mut overrides = BTreeMap::new();
        overrides.insert("HTTP_PROXY".to_string(), "http://127.0.0.1:7890".to_string());
        overrides.insert("HTTPS_PROXY".to_string(), "http://127.0.0.1:7890".to_string());
        overrides.insert("ALL_PROXY".to_string(), "socks5://127.0.0.1:7891".to_string());
        overrides.insert("NO_PROXY".to_string(), "localhost".to_string());

        let mut allowlist_with_proxy = BTreeMap::new();
        allowlist_with_proxy.insert("HTTP_PROXY".to_string(), "http://10.9.9.9:8080".to_string());
        allowlist_with_proxy.insert("https_proxy".to_string(), "http://10.9.9.9:8443".to_string());
        allowlist_with_proxy.insert("all_proxy".to_string(), "socks5://10.9.9.9:1080".to_string());
        allowlist_with_proxy.insert("NO_PROXY".to_string(), "localhost".to_string());
        allowlist_with_proxy.insert("Http_Proxy".to_string(), "http://10.9.9.9:8081".to_string());
        allowlist_with_proxy.insert("SAFE_VAR".to_string(), "ok".to_string());

        let env = build_sanitized_env(&allowlist_with_proxy, false, true, &overrides);
        for key in ALLOWED_PROXY_OVERRIDE_KEYS {
            assert!(
                !env.contains_key(*key),
                "network_allowed=false leaked proxy env var {key}"
            );
        }
        assert!(
            !env.contains_key("Http_Proxy"),
            "network_allowed=false leaked mixed-case proxy env var from allowlist"
        );
        assert_eq!(env.get("SAFE_VAR").map(String::as_str), Some("ok"));

        let mut called = false;
        let host_with_proxy = |k: &str| {
            if k == "HTTP_PROXY" {
                Some("http://10.1.2.3:8888".to_string())
            } else {
                None
            }
        };
        let env2 = build_sanitized_env_inner(
            &BTreeMap::new(),
            false,
            true,
            &overrides,
            false,
            host_with_proxy,
            || {
                called = true;
                parse_scutil_proxy_output(
                    "HTTPEnable : 1\nHTTPProxy : 127.0.0.1\nHTTPPort : 6152\n",
                )
            },
        );
        assert!(!called, "system_proxy callback must not run when network_allowed=false");
        for key in ALLOWED_PROXY_OVERRIDE_KEYS {
            assert!(!env2.contains_key(*key));
        }
    }

    #[test]
    fn build_sanitized_env_respects_disable_flag_and_existing_proxy() {
        let empty = BTreeMap::new();
        let empty_host = |_: &str| None;
        let mock_proxy = || {
            parse_scutil_proxy_output(
                "HTTPEnable : 1\nHTTPProxy : 127.0.0.1\nHTTPPort : 6152\n",
            )
        };

        // Disabled via ADE_DISABLE_SYSTEM_PROXY=1 -> no injection
        let disabled_env = build_sanitized_env_inner(
            &empty,
            true,
            true,
            &empty,
            true,
            empty_host,
            mock_proxy,
        );
        assert!(!disabled_env.contains_key("HTTP_PROXY"));
        assert!(!disabled_env.contains_key("NO_PROXY"));

        // Disabled via CommandSpec::auto_system_proxy = false -> no scutil bridge
        let mut scutil_called = false;
        let auto_off_env = build_sanitized_env_inner(
            &empty,
            true,
            false,
            &empty,
            false,
            empty_host,
            || {
                scutil_called = true;
                mock_proxy()
            },
        );
        assert!(!scutil_called, "auto_system_proxy=false must suppress scutil bridge");
        assert!(!auto_off_env.contains_key("HTTP_PROXY"));
        assert!(!auto_off_env.contains_key("NO_PROXY"));

        // Explicit proxy in allowlist -> system proxy does not override or inject
        let mut allowlist = BTreeMap::new();
        allowlist.insert("HTTP_PROXY".to_string(), "http://10.0.0.1:8080".to_string());
        let explicit_env = build_sanitized_env_inner(
            &allowlist,
            true,
            true,
            &empty,
            false,
            empty_host,
            mock_proxy,
        );
        assert_eq!(
            explicit_env.get("HTTP_PROXY").map(String::as_str),
            Some("http://10.0.0.1:8080")
        );
        assert!(!explicit_env.contains_key("http_proxy"));

        // Explicit proxy in host env -> system proxy does not override or inject
        let host_proxy = |k: &str| {
            if k == "HTTPS_PROXY" {
                Some("http://10.0.0.2:9090".to_string())
            } else {
                None
            }
        };
        let host_env_res = build_sanitized_env_inner(
            &empty,
            true,
            true,
            &empty,
            false,
            host_proxy,
            mock_proxy,
        );
        assert_eq!(
            host_env_res.get("HTTPS_PROXY").map(String::as_str),
            Some("http://10.0.0.2:9090")
        );
        assert!(!host_env_res.contains_key("HTTP_PROXY"));

        // Deterministic bridge test: clean host env + network_allowed -> injects system proxy
        let bridged = build_sanitized_env_inner(
            &empty,
            true,
            true,
            &empty,
            false,
            empty_host,
            mock_proxy,
        );
        assert_eq!(
            bridged.get("HTTP_PROXY").map(String::as_str),
            Some("http://127.0.0.1:6152")
        );
        assert_eq!(
            bridged.get("http_proxy").map(String::as_str),
            Some("http://127.0.0.1:6152")
        );
        assert_eq!(
            bridged.get("NO_PROXY").map(String::as_str),
            Some("localhost,127.0.0.1")
        );
    }

    #[test]
    fn build_sanitized_env_filters_proxy_overrides_and_mirrors_case() {
        let mut overrides = BTreeMap::new();
        overrides.insert("HTTP_PROXY".to_string(), "  http://127.0.0.1:7890  ".to_string());
        overrides.insert("NO_PROXY".to_string(), "localhost,127.0.0.1".to_string());
        // Non-proxy keys and malformed values must be rejected defensively
        overrides.insert("PATH".to_string(), "/evil/bin".to_string());
        overrides.insert("LD_PRELOAD".to_string(), "/tmp/evil.so".to_string());
        overrides.insert("OPENAI_API_KEY".to_string(), "sk-secret".to_string());
        overrides.insert("FOO_BAR".to_string(), "baz".to_string());
        overrides.insert("HTTPS_PROXY".to_string(), "   ".to_string());
        overrides.insert("ALL_PROXY".to_string(), "http://bad\nvalue".to_string());

        let host = |k: &str| match k {
            "PATH" => Some("/usr/bin".to_string()),
            "http_proxy" => Some("http://stale-host:1111".to_string()),
            _ => None,
        };
        let mut scutil_called = false;
        let env = build_sanitized_env_inner(
            &BTreeMap::new(),
            true,
            true,
            &overrides,
            false,
            host,
            || {
                scutil_called = true;
                parse_scutil_proxy_output(
                    "HTTPEnable : 1\nHTTPProxy : 127.0.0.1\nHTTPPort : 6152\n",
                )
            },
        );

        assert!(!scutil_called, "explicit proxy_env_overrides must suppress scutil bridge");
        assert_eq!(env.get("HTTP_PROXY").map(String::as_str), Some("http://127.0.0.1:7890"));
        assert_eq!(env.get("http_proxy").map(String::as_str), Some("http://127.0.0.1:7890"));
        assert_eq!(env.get("NO_PROXY").map(String::as_str), Some("localhost,127.0.0.1"));
        assert_eq!(env.get("no_proxy").map(String::as_str), Some("localhost,127.0.0.1"));
        let path_val = env.get("PATH").map(String::as_str).expect("PATH must remain set");
        assert!(path_val.starts_with("/usr/bin"), "unexpected PATH: {path_val}");
        assert!(!path_val.contains("/evil/bin"), "override PATH leaked: {path_val}");
        // F-09: network_allowed=false MUST NOT augment PATH with Homebrew / ~/.local/bin.
        let offline_env = build_sanitized_env_inner(
            &BTreeMap::new(),
            false,
            false,
            &BTreeMap::new(),
            true,
            host,
            BTreeMap::new,
        );
        assert_eq!(offline_env.get("PATH").map(String::as_str), Some("/usr/bin"));
        assert!(!env.contains_key("LD_PRELOAD"));
        assert!(!env.contains_key("OPENAI_API_KEY"));
        assert!(!env.contains_key("FOO_BAR"));
        assert!(!env.contains_key("HTTPS_PROXY"));
        assert!(!env.contains_key("ALL_PROXY"));
    }

    #[test]
    fn augment_path_and_network_cli_env_keys_include_xdg_pi_opencode_ego() {
        let augmented = augment_path_with_user_bins(
            Some("/usr/bin:/bin"),
            Some("/Users/tester"),
            |p| {
                p == Path::new("/opt/homebrew/bin")
                    || p == Path::new("/Users/tester/.local/bin")
            },
        )
        .expect("should produce augmented PATH");
        assert_eq!(
            augmented,
            "/usr/bin:/bin:/opt/homebrew/bin:/Users/tester/.local/bin"
        );

        let unchanged = augment_path_with_user_bins(
            Some("/usr/bin:/opt/homebrew/bin"),
            Some("/Users/tester"),
            |p| p == Path::new("/opt/homebrew/bin"),
        );
        assert_eq!(unchanged.as_deref(), Some("/usr/bin:/opt/homebrew/bin"));

        let mut allowlist = BTreeMap::new();
        allowlist.insert(
            "EGO_BROWSER_BIN".to_string(),
            "/Users/tester/.local/bin/ego-browser".to_string(),
        );
        let host = |k: &str| match k {
            "XDG_CONFIG_HOME" => Some("/Users/tester/.config".to_string()),
            "XDG_DATA_HOME" => Some("/Users/tester/.local/share".to_string()),
            "XDG_STATE_HOME" => Some("/Users/tester/.local/state".to_string()),
            "XDG_CACHE_HOME" => Some("/Users/tester/.cache".to_string()),
            "PI_CODING_AGENT_DIR" => Some("/Users/tester/.pi/agent".to_string()),
            "PI_CODING_AGENT_SESSION_DIR" => Some("/Users/tester/.pi/sessions".to_string()),
            "OPENCODE_CONFIG_DIR" => Some("/Users/tester/.config/opencode".to_string()),
            _ => None,
        };
        let env = build_sanitized_env_inner(
            &allowlist,
            true,
            false,
            &BTreeMap::new(),
            true,
            host,
            BTreeMap::new,
        );
        for key in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
            "PI_CODING_AGENT_DIR",
            "PI_CODING_AGENT_SESSION_DIR",
            "OPENCODE_CONFIG_DIR",
            "EGO_BROWSER_BIN",
        ] {
            assert!(env.contains_key(key), "expected {key} in sanitized env");
        }
    }
}
