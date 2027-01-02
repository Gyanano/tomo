use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
    /// Bot homes and skill directories this process must not write, whatever `writable_paths`
    /// says. Empty means the process may write them.
    pub read_only_paths: Vec<PathBuf>,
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
    pub _profile_guard: Option<Arc<TempPath>>,
}

pub trait SandboxProvider: Send + Sync {
    fn tier(&self) -> SandboxTier;
    /// What this provider enforces for every command it prepares.
    fn capabilities(&self) -> IsolationCapabilities;
    /// What it enforces for this particular command (B16). Drivers report this one, because
    /// network access and writable paths differ per launch.
    fn enforced_for(&self, _spec: &CommandSpec) -> IsolationCapabilities {
        self.capabilities()
    }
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
    // Toolchain roots: `cargo` / `rustc` shims resolve toolchains and the offline registry here.
    "CARGO_HOME",
    "RUSTUP_HOME",
    // Windows minimal required environment keys (spec §6.3)
    "SystemRoot",
    "PATHEXT",
    "TEMP",
    "TMP",
    "APPDATA",
    "LOCALAPPDATA",
    "USERPROFILE",
    "USERNAME",
    "HOMEDRIVE",
    "HOMEPATH",
    "SystemDrive",
    "windir",
    "ComSpec",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    // Where Claude Code finds the shell it needs on Windows, when the user has set it.
    "CLAUDE_CODE_GIT_BASH_PATH",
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

const FALLBACK_SYSTEM_PATH: &str = if cfg!(windows) {
    r"C:\Windows\System32;C:\Windows;C:\Windows\System32\WindowsPowerShell\v1.0"
} else {
    "/usr/bin:/bin:/usr/sbin:/sbin"
};

/// Reads the proxy that Windows uses from the output of `reg query`.
#[cfg(any(windows, test))]
fn parse_windows_proxy(output: &str) -> BTreeMap<String, String> {
    let value = |name: &str| {
        output.lines().find_map(|line| {
            let mut words = line.trim().splitn(3, "    ");
            (words.next()? == name).then(|| words.nth(1).unwrap_or_default().trim().to_string())
        })
    };
    let mut out = BTreeMap::new();
    let server = value("ProxyServer").filter(|s| !s.is_empty());
    let (Some("0x1"), Some(server)) = (value("ProxyEnable").as_deref(), server) else {
        return out;
    };
    let address = |raw: &str| if raw.contains("://") { raw.to_string() } else { format!("http://{raw}") };
    let mut set = |key: &str, value: String| {
        out.insert(key.to_string(), value.clone());
        out.insert(key.to_lowercase(), value);
    };
    if server.contains('=') {
        for (kind, at) in server.split(';').filter_map(|part| part.split_once('=')) {
            match kind.trim() {
                "http" => set("HTTP_PROXY", address(at.trim())),
                "https" => set("HTTPS_PROXY", address(at.trim())),
                "socks" => set("ALL_PROXY", format!("socks5://{}", at.trim())),
                _ => {}
            }
        }
    } else {
        set("HTTP_PROXY", address(&server));
        set("HTTPS_PROXY", address(&server));
    }
    let mut direct = vec!["localhost".to_string(), "127.0.0.1".to_string(), "::1".to_string()];
    for entry in value("ProxyOverride").unwrap_or_default().split(';').map(str::trim) {
        // `<local>` and patterns such as `192.168.*` have no counterpart in the variables.
        let entry = entry.trim_start_matches('*');
        if !entry.is_empty() && !entry.contains(['<', '*']) && !direct.iter().any(|d| d == entry) {
            direct.push(entry.to_string());
        }
    }
    set("NO_PROXY", direct.join(","));
    out
}

/// The proxy may change while Tomo runs, for example when the user switches it on, so the answer
/// is kept for a short time only.
#[cfg(windows)]
fn detect_windows_system_proxy() -> BTreeMap<String, String> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static LAST: Mutex<Option<(Instant, BTreeMap<String, String>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, proxy)) = last.as_ref() {
        if at.elapsed() < Duration::from_secs(30) {
            return proxy.clone();
        }
    }
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    let out = ade_proto::os::command("reg").args(["query", key]).output();
    let proxy = out.map(|o| parse_windows_proxy(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default();
    *last = Some((Instant::now(), proxy.clone()));
    proxy
}

fn absolute_non_empty(raw: Option<&str>) -> Option<PathBuf> {
    let p = PathBuf::from(raw?.trim());
    p.is_absolute().then_some(p)
}

/// Lists `~/.nvm/versions/node/*/bin`, newest semantic version first.
fn list_nvm_node_bins(home: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(home.join(".nvm/versions/node")) else {
        return Vec::new();
    };
    let mut versions: Vec<(Vec<u64>, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            let nums = name
                .trim_start_matches('v')
                .split('.')
                .map(|part| part.parse::<u64>().ok())
                .collect::<Option<Vec<u64>>>()?;
            Some((nums, e.path().join("bin")))
        })
        .collect();
    versions.sort_by(|a, b| b.0.cmp(&a.0));
    versions.into_iter().map(|(_, bin)| bin).collect()
}

