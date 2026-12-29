//! Unforgeable decision authority (`docs/ade-spec.md` v2.2 §3 Domain 5 B34/B35, §5.2 B52).
//!
//! `Human` authority exists only as a value derived from [`ArbiterChannelEvidence`], and that
//! evidence exists only as the output of [`verify_arbiter_channel`]. Every command has its own
//! payload type, so evidence for one command does not type-check at the entry of another, and the
//! payload digest rejects evidence issued for different arguments of the same command.

use std::marker::PhantomData;

use ade_proto::{
    ActionClass, ActionPredicate, AnswerChoice, AskId, AttemptEpoch, AttemptId, AuthMethod,
    AutoMergeMode, AutonomyGrantId, BotId, EffectId, GrantId, HumanLeaseHolder, InterruptionId,
    MergeOperationId, PolicyDecisionKind, PolicyDeps, PolicyProofRef, RequestId, RootBudget,
    RuleBots, RuleId, TargetRef, UserId, WorkItemId, WorkspaceId,
};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::capset::PolicyError;
pub use crate::presence::PresenceEvidence;
use crate::presence::PresenceRejection;

/// Payload of one arbiter command. Its canonical digest is what the evidence is bound to.
pub trait ArbiterCommand: Serialize {
    const KIND: &'static str;

    fn digest(&self) -> Result<[u8; 32], PolicyError> {
        let body = serde_json::to_vec(self)
            .map_err(|_| PolicyError::ChannelRejected("command payload is not serializable"))?;
        let mut h = Sha256::new();
        h.update(b"ADE-ARBITER-COMMAND-V1\0");
        h.update((Self::KIND.len() as u64).to_be_bytes());
        h.update(Self::KIND.as_bytes());
        h.update((body.len() as u64).to_be_bytes());
        h.update(&body);
        Ok(h.finalize().into())
    }
}

macro_rules! arbiter_commands {
    ($($name:ident { $($field:ident : $ty:ty),* $(,)? })*) => {$(
        #[derive(Clone, Debug, PartialEq, Eq, Serialize)]
        pub struct $name { $(pub $field: $ty),* }
        impl ArbiterCommand for $name {
            const KIND: &'static str = stringify!($name);
        }
    )*};
}

arbiter_commands! {
    ApproveOneShot { attempt_id: AttemptId, request_id: RequestId, expires_at_ms: u64 }
    IssueScopedGrant {
        work_item_id: WorkItemId, root_attempt_id: AttemptId, action_class: ActionClass,
        target_pattern: String, max_uses: u32, expires_at_ms: u64, taint_ack: bool,
    }
    RevokeScopedGrant { grant_id: GrantId }
    ApproveSession {
        attempt_id: AttemptId, request_id: RequestId, manifest_digest: [u8; 32],
        scope_digest: [u8; 32], max_uses: Option<u32>,
    }
    ApproveAndAmend {
        attempt_id: AttemptId, request_id: RequestId, manifest_digest: [u8; 32],
        scope_digest: [u8; 32],
    }
    AmendPolicy {
        expected_revision: u64, cap_after_bits: u64, summary: String,
        protected_paths: Option<Vec<String>>, protected_branches: Option<Vec<String>>,
        auto_continue: Option<bool>,
        auto_complete_noncode: Option<bool>,
        auto_merge: Option<AutoMergeMode>,
    }
    CreateStandingRule {
        expected_revision: u64, predicate: ActionPredicate, bots: RuleBots,
        replaces: Option<RuleId>,
    }
    ConfirmRuleProposal { request_id: RequestId, predicate_digest: [u8; 32] }
    RejectRuleProposal { request_id: RequestId }
    RevokeStandingRule { rule_id: RuleId }
    CommentAndReject {
        attempt_id: AttemptId, request_id: RequestId, comment: String, fail_attempt: bool,
    }
    SteerAttempt { attempt_id: AttemptId, instruction: String }
    AbortAttempt { attempt_id: AttemptId }
    ResumeInterrupted {
        attempt_id: AttemptId, interruption_id: InterruptionId, attempt_epoch: AttemptEpoch,
        instruction: Option<String>,
    }
    AbandonInterrupted {
        attempt_id: AttemptId, interruption_id: InterruptionId, attempt_epoch: AttemptEpoch,
    }
    MessageBot { bot_id: BotId, message_digest: [u8; 32] }
    ResolveUnknownEffect { effect_id: EffectId, mark_committed: bool, receipt_id: String }
    TakeOverWorkspace { workspace_id: WorkspaceId }
    ReturnWorkspace { workspace_id: WorkspaceId }
    FollowUpAttempt { attempt_id: AttemptId, instruction: String }
    AdoptOption { work_item_id: WorkItemId, attempt_id: AttemptId }
    TopUpRootBudget { work_item_id: WorkItemId, amounts: RootBudget }
    AcceptDispatchPlan { plan_digest: [u8; 32] }
}

