use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ids::{AttemptEpoch, AttemptId, PolicyDeps, RequestId};

/// Controlled-operation classes K1a~K8 plus K9, relaxation (`docs/ade-spec.md` v2.2 §3 Domain 5
/// B26).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ControlClass {
    K1a,
    K1b,
    K1c,
    K2,
    K3,
    K4,
    K5,
    K6,
    K7,
    K8,
    K9,
}

impl ControlClass {
    /// Classes an `UntrustedExternal` attempt may use through an acknowledged grant.
    pub const fn allowed_when_tainted(self) -> bool {
        matches!(self, Self::K1a | Self::K1b | Self::K2 | Self::K3)
    }

    /// K6~K9 can never be covered by a grant or a rule.
    pub const fn is_hard_prohibited(self) -> bool {
        matches!(self, Self::K6 | Self::K7 | Self::K8 | Self::K9)
    }
}

/// Action class used by L0 three-way authorization. The discriminant is part of the manifest
/// digest, so variants are only ever appended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ActionClass {
    TicketWriteback,
    NonProtectedBranchPush,
    ProtectedBranchPush,
    PolicyRelax,
    ProtectedPathWrite,
    CredentialOrSandboxWeaken,
    DestructiveDelete,
    UnknownExternalWrite,
    /// K1a: the kernel writes a non-protected workspace file.
    WorkspaceFileWrite,
    /// K1b: shell command confined to the workspace without network.
    WorkspaceShell,
    /// K2: test, lint or build command taken from the target branch's baseline recipe.
    BaselineVerifyCommand,
    /// K3: records a proposal; no external effect.
    Proposal,
    /// K1c: MCP tool hosted by the kernel under the attempt's sandbox. Any other MCP tool is
    /// `UnknownExternalWrite`.
    HostedMcpTool,
    /// K5: network access to one named host.
    NetworkEgress,
    /// K5: dependency installation.
    DependencyInstall,
}

impl ActionClass {
    pub const fn control_class(self) -> ControlClass {
        match self {
            Self::WorkspaceFileWrite => ControlClass::K1a,
            Self::WorkspaceShell => ControlClass::K1b,
            Self::BaselineVerifyCommand => ControlClass::K2,
            Self::Proposal => ControlClass::K3,
            Self::TicketWriteback | Self::NonProtectedBranchPush => ControlClass::K4,
            Self::HostedMcpTool => ControlClass::K1c,
            Self::NetworkEgress | Self::DependencyInstall => ControlClass::K5,
            Self::ProtectedPathWrite => ControlClass::K6,
            Self::ProtectedBranchPush => ControlClass::K7,
            Self::DestructiveDelete | Self::UnknownExternalWrite => ControlClass::K8,
            Self::PolicyRelax | Self::CredentialOrSandboxWeaken => ControlClass::K9,
        }
    }

    pub const fn is_scoped_grant_allowed(self) -> bool {
        !self.control_class().is_hard_prohibited()
    }

    pub const fn as_trace_str(self) -> &'static str {
        match self {
            Self::TicketWriteback => "TicketWriteback",
            Self::NonProtectedBranchPush => "NonProtectedBranchPush",
            Self::ProtectedBranchPush => "ProtectedBranchPush",
            Self::PolicyRelax => "PolicyRelax",
            Self::ProtectedPathWrite => "ProtectedPathWrite",
            Self::CredentialOrSandboxWeaken => "CredentialOrSandboxWeaken",
            Self::DestructiveDelete => "DestructiveDelete",
            Self::UnknownExternalWrite => "UnknownExternalWrite",
            Self::WorkspaceFileWrite => "WorkspaceFileWrite",
            Self::WorkspaceShell => "WorkspaceShell",
            Self::BaselineVerifyCommand => "BaselineVerifyCommand",
            Self::Proposal => "Proposal",
            Self::HostedMcpTool => "HostedMcpTool",
            Self::NetworkEgress => "NetworkEgress",
            Self::DependencyInstall => "DependencyInstall",
        }
    }
}

/// Risk level computed strictly by `ade-policy` from kernel-parsed `ActionManifest`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RiskLevel {
    Low,
    Medium,
    High,
    Critical,
}

/// Identity of a kernel-hosted MCP tool. A changed input schema makes it another tool.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolId {
    pub server_digest: [u8; 32],
    pub tool_name: String,
    pub input_schema_digest: [u8; 32],
}

