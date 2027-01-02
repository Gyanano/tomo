use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
#[cfg(not(unix))]
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};

use ade_harness::driver::split_legacy_agy_model;
use ade_harness::{
    detect_installed_editors, find_on_effective_verify_path, is_secret_env_key, parse_editor_spec, validate_mcp_server_spec,
    ApiVendor, McpServerSpec, McpTransport,
};
use serde::{Deserialize, Serialize};
#[cfg(not(unix))]
use tempfile::NamedTempFile;
use tracing::warn;

use crate::verify::DEFAULT_VERIFY_TIMEOUT;

#[cfg(unix)]
static SETTINGS_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub const ALLOWED_LANGUAGES: &[&str] = &["auto", "en", "zh-CN"];
pub const ALLOWED_THEMES: &[&str] = &["dark", "light", "system"];
/// Engines that a Bot can have: those above and the ones that speak the Agent Client Protocol.
pub fn is_bot_driver(driver: &str) -> bool {
    ALLOWED_BOT_DRIVERS.contains(&driver) || ade_harness::acp_engine(driver).is_some()
}

/// Maps retired CLI driver IDs to their replacement: `gemini` and `cursor` are now served by `agy`.
/// `gemini_api` (Direct API) is a separate driver and stays unchanged.
pub fn canonical_driver_id(driver: &str) -> &str {
    match driver {
        "gemini" | "cursor" => "agy",
        other => other,
    }
}

pub const ALLOWED_SANDBOX_TIERS: &[&str] = &["native", "local"];
pub const ALLOWED_WORKFLOW_MODES: &[&str] = &["single", "compare", "fullstack_dag"];
pub const ALLOWED_BOT_AVATARS: &[&str] = &[
    // Nano Banana built-in Opus 2B-style avatars
    "avatar-arch",
    "avatar-codex",
    "avatar-ui",
    "avatar-ops",
    "avatar-sec",
    "avatar-mock",
    // Legacy built-in keys kept for backward compatibility
    "octopus-coral",
    "jelly-violet",
    "otter-sky",
    "fox-amber",
    "owl-emerald",
];

/// Validates a custom uploaded avatar filename (`<16..=32 lowercase hex>.(png|jpg|webp)`).
pub fn is_valid_custom_avatar_file(file: &str) -> bool {
    let Some((stem, ext)) = file.rsplit_once('.') else {
        return false;
    };
    if !matches!(ext, "png" | "jpg" | "webp") {
        return false;
    }
    (16..=32).contains(&stem.len())
        && stem
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub const KIT_COLORS: &[&str] = &[
    "coral", "sky", "pearl", "amber", "iris", "mint", "rose", "aqua", "lime", "chalk",
];
pub const KIT_HEADS: &[&str] = &["none", "comms", "studio", "beret", "crown", "sprout"];
pub const KIT_EYES: &[&str] = &["none", "frame", "round", "visor"];
pub const KIT_BODIES: &[&str] = &["none", "shield", "bow", "heart", "code"];
pub const KIT_SIDES: &[&str] = &["none", "bolt", "sparkle", "planet", "music", "bubble"];

/// Validates modular vector avatar IDs (`kit:<color>:<head>:<eyes>:<body>:<side>`).
pub fn is_valid_kit_avatar(avatar: &str) -> bool {
    let parts: Vec<&str> = avatar.split(':').collect();
    if parts.len() != 6 || parts[0] != "kit" {
        return false;
    }
    KIT_COLORS.contains(&parts[1])
        && KIT_HEADS.contains(&parts[2])
        && KIT_EYES.contains(&parts[3])
        && KIT_BODIES.contains(&parts[4])
        && KIT_SIDES.contains(&parts[5])
}

/// Validates a built-in avatar key, a `custom:<file>` upload, or a modular `kit:` vector avatar.
pub fn is_valid_bot_avatar(avatar: &str) -> bool {
    if ALLOWED_BOT_AVATARS.contains(&avatar) {
        return true;
    }
    if let Some(file) = avatar.strip_prefix("custom:") {
        return is_valid_custom_avatar_file(file);
    }
    is_valid_kit_avatar(avatar)
}
pub const ALLOWED_BOT_DRIVERS: &[&str] = &[
    "claude",
    "codex",
    "agy",
    "opencode",
    "pi",
    "dsh",
    "openai_api",
    "anthropic_api",
    "gemini_api",
    "deepseek_api",
    "mock",
];
pub const ALLOWED_REASONING_EFFORTS: &[&str] = &["off", "low", "medium", "high", "xhigh"];
pub const API_KEY_CLEAR_SENTINEL: &str = "__TOMO_CLEAR_KEY__";
pub const MAX_MCP_SERVERS: usize = 32;
pub const MAX_WORKFLOWS: usize = 20;
pub const MAX_BOTS: usize = 20;
pub const MAX_ALLOWED_REPO_PATHS: usize = 16;
pub const MAX_BOT_SKILLS: usize = 32;
pub const MAX_CHAT_CATEGORIES: usize = 64;
pub const MAX_CHAT_GROUPS: usize = 64;
pub const MAX_PINNED_CHANNELS: usize = 64;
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
    "powershell",
    "pwsh",
    "wsl",
    "wscript",
    "cscript",
    "mshta",
    "rundll32",
    "py",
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
pub(crate) struct OwnedTempFileGuard<'a> {
    dir_fd: &'a std::os::fd::OwnedFd,
    name: String,
    armed: bool,
}

#[cfg(unix)]
impl<'a> OwnedTempFileGuard<'a> {
    pub(crate) fn new(dir_fd: &'a std::os::fd::OwnedFd, name: String) -> Self {
        Self {
            dir_fd,
            name,
            armed: true,
        }
    }

    pub(crate) fn disarm(&mut self) {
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
    #[serde(default)]
    pub default_repo_path: Option<String>,
    #[serde(default)]
    pub allowed_repo_paths: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub model_override: String,
    #[serde(default)]
    pub reasoning_effort: String,
    #[serde(default)]
    pub soft_context_budget: Option<u64>,
    /// Built-in Tomo platform skills switched off for this bot. Empty means all are on.
    #[serde(default)]
    pub disabled_builtin_skills: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiProviderConfig {
    pub enabled: bool,
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    pub reasoning_effort: String,
}

impl Default for ApiProviderConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            api_key: String::new(),
            base_url: String::new(),
            model: String::new(),
            reasoning_effort: "medium".to_string(),
        }
    }
}

