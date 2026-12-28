use ade_proto::{ActionClass, GrantId, Principal};
use serde::{Deserialize, Serialize};

use crate::capset::{CapSet, PolicyError};
use crate::evaluator::required_capability;
use crate::protected_paths::{is_protected_branch, matches_target_pattern};

/// Phase 1 native bounded grant (`docs/ade-spec.md` v2.0 §3 Domain 5).
/// Hard-coded forbidden classes (protected branches, policy relaxation, protected paths,
/// credential/sandbox weakening, destructive delete, unknown external write) are rejected
/// both at construction and at every deduction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopedGrant {
    pub grant_id: GrantId,
    pub action_class: ActionClass,
    pub target_pattern: String,
    pub remaining_uses: u32,
    pub expires_at_ms: u64,
    pub policy_revision: u64,
    pub issued_by: Principal,
}

impl ScopedGrant {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        grant_id: GrantId,
        action_class: ActionClass,
        target_pattern: String,
        max_uses: u32,
        expires_at_ms: u64,
        policy_revision: u64,
        issued_by: Principal,
        protected_branch_patterns: &[String],
    ) -> Result<Self, PolicyError> {
        if !action_class.is_scoped_grant_allowed() {
            return Err(PolicyError::ForbiddenForScopedGrant(
                action_class.as_trace_str(),
            ));
        }
        let pat = target_pattern.trim();
        if pat.is_empty() || pat == "*" || pat == "refs/heads/*" {
            return Err(PolicyError::ForbiddenGrantTarget(target_pattern));
        }
        if action_class == ActionClass::NonProtectedBranchPush
            && is_protected_branch(pat, protected_branch_patterns)
        {
            return Err(PolicyError::ForbiddenGrantTarget(target_pattern));
        }
        Ok(Self {
            grant_id,
            action_class,
            target_pattern: pat.to_string(),
            remaining_uses: max_uses,
            expires_at_ms,
            policy_revision,
            issued_by,
        })
    }

    pub fn try_deduct(
        &mut self,
        requested_class: ActionClass,
        effective_cap: CapSet,
        target: &str,
        policy_revision: u64,
        now_ms: u64,
        protected_branch_patterns: &[String],
    ) -> Result<GrantId, PolicyError> {
        if !requested_class.is_scoped_grant_allowed() || requested_class != self.action_class {
            return Err(PolicyError::ForbiddenForScopedGrant(
                requested_class.as_trace_str(),
            ));
        }
        if !required_capability(requested_class).le(effective_cap) {
            return Err(PolicyError::EffectiveCapDenied(
                requested_class.as_trace_str(),
            ));
        }
        if requested_class == ActionClass::NonProtectedBranchPush
            && is_protected_branch(target, protected_branch_patterns)
        {
            return Err(PolicyError::ForbiddenForScopedGrant(
                ActionClass::ProtectedBranchPush.as_trace_str(),
            ));
        }
        if !matches_target_pattern(&self.target_pattern, target) {
            return Err(PolicyError::GrantTargetMismatch(
                target.to_string(),
                self.target_pattern.clone(),
            ));
        }
        if policy_revision != self.policy_revision {
            return Err(PolicyError::PolicyRevisionMismatch {
                expected: self.policy_revision,
                actual: policy_revision,
            });
        }
        if self.remaining_uses == 0 || now_ms >= self.expires_at_ms {
            return Err(PolicyError::GrantExhaustedOrExpired);
        }
        self.remaining_uses -= 1;
        Ok(self.grant_id)
    }
}

/// L0 policy relaxation proof obligation (`docs/ade-spec.md` v2.0 §3 Domain 5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyAmendmentProof {
    pub old_revision: u64,
    pub cap_before: CapSet,
    pub cap_after: CapSet,
    pub host_max: CapSet,
    pub scope_covered: bool,
    pub respects_host_isolation: bool,
    pub os_presence_verified: bool,
}

impl PolicyAmendmentProof {
    /// Validates the proof obligation and returns `delta = cap_after \ cap_before`.
    pub fn validate(&self, current_revision: u64) -> Result<CapSet, PolicyError> {
        if self.old_revision != current_revision {
            return Err(PolicyError::PolicyRevisionMismatch {
                expected: current_revision,
                actual: self.old_revision,
            });
        }
        if !self.scope_covered {
            return Err(PolicyError::AmendmentRejected("scope not covered"));
        }
        if !self.cap_after.le(self.host_max) {
            return Err(PolicyError::AmendmentRejected(
                "cap_after exceeds host_max",
            ));
        }
        if !self.respects_host_isolation {
            return Err(PolicyError::AmendmentRejected(
                "violates host isolation boundary",
            ));
        }
        if !self.os_presence_verified {
            return Err(PolicyError::AmendmentRejected(
                "OS-level human presence confirmation required",
            ));
        }
        Ok(self.cap_after.diff(self.cap_before))
    }
}