/// Raw inputs of one mutating arbiter request. The kernel supplies them; this crate judges them.
pub struct ArbiterChannelRequest<'a> {
    pub presented_session_token: &'a str,
    pub expected_session_token: &'a str,
    pub presented_repo_instance: &'a str,
    pub presented_mount_generation: u64,
    pub live_repo_instance: &'a str,
    pub live_mount_generation: u64,
    pub user: UserId,
    pub command_id: u64,
}

/// Proof that one authenticated arbiter request carried exactly the payload `C`.
/// Private fields, no `Clone`, no `Deserialize`.
#[must_use = "evidence authorizes exactly one command and must be consumed by value"]
pub struct ArbiterChannelEvidence<C: ArbiterCommand> {
    command_id: u64,
    command_digest: [u8; 32],
    user: UserId,
    repo_instance_id: String,
    mount_generation: u64,
    auth_method: AuthMethod,
    _command: PhantomData<fn() -> C>,
}

impl<C: ArbiterCommand> ArbiterChannelEvidence<C> {
    pub fn command_id(&self) -> u64 {
        self.command_id
    }

    pub fn command_kind(&self) -> &'static str {
        C::KIND
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Sole constructor of [`ArbiterChannelEvidence`].
pub fn verify_arbiter_channel<C: ArbiterCommand>(
    req: ArbiterChannelRequest<'_>,
    payload: &C,
) -> Result<ArbiterChannelEvidence<C>, PolicyError> {
    if req.expected_session_token.is_empty()
        || !constant_time_eq(
            req.presented_session_token.as_bytes(),
            req.expected_session_token.as_bytes(),
        )
    {
        return Err(PolicyError::ChannelRejected("arbiter session is not authenticated"));
    }
    if req.live_repo_instance.is_empty() || req.presented_repo_instance != req.live_repo_instance {
        return Err(PolicyError::ChannelRejected("repo_instance_id mismatch"));
    }
    if req.presented_mount_generation != req.live_mount_generation {
        return Err(PolicyError::ChannelRejected("stale mount_generation"));
    }
    if req.command_id == 0 {
        return Err(PolicyError::ChannelRejected("command_id is missing"));
    }
    if req.user.0.trim().is_empty() {
        return Err(PolicyError::EmptyPrincipal);
    }
    Ok(ArbiterChannelEvidence {
        command_id: req.command_id,
        command_digest: payload.digest()?,
        user: req.user,
        repo_instance_id: req.live_repo_instance.to_string(),
        mount_generation: req.live_mount_generation,
        auth_method: AuthMethod::ChannelSession,
        _command: PhantomData,
    })
}

/// A human decision for the command `C`. Constructed only from channel evidence.
#[must_use = "a human decision authorizes exactly one command and must be consumed by value"]
pub struct AuthenticatedHumanDecision<C: ArbiterCommand> {
    evidence: ArbiterChannelEvidence<C>,
}

impl<C: ArbiterCommand> AuthenticatedHumanDecision<C> {
    pub fn from_evidence(evidence: ArbiterChannelEvidence<C>) -> Self {
        Self { evidence }
    }

    pub fn command_id(&self) -> u64 {
        self.evidence.command_id
    }

    pub fn user(&self) -> &UserId {
        &self.evidence.user
    }

    pub fn auth_method(&self) -> AuthMethod {
        self.evidence.auth_method
    }

    /// Rejects evidence from another repository instance, another mount, or another payload.
    pub fn verify_binding(
        &self,
        repo_instance_id: &str,
        mount_generation: u64,
        payload: &C,
    ) -> Result<(), PolicyError> {
        if self.evidence.repo_instance_id != repo_instance_id
            || self.evidence.mount_generation != mount_generation
        {
            return Err(PolicyError::ChannelRejected("evidence belongs to another mount"));
        }
        self.verify_payload(payload)
    }

    pub(crate) fn verify_payload(&self, payload: &C) -> Result<(), PolicyError> {
        if self.evidence.command_digest != payload.digest()? {
            return Err(PolicyError::EvidencePayloadMismatch);
        }
        Ok(())
    }

