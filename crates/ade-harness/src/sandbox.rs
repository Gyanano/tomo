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
];

fn build_sanitized_env(
    allowlist: &BTreeMap<String, String>,
    network_allowed: bool,
) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for key in SAFE_BASE_ENV_KEYS {
        if let Ok(val) = std::env::var(key) {
            env.insert((*key).to_string(), val);
        }
    }
    if network_allowed {
        for key in NETWORK_CLI_ENV_KEYS {
            if let Ok(val) = std::env::var(key) {
                env.insert((*key).to_string(), val);
            }
        }
    }
    // Copy explicit non-secret allowlist entries; block known credential env vars defensively.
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
        env.insert(k.clone(), v.clone());
    }
    env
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
            env: build_sanitized_env(&spec.env_allowlist, spec.network_allowed),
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
        lines.push(format!(
            "(allow file-write* (subpath \"{}\"))",
            escape_sbpl_str(&cwd_real.to_string_lossy())
        ));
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

        // Deny standard credential directories in canonical HOME.
        if let Ok(home) = std::env::var("HOME") {
            let home_real = canonicalize_existing_or_parent(Path::new(&home))?;
            for rel in [".ssh", ".aws", ".gnupg", ".config/gh"] {
                let target = home_real.join(rel);
                lines.push(format!(
                    "(deny file-read* (subpath \"{}\"))",
                    escape_sbpl_str(&target.to_string_lossy())
                ));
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
            env: build_sanitized_env(&spec.env_allowlist, spec.network_allowed),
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