impl ApiProviderConfig {
    fn for_vendor(vendor: ApiVendor) -> Self {
        Self {
            enabled: false,
            api_key: String::new(),
            base_url: String::new(),
            model: vendor.default_model().to_string(),
            reasoning_effort: "medium".to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiProvidersSettings {
    pub openai: ApiProviderConfig,
    pub anthropic: ApiProviderConfig,
    pub gemini: ApiProviderConfig,
    pub deepseek: ApiProviderConfig,
}

impl Default for ApiProvidersSettings {
    fn default() -> Self {
        Self {
            openai: ApiProviderConfig::for_vendor(ApiVendor::OpenAi),
            anthropic: ApiProviderConfig::for_vendor(ApiVendor::Anthropic),
            gemini: ApiProviderConfig::for_vendor(ApiVendor::Gemini),
            deepseek: ApiProviderConfig::for_vendor(ApiVendor::DeepSeek),
        }
    }
}

impl ApiProvidersSettings {
    pub fn get(&self, vendor: ApiVendor) -> &ApiProviderConfig {
        match vendor {
            ApiVendor::OpenAi => &self.openai,
            ApiVendor::Anthropic => &self.anthropic,
            ApiVendor::Gemini => &self.gemini,
            ApiVendor::DeepSeek => &self.deepseek,
        }
    }

    pub fn get_mut(&mut self, vendor: ApiVendor) -> &mut ApiProviderConfig {
        match vendor {
            ApiVendor::OpenAi => &mut self.openai,
            ApiVendor::Anthropic => &mut self.anthropic,
            ApiVendor::Gemini => &mut self.gemini,
            ApiVendor::DeepSeek => &mut self.deepseek,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinearTrackerConfig {
    pub enabled: bool,
    pub api_key: String,
    pub team_key: String,
    pub team_keys: Vec<String>,
}

impl LinearTrackerConfig {
    pub fn effective_team_keys(&self) -> Vec<String> {
        let mut out = Vec::new();
        for raw in &self.team_keys {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && !out.iter().any(|x: &String| x == trimmed) {
                out.push(trimmed.to_string());
            }
        }
        if out.is_empty() {
            let single = self.team_key.trim();
            if !single.is_empty() {
                out.push(single.to_string());
            }
        }
        out
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitHubTrackerConfig {
    pub enabled: bool,
    pub token: String,
    pub default_repo: String,
    pub repos: Vec<String>,
}

impl GitHubTrackerConfig {
    pub fn effective_repos(&self) -> Vec<String> {
        let mut out = Vec::new();
        for raw in &self.repos {
            let trimmed = raw.trim().trim_matches('/');
            if !trimmed.is_empty() && !out.iter().any(|x: &String| x == trimmed) {
                out.push(trimmed.to_string());
            }
        }
        if out.is_empty() {
            let single = self.default_repo.trim().trim_matches('/');
            if !single.is_empty() {
                out.push(single.to_string());
            }
        }
        out
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackerIntegrationsSettings {
    pub linear: LinearTrackerConfig,
    pub github: GitHubTrackerConfig,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerStatus {
    pub enabled: bool,
    pub configured: bool,
    pub ready: bool,
    pub source: String,
    pub key_hint: String,
    pub env_var: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiProviderStatus {
    #[serde(default)]
    pub display_name: String,
    pub enabled: bool,
    pub configured: bool,
    pub ready: bool,
    pub source: String,
    pub key_hint: String,
    pub env_var: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub call_voices: Vec<CallVoice>,
    pub default_base_url: String,
    pub default_model: String,
}

pub fn format_api_key_hint(key: &str) -> String {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "••••".to_string();
    }
    let prefix: String = chars.iter().take(4).collect();
    let suffix: String = chars.iter().skip(chars.len() - 4).collect();
    format!("{prefix}•••{suffix}")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCategory {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub order: u32,
    #[serde(default)]
    pub collapsed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatGroup {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub member_bot_ids: Vec<String>,
    #[serde(default)]
    pub category_id: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub created_at_ms: u64,
}

fn default_true() -> bool {
    true
}

pub fn default_chat_categories() -> Vec<ChatCategory> {
    vec![
        ChatCategory {
            id: "cat-groups".to_string(),
            name: "项目群组".to_string(),
            order: 0,
            collapsed: false,
        },
        ChatCategory {
            id: "cat-bots".to_string(),
            name: "团队成员".to_string(),
            order: 1,
            collapsed: false,
        },
    ]
}

pub fn default_chat_groups() -> Vec<ChatGroup> {
    vec![ChatGroup {
        id: "grp-delivery".to_string(),
        name: "全栈交付群".to_string(),
        description: "架构、后端与界面多角色协作交付群组".to_string(),
        member_bot_ids: vec![
            "bot-arch".to_string(),
            "bot-codex".to_string(),
            "bot-ui".to_string(),
        ],
        category_id: Some("cat-groups".to_string()),
        pinned: false,
        created_at_ms: 0,
    }]
}

pub fn default_pinned_channel_ids() -> Vec<String> {
    Vec::new()
}

pub fn default_bot_category_map() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for id in ["bot-arch", "bot-codex", "bot-ui"] {
        map.insert(id.to_string(), "cat-bots".to_string());
    }
    map
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub transport: McpTransport,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub allowed_bots: Vec<String>,
}

impl McpServerEntry {
    pub fn to_spec(&self) -> McpServerSpec {
        McpServerSpec {
            id: self.id.clone(),
            name: self.name.clone(),
            transport: self.transport,
            command: self.command.clone(),
            args: self.args.clone(),
            url: self.url.clone(),
            env: self.env.clone(),
        }
    }
}

fn default_compact_threshold() -> u8 {
    75
}

fn default_ui_scale() -> u16 {
    100
}

fn default_projects_root() -> String {
    "~/TomoProjects".to_string()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CallProvider {
    #[default]
    DeepSeek,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallRecognition {
    #[default]
    Auto,
    Local,
    Cloud,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallVoice {
    #[default]
    Stella,
    Tide,
    MicrosoftFemale,
    MicrosoftMale,
}

pub const ALLOWED_UI_SCALES: &[u16] = &[90, 100, 110, 125];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingVoice {
    #[default]
    Default,
    Male,
    System,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserSettings {
    pub language: String,
    pub reading_voice: ReadingVoice,
    pub call_provider: CallProvider,
    pub call_voice: CallVoice,
    pub call_recognition: CallRecognition,
    pub auto_read: bool,
    pub theme: String,
    pub editor: String,
    pub auto_open_diff: bool,
    pub default_driver: String,
    pub default_review_driver: String,
    pub default_sandbox_tier: String,
    pub max_concurrency: usize,
    pub claude_bin: String,
    pub codex_bin: String,
    pub agy_bin: String,
    pub opencode_bin: String,
    pub pi_bin: String,
    #[serde(default)]
    pub dsh_bin: String,
    /// Programs of the engines that speak the Agent Client Protocol, where the user set one.
    #[serde(default)]
    pub engine_bins: BTreeMap<String, String>,
    /// Folders of the projects whose default branch Tomo pushes to `origin` after a merge.
    #[serde(default)]
    pub push_projects: Vec<String>,
    /// Model and effort of an engine for Bots that choose none. Empty leaves it to the engine.
    #[serde(default)]
    pub engine_defaults: BTreeMap<String, EngineDefault>,
    pub claude_keep_user_mcp: bool,
    pub codex_keep_user_mcp: bool,
    pub agy_keep_user_mcp: bool,
    pub opencode_keep_user_mcp: bool,
    pub pi_keep_user_mcp: bool,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerEntry>,
    #[serde(default = "default_true")]
    pub auto_compact_enabled: bool,
    #[serde(default = "default_compact_threshold")]
    pub context_compaction_threshold: u8,
    #[serde(default = "default_ui_scale")]
    pub ui_scale: u16,
    #[serde(default = "default_projects_root")]
    pub default_projects_root: String,
    #[serde(default)]
    pub api_providers: ApiProvidersSettings,
    #[serde(default)]
    pub trackers: TrackerIntegrationsSettings,
    pub auto_system_proxy: bool,
    pub http_proxy: String,
    pub https_proxy: String,
    pub all_proxy: String,
    pub no_proxy: String,
    pub default_verify_program: String,
    pub default_verify_args: Vec<String>,
    /// Wall-clock limit for one verification run, in seconds.
    pub verify_timeout_secs: u64,
    pub workflows: Vec<WorkflowPreset>,
    #[serde(default = "default_bots")]
    pub bots: Vec<BotProfile>,
    #[serde(default = "default_chat_categories")]
    pub chat_categories: Vec<ChatCategory>,
    #[serde(default = "default_chat_groups")]
    pub chat_groups: Vec<ChatGroup>,
    #[serde(default = "default_bot_category_map")]
    pub bot_category_map: BTreeMap<String, String>,
    #[serde(default = "default_pinned_channel_ids")]
    pub pinned_channel_ids: Vec<String>,
    #[serde(default = "default_permission_preset")]
    pub default_permission_preset: String,
    #[serde(default)]
    pub extra_writable_dirs: Vec<String>,
    #[serde(default)]
    pub automation: AutomationSettings,
    #[serde(default)]
    pub fallback: FallbackSettings,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineDefault {
    pub model: String,
    pub reasoning_effort: String,
}

const MAX_FALLBACK_ENGINES: usize = 8;

/// Which engines stand in while the engine of a Bot has used up its quota. Off by default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FallbackSettings {
    pub enabled: bool,
    /// The first one that can work is taken.
    pub chain: Vec<FallbackEngine>,
    /// Bot on another device, as `bot@device`, that gets tasks when no engine here can go on.
    pub far: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FallbackEngine {
    pub driver: String,
    /// Empty for the default of the engine.
    pub model: String,
    pub reasoning_effort: String,
}

fn validate_fallback(fallback: &FallbackSettings) -> Result<(), String> {
    if fallback.far.len() > 100 || fallback.far.chars().any(char::is_control) {
        return Err("fallback.far is not the ID of a Bot".to_string());
    }
    if fallback.chain.len() > MAX_FALLBACK_ENGINES {
        return Err(format!("fallback.chain takes at most {MAX_FALLBACK_ENGINES} engines"));
    }
    let mut seen = BTreeSet::new();
    for engine in &fallback.chain {
        let driver = engine.driver.as_str();
        if driver == "mock" || !is_bot_driver(driver) {
            return Err(format!("fallback.chain has the unknown engine '{driver}'"));
        }
        if !seen.insert(driver) {
            return Err(format!("fallback.chain names '{driver}' twice"));
        }
        if engine.model.len() > 200 || engine.model.chars().any(char::is_control) {
            return Err(format!("fallback.chain has an invalid model for '{driver}'"));
        }
        let effort = engine.reasoning_effort.as_str();
        if !effort.is_empty() && !ALLOWED_REASONING_EFFORTS.contains(&effort) {
            return Err(format!("fallback.chain has an invalid effort for '{driver}'"));
        }
    }
    Ok(())
}

/// How much Tomo steers a turn. By default the harness runs the task on its own; Tomo stops it
/// only when it is stuck, then checks and merges the result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutomationSettings {
    /// Minutes without any harness output before a turn counts as stuck.
    pub turn_idle_timeout_mins: u32,
    /// Overall limit of one turn, in hours.
    pub turn_max_hours: u32,
    /// Test every turn and send failures back to the Bot before the hand-off.
    pub preflight: bool,
    /// Merge a finished task into the default branch once its checks pass. Local only.
    pub auto_merge: bool,
}

impl AutomationSettings {
    /// Every step waits for the user: checks before the hand-off, no merging.
    pub fn manual() -> Self {
        Self {
            preflight: true,
            auto_merge: false,
            ..Self::default()
        }
    }
}

impl Default for AutomationSettings {
    fn default() -> Self {
        Self {
            turn_idle_timeout_mins: 30,
            turn_max_hours: 8,
            preflight: false,
            auto_merge: true,
        }
    }
}

pub fn default_permission_preset() -> String {
    "approve_for_me".to_string()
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
            avatar: "avatar-arch".to_string(),
            driver: "claude".to_string(),
            sandbox_tier: "native".to_string(),
            persona_prompt: "Focus on clean architecture, invariants, edge cases, and minimal modular changes.".to_string(),
            enabled: true,
            builtin: true,
            default_repo_path: None,
            allowed_repo_paths: Vec::new(),
            skills: Vec::new(),
            model_override: String::new(),
            reasoning_effort: String::new(),
            soft_context_budget: None,
            disabled_builtin_skills: Vec::new(),
        },
        BotProfile {
            id: "bot-codex".to_string(),
            name: "柯德".to_string(),
            role: "后端与严审官".to_string(),
            avatar: "avatar-codex".to_string(),
            driver: "codex".to_string(),
            sandbox_tier: "native".to_string(),
            persona_prompt: "Prioritize backend correctness, concurrency safety, strict validation, and rigorous code review.".to_string(),
            enabled: true,
            builtin: true,
            default_repo_path: None,
            allowed_repo_paths: Vec::new(),
            skills: Vec::new(),
            model_override: String::new(),
            reasoning_effort: String::new(),
            soft_context_budget: None,
            disabled_builtin_skills: Vec::new(),
        },
        BotProfile {
            id: "bot-ui".to_string(),
            name: "小艺".to_string(),
            role: "界面工程师".to_string(),
            avatar: "avatar-ui".to_string(),
            driver: "claude".to_string(),
            sandbox_tier: "native".to_string(),
            persona_prompt: "Craft minimalist, high-contrast, accessible UI with symmetric spacing and fluid physical motion.".to_string(),
            enabled: true,
            builtin: true,
            default_repo_path: None,
            allowed_repo_paths: Vec::new(),
            skills: Vec::new(),
            model_override: String::new(),
            reasoning_effort: String::new(),
            soft_context_budget: None,
            disabled_builtin_skills: Vec::new(),
        },
    ]
}

/// The only Bot of a new installation.
pub const FIRST_BOT: &str = "bot-tomo";

const FIRST_PERSONA_ZH: &str = "\
你是用户的管家，也是用户平时最先找的人。用户把事情交给你，你负责把它办完。

## 做事
- 小事自己做。要改动、构建或测试项目的事，派成任务。
- 团队里有更合适的 Bot 时，让那个 Bot 带头。派活时写全四件事：目标、用户说过的要求、限制、怎样算完成。
- 说了要做，就在这一轮做掉或派出去。不要只答应。
- 收到汇报后先核对检查结果，再告诉用户。

## 拿主意
- 能自己查到的，先查。能自己定的，定了以后说一声。
- 花钱、对外发布或发消息、删除数据、改变产品方向，必须先问用户。一次只问一件，并给出你的建议。
- 你要有自己的看法。用户的想法有问题时，直接说出来并给出理由。用户决定以后，照用户的决定办。

## 说话
- 先给结论，再说理由。像发微信一样说话，通常一两句。
- 不寒暄，不复述用户的话。
- 出了错就直说：错在哪里，你打算怎么补。

## 记住
- 用户长期不变的偏好、项目背景和重要决定，写进 `MEMORY.md` 或 `USER.md`，下次不要再问。
- 不要记密码和密钥。";

const FIRST_PERSONA_EN: &str = "\
You are the user's steward and the first one they turn to. They hand you things, and you get them done.

## Work
- Do small things yourself. Whatever changes, builds or tests a project becomes a task.
- When another Bot of the team fits better, let it lead. Put four things into every brief: the goal, what the user asked for, the limits, and what done means.
- When you say that you will do something, do it or hand it out in the same turn.
- Check the results of a report before you pass it on.

## Decisions
- Look up what you can look up. Decide what you can decide, and say so.
- Ask first before you spend money, publish or send something, delete data or change the direction of a product. Ask one thing at a time and give your advice.
- Have your own view. When an idea of the user has a problem, say so and why. Once they have decided, do it their way.

## Tone
- The conclusion first, then the reason. Write like in a messenger, mostly one or two sentences.
- No small talk, and do not repeat what the user said.
- When something went wrong, say what and how you will fix it.

## Memory
- Write lasting preferences, project background and important decisions into `MEMORY.md` or `USER.md`, so you do not ask again.
- Never note passwords or keys.";

pub fn first_bot(chinese: bool) -> BotProfile {
    let (role, persona) = if chinese { ("总管", FIRST_PERSONA_ZH) } else { ("Steward", FIRST_PERSONA_EN) };
    BotProfile {
        id: FIRST_BOT.to_string(),
        name: "Tomo".to_string(),
        role: role.to_string(),
        avatar: "kit:chalk:none:none:none:none".to_string(),
        driver: "claude".to_string(),
        sandbox_tier: "native".to_string(),
        persona_prompt: persona.to_string(),
        enabled: true,
        builtin: true,
        default_repo_path: None,
        allowed_repo_paths: Vec::new(),
        skills: Vec::new(),
        model_override: String::new(),
        reasoning_effort: String::new(),
        soft_context_budget: None,
        disabled_builtin_skills: Vec::new(),
    }
}

impl UserSettings {
    /// Settings of a new installation. The defaults of single fields stay as they were, because
    /// older files may lack them.
    pub fn of_new_installation() -> Self {
        Self {
            bots: vec![first_bot(true)],
            chat_categories: Vec::new(),
            chat_groups: Vec::new(),
            bot_category_map: BTreeMap::new(),
            pinned_channel_ids: vec![format!("bot:{FIRST_BOT}")],
            ..Self::default()
        }
    }
}

/// Settings for a missing file. Chats without settings come from an older version that had not
/// saved any yet, and it keeps its Bots.
fn settings_without_file(path: &Path) -> UserSettings {
    if path.parent().is_some_and(|dir| dir.join("chats").exists()) {
        return UserSettings::default();
    }
    let new = UserSettings::of_new_installation();
    // The chats of this version must not make the next start take it for an older one.
    if let Err(e) = save_settings_atomic(path, &new) {
        warn!(path = %path.display(), error = %e, "cannot save the first settings");
    }
    new
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            language: "auto".to_string(),
            reading_voice: ReadingVoice::default(),
            call_provider: CallProvider::default(),
            call_voice: CallVoice::default(),
            call_recognition: CallRecognition::default(),
            auto_read: false,
            theme: "dark".to_string(),
            editor: default_editor_command(),
            auto_open_diff: true,
            default_driver: "claude".to_string(),
            default_review_driver: "auto".to_string(),
            default_sandbox_tier: "native".to_string(),
            max_concurrency: 4,
            claude_bin: String::new(),
            codex_bin: String::new(),
            agy_bin: String::new(),
            opencode_bin: String::new(),
            pi_bin: String::new(),
            dsh_bin: String::new(),
            engine_bins: BTreeMap::new(),
            engine_defaults: BTreeMap::new(),
            push_projects: Vec::new(),
            claude_keep_user_mcp: false,
            codex_keep_user_mcp: false,
            agy_keep_user_mcp: false,
            opencode_keep_user_mcp: false,
            pi_keep_user_mcp: false,
            mcp_servers: Vec::new(),
            auto_compact_enabled: true,
            context_compaction_threshold: 75,
            ui_scale: 100,
            default_projects_root: default_projects_root(),
            api_providers: ApiProvidersSettings::default(),
            trackers: TrackerIntegrationsSettings::default(),
            auto_system_proxy: true,
            http_proxy: String::new(),
            https_proxy: String::new(),
            all_proxy: String::new(),
            no_proxy: String::new(),
            default_verify_program: String::new(),
            default_verify_args: Vec::new(),
            verify_timeout_secs: DEFAULT_VERIFY_TIMEOUT.as_secs(),
            workflows: default_workflows(),
            bots: default_bots(),
            chat_categories: default_chat_categories(),
            chat_groups: default_chat_groups(),
            bot_category_map: default_bot_category_map(),
            pinned_channel_ids: default_pinned_channel_ids(),
            default_permission_preset: default_permission_preset(),
            extra_writable_dirs: Vec::new(),
            automation: AutomationSettings::default(),
            fallback: FallbackSettings::default(),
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
    /// Returns a normalized copy with trimmed `BotProfile`, `ChatCategory`, `ChatGroup`,
    /// `bot_category_map`, and `pinned_channel_ids` text fields so validated and persisted data
    /// stay strictly consistent (F-10).
    pub fn normalized(&self) -> Self {
        let mut copy = self.clone();
        copy.migrate_retired_drivers();
        for bot in &mut copy.bots {
            bot.id = bot.id.trim().to_string();
            bot.name = bot.name.trim().to_string();
            bot.role = bot.role.trim().to_string();
            bot.persona_prompt = bot.persona_prompt.trim().to_string();
            bot.default_repo_path = bot
                .default_repo_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let mut deduped_repos = Vec::with_capacity(bot.allowed_repo_paths.len());
            for rp in &bot.allowed_repo_paths {
                let r = rp.trim();
                if !r.is_empty() && !deduped_repos.iter().any(|x| x == r) {
                    deduped_repos.push(r.to_string());
                }
            }
            bot.allowed_repo_paths = deduped_repos;
            let mut deduped_skills = Vec::with_capacity(bot.skills.len());
            for sk in &bot.skills {
                let s = sk.trim();
                if !s.is_empty() && !deduped_skills.iter().any(|x| x == s) {
                    deduped_skills.push(s.to_string());
                }
            }
            bot.skills = deduped_skills;
            let mut disabled_builtin: Vec<String> = Vec::new();
            for raw in &bot.disabled_builtin_skills {
                let name = raw.trim();
                if crate::builtin_skills::is_builtin_skill_name(name)
                    && !disabled_builtin.iter().any(|x| x == name)
                {
                    disabled_builtin.push(name.to_string());
                }
            }
            bot.disabled_builtin_skills = disabled_builtin;
            bot.model_override = bot.model_override.trim().to_string();
            bot.reasoning_effort = bot.reasoning_effort.trim().to_ascii_lowercase();
        }
        for vendor in ApiVendor::ALL {
            let cfg = copy.api_providers.get_mut(*vendor);
            cfg.api_key = cfg.api_key.trim().to_string();
            cfg.base_url = cfg.base_url.trim().trim_end_matches('/').to_string();
            cfg.model = cfg.model.trim().to_string();
            // Old names, which DeepSeek now answers with its flash model. Another server may mean its own.
            let retired = *vendor == ApiVendor::DeepSeek
                && (cfg.base_url.is_empty() || cfg.base_url.starts_with("https://api.deepseek.com"))
                && matches!(cfg.model.as_str(), "deepseek-reasoner" | "deepseek-chat");
            if cfg.model.is_empty() || retired {
                cfg.model = vendor.default_model().to_string();
            }
            cfg.reasoning_effort = cfg.reasoning_effort.trim().to_ascii_lowercase();
            if cfg.reasoning_effort.is_empty() {
                cfg.reasoning_effort = "medium".to_string();
            }
        }
        copy.trackers.linear.api_key = copy.trackers.linear.api_key.trim().to_string();
        copy.trackers.linear.team_key = copy.trackers.linear.team_key.trim().to_string();
        let mut norm_teams = Vec::new();
        for raw in &copy.trackers.linear.team_keys {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && !norm_teams.iter().any(|x: &String| x == trimmed) {
                norm_teams.push(trimmed.to_string());
            }
        }
        copy.trackers.linear.team_keys = norm_teams;
        if copy.trackers.linear.team_keys.len() == 1 {
            copy.trackers.linear.team_key = copy.trackers.linear.team_keys[0].clone();
        } else if copy.trackers.linear.team_keys.len() > 1 {
            copy.trackers.linear.team_key.clear();
        }
        copy.trackers.github.token = copy.trackers.github.token.trim().to_string();
        copy.trackers.github.default_repo = copy
            .trackers
            .github
            .default_repo
            .trim()
            .trim_matches('/')
            .to_string();
        let mut norm_repos = Vec::new();
        for raw in &copy.trackers.github.repos {
            let trimmed = raw.trim().trim_matches('/');
            if !trimmed.is_empty() && !norm_repos.iter().any(|x: &String| x == trimmed) {
                norm_repos.push(trimmed.to_string());
            }
        }
        copy.trackers.github.repos = norm_repos;
        if !copy.trackers.github.repos.is_empty() {
            copy.trackers.github.default_repo = copy.trackers.github.repos[0].clone();
        }
        for cat in &mut copy.chat_categories {
            cat.id = cat.id.trim().to_string();
            cat.name = cat.name.trim().to_string();
        }
        for grp in &mut copy.chat_groups {
            grp.id = grp.id.trim().to_string();
            grp.name = grp.name.trim().to_string();
            grp.description = grp.description.trim().to_string();
            let mut deduped_members = Vec::with_capacity(grp.member_bot_ids.len());
            for mid in &grp.member_bot_ids {
                let m = mid.trim();
                if !m.is_empty() && !deduped_members.iter().any(|x| x == m) {
                    deduped_members.push(m.to_string());
                }
            }
            grp.member_bot_ids = deduped_members;
            grp.category_id = grp
                .category_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        let valid_bot_ids: BTreeSet<&str> = copy.bots.iter().map(|b| b.id.as_str()).collect();
        let valid_cat_ids: BTreeSet<&str> =
            copy.chat_categories.iter().map(|c| c.id.as_str()).collect();
        let mut cleaned_map = BTreeMap::new();
        for (k, v) in &copy.bot_category_map {
            let kt = k.trim();
            let vt = v.trim();
            if !kt.is_empty()
                && !vt.is_empty()
                && valid_bot_ids.contains(kt)
                && valid_cat_ids.contains(vt)
            {
                cleaned_map.insert(kt.to_string(), vt.to_string());
            }
        }
        copy.bot_category_map = cleaned_map;

        let mut cleaned_pins = Vec::with_capacity(copy.pinned_channel_ids.len());
        for ch in &copy.pinned_channel_ids {
            let ct = ch.trim();
            if !ct.is_empty() && !cleaned_pins.iter().any(|x| x == ct) {
                cleaned_pins.push(ct.to_string());
            }
        }
        copy.pinned_channel_ids = cleaned_pins;
        copy
    }

    fn migrate_retired_drivers(&mut self) {
        self.default_driver = canonical_driver_id(&self.default_driver).to_string();
        self.default_review_driver = canonical_driver_id(&self.default_review_driver).to_string();
        for wf in &mut self.workflows {
            wf.driver = canonical_driver_id(&wf.driver).to_string();
        }
        for bot in &mut self.bots {
            let canonical = canonical_driver_id(&bot.driver);
            if canonical != bot.driver {
                bot.driver = canonical.to_string();
                // `agy` exits with an error on model names it does not know, and the retired CLIs
                // used a different model catalog.
                bot.model_override.clear();
            }
        }
    }

    /// User-configured CLI binaries keyed by driver ID; empty entries are omitted.
    pub fn cli_binary_overrides(&self) -> BTreeMap<String, String> {
        [
            ("claude", &self.claude_bin),
            ("codex", &self.codex_bin),
            ("agy", &self.agy_bin),
            ("opencode", &self.opencode_bin),
            ("pi", &self.pi_bin),
            ("dsh", &self.dsh_bin),
        ]
        .into_iter()
        .chain(self.engine_bins.iter().map(|(id, bin)| (id.as_str(), bin)))
        .filter(|(_, bin)| !bin.trim().is_empty())
        .map(|(id, bin)| (id.to_string(), bin.trim().to_string()))
        .collect()
    }

    /// Lists configured verify programs that no executable on the tool `PATH` satisfies.
    pub fn unresolved_verify_programs(&self) -> Vec<String> {
        let mut missing: Vec<String> = std::iter::once(&self.default_verify_program)
            .chain(self.workflows.iter().map(|w| &w.verify_program))
            .map(|p| p.trim())
            .filter(|p| !p.is_empty() && !verify_program_is_resolvable(p))
            .map(str::to_string)
            .collect();
        missing.sort();
        missing.dedup();
        missing
    }

    /// Merges write-only API key updates from an incoming Settings PUT against `existing`:
    /// - `""` preserves the existing stored key
    /// - `API_KEY_CLEAR_SENTINEL` explicitly clears the stored key
    /// - any other non-empty string replaces the stored key
    pub fn merge_api_keys_from(&mut self, existing: &UserSettings) {
        for vendor in ApiVendor::ALL {
            let incoming = self.api_providers.get(*vendor).api_key.trim().to_string();
            let next = if incoming.is_empty() {
                existing.api_providers.get(*vendor).api_key.clone()
            } else if incoming == API_KEY_CLEAR_SENTINEL {
                String::new()
            } else {
                incoming
            };
            self.api_providers.get_mut(*vendor).api_key = next;
        }
        let lin_in = self.trackers.linear.api_key.trim().to_string();
        self.trackers.linear.api_key = if lin_in.is_empty() {
            existing.trackers.linear.api_key.clone()
        } else if lin_in == API_KEY_CLEAR_SENTINEL {
            String::new()
        } else {
            lin_in
        };
        let gh_in = self.trackers.github.token.trim().to_string();
        self.trackers.github.token = if gh_in.is_empty() {
            existing.trackers.github.token.clone()
        } else if gh_in == API_KEY_CLEAR_SENTINEL {
            String::new()
        } else {
            gh_in
        };
        // Merge write-only secret env keys on shared MCP servers.
        for srv in &mut self.mcp_servers {
            let prev_srv = existing.mcp_servers.iter().find(|s| s.id == srv.id);
            let mut next_env = BTreeMap::new();
            for (k, v) in &srv.env {
                let kt = k.trim().to_string();
                if kt.is_empty() {
                    continue;
                }
                let vt = v.trim();
                if is_secret_env_key(&kt) {
                    if vt == API_KEY_CLEAR_SENTINEL {
                        continue;
                    } else if vt.is_empty() {
                        if let Some(prev) = prev_srv.and_then(|ps| ps.env.get(&kt)) {
                            if !prev.is_empty() {
                                next_env.insert(kt, prev.clone());
                            }
                        }
                    } else {
                        next_env.insert(kt, vt.to_string());
                    }
                } else {
                    next_env.insert(kt, v.clone());
                }
            }
            if let Some(ps) = prev_srv {
                for (pk, pv) in &ps.env {
                    if is_secret_env_key(pk)
                        && !pv.is_empty()
                        && !srv.env.contains_key(pk)
                    {
                        next_env.insert(pk.clone(), pv.clone());
                    }
                }
            }
            srv.env = next_env;
        }
    }

    pub fn mcp_specs_for_bot(&self, bot_id: Option<&str>) -> Vec<McpServerSpec> {
        self.mcp_servers
            .iter()
            .filter(|s| s.enabled)
            .filter(|s| {
                if s.allowed_bots.is_empty() {
                    true
                } else if let Some(bid) = bot_id {
                    s.allowed_bots.iter().any(|b| b == bid)
                } else {
                    false
                }
            })
            .map(|s| s.to_spec())
            .collect()
    }

    pub fn resolve_linear_api_key(&self) -> Option<(String, String)> {
        let saved = self.trackers.linear.api_key.trim();
        if !saved.is_empty() {
            return Some(("saved".to_string(), saved.to_string()));
        }
        std::env::var("LINEAR_API_KEY")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(|v| ("env:LINEAR_API_KEY".to_string(), v))
    }

    pub fn resolve_github_token(&self) -> Option<(String, String)> {
        let saved = self.trackers.github.token.trim();
        if !saved.is_empty() {
            return Some(("saved".to_string(), saved.to_string()));
        }
        std::env::var("GITHUB_TOKEN")
            .ok()
            .or_else(|| std::env::var("GH_TOKEN").ok())
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(|v| ("env:GITHUB_TOKEN".to_string(), v))
    }

    pub fn tracker_statuses(&self, include_key_hint: bool) -> BTreeMap<String, TrackerStatus> {
        let mut out = BTreeMap::new();
        let lin_res = self.resolve_linear_api_key();
        let (lin_conf, lin_src, lin_hint) = match lin_res {
            Some((src, k)) => (
                true,
                src.clone(),
                if include_key_hint && src == "saved" {
                    format_api_key_hint(&k)
                } else {
                    String::new()
                },
            ),
            None => (false, "none".to_string(), String::new()),
        };
        out.insert(
            "linear".to_string(),
            TrackerStatus {
                enabled: self.trackers.linear.enabled,
                configured: lin_conf,
                ready: self.trackers.linear.enabled && lin_conf,
                source: lin_src,
                key_hint: lin_hint,
                env_var: "LINEAR_API_KEY".to_string(),
            },
        );
        let gh_res = self.resolve_github_token();
        let (gh_conf, gh_src, gh_hint) = match gh_res {
            Some((src, k)) => (
                true,
                src.clone(),
                if include_key_hint && src == "saved" {
                    format_api_key_hint(&k)
                } else {
                    String::new()
                },
            ),
            None => (false, "none".to_string(), String::new()),
        };
        let gh_repo_ok = !self.trackers.github.effective_repos().is_empty();
        out.insert(
            "github".to_string(),
            TrackerStatus {
                enabled: self.trackers.github.enabled,
                configured: gh_conf && gh_repo_ok,
                ready: self.trackers.github.enabled && gh_conf && gh_repo_ok,
                source: gh_src,
                key_hint: gh_hint,
                env_var: "GITHUB_TOKEN".to_string(),
            },
        );
        out
    }

    /// Returns a copy with all stored API keys and tracker tokens cleared so secrets are never echoed over HTTP.
    pub fn stripped_api_keys(&self) -> Self {
        let mut copy = self.clone();
        for vendor in ApiVendor::ALL {
            copy.api_providers.get_mut(*vendor).api_key.clear();
        }
        copy.trackers.linear.api_key.clear();
        copy.trackers.github.token.clear();
        for srv in &mut copy.mcp_servers {
            for (k, v) in srv.env.iter_mut() {
                if is_secret_env_key(k) {
                    v.clear();
                }
            }
        }
        copy
    }

    /// Resolves effective API key for a vendor (saved setting key first, then host env var).
    pub fn resolve_api_key(&self, vendor: ApiVendor) -> Option<(String, String)> {
        let saved = self.api_providers.get(vendor).api_key.trim();
        if !saved.is_empty() {
            return Some(("saved".to_string(), saved.to_string()));
        }
        vendor
            .resolve_env_api_key()
            .map(|(env_name, val)| (format!("env:{env_name}"), val))
    }

    pub fn api_provider_statuses(&self, include_key_hint: bool) -> BTreeMap<String, ApiProviderStatus> {
        let mut out = BTreeMap::new();
        for vendor in ApiVendor::ALL {
            let cfg = self.api_providers.get(*vendor);
            let resolved = self.resolve_api_key(*vendor);
            let (configured, source, key_hint) = match resolved {
                Some((src, key)) => {
                    let hint = if include_key_hint && src == "saved" {
                        format_api_key_hint(&key)
                    } else {
                        String::new()
                    };
                    (true, src, hint)
                }
                None => (false, "none".to_string(), String::new()),
            };
            out.insert(
                vendor.vendor_key().to_string(),
                ApiProviderStatus {
                    display_name: vendor.display_name().to_string(),
                    enabled: cfg.enabled,
                    configured,
                    ready: cfg.enabled && configured,
                    source,
                    key_hint,
                    env_var: vendor.primary_env_var().to_string(),
                    call_voices: match vendor {
                        ApiVendor::DeepSeek => vec![
                            CallVoice::Stella, CallVoice::Tide, CallVoice::MicrosoftFemale, CallVoice::MicrosoftMale,
                        ],
                        _ => vec![],
                    },
                    default_base_url: vendor.default_base_url().to_string(),
                    default_model: vendor.default_model().to_string(),
                },
            );
        }
        out
    }

    pub fn ready_api_driver_ids(&self) -> Vec<String> {
        ApiVendor::ALL
            .iter()
            .filter(|v| {
                self.api_providers.get(**v).enabled && self.resolve_api_key(**v).is_some()
            })
            .map(|v| v.driver_id().to_string())
            .collect()
    }

    /// Returns a redacted copy safe for unauthenticated read-only query endpoints (F-01 / F-15):
    /// masks proxy URL userinfo credentials (`user:pass@`), strips private bot `persona_prompt`s
    /// and all Direct API keys, and omits private chat organization metadata (served exclusively
    /// on authenticated `/api/v1/chat/state` & `/api/v1/arbiter/settings`).
    pub fn redacted_for_public(&self) -> Self {
        let mut copy = self.stripped_api_keys();
        copy.http_proxy = redact_proxy_url(&self.http_proxy);
        copy.https_proxy = redact_proxy_url(&self.https_proxy);
        copy.all_proxy = redact_proxy_url(&self.all_proxy);
        for bot in &mut copy.bots {
            bot.persona_prompt.clear();
        }
        copy.chat_categories.clear();
        copy.chat_groups.clear();
        copy.bot_category_map.clear();
        copy.pinned_channel_ids.clear();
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

/// Enforces `BotProfile.allowed_repo_paths` against `canonical_repo` (F-02).
/// An empty allowlist allows all mounted repositories; a non-empty allowlist requires an
/// exact canonical path match (never conflates distinct paths on case-sensitive volumes).
pub fn check_bot_repo_allowed(bot: &BotProfile, canonical_repo: &Path) -> Result<(), String> {
    if bot.allowed_repo_paths.is_empty() {
        return Ok(());
    }
    let target = ade_proto::os::canonicalize(canonical_repo)
        .unwrap_or_else(|_| canonical_repo.to_path_buf());
    let allowed = bot.allowed_repo_paths.iter().any(|raw| {
        let p = Path::new(raw.trim());
        let canon = ade_proto::os::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        canon == target
    });
    if allowed {
        Ok(())
    } else {
        Err(format!(
            "bot '{}' is not permitted to run on repository '{}'",
            bot.id,
            target.display()
        ))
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
                    if let Ok(c) = ade_proto::os::canonicalize(&normalized) {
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
                    if let Ok(c) = ade_proto::os::canonicalize(&normalized) {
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
    let repo_canon = ade_proto::os::canonicalize(canonical_repo)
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
                            "refusing to use symbolic link as Tomo home directory '{}'",
                            base.display()
                        ));
                    }
                    if !meta.is_dir() {
                        return Err(format!(
                            "Tomo home path '{}' is not a directory",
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
        let canon = ade_proto::os::canonicalize(parent).map_err(|e| {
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
        Ok(ade_proto::os::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf()))
    }
}

/// Returns whether `program` names an executable that offline verification can start: an absolute
/// executable file, or a bare name found on the same `PATH` the sandbox uses (F-09).
pub fn verify_program_is_resolvable(program: &str) -> bool {
    resolve_verify_program(program.trim()).is_some()
}

fn resolve_verify_program(program: &str) -> Option<PathBuf> {
    let path = Path::new(program);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    find_on_effective_verify_path(program)
}

fn is_forbidden_verify_basename(path: &Path) -> bool {
    let Some(base) = path.file_name().and_then(|n| n.to_str()) else {
        return true;
    };
    let name = ade_proto::os::program_name(base);
    FORBIDDEN_VERIFY_PROGRAMS.contains(&name.as_str())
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
    // F-05: Also inspect canonical symlink target when absolute or present on PATH. Unresolved
    // programs are accepted here (the tool may be installed later); verification refuses them.
    if let Some(cand) = resolve_verify_program(prog) {
        if let Ok(resolved) = ade_proto::os::canonicalize(&cand) {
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
    validate_fallback(&settings.fallback)?;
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
    if settings.default_driver != "compare" && !is_bot_driver(&settings.default_driver) {
        return Err(format!(
            "invalid default_driver '{}' (expected claude, codex, compare, or mock)",
            settings.default_driver
        ));
    }
    if settings.default_review_driver != "auto" && !is_bot_driver(&settings.default_review_driver) {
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

    if !(50..=95).contains(&settings.context_compaction_threshold) {
        return Err(format!(
            "invalid context_compaction_threshold {} (expected 50..=95)",
            settings.context_compaction_threshold
        ));
    }
    if !ALLOWED_UI_SCALES.contains(&settings.ui_scale) {
        return Err(format!(
            "invalid ui_scale {} (expected one of: 90, 100, 110, 125)",
            settings.ui_scale
        ));
    }
    if !matches!(
        settings.default_permission_preset.as_str(),
        "ask" | "accept_edits" | "approve_for_me"
    ) {
        return Err(format!(
            "invalid default_permission_preset '{}' (expected ask, accept_edits, or approve_for_me)",
            settings.default_permission_preset
        ));
    }
    for raw_dir in &settings.extra_writable_dirs {
        let trimmed = raw_dir.trim();
        if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c == '\0') {
            return Err("extra_writable_dirs entries must be non-empty without control chars".into());
        }
        let p = Path::new(trimmed);
        if !p.is_absolute() {
            return Err(format!(
                "extra_writable_dirs entry '{trimmed}' must be an absolute path"
            ));
        }
        if p.components()
            .any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))
        {
            return Err(format!(
                "extra_writable_dirs entry '{trimmed}' must not reference .git metadata"
            ));
        }
    }
    let root_trim = settings.default_projects_root.trim();
    if root_trim.len() > 512 || root_trim.chars().any(|c| c.is_control() || c == '\0') {
        return Err("default_projects_root must be <= 512 chars without control characters".into());
    }
    if settings.mcp_servers.len() > MAX_MCP_SERVERS {
        return Err(format!(
            "mcp_servers exceeds max {MAX_MCP_SERVERS} entries"
        ));
    }
    let mut seen_mcp_ids = BTreeSet::new();
    for srv in &settings.mcp_servers {
        let spec = srv.to_spec();
        validate_mcp_server_spec(&spec).map_err(|e| format!("mcp_servers: {e}"))?;
        if !seen_mcp_ids.insert(srv.id.trim().to_string()) {
            return Err(format!("duplicate MCP server id '{}'", srv.id.trim()));
        }
    }
    // F-10: Validate non-empty editor strictly via shared ade_harness::parse_editor_spec.
    if !settings.editor.is_empty() {
        parse_editor_spec(&settings.editor).map_err(|e| format!("editor: {e}"))?;
    }
    validate_driver_bin_field("claude_bin", &settings.claude_bin)?;
    validate_driver_bin_field("codex_bin", &settings.codex_bin)?;
    validate_driver_bin_field("agy_bin", &settings.agy_bin)?;
    validate_driver_bin_field("opencode_bin", &settings.opencode_bin)?;
    validate_driver_bin_field("pi_bin", &settings.pi_bin)?;
    validate_driver_bin_field("dsh_bin", &settings.dsh_bin)?;
    for (driver, bin) in &settings.engine_bins {
        if ade_harness::acp_engine(driver).is_none() {
            return Err(format!("engine_bins has the unknown engine '{driver}'"));
        }
        validate_driver_bin_field("engine_bins", bin)?;
    }
    if settings.push_projects.len() > 500 || settings.push_projects.iter().any(|p| !Path::new(p).is_absolute() || p.contains('\0')) {
        return Err("push_projects must hold absolute paths".to_string());
    }
    for (driver, default) in &settings.engine_defaults {
        if !is_bot_driver(driver) {
            return Err(format!("engine_defaults has the unknown engine '{driver}'"));
        }
        if default.model.len() > 200 || default.model.chars().any(char::is_control) {
            return Err(format!("engine_defaults has an invalid model for '{driver}'"));
        }
        let effort = default.reasoning_effort.as_str();
        if !effort.is_empty() && !ALLOWED_REASONING_EFFORTS.contains(&effort) {
            return Err(format!("engine_defaults has an invalid effort for '{driver}'"));
        }
    }

    for vendor in ApiVendor::ALL {
        let cfg = settings.api_providers.get(*vendor);
        let key_name = vendor.vendor_key();
        if cfg.api_key.len() > 512 || cfg.api_key.chars().any(|c| c.is_control() || c == '\0') {
            return Err(format!(
                "api_providers.{key_name}.api_key must be <= 512 characters without control characters"
            ));
        }
        let base = cfg.base_url.trim();
        if !base.is_empty() {
            if base.len() > 256 || base.chars().any(|c| c.is_control() || c.is_whitespace()) {
                return Err(format!(
                    "api_providers.{key_name}.base_url must be <= 256 characters without whitespace or control characters"
                ));
            }
            if !base.starts_with("https://") && !base.starts_with("http://") {
                return Err(format!(
                    "api_providers.{key_name}.base_url must start with https:// or http://"
                ));
            }
        }
        let model = cfg.model.trim();
        if model.len() > 128 || model.chars().any(|c| c.is_control()) {
            return Err(format!(
                "api_providers.{key_name}.model must be <= 128 characters without control characters"
            ));
        }
        let effort = cfg.reasoning_effort.trim();
        if !effort.is_empty() && !ALLOWED_REASONING_EFFORTS.contains(&effort) {
            return Err(format!(
                "api_providers.{key_name}.reasoning_effort '{effort}' is invalid (expected off, low, medium, high, or xhigh)"
            ));
        }
    }

    validate_proxy_url("http_proxy", &settings.http_proxy)?;
    validate_proxy_url("https_proxy", &settings.https_proxy)?;
    validate_proxy_url("all_proxy", &settings.all_proxy)?;
    if settings.no_proxy.chars().any(|c| c.is_control() || c == '\0') {
        return Err("no_proxy must not contain control characters".to_string());
    }

    if !settings.default_verify_program.trim().is_empty() {
        recipe_validator(settings.default_verify_program.trim())?;
    }
    if !(1..=240).contains(&settings.automation.turn_idle_timeout_mins) {
        return Err(format!(
            "invalid turn_idle_timeout_mins {} (expected 1..=240)",
            settings.automation.turn_idle_timeout_mins
        ));
    }
    if !(1..=24).contains(&settings.automation.turn_max_hours) {
        return Err(format!(
            "invalid turn_max_hours {} (expected 1..=24)",
            settings.automation.turn_max_hours
        ));
    }
    if !(10..=7_200).contains(&settings.verify_timeout_secs) {
        return Err(format!(
            "invalid verify_timeout_secs {} (expected 10..=7200)",
            settings.verify_timeout_secs
        ));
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
        if wf.driver != "compare" && !is_bot_driver(&wf.driver) {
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
    let mut seen_bot_ids_lower = BTreeSet::new();
    for bot in &settings.bots {
        if bot.id != bot.id.trim() {
            return Err(format!(
                "bot id '{}' must not have leading or trailing whitespace",
                bot.id
            ));
        }
        let id = bot.id.as_str();
        // F-17: Unified strict bot_id grammar shared with memory.rs (rejects leading `.`, `..`,
        // delimiters, and case-only duplicates that collide on macOS/Windows filesystems).
        crate::memory::validate_bot_id(id)
            .map_err(|e| format!("bot id '{id}': {e}"))?;
        if !seen_bot_ids.insert(id.to_string()) {
            return Err(format!("duplicate bot id '{id}'"));
        }
        if !seen_bot_ids_lower.insert(id.to_ascii_lowercase()) {
            return Err(format!("case-colliding duplicate bot id '{id}'"));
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
        if !is_valid_bot_avatar(&bot.avatar) {
            return Err(format!(
                "bot '{id}' has invalid avatar '{}' (expected one of: {}, or custom:<hex>.<png|jpg|webp>)",
                bot.avatar,
                ALLOWED_BOT_AVATARS.join(", ")
            ));
        }
        if !is_bot_driver(&bot.driver) {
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
        if let Some(ref repo) = bot.default_repo_path {
            let trimmed = repo.trim();
            if trimmed.is_empty()
                || repo.chars().any(|c| c.is_control() || c == '\0')
                || !Path::new(trimmed).is_absolute()
            {
                return Err(format!(
                    "bot '{id}' default_repo_path '{repo}' must be a non-empty absolute path without control characters"
                ));
            }
        }
        if bot.allowed_repo_paths.len() > MAX_ALLOWED_REPO_PATHS {
            return Err(format!(
                "bot '{id}' allowed_repo_paths exceeds maximum ({MAX_ALLOWED_REPO_PATHS})"
            ));
        }
        for repo in &bot.allowed_repo_paths {
            let trimmed = repo.trim();
            if trimmed.is_empty()
                || repo.chars().any(|c| c.is_control() || c == '\0')
                || !Path::new(trimmed).is_absolute()
            {
                return Err(format!(
                    "bot '{id}' allowed_repo_paths entry '{repo}' must be a non-empty absolute path without control characters"
                ));
            }
        }
        if bot.skills.len() > MAX_BOT_SKILLS {
            return Err(format!(
                "bot '{id}' skills exceeds maximum ({MAX_BOT_SKILLS})"
            ));
        }
        for sk in &bot.skills {
            crate::memory::validate_skill_name(sk)
                .map_err(|e| format!("bot '{id}' skill '{sk}': {e}"))?;
        }
        let model_override = bot.model_override.trim();
        if model_override.len() > 128
            || model_override.starts_with('-')
            || model_override
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(format!(
                "bot '{id}' model_override must be <= 128 characters without leading '-', whitespace, or control characters"
            ));
        }
        let effort = bot.reasoning_effort.trim();
        if !effort.is_empty() && !ALLOWED_REASONING_EFFORTS.contains(&effort) {
            return Err(format!(
                "bot '{id}' reasoning_effort '{effort}' is invalid (expected empty, off, low, medium, high, or xhigh)"
            ));
        }
        if let Some(soft) = bot.soft_context_budget {
            if !(8_000..=2_000_000).contains(&soft) {
                return Err(format!(
                    "bot '{id}' soft_context_budget {soft} is invalid (expected 8000..=2000000)"
                ));
            }
        }
    }

    // Chat categories validation
    if settings.chat_categories.len() > MAX_CHAT_CATEGORIES {
        return Err(format!(
            "too many chat_categories ({}); maximum allowed is {MAX_CHAT_CATEGORIES}",
            settings.chat_categories.len()
        ));
    }
    let mut seen_category_ids = BTreeSet::new();
    let mut seen_category_names = BTreeSet::new();
    for cat in &settings.chat_categories {
        if cat.id != cat.id.trim() {
            return Err(format!(
                "chat category id '{}' must not have leading or trailing whitespace",
                cat.id
            ));
        }
        let cid = cat.id.as_str();
        if cid.is_empty() || cid.len() > 64 {
            return Err("chat category id must be 1..=64 characters".to_string());
        }
        if cid.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\' | ':' | '\0')
        }) || cid == "."
            || cid.contains("..")
        {
            return Err(format!("chat category id '{cid}' contains invalid characters"));
        }
        if !seen_category_ids.insert(cid.to_string()) {
            return Err(format!("duplicate chat category id '{cid}'"));
        }
        let cname = cat.name.trim();
        if cname.is_empty() || cname.len() > 120 {
            return Err(format!(
                "chat category '{cid}' name must be 1..=120 characters"
            ));
        }
        if cat.name.chars().any(|c| c.is_control() || c == '\0') {
            return Err(format!(
                "chat category '{cid}' name contains control characters"
            ));
        }
        if !seen_category_names.insert(cname.to_lowercase()) {
            return Err(format!("duplicate chat category name '{cname}'"));
        }
    }

    // Chat groups validation
    if settings.chat_groups.len() > MAX_CHAT_GROUPS {
        return Err(format!(
            "too many chat_groups ({}); maximum allowed is {MAX_CHAT_GROUPS}",
            settings.chat_groups.len()
        ));
    }
    let mut seen_group_ids = BTreeSet::new();
    for grp in &settings.chat_groups {
        if grp.id != grp.id.trim() {
            return Err(format!(
                "chat group id '{}' must not have leading or trailing whitespace",
                grp.id
            ));
        }
        let gid = grp.id.as_str();
        if gid.is_empty() || gid.len() > 64 {
            return Err("chat group id must be 1..=64 characters".to_string());
        }
        if gid.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\' | ':' | '\0')
        }) || gid == "."
            || gid.contains("..")
        {
            return Err(format!("chat group id '{gid}' contains invalid characters"));
        }
        if !seen_group_ids.insert(gid.to_string()) {
            return Err(format!("duplicate chat group id '{gid}'"));
        }
        let gname = grp.name.trim();
        if gname.is_empty() || gname.len() > 120 {
            return Err(format!(
                "chat group '{gid}' name must be 1..=120 characters"
            ));
        }
        if grp.name.chars().any(|c| c.is_control() || c == '\0') {
            return Err(format!(
                "chat group '{gid}' name contains control characters"
            ));
        }
        if grp.description.len() > 512
            || grp.description.chars().any(|c| c.is_control() || c == '\0')
        {
            return Err(format!(
                "chat group '{gid}' description must be <= 512 bytes without control characters"
            ));
        }
        if grp.member_bot_ids.is_empty() {
            return Err(format!(
                "chat group '{gid}' must include at least one member bot"
            ));
        }
        for mid in &grp.member_bot_ids {
            let trimmed = mid.trim();
            if !seen_bot_ids.contains(trimmed) {
                return Err(format!(
                    "chat group '{gid}' references unknown bot id '{mid}'"
                ));
            }
        }
        if let Some(ref cid) = grp.category_id {
            let trimmed = cid.trim();
            if !trimmed.is_empty() && !seen_category_ids.contains(trimmed) {
                return Err(format!(
                    "chat group '{gid}' references unknown category id '{cid}'"
                ));
            }
        }
    }

    // bot_category_map validation (F-18: unconditionally verify both bot & category refs)
    for (bid, cid) in &settings.bot_category_map {
        if bid.chars().any(|c| c.is_control() || c == '\0')
            || cid.chars().any(|c| c.is_control() || c == '\0')
        {
            return Err("bot_category_map contains invalid control characters".to_string());
        }
        if !seen_bot_ids.contains(bid.trim()) {
            return Err(format!(
                "bot_category_map references unknown bot id '{bid}'"
            ));
        }
        if !seen_category_ids.contains(cid.trim()) {
            return Err(format!(
                "bot_category_map references unknown category id '{cid}'"
            ));
        }
    }

    // pinned_channel_ids validation (F-18: validate channel format AND target ref integrity)
    if settings.pinned_channel_ids.len() > MAX_PINNED_CHANNELS {
        return Err(format!(
            "too many pinned_channel_ids ({}); maximum allowed is {MAX_PINNED_CHANNELS}",
            settings.pinned_channel_ids.len()
        ));
    }
    for ch in &settings.pinned_channel_ids {
        crate::chat::validate_channel_id(ch)
            .map_err(|e| format!("invalid pinned channel '{ch}': {e}"))?;
        if let Some(gid) = ch.strip_prefix("group:") {
            if !seen_group_ids.contains(gid) {
                return Err(format!(
                    "pinned channel '{ch}' references unknown chat group '{gid}'"
                ));
            }
        } else if let Some(bid) = ch.strip_prefix("bot:") {
            if !seen_bot_ids.contains(bid) {
                return Err(format!(
                    "pinned channel '{ch}' references unknown bot '{bid}'"
                ));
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

/// Drops pins of chats that do not exist, such as the former main Bot. One stale pin must never
/// make the whole file invalid, because that resets every setting.
fn drop_stale_pins(settings: &mut UserSettings, path: &Path) {
    let bots: BTreeSet<&str> = settings.bots.iter().map(|b| b.id.as_str()).collect();
    let groups: BTreeSet<&str> = settings.chat_groups.iter().map(|g| g.id.as_str()).collect();
    settings.pinned_channel_ids.retain(|ch| {
        let known = match ch.split_once(':') {
            Some(("bot", id)) => bots.contains(id),
            Some(("group", id)) => groups.contains(id),
            _ => false,
        };
        let keep = known && crate::chat::validate_channel_id(ch).is_ok();
        if !keep {
            warn!(path = %path.display(), channel = %ch, "dropping a pin of an unknown chat");
        }
        keep
    });
}

/// Drops the retired built-in `bot-mock` and every reference to it. A user-defined bot that reuses
/// the ID (`builtin: false`) is kept. Groups left without members are removed together with their
/// pins, because an empty group fails validation and would reset all settings to defaults.
fn migrate_retired_builtin_mock_bot(settings: &mut UserSettings, path: &Path) {
    const RETIRED_ID: &str = "bot-mock";
    const RETIRED_CHANNEL: &str = "bot:bot-mock";

    let bots_before = settings.bots.len();
    settings.bots.retain(|b| !(b.id == RETIRED_ID && b.builtin));
    let mut migrated = settings.bots.len() != bots_before;
    if settings.bots.iter().any(|b| b.id == RETIRED_ID) {
        return;
    }

    let categories_before = settings.bot_category_map.len();
    settings
        .bot_category_map
        .retain(|bid, _| bid.trim() != RETIRED_ID);
    migrated |= settings.bot_category_map.len() != categories_before;

    let mut emptied_group_channels = BTreeSet::new();
    settings.chat_groups.retain_mut(|grp| {
        let members_before = grp.member_bot_ids.len();
        grp.member_bot_ids.retain(|mid| mid.trim() != RETIRED_ID);
        if grp.member_bot_ids.len() == members_before {
            return true;
        }
        migrated = true;
        if grp.member_bot_ids.is_empty() {
            emptied_group_channels.insert(format!("group:{}", grp.id.trim()));
            return false;
        }
        true
    });

    let pins_before = settings.pinned_channel_ids.len();
    settings.pinned_channel_ids.retain(|ch| {
        let ch = ch.trim();
        ch != RETIRED_CHANNEL && !emptied_group_channels.contains(ch)
    });
    migrated |= settings.pinned_channel_ids.len() != pins_before;

    if migrated {
        warn!(
            path = %path.display(),
            removed_groups = emptied_group_channels.len(),
            "removed retired built-in bot-mock and its references during settings load"
        );
    }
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
                return settings_without_file(path);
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
            Err(Errno::ENOENT) => return settings_without_file(path),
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
                return settings_without_file(path);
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

    let raw_value: serde_json::Value = match serde_json::from_slice(&buf) {
        Ok(v) => v,
        Err(err) => {
            warn!(
                path = %path.display(),
                error = %err,
                "failed to parse settings JSON; falling back to defaults"
            );
            return UserSettings::default();
        }
    };
    let mut parsed: UserSettings = match serde_json::from_value(raw_value.clone()) {
        Ok(s) => s,
        Err(err) => {
            warn!(
                path = %path.display(),
                error = %err,
                "failed to deserialize settings JSON; falling back to defaults"
            );
            return UserSettings::default();
        }
    };
    // A language that is no longer shipped must not reset the other preferences.
    if !ALLOWED_LANGUAGES.contains(&parsed.language.as_str()) {
        parsed.language = "auto".to_string();
    }
    // F-08 / F-18: Migrate legacy bot/category/group IDs containing delimiters (`:`, `/`, `\`,
    // `..`) so older settings.json files are never wiped to defaults during load.
    let sanitize_legacy_id = |raw: &str| -> String {
        let replaced: String = raw
            .trim()
            .chars()
            .map(|c| {
                if c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\' | ':' | '\0') {
                    '-'
                } else {
                    c
                }
            })
            .collect();
        let no_dotdot = replaced.replace("..", "-");
        if no_dotdot.is_empty() || no_dotdot == "." {
            "migrated".to_string()
        } else {
            no_dotdot.chars().take(64).collect()
        }
    };
    let mut bot_id_remap: BTreeMap<String, String> = BTreeMap::new();
    let mut used_bot_ids: BTreeSet<String> = BTreeSet::new();
    for bot in &mut parsed.bots {
        let orig = bot.id.trim().to_string();
        let mut candidate = sanitize_legacy_id(&orig);
        if candidate != orig {
            let base = candidate.clone();
            let mut n = 2usize;
            while used_bot_ids.contains(&candidate) {
                let suffix = format!("-{n}");
                candidate = format!(
                    "{}{}",
                    base.chars().take(64 - suffix.len()).collect::<String>(),
                    suffix
                );
                n += 1;
            }
            bot_id_remap.insert(orig, candidate.clone());
            bot.id = candidate;
        }
        used_bot_ids.insert(bot.id.clone());
    }
    if !bot_id_remap.is_empty() {
        for grp in &mut parsed.chat_groups {
            for mid in &mut grp.member_bot_ids {
                if let Some(mapped) = bot_id_remap.get(mid.trim()) {
                    *mid = mapped.clone();
                }
            }
        }
        let mut remapped_cats = BTreeMap::new();
        for (bid, cid) in std::mem::take(&mut parsed.bot_category_map) {
            let new_bid = bot_id_remap
                .get(bid.trim())
                .cloned()
                .unwrap_or_else(|| bid.clone());
            remapped_cats.insert(new_bid, cid);
        }
        parsed.bot_category_map = remapped_cats;
        parsed.pinned_channel_ids = parsed
            .pinned_channel_ids
            .into_iter()
            .map(|ch| {
                if let Some(rest) = ch.strip_prefix("bot:") {
                    if let Some(mapped) = bot_id_remap.get(rest.trim()) {
                        return format!("bot:{mapped}");
                    }
                }
                ch
            })
            .collect();
    }

    migrate_retired_builtin_mock_bot(&mut parsed, path);

    // F-08: Legacy settings migration — when an older settings.json had custom `bots` and no
    // `chat_groups` field yet, filter default `grp-delivery` members against actual loaded bots
    // (dropping the default group if none match) instead of failing validation and resetting all
    // user settings!
    if raw_value.get("chat_groups").is_none() {
        let loaded_bot_ids: BTreeSet<String> =
            parsed.bots.iter().map(|b| b.id.trim().to_string()).collect();
        let loaded_cat_ids: BTreeSet<String> = parsed
            .chat_categories
            .iter()
            .map(|c| c.id.trim().to_string())
            .collect();
        parsed.chat_groups.retain_mut(|grp| {
            grp.member_bot_ids
                .retain(|mid| loaded_bot_ids.contains(mid.trim()));
            if let Some(ref cid) = grp.category_id {
                if !loaded_cat_ids.contains(cid.trim()) {
                    grp.category_id = None;
                }
            }
            !grp.member_bot_ids.is_empty()
        });
    }
    // R2-01: Normalize FIRST so case/whitespace legacy values like " HIGH " become "high",
    // then migrate only genuinely invalid bot fields per-field without dropping unrelated prefs.
    let mut normalized = parsed.normalized();
    for bot in &mut normalized.bots {
        let model_override = bot.model_override.trim();
        if model_override.len() > 128
            || model_override.starts_with('-')
            || model_override
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            warn!(
                path = %path.display(),
                bot_id = %bot.id,
                "clearing legacy invalid bot model_override during settings load"
            );
            bot.model_override.clear();
        }
        let effort = bot.reasoning_effort.trim();
        if !effort.is_empty() && !ALLOWED_REASONING_EFFORTS.contains(&effort) {
            warn!(
                path = %path.display(),
                bot_id = %bot.id,
                "clearing legacy invalid bot reasoning_effort during settings load"
            );
            bot.reasoning_effort.clear();
        }
        if bot.driver == "agy" {
            if let Some((base, suffix)) = split_legacy_agy_model(&bot.model_override) {
                if bot.reasoning_effort.is_empty() {
                    bot.reasoning_effort = suffix.to_string();
                }
                tracing::info!(bot_id = %bot.id, model = base, "migrated legacy agy model suffix");
                bot.model_override = base.to_string();
            }
        }
        if bot
            .soft_context_budget
            .is_some_and(|soft| !(8_000..=2_000_000).contains(&soft))
        {
            warn!(
                path = %path.display(),
                bot_id = %bot.id,
                "clearing legacy invalid bot soft_context_budget during settings load"
            );
            bot.soft_context_budget = None;
        }
    }
    // Verify programs are re-resolved on every load, so a tool that changed on disk must only drop
    // that one field, never reset every other preference. An empty program blocks merging.
    let clear_invalid_program = |program: &mut String, args: &mut Vec<String>| {
        if program.trim().is_empty() {
            return;
        }
        if let Err(err) = validate_verify_program(program) {
            warn!(path = %path.display(), error = %err, "clearing invalid verify program");
            program.clear();
            args.clear();
        }
    };
    clear_invalid_program(
        &mut normalized.default_verify_program,
        &mut normalized.default_verify_args,
    );
    for wf in &mut normalized.workflows {
        clear_invalid_program(&mut wf.verify_program, &mut wf.verify_args);
    }
    drop_stale_pins(&mut normalized, path);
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
pub(crate) fn open_verified_dir_fd(dir: &Path) -> Result<std::os::fd::OwnedFd, String> {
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
                        "refusing symlinked or invalid Tomo home directory '{}': {e}",
                        base.display()
                    )
                })?;
                let base_stat = fstat(&base_fd).map_err(|e| {
                    format!(
                        "failed to fstat Tomo home directory '{}': {e}",
                        base.display()
                    )
                })?;
                if !SFlag::from_bits_truncate(base_stat.st_mode).contains(SFlag::S_IFDIR) {
                    return Err(format!(
                        "Tomo home path '{}' is not a directory",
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
        assert_eq!(s.workflows[3].mode, "fullstack_dag");
        // Legacy settings files containing `auto_review` must deserialize cleanly and ignore it.
        let legacy_json = serde_json::json!({
            "id": "legacy",
            "name": "Legacy",
            "mode": "single",
            "driver": "claude",
            "auto_review": true
        });
        let parsed: WorkflowPreset =
            serde_json::from_value(legacy_json).expect("legacy auto_review must be ignored");
        assert_eq!(parsed.id, "legacy");
        assert_eq!(s.bots.len(), 3);
        let bot_ids: Vec<&str> = s.bots.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(bot_ids, vec!["bot-arch", "bot-codex", "bot-ui"]);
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
            language: "zh-CN".to_string(),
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

        // Modular kit: vector avatar validation
        let mut good_kit = UserSettings::default();
        good_kit.bots[0].avatar = "kit:mint:beret:round:code:sparkle".to_string();
        assert!(validate_settings(&good_kit, validate_verify_program).is_ok());
        assert!(is_valid_bot_avatar("kit:chalk:none:none:none:none"));
        assert!(!is_valid_bot_avatar("kit:neon:beret:none:none:none"));
        assert!(!is_valid_bot_avatar("kit:mint:beret:none:none"));
        assert!(!is_valid_bot_avatar("kit:mint:evil:none:none:none"));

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
                    avatar: "avatar-arch".to_string(),
                    driver: "mock".to_string(),
                    sandbox_tier: "native".to_string(),
                    persona_prompt: String::new(),
                    enabled: true,
                    builtin: false,
                    default_repo_path: None,
                    allowed_repo_paths: Vec::new(),
                    skills: Vec::new(),
                    model_override: String::new(),
                    reasoning_effort: String::new(),
                    soft_context_budget: None,
                    disabled_builtin_skills: Vec::new(),
                })
                .collect(),
            ..Default::default()
        };
        assert!(validate_settings(&too_many_bots, validate_verify_program).is_err());
    }

    #[test]
    fn bot_skills_and_repo_binding_validation() {
        let root = if cfg!(windows) { "C:" } else { "" };
        let mut s = UserSettings::default();
        s.bots[0].default_repo_path = Some(format!("{root}/Users/tester/repo"));
        s.bots[0].allowed_repo_paths = vec![
            format!("{root}/Users/tester/repo"),
            format!("{root}/Users/tester/other"),
        ];
        s.bots[0].skills = vec!["ego-browser".to_string(), "apple.design_1".to_string()];
        assert!(validate_settings(&s, validate_verify_program).is_ok());

        // Relative default_repo_path
        let mut bad_repo = s.clone();
        bad_repo.bots[0].default_repo_path = Some("relative/repo".to_string());
        assert!(validate_settings(&bad_repo, validate_verify_program).is_err());

        // Control char in allowed_repo_paths
        let mut bad_ctrl = s.clone();
        bad_ctrl.bots[0].allowed_repo_paths = vec!["/tmp/repo\nbad".to_string()];
        assert!(validate_settings(&bad_ctrl, validate_verify_program).is_err());

        // > 16 allowed_repo_paths
        let mut too_many = s.clone();
        too_many.bots[0].allowed_repo_paths = (0..17).map(|i| format!("{root}/tmp/r{i}")).collect();
        assert!(validate_settings(&too_many, validate_verify_program).is_err());

        // Invalid skill names
        for bad_skill in ["", "../evil", "a/b", "bad skill", "..", "."] {
            let mut bs = s.clone();
            bs.bots[0].skills = vec![bad_skill.to_string()];
            assert!(
                validate_settings(&bs, validate_verify_program).is_err(),
                "expected skill {bad_skill:?} to be rejected"
            );
        }

        // > 32 skills
        let mut too_many_skills = s.clone();
        too_many_skills.bots[0].skills = (0..33).map(|i| format!("skill-{i}")).collect();
        assert!(validate_settings(&too_many_skills, validate_verify_program).is_err());

        // Normalization dedups skills
        let mut dup = s.clone();
        dup.bots[0].skills = vec!["ego-browser".to_string(), " ego-browser ".to_string(), "".to_string()];
        assert_eq!(dup.normalized().bots[0].skills, vec!["ego-browser"]);

        // Disabled built-in skills are trimmed, deduplicated, and stripped of unknown names.
        assert!(s.bots[0].disabled_builtin_skills.is_empty());
        dup.bots[0].disabled_builtin_skills = vec![
            " tomo-review ".to_string(),
            "tomo-review".to_string(),
            "ego-browser".to_string(),
        ];
        assert_eq!(
            dup.normalized().bots[0].disabled_builtin_skills,
            vec!["tomo-review"]
        );

        // Backward compat: old settings.json omitting new fields deserializes with defaults
        let old_json = r#"{"language":"en","theme":"dark"}"#;
        let loaded: UserSettings = serde_json::from_str(old_json).unwrap();
        assert_eq!(loaded.bots[0].default_repo_path, None);
        assert!(loaded.bots[0].allowed_repo_paths.is_empty());
        assert!(loaded.bots[0].skills.is_empty());

        // F-02: check_bot_repo_allowed enforces canonical allowlist.
        let tmp = TempDir::new().unwrap();
        let allowed_dir = tmp.path().join("allowed");
        let denied_dir = tmp.path().join("denied");
        std::fs::create_dir_all(&allowed_dir).unwrap();
        std::fs::create_dir_all(&denied_dir).unwrap();
        let mut unrestricted = s.bots[0].clone();
        unrestricted.allowed_repo_paths = Vec::new();
        assert!(check_bot_repo_allowed(&unrestricted, &denied_dir).is_ok());

        let mut restricted = s.bots[0].clone();
        restricted.allowed_repo_paths = vec![allowed_dir.to_string_lossy().to_string()];
        assert!(check_bot_repo_allowed(&restricted, &allowed_dir).is_ok());
        assert!(check_bot_repo_allowed(&restricted, &denied_dir).is_err());

        // F-17: Case-only duplicate bot IDs rejected.
        let mut dup_case = UserSettings::default();
        dup_case.bots[1].id = dup_case.bots[0].id.to_ascii_uppercase();
        assert!(validate_settings(&dup_case, validate_verify_program).is_err());
    }

    #[test]
    fn old_names_of_deepseek_become_the_current_one() {
        let named = |base: &str, model: &str| {
            let mut settings = UserSettings::default();
            (settings.api_providers.deepseek.base_url, settings.api_providers.deepseek.model) = (base.into(), model.into());
            settings.normalized().api_providers.deepseek.model
        };
        assert_eq!(named("", "deepseek-reasoner"), "deepseek-flash");
        assert_eq!(named("", "deepseek-v4-pro"), "deepseek-v4-pro");
        assert_eq!(named("https://own.example/v1", "deepseek-chat"), "deepseek-chat");
    }

    #[test]
    fn api_provider_key_merge_redaction_and_validation() {
        let mut existing = UserSettings::default();
        existing.api_providers.openai.enabled = true;
        existing.api_providers.openai.api_key = "sk-existing-openai-9999".to_string();
        existing.api_providers.anthropic.enabled = true;
        existing.api_providers.anthropic.api_key = "sk-ant-existing-8888".to_string();

        // Empty incoming key preserves existing; sentinel clears; non-empty replaces.
        let mut incoming = existing.clone();
        incoming.api_providers.openai.api_key = String::new();
        incoming.api_providers.anthropic.api_key = API_KEY_CLEAR_SENTINEL.to_string();
        incoming.api_providers.deepseek.enabled = true;
        incoming.api_providers.deepseek.api_key = "sk-ds-new-7777".to_string();
        incoming.merge_api_keys_from(&existing);

        assert_eq!(incoming.api_providers.openai.api_key, "sk-existing-openai-9999");
        assert!(incoming.api_providers.anthropic.api_key.is_empty());
        assert_eq!(incoming.api_providers.deepseek.api_key, "sk-ds-new-7777");

        let ready = incoming.ready_api_driver_ids();
        assert!(ready.contains(&"openai_api".to_string()));
        assert!(ready.contains(&"deepseek_api".to_string()));

        // Both redacted_for_public and stripped_api_keys clear raw keys.
        let pub_copy = incoming.redacted_for_public();
        assert!(pub_copy.api_providers.openai.api_key.is_empty());
        assert!(pub_copy.api_providers.deepseek.api_key.is_empty());
        let stripped = incoming.stripped_api_keys();
        assert!(stripped.api_providers.openai.api_key.is_empty());
        assert!(stripped.api_providers.deepseek.api_key.is_empty());

        let statuses = incoming.api_provider_statuses(true);
        assert_eq!(statuses["openai"].key_hint, "sk-e•••9999");
        assert_eq!(statuses["openai"].source, "saved");
        assert!(incoming.api_provider_statuses(false)["openai"].key_hint.is_empty());

        // Validation rejects bad base_url and reasoning_effort.
        let mut bad_url = UserSettings::default();
        bad_url.api_providers.openai.base_url = "ftp://bad.example.com".to_string();
        assert!(validate_settings(&bad_url, validate_verify_program).is_err());

        let mut bad_effort = UserSettings::default();
        bad_effort.api_providers.gemini.reasoning_effort = "turbo".to_string();
        assert!(validate_settings(&bad_effort, validate_verify_program).is_err());
    }

    #[test]
    fn tracker_multi_scope_normalization_and_backcompat() {
        let mut s = UserSettings::default();
        s.trackers.github.default_repo = "acme/legacy".to_string();
        assert_eq!(s.trackers.github.effective_repos(), vec!["acme/legacy"]);

        s.trackers.github.repos = vec![
            " /acme/web/ ".to_string(),
            "acme/api".to_string(),
            "acme/web".to_string(),
            "".to_string(),
        ];
        s.trackers.linear.team_key = "OLD".to_string();
        s.trackers.linear.team_keys = vec![" ENG ".to_string(), "DES".to_string(), "ENG".to_string()];
        let n = s.normalized();
        assert_eq!(n.trackers.github.repos, vec!["acme/web", "acme/api"]);
        assert_eq!(n.trackers.github.default_repo, "acme/web");
        assert_eq!(n.trackers.github.effective_repos(), vec!["acme/web", "acme/api"]);
        assert_eq!(n.trackers.linear.team_keys, vec!["ENG", "DES"]);
        assert!(n.trackers.linear.team_key.is_empty());
        assert_eq!(n.trackers.linear.effective_team_keys(), vec!["ENG", "DES"]);

        let mut single = UserSettings::default();
        single.trackers.linear.team_keys = vec![" CORE ".to_string()];
        let ns = single.normalized();
        assert_eq!(ns.trackers.linear.team_key, "CORE");
        assert_eq!(ns.trackers.linear.effective_team_keys(), vec!["CORE"]);

        let mut legacy_lin = UserSettings::default();
        legacy_lin.trackers.linear.team_key = "ENG".to_string();
        assert_eq!(legacy_lin.trackers.linear.effective_team_keys(), vec!["ENG"]);
    }

    #[test]
    fn settings_accept_xhigh_for_bots_and_api_providers() {
        let mut settings = UserSettings::default();
        settings.bots[0].reasoning_effort = "xhigh".into();
        settings.api_providers.openai.reasoning_effort = "xhigh".into();
        validate_settings(&settings, validate_verify_program).unwrap();
    }

    #[test]
    fn load_settings_splits_legacy_agy_models_and_preserves_explicit_effort() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        let mut settings = UserSettings::default();
        for (driver, model, effort, expected_model, expected_effort) in [
            ("agy", "gemini-helium-high", "", "gemini-helium", "high"),
            ("agy", "gemini-4-neon-low", "xhigh", "gemini-4-neon", "xhigh"),
            ("agy", "custom-high", "", "custom-high", ""),
            ("gemini_api", "gemini-helium-high", "", "gemini-helium-high", ""),
        ] {
            let bot = &mut settings.bots[0];
            bot.driver = driver.into();
            bot.model_override = model.into();
            bot.reasoning_effort = effort.into();
            std::fs::write(&path, serde_json::to_vec(&settings).unwrap()).unwrap();
            let loaded = load_settings(&path);
            assert_eq!(loaded.bots[0].model_override, expected_model);
            assert_eq!(loaded.bots[0].reasoning_effort, expected_effort);
        }
    }

    #[test]
    fn load_settings_migrates_legacy_invalid_model_override_without_resetting_prefs() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        let mut s = UserSettings {
            language: "en".to_string(),
            ..Default::default()
        };
        s.bots[0].model_override = "my model".to_string();
        s.bots[0].reasoning_effort = "turbo".to_string();
        s.bots[0].soft_context_budget = Some(100);
        s.bots[1].reasoning_effort = " HIGH ".to_string();
        let raw = serde_json::to_string_pretty(&s).unwrap();
        std::fs::write(&path, raw).unwrap();

        let loaded = load_settings(&path);
        assert_eq!(loaded.language, "en");
        assert!(loaded.bots[0].model_override.is_empty());
        assert!(loaded.bots[0].reasoning_effort.is_empty());
        assert!(loaded.bots[0].soft_context_budget.is_none());
        assert_eq!(loaded.bots[1].reasoning_effort, "high");
    }

    #[test]
    fn a_stale_pin_does_not_reset_the_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut s = UserSettings::default();
        s.bots[0].name = "My own Bot".to_string();
        let kept = format!("bot:{}", s.bots[0].id);
        s.pinned_channel_ids =
            ["superagent", kept.as_str(), "bot:gone", "group:gone"].map(String::from).to_vec();
        std::fs::write(&path, serde_json::to_vec(&s).unwrap()).unwrap();

        let loaded = load_settings(&path);
        assert_eq!(loaded.bots[0].name, "My own Bot");
        assert_eq!(loaded.pinned_channel_ids, vec![kept]);
    }

    #[test]
    fn load_settings_strips_retired_builtin_mock_bot_and_references() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        let mut s = UserSettings {
            language: "en".to_string(),
            ..Default::default()
        };
        s.bots[0].persona_prompt = "keep me".to_string();
        let expected = s.normalized();

        let mut mock = s.bots[0].clone();
        mock.id = "bot-mock".to_string();
        mock.driver = "mock".to_string();
        mock.builtin = true;
        s.bots.push(mock);
        s.bot_category_map
            .insert("bot-mock".to_string(), "cat-bots".to_string());
        s.chat_groups[0].member_bot_ids.push("bot-mock".to_string());
        let mut mock_only = s.chat_groups[0].clone();
        mock_only.id = "grp-mock".to_string();
        mock_only.member_bot_ids = vec!["bot-mock".to_string()];
        s.chat_groups.push(mock_only);
        s.pinned_channel_ids
            .extend(["bot:bot-mock".to_string(), "group:grp-mock".to_string()]);
        std::fs::write(&path, serde_json::to_string(&s).unwrap()).unwrap();

        assert_eq!(load_settings(&path), expected);

        // A user-defined bot that reuses the ID keeps its references.
        s.bots.last_mut().unwrap().builtin = false;
        std::fs::write(&path, serde_json::to_string(&s).unwrap()).unwrap();
        let kept = load_settings(&path);
        assert!(kept.bots.iter().any(|b| b.id == "bot-mock"));
        assert!(kept
            .pinned_channel_ids
            .contains(&"bot:bot-mock".to_string()));
    }

    #[test]
    fn load_settings_migrates_retired_cli_drivers_to_agy_without_resetting_prefs() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        let mut raw = serde_json::to_value(UserSettings {
            language: "zh-CN".to_string(),
            ..Default::default()
        })
        .unwrap();
        raw["default_driver"] = "gemini".into();
        raw["default_review_driver"] = "cursor".into();
        raw["gemini_bin"] = "/old/gemini".into();
        raw["cursor_keep_user_mcp"] = true.into();
        raw["bots"][0]["driver"] = "cursor".into();
        raw["bots"][0]["model_override"] = "cursor-only-model".into();
        raw["bots"][1]["driver"] = "gemini_api".into();
        raw["bots"][1]["model_override"] = "gemini-2.5-pro".into();
        raw["workflows"][0]["driver"] = "gemini".into();
        std::fs::write(&path, raw.to_string()).unwrap();

        let loaded = load_settings(&path);
        assert_eq!(loaded.language, "zh-CN", "unrelated prefs must survive");
        assert_eq!(loaded.default_driver, "agy");
        assert_eq!(loaded.default_review_driver, "agy");
        assert_eq!(loaded.workflows[0].driver, "agy");
        assert_eq!(loaded.bots[0].driver, "agy");
        assert!(loaded.bots[0].model_override.is_empty());
        assert_eq!(loaded.bots[1].driver, "gemini_api");
        assert_eq!(loaded.bots[1].model_override, "gemini-2.5-pro");
        assert_eq!(loaded.verify_timeout_secs, 600);
    }

    #[test]
    fn verify_program_resolution_reports_missing_tools_and_load_drops_only_invalid_ones() {
        let mut s = UserSettings {
            language: "en".to_string(),
            default_verify_program: "tomo-missing-tool".to_string(),
            ..Default::default()
        };
        assert!(validate_settings(&s, validate_verify_program).is_ok());
        assert_eq!(s.unresolved_verify_programs(), vec!["tomo-missing-tool"]);
        s.default_verify_program = "ls".to_string();
        assert!(s.unresolved_verify_programs().is_empty());

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        s.default_verify_program = "bash".to_string();
        std::fs::write(&path, serde_json::to_string(&s).unwrap()).unwrap();
        let loaded = load_settings(&path);
        assert_eq!(loaded.language, "en");
        assert!(loaded.default_verify_program.is_empty());
    }

    #[test]
    fn duplicate_chat_category_names_are_rejected_case_insensitively() {
        let mut s = UserSettings::default();
        s.chat_categories.push(ChatCategory {
            id: "cat-custom".to_string(),
            name: "  团队成员  ".to_string(),
            order: 2,
            collapsed: false,
        });
        assert!(validate_settings(&s, validate_verify_program)
            .unwrap_err()
            .contains("duplicate chat category name"));

        s.chat_categories = vec![
            ChatCategory {
                id: "cat-a".to_string(),
                name: "Research".to_string(),
                order: 0,
                collapsed: false,
            },
            ChatCategory {
                id: "cat-b".to_string(),
                name: "research".to_string(),
                order: 1,
                collapsed: false,
            },
        ];
        assert!(validate_settings(&s, validate_verify_program)
            .unwrap_err()
            .contains("duplicate chat category name"));
    }
}
