use serde::{Deserialize, Serialize};

use crate::ids::TurnId;

/// Three-tier pluggable sandbox classification (`docs/ade-spec.md` v2.1 §6.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SandboxTier {
    LocalTrusted = 0,
    NativeLightweight = 1,
    ContainerOrRemote = 2,
}

impl SandboxTier {
    /// Joins two sandbox tiers (stronger isolation wins; never weakens).
    pub const fn join(self, other: Self) -> Self {
        if (self as u8) >= (other as u8) {
            self
        } else {
            other
        }
    }
}

/// What the sandbox enforces at the OS level for one launched process (v2.2 B16). A bit is `true`
/// only if the process cannot break the restriction, not if the driver promises to respect it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsolationCapabilities {
    /// Label claimed by the provider. Kernel decisions use [`Self::effective_tier`].
    pub tier: SandboxTier,
    #[serde(default)]
    pub network_denied: bool,
    /// Nothing outside the attempt workspace is writable, shared temp directories included.
    #[serde(default)]
    pub workspace_only_write: bool,
    #[serde(default)]
    pub git_dir_readonly: bool,
    /// Bot homes and skill directories are read-only.
    #[serde(default)]
    pub bot_home_readonly: bool,
    pub denies_credential_read: bool,
    pub denies_kernel_port: bool,
    pub kills_process_tree: bool,
    pub provider_name: String,
    pub detail: String,
}

impl IsolationCapabilities {
    pub fn tier0_local(provider_name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            tier: SandboxTier::LocalTrusted,
            network_denied: false,
            workspace_only_write: false,
            git_dir_readonly: false,
            bot_home_readonly: false,
            denies_credential_read: false,
            denies_kernel_port: false,
            kills_process_tree: true,
            provider_name: provider_name.into(),
            detail: detail.into(),
        }
    }

    /// Tier the kernel acts on. Which bits Tier 1 and Tier 2 need individually is still open
    /// (`docs/ade-spec.md` §8.4), so anything short of all four counts as Tier 0 (B53).
    pub fn effective_tier(&self) -> SandboxTier {
        if self.network_denied
            && self.workspace_only_write
            && self.git_dir_readonly
            && self.bot_home_readonly
        {
            self.tier
        } else {
            SandboxTier::LocalTrusted
        }
    }

    /// `EnforcedIsolation(a)` of T4.8.
    pub fn enforced_isolation(&self) -> bool {
        self.effective_tier() >= SandboxTier::NativeLightweight
    }
}

/// P1 anchor for 3-tier long-session suspension & resume (`docs/ade-spec.md` v2.0 §3 Domain 3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRef {
    pub harness: String,
    pub cli_version: String,
    pub session_id: String,
    pub last_turn: TurnId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessCapabilities {
    pub protocol_version: String,
    pub harness_name: String,
    pub isolation: IsolationCapabilities,
    pub supports_steer_ack: bool,
    pub supports_session_resume: bool,
    pub supports_turn_correlation: bool,
    pub cost_unit: String,
    pub rate_limit_scope: String,
}