/// Appends well-known developer tool directories to `existing_path`. Existing entries keep their
/// order and precedence. Empty and relative entries are dropped: with a candidate tree as `cwd`
/// they would resolve to untrusted candidate-controlled binaries (F-09).
///
/// When `include_agent_cli_dirs` is `false` (used for offline verification and verify-program
/// validation), agent-writable app bins such as `~/.gemini/antigravity/bin` are excluded so a
/// Bot granted write access to `~/.gemini` can never shadow a verification executable (R1-03).
fn is_bot_writable_path(dir: &Path, home: Option<&Path>) -> bool {
    let codex_app_res = Path::new("/Applications/Codex.app/Contents/Resources");
    let canon_dir = ade_proto::os::canonicalize(dir).ok();
    let matches_target = |target: &Path| {
        if dir.starts_with(target) {
            return true;
        }
        if let Some(ref cd) = canon_dir {
            if cd.starts_with(target) {
                return true;
            }
            if let Ok(canon_target) = ade_proto::os::canonicalize(target) {
                if cd.starts_with(&canon_target) {
                    return true;
                }
            }
        }
        false
    };
    if matches_target(codex_app_res) {
        return true;
    }
    let Some(hp) = home else {
        return false;
    };
    const BOT_WRITABLE_SUBDIRS: &[&str] = &[
        ".gemini",
        ".claude",
        ".codex",
        ".opencode",
        ".pi",
        "Library/Application Support/Antigravity",
        ".config/opencode",
        ".local/share/opencode",
        ".local/state/opencode",
        ".cache/opencode",
    ];
    BOT_WRITABLE_SUBDIRS
        .iter()
        .map(|sub| hp.join(sub))
        .chain(crate::engines::acp_engines().iter().flat_map(|e| e.homes(hp)))
        .any(|dir| matches_target(&dir))
}

/// Folders of tools that an installer may have added to `PATH` after Tomo was started.
fn windows_tool_dirs(var: impl Fn(&str) -> Option<PathBuf>) -> Vec<PathBuf> {
    [
        ("APPDATA", "npm"),
        ("LOCALAPPDATA", "pnpm"),
        ("LOCALAPPDATA", "Volta/bin"),
        ("LOCALAPPDATA", "Microsoft/WinGet/Links"),
        ("LOCALAPPDATA", "Programs/Git/cmd"),
        ("USERPROFILE", "scoop/shims"),
        ("ProgramFiles", "nodejs"),
        ("ProgramFiles", "Git/cmd"),
    ]
    .into_iter()
    .filter_map(|(base, rel)| Some(var(base)?.join(rel)))
    .collect()
}

