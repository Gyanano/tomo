use std::collections::BTreeMap;

use ade_proto::AttemptId;
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PolicyError {
    #[error("action class {0} is forbidden for ScopedGrant")]
    ForbiddenForScopedGrant(&'static str),
    #[error("effective capability denied action class {0}")]
    EffectiveCapDenied(&'static str),
    #[error("target pattern '{0}' is forbidden for ScopedGrant")]
    ForbiddenGrantTarget(String),
    #[error("ScopedGrant exhausted or expired")]
    GrantExhaustedOrExpired,
    #[error("ScopedGrant was revoked")]
    GrantRevoked,
    #[error("ScopedGrant does not cover this attempt, mount or work item state")]
    GrantOutOfScope,
    #[error("ScopedGrant limit: {0}")]
    GrantLimit(&'static str),
    #[error("ScopedGrant does not cover an attempt that read external content")]
    TaintNotCovered,
    #[error("the sandbox does not enforce the isolation this action class needs")]
    IsolationNotEnforced,
    #[error("policy sections this authorization depends on have changed")]
    StalePolicyDeps,
    #[error("action denied: {0}")]
    Denied(ade_proto::DenyReason),
    #[error("ScopedGrant target mismatch: '{0}' does not match '{1}'")]
    GrantTargetMismatch(String, String),
    #[error("policy revision mismatch: expected {expected}, got {actual}")]
    PolicyRevisionMismatch { expected: u64, actual: u64 },
    #[error("ApprovalToken binding mismatch")]
    TokenBindingMismatch,
    #[error("ApprovalToken expired")]
    TokenExpired,
    #[error("bot-initiated ratchet outside actor's own subtree is denied")]
    OutOfSubtreeRatchet,
    #[error("unknown attempt id {0:?} in capability tree")]
    UnknownAttempt(AttemptId),
    #[error("policy amendment proof rejected: {0}")]
    AmendmentRejected(&'static str),
    #[error("authenticated human principal must not be empty")]
    EmptyPrincipal,
    #[error("arbiter channel rejected: {0}")]
    ChannelRejected(&'static str),
    #[error("human decision was issued for a different command payload")]
    EvidencePayloadMismatch,
    #[error("policy decision proof does not match this use")]
    PolicyProofMismatch,
    /// The change needs a completed presence challenge (B33).
    #[error("PresenceRequired: this change needs system-level confirmation by a human")]
    PresenceRequired,
    #[error("PresenceRejected: {0}")]
    PresenceRejected(#[from] crate::presence::PresenceRejection),
    #[error("standing rule rejected: {0}")]
    RuleRejected(&'static str),
    #[error("standing rule does not apply: {0}")]
    RuleNotApplicable(&'static str),
    #[error("trust violation: {0}")]
    TrustViolation(&'static str),
    #[error("AutoMergeProtectedBranchDenied: target pattern '{0}' may hit a protected branch")]
    AutoMergeProtectedBranchDenied(String),
    #[error("autonomy guard rejected: {0}")]
    AutonomyDenied(&'static str),
}

/// Independent capability-atom powerset lattice (`docs/ade-spec.md` v2.0 §3 Domain 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapSet(pub u64);

impl CapSet {
    pub const BOTTOM: Self = Self(0);
    pub const TOP: Self = Self(u64::MAX);

    pub const CAP_READ_REPO: Self = Self(1 << 0);
    pub const CAP_WRITE_WORKTREE: Self = Self(1 << 1);
    pub const CAP_RUN_LOCAL_TOOL: Self = Self(1 << 2);
    pub const CAP_NET_EGRESS: Self = Self(1 << 3);
    pub const CAP_INSTALL_DEPS: Self = Self(1 << 4);
    pub const CAP_TICKET_WRITEBACK: Self = Self(1 << 5);
    pub const CAP_PUSH_NON_PROTECTED: Self = Self(1 << 6);
    pub const CAP_PUSH_PROTECTED: Self = Self(1 << 7);
    pub const CAP_WRITE_PROTECTED_PATH: Self = Self(1 << 8);
    pub const CAP_DESTRUCTIVE_DELETE: Self = Self(1 << 9);
    pub const CAP_UNKNOWN_EXTERNAL_WRITE: Self = Self(1 << 10);

    pub const DEFAULT_LOCAL_SAFE: Self = Self(
        Self::CAP_READ_REPO.0
            | Self::CAP_WRITE_WORKTREE.0
            | Self::CAP_RUN_LOCAL_TOOL.0
            | Self::CAP_TICKET_WRITEBACK.0
            | Self::CAP_PUSH_NON_PROTECTED.0,
    );

    /// `HostMaximum` can never contain more. The missing atoms are the hard-prohibited ones
    /// (K6~K8), which only a human approval of one request may stand in for.
    pub const HOST_CEILING: Self =
        Self(Self::DEFAULT_LOCAL_SAFE.0 | Self::CAP_NET_EGRESS.0 | Self::CAP_INSTALL_DEPS.0);

    pub const fn le(self, other: Self) -> bool {
        (self.0 & !other.0) == 0
    }

    pub const fn meet(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub const fn join(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn diff(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub const fn contains(self, required: Self) -> bool {
        required.le(self)
    }

    pub const fn ratchet(self, limit: Self) -> Self {
        self.meet(limit)
    }

    pub const fn effective_root(local: Self, host_max: Self) -> Self {
        local.meet(host_max)
    }

    pub const fn effective_child(local: Self, parent_eff: Self, resource_bound: Self) -> Self {
        local.meet(parent_eff).meet(resource_bound)
    }

    /// Four-way meet for high-freedom specialist Bot spawning (v2.1 E3/F07).
    pub const fn effective_specialist(
        requested: Self,
        settings_floor: Self,
        creator_eff: Self,
        resource_bound: Self,
    ) -> Self {
        requested
            .meet(settings_floor)
            .meet(creator_eff)
            .meet(resource_bound)
    }
}

#[derive(Clone, Debug)]
struct CapNode {
    parent: Option<AttemptId>,
    local_cap: CapSet,
    resource_bound: CapSet,
}

/// Real-time parent-child capability meet tree.
/// Tightening a parent immediately constrains every descendant without stale cached grants.
#[derive(Clone, Debug)]
pub struct CapabilityTree {
    host_max: CapSet,
    nodes: BTreeMap<AttemptId, CapNode>,
}

impl CapabilityTree {
    pub fn new(host_max: CapSet) -> Self {
        Self {
            host_max,
            nodes: BTreeMap::new(),
        }
    }

    pub fn host_max(&self) -> CapSet {
        self.host_max
    }

    pub fn set_host_max(&mut self, new_host_max: CapSet) {
        self.host_max = new_host_max;
    }

    pub fn insert_root(&mut self, id: AttemptId, local_cap: CapSet) {
        self.nodes.insert(
            id,
            CapNode {
                parent: None,
                local_cap,
                resource_bound: CapSet::TOP,
            },
        );
    }

    pub fn insert_child(
        &mut self,
        id: AttemptId,
        parent: AttemptId,
        local_cap: CapSet,
        resource_bound: CapSet,
    ) -> Result<(), PolicyError> {
        if !self.nodes.contains_key(&parent) {
            return Err(PolicyError::UnknownAttempt(parent));
        }
        self.nodes.insert(
            id,
            CapNode {
                parent: Some(parent),
                local_cap,
                resource_bound,
            },
        );
        Ok(())
    }

    pub fn effective_cap(&self, id: AttemptId) -> Result<CapSet, PolicyError> {
        let mut cur = id;
        let mut acc = self.host_max;
        let mut steps = 0usize;
        loop {
            steps += 1;
            if steps > self.nodes.len() + 1 {
                return Err(PolicyError::OutOfSubtreeRatchet);
            }
            let node = self
                .nodes
                .get(&cur)
                .ok_or(PolicyError::UnknownAttempt(cur))?;
            acc = acc.meet(node.local_cap).meet(node.resource_bound);
            match node.parent {
                Some(p) => cur = p,
                None => return Ok(acc),
            }
        }
    }

    pub fn is_in_subtree(&self, actor: AttemptId, target: AttemptId) -> Result<bool, PolicyError> {
        if !self.nodes.contains_key(&actor) {
            return Err(PolicyError::UnknownAttempt(actor));
        }
        if !self.nodes.contains_key(&target) {
            return Err(PolicyError::UnknownAttempt(target));
        }
        let mut cur = target;
        let mut steps = 0usize;
        loop {
            if cur == actor {
                return Ok(true);
            }
            steps += 1;
            if steps > self.nodes.len() + 1 {
                return Ok(false);
            }
            match self.nodes.get(&cur).and_then(|n| n.parent) {
                Some(p) => cur = p,
                None => return Ok(false),
            }
        }
    }

    /// Bot-initiated monotonic ratchet: permitted ONLY on self or strict descendants.
    /// Prevents a prompt-injected bot from ratcheting global/sibling policies as a DoS.
    pub fn bot_ratchet(
        &mut self,
        actor: AttemptId,
        target: AttemptId,
        limit: CapSet,
    ) -> Result<CapSet, PolicyError> {
        if !self.is_in_subtree(actor, target)? {
            return Err(PolicyError::OutOfSubtreeRatchet);
        }
        if let Some(node) = self.nodes.get_mut(&target) {
            node.local_cap = node.local_cap.ratchet(limit);
        }
        self.effective_cap(target)
    }

    /// Kernel/Human monotonic ratchet on any node.
    pub fn kernel_ratchet(&mut self, target: AttemptId, limit: CapSet) -> Result<CapSet, PolicyError> {
        let node = self
            .nodes
            .get_mut(&target)
            .ok_or(PolicyError::UnknownAttempt(target))?;
        node.local_cap = node.local_cap.ratchet(limit);
        self.effective_cap(target)
    }
}