    /// Entries that require presence accept only the upgraded type.
    pub fn with_presence(
        self,
        presence: PresenceEvidence,
    ) -> Result<PresentHumanDecision<C>, PolicyError> {
        let b = &presence.binding;
        if b.command_digest != self.evidence.command_digest {
            return Err(PolicyError::EvidencePayloadMismatch);
        }
        if b.user != self.evidence.user
            || b.repo_instance_id != self.evidence.repo_instance_id
            || b.mount_generation != self.evidence.mount_generation
        {
            return Err(PresenceRejection::BindingMismatch.into());
        }
        let mut evidence = self.evidence;
        evidence.auth_method = AuthMethod::Presence;
        Ok(PresentHumanDecision {
            decision: Self { evidence },
        })
    }
}

impl AuthenticatedHumanDecision<TakeOverWorkspace> {
    /// Consumes a takeover decision into the only value `human_takeover` accepts.
    pub fn into_lease_holder(self) -> HumanLeaseHolder {
        HumanLeaseHolder::from_consumed_arbiter_decision(
            self.evidence.user,
            self.evidence.command_id,
            self.evidence.auth_method,
        )
    }
}

/// `auth_method == Presence`, guaranteed by construction.
pub struct PresentHumanDecision<C: ArbiterCommand> {
    decision: AuthenticatedHumanDecision<C>,
}

impl<C: ArbiterCommand> PresentHumanDecision<C> {
    pub fn into_decision(self) -> AuthenticatedHumanDecision<C> {
        self.decision
    }
}

/// Object a policy decision acts on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PolicyTarget {
    Attempt(AttemptId),
    WorkItem(WorkItemId),
    TargetRef(TargetRef),
    Effect(EffectId),
}

/// Proof that the current policy allows one specific decision on one specific object.
/// Private fields, no `Clone`, no `Deserialize`. Issued only by the evaluators of this crate.
pub struct PolicyDecisionProof {
    kind: PolicyDecisionKind,
    subject: AttemptId,
    repo_instance_id: String,
    target: PolicyTarget,
    input_digest: [u8; 32],
    policy_deps: PolicyDeps,
}

impl PolicyDecisionProof {
    pub(crate) fn issue(
        kind: PolicyDecisionKind,
        subject: AttemptId,
        repo_instance_id: String,
        target: PolicyTarget,
        input_digest: [u8; 32],
        policy_deps: PolicyDeps,
    ) -> Self {
        Self {
            kind,
            subject,
            repo_instance_id,
            target,
            input_digest,
            policy_deps,
        }
    }

    pub fn kind(&self) -> PolicyDecisionKind {
        self.kind
    }

    /// Persistent reference. It proves nothing by itself and is checked against the policy again.
    pub fn to_ref(&self) -> PolicyProofRef {
        PolicyProofRef {
            kind: self.kind,
            input_digest: self.input_digest,
            policy_deps: self.policy_deps,
        }
    }

    /// Every field must match the use site; a proof never transfers to another purpose or object.
    pub fn verify(
        &self,
        kind: PolicyDecisionKind,
        subject: AttemptId,
        repo_instance_id: &str,
        target: &PolicyTarget,
        input_digest: &[u8; 32],
        current_deps_digest: Option<[u8; 32]>,
    ) -> Result<(), PolicyError> {
        if self.kind != kind
            || self.subject != subject
            || self.repo_instance_id != repo_instance_id
            || &self.target != target
            || &self.input_digest != input_digest
        {
            return Err(PolicyError::PolicyProofMismatch);
        }
        // A digest that cannot be computed counts as unequal.
        if current_deps_digest != Some(self.policy_deps.deps_digest) {
            return Err(PolicyError::PolicyProofMismatch);
        }
        Ok(())
    }
}

/// Why the kernel acted on its own. These paths never claim a human principal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelCleanupReason {
    /// A launch failed after some attempts had been admitted.
    LaunchRollback,
    /// A child worker could not start, failed, or was not confirmed stopped.
    ChildWorkerFailed,
    /// Another candidate was adopted by the human command `command_id`.
    SiblingSuperseded { command_id: u64 },
    /// A chat plan was dispatched without per-plan human confirmation (chat or schedule).
    ChatAutoDispatch,
}

/// Closed set of authorities. Each kernel entry states which variants it accepts.
pub enum DecisionAuthority<C: ArbiterCommand> {
    Human(AuthenticatedHumanDecision<C>),
    Policy(PolicyDecisionProof),
    Kernel(KernelCleanupReason),
}