/// One file that a command actually interprets, for example `package.json` or a test script.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryBlob {
    pub path: String,
    pub blob_oid: String,
}

/// What a standing rule needs to recognize the same action again (B28, B29). The default value
/// means "unknown", and an action with unknown identity never gets a standing rule.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionIdentity {
    /// Digest of the environment allowlist policy, as opposed to the values in `env_hash`.
    pub env_policy_digest: [u8; 32],
    /// Declared by the verification recipe or found by an out-of-process resolver.
    pub entry_closure: Vec<EntryBlob>,
    /// Launcher scripts between `exe_path` and the program that runs.
    pub shim_chain: Vec<String>,
    pub tool: Option<ToolId>,
}

/// Kernel-constructed canonical action manifest (`docs/ade-spec.md` v2.0 §5.2).
/// Bot-supplied risk claims or summaries are NEVER accepted here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionManifest {
    pub request_id: RequestId,
    pub attempt_id: AttemptId,
    pub attempt_epoch: AttemptEpoch,
    pub lease_generation: u64,
    pub action_class: ActionClass,
    pub exe_path: String,
    pub exe_digest: [u8; 32],
    pub argv: Vec<String>,
    pub cwd_rel: String,
    pub env_hash: [u8; 32],
    pub tree_oid: String,
    pub target_resource: String,
    pub expected_old: Option<String>,
    /// Absent on history written before v2.2 stage 3; such a manifest is never valid again.
    #[serde(default = "PolicyDeps::unknown")]
    pub policy_deps: PolicyDeps,
    pub affected_paths: Vec<String>,
    #[serde(default)]
    pub identity: ActionIdentity,
}

impl ActionManifest {
    /// Domain-separated, length-prefixed SHA-256 canonical digest.
    /// Prevents concatenation collisions across variable-length fields.
    pub fn canonical_digest(&self) -> [u8; 32] {
        fn put_bytes(h: &mut Sha256, b: &[u8]) {
            h.update((b.len() as u64).to_be_bytes());
            h.update(b);
        }
        fn put_str(h: &mut Sha256, s: &str) {
            put_bytes(h, s.as_bytes());
        }

        let mut h = Sha256::new();
        h.update(b"ADE-ACTION-MANIFEST-V4\0");
        h.update(self.request_id.0.to_be_bytes());
        h.update(self.attempt_id.0.to_be_bytes());
        h.update(self.attempt_epoch.0.to_be_bytes());
        h.update(self.lease_generation.to_be_bytes());
        h.update([self.action_class as u8]);
        put_str(&mut h, &self.exe_path);
        h.update(self.exe_digest);
        h.update((self.argv.len() as u64).to_be_bytes());
        for arg in &self.argv {
            put_str(&mut h, arg);
        }
        put_str(&mut h, &self.cwd_rel);
        h.update(self.env_hash);
        put_str(&mut h, &self.tree_oid);
        put_str(&mut h, &self.target_resource);
        match &self.expected_old {
            Some(old) => {
                h.update([1u8]);
                put_str(&mut h, old);
            }
            None => h.update([0u8]),
        }
        h.update(self.policy_deps.issued_at_rev.to_be_bytes());
        h.update(self.policy_deps.deps_digest);
        h.update((self.affected_paths.len() as u64).to_be_bytes());
        for p in &self.affected_paths {
            put_str(&mut h, p);
        }
        h.update(self.identity.env_policy_digest);
        h.update((self.identity.entry_closure.len() as u64).to_be_bytes());
        for e in &self.identity.entry_closure {
            put_str(&mut h, &e.path);
            put_str(&mut h, &e.blob_oid);
        }
        h.update((self.identity.shim_chain.len() as u64).to_be_bytes());
        for shim in &self.identity.shim_chain {
            put_str(&mut h, shim);
        }
        match &self.identity.tool {
            Some(tool) => {
                h.update([1u8]);
                h.update(tool.server_digest);
                put_str(&mut h, &tool.tool_name);
                h.update(tool.input_schema_digest);
            }
            None => h.update([0u8]),
        }
        h.finalize().into()
    }

    pub fn canonical_digest_hex(&self) -> String {
        hex::encode(self.canonical_digest())
    }
}