fn augment_path_with_user_bins(
    existing_path: Option<&str>,
    home: Option<&str>,
    cargo_home: Option<&str>,
    include_agent_cli_dirs: bool,
    dir_exists: impl Fn(&Path) -> bool,
    nvm_bins: impl Fn(&Path) -> Vec<PathBuf>,
) -> Option<String> {
    let base = existing_path
        .filter(|p| !p.trim().is_empty())
        .unwrap_or(FALLBACK_SYSTEM_PATH);
    let home_path = absolute_non_empty(home);
    let agent_cli_dirs: Vec<PathBuf> = {
        let mut list = Vec::new();
        if let Some(ref hp) = home_path {
            list.push(hp.join(".gemini/antigravity/bin"));
            list.push(hp.join("Library/Application Support/Antigravity/bin"));
            list.push(hp.join(".opencode/bin"));
            let engines = crate::engines::acp_engines().iter().flat_map(|e| &e.folders);
            list.extend(engines.map(|f| hp.join(format!(".{f}/bin"))));
        }
        list.push(PathBuf::from("/Applications/Codex.app/Contents/Resources"));
        list
    };
    let mut parts: Vec<PathBuf> = std::env::split_paths(base)
        .filter(|d| {
            d.is_absolute()
                && (include_agent_cli_dirs || !is_bot_writable_path(d, home_path.as_deref()))
        })
        .collect();

    let mut candidates = if cfg!(windows) {
        let mut dirs = windows_tool_dirs(|key| std::env::var_os(key).map(PathBuf::from));
        dirs.extend(ade_proto::os::registry_path());
        dirs
    } else {
        vec![PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]
    };
    if let Some(ch) = absolute_non_empty(cargo_home) {
        candidates.push(ch.join("bin"));
    }
    if let Some(ref hp) = home_path {
        for rel in [".cargo/bin", ".local/bin", ".bun/bin", ".volta/bin"] {
            candidates.push(hp.join(rel));
        }
        candidates.extend(nvm_bins(hp));
    }
    if include_agent_cli_dirs {
        candidates.extend(agent_cli_dirs.iter().cloned());
    }

    for cand in candidates {
        if !include_agent_cli_dirs && is_bot_writable_path(&cand, home_path.as_deref()) {
            continue;
        }
        if !parts.contains(&cand) && dir_exists(&cand) {
            parts.push(cand);
        }
    }
    std::env::join_paths(parts)
        .ok()
        .map(|s| s.to_string_lossy().to_string())
}

/// Effective tool search `PATH` for CLI driver discovery and online agent launches, including
/// agent app bin directories even when macOS launches the app with the minimal GUI `PATH`.
pub fn effective_tool_path() -> String {
    let host_env = |key: &str| std::env::var(key).ok();
    augment_path_with_user_bins(
        host_env("PATH").as_deref(),
        host_env("HOME").as_deref(),
        host_env("CARGO_HOME").as_deref(),
        true,
        |p| p.is_dir(),
        list_nvm_node_bins,
    )
    .unwrap_or_else(|| FALLBACK_SYSTEM_PATH.to_string())
}

/// Effective verification `PATH` shared by offline Seatbelt verification and
/// `validate_verify_program()`, excluding agent-writable CLI directories (F-09 / R1-03).
pub fn effective_verify_path() -> String {
    let host_env = |key: &str| std::env::var(key).ok();
    augment_path_with_user_bins(
        host_env("PATH").as_deref(),
        host_env("HOME").as_deref(),
        host_env("CARGO_HOME").as_deref(),
        false,
        |p| p.is_dir(),
        list_nvm_node_bins,
    )
    .unwrap_or_else(|| FALLBACK_SYSTEM_PATH.to_string())
}

/// Resolves a bare executable name on [`effective_tool_path`].
pub fn find_on_effective_tool_path(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains('/') || name.contains('\\') {
        return None;
    }
    std::env::split_paths(&effective_tool_path())
        .flat_map(|dir| ade_proto::os::program_files(&dir, name))
        .find(|candidate| crate::driver::is_executable_file(candidate))
}

/// Resolves a bare executable name on [`effective_verify_path`], matching what offline
/// sandboxed verification executes (F-09 / R1-03).
pub fn find_on_effective_verify_path(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains('/') || name.contains('\\') {
        return None;
    }
    std::env::split_paths(&effective_verify_path())
        .flat_map(|dir| ade_proto::os::program_files(&dir, name))
        .find(|candidate| crate::driver::is_executable_file(candidate))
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
    // GUI launches (macOS Tomo.app) start with a minimal PATH. Only online agent commands include
    // agent-writable CLI directories; offline verification excludes them so verify_program matches
    // trusted toolchain binaries only (F-09 / R1-03).
    if let Some(augmented) = augment_path_with_user_bins(
        env.get("PATH").map(String::as_str),
        env.get("HOME").map(String::as_str),
        env.get("CARGO_HOME").map(String::as_str),
        network_allowed,
        |p| p.is_dir(),
        list_nvm_node_bins,
    ) {
        env.insert("PATH".to_string(), augmented);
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
    #[cfg(windows)]
    {
        detect_windows_system_proxy()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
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
    #[cfg(windows)]
    {
        build_sanitized_env_inner(
            allowlist,
            network_allowed,
            auto_system_proxy,
            proxy_env_overrides,
            false,
            host_env,
            detect_windows_system_proxy,
        )
    }
    #[cfg(not(any(target_os = "macos", windows)))]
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
        return Ok(ade_proto::os::canonicalize(p)?);
    }
    if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
        if parent.exists() {
            return Ok(ade_proto::os::canonicalize(parent)?.join(name));
        }
    }
    Ok(p.to_path_buf())
}