arbiter_commands! {
    AnswerQuestion { attempt_id: AttemptId, ask_id: AskId, choice: AnswerChoice }
    CreateAutonomyGrant { bot_id: BotId, text: String }
    RevokeAutonomyGrant { grant_id: AutonomyGrantId }
    ConfirmAutonomyProposal { proposal_id: AutonomyGrantId, text_digest: [u8; 32] }
    RejectAutonomyProposal { proposal_id: AutonomyGrantId }
    ResolveMergeIntent {
        merge_operation_id: MergeOperationId,
        mark_committed: bool,
        resolution: String,
    }
    VerifyMerge { attempt_id: AttemptId, expected_revision: u64 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presence::PresenceBinding;

    fn request<'a>() -> ArbiterChannelRequest<'a> {
        ArbiterChannelRequest {
            presented_session_token: "secret",
            expected_session_token: "secret",
            presented_repo_instance: "repo-a",
            presented_mount_generation: 3,
            live_repo_instance: "repo-a",
            live_mount_generation: 3,
            user: UserId("alice".into()),
            command_id: 7,
        }
    }

    fn abort(id: u64) -> AbortAttempt {
        AbortAttempt { attempt_id: AttemptId(id) }
    }

    #[test]
    fn channel_verification_fails_closed_on_every_layer() {
        type Mutate = fn(&mut ArbiterChannelRequest<'static>);
        let cases: [Mutate; 8] = [
            |r| r.presented_session_token = "wrong",
            |r| {
                r.presented_session_token = "";
                r.expected_session_token = "";
            },
            |r| r.presented_repo_instance = "repo-b",
            |r| {
                r.presented_repo_instance = "";
                r.live_repo_instance = "";
            },
            |r| r.presented_mount_generation = 2,
            |r| r.live_mount_generation = 4,
            |r| r.command_id = 0,
            |r| r.user = UserId("  ".into()),
        ];
        for mutate in cases {
            let mut req = request();
            mutate(&mut req);
            assert!(verify_arbiter_channel(req, &abort(1)).is_err());
        }
        assert!(verify_arbiter_channel(request(), &abort(1)).is_ok());
    }

    #[test]
    fn decision_is_bound_to_payload_and_mount() {
        let ev = verify_arbiter_channel(request(), &abort(1)).unwrap();
        assert_eq!((ev.command_id(), ev.command_kind()), (7, "AbortAttempt"));
        let dec = AuthenticatedHumanDecision::from_evidence(ev);
        assert_eq!(dec.verify_binding("repo-a", 3, &abort(1)), Ok(()));
        assert_eq!(
            dec.verify_binding("repo-a", 3, &abort(2)),
            Err(PolicyError::EvidencePayloadMismatch)
        );
        assert!(dec.verify_binding("repo-b", 3, &abort(1)).is_err());
        assert!(dec.verify_binding("repo-a", 4, &abort(1)).is_err());
        assert_eq!(dec.auth_method(), AuthMethod::ChannelSession);
    }

    #[test]
    fn presence_must_match_the_same_command() {
        let decide = || {
            AuthenticatedHumanDecision::from_evidence(
                verify_arbiter_channel(request(), &abort(1)).unwrap(),
            )
        };
        let presence = |p: &AbortAttempt, repo: &str, mount_generation| PresenceEvidence {
            binding: PresenceBinding {
                nonce: 9,
                command_digest: p.digest().unwrap(),
                user: UserId("alice".into()),
                repo_instance_id: repo.into(),
                mount_generation,
                policy_revision: 1,
            },
        };
        for wrong in [
            presence(&abort(2), "repo-a", 3),
            presence(&abort(1), "repo-b", 3),
            presence(&abort(1), "repo-a", 2),
        ] {
            assert!(decide().with_presence(wrong).is_err());
        }
        let present = decide().with_presence(presence(&abort(1), "repo-a", 3)).ok().unwrap();
        assert_eq!(present.into_decision().auth_method(), AuthMethod::Presence);
    }

    #[test]
    fn policy_proof_does_not_transfer() {
        let deps = PolicyDeps { issued_at_rev: 1, deps_digest: [5; 32] };
        let target = PolicyTarget::Attempt(AttemptId(1));
        let proof = PolicyDecisionProof {
            kind: PolicyDecisionKind::ContinueTurn,
            subject: AttemptId(1),
            repo_instance_id: "repo-a".into(),
            target: target.clone(),
            input_digest: [1; 32],
            policy_deps: deps,
        };
        let check = |kind, subject, repo: &str, target: &PolicyTarget, input, now| {
            proof.verify(kind, AttemptId(subject), repo, target, &input, now)
        };
        let kind = proof.kind();
        assert_eq!(check(kind, 1, "repo-a", &target, [1; 32], Some([5; 32])), Ok(()));
        let other = PolicyTarget::Attempt(AttemptId(2));
        for res in [
            check(PolicyDecisionKind::CompleteNonCode, 1, "repo-a", &target, [1; 32], Some([5; 32])),
            check(kind, 2, "repo-a", &target, [1; 32], Some([5; 32])),
            check(kind, 1, "repo-b", &target, [1; 32], Some([5; 32])),
            check(kind, 1, "repo-a", &other, [1; 32], Some([5; 32])),
            check(kind, 1, "repo-a", &target, [2; 32], Some([5; 32])),
            check(kind, 1, "repo-a", &target, [1; 32], Some([6; 32])),
            check(kind, 1, "repo-a", &target, [1; 32], None),
        ] {
            assert_eq!(res, Err(PolicyError::PolicyProofMismatch));
        }
    }
}
