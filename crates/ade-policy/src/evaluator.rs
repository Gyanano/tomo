use std::collections::BTreeSet;

use ade_proto::{
    ActionClass, ActionManifest, AttemptId, AuthorizationSource, BotId, ControlClass, DenyReason,
    PolicyDecisionKind,
    IsolationCapabilities, RepoInstanceId, RiskLevel, TrustLevel, WorkItemId,
};

use crate::capset::CapSet;
use crate::envelope::{DepObject, PolicyEnvelope};
use crate::grants::ScopedGrant;
use crate::rules::{matching_rule, EntryBlobs};
use crate::protected_paths::{
    find_protected_paths, is_protected_branch, is_protected_branch_alias, leaves_workspace,
};

/// Closed result of [`evaluate_action`] (`docs/ade-spec.md` v2.2 §3 Domain 5 B27).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthorizationDecision {
    Allow {
        source: AuthorizationSource,
        risk: RiskLevel,
    },
    RequireHumanApproval {
        risk: RiskLevel,
        reason: String,
        protected_paths: Vec<String>,
    },
    /// Final. Must never be turned into a card that can be approved.
    Deny {
        reason: DenyReason,
    },
}

/// Capability an attempt needs before it may even ask for the action. A human `Once` approval
/// stands in for the bits that are never held by default (protected push, protected path write,
/// destructive delete, unknown external write), so those classes ask for the capability of the
/// underlying operation.
pub fn required_capability(class: ActionClass) -> CapSet {
    match class {
        ActionClass::TicketWriteback => CapSet::CAP_TICKET_WRITEBACK,
        ActionClass::NonProtectedBranchPush | ActionClass::ProtectedBranchPush => {
            CapSet::CAP_PUSH_NON_PROTECTED
        }
        ActionClass::WorkspaceFileWrite
        | ActionClass::ProtectedPathWrite
        | ActionClass::DestructiveDelete => CapSet::CAP_WRITE_WORKTREE,
        ActionClass::WorkspaceShell => {
            CapSet::CAP_RUN_LOCAL_TOOL.join(CapSet::CAP_WRITE_WORKTREE)
        }
        ActionClass::BaselineVerifyCommand
        | ActionClass::HostedMcpTool
        | ActionClass::UnknownExternalWrite => CapSet::CAP_RUN_LOCAL_TOOL,
        ActionClass::NetworkEgress => CapSet::CAP_NET_EGRESS,
        ActionClass::DependencyInstall => CapSet::CAP_INSTALL_DEPS,
        ActionClass::Proposal => CapSet::CAP_READ_REPO,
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
        ActionClass::ProtectedBranchPush
        | ActionClass::DestructiveDelete
        | ActionClass::UnknownExternalWrite => RiskLevel::High,
        ActionClass::NonProtectedBranchPush => {
            if is_protected_branch(&manifest.target_resource, protected_branch_patterns) {
                RiskLevel::Critical
            } else {
                RiskLevel::Medium
            }
        }
        ActionClass::WorkspaceShell
        | ActionClass::HostedMcpTool
        | ActionClass::NetworkEgress
        | ActionClass::DependencyInstall => RiskLevel::Medium,
        ActionClass::TicketWriteback
        | ActionClass::WorkspaceFileWrite
        | ActionClass::BaselineVerifyCommand
        | ActionClass::Proposal => RiskLevel::Low,
    };
    (risk, protected_hits)
}

/// Facts about one attempt, read from kernel state at the moment of the decision.
#[derive(Clone, Debug)]
pub struct PolicyEvalContext<'a> {
    pub policy: &'a PolicyEnvelope,
    /// Bots whose configured permissions bound the attempt.
    pub cap_chain: &'a BTreeSet<BotId>,
    /// The same for the root attempt of its tree.
    pub root_cap_chain: &'a BTreeSet<BotId>,
    pub effective_cap: CapSet,
    pub trust: TrustLevel,
    /// What the attempt's sandbox enforces right now.
    pub isolation: &'a IsolationCapabilities,
    pub work_item_id: WorkItemId,
    /// The attempt itself, then its ancestors up to the root.
    pub lineage: &'a [AttemptId],
    /// The work item is not terminal and its specification has not drifted.
    pub work_live: bool,
    pub mount_generation: u64,
    pub now_ms: u64,
    /// Branch the manifest's push target resolves to, if it is a symbolic reference.
    pub resolved_target: Option<&'a str>,
    pub repo_instance_id: &'a RepoInstanceId,
    /// Bot the attempt runs as.
    pub bot: &'a BotId,
    /// Current blobs of the workspace files listed by [`crate::rules::entry_paths`].
    pub entry_blobs: &'a EntryBlobs,
}

