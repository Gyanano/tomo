use serde::{Deserialize, Serialize};

use crate::attention::AttentionKey;
use crate::autonomy::{AutonomyGrant, AutonomyGrantId};
use crate::budget::{BudgetTurnKind, RootBudget};
use crate::delegation::ConsultId;
use crate::ids::{
    ArtifactRef, AttemptEpoch, AttemptId, AuthMethod, DelegationGen, EffectId, GrantId,
    InterruptionId, PolicyDeps, Principal, RepoId, RepoInstanceId, RequestId, RuleId, SpanId, TargetRef, TokenId, TurnId, WorkItemId, WorkspaceId,
};
use crate::interruption::{DispatchOrigin, InterruptionFact, ResumeAuthority, ResumeRejection};
use crate::manifest::{ActionClass, ActionManifest, RiskLevel};
use crate::merge::{AutoMergeMode, DurableMergeIntent, MergeAuthorization, MergeOperationId, ReviewRecord};
use crate::policy::{BotId, DenyReason, GrantScope, PolicyProofRef, SectionKey};
use crate::rules::{ActionPredicate, ApprovalTier, RuleBots, RuleProposalRefusal, StandingRule, TierSet};
use crate::states::{
    AttemptState, CompletionKind, DeferredLaunchPhase, EffectPhase, TrustLevel, VerifyOutcome,
    WaitReason, WorkState, WorkspaceState,
};
use crate::turn::{AnswerChoice, AskId, AskOption, OptionId, TurnDowngrade, TurnOutcome};

/// Unified 7-variant closed ActorEvent (`docs/ade-spec.md` v2.0 §3 Domain 3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActorEvent {
    PlanProposed {
        summary: String,
        steps: Vec<String>,
    },
    ProgressUpdated {
        summary: String,
        percent: Option<u8>,
    },
    ArtifactEmitted {
        artifact_ref: ArtifactRef,
        kind: String,
        derived_from: Vec<ArtifactRef>,
        summary: String,
    },
    CapabilityRequested {
        request_id: RequestId,
        action_class: ActionClass,
        exe_path: String,
        argv: Vec<String>,
        cwd_rel: String,
        target_resource: String,
        expected_old: Option<String>,
        affected_paths: Vec<String>,
    },
    ClarificationNeeded {
        request_id: RequestId,
        question: String,
    },
    RateLimitedOrOffline {
        reason: String,
        retry_after_ms: Option<u64>,
        auth_expired: bool,
    },
    TurnTerminated {
        exit_code: Option<i32>,
        summary: String,
        candidate_branch: Option<String>,
    },
}

/// Epoch/turn/source_seq-tagged actor envelope neutralizing cross-turn frame confusion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorEventEnvelope {
    pub attempt_id: AttemptId,
    pub attempt_epoch: AttemptEpoch,
    pub turn_id: TurnId,
    pub driver_instance_id: u64,
    pub source_seq: u64,
    pub caused_by_command: Option<u64>,
    pub applied_command_seq: Option<u64>,
    pub payload: ActorEvent,
}

/// Unified inbox notification (`docs/ade-spec.md` v2.0 §3 Domain 8).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionRequired {
    /// Identity of this notice (v2.2 B40).
    pub key: AttentionKey,
    /// Stable display label for clients. Not an identity: occurrences of one notice share it.
    pub dedupe_key: String,
    pub reason: WaitReason,
    pub blocking: bool,
    pub work_item_id: Option<WorkItemId>,
    pub attempt_id: Option<AttemptId>,
    pub request_id: Option<RequestId>,
    pub summary: String,
    pub manifest_digest_hex: Option<String>,
    pub protected_paths: Vec<String>,
}

