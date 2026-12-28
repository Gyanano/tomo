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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsolationCapabilities {
    pub tier: SandboxTier,
    pub restricts_fs_write: bool,
    pub denies_credential_read: bool,
    pub denies_egress: bool,
    pub denies_kernel_port: bool,
    pub kills_process_tree: bool,
    pub provider_name: String,
    pub detail: String,
}

impl IsolationCapabilities {
    pub fn tier0_local(provider_name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            tier: SandboxTier::LocalTrusted,
            restricts_fs_write: false,
            denies_credential_read: false,
            denies_egress: false,
            denies_kernel_port: false,
            kills_process_tree: true,
            provider_name: provider_name.into(),
            detail: detail.into(),
        }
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
