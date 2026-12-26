use ade_proto::{ActionManifest, AttemptEpoch, AttemptId, RequestId, TokenId};

use crate::capset::PolicyError;

/// Private fields + NO `Clone` / `Copy` / `Deserialize`.
/// Minted exclusively inside `ade_policy::token::arbiter` from an `AuthenticatedHumanDecision`.
#[must_use = "ApprovalToken must be consumed by value to create an EffectIntent"]
pub struct ApprovalToken {
    token_id: TokenId,
    attempt_id: AttemptId,
    attempt_epoch: AttemptEpoch,
    request_id: RequestId,
    manifest_digest: [u8; 32],
    fence: u64,
    policy_revision: u64,
    expires_at_ms: u64,
    _private: (),
}

#[derive(Debug, PartialEq, Eq)]
pub struct ConsumedTokenReceipt {
    pub token_id: TokenId,
    pub attempt_id: AttemptId,
    pub attempt_epoch: AttemptEpoch,
    pub request_id: RequestId,
    pub manifest_digest: [u8; 32],
    pub policy_revision: u64,
}

impl ApprovalToken {
    pub fn token_id(&self) -> TokenId {
        self.token_id
    }

    pub fn request_id(&self) -> RequestId {
        self.request_id
    }

    pub fn policy_revision(&self) -> u64 {
        self.policy_revision
    }

    /// Consume by value (move), verifying exact 6-field binding and expiry.
    pub fn consume(
        self,
        actual_manifest: &ActionManifest,
        now_ms: u64,
    ) -> Result<ConsumedTokenReceipt, PolicyError> {
        let actual_digest = actual_manifest.canonical_digest();
        if self.attempt_id != actual_manifest.attempt_id
            || self.attempt_epoch != actual_manifest.attempt_epoch
            || self.request_id != actual_manifest.request_id
            || self.manifest_digest != actual_digest
            || self.fence != actual_manifest.lease_generation
            || self.policy_revision != actual_manifest.policy_revision
        {
            return Err(PolicyError::TokenBindingMismatch);
        }
        if now_ms >= self.expires_at_ms {
            return Err(PolicyError::TokenExpired);
        }
        Ok(ConsumedTokenReceipt {
            token_id: self.token_id,
            attempt_id: self.attempt_id,
            attempt_epoch: self.attempt_epoch,
            request_id: self.request_id,
            manifest_digest: actual_digest,
            policy_revision: self.policy_revision,
        })
    }
}

pub mod arbiter {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum AuthMethod {
        IpcSessionSecret,
        OsPresenceConfirmed,
    }

    /// Proof that a human decision entered via the separated, authenticated Arbiter channel.
    pub struct AuthenticatedHumanDecision {
        principal: String,
        method: AuthMethod,
        _priv: (),
    }

    impl AuthenticatedHumanDecision {
        pub fn from_verified_channel(
            principal: String,
            method: AuthMethod,
        ) -> Result<Self, PolicyError> {
            if principal.trim().is_empty() {
                return Err(PolicyError::EmptyPrincipal);
            }
            Ok(Self {
                principal,
                method,
                _priv: (),
            })
        }

        pub fn principal(&self) -> &str {
            &self.principal
        }

        pub fn method(&self) -> AuthMethod {
            self.method
        }
    }

    /// Sole minting entry point for `ApprovalToken`.
    pub fn mint_token(
        _decision: &AuthenticatedHumanDecision,
        token_id: TokenId,
        manifest: &ActionManifest,
        expires_at_ms: u64,
    ) -> ApprovalToken {
        ApprovalToken {
            token_id,
            attempt_id: manifest.attempt_id,
            attempt_epoch: manifest.attempt_epoch,
            request_id: manifest.request_id,
            manifest_digest: manifest.canonical_digest(),
            fence: manifest.lease_generation,
            policy_revision: manifest.policy_revision,
            expires_at_ms,
            _private: (),
        }
    }
}