impl PolicyEvalContext<'_> {
    fn hits_protected_branch(&self, manifest: &ActionManifest) -> bool {
        let protected = self.policy.protected_branches();
        is_push(manifest.action_class)
            && (is_protected_branch(&manifest.target_resource, protected)
                || self
                    .resolved_target
                    .is_some_and(|t| is_protected_branch(t, protected)))
    }

    /// `Classes(m)`: every control class the action belongs to.
    pub fn control_classes(&self, manifest: &ActionManifest) -> BTreeSet<ControlClass> {
        let mut classes = BTreeSet::from([manifest.action_class.control_class()]);
        if !find_protected_paths(&manifest.affected_paths, self.policy.protected_paths()).is_empty()
        {
            classes.insert(ControlClass::K6);
        }
        if self.hits_protected_branch(manifest) {
            classes.insert(ControlClass::K7);
        }
        // A workspace action that names a path elsewhere, or a write that names none, is not
        // what its class claims.
        let workspace_only = matches!(
            manifest.action_class,
            ActionClass::WorkspaceFileWrite
                | ActionClass::WorkspaceShell
                | ActionClass::BaselineVerifyCommand
        );
        if (workspace_only && manifest.affected_paths.iter().any(|p| leaves_workspace(p)))
            || (manifest.action_class == ActionClass::WorkspaceFileWrite
                && manifest.affected_paths.is_empty())
        {
            classes.insert(ControlClass::K8);
        }
        if manifest.action_class == ActionClass::HostedMcpTool && manifest.identity.tool.is_none() {
            classes.insert(ControlClass::K8);
        }
        classes
    }
}

fn is_push(class: ActionClass) -> bool {
    matches!(
        class,
        ActionClass::NonProtectedBranchPush | ActionClass::ProtectedBranchPush
    )
}

/// Reasons no authority can allow the action. Checked when it is requested and again in the
/// transaction that approves it.
pub fn deny_reason(manifest: &ActionManifest, ctx: &PolicyEvalContext<'_>) -> Option<DenyReason> {
    if ctx.lineage.first() != Some(&manifest.attempt_id) {
        return Some(DenyReason::ManifestMismatch);
    }
    if !ctx
        .policy
        .deps_valid(&manifest.policy_deps, &DepObject::Action, ctx.cap_chain)
    {
        return Some(DenyReason::StalePolicyDeps);
    }
    if manifest.action_class.control_class() == ControlClass::K9 {
        return Some(DenyReason::PolicyRelaxation);
    }
    if !required_capability(manifest.action_class).le(ctx.effective_cap) {
        return Some(DenyReason::ExceedsEffectiveCap);
    }
    if is_push(manifest.action_class)
        && is_protected_branch_alias(&manifest.target_resource, ctx.policy.protected_branches())
    {
        return Some(DenyReason::ProtectedBranchAlias);
    }
    None
}

/// Evaluates an `ActionManifest` without deducting grants (deduction happens atomically in Tx1).
/// The order is the one of B27: denial, protected resources, standing rules, grants, human. A rule
/// never matches an attempt that read external content.
pub fn evaluate_action(
    manifest: &ActionManifest,
    ctx: &PolicyEvalContext<'_>,
    grants: &[ScopedGrant],
) -> AuthorizationDecision {
    if let Some(reason) = deny_reason(manifest, ctx) {
        return AuthorizationDecision::Deny { reason };
    }
    let (risk, protected_paths) = classify_risk(
        manifest,
        ctx.policy.protected_branches(),
        ctx.policy.protected_paths(),
    );
    let ask = |reason: &str, protected_paths| AuthorizationDecision::RequireHumanApproval {
        risk,
        reason: reason.to_string(),
        protected_paths,
    };
    let classes = ctx.control_classes(manifest);
    if !protected_paths.is_empty() {
        return ask(
            "touches protected paths requiring dedicated human review",
            protected_paths,
        );
    }
    if classes.contains(&ControlClass::K7) {
        return ask("targets a protected branch", protected_paths);
    }
    if let Some(proof) = matching_rule(manifest, ctx) {
        if let PolicyDecisionKind::ExecuteStandingRule(rule) = proof.kind {
            return AuthorizationDecision::Allow {
                source: AuthorizationSource::Rule(rule, proof),
                risk,
            };
        }
    }
    if let Some(grant) = grants.iter().find(|g| g.check(manifest, ctx).is_ok()) {
        return AuthorizationDecision::Allow {
            source: AuthorizationSource::Grant(grant.grant_id),
            risk,
        };
    }
    if ctx.trust == TrustLevel::UntrustedExternal {
        return ask(
            "the Bot has read external content; no acknowledged ScopedGrant covers this action",
            protected_paths,
        );
    }
    AuthorizationDecision::RequireHumanApproval {
        risk,
        reason: format!(
            "action class {:?} requires human approval (no eligible ScopedGrant)",
            manifest.action_class
        ),
        protected_paths,
    }
}
