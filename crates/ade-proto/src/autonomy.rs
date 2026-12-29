//! Soft autonomy preferences (`docs/ade-spec.md` v2.2 §3 Domain 5 B36).
//!
//! An `AutonomyGrant` only shapes what a Bot asks the human. Kernel guards never read its text.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ids::{AuthMethod, UserId};
use crate::policy::BotId;

pub const MAX_ACTIVE_AUTONOMY_GRANTS: usize = 20;
pub const MAX_PENDING_AUTONOMY_PROPOSALS: usize = 3;
pub const MAX_AUTONOMY_TEXT_SCALARS: usize = 500;
pub const MAX_AUTONOMY_TEXT_BYTES: usize = 2000;

/// Identifier of one soft preference or pending preference proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AutonomyGrantId(pub u64);

/// Human-issued natural-language soft preference for a Bot (`docs/ade-spec.md` v2.2 B36).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutonomyGrant {
    pub grant_id: AutonomyGrantId,
    pub bot_id: BotId,
    pub text: String,
    pub text_digest: [u8; 32],
    pub issued_by: UserId,
    pub auth_method: AuthMethod,
    pub command_id: u64,
    pub policy_rev_at_issue: u64,
    pub created_at_ms: u64,
    #[serde(default)]
    pub revoked_at_ms: Option<u64>,
    #[serde(default)]
    pub revoked_by: Option<UserId>,
}

/// Validates soft-preference text without truncating.
/// Enforces: non-empty, <= 500 Unicode scalar values, <= 2000 UTF-8 bytes, no control chars except `\n`.
pub fn validate_autonomy_text(text: &str) -> Result<(), &'static str> {
    if text.trim().is_empty() {
        return Err("autonomy preference text must not be empty");
    }
    if text.len() > MAX_AUTONOMY_TEXT_BYTES {
        return Err("autonomy preference text exceeds 2000 UTF-8 bytes");
    }
    if text.chars().count() > MAX_AUTONOMY_TEXT_SCALARS {
        return Err("autonomy preference text exceeds 500 Unicode scalar values");
    }
    if text.chars().any(|c| c.is_control() && c != '\n') {
        return Err("autonomy preference text must not contain control characters except newline");
    }
    Ok(())
}

/// Canonical domain-separated SHA-256 digest of a soft preference text.
pub fn autonomy_text_digest(text: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"ADE-AUTONOMY-GRANT-TEXT-V1\0");
    h.update((text.len() as u64).to_be_bytes());
    h.update(text.as_bytes());
    h.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_text_bounds_and_control_chars() {
        assert!(validate_autonomy_text("Prefer fewer questions.\nKeep summaries brief.").is_ok());
        assert!(validate_autonomy_text("   \n  ").is_err());
        assert!(validate_autonomy_text("a\rb").is_err());
        assert!(validate_autonomy_text("a\0b").is_err());
        assert!(validate_autonomy_text(&"a".repeat(500)).is_ok());
        assert!(validate_autonomy_text(&"a".repeat(501)).is_err());
        // 500 4-byte emoji = 2000 bytes (ok); 500 4-byte + ASCII already rejected by scalar count.
        assert!(validate_autonomy_text(&"😀".repeat(500)).is_ok());
        assert!(validate_autonomy_text(&"😀".repeat(501)).is_err());
    }
}