/// Denies writes to `path` and everything below it. A subpath rule alone is not enough: renaming a
/// parent directory into a writable place would move the content out from under the rule.
#[cfg(target_os = "macos")]
fn push_read_only_rules(lines: &mut Vec<String>, path: &Path) {
    let quoted = |p: &Path| escape_sbpl_str(&p.to_string_lossy());
    lines.push(format!("(deny file-write* (subpath \"{}\"))", quoted(path)));
    for parent in path.ancestors().skip(1).filter(|p| p.parent().is_some()) {
        lines.push(format!("(deny file-write-unlink (literal \"{}\"))", quoted(parent)));
    }
}

/// Probes whether macOS `sandbox-exec` (Seatbelt) can apply a profile in this process.
/// Returns `false` when nested inside an outer Seatbelt sandbox or on non-macOS hosts.
pub fn seatbelt_can_apply() -> bool {
    static CAN_APPLY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CAN_APPLY.get_or_init(|| {
        #[cfg(target_os = "macos")]
        {
            if !Path::new("/usr/bin/sandbox-exec").exists() {
                return false;
            }
            std::process::Command::new("/usr/bin/sandbox-exec")
                .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    })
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
            // A pseudo terminal this process tree opened itself. The kernel issues the extension
            // to whoever opens /dev/ptmx, so terminals of other programs stay out of reach.
            "(allow file-write* file-ioctl (require-all (regex #\"^/dev/ttys[0-9]+$\") (extension \"com.apple.sandbox.pty\")))".to_string(),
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

        // B08 & J1: only the kernel writes Git metadata anywhere (including inside extra writable dirs).
        lines.push("(deny file-write* (regex #\"/\\.git($|/)\"))".to_string());
        // Tests and package managers create repositories of their own in the temp folder.
        lines.push(format!(
            "(allow file-write* (subpath \"{}\"))",
            escape_sbpl_str(&scratch_dir(&cwd_real).to_string_lossy())
        ));
        for cache in crate::driver::caches_with_repositories() {
            if spec.writable_paths.iter().any(|w| cache.starts_with(w)) {
                lines.push(format!(
                    "(allow file-write* (subpath \"{}\"))",
                    escape_sbpl_str(&canonicalize_existing_or_parent(&cache)?.to_string_lossy())
                ));
            }
        }
        push_read_only_rules(&mut lines, &cwd_real.join(".git"));
        for path in &spec.read_only_paths {
            // A symlinked directory is protected both as a link and as its target.
            push_read_only_rules(&mut lines, path);
            push_read_only_rules(&mut lines, &canonicalize_existing_or_parent(path)?);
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
            // Name lookups go through a local socket and would still carry data out.
            lines.push(
                "(deny network-outbound (literal \"/private/var/run/mDNSResponder\"))".to_string(),
            );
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

/// Temp folder of one workspace. The path is short because Unix socket paths are limited, and
/// stable because processes started in an earlier turn may still use it.
#[cfg(target_os = "macos")]
fn scratch_dir(cwd_real: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    cwd_real.hash(&mut hash);
    PathBuf::from(format!("/private/tmp/tomo-ws-{:016x}", hash.finish()))
}

/// Returns false when the folder cannot be used, for example because a link is in its place.
#[cfg(target_os = "macos")]
fn create_scratch_dir(path: &Path) -> bool {
    use std::os::unix::fs::DirBuilderExt;
    let _ = std::fs::DirBuilder::new().mode(0o700).create(path);
    std::fs::symlink_metadata(path).is_ok_and(|m| is_own_dir(&m))
}

/// `meta` must come from `symlink_metadata`, so that a link never counts as a folder.
#[cfg(target_os = "macos")]
fn is_own_dir(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.is_dir() && meta.uid() == nix::unistd::getuid().as_raw()
}

/// Deletes the temp folder that the sandbox created for a workspace. Call it only after the
/// workspace itself is gone and its processes have stopped. `workspace_real` is the canonical path
/// the workspace had. It is not resolved again, because a link that took its place, or the place of
/// a parent, could lead to the temp folder of another workspace. A missing folder is a success.
/// Anything else, such as a link or a folder of another user, is left alone and reported.
pub fn remove_scratch_dir(workspace_real: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::io::{Error, ErrorKind};
        let scratch = scratch_dir(workspace_real);
        let meta = match std::fs::symlink_metadata(&scratch) {
            Ok(meta) => meta,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if !is_own_dir(&meta) {
            return Err(Error::other(format!("{} is not a folder of this user", scratch.display())));
        }
        // Does not follow links, neither inside the folder nor one swapped in after the check.
        std::fs::remove_dir_all(&scratch)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = workspace_real;
        Ok(())
    }
}

#[cfg(target_os = "macos")]
impl SandboxProvider for MacOsSeatbeltSandbox {
    fn tier(&self) -> SandboxTier {
        SandboxTier::NativeLightweight
    }

    fn capabilities(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            tier: SandboxTier::NativeLightweight,
            network_denied: false,
            // The profile always leaves /private/tmp writable, which other attempts share.
            workspace_only_write: false,
            git_dir_readonly: true,
            bot_home_readonly: false,
            denies_credential_read: true,
            denies_kernel_port: true,
            kills_process_tree: true,
            provider_name: "MacOsSeatbelt".to_string(),
            detail: "macOS sandbox-exec SBPL with mandatory realpath normalization".to_string(),
        }
    }

    fn enforced_for(&self, spec: &CommandSpec) -> IsolationCapabilities {
        IsolationCapabilities {
            network_denied: !spec.network_allowed,
            // Shared skills are read-only in every turn, homes of the Bots only in some.
            bot_home_readonly: spec.read_only_paths.iter().any(|p| p.components().any(|c| c.as_os_str() == "bots")),
            ..self.capabilities()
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
        let scratch = scratch_dir(&canonicalize_existing_or_parent(&spec.cwd)?);
        let tmpdir = if create_scratch_dir(&scratch) {
            scratch.to_string_lossy().into_owned()
        } else {
            "/private/tmp".to_string()
        };
        env.insert("TMPDIR".to_string(), tmpdir);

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
            _profile_guard: Some(Arc::new(temp_path)),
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
            // Not implemented yet, so nothing is enforced.
            network_denied: false,
            workspace_only_write: false,
            git_dir_readonly: false,
            bot_home_readonly: false,
            denies_credential_read: true,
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

/// Runs turns on Windows. There is no system sandbox: a turn works in its own workspace and all its
/// processes end with it, but nothing keeps a command from other files of the user. The tier says
/// what a turn may ask for; the capabilities say what is enforced, and the UI shows those.
#[derive(Default)]
pub struct WindowsLightweightProvider;

impl SandboxProvider for WindowsLightweightProvider {
    fn tier(&self) -> SandboxTier {
        SandboxTier::NativeLightweight
    }

    fn capabilities(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            tier: SandboxTier::NativeLightweight,
            network_denied: false,
            workspace_only_write: false,
            git_dir_readonly: false,
            bot_home_readonly: false,
            denies_credential_read: false,
            denies_kernel_port: false,
            kills_process_tree: true,
            provider_name: "WindowsJob".to_string(),
            detail: "Process tree in a job object; no OS file or network confinement".to_string(),
        }
    }

    fn is_available(&self) -> bool {
        cfg!(windows)
    }

    fn prepare(&self, spec: &CommandSpec) -> Result<PreparedCommand, HarnessError> {
        let mut prepared = LocalTrustedSandbox.prepare(spec)?;
        // Claude Code runs its commands in Git Bash and does not find every installation of it.
        let bash = ade_proto::os::shell();
        if Path::new(&bash).is_absolute() {
            prepared.env.entry("CLAUDE_CODE_GIT_BASH_PATH".to_string()).or_insert(bash);
        }
        Ok(prepared)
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
            // Not implemented yet, so nothing is enforced.
            network_denied: false,
            workspace_only_write: false,
            git_dir_readonly: false,
            bot_home_readonly: false,
            denies_credential_read: true,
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
        if WindowsLightweightProvider.is_available() {
            return Box::new(WindowsLightweightProvider);
        }
        let _ = (LinuxLightweightProvider, ContainerOrRemoteProvider);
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
    fn reads_the_proxy_of_windows() {
        let one = "\r\nHKEY_CURRENT_USER\\Software\r\n    ProxyEnable    REG_DWORD    0x1\r\n    ProxyServer    REG_SZ    127.0.0.1:7890\r\n    ProxyOverride    REG_SZ    localhost;192.168.*;*.corp.cn;<local>\r\n";
        let env = parse_windows_proxy(one);
        assert_eq!(env["HTTPS_PROXY"], "http://127.0.0.1:7890");
        assert_eq!(env["http_proxy"], "http://127.0.0.1:7890");
        assert_eq!(env["NO_PROXY"], "localhost,127.0.0.1,::1,.corp.cn");
        assert!(parse_windows_proxy(&one.replace("0x1", "0x0")).is_empty());
        let each = one.replace("127.0.0.1:7890", "http=a:1;https=b:2;socks=c:3");
        let env = parse_windows_proxy(&each);
        assert_eq!([&env["HTTP_PROXY"], &env["HTTPS_PROXY"], &env["ALL_PROXY"]], ["http://a:1", "http://b:2", "socks5://c:3"]);
        assert!(parse_windows_proxy("").is_empty());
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

    #[cfg(unix)]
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
        // F-09: offline and online commands MUST search the exact same PATH.
        let offline_env = build_sanitized_env_inner(
            &BTreeMap::new(),
            false,
            false,
            &BTreeMap::new(),
            true,
            host,
            BTreeMap::new,
        );
        assert_eq!(offline_env.get("PATH").map(String::as_str), Some(path_val));
        assert!(!env.contains_key("LD_PRELOAD"));
        assert!(!env.contains_key("OPENAI_API_KEY"));
        assert!(!env.contains_key("FOO_BAR"));
        assert!(!env.contains_key("HTTPS_PROXY"));
        assert!(!env.contains_key("ALL_PROXY"));
    }

    #[cfg(unix)]
    #[test]
    fn augment_path_and_network_cli_env_keys_include_xdg_pi_opencode_ego() {
        let no_nvm = |_: &Path| Vec::new();
        let augmented = augment_path_with_user_bins(
            Some("/usr/bin:/bin"),
            Some("/Users/tester"),
            None,
            true,
            |p| {
                p == Path::new("/opt/homebrew/bin")
                    || p == Path::new("/Users/tester/.local/bin")
            },
            no_nvm,
        )
        .expect("should produce augmented PATH");
        assert_eq!(
            augmented,
            "/usr/bin:/bin:/opt/homebrew/bin:/Users/tester/.local/bin"
        );

        let unchanged = augment_path_with_user_bins(
            Some("/usr/bin:/opt/homebrew/bin"),
            Some("/Users/tester"),
            None,
            true,
            |p| p == Path::new("/opt/homebrew/bin"),
            no_nvm,
        );
        assert_eq!(unchanged.as_deref(), Some("/usr/bin:/opt/homebrew/bin"));

        // Full candidate order; existing entries keep precedence and relative entries are dropped.
        let full = augment_path_with_user_bins(
            Some(".:bin:/Users/tester/.local/bin:/usr/bin"),
            Some("/Users/tester"),
            Some("/opt/cargo"),
            true,
            |_| true,
            |h| vec![h.join("nvm22/bin"), h.join("nvm20/bin")],
        )
        .unwrap();
        let of_engines = |dir: &&str| crate::engines::acp_engines().iter().any(|e| dir.starts_with(&format!("/Users/tester/.{}/bin", e.folders[0])));
        assert_eq!(full.split(':').filter(of_engines).count(), crate::engines::acp_engines().len());
        let extra: Vec<String> = crate::engines::acp_engines().iter().flat_map(|e| &e.folders).map(|f| format!("/Users/tester/.{f}/bin")).collect();
        assert_eq!(
            full.split(':').filter(|d| !extra.iter().any(|e| e == d)).collect::<Vec<_>>(),
            vec![
                "/Users/tester/.local/bin",
                "/usr/bin",
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/opt/cargo/bin",
                "/Users/tester/.cargo/bin",
                "/Users/tester/.bun/bin",
                "/Users/tester/.volta/bin",
                "/Users/tester/nvm22/bin",
                "/Users/tester/nvm20/bin",
                "/Users/tester/.gemini/antigravity/bin",
                "/Users/tester/Library/Application Support/Antigravity/bin",
                "/Users/tester/.opencode/bin",
                "/Applications/Codex.app/Contents/Resources",
            ]
        );

        // Offline verification excludes agent-writable CLI directories (R1-03).
        let verify_only = augment_path_with_user_bins(
            Some(".:bin:/Users/tester/.local/bin:/usr/bin"),
            Some("/Users/tester"),
            Some("/opt/cargo"),
            false,
            |_| true,
            |h| vec![h.join("nvm22/bin"), h.join("nvm20/bin")],
        )
        .unwrap();
        let verify_dirs: Vec<&str> = verify_only.split(':').collect();
        assert!(!verify_dirs.contains(&"/Users/tester/.gemini/antigravity/bin"));
        assert!(!verify_dirs.contains(&"/Users/tester/Library/Application Support/Antigravity/bin"));
        assert!(!verify_dirs.contains(&"/Users/tester/.opencode/bin"));
        assert!(!verify_dirs.contains(&"/Applications/Codex.app/Contents/Resources"));
        assert!(verify_dirs.contains(&"/Users/tester/.cargo/bin"));

        // R1-03: Even if PATH or CARGO_HOME points to an agent-writable dir, offline verify strips it.
        let poisoned = augment_path_with_user_bins(
            Some("/usr/bin:/Users/tester/.opencode/bin"),
            Some("/Users/tester"),
            Some("/Users/tester/.opencode"),
            false,
            |_| true,
            no_nvm,
        )
        .unwrap();
        let poisoned_dirs: Vec<&str> = poisoned.split(':').collect();
        assert!(!poisoned_dirs.contains(&"/Users/tester/.opencode/bin"));

        // R1-03: Symlinked bin directories pointing into bot-writable folders are also excluded.
        #[cfg(unix)]
        {
            let tmp = tempfile::tempdir().unwrap();
            let fake_home = tmp.path();
            let opencode_bin = fake_home.join(".opencode/bin");
            let local_dir = fake_home.join(".local");
            std::fs::create_dir_all(&opencode_bin).unwrap();
            std::fs::create_dir_all(&local_dir).unwrap();
            let local_bin_link = local_dir.join("bin");
            std::os::unix::fs::symlink(&opencode_bin, &local_bin_link).unwrap();
            let sym_path = augment_path_with_user_bins(
                Some("/usr/bin"),
                fake_home.to_str(),
                None,
                false,
                |p| p.is_dir(),
                no_nvm,
            )
            .unwrap();
            let link_str = local_bin_link.to_string_lossy().to_string();
            let sym_dirs: Vec<&str> = sym_path.split(':').collect();
            assert!(
                !sym_dirs.contains(&link_str.as_str()),
                "symlinked bot-writable dir leaked into offline PATH: {sym_path}"
            );
        }

        // A missing PATH still resolves system binaries.
        let no_path =
            augment_path_with_user_bins(None, None, None, false, |_| false, no_nvm).unwrap();
        assert_eq!(no_path, FALLBACK_SYSTEM_PATH);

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

    #[test]
    fn nvm_node_bins_sort_newest_semver_first() {
        let tmp = tempfile::tempdir().unwrap();
        for v in ["v9.11.2", "v22.3.0", "v22.12.1", "system"] {
            std::fs::create_dir_all(tmp.path().join(".nvm/versions/node").join(v).join("bin"))
                .unwrap();
        }
        let names: Vec<String> = list_nvm_node_bins(tmp.path())
            .iter()
            .map(|p| {
                let version_dir = p.parent().unwrap();
                version_dir.file_name().unwrap().to_string_lossy().to_string()
            })
            .collect();
        assert_eq!(names, vec!["v22.12.1", "v22.3.0", "v9.11.2"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn offline_seatbelt_env_reaches_cargo_and_homebrew_bins() {
        let home = tempfile::tempdir().unwrap();
        let home_str = home.path().to_string_lossy().to_string();
        let cargo_bin = home.path().join(".cargo").join("bin");
        std::fs::create_dir_all(&cargo_bin).unwrap();
        let gui_host = |k: &str| match k {
            "PATH" => Some("/usr/bin:/bin:/usr/sbin:/sbin".to_string()),
            "HOME" => Some(home_str.clone()),
            "RUSTUP_HOME" => Some("/custom/rustup".to_string()),
            _ => None,
        };
        let env = build_sanitized_env_inner(
            &BTreeMap::new(),
            false,
            false,
            &BTreeMap::new(),
            true,
            gui_host,
            BTreeMap::new,
        );
        let path = env.get("PATH").unwrap();
        let dirs: Vec<PathBuf> = std::env::split_paths(path).collect();
        assert_eq!(dirs[0], PathBuf::from("/usr/bin"));
        assert!(dirs.contains(&cargo_bin), "offline PATH misses ~/.cargo/bin: {path}");
        if Path::new("/opt/homebrew/bin").is_dir() {
            assert!(dirs.contains(&PathBuf::from("/opt/homebrew/bin")));
        }
        assert_eq!(env.get("RUSTUP_HOME").map(String::as_str), Some("/custom/rustup"));

        // The real offline Seatbelt command carries the same PATH validation uses.
        let ws = tempfile::tempdir().unwrap();
        let spec = CommandSpec {
            program: "cargo".to_string(),
            args: vec!["test".to_string()],
            cwd: ws.path().to_path_buf(),
            env_allowlist: BTreeMap::new(),
            network_allowed: false,
            writable_paths: vec![],
            denied_read_paths: vec![],
            kernel_port: None,
            read_only_cwd: false,
            read_only_paths: vec![],
            auto_system_proxy: false,
            proxy_env_overrides: BTreeMap::new(),
        };
        let prepared = MacOsSeatbeltSandbox.prepare(&spec).unwrap();
        assert_eq!(prepared.env.get("PATH"), Some(&effective_verify_path()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn removing_a_scratch_dir_spares_other_workspaces_and_link_targets() {
        use std::os::unix::fs::symlink;
        let root_guard = tempfile::tempdir().unwrap();
        let root = ade_proto::os::canonicalize(root_guard.path()).unwrap();
        // Same folder name under two parents, as in two projects.
        let (one, two) = (root.join("a/ws-1"), root.join("b/ws-1"));
        let scratch_of = |ws: &Path| {
            std::fs::create_dir_all(ws).unwrap();
            let scratch = scratch_dir(&ade_proto::os::canonicalize(ws).unwrap());
            assert!(create_scratch_dir(&scratch));
            std::fs::write(scratch.join("file"), "x").unwrap();
            scratch
        };
        let (scratch_one, scratch_two) = (scratch_of(&one), scratch_of(&two));
        let outside = root.join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), "x").unwrap();

        // Links inside the folder disappear, their targets stay. The workspace is already gone, and
        // a parent that now links to another project does not redirect the deletion.
        symlink(&outside, scratch_one.join("link")).unwrap();
        std::fs::remove_dir_all(root.join("a")).unwrap();
        symlink(root.join("b"), root.join("a")).unwrap();
        remove_scratch_dir(&one).unwrap();
        assert!(!scratch_one.exists());
        assert!(scratch_two.join("file").exists());
        assert!(outside.join("keep").exists());
        remove_scratch_dir(&one).unwrap();

        // A link in place of the folder itself is reported and neither followed nor removed.
        symlink(&outside, &scratch_one).unwrap();
        let refused = remove_scratch_dir(&one);
        let link_kept = scratch_one.is_symlink();
        std::fs::remove_file(&scratch_one).unwrap();
        assert!(refused.is_err() && link_kept);
        assert!(outside.join("keep").exists());

        remove_scratch_dir(&two).unwrap();
        assert!(!scratch_two.exists());
    }
}
