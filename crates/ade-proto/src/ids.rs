use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RepoId(pub u64);

/// Persistent WAL-bound repository instance identity (128-bit CSPRNG hex, v2.1 E7/F14).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RepoInstanceId(pub String);

impl RepoInstanceId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Monotonic delegation generation per parent attempt (v2.1 E2/F04).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DelegationGen(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TargetRef(pub String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct WorkItemId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AttemptId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AttemptEpoch(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TurnId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SpanId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RequestId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EffectId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct WorkspaceId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GrantId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TokenId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ArtifactId(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArtifactRef {
    pub id: ArtifactId,
    pub version: u64,
    pub content_hash: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Principal {
    Human(String),
    Attempt(AttemptId),
    Kernel,
    Connector(String),
    /// Written by the kernel only, backed by a `PolicyDecisionProof`. Cannot hold a workspace
    /// lease (`LeaseHolder` has no such variant) and is never a physical writer (v2.2 B07).
    Policy(PolicyDecisionKind),
}

/// Authenticated arbiter user name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct UserId(pub String);

/// Standing-rule identity: monotonic, never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RuleId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct InterruptionId(pub u64);

/// Exact plan an automatic dispatch is bound to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PlanBinding {
    pub plan_id: u64,
    pub plan_digest: [u8; 32],
}

/// Closed set of decisions the kernel may take without a human (v2.2 B35).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PolicyDecisionKind {
    ContinueTurn,
    CompleteNonCode,
    EnqueueAutoMerge,
    ExecuteStandingRule(RuleId),
    DispatchApprovedPlan(PlanBinding),
    ResumeInterrupted(InterruptionId),
}

/// How a human was authenticated. Total order: `ChannelSession < Presence`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AuthMethod {
    ChannelSession,
    Presence,
}

/// Policy sections a decision depended on, captured at issue time. Validity compares
/// `deps_digest` only; `issued_at_rev` is history.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PolicyDeps {
    pub issued_at_rev: u64,
    pub deps_digest: [u8; 32],
}

impl PolicyDeps {
    /// Stands for records written before dependencies were tracked. Matches no policy.
    pub const fn unknown() -> Self {
        Self {
            issued_at_rev: 0,
            deps_digest: [0; 32],
        }
    }
}

/// Human workspace holder derived from an accepted arbiter command (v2.2 B09).
/// Private fields, no `Clone`, no `Deserialize`.
#[derive(Debug, PartialEq, Eq)]
pub struct HumanLeaseHolder {
    user: UserId,
    command_id: u64,
    auth_method: AuthMethod,
}

impl HumanLeaseHolder {
    /// Reserved for `ade-policy`, which calls it while consuming an authenticated takeover
    /// decision. Rust has no cross-crate friend visibility, so
    /// `crates/ade-kernel/tests/v4_principal_and_history.rs` checks that no other crate calls it.
    #[doc(hidden)]
    pub fn from_consumed_arbiter_decision(
        user: UserId,
        command_id: u64,
        auth_method: AuthMethod,
    ) -> Self {
        Self {
            user,
            command_id,
            auth_method,
        }
    }

    pub fn user(&self) -> &UserId {
        &self.user
    }

    pub fn command_id(&self) -> u64 {
        self.command_id
    }

    pub fn auth_method(&self) -> AuthMethod {
        self.auth_method
    }
}

/// Principals that may hold an exclusive workspace lease.
#[derive(Debug, PartialEq, Eq)]
pub enum LeaseHolder {
    Attempt(AttemptId),
    Human(HumanLeaseHolder),
}

impl LeaseHolder {
    pub fn principal(&self) -> Principal {
        match self {
            Self::Attempt(aid) => Principal::Attempt(*aid),
            Self::Human(h) => Principal::Human(h.user.0.clone()),
        }
    }
}

/// P1 anchor for multi-repo coordinated changesets (v2.0 enforces len == 1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeSetRef {
    pub members: Vec<(RepoId, TargetRef)>,
}

impl ChangeSetRef {
    pub fn single(repo_id: RepoId, target_ref: TargetRef) -> Self {
        Self {
            members: vec![(repo_id, target_ref)],
        }
    }

    pub fn is_single_repo(&self) -> bool {
        self.members.len() == 1
    }
}
