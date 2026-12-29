use ade_proto::{
    ActionClass, ActionManifest, ControlClass, GrantId, GrantScope, PolicyDeps, Principal,
    TrustLevel,
};
use serde::{Deserialize, Serialize};

use crate::capset::PolicyError;
use crate::envelope::DepObject;
use crate::evaluator::{required_capability, PolicyEvalContext};
use crate::evidence::IssueScopedGrant;
use crate::protected_paths::{
    matches_target_pattern, normalize_repo_path, pattern_may_hit_protected_branch,
};

pub const MAX_GRANT_USES: u32 = 50;
pub const MAX_GRANT_LIFETIME_MS: u64 = 24 * 60 * 60 * 1000;
pub const MAX_TAINTED_GRANT_USES: u32 = 10;
pub const MAX_TAINTED_GRANT_LIFETIME_MS: u64 = 60 * 60 * 1000;
pub const MAX_GRANTS_PER_WORK_ITEM: usize = 10;

/// Human-signed grant for one attempt tree (`docs/ade-spec.md` v2.2 §3 Domain 5 B31, T4.8 e).
///
/// The record is immutable apart from `remaining_uses` and `revoked_at_ms`, which mirror the
/// conditional updates of the WAL.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopedGrant {
    pub grant_id: GrantId,
    pub scope: GrantScope,
    pub action_class: ActionClass,
    pub target_pattern: String,
    pub remaining_uses: u32,
    pub expires_at_ms: u64,
    /// The grant dies with the mount that issued it.
    pub mount_generation: u64,
    pub taint_ack: bool,
    pub policy_deps: PolicyDeps,
    pub issued_by: Principal,
    pub revoked_at_ms: Option<u64>,
}

/// Kernel-enforced bounds on uses and lifetime. Overflow and an expiry in the past are errors.
pub fn check_grant_limits(
    max_uses: u32,
    now_ms: u64,
    expires_at_ms: u64,
    taint_ack: bool,
) -> Result<(), PolicyError> {
    let (uses, lifetime) = if taint_ack {
        (MAX_TAINTED_GRANT_USES, MAX_TAINTED_GRANT_LIFETIME_MS)
    } else {
        (MAX_GRANT_USES, MAX_GRANT_LIFETIME_MS)
    };
    if max_uses == 0 || max_uses > uses {
        return Err(PolicyError::GrantLimit(if taint_ack {
            "uses must be 1..=10 when taint is acknowledged"
        } else {
            "uses must be 1..=50"
        }));
    }
    match expires_at_ms.checked_sub(now_ms) {
        Some(ms) if ms > 0 && ms <= lifetime => Ok(()),
        _ => Err(PolicyError::GrantLimit(if taint_ack {
            "lifetime must be at most 1 hour when taint is acknowledged"
        } else {
            "lifetime must be at most 24 hours"
        })),
    }
}

/// Trust and isolation part of T4.8 (e), for one class of the action.
///
/// K1b and K2 claim confinement, so they need an enforcing sandbox even for a trusted attempt.
pub fn trust_permits(
    class: ControlClass,
    trust: TrustLevel,
    taint_ack: bool,
    enforced_isolation: bool,
) -> Result<(), PolicyError> {
    let tainted = trust == TrustLevel::UntrustedExternal;
    if tainted && !(taint_ack && class.allowed_when_tainted()) {
        return Err(PolicyError::TaintNotCovered);
    }
    let needs_isolation = tainted || matches!(class, ControlClass::K1b | ControlClass::K2);
    if needs_isolation && !enforced_isolation {
        return Err(PolicyError::IsolationNotEnforced);
    }
    Ok(())
}