/// Versioned immutable domain event payload.
/// Raw unbounded CLI stdout and secret values are strictly forbidden here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum KernelDomainEvent {
    WorkItemCreated {
        title: String,
        spec_revision: u64,
        payload_hash: [u8; 32],
        trust: TrustLevel,
        dependencies: Vec<WorkItemId>,
        /// Initial root budget. `None` on history written before budgets existed (no budget left).
        #[serde(default)]
        root_budget: Option<RootBudget>,
        /// Dispatch plan whose total this budget was carved from (v2.2 B13).
        #[serde(default)]
        plan_id: Option<u64>,
        /// Who dispatched the item (B05). Never changes afterwards.
        #[serde(default)]
        dispatch_origin: Option<DispatchOrigin>,
    },
    WorkStateChanged {
        from: WorkState,
        to: WorkState,
        winner_attempt_id: Option<AttemptId>,
    },
    AttemptCreated {
        parent_attempt_id: Option<AttemptId>,
        spec_revision: u64,
        epoch: AttemptEpoch,
    },
    AttemptStateChanged {
        from: AttemptState,
        to: AttemptState,
        epoch: AttemptEpoch,
        reason: Option<WaitReason>,
    },
    /// Monotone runtime execution trust downgrade persisted in WAL (T4.4-d / R1-03).
    AttemptTrustDowngraded {
        from: TrustLevel,
        to: TrustLevel,
    },
    WorkspaceTransitioned {
        workspace_id: WorkspaceId,
        from: WorkspaceState,
        to: WorkspaceState,
        generation: u64,
        base_oid: Option<String>,
    },
    ApprovalRequested {
        request_id: RequestId,
        manifest: ActionManifest,
        protected_paths: Vec<String>,
        /// Text the Bot wrote about the request. Unverified, and never part of the decision.
        #[serde(default)]
        bot_note: Option<String>,
    },
    /// What the kernel offered when it raised the card. The decision recomputes all of it.
    AuthorizationCardRaised {
        request_id: RequestId,
        manifest_digest: [u8; 32],
        risk: RiskLevel,
        execution_trust: TrustLevel,
        offered_tiers: TierSet,
        scope_digest: [u8; 32],
    },
    /// A human approved a card. Command and authentication method are in the envelope.
    AuthorizationDecided {
        request_id: RequestId,
        manifest_digest: [u8; 32],
        tier: ApprovalTier,
        scope_digest: [u8; 32],
        /// `ExecutionTrust` of the attempt at the moment of the decision.
        execution_trust: TrustLevel,
        /// Bot the attempt ran as. The binding itself does not survive a restart.
        bot_id: BotId,
    },
    TokenIssued {
        token_id: TokenId,
        request_id: RequestId,
        epoch: AttemptEpoch,
        policy_revision: u64,
    },
    TokenConsumedAndEffectIntent {
        token_id: TokenId,
        request_id: RequestId,
        epoch: AttemptEpoch,
        policy_revision: u64,
        effect_id: EffectId,
        action_class: ActionClass,
        target_resource: String,
    },
    ScopedGrantIssued {
        grant_id: GrantId,
        action_class: ActionClass,
        target_pattern: String,
        max_uses: u32,
        expires_at_ms: u64,
        policy_revision: u64,
        // `None` on grants issued before v2.2 stage 3. Those never authorize anything again.
        #[serde(default)]
        scope: Option<GrantScope>,
        #[serde(default)]
        taint_ack: bool,
        #[serde(default)]
        policy_deps: Option<PolicyDeps>,
    },
    ScopedGrantRevoked {
        grant_id: GrantId,
    },
    /// Final refusal of an action (B27). Never followed by an approval card.
    AuthorizationDenied {
        request_id: RequestId,
        manifest_digest: [u8; 32],
        reason: DenyReason,
    },
    ScopedGrantUsedAndEffectIntent {
        grant_id: GrantId,
        effect_id: EffectId,
        action_class: ActionClass,
        target_resource: String,
        remaining_uses: u32,
    },
    EffectPhaseChanged {
        effect_id: EffectId,
        from: EffectPhase,
        to: EffectPhase,
        detail: String,
    },
    ArtifactPublished {
        artifact_ref: ArtifactRef,
        kind: String,
        trust: TrustLevel,
        derived_from: Vec<ArtifactRef>,
        quarantined: bool,
    },
    ArtifactTombstoned {
        artifact_ref: ArtifactRef,
        reason: String,
    },
    VerificationCompleted {
        verification_id: String,
        base_oid: String,
        candidate_oid: String,
        tree_oid: String,
        outcome: VerifyOutcome,
        policy_revision: u64,
        env_id: String,
        evidence_ref: String,
    },
    MergeCasCommitted {
        old_oid: String,
        new_oid: String,
        tree_oid: String,
        verification_id: String,
    },
    DiffUpdated {
        base_oid: String,
        candidate_oid: String,
        changed_paths: Vec<String>,
        protected_paths: Vec<String>,
        diff_summary: String,
    },
    AttentionRaised {
        attention: AttentionRequired,
    },
    AttentionResolved {
        key: AttentionKey,
        resolution: String,
    },
    HumanEditRecorded {
        workspace_id: WorkspaceId,
        prev_tree_oid: String,
        new_tree_oid: String,
        changed_paths: Vec<String>,
    },
    ForeignWriteDetected {
        workspace_id: WorkspaceId,
        expected_tree_oid: String,
        actual_tree_oid: String,
    },
    PolicyAmended {
        old_revision: u64,
        new_revision: u64,
        summary: String,
        #[serde(default)]
        changed_sections: Vec<SectionKey>,
        /// New host capability maximum, if this amendment changed it.
        #[serde(default)]
        host_cap_bits: Option<u64>,
        /// Whole new protected sets, if this amendment changed them.
        #[serde(default)]
        protected_paths: Option<Vec<String>>,
        #[serde(default)]
        protected_branches: Option<Vec<String>>,
        /// New value of the switch, if this amendment changed it.
        #[serde(default)]
        auto_continue: Option<bool>,
        /// New value of `auto_complete_noncode`, if this amendment changed it.
        #[serde(default)]
        auto_complete_noncode: Option<bool>,
        /// New value of `auto_merge`, if this amendment changed it.
        #[serde(default)]
        auto_merge: Option<AutoMergeMode>,
    },
    StandingRuleCreated {
        rule: StandingRule,
    },
    StandingRuleRevoked {
        rule_id: RuleId,
    },
    /// A Bot pointed at an action a human approved. No rule exists yet (B32).
    StandingRuleProposed {
        request_id: RequestId,
        manifest_digest: [u8; 32],
        predicate_digest: [u8; 32],
        repo_instance_id: RepoInstanceId,
        bot_id: BotId,
    },
    StandingRuleProposalRejected {
        request_id: RequestId,
        predicate_digest: Option<[u8; 32]>,
        repo_instance_id: RepoInstanceId,
        bot_id: BotId,
        /// `None` when a human rejected it.
        refusal: Option<RuleProposalRefusal>,
    },
    /// The policy itself allowed an action. Committed together with `EffectRecord(Intent)`.
    PolicyDecisionApplied {
        request_id: RequestId,
        effect_id: EffectId,
        action_class: ActionClass,
        target_resource: String,
        proof: PolicyProofRef,
    },
    ExternalSpecDrifted {
        old_revision: u64,
        new_revision: u64,
        new_payload_hash: [u8; 32],
    },
    HeartbeatTick {
        workspace_id: Option<WorkspaceId>,
    },
    // v2.1 (schema_version = 3) Wave E domain events
    WorkerSpawned {
        parent_attempt_id: AttemptId,
        child_attempt_id: AttemptId,
        delegation_gen: DelegationGen,
        call_id: String,
        yielded_turn_id: TurnId,
    },
    ChildReturned {
        parent_attempt_id: AttemptId,
        child_attempt_id: AttemptId,
        delegation_gen: DelegationGen,
        return_evidence_ref: ArtifactRef,
        trust: TrustLevel,
    },
    ParentResumedFromChildren {
        parent_attempt_id: AttemptId,
        delegation_gen: DelegationGen,
        child_count: u32,
        effective_trust: TrustLevel,
    },
    NonCodeDecisionAdopted {
        winner_attempt_id: AttemptId,
        base_tree_oid: String,
        candidate_tree_oid: String,
        completion_kind: CompletionKind,
        decision_summary: String,
    },
    DeferredLaunchRecorded {
        phase: DeferredLaunchPhase,
        candidate_count: u32,
        verify_recipe_digest: [u8; 32],
    },
    DeferredLaunchClaimed {
        phase: DeferredLaunchPhase,
        claimed_attempt_ids: Vec<AttemptId>,
    },
    // v2.2 stage 2: root budget (B11~B14)
    /// Written in the same transaction that admits the turn.
    BudgetReserved {
        reservation_id: u64,
        turn_id: TurnId,
        kind: BudgetTurnKind,
        /// `false` only for turns a human asked for directly.
        autonomous: bool,
        amount: RootBudget,
    },
    BudgetSettled {
        reservation_id: u64,
        /// Usage reported by the driver. `None` charges the whole token reservation.
        #[serde(default)]
        reported_tokens: Option<u64>,
        /// Final deduction from the settled balance.
        charged: RootBudget,
        /// Measured active wall clock of the turn.
        #[serde(default)]
        active_wall_ms: u64,
        /// Working tree at the end of the turn, if it could be determined.
        #[serde(default)]
        tree_oid: Option<String>,
        /// The turn published an artifact whose digest this attempt had not published before.
        #[serde(default)]
        new_deliverable: bool,
    },
    BudgetToppedUp {
        command_id: u64,
        amounts: RootBudget,
    },
    DispatchPlanAccepted {
        plan_id: u64,
        plan_digest: [u8; 32],
        /// Arbiter command that confirmed the plan; `None` when it was dispatched automatically.
        #[serde(default)]
        origin_command_id: Option<u64>,
        plan_budget: RootBudget,
    },
    // v2.2 stage 4: interruption and resume (B39)
    /// Committed together with the state change, the workspace release and the inbox notice.
    AttemptInterrupted {
        fact: InterruptionFact,
    },
    AttemptResumed {
        interruption_id: InterruptionId,
        authority: ResumeAuthority,
    },
    InterruptedAbandoned {
        interruption_id: InterruptionId,
        authority: ResumeAuthority,
    },
    ResumeRejected {
        interruption_id: InterruptionId,
        reason: ResumeRejection,
    },
    // v2.2 stages 6-9: turn outcomes, soft preferences, teammate consults, review & durable merge
    TurnOutcomeResolved {
        turn_id: TurnId,
        outcome: TurnOutcome,
        #[serde(default)]
        downgrade: Option<TurnDowngrade>,
    },
    AskRaised {
        ask_id: AskId,
        question: String,
        #[serde(default)]
        options: Vec<AskOption>,
        #[serde(default)]
        recommended: Option<OptionId>,
    },
    HumanAnswered {
        ask_id: AskId,
        choice: AnswerChoice,
        answer_trust: TrustLevel,
    },
    AutonomyGrantProposed {
        proposal_id: AutonomyGrantId,
        bot_id: BotId,
        text: String,
        text_digest: [u8; 32],
    },
    AutonomyGrantProposalRejected {
        proposal_id: AutonomyGrantId,
        bot_id: BotId,
        /// `None` when a human rejected the proposal; `Some` when the kernel refused it.
        #[serde(default)]
        reason: Option<String>,
    },
    AutonomyGrantCreated {
        grant: AutonomyGrant,
    },
    AutonomyGrantRevoked {
        grant_id: AutonomyGrantId,
    },
    TeammateConsultStarted {
        consult_id: ConsultId,
        asker_attempt_id: AttemptId,
        answerer_bot_id: BotId,
        effective_cap_bits: u64,
    },
    TeammateConsultFinished {
        consult_id: ConsultId,
        asker_attempt_id: AttemptId,
        answerer_bot_id: BotId,
        succeeded: bool,
    },
    ReviewRecorded {
        review: ReviewRecord,
    },
    MergeIntentRecorded {
        intent: DurableMergeIntent,
    },
    MergeIntentCancelled {
        merge_operation_id: MergeOperationId,
        reason: String,
    },
    MergeReceiptRecorded {
        merge_operation_id: MergeOperationId,
        old_oid: String,
        new_oid: String,
        tree_oid: String,
        authorization_source: MergeAuthorization,
    },
    MergeIntentResolved {
        merge_operation_id: MergeOperationId,
        resolution: String,
    },
}

