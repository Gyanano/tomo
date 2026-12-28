use serde::{Deserialize, Serialize};

use crate::ids::{
    ArtifactRef, AttemptEpoch, AttemptId, DelegationGen, EffectId, GrantId, Principal, RepoId,
    RequestId, SpanId, TargetRef, TokenId, TurnId, WorkItemId, WorkspaceId,
};
use crate::manifest::{ActionClass, ActionManifest};
use crate::states::{
    AttemptState, CompletionKind, DeferredLaunchPhase, EffectPhase, TrustLevel, VerifyOutcome,
    WaitReason, WorkState, WorkspaceState,
};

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
        dedupe_key: String,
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
    pub const CURRENT_SCHEMA_VERSION: u16 = 3;
}

/// Authenticated Arbiter commands flowing exclusively over the Arbiter channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum KernelCommand {
    ApproveOneShot {
        attempt_id: AttemptId,
        request_id: RequestId,
        expires_at_ms: u64,
    },
    IssueScopedGrant {
        action_class: ActionClass,
        target_pattern: String,
        max_uses: u32,
        expires_at_ms: u64,
    },
    AmendPolicy {
        expected_revision: u64,
        cap_after_bits: u64,
        scope_covered: bool,
        os_presence_verified: bool,
        summary: String,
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
    ResolveUnknownEffect {
        effect_id: EffectId,
        mark_committed: bool,
        receipt_id: String,
    },
    TakeOverWorkspace {
        workspace_id: WorkspaceId,
        human_id: String,
    },
    ReturnWorkspace {
        workspace_id: WorkspaceId,
        human_id: String,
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