impl ScopedGrant {
    /// Validates the terms a human signed. `ctx` describes the root attempt of the scope.
    pub fn issue(
        grant_id: GrantId,
        terms: &IssueScopedGrant,
        issued_by: Principal,
        ctx: &PolicyEvalContext<'_>,
    ) -> Result<Self, PolicyError> {
        let class = terms.action_class;
        if !class.is_scoped_grant_allowed() {
            return Err(PolicyError::ForbiddenForScopedGrant(class.as_trace_str()));
        }
        check_grant_limits(
            terms.max_uses,
            ctx.now_ms,
            terms.expires_at_ms,
            terms.taint_ack,
        )?;
        if terms.taint_ack && !class.control_class().allowed_when_tainted() {
            return Err(PolicyError::ForbiddenForScopedGrant(class.as_trace_str()));
        }
        if ctx.lineage != [terms.root_attempt_id]
            || ctx.work_item_id != terms.work_item_id
            || !ctx.work_live
        {
            return Err(PolicyError::GrantOutOfScope);
        }
        let pattern = terms.target_pattern.trim();
        let forbidden_target = || PolicyError::ForbiddenGrantTarget(terms.target_pattern.clone());
        let prefix = pattern.strip_suffix('*').unwrap_or(pattern);
        if prefix.is_empty() || prefix.contains('*') || prefix == "refs/heads/" {
            return Err(forbidden_target());
        }
        // A prefix of a command line says nothing about what the rest of it does.
        let is_command = matches!(
            class,
            ActionClass::WorkspaceShell
                | ActionClass::BaselineVerifyCommand
                | ActionClass::NetworkEgress
                | ActionClass::DependencyInstall
        );
        if (is_command && pattern.ends_with('*'))
            || (class == ActionClass::NonProtectedBranchPush
                && pattern_may_hit_protected_branch(pattern, ctx.policy.protected_branches()))
        {
            return Err(forbidden_target());
        }
        let policy_deps = ctx
            .policy
            .issue_deps(&DepObject::Action, ctx.cap_chain)
            .ok_or(PolicyError::StalePolicyDeps)?;
        Ok(Self {
            grant_id,
            scope: GrantScope {
                work_item_id: terms.work_item_id,
                root_attempt_id: terms.root_attempt_id,
            },
            action_class: class,
            target_pattern: pattern.to_string(),
            remaining_uses: terms.max_uses,
            expires_at_ms: terms.expires_at_ms,
            mount_generation: ctx.mount_generation,
            taint_ack: terms.taint_ack,
            policy_deps,
            issued_by,
            revoked_at_ms: None,
        })
    }

    /// Conditions that must hold from deduction until dispatch. Everything is read from the current
    /// state, so losing isolation or trust after the grant was issued takes effect here.
    pub fn check_source(&self, ctx: &PolicyEvalContext<'_>) -> Result<(), PolicyError> {
        if self.revoked_at_ms.is_some() {
            return Err(PolicyError::GrantRevoked);
        }
        if ctx.work_item_id != self.scope.work_item_id
            || !ctx.lineage.contains(&self.scope.root_attempt_id)
            || !ctx.work_live
            || ctx.mount_generation != self.mount_generation
        {
            return Err(PolicyError::GrantOutOfScope);
        }
        if ctx.now_ms >= self.expires_at_ms {
            return Err(PolicyError::GrantExhaustedOrExpired);
        }
        // The dependency chain is the one of the root attempt the grant was issued to. Bots added
        // further down the tree are covered by the manifest's own dependencies.
        let root_chain = ctx.root_cap_chain;
        if !ctx
            .policy
            .deps_valid(&self.policy_deps, &DepObject::Action, root_chain)
        {
            return Err(PolicyError::StalePolicyDeps);
        }
        trust_permits(
            self.action_class.control_class(),
            ctx.trust,
            self.taint_ack,
            ctx.isolation.enforced_isolation(),
        )
    }

    /// Whole deduction guard T4.8 (e). Changes nothing; Tx1 performs the deduction.
    pub fn check(
        &self,
        manifest: &ActionManifest,
        ctx: &PolicyEvalContext<'_>,
    ) -> Result<(), PolicyError> {
        let class = manifest.action_class;
        let classes = ctx.control_classes(manifest);
        if class != self.action_class || classes.iter().any(|c| c.is_hard_prohibited()) {
            return Err(PolicyError::ForbiddenForScopedGrant(class.as_trace_str()));
        }
        if !required_capability(class).le(ctx.effective_cap) {
            return Err(PolicyError::EffectiveCapDenied(class.as_trace_str()));
        }
        self.check_target(manifest)?;
        if self.remaining_uses == 0 {
            return Err(PolicyError::GrantExhaustedOrExpired);
        }
        self.check_source(ctx)
    }

    fn check_target(&self, manifest: &ActionManifest) -> Result<(), PolicyError> {
        let mismatch = |target: &str| {
            PolicyError::GrantTargetMismatch(target.to_string(), self.target_pattern.clone())
        };
        if self.action_class != ActionClass::WorkspaceFileWrite {
            return if matches_target_pattern(&self.target_pattern, &manifest.target_resource) {
                Ok(())
            } else {
                Err(mismatch(&manifest.target_resource))
            };
        }
        // Every written path must match, in normalized form, not only the declared target.
        let (prefix, is_prefix) = match self.target_pattern.strip_suffix('*') {
            Some(p) => (p, true),
            None => (self.target_pattern.as_str(), false),
        };
        let prefix = prefix.to_ascii_lowercase();
        for path in manifest
            .affected_paths
            .iter()
            .chain([&manifest.target_resource])
        {
            let ok = normalize_repo_path(path).is_some_and(|p| {
                if is_prefix {
                    p.starts_with(&prefix)
                } else {
                    p == prefix
                }
            });
            if !ok {
                return Err(mismatch(path));
            }
        }
        Ok(())
    }
}
