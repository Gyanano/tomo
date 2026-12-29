//! Presence challenge (`docs/ade-spec.md` v2.2 §6.3 B54).
//!
//! The kernel issues a challenge, asks the operating system itself, and hands the outcome to
//! [`PresenceChallenge::verify`]. That function is the only constructor of [`PresenceEvidence`].

use ade_proto::UserId;
use thiserror::Error;

pub const PRESENCE_TTL_MS: u64 = 120_000;

/// What one challenge is about. Compared field by field with the live state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceBinding {
    /// 128 bits from the CSPRNG of the operating system.
    pub nonce: u128,
    pub command_digest: [u8; 32],
    pub user: UserId,
    pub repo_instance_id: String,
    pub mount_generation: u64,
    pub policy_revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresenceProvider {
    LocalOs,
    /// Reserved. No outcome of a paired device is accepted yet.
    PairedDevice,
}

/// Outcome a provider reports for the challenge it was shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresenceAttestation {
    pub provider: PresenceProvider,
    pub nonce: u128,
    /// The provider answered from an earlier authentication instead of asking the human now.
    pub cached: bool,
}

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum PresenceRejection {
    #[error("the presence challenge has expired")]
    Expired,
    #[error("the presence challenge was already used")]
    AlreadyUsed,
    #[error("the presence challenge belongs to another command or state")]
    BindingMismatch,
    #[error("a cached authentication does not count as presence")]
    CachedResult,
    #[error("this presence provider is not accepted")]
    UnsupportedProvider,
    #[error("no such presence challenge")]
    Unknown,
}

/// Lives in memory only. No `Clone` and no `Serialize`, so a restart ends it.
#[derive(Debug)]
pub struct PresenceChallenge {
    binding: PresenceBinding,
    expires_at_ms: u64,
    used: bool,
}

impl PresenceChallenge {
    pub fn issue(binding: PresenceBinding, now_ms: u64) -> Self {
        Self {
            binding,
            expires_at_ms: now_ms.saturating_add(PRESENCE_TTL_MS),
            used: false,
        }
    }

    pub fn nonce(&self) -> u128 {
        self.binding.nonce
    }

    pub fn is_expired(&self, now_ms: u64) -> bool {
        now_ms >= self.expires_at_ms
    }

    /// Sole constructor of [`PresenceEvidence`]. `live` is read from the command and the kernel
    /// state at this moment. The challenge is spent only if every check passes.
    pub fn verify(
        &mut self,
        live: &PresenceBinding,
        attestation: PresenceAttestation,
        now_ms: u64,
    ) -> Result<PresenceEvidence, PresenceRejection> {
        if self.is_expired(now_ms) {
            return Err(PresenceRejection::Expired);
        }
        if self.used {
            return Err(PresenceRejection::AlreadyUsed);
        }
        if self.binding != *live || attestation.nonce != self.binding.nonce {
            return Err(PresenceRejection::BindingMismatch);
        }
        if attestation.cached {
            return Err(PresenceRejection::CachedResult);
        }
        if attestation.provider != PresenceProvider::LocalOs {
            return Err(PresenceRejection::UnsupportedProvider);
        }
        self.used = true;
        Ok(PresenceEvidence {
            binding: self.binding.clone(),
        })
    }
}

/// Proof of a completed presence challenge. Private fields, no `Clone`, no `Deserialize`.
#[must_use = "presence evidence upgrades exactly one decision"]
#[derive(Debug)]
pub struct PresenceEvidence {
    pub(crate) binding: PresenceBinding,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding() -> PresenceBinding {
        PresenceBinding {
            nonce: 7,
            command_digest: [1; 32],
            user: UserId("alice".into()),
            repo_instance_id: "repo-a".into(),
            mount_generation: 3,
            policy_revision: 5,
        }
    }

    const PRESENT: PresenceAttestation = PresenceAttestation {
        provider: PresenceProvider::LocalOs,
        nonce: 7,
        cached: false,
    };

    #[test]
    fn every_binding_field_is_checked_and_failures_do_not_spend_the_challenge() {
        type Mutate = fn(&mut PresenceBinding);
        let forgeries: [Mutate; 6] = [
            |b| b.nonce = 8,
            |b| b.command_digest = [2; 32],
            |b| b.user = UserId("mallory".into()),
            |b| b.repo_instance_id = "repo-b".into(),
            |b| b.mount_generation = 4,
            |b| b.policy_revision = 6,
        ];
        let mut c = PresenceChallenge::issue(binding(), 1_000);
        for mutate in forgeries {
            let mut live = binding();
            mutate(&mut live);
            assert_eq!(
                c.verify(&live, PRESENT, 2_000).unwrap_err(),
                PresenceRejection::BindingMismatch
            );
        }
        for (attestation, expected) in [
            (PresenceAttestation { nonce: 8, ..PRESENT }, PresenceRejection::BindingMismatch),
            (PresenceAttestation { cached: true, ..PRESENT }, PresenceRejection::CachedResult),
            (
                PresenceAttestation { provider: PresenceProvider::PairedDevice, ..PRESENT },
                PresenceRejection::UnsupportedProvider,
            ),
        ] {
            assert_eq!(c.verify(&binding(), attestation, 2_000).unwrap_err(), expected);
        }
        assert!(c.verify(&binding(), PRESENT, 2_000).is_ok());
        assert_eq!(
            c.verify(&binding(), PRESENT, 2_001).unwrap_err(),
            PresenceRejection::AlreadyUsed
        );
    }

    #[test]
    fn a_challenge_lives_for_at_most_120_seconds() {
        let mut c = PresenceChallenge::issue(binding(), 1_000);
        assert_eq!(
            c.verify(&binding(), PRESENT, 121_000).unwrap_err(),
            PresenceRejection::Expired
        );
        assert!(c.verify(&binding(), PRESENT, 120_999).is_ok());
    }
}