/// Versioned WAL & event-stream envelope (`docs/ade-spec.md` v2.0 §5.2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub schema_version: u16,
    pub event_id: u64,
    pub seq_id: u64,
    pub command_id: Option<u64>,
    pub causation_id: Option<u64>,
    pub transaction_id: u64,
    pub span_id: SpanId,
    pub parent_span_id: Option<SpanId>,
    pub correlation_id: Option<u64>,
    pub principal: Principal,
    /// Required on v4 `Human` events, absent on every other event (v2.2 B43).
    #[serde(default)]
    pub auth_method: Option<AuthMethod>,
    /// Mount generation that wrote the event. Required on v4 events, `None` on v2/v3 history.
    #[serde(default)]
    pub origin_mount_generation: Option<u64>,
    pub repo_id: RepoId,
    pub target_ref: Option<TargetRef>,
    pub work_item_id: Option<WorkItemId>,
    pub attempt_id: Option<AttemptId>,
    pub state_revision_from: u64,
    pub state_revision_to: u64,
    pub timestamp_ms: u64,
    pub payload: KernelDomainEvent,
}

impl EventEnvelope {
    pub const CURRENT_SCHEMA_VERSION: u16 = 4;
}

/// Authenticated Arbiter commands flowing exclusively over the Arbiter channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum KernelCommand {
    /// Approves the card with exactly the content the human saw.
    Approve {
        attempt_id: AttemptId,
        request_id: RequestId,
        manifest_digest: String,
        scope_digest: String,
        tier: ApprovalTier,
        /// Narrows the uses of a `Session` approval.
        #[serde(default)]
        max_uses: Option<u32>,
    },
    IssueScopedGrant {
        work_item_id: WorkItemId,
        root_attempt_id: AttemptId,
        action_class: ActionClass,
        target_pattern: String,
        max_uses: u32,
        expires_at_ms: u64,
        /// The human saw that the Bot has read external content.
        taint_ack: bool,
    },
    RevokeScopedGrant {
        grant_id: GrantId,
    },
    AmendPolicy {
        expected_revision: u64,
        cap_after_bits: u64,
        summary: String,
        /// Whole new set.
        #[serde(default)]
        protected_paths: Option<Vec<String>>,
        #[serde(default)]
        protected_branches: Option<Vec<String>>,
        #[serde(default)]
        auto_continue: Option<bool>,
        #[serde(default)]
        auto_complete_noncode: Option<bool>,
        #[serde(default)]
        auto_merge: Option<AutoMergeMode>,
    },
    /// Creates a rule from the rules page.
    CreateStandingRule {
        expected_revision: u64,
        predicate: Box<ActionPredicate>,
        bots: RuleBots,
        /// Rule that ends in the same transaction. Editing a rule replaces it.
        #[serde(default)]
        replaces: Option<RuleId>,
    },
    RevokeStandingRule {
        rule_id: RuleId,
    },
    ConfirmRuleProposal {
        request_id: RequestId,
        predicate_digest: String,
    },
    RejectRuleProposal {
        request_id: RequestId,
    },
    CommentAndReject {
        attempt_id: AttemptId,
        request_id: RequestId,
        comment: String,
        fail_attempt: bool,
    },
    Steer {
        attempt_id: AttemptId,
        instruction: String,
    },
    Abort {
        attempt_id: AttemptId,
        reason: String,
    },
    ResumeInterrupted {
        attempt_id: AttemptId,
        interruption_id: InterruptionId,
        attempt_epoch: AttemptEpoch,
        /// Added to the resumed turn as the human's words.
        #[serde(default)]
        instruction: Option<String>,
    },
    AbandonInterrupted {
        attempt_id: AttemptId,
        interruption_id: InterruptionId,
        attempt_epoch: AttemptEpoch,
    },
    ResolveUnknownEffect {
        effect_id: EffectId,
        mark_committed: bool,
        receipt_id: String,
    },
    TakeOverWorkspace {
        workspace_id: WorkspaceId,
    },
    TopUpBudget {
        work_item_id: WorkItemId,
        amounts: RootBudget,
    },
    ReturnWorkspace {
        workspace_id: WorkspaceId,
        /// Ignored. Kept only for wire compatibility; the principal comes from the channel.
        human_id: String,
    },
    AnswerQuestion {
        attempt_id: AttemptId,
        ask_id: AskId,
        choice: AnswerChoice,
    },
    CreateAutonomyGrant {
        bot_id: BotId,
        text: String,
    },
    RevokeAutonomyGrant {
        grant_id: AutonomyGrantId,
    },
    ConfirmAutonomyProposal {
        proposal_id: AutonomyGrantId,
        text_digest: String,
    },
    RejectAutonomyProposal {
        proposal_id: AutonomyGrantId,
    },
    ResolveMergeIntent {
        merge_operation_id: MergeOperationId,
        mark_committed: bool,
        resolution: String,
    },
}

/// Cursor-bounded read-plane delta batch (`docs/ade-spec.md` v2.0 §5.2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeltaBatch<D> {
    pub projector_version: u32,
    pub from_cursor_exclusive: u64,
    pub to_cursor_inclusive: u64,
    pub delta: Option<D>,
}
