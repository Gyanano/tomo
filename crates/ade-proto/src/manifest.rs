use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ids::{AttemptEpoch, AttemptId, RequestId};

/// 8-variant action class used by L0 three-way authorization.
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
}

impl ActionClass {
    /// Phase 1 native ScopedGrant hard-coded allowlist.
    /// Forbidden classes MUST NEVER be covered by ScopedGrant.
    pub const fn is_scoped_grant_allowed(self) -> bool {
        matches!(self, Self::TicketWriteback | Self::NonProtectedBranchPush)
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
    pub policy_revision: u64,
    pub affected_paths: Vec<String>,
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
        h.update(b"ADE-ACTION-MANIFEST-V2\0");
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
        h.update(self.policy_revision.to_be_bytes());
        h.update((self.affected_paths.len() as u64).to_be_bytes());
        for p in &self.affected_paths {
            put_str(&mut h, p);
        }
        h.finalize().into()
    }

    pub fn canonical_digest_hex(&self) -> String {
        hex::encode(self.canonical_digest())
    }
}
