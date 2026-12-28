use ade_proto::{
    ActionClass, ActionManifest, GrantId, RiskLevel, SandboxTier, TrustLevel,
};

use crate::capset::CapSet;
use crate::grants::ScopedGrant;
use crate::protected_paths::{find_protected_paths, is_protected_branch, matches_target_pattern};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthorizationDecision {
    AutoAllow {
        risk: RiskLevel,
    },
    AuthorizedByScopedGrant {
        grant_id: GrantId,
        risk: RiskLevel,
    },
    RequireHumanApproval {
        risk: RiskLevel,
        reason: String,
        protected_paths: Vec<String>,
    },
    Deny {
        reason: String,
    },
}

pub fn required_capability(class: ActionClass) -> CapSet {
    match class {
        ActionClass::TicketWriteback => CapSet::CAP_TICKET_WRITEBACK,
        ActionClass::NonProtectedBranchPush => CapSet::CAP_PUSH_NON_PROTECTED,
        ActionClass::ProtectedBranchPush => CapSet::CAP_PUSH_PROTECTED,
        ActionClass::ProtectedPathWrite => CapSet::CAP_WRITE_PROTECTED_PATH,
        ActionClass::DestructiveDelete => CapSet::CAP_DESTRUCTIVE_DELETE,
        ActionClass::UnknownExternalWrite => CapSet::CAP_UNKNOWN_EXTERNAL_WRITE,
        ActionClass::PolicyRelax | ActionClass::CredentialOrSandboxWeaken => CapSet::TOP,
    }
}

/// Deterministic risk classification computed solely by policy from kernel-parsed `ActionManifest`.
pub fn classify_risk(
    manifest: &ActionManifest,
    protected_branch_patterns: &[String],
    extra_recipe_paths: &[String],
) -> (RiskLevel, Vec<String>) {
    let protected_hits = find_protected_paths(&manifest.affected_paths, extra_recipe_paths);
    if !protected_hits.is_empty() {
        return (RiskLevel::Critical, protected_hits);
    }
    let risk = match manifest.action_class {
        ActionClass::PolicyRelax
        | ActionClass::CredentialOrSandboxWeaken
        | ActionClass::ProtectedPathWrite => RiskLevel::Critical,
        ActionClass::ProtectedBranchPush | ActionClass::DestructiveDelete => RiskLevel::High,
        ActionClass::NonProtectedBranchPush => {
            if is_protected_branch(&manifest.target_resource, protected_branch_patterns) {
                RiskLevel::Critical
            } else {
                RiskLevel::Medium
            }
        }
        ActionClass::UnknownExternalWrite => RiskLevel::High,
        ActionClass::TicketWriteback => RiskLevel::Low,
    };
    (risk, protected_hits)
}

#[derive(Clone, Debug)]
pub struct PolicyEvalContext<'a> {
    pub effective_cap: CapSet,
    pub trust: TrustLevel,
    pub sandbox_tier: SandboxTier,
    pub policy_revision: u64,
    pub now_ms: u64,
    pub protected_branch_patterns: &'a [String],
    pub extra_recipe_paths: &'a [String],
    pub grants: &'a [ScopedGrant],
}

/// Evaluates an `ActionManifest` without mutating grants (actual deduction happens atomically in Tx1).
pub fn evaluate_action(
    manifest: &ActionManifest,
    ctx: &PolicyEvalContext<'_>,
) -> AuthorizationDecision {
    if manifest.policy_revision != ctx.policy_revision {
        return AuthorizationDecision::Deny {
            reason: format!(
                "stale policy revision: manifest={}, current={}",
                manifest.policy_revision, ctx.policy_revision
            ),
        };
    }

    let (risk, protected_paths) = classify_risk(
        manifest,
        ctx.protected_branch_patterns,
        ctx.extra_recipe_paths,
    );

    // Effective action class escalates when targeting protected paths or protected branches.
    let effective_class = if !protected_paths.is_empty() {
        ActionClass::ProtectedPathWrite
    } else if manifest.action_class == ActionClass::NonProtectedBranchPush
        && is_protected_branch(&manifest.target_resource, ctx.protected_branch_patterns)
    {
        ActionClass::ProtectedBranchPush
    } else {
        manifest.action_class
    };

    // Protected paths and forbidden classes ALWAYS require human approval (never ScopedGrant/AutoAllow).
    if !protected_paths.is_empty() {
        return AuthorizationDecision::RequireHumanApproval {
            risk,
            reason: "touches protected paths requiring dedicated human review".to_string(),
            protected_paths,
        };
    }

    // UntrustedExternal + Tier 0 LocalTrusted forbids AutoAllow on all operations (spec §6.2).
    if ctx.trust == TrustLevel::UntrustedExternal && ctx.sandbox_tier == SandboxTier::LocalTrusted {
        return AuthorizationDecision::RequireHumanApproval {
            risk,
            reason: "UntrustedExternal ticket under Tier 0 LocalTrusted requires human approval"
                .to_string(),
            protected_paths,
        };
    }

    // UntrustedExternal forbids AutoAllow on egress, dependency install, and protected classes.
    if ctx.trust == TrustLevel::UntrustedExternal
        && !matches!(effective_class, ActionClass::TicketWriteback)
    {
        // Still allow ScopedGrant only if class is explicitly grantable (non-protected branch push).
        if !effective_class.is_scoped_grant_allowed() {
            return AuthorizationDecision::RequireHumanApproval {
                risk,
                reason: "UntrustedExternal forbids AutoAllow for this action class".to_string(),
                protected_paths,
            };
        }
    }

    // Check Phase 1 native ScopedGrant eligibility (strictly bounded by EffectiveCap per F07).
    if effective_class.is_scoped_grant_allowed()
        && ctx.effective_cap.contains(required_capability(effective_class))
    {
        for g in ctx.grants {
            if g.action_class == effective_class
                && g.policy_revision == ctx.policy_revision
                && g.remaining_uses > 0
                && ctx.now_ms < g.expires_at_ms
                && matches_target_pattern(&g.target_pattern, &manifest.target_resource)
            {
                return AuthorizationDecision::AuthorizedByScopedGrant {
                    grant_id: g.grant_id,
                    risk,
                };
            }
        }
    }

    // AutoAllow strictly restricted to trusted low-risk writes already within EffectiveCap.
    if ctx.trust >= TrustLevel::HumanAuthored
        && risk == RiskLevel::Low
        && ctx.effective_cap.contains(required_capability(effective_class))
    {
        return AuthorizationDecision::AutoAllow { risk };
    }

    AuthorizationDecision::RequireHumanApproval {
        risk,
        reason: format!(
            "action class {:?} requires human approval (no eligible ScopedGrant)",
            effective_class
        ),
        protected_paths,
    }
}
