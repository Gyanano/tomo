//! Policy sections, dependency digests and authorization sources
//! (`docs/ade-spec.md` v2.2 §3 Domain 5 B25/B31, Domain 8 B42).

use serde::{Deserialize, Serialize};

use crate::ids::{
    AttemptId, GrantId, PolicyDecisionKind, PolicyDeps, RuleId, TargetRef, TokenId, WorkItemId,
};

/// Configured Bot identity (the `id` in user settings).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BotId(pub String);

impl BotId {
    /// Attempts started without a configured Bot depend on this section. The name cannot clash
    /// with a configured Bot, whose IDs never contain `<`.
    pub fn unassigned() -> Self {
        Self("<unassigned>".to_string())
    }

    /// The built-in dispatcher of the shared chat channels. It is not a configured Bot and has no
    /// rights beyond owning what it dispatched.
    pub fn superagent() -> Self {
        Self("<superagent>".to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum CapScope {
    Host,
    Bot(BotId),
}

/// One independently digested part of the policy. Declaration order is the canonical key order.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SectionKey {
    Cap(CapScope),
    Protected,
    Recipe(TargetRef),
    Autonomy,
    Rule(RuleId),
}

/// Link from an effect to the policy decision that allowed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PolicyProofRef {
    pub kind: PolicyDecisionKind,
    pub input_digest: [u8; 32],
    pub policy_deps: PolicyDeps,
}

/// The one authority behind an effect. Committed together with `EffectRecord(Intent)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AuthorizationSource {
    Token(TokenId),
    Grant(GrantId),
    Rule(RuleId, PolicyProofRef),
    AutoMerge(PolicyProofRef),
}

/// Attempts a `ScopedGrant` covers: `root_attempt_id` and its descendants in one work item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GrantScope {
    pub work_item_id: WorkItemId,
    pub root_attempt_id: AttemptId,
}

/// Why an action was denied. A denial is final: no card is raised for it (B27).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DenyReason {
    ExceedsEffectiveCap,
    /// Relaxing policy, credentials or the sandbox is an `AmendPolicy`, never an action approval.
    PolicyRelaxation,
    /// The policy sections the manifest was built on changed, or cannot be computed.
    StalePolicyDeps,
    /// The branch differs from a protected branch only in letter case.
    ProtectedBranchAlias,
    /// The manifest names another attempt than the one that submitted it.
    ManifestMismatch,
}

impl std::fmt::Display for DenyReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ExceedsEffectiveCap => "action exceeds the attempt's effective capability",
            Self::PolicyRelaxation => "policy relaxation must go through AmendPolicy",
            Self::StalePolicyDeps => "policy sections this action depends on have changed",
            Self::ProtectedBranchAlias => "branch is a case-only alias of a protected branch",
            Self::ManifestMismatch => "manifest does not belong to the requesting attempt",
        })
    }
}
