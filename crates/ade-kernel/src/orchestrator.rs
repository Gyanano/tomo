mod autonomy_ops;
mod budget_ops;
mod delegation_ops;
pub(crate) mod interruption_ops;
#[cfg(test)]
mod interruption_ops_tests;
mod merge_ops;
mod policy_ops;
#[cfg(test)]
mod policy_ops_tests;
mod rule_ops;
#[cfg(test)]
mod rule_ops_tests;
mod turn_ops;

pub use autonomy_ops::AutonomyProposal;
pub use delegation_ops::ConsultRecord;
pub use interruption_ops::{
    InterruptOutcome, InterruptionCause, InterruptionTarget, ResumeNote, ResumeRequester,
    ResumedTurn,
};
/// Prepared post-merge closure events to persist in the same atomic WAL transaction as the
/// winning merge commit (`F-06`).
pub(super) struct PostMergeClosure {
    pub(super) envelopes: Vec<EventEnvelope>,
    pub(super) clear_attention_attempt_ids: Vec<u64>,
    pub(super) siblings: Vec<(AttemptId, AttemptState)>,
    pub(super) unblocked_work_items: Vec<WorkItemId>,
}

pub use merge_ops::POST_CAS_WAL_FAILURE_PREFIX;
pub use rule_ops::{ApprovalCard, RuleProposal, SessionTerms};
pub use turn_ops::PendingQuestion;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ade_harness::SandboxProvider;
use ade_policy::{
    arbiter::{
        self, ArbiterCommand, AuthMethod, AuthenticatedHumanDecision, DecisionAuthority,
        KernelCleanupReason,
    },
    evaluate_action, AuthorizationDecision, CapSet, CapabilityTree,
    PolicyChange, PolicyEnvelope, PolicyError, PolicyEvalContext, PresenceChallenge, ScopedGrant,
};
use ade_proto::{
    ActionClass, ActionManifest, ApprovalTier, ArtifactRef, AttemptEpoch, AttemptId, AttemptState,
    AttentionKey, AttentionKind, AttentionRequired, AttentionScope, AttentionStatus,
    AuthorizationSource, BotId, BudgetTurnKind, ChildReturnSummary, ChildrenDigest, CompletionKind, DeferredLaunchPhase,
    DelegationGen, DispatchOrigin, DurableMergeIntent, EffectId, EffectPhase, EventEnvelope, GitOpClass, GrantId,
    InterruptionFact, InterruptionReason, IsolationCapabilities, KernelDomainEvent, LeaseHolder, MergeAuthorization, PolicyDeps, Principal, RepoId, RepoInstanceId, RequestId, RootBudget, SandboxTier, SessionRef, SpanId,
    SpawnWorkerOutcome, SpawnWorkerRequest, TargetRef, TokenId, TrustLevel, TurnId, VerifyOutcome,
    WaitReason, WorkItemId, WorkState, WorkspaceId, WorkspaceState,
};
use ade_workspace::{
    compute_working_tree_oid, detect_default_target_ref, detect_protected_default_branch,
    git_safe::verify_no_untrusted_local_git_config, git_stdout, is_ignored_path, resolve_branch_ref,
    run_safe_git, working_blob_oid,
    CloneStrategy,
    ExclusiveWorktreeLease, FetchedCandidate, PrivateIntegrationRepo, WorkspaceError,
    WorkspaceLayout, WorkspaceManager,
};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;

use crate::budget::{
    AdmittedTurn, BudgetBook, NoProgress, TurnCaps, TurnUsage, ATTEMPT_MAX_TURNS, ATTEMPT_WALL_MS, MAX_CONSECUTIVE_FAILURES,
    ROOT_BUDGET_DEFAULT,
};
use crate::credentials::{AttemptMachine, CandidateBinding, QueuedState};
use crate::error::KernelError;
use crate::history::{decode_history, legacy_effect_intents};
use crate::merge_queue::MergeQueue;
use crate::verify::{
    execute_sandboxed_verification_without_permit, inspect_anti_tampering, HeavyPermitLedger,
    VerificationExecutionResult, VerificationRecipe,
};
use crate::wal::{patch_contains_secret_indicator, EffectRecord, WalStore};

/// 3-tier long-session suspension & resume strategy (`docs/ade-spec.md` v2.0 §3 Domain 3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResumeStrategy {
    NativeSessionResume(SessionRef),
    ColdStartWithSpecAndDiff { summary: String },
    EscalateToHuman,
}

/// Exact bound protected-path approval artifact (neutralizes F-02 path-allowlist drift).
/// Valid ONLY for the exact `(tree_oid, base_oid, lease_generation)` approved, while the policy
/// sections it depends on are unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovedProtectedProof {
    pub tree_oid: String,
    pub base_oid: Option<String>,
    pub policy_deps: PolicyDeps,
    pub lease_generation: u64,
    pub paths: BTreeSet<String>,
}

/// Frozen verification snapshot executed outside the global `Kernel` mutex (F-18, F-21).
/// All fields are private so external callers cannot forge mismatched OIDs or bypass `HeavyPermitLedger`.
pub struct PreparedVerification {
    attempt_id: AttemptId,
    work_item_id: WorkItemId,
    target_ref: TargetRef,
    epoch: AttemptEpoch,
    base_oid: String,
    head_oid: String,
    tree_oid: String,
    #[allow(dead_code)]
    changed_paths: Vec<String>,
    protected_hits: Vec<String>,
    pre_tamper_reasons: Vec<String>,
    permit_id: u64,
    verification_id: String,
    policy_deps: PolicyDeps,
    private_integration_path: PathBuf,
    repo_id: RepoId,
    recipe: VerificationRecipe,
    rev_ver: u64,
}

impl PreparedVerification {
    pub fn attempt_id(&self) -> AttemptId {
        self.attempt_id
    }
    pub fn work_item_id(&self) -> WorkItemId {
        self.work_item_id
    }
    pub fn base_oid(&self) -> &str {
        &self.base_oid
    }
    pub fn head_oid(&self) -> &str {
        &self.head_oid
    }
    pub fn tree_oid(&self) -> &str {
        &self.tree_oid
    }
    pub fn verification_id(&self) -> &str {
        &self.verification_id
    }
    pub fn verifying_revision(&self) -> u64 {
        self.rev_ver
    }

    fn binding(&self) -> CandidateBinding {
        CandidateBinding {
            attempt_id: self.attempt_id,
            work_item_id: self.work_item_id,
            repo_id: self.repo_id,
            target_ref: self.target_ref.clone(),
            base_oid: self.base_oid.clone(),
            head_oid: self.head_oid.clone(),
            tree_oid: self.tree_oid.clone(),
            recipe_hash: self.recipe.recipe_hash,
            policy_deps: self.policy_deps,
        }
    }
}

pub enum PrepareVerifyResult {
    Ready(Box<PreparedVerification>),
    Blocked(VerifyOutcome),
}

pub enum FinalizeVerifyStep {
    Completed(VerifyOutcome),
    NeedsReverify(Box<PreparedVerification>),
}

/// Snapshot returned by `Kernel::capture_candidate` after persisting `DiffUpdated`.
pub(super) struct CapturedCandidate {
    pub(super) work_item_id: WorkItemId,
    pub(super) target_ref: TargetRef,
    pub(super) workspace_id: WorkspaceId,
    pub(super) base_oid: String,
    pub(super) rev_from: u64,
    pub(super) epoch: AttemptEpoch,
    pub(super) state: AttemptState,
    pub(super) branch: String,
    pub(super) fetched: FetchedCandidate,
    pub(super) protected_hits: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct WorkItemRecord {
    pub id: WorkItemId,
    pub repo_id: RepoId,
    pub target_ref: TargetRef,
    pub title: String,
    pub state: WorkState,
    pub spec_revision: u64,
    pub payload_hash: [u8; 32],
    pub trust: TrustLevel,
    pub dependencies: Vec<WorkItemId>,
    pub winner_attempt_id: Option<AttemptId>,
    pub completion_kind: Option<CompletionKind>,
    pub deferred_phase: Option<DeferredLaunchPhase>,
    pub verify_recipe: Option<VerificationRecipe>,
    /// Who dispatched this item (B05). `None` means that no Bot owns it.
    pub dispatch_origin: Option<DispatchOrigin>,
}

#[derive(Clone, Debug)]
pub struct AttemptRecord {
    pub id: AttemptId,
    pub work_item_id: WorkItemId,
    pub parent_attempt_id: Option<AttemptId>,
    pub epoch: AttemptEpoch,
    pub state: AttemptState,
    pub state_revision: u64,
    pub spec_revision: u64,
    pub workspace_id: Option<WorkspaceId>,
    pub initial_base_oid: Option<String>,
    pub base_oid: Option<String>,
    pub candidate_oid: Option<String>,
    pub candidate_tree_oid: Option<String>,
    pub last_diff_summary: Option<String>,
    pub pending_manifest: Option<ActionManifest>,
    pub pending_approval_tree_oid: Option<String>,
    pub max_turns: u32,
    pub turns_used: u32,
    pub max_cooldown_retries: u32,
    pub cooldown_retries_used: u32,
    pub reverify_budget: u32,
    pub command_seq: u64,
    pub queued_steers: Vec<(u64, String)>,
    pub depth: u32,
    pub max_depth: u32,
    pub active_wall_ms: u64,
    pub active_wall_timeout_ms: u64,
    pub cooldown_deadline_ms: u64,
    pub session_ref: Option<SessionRef>,
    pub approved_protected_proof: Option<ApprovedProtectedProof>,
    // v2.1 (Wave E)
    pub delegation_gen: DelegationGen,
    pub child_delegation_gen: Option<DelegationGen>,
    pub execution_trust: TrustLevel,
    pub return_evidence_ref: Option<ArtifactRef>,
    pub active_turn_id: Option<TurnId>,
    pub active_driver_instance_id: Option<u64>,
    pub last_yielded_turn_id: Option<TurnId>,
    // v2.2 (B14)
    pub max_consecutive_failures: u32,
    pub no_progress: NoProgress,
    published_digests: BTreeSet<[u8; 32]>,
    published_since_settle: bool,
    // v2.2 (B39)
    /// Fact of the open interruption.
    pub interruption: Option<InterruptionFact>,
    /// Resumes since the last turn that changed the tree or published something new.
    pub resume_count: u32,
    /// Working tree at the end of the latest settled turn.
    last_turn_tree: Option<String>,
    /// The current turn was asked for by an authenticated human message.
    turn_from_human: bool,
    awaits_resumed_children: bool,
}

/// Everything needed to create one root work item.
#[derive(Clone, Debug)]
pub struct NewWorkItem {
    pub title: String,
    pub target_ref: TargetRef,
    /// Folded with the trust of all dependencies before it is stored.
    pub declared_trust: TrustLevel,
    pub dependencies: Vec<WorkItemId>,
    pub budget: RootBudget,
    /// Accepted dispatch plan the budget is taken from.
    pub plan_id: Option<u64>,
    /// Dispatcher of the plan named by `plan_id`.
    pub dispatch_origin: Option<DispatchOrigin>,
    /// `(candidate_count, verify_recipe_digest)` to launch once the dependencies succeed.
    pub deferred_launch: Option<(u32, [u8; 32])>,
}

/// Core ADE v2.1 microkernel orchestrating WorkItems, Attempts, Policy, Workspaces,
/// Verification, MergeQueue, Two-Phase Effects, SQLite WAL, and non-blocking event broadcast.
pub struct Kernel {
    pub repo_id: RepoId,
    pub repo_instance_id: RepoInstanceId,
    pub mount_generation: u64,
    pub authoritative_repo: PathBuf,
    state_dir: PathBuf,
    workspaces_dir: PathBuf,
    default_target_ref: TargetRef,
    pub private_integration: PrivateIntegrationRepo,
    pub workspaces: WorkspaceManager,
    pub wal: WalStore,
    pub cap_tree: CapabilityTree,
    pub grants: Vec<ScopedGrant>,
    pub merge_queue: MergeQueue,
    pub permits: HeavyPermitLedger,
    policy: PolicyEnvelope,
    /// Bots each attempt was launched for. Attempts without an entry run without a configured Bot.
    attempt_bots: BTreeMap<AttemptId, BTreeSet<BotId>>,
    /// Bot each of those attempts runs as.
    own_bots: BTreeMap<AttemptId, BotId>,
    /// Open presence challenges. Memory only, so a restart ends them all.
    presence_challenges: Vec<PresenceChallenge>,
    proposals: rule_ops::ProposalBook,
    turns: turn_ops::TurnBook,
    autonomy: autonomy_ops::AutonomyBook,
    delegation: delegation_ops::DelegationBook,
    merge_ops: merge_ops::MergeBook,
    /// Isolation enforced for the current process of each attempt. Not persisted: after a restart
    /// nothing is known to be enforced.
    isolation: BTreeMap<AttemptId, IsolationCapabilities>,
    /// Per-turn ceilings reserved at admission (B11).
    pub turn_caps: TurnCaps,
    /// Total of one dispatch plan, and base of a directly created work item (B13).
    pub root_budget_default: RootBudget,
    budget: BudgetBook,
    pub work_items: BTreeMap<WorkItemId, WorkItemRecord>,
    pub attempts: BTreeMap<AttemptId, AttemptRecord>,
    active_leases: BTreeMap<AttemptId, ExclusiveWorktreeLease>,
    used_call_ids: BTreeSet<String>,
    /// Fold of every attention key ever raised; shares its transition rules with the projector.
    attention_index: BTreeMap<AttentionKey, AttentionStatus>,
    /// Arbiter commands that already authorized a transaction (T4.7 b), rebuilt from the WAL.
    consumed_commands: BTreeSet<u64>,
    /// `Intent` effects authorized before schema v4; never dispatched.
    legacy_intents: BTreeSet<EffectId>,
    next_command_id: u64,
    next_seq: u64,
    next_work_id: u64,
    next_attempt_id: u64,
    next_req_id: u64,
    next_token_id: u64,
    next_grant_id: u64,
    next_effect_id: u64,
    next_verify_id: u64,
    next_interruption_id: u64,
    events_tx: broadcast::Sender<EventEnvelope>,
    event_log: Vec<EventEnvelope>,
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn sanitize_diff_for_event(diff_text: &str) -> String {
    if patch_contains_secret_indicator(diff_text) {
        "[QUARANTINED: secret indicator detected in diff — inspect locally]".to_string()
    } else {
        diff_text.chars().take(4000).collect()
    }
}

/// Upper bound for free-form text copied into an `AttentionRequired.summary` WAL event.
const MAX_ATTENTION_NOTE_CHARS: usize = 4_000;

/// Bounds `text` to [`MAX_ATTENTION_NOTE_CHARS`], keeping newlines.
fn bound_attention_note(text: &str) -> String {
    let trimmed = text.trim();
    match trimmed.char_indices().nth(MAX_ATTENTION_NOTE_CHARS) {
        Some((cut, _)) => format!("{}…", &trimmed[..cut]),
        None => trimmed.to_string(),
    }
}

/// Attribution of one event. `Human` stamps come only from `Kernel::admit_human`; one built from a
/// bare `Principal::Human` lacks command evidence, and the WAL refuses to append it.
#[derive(Clone, Debug)]
struct ActorStamp {
    principal: Principal,
    command_id: Option<u64>,
    auth_method: Option<AuthMethod>,
}

impl From<Principal> for ActorStamp {
    fn from(principal: Principal) -> Self {
        Self {
            principal,
            command_id: None,
            auth_method: None,
        }
    }
}

impl Kernel {
    pub fn new(
        repo_id: RepoId,
        authoritative_repo: PathBuf,
        state_dir: &Path,
        strategy: CloneStrategy,
        max_heavy_permits: usize,
    ) -> Result<Self, KernelError> {
        let priv_dir = state_dir.join("private-integration");
        let ws_dir = state_dir.join("workspaces");
        let wal_path = state_dir.join("ade-kernel.db");
        let default_target_ref = detect_default_target_ref(&authoritative_repo)
            .unwrap_or_else(|_| TargetRef("refs/heads/main".to_string()));
        Self::init_internal(
            repo_id,
            authoritative_repo,
            state_dir.to_path_buf(),
            ws_dir,
            priv_dir,
            wal_path,
            default_target_ref,
            strategy,
            max_heavy_permits,
        )
    }

    /// Initializes the kernel using an externalized `WorkspaceLayout` (e.g. `~/.tomo/...`),
    /// preserving existing private backups and replaying WAL state across restarts (F-05, F-06).
    pub fn new_with_layout(
        repo_id: RepoId,
        layout: &WorkspaceLayout,
        strategy: CloneStrategy,
        max_heavy_permits: usize,
    ) -> Result<Self, KernelError> {
        let canon_repo = ade_proto::os::canonicalize(&layout.canonical_repo)?;
        if paths_overlap(&layout.state_dir, &canon_repo)
            || paths_overlap(&layout.workspaces_dir, &canon_repo)
            || paths_overlap(&layout.state_dir, &layout.workspaces_dir)
        {
            return Err(KernelError::InvalidState(
                "externalized state_dir/workspaces_dir must not overlap target repo or each other"
                    .to_string(),
            ));
        }
        std::fs::create_dir_all(&layout.state_dir)?;
        std::fs::create_dir_all(&layout.workspaces_dir)?;
        let default_target_ref = detect_default_target_ref(&canon_repo)?;
        Self::init_internal(
            repo_id,
            canon_repo,
            layout.state_dir.clone(),
            layout.workspaces_dir.clone(),
            layout.private_integration_dir.clone(),
            layout.wal_path.clone(),
            default_target_ref,
            strategy,
            max_heavy_permits,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn init_internal(
        repo_id: RepoId,
        authoritative_repo: PathBuf,
        state_dir: PathBuf,
        workspaces_dir: PathBuf,
        priv_dir: PathBuf,
        wal_path: PathBuf,
        default_target_ref: TargetRef,
        strategy: CloneStrategy,
        max_heavy_permits: usize,
    ) -> Result<Self, KernelError> {
        // Preserve existing private-integration repo & Safe-GC backups across restarts (F-06).
        let private_integration =
            PrivateIntegrationRepo::open_or_init(&authoritative_repo, &priv_dir)?;
        let wal = WalStore::open(&wal_path)?;

        // Replay existing WAL events first so ID watermarks & workspace counters never collide on restart.
        let raw_rows = wal.load_raw_events()?;
        let (replayed_events, blocked) = decode_history(&raw_rows);
        if let Some(block) = blocked {
            // Later rows may depend on the unreadable one, so the whole repository stays closed.
            return Err(block.into());
        }
        let mut max_seq = 0u64;
        let mut max_work = 0u64;
        let mut max_attempt = 0u64;
        let mut max_req = 0u64;
        let mut max_tok = 0u64;
        let mut max_grant = 0u64;
        let mut max_effect = 0u64;
        let mut max_verify = 0u64;
        let mut max_interruption = 0u64;
        let mut max_ws_id = 0u64;
        let mut max_ws_gen = 0u64;

        let mut max_command = 0u64;
        let mut consumed_commands = BTreeSet::new();
        // Only a v4 `ScopedGrantIssued` event keeps a persisted grant alive (A13).
        let mut live_grants = BTreeSet::new();

        for env in &replayed_events {
            if let Some(cid) = env.command_id {
                max_command = max_command.max(cid);
                consumed_commands.insert(cid);
            }
            max_seq = max_seq.max(env.seq_id).max(env.event_id);
            if let Some(w) = env.work_item_id {
                max_work = max_work.max(w.0);
            }
            if let Some(a) = env.attempt_id {
                max_attempt = max_attempt.max(a.0);
            }
            match &env.payload {
                KernelDomainEvent::WorkspaceTransitioned {
                    workspace_id,
                    generation,
                    ..
                } => {
                    max_ws_id = max_ws_id.max(workspace_id.0);
                    max_ws_gen = max_ws_gen.max(*generation);
                }
                KernelDomainEvent::AttemptInterrupted { fact } => {
                    max_interruption = max_interruption.max(fact.interruption_id.0);
                }
                KernelDomainEvent::WorkItemCreated {
                    dispatch_origin: Some(origin),
                    ..
                } => max_command = max_command.max(origin.origin_command_id),
                KernelDomainEvent::ApprovalRequested { request_id, .. } => {
                    max_req = max_req.max(request_id.0);
                }
                KernelDomainEvent::TokenIssued {
                    token_id,
                    request_id,
                    ..
                } => {
                    max_tok = max_tok.max(token_id.0);
                    max_req = max_req.max(request_id.0);
                }
                KernelDomainEvent::TokenConsumedAndEffectIntent {
                    token_id,
                    request_id,
                    effect_id,
                    ..
                } => {
                    max_tok = max_tok.max(token_id.0);
                    max_req = max_req.max(request_id.0);
                    max_effect = max_effect.max(effect_id.0);
                }
                KernelDomainEvent::ScopedGrantIssued { grant_id, .. } => {
                    max_grant = max_grant.max(grant_id.0);
                    if env.schema_version == EventEnvelope::CURRENT_SCHEMA_VERSION {
                        live_grants.insert(*grant_id);
                    }
                }
                KernelDomainEvent::ScopedGrantUsedAndEffectIntent {
                    grant_id,
                    effect_id,
                    ..
                } => {
                    max_grant = max_grant.max(grant_id.0);
                    max_effect = max_effect.max(effect_id.0);
                }
                KernelDomainEvent::EffectPhaseChanged { effect_id, .. }
                | KernelDomainEvent::PolicyDecisionApplied { effect_id, .. } => {
                    max_effect = max_effect.max(effect_id.0);
                }
                KernelDomainEvent::VerificationCompleted {
                    verification_id, ..
                } => {
                    if let Some(n) = verification_id
                        .strip_prefix("ver-")
                        .and_then(|s| s.parse::<u64>().ok())
                    {
                        max_verify = max_verify.max(n);
                    }
                }
                _ => {}
            }
        }

        let mut grants = wal.load_scoped_grants()?;
        for g in &grants {
            max_grant = max_grant.max(g.grant_id.0);
        }
        grants.retain(|g| live_grants.contains(&g.grant_id));

        let workspaces = WorkspaceManager::new_with_watermarks(
            &workspaces_dir,
            strategy,
            max_ws_id.saturating_add(1),
            max_ws_gen.saturating_add(1),
        )?;
        let (events_tx, _) = broadcast::channel(1024);

        let mut wal = wal;
        let rand_seed = {
            use std::hash::BuildHasher;
            let mut h = Sha256::new();
            let s1 = std::collections::hash_map::RandomState::new().hash_one(repo_id.0);
            let s2 = std::collections::hash_map::RandomState::new().hash_one(std::process::id());
            let now_ns = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            h.update(s1.to_be_bytes());
            h.update(s2.to_be_bytes());
            h.update(now_ns.to_be_bytes());
            hex::encode(&h.finalize()[..16])
        };
        let physical_repo_hash = {
            let mut h = Sha256::new();
            let canon = ade_proto::os::canonicalize(&authoritative_repo)
                .unwrap_or_else(|_| authoritative_repo.clone());
            h.update(b"ADE-PHYSICAL-REPO-V2\0");
            h.update(canon.to_string_lossy().as_bytes());
            let git_entry = authoritative_repo.join(".git");
            let id_path = if git_entry.exists() {
                &git_entry
            } else {
                &authoritative_repo
            };
            #[cfg(unix)]
            if let Ok(meta) = std::fs::metadata(id_path) {
                use std::os::unix::fs::MetadataExt;
                h.update(meta.dev().to_be_bytes());
                h.update(meta.ino().to_be_bytes());
            }
            hex::encode(h.finalize())
        };
        let (repo_instance_id, mount_generation) =
            wal.get_or_init_repo_instance(&physical_repo_hash, &rand_seed)?;
        let persisted_deferred = wal.list_deferred_launches().unwrap_or_default();

        let mut policy = PolicyEnvelope::new(CapSet::DEFAULT_LOCAL_SAFE, &default_target_ref);
        if let Ok(branch) = detect_protected_default_branch(&authoritative_repo) {
            policy.protect_default_branch(&branch);
        }

        let mut kernel = Self {
            repo_id,
            repo_instance_id,
            mount_generation,
            authoritative_repo,
            state_dir,
            workspaces_dir,
            default_target_ref,
            private_integration,
            workspaces,
            wal,
            cap_tree: CapabilityTree::new(CapSet::DEFAULT_LOCAL_SAFE),
            grants,
            merge_queue: MergeQueue::new(),
            permits: HeavyPermitLedger::new(max_heavy_permits, 1),
            policy,
            attempt_bots: BTreeMap::new(),
            own_bots: BTreeMap::new(),
            presence_challenges: Vec::new(),
            proposals: rule_ops::ProposalBook::default(),
            turns: turn_ops::TurnBook::default(),
            autonomy: autonomy_ops::AutonomyBook::default(),
            delegation: delegation_ops::DelegationBook::default(),
            merge_ops: merge_ops::MergeBook::default(),
            isolation: BTreeMap::new(),
            turn_caps: TurnCaps::default(),
            root_budget_default: ROOT_BUDGET_DEFAULT,
            budget: BudgetBook::default(),
            work_items: BTreeMap::new(),
            attempts: BTreeMap::new(),
            active_leases: BTreeMap::new(),
            used_call_ids: BTreeSet::new(),
            attention_index: BTreeMap::new(),
            consumed_commands,
            legacy_intents: legacy_effect_intents(&replayed_events),
            next_command_id: max_command.saturating_add(1),
            next_seq: max_seq.saturating_add(1),
            next_work_id: max_work.saturating_add(1),
            next_attempt_id: max_attempt.saturating_add(1),
            next_req_id: max_req.saturating_add(1),
            next_token_id: max_tok.saturating_add(1),
            next_grant_id: max_grant.saturating_add(1),
            next_effect_id: max_effect.saturating_add(1),
            next_verify_id: max_verify.saturating_add(1),
            next_interruption_id: max_interruption.saturating_add(1),
            events_tx,
            event_log: Vec::new(),
        };

        kernel.hydrate_from_replayed_events(replayed_events);
        kernel.cap_tree.set_host_max(kernel.policy.host_cap());
        // A02/#18: Legacy v2 Succeeded items without MergeCasCommitted/NonCodeDecisionAdopted
        // evidence MUST NOT auto-restore persisted ScopedGrants (`docs/ade-spec.md:972`).
        let has_unverified_v2_success = kernel
            .work_items
            .values()
            .any(|w| w.state == WorkState::Succeeded && w.completion_kind.is_none());
        if has_unverified_v2_success {
            kernel.grants.clear();
        }
        // Restore durable deferred launch phase & remaining spawn budget (F02/#12).
        for (wid_raw, phase, _count, budget, _attempts) in persisted_deferred {
            let wid = WorkItemId(wid_raw);
            if let Some(w) = kernel.work_items.get_mut(&wid) {
                w.deferred_phase = Some(phase);
                if phase == DeferredLaunchPhase::Pending {
                    kernel.budget.restore_legacy_spawns(wid, u64::from(budget));
                }
            }
        }
        // B21: Reconcile any open durable merge intents during mount/recovery BEFORE any adoption.
        let mount_now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let _ = kernel.reconcile_merge_intents(mount_now_ms)?;
        // B19: Close any consult left open by a prior crash so ask_teammate is never locked out.
        let _ = kernel.close_open_consults_on_mount(mount_now_ms)?;
        Ok(kernel)
    }

    /// Replaces this kernel's heavy permit ledger with a daemon-wide shared ledger so
    /// `--max-concurrency` bounds heavy operations across all mounted repositories (F-06 / T6).
    pub fn with_shared_permits(mut self, permits: HeavyPermitLedger) -> Self {
        self.permits = permits;
        self
    }

    fn hydrate_from_replayed_events(&mut self, events: Vec<EventEnvelope>) {
        // Track latest replayed workspace state so non-Absent workspaces are re-registered as Quarantined (F-06).
        let mut replayed_ws: BTreeMap<WorkspaceId, (RepoId, WorkspaceState, u64, Option<String>)> =
            BTreeMap::new();

        for ev in events {
            match &ev.payload {
                KernelDomainEvent::WorkItemCreated {
                    title,
                    spec_revision,
                    payload_hash,
                    trust,
                    dependencies,
                    dispatch_origin,
                    ..
                } => {
                    if let Some(wid) = ev.work_item_id {
                        let target_ref = ev
                            .target_ref
                            .clone()
                            .unwrap_or_else(|| self.default_target_ref.clone());
                        self.policy.track_target(&target_ref);
                        self.work_items.insert(
                            wid,
                            WorkItemRecord {
                                id: wid,
                                repo_id: ev.repo_id,
                                target_ref,
                                title: title.clone(),
                                state: WorkState::Blocked,
                                spec_revision: *spec_revision,
                                payload_hash: *payload_hash,
                                trust: *trust,
                                dependencies: dependencies.clone(),
                                winner_attempt_id: None,
                                completion_kind: None,
                                deferred_phase: None,
                                verify_recipe: None,
                                dispatch_origin: dispatch_origin.clone(),
                            },
                        );
                    }
                }
                KernelDomainEvent::WorkStateChanged {
                    to,
                    winner_attempt_id,
                    ..
                } => {
                    if let Some(wid) = ev.work_item_id {
                        if let Some(w) = self.work_items.get_mut(&wid) {
                            w.state = *to;
                            if winner_attempt_id.is_some() {
                                w.winner_attempt_id = *winner_attempt_id;
                            }
                        }
                    }
                }
                KernelDomainEvent::AttemptCreated {
                    parent_attempt_id,
                    spec_revision,
                    epoch,
                } => {
                    if let (Some(wid), Some(aid)) = (ev.work_item_id, ev.attempt_id) {
                        let depth = parent_attempt_id
                            .and_then(|p| self.attempts.get(&p).map(|r| r.depth + 1))
                            .unwrap_or(0);
                        // The log does not record capabilities. Every attempt is launched with the
                        // local default, so a restart gives back exactly that. Anything lower would
                        // silently turn resumed work and new teammates read-only.
                        match parent_attempt_id {
                            Some(pid) => {
                                let _ = self.cap_tree.insert_child(
                                    aid,
                                    *pid,
                                    CapSet::DEFAULT_LOCAL_SAFE,
                                    CapSet::DEFAULT_LOCAL_SAFE,
                                );
                            }
                            None => self
                                .cap_tree
                                .insert_root(aid, CapSet::DEFAULT_LOCAL_SAFE),
                        }
                        self.attempts.insert(
                            aid,
                            AttemptRecord {
                                id: aid,
                                work_item_id: wid,
                                parent_attempt_id: *parent_attempt_id,
                                epoch: *epoch,
                                state: AttemptState::Queued,
                                state_revision: ev.state_revision_to,
                                spec_revision: *spec_revision,
                                workspace_id: None,
                                initial_base_oid: None,
                                base_oid: None,
                                candidate_oid: None,
                                candidate_tree_oid: None,
                                last_diff_summary: None,
                                pending_manifest: None,
                                pending_approval_tree_oid: None,
                                max_turns: ATTEMPT_MAX_TURNS,
                                turns_used: 0,
                                max_cooldown_retries: 3,
                                cooldown_retries_used: 0,
                                reverify_budget: 2,
                                command_seq: 0,
                                queued_steers: Vec::new(),
                                depth,
                                max_depth: 3,
                                active_wall_ms: 0,
                                active_wall_timeout_ms: ATTEMPT_WALL_MS,
                                cooldown_deadline_ms: ev.timestamp_ms.saturating_add(3_600_000),
                                session_ref: None,
                                approved_protected_proof: None,
                                delegation_gen: DelegationGen(1),
                                child_delegation_gen: parent_attempt_id
                                    .and_then(|pid| self.attempts.get(&pid))
                                    .map(|p| p.delegation_gen),
                                execution_trust: {
                                    let work_trust = self
                                        .work_items
                                        .get(&wid)
                                        .map(|w| w.trust)
                                        .unwrap_or(TrustLevel::InternalDerived);
                                    match parent_attempt_id.and_then(|pid| self.attempts.get(&pid)) {
                                        Some(parent) => {
                                            TrustLevel::min_trust(work_trust, parent.execution_trust)
                                        }
                                        None => work_trust,
                                    }
                                },
                                return_evidence_ref: None,
                                active_turn_id: None,
                                active_driver_instance_id: None,
                                last_yielded_turn_id: None,
                                max_consecutive_failures: MAX_CONSECUTIVE_FAILURES,
                                no_progress: NoProgress::default(),
                                published_digests: BTreeSet::new(),
                                published_since_settle: false,
                interruption: None,
                resume_count: 0,
                last_turn_tree: None,
                turn_from_human: false,
                awaits_resumed_children: false,
                            },
                        );
                    }
                }
                KernelDomainEvent::AttemptStateChanged { to, .. } => {
                    if let Some(aid) = ev.attempt_id {
                        if let Some(a) = self.attempts.get_mut(&aid) {
                            a.state = *to;
                            a.state_revision = a.state_revision.max(ev.state_revision_to);
                        }
                    }
                }
                KernelDomainEvent::AttemptTrustDowngraded { to, .. } => {
                    if let Some(aid) = ev.attempt_id {
                        if let Some(a) = self.attempts.get_mut(&aid) {
                            a.execution_trust = TrustLevel::min_trust(a.execution_trust, *to);
                            a.state_revision = a.state_revision.max(ev.state_revision_to);
                        }
                    }
                }
                KernelDomainEvent::AttemptInterrupted { fact } => {
                    if let Some(a) = self.attempts.get_mut(&fact.attempt_id) {
                        a.session_ref = fact.session_ref.clone();
                        a.resume_count = fact.resume_count;
                        a.interruption = Some(fact.clone());
                    }
                }
                KernelDomainEvent::AttemptResumed { .. } => {
                    if let Some(a) = ev.attempt_id.and_then(|id| self.attempts.get_mut(&id)) {
                        a.close_interruption();
                    }
                }
                KernelDomainEvent::InterruptedAbandoned { .. } => {
                    if let Some(a) = ev.attempt_id.and_then(|id| self.attempts.get_mut(&id)) {
                        a.interruption = None;
                    }
                }
                KernelDomainEvent::WorkerSpawned {
                    parent_attempt_id,
                    child_attempt_id,
                    delegation_gen,
                    call_id,
                    yielded_turn_id,
                } => {
                    self.used_call_ids.insert(call_id.clone());
                    if let Some(p) = self.attempts.get_mut(parent_attempt_id) {
                        if !p.state.is_terminal() {
                            p.state = AttemptState::WaitingChildren;
                            p.state_revision = p.state_revision.max(ev.state_revision_to);
                        }
                        p.active_turn_id = None;
                        p.active_driver_instance_id = None;
                        p.last_yielded_turn_id = Some(
                            p.last_yielded_turn_id
                                .map_or(*yielded_turn_id, |prev| TurnId(prev.0.max(yielded_turn_id.0))),
                        );
                    }
                    if let Some(c) = self.attempts.get_mut(child_attempt_id) {
                        c.parent_attempt_id = Some(*parent_attempt_id);
                        c.child_delegation_gen = Some(*delegation_gen);
                    }
                }
                KernelDomainEvent::ChildReturned {
                    child_attempt_id,
                    return_evidence_ref,
                    trust,
                    ..
                } => {
                    if let Some(c) = self.attempts.get_mut(child_attempt_id) {
                        c.state = AttemptState::Returned;
                        c.execution_trust = *trust;
                        c.return_evidence_ref = Some(return_evidence_ref.clone());
                        c.state_revision = c.state_revision.max(ev.state_revision_to);
                    }
                }
                KernelDomainEvent::ParentResumedFromChildren {
                    parent_attempt_id,
                    delegation_gen,
                    effective_trust,
                    ..
                } => {
                    if let Some(p) = self.attempts.get_mut(parent_attempt_id) {
                        if !p.state.is_terminal() {
                            p.state = AttemptState::Executing;
                            p.execution_trust = *effective_trust;
                            p.delegation_gen = DelegationGen(delegation_gen.0.saturating_add(1));
                            p.active_turn_id = None;
                            p.active_driver_instance_id = None;
                            p.state_revision = p.state_revision.max(ev.state_revision_to);
                        }
                    }
                    self.carry_interrupted_children(*parent_attempt_id, *delegation_gen);
                }
                KernelDomainEvent::MergeCasCommitted { .. } => {
                    if let Some(wid) = ev.work_item_id {
                        if let Some(w) = self.work_items.get_mut(&wid) {
                            w.completion_kind = Some(CompletionKind::VerifiedMerge);
                            if w.winner_attempt_id.is_none() {
                                w.winner_attempt_id = ev.attempt_id;
                            }
                        }
                        if let Some(aid) = ev.attempt_id {
                            let _ = self.merge_queue.record_adopted_winner(wid, aid);
                        }
                    }
                }
                KernelDomainEvent::NonCodeDecisionAdopted {
                    winner_attempt_id,
                    completion_kind,
                    ..
                } => {
                    if let Some(wid) = ev.work_item_id {
                        if let Some(w) = self.work_items.get_mut(&wid) {
                            w.winner_attempt_id = Some(*winner_attempt_id);
                            w.completion_kind = Some(*completion_kind);
                        }
                        let _ = self
                            .merge_queue
                            .record_adopted_winner(wid, *winner_attempt_id);
                    }
                    if let Some(a) = self.attempts.get_mut(winner_attempt_id) {
                        a.state = AttemptState::Integrated;
                        a.state_revision = a.state_revision.max(ev.state_revision_to);
                    }
                }
                KernelDomainEvent::DeferredLaunchRecorded { phase, .. } => {
                    if let Some(wid) = ev.work_item_id {
                        if let Some(w) = self.work_items.get_mut(&wid) {
                            w.deferred_phase = Some(*phase);
                        }
                    }
                }
                KernelDomainEvent::DeferredLaunchClaimed {
                    phase,
                    claimed_attempt_ids,
                } => {
                    if let Some(wid) = ev.work_item_id {
                        if let Some(w) = self.work_items.get_mut(&wid) {
                            w.deferred_phase = Some(*phase);
                        }
                    }
                    for aid in claimed_attempt_ids {
                        self.next_attempt_id = self.next_attempt_id.max(aid.0.saturating_add(1));
                    }
                }
                KernelDomainEvent::WorkspaceTransitioned {
                    workspace_id,
                    to,
                    generation,
                    base_oid,
                    ..
                } => {
                    replayed_ws.insert(*workspace_id, (ev.repo_id, *to, *generation, base_oid.clone()));
                    if let Some(aid) = ev.attempt_id {
                        if let Some(a) = self.attempts.get_mut(&aid) {
                            a.workspace_id = Some(*workspace_id);
                            if let Some(b) = base_oid {
                                if a.initial_base_oid.is_none() {
                                    a.initial_base_oid = Some(b.clone());
                                }
                                a.base_oid = Some(b.clone());
                            }
                        }
                    }
                }
                KernelDomainEvent::DiffUpdated {
                    base_oid,
                    candidate_oid,
                    diff_summary,
                    ..
                } => {
                    if let Some(aid) = ev.attempt_id {
                        if let Some(a) = self.attempts.get_mut(&aid) {
                            a.base_oid = Some(base_oid.clone());
                            a.candidate_oid = Some(candidate_oid.clone());
                            a.last_diff_summary = Some(diff_summary.clone());
                        }
                    }
                }
                KernelDomainEvent::PolicyAmended {
                    new_revision,
                    host_cap_bits,
                    protected_paths,
                    protected_branches,
                    auto_continue,
                    auto_complete_noncode,
                    auto_merge,
                    ..
                } => self.policy.replay_amendment(
                    *new_revision,
                    PolicyChange {
                        host_cap: host_cap_bits.map(CapSet),
                        protected_paths: protected_paths.clone(),
                        protected_branches: protected_branches.clone(),
                        auto_continue: *auto_continue,
                        auto_complete_noncode: *auto_complete_noncode,
                        auto_merge: auto_merge.clone(),
                        ..Default::default()
                    },
                    ev.auth_method == Some(AuthMethod::Presence),
                ),
                KernelDomainEvent::StandingRuleCreated { rule } => {
                    self.policy.replay_rule_created(rule.clone());
                }
                KernelDomainEvent::StandingRuleRevoked { rule_id } => {
                    if let Principal::Human(user) = &ev.principal {
                        let user = ade_proto::UserId(user.clone());
                        self.policy.replay_rule_revoked(*rule_id, user, ev.timestamp_ms);
                    }
                }
                _ => {}
            }
            self.fold_attention(&ev.payload);
            self.fold_budget(&ev);
            self.fold_rules(&ev);
            self.fold_turns(&ev);
            self.fold_autonomy(&ev);
            self.fold_delegation(&ev);
            self.fold_merge(&ev);
            self.event_log.push(ev);
        }
        self.forfeit_interrupted_turns();

        for (ws_id, (repo_id, ws_state, gen, base_oid)) in replayed_ws {
            if ws_state != WorkspaceState::Absent {
                self.workspaces
                    .register_replayed_quarantined(ws_id, repo_id, gen, base_oid);
            }
        }
        self.restore_interrupted_workspaces();
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    pub fn workspaces_dir(&self) -> &Path {
        &self.workspaces_dir
    }

    pub fn default_target_ref(&self) -> &TargetRef {
        &self.default_target_ref
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.events_tx.subscribe()
    }

    pub fn event_log(&self) -> &[EventEnvelope] {
        &self.event_log
    }

    pub fn next_seq_id(&self) -> u64 {
        self.next_seq
    }

    pub fn set_work_item_recipe(
        &mut self,
        work_item_id: WorkItemId,
        recipe: VerificationRecipe,
    ) -> Result<(), KernelError> {
        let w = self
            .work_items
            .get_mut(&work_item_id)
            .ok_or_else(|| KernelError::NotFound(format!("work item {}", work_item_id.0)))?;
        w.verify_recipe = Some(recipe);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn build_envelope(
        &mut self,
        actor: impl Into<ActorStamp>,
        target_ref: Option<TargetRef>,
        work_item_id: Option<WorkItemId>,
        attempt_id: Option<AttemptId>,
        rev_from: u64,
        rev_to: u64,
        now_ms: u64,
        payload: KernelDomainEvent,
    ) -> EventEnvelope {
        let actor = actor.into();
        let seq = self.next_seq;
        self.next_seq += 1;
        EventEnvelope {
            schema_version: EventEnvelope::CURRENT_SCHEMA_VERSION,
            event_id: seq,
            seq_id: seq,
            command_id: actor.command_id,
            causation_id: None,
            transaction_id: seq,
            span_id: SpanId(seq),
            parent_span_id: None,
            correlation_id: None,
            principal: actor.principal,
            auth_method: actor.auth_method,
            origin_mount_generation: Some(self.mount_generation),
            repo_id: self.repo_id,
            target_ref,
            work_item_id,
            attempt_id,
            state_revision_from: rev_from,
            state_revision_to: rev_to,
            timestamp_ms: now_ms,
            payload,
        }
    }

    fn emit(&mut self, env: EventEnvelope) -> Result<(), KernelError> {
        // #16: WalStore::append_event updates `open_attentions` inside the same SQLite tx.
        self.wal.append_event(&env)?;
        self.record_already_persisted(env);
        Ok(())
    }

    fn record_already_persisted(&mut self, env: EventEnvelope) {
        self.fold_attention(&env.payload);
        self.fold_budget(&env);
        self.fold_rules(&env);
        self.fold_turns(&env);
        self.fold_autonomy(&env);
        self.fold_delegation(&env);
        self.fold_merge(&env);
        self.event_log.push(env.clone());
        // Non-blocking send: slow read-plane consumers NEVER block kernel writes (T9).
        let _ = self.events_tx.send(env);
    }

    fn fold_attention(&mut self, payload: &KernelDomainEvent) {
        match payload {
            KernelDomainEvent::AttentionRaised { attention } => {
                let prev = self.attention_index.get(&attention.key).copied();
                self.attention_index.insert(
                    attention.key.clone(),
                    AttentionStatus::on_raised(prev, attention.key.kind),
                );
            }
            KernelDomainEvent::AttentionResolved { key, .. } => {
                if let Some(status) = self.attention_index.get_mut(key) {
                    *status = AttentionStatus::Closed;
                }
            }
            _ => {}
        }
    }

    /// Keys that are open right now, as the kernel index sees them.
    pub fn open_attention_keys(&self) -> impl Iterator<Item = &AttentionKey> {
        self.attention_index
            .iter()
            .filter(|(_, st)| **st == AttentionStatus::Open)
            .map(|(k, _)| k)
    }

    /// Key for raising a notice: the open occurrence if there is one, otherwise a fresh key.
    /// Closed keys are frozen and never reused.
    fn attention_key(
        &self,
        scope: AttentionScope,
        kind: AttentionKind,
        subject: &str,
    ) -> AttentionKey {
        (1u64..)
            .map(|n| AttentionKey::occurrence(scope, kind, subject, n))
            .find(|k| self.attention_index.get(k) != Some(&AttentionStatus::Closed))
            .expect("occurrence counter is unbounded")
    }

    fn open_attention_key(
        &self,
        scope: AttentionScope,
        kind: AttentionKind,
        subject: &str,
    ) -> Option<AttentionKey> {
        let key = self.attention_key(scope, kind, subject);
        self.attention_index.contains_key(&key).then_some(key)
    }

    fn has_open_approval(&self, attempt_id: AttemptId) -> bool {
        self.open_attention_keys().any(|k| {
            k.scope == AttentionScope::Attempt(attempt_id)
                && (k.kind == AttentionKind::Approval
                    || (k.kind == AttentionKind::Legacy && k.local_id.starts_with("approval:")))
        })
    }

    /// Reserves the ID of the next arbiter command. IDs seen in the WAL are never handed out again.
    pub fn allocate_command_id(&mut self) -> u64 {
        let id = self.next_command_id;
        self.next_command_id += 1;
        id
    }

    /// Accepts a human decision once: it must belong to this mount and to exactly `payload`, and
    /// its command must not have authorized anything before (T4.7 a/b).
    fn admit_human<C: ArbiterCommand>(
        &mut self,
        decision: &AuthenticatedHumanDecision<C>,
        payload: &C,
    ) -> Result<ActorStamp, KernelError> {
        decision.verify_binding(
            self.repo_instance_id.as_str(),
            self.mount_generation,
            payload,
        )?;
        if !self.consumed_commands.insert(decision.command_id()) {
            return Err(KernelError::ReplayDetected(format!(
                "arbiter command {} was already used",
                decision.command_id()
            )));
        }
        Ok(ActorStamp {
            principal: Principal::Human(decision.user().0.clone()),
            command_id: Some(decision.command_id()),
            auth_method: Some(decision.auth_method()),
        })
    }

    /// For entries that accept `Human` or `Kernel` authority. No entry accepts `Policy` yet.
    fn admit_authority<C: ArbiterCommand>(
        &mut self,
        authority: &DecisionAuthority<C>,
        payload: &C,
    ) -> Result<ActorStamp, KernelError> {
        match authority {
            DecisionAuthority::Human(decision) => self.admit_human(decision, payload),
            DecisionAuthority::Kernel(reason) => Ok(ActorStamp {
                principal: Principal::Kernel,
                command_id: match reason {
                    KernelCleanupReason::SiblingSuperseded { command_id } => Some(*command_id),
                    _ => None,
                },
                auth_method: None,
            }),
            DecisionAuthority::Policy(_) => Err(KernelError::InvalidState(
                "policy authority is not accepted here".to_string(),
            )),
        }
    }

    fn hash_payload(title: &str) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(title.as_bytes());
        h.finalize().into()
    }

    /// Creates a root work item with the default budget and `spawn_budget` attempts.
    pub fn create_work_item(
        &mut self,
        title: impl Into<String>,
        target_ref: TargetRef,
        trust: TrustLevel,
        dependencies: Vec<WorkItemId>,
        spawn_budget: u32,
        now_ms: u64,
    ) -> Result<WorkItemId, KernelError> {
        let budget = self.direct_budget(spawn_budget);
        self.create_root_work_item(
            NewWorkItem {
                title: title.into(),
                target_ref,
                declared_trust: trust,
                dependencies,
                budget,
                plan_id: None,
                dispatch_origin: None,
                deferred_launch: None,
            },
            now_ms,
        )
    }

    /// Default budget for a work item created outside a dispatch plan.
    pub fn direct_budget(&self, spawns: u32) -> RootBudget {
        RootBudget {
            spawns: u64::from(spawns),
            ..self.root_budget_default
        }
    }

    /// Only path that creates work items: dependency checks, trust fold (T4.4), plan total (B13)
    /// and the initial budget apply to every caller and commit in one transaction.
    pub fn create_root_work_item(
        &mut self,
        item: NewWorkItem,
        now_ms: u64,
    ) -> Result<WorkItemId, KernelError> {
        let NewWorkItem {
            title,
            target_ref,
            declared_trust,
            dependencies,
            budget,
            plan_id,
            dispatch_origin,
            deferred_launch,
        } = item;
        if deferred_launch.is_some_and(|(n, _)| n == 0) {
            return Err(KernelError::InvalidState(
                "deferred launch candidate_count must be >= 1".to_string(),
            ));
        }
        let target_ref = self.canonical_target(target_ref)?;
        let id = WorkItemId(self.next_work_id);
        let trust = self.fold_dependency_trust(declared_trust, &dependencies)?;
        if dependencies.iter().any(|d| self.reaches(*d, id)) {
            return Err(KernelError::DagCycle(id.0));
        }
        if let Some(plan_id) = plan_id {
            let left = self
                .budget
                .plan_remaining(plan_id)
                .ok_or_else(|| KernelError::NotFound(format!("dispatch plan {plan_id}")))?;
            if let Some(detail) = budget.first_excess(left) {
                return Err(KernelError::PlanBudgetExceeded { plan_id, detail });
            }
        }
        if let Some(origin) = &dispatch_origin {
            self.check_dispatch_origin(origin, plan_id)?;
        }
        let deps_succeeded = dependencies.iter().all(|d| {
            self.work_items
                .get(d)
                .map(|w| w.state == WorkState::Succeeded)
                .unwrap_or(false)
        });
        let init_state = if deps_succeeded {
            WorkState::Runnable
        } else {
            WorkState::Blocked
        };
        self.next_work_id += 1;
        let payload_hash = Self::hash_payload(&title);

        let mut envs = vec![self.build_envelope(
            Principal::Kernel,
            Some(target_ref.clone()),
            Some(id),
            None,
            0,
            1,
            now_ms,
            KernelDomainEvent::WorkItemCreated {
                title: title.clone(),
                spec_revision: 1,
                payload_hash,
                trust,
                dependencies: dependencies.clone(),
                root_budget: Some(budget),
                plan_id,
                dispatch_origin: dispatch_origin.clone(),
            },
        )];
        if let Some((candidate_count, verify_recipe_digest)) = deferred_launch {
            envs.push(self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(id),
                None,
                1,
                1,
                now_ms,
                KernelDomainEvent::DeferredLaunchRecorded {
                    phase: DeferredLaunchPhase::Pending,
                    candidate_count,
                    verify_recipe_digest,
                },
            ));
        }
        // #12/#21: Dependency-free items must be Runnable for WAL replay and DagProjector too.
        if deferred_launch.is_none() || init_state == WorkState::Runnable {
            envs.push(self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(id),
                None,
                1,
                2,
                now_ms,
                KernelDomainEvent::WorkStateChanged {
                    from: WorkState::Blocked,
                    to: init_state,
                    winner_attempt_id: None,
                },
            ));
        }
        match deferred_launch {
            Some((candidate_count, verify_recipe_digest)) => {
                let tx_id = envs[0].seq_id;
                for env in &mut envs {
                    env.transaction_id = tx_id;
                }
                self.wal.record_deferred_work_item_atomic(
                    id.0,
                    candidate_count,
                    u32::try_from(budget.spawns).unwrap_or(u32::MAX),
                    verify_recipe_digest,
                    &envs,
                )?;
                for env in envs {
                    self.record_already_persisted(env);
                }
            }
            None => self.append_atomic(envs)?,
        }
        self.policy.track_target(&target_ref);
        self.work_items.insert(
            id,
            WorkItemRecord {
                id,
                repo_id: self.repo_id,
                target_ref,
                title,
                state: init_state,
                spec_revision: 1,
                payload_hash,
                trust,
                dependencies,
                winner_attempt_id: None,
                completion_kind: None,
                deferred_phase: deferred_launch.map(|_| DeferredLaunchPhase::Pending),
                verify_recipe: None,
                dispatch_origin,
            },
        );
        Ok(id)
    }

    /// A claimed dispatcher must match the accepted plan the item is paid from (B05).
    fn check_dispatch_origin(
        &self,
        origin: &DispatchOrigin,
        plan_id: Option<u64>,
    ) -> Result<(), KernelError> {
        let owner_exists = origin
            .owner_work_item_id
            .is_none_or(|w| self.work_items.contains_key(&w));
        if plan_id != Some(origin.plan_id)
            || self.budget.plan_digest(origin.plan_id) != Some(origin.plan_digest)
            || origin.owner_bot_id.0.trim().is_empty()
            || !(1..self.next_command_id).contains(&origin.origin_command_id)
            || !owner_exists
        {
            return Err(KernelError::InvalidState(
                "dispatch origin does not match an accepted plan".to_string(),
            ));
        }
        Ok(())
    }

    /// Branch a merge into `target_ref` would really change. Refuses names that differ from an
    /// existing or a protected branch only in letter case (B20).
    fn canonical_target(&self, target_ref: TargetRef) -> Result<TargetRef, KernelError> {
        if ade_policy::is_protected_branch_alias(&target_ref.0, self.policy.protected_branches()) {
            return Err(KernelError::InvalidState(format!(
                "target {} is a case-only alias of a protected branch",
                target_ref.0
            )));
        }
        let resolved = resolve_branch_ref(&self.authoritative_repo, &target_ref.0)?;
        let same = resolved.strip_prefix("refs/heads/") == Some(target_ref.0.as_str());
        Ok(if same { target_ref } else { TargetRef(resolved) })
    }

    fn reaches(&self, start: WorkItemId, target: WorkItemId) -> bool {
        let mut stack = vec![start];
        let mut visited = BTreeSet::new();
        while let Some(cur) = stack.pop() {
            if cur == target {
                return true;
            }
            if !visited.insert(cur) {
                continue;
            }
            if let Some(w) = self.work_items.get(&cur) {
                stack.extend(w.dependencies.iter().copied());
            }
        }
        false
    }

    fn is_ancestor_attempt(&self, ancestor: AttemptId, descendant: AttemptId) -> bool {
        let mut cur = self.attempts.get(&descendant).and_then(|a| a.parent_attempt_id);
        let mut hops = 0usize;
        while let Some(pid) = cur {
            if pid == ancestor {
                return true;
            }
            hops += 1;
            if hops > self.attempts.len() {
                break;
            }
            cur = self.attempts.get(&pid).and_then(|a| a.parent_attempt_id);
        }
        false
    }

        /// Builds post-merge closure envelopes for a `WorkItem` that has just transitioned to
    /// `Succeeded` with `winner_attempt_id`:
    /// 1. Resolves open attention items on the winning attempt.
    /// 2. Closes remaining non-terminal Best-of-N sibling attempts (skipping ancestors).
    /// 3. Transitions every downstream `Blocked` DAG dependent whose dependencies are ALL
    ///    `Succeeded` (including `work_item_id`) to `Runnable`.
    ///
    /// Callers append `envelopes` inside the SAME atomic WAL transaction as the winner commit,
    /// then invoke `apply_post_merge_closure_state` after the WAL transaction succeeds.
    pub(super) fn build_post_merge_closure(
        &mut self,
        work_item_id: WorkItemId,
        winner_attempt_id: AttemptId,
        target_ref: &TargetRef,
        winner_rev: u64,
        release_sibling_leases_immediately: bool,
        now_ms: u64,
    ) -> Result<PostMergeClosure, KernelError> {
        let mut envelopes = Vec::new();
        let mut clear_attention_attempt_ids = vec![winner_attempt_id.0];

        // 1. Resolve open attention items on the winning attempt.
        for key in self.wal.peek_open_attentions(winner_attempt_id)? {
            envelopes.push(self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(work_item_id),
                Some(winner_attempt_id),
                winner_rev,
                winner_rev,
                now_ms,
                KernelDomainEvent::AttentionResolved {
                    key,
                    resolution: "verified-and-merged".to_string(),
                },
            ));
        }

        // 2. Cancel racing Best-of-N siblings (skipping WaitingChildren ancestors).
        // When live drivers may still be running (`!release_sibling_leases_immediately`),
        // transition siblings to `Cancelling` and HOLD their leases until stop confirmation!
        let sibling_target_state = if release_sibling_leases_immediately {
            AttemptState::Cancelled
        } else {
            AttemptState::Cancelling
        };
        let sibling_rows: Vec<(AttemptId, AttemptState, AttemptEpoch, u64)> = self
            .attempts
            .values()
            .filter(|a| {
                a.work_item_id == work_item_id
                    && a.id != winner_attempt_id
                    && !a.state.is_terminal()
                    && !self.is_ancestor_attempt(a.id, winner_attempt_id)
            })
            .map(|a| (a.id, a.state, a.epoch, a.state_revision))
            .collect();
        let mut siblings = Vec::with_capacity(sibling_rows.len());
        for (sib, prev_state, sib_epoch, sib_rev) in sibling_rows {
            envelopes.push(self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(work_item_id),
                Some(sib),
                sib_rev,
                sib_rev + 1,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: prev_state,
                    to: sibling_target_state,
                    epoch: sib_epoch,
                    reason: None,
                },
            ));
            if sibling_target_state == AttemptState::Cancelled {
                clear_attention_attempt_ids.push(sib.0);
                for key in self.wal.peek_open_attentions(sib)? {
                    envelopes.push(self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(work_item_id),
                        Some(sib),
                        sib_rev + 1,
                        sib_rev + 1,
                        now_ms,
                        KernelDomainEvent::AttentionResolved {
                            key,
                            resolution: "sibling-cancelled-after-merge".to_string(),
                        },
                    ));
                }
            }
            siblings.push((sib, sibling_target_state));
        }

        // 3. Unlock downstream DAG dependents whose dependencies are ALL Succeeded.
        let now_runnable: Vec<(WorkItemId, TargetRef)> = self
            .work_items
            .values()
            .filter(|w| {
                w.id != work_item_id
                    && w.state == WorkState::Blocked
                    && w.dependencies.iter().all(|d| {
                        *d == work_item_id
                            || self
                                .work_items
                                .get(d)
                                .map(|dw| dw.state == WorkState::Succeeded)
                                .unwrap_or(false)
                    })
            })
            .map(|w| (w.id, w.target_ref.clone()))
            .collect();
        let mut unblocked_work_items = Vec::with_capacity(now_runnable.len());
        for (rid, rtgt) in now_runnable {
            envelopes.push(self.build_envelope(
                Principal::Kernel,
                Some(rtgt),
                Some(rid),
                None,
                1,
                2,
                now_ms,
                KernelDomainEvent::WorkStateChanged {
                    from: WorkState::Blocked,
                    to: WorkState::Runnable,
                    winner_attempt_id: None,
                },
            ));
            unblocked_work_items.push(rid);
        }

        Ok(PostMergeClosure {
            envelopes,
            clear_attention_attempt_ids,
            siblings,
            unblocked_work_items,
        })
    }

    /// Applies in-memory state transitions and lease releases corresponding to a committed
    /// `PostMergeClosure`.
    pub(super) fn apply_post_merge_closure_state(
        &mut self,
        target_ref: &TargetRef,
        closure: &PostMergeClosure,
        release_sibling_leases_immediately: bool,
    ) -> Result<(), KernelError> {
        for &(sib, sibling_target_state) in &closure.siblings {
            self.merge_queue.remove(&self.repo_id, target_ref, sib);
            if release_sibling_leases_immediately {
                if let Some(sib_lease) = self.active_leases.remove(&sib) {
                    let _ = self.workspaces.release_to_retained(sib_lease)?;
                }
            }
            if let Some(sa) = self.attempts.get_mut(&sib) {
                sa.state = sibling_target_state;
                sa.state_revision += 1;
            }
        }
        for &rid in &closure.unblocked_work_items {
            if let Some(rw) = self.work_items.get_mut(&rid) {
                rw.state = WorkState::Runnable;
            }
        }
        Ok(())
    }

/// Propagate failure/cancellation through DAG dependents (`DependencyUnsatisfiable` -> inbox).
    pub fn mark_work_failed(
        &mut self,
        work_item_id: WorkItemId,
        now_ms: u64,
    ) -> Result<Vec<WorkItemId>, KernelError> {
        let (prev_state, target_ref) = {
            let w = self
                .work_items
                .get_mut(&work_item_id)
                .ok_or_else(|| KernelError::NotFound(format!("work item {}", work_item_id.0)))?;
            let prev = w.state;
            w.state = WorkState::Failed;
            (prev, w.target_ref.clone())
        };
        let ev = self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(work_item_id),
            None,
            1,
            2,
            now_ms,
            KernelDomainEvent::WorkStateChanged {
                from: prev_state,
                to: WorkState::Failed,
                winner_attempt_id: None,
            },
        );
        self.emit(ev)?;

        let affected: Vec<WorkItemId> = self
            .work_items
            .values()
            .filter(|w| w.state == WorkState::Blocked && w.dependencies.contains(&work_item_id))
            .map(|w| w.id)
            .collect();
        for dep_id in &affected {
            let tgt = self.work_items.get(dep_id).map(|w| w.target_ref.clone());
            let env = self.build_envelope(
                Principal::Kernel,
                tgt,
                Some(*dep_id),
                None,
                0,
                0,
                now_ms,
                KernelDomainEvent::AttentionRaised {
                    attention: AttentionRequired {
                        key: self.attention_key(
                            AttentionScope::WorkItem(*dep_id),
                            AttentionKind::DependencyUnsatisfiable,
                            &work_item_id.0.to_string(),
                        ),
                        dedupe_key: format!("dep-unsatisfiable:{}:{}", dep_id.0, work_item_id.0),
                        reason: WaitReason::DependencyFailure,
                        blocking: true,
                        work_item_id: Some(*dep_id),
                        attempt_id: None,
                        request_id: None,
                        summary: format!(
                            "DependencyUnsatisfiable: upstream work item {} failed",
                            work_item_id.0
                        ),
                        manifest_digest_hex: None,
                        protected_paths: Vec::new(),
                    },
                },
            );
            self.emit(env)?;
        }
        Ok(affected)
    }

    fn validate_parent_for_spawn(
        &self,
        work_item_id: WorkItemId,
        parent_attempt_id: AttemptId,
    ) -> Result<(u32, u32), KernelError> {
        let p = self
            .attempts
            .get(&parent_attempt_id)
            .ok_or_else(|| KernelError::NotFound(format!("parent attempt {}", parent_attempt_id.0)))?;
        if p.work_item_id != work_item_id {
            return Err(KernelError::InvalidState(format!(
                "parent attempt {} belongs to work item {}, not {}",
                parent_attempt_id.0, p.work_item_id.0, work_item_id.0
            )));
        }
        if p.state.is_terminal() {
            return Err(KernelError::InvalidState(format!(
                "parent attempt {} is terminal ({:?})",
                parent_attempt_id.0, p.state
            )));
        }
        let mut cur = p.parent_attempt_id;
        let mut hops = 0usize;
        while let Some(anc) = cur {
            if anc == parent_attempt_id || hops > self.attempts.len() {
                return Err(KernelError::InvalidState(format!(
                    "parent attempt cycle detected at {}",
                    parent_attempt_id.0
                )));
            }
            hops += 1;
            cur = self.attempts.get(&anc).and_then(|a| a.parent_attempt_id);
        }
        let child_depth = p.depth + 1;
        if child_depth > p.max_depth {
            return Err(KernelError::InvalidState(format!(
                "delegation depth {child_depth} exceeds max_depth {}",
                p.max_depth
            )));
        }
        Ok((child_depth, p.max_depth))
    }

    pub fn spawn_attempt(
        &mut self,
        work_item_id: WorkItemId,
        parent_attempt_id: Option<AttemptId>,
        local_cap: CapSet,
        now_ms: u64,
    ) -> Result<AttemptId, KernelError> {
        // Validate parent depth, acyclicity, and work_item ownership BEFORE deducting budget (F-14).
        let (depth, max_depth) = if let Some(pid) = parent_attempt_id {
            self.validate_parent_for_spawn(work_item_id, pid)?
        } else {
            (0, 3)
        };

        let (spec_rev, target_ref) = {
            let w = self
                .work_items
                .get(&work_item_id)
                .ok_or_else(|| KernelError::NotFound(format!("work item {}", work_item_id.0)))?;
            if w.winner_attempt_id.is_some() || w.state.is_terminal() {
                return Err(KernelError::WinnerAlreadySelected(work_item_id.0));
            }
            if w.deferred_phase == Some(DeferredLaunchPhase::Pending) {
                return Err(KernelError::InvalidState(format!(
                    "work item {} has a Pending deferred launch; claim it instead of spawn_attempt",
                    work_item_id.0
                )));
            }
            if w.state == WorkState::Blocked {
                return Err(KernelError::InvalidState(format!(
                    "work item {} dependencies not Succeeded",
                    work_item_id.0
                )));
            }
            // The persisted `AttemptCreated` event deducts the spawn.
            if self.budget.available(work_item_id).spawns == 0 {
                return Err(KernelError::SpawnBudgetExhausted(work_item_id.0));
            }
            (w.spec_revision, w.target_ref.clone())
        };

        let id = AttemptId(self.next_attempt_id);
        self.next_attempt_id += 1;
        let _machine = AttemptMachine::<QueuedState>::new_queued(id, work_item_id, AttemptEpoch(1));

        match parent_attempt_id {
            Some(pid) => self
                .cap_tree
                .insert_child(id, pid, local_cap, CapSet::TOP)?,
            None => self.cap_tree.insert_root(id, local_cap),
        }

        self.attempts.insert(
            id,
            AttemptRecord {
                id,
                work_item_id,
                parent_attempt_id,
                epoch: AttemptEpoch(1),
                state: AttemptState::Queued,
                state_revision: 0,
                spec_revision: spec_rev,
                workspace_id: None,
                initial_base_oid: None,
                base_oid: None,
                candidate_oid: None,
                candidate_tree_oid: None,
                last_diff_summary: None,
                pending_manifest: None,
                pending_approval_tree_oid: None,
                max_turns: ATTEMPT_MAX_TURNS,
                turns_used: 0,
                max_cooldown_retries: 3,
                cooldown_retries_used: 0,
                reverify_budget: 2,
                command_seq: 0,
                queued_steers: Vec::new(),
                depth,
                max_depth,
                active_wall_ms: 0,
                active_wall_timeout_ms: ATTEMPT_WALL_MS,
                cooldown_deadline_ms: now_ms.saturating_add(3_600_000),
                session_ref: None,
                approved_protected_proof: None,
                delegation_gen: DelegationGen(1),
                child_delegation_gen: parent_attempt_id
                    .and_then(|pid| self.attempts.get(&pid))
                    .map(|p| p.delegation_gen),
                execution_trust: {
                    let work_trust = self
                        .work_items
                        .get(&work_item_id)
                        .map(|w| w.trust)
                        .unwrap_or(TrustLevel::InternalDerived);
                    match parent_attempt_id.and_then(|pid| self.attempts.get(&pid)) {
                        Some(parent) => TrustLevel::min_trust(work_trust, parent.execution_trust),
                        None => work_trust,
                    }
                },
                return_evidence_ref: None,
                active_turn_id: None,
                active_driver_instance_id: None,
                last_yielded_turn_id: None,
                max_consecutive_failures: MAX_CONSECUTIVE_FAILURES,
                no_progress: NoProgress::default(),
                published_digests: BTreeSet::new(),
                published_since_settle: false,
                interruption: None,
                resume_count: 0,
                last_turn_tree: None,
                turn_from_human: false,
                awaits_resumed_children: false,
            },
        );

        let ev = self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(work_item_id),
            Some(id),
            0,
            0,
            now_ms,
            KernelDomainEvent::AttemptCreated {
                parent_attempt_id,
                spec_revision: spec_rev,
                epoch: AttemptEpoch(1),
            },
        );
        self.emit(ev)?;
        Ok(id)
    }

    /// Spawns a delegated child Attempt under `parent_attempt_id`:
    /// enforces acyclic parent chain, `depth <= max_depth`, atomic root `InitialSpawnBudget`,
    /// real-time `CapabilityTree` meet (`effective_cap(child) <= effective_cap(parent)`),
    /// and transitions parent into `WaitingChildren` (releasing its execution slot per T6).
    pub fn spawn_child_attempt(
        &mut self,
        parent_attempt_id: AttemptId,
        local_cap: CapSet,
        now_ms: u64,
    ) -> Result<AttemptId, KernelError> {
        let (wid, parent_state, parent_rev, parent_epoch) = {
            let p = self
                .attempts
                .get(&parent_attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", parent_attempt_id.0)))?;
            if !matches!(
                p.state,
                AttemptState::Executing | AttemptState::WaitingChildren
            ) {
                return Err(KernelError::InvalidState(format!(
                    "parent attempt {} cannot spawn children in state {:?}",
                    parent_attempt_id.0, p.state
                )));
            }
            (p.work_item_id, p.state, p.state_revision, p.epoch)
        };

        let child_id = self.spawn_attempt(wid, Some(parent_attempt_id), local_cap, now_ms)?;
        let target_ref = self.work_items.get(&wid).map(|w| w.target_ref.clone());

        if parent_state != AttemptState::WaitingChildren {
            let next_rev = parent_rev + 1;
            if let Some(p) = self.attempts.get_mut(&parent_attempt_id) {
                p.state = AttemptState::WaitingChildren;
                p.state_revision = next_rev;
            }
            let e_parent = self.build_envelope(
                Principal::Kernel,
                target_ref,
                Some(wid),
                Some(parent_attempt_id),
                parent_rev,
                next_rev,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: parent_state,
                    to: AttemptState::WaitingChildren,
                    epoch: parent_epoch,
                    reason: None,
                },
            );
            self.emit(e_parent)?;
        }

        Ok(child_id)
    }

    /// Handles upstream 429 rate-limits, offline outages, or 401 auth expiration:
    /// - `auth_expired == true`: transitions to `WaitingHuman` + `AttentionRequired(AuthExpired)`
    ///   WITHOUT decrementing failure or cooldown budgets.
    /// - `cooldown_retries_used < max_cooldown_retries && now_ms < cooldown_deadline_ms`:
    ///   transitions to `Cooldown` (releasing execution slot per T6).
    /// - Otherwise: the attempt is interrupted (B15). It never fails because of a transport limit.
    ///
    /// The driver process must have stopped, except for `auth_expired`.
    pub fn handle_rate_limit_or_offline(
        &mut self,
        attempt_id: AttemptId,
        reason: &str,
        auth_expired: bool,
        retry_after_ms: Option<u64>,
        now_ms: u64,
    ) -> Result<AttemptState, KernelError> {
        self.handle_transport_limit(attempt_id, reason, auth_expired, retry_after_ms, None, now_ms)
    }

    /// Same as [`Self::handle_rate_limit_or_offline`], with the usage of the turn that ended.
    pub fn handle_transport_limit(
        &mut self,
        attempt_id: AttemptId,
        reason: &str,
        auth_expired: bool,
        retry_after_ms: Option<u64>,
        turn: Option<(u64, TurnUsage)>,
        now_ms: u64,
    ) -> Result<AttemptState, KernelError> {
        self.ensure_not_interrupted(attempt_id)?;
        let (wid, target_ref, from_state, rev_from, epoch, can_cooldown) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            if a.state.is_terminal() {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} is terminal ({:?})",
                    attempt_id.0, a.state
                )));
            }
            let w = self.work_items.get(&a.work_item_id).unwrap();
            let can_cd = a.cooldown_retries_used < a.max_cooldown_retries
                && now_ms < a.cooldown_deadline_ms;
            (
                w.id,
                w.target_ref.clone(),
                a.state,
                a.state_revision,
                a.epoch,
                can_cd,
            )
        };

        let rev_to = rev_from + 1;
        if auth_expired {
            {
                let a = self.attempts.get_mut(&attempt_id).unwrap();
                a.state = AttemptState::WaitingHuman;
                a.state_revision = rev_to;
            }
            let e_st = self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_from,
                rev_to,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: from_state,
                    to: AttemptState::WaitingHuman,
                    epoch,
                    reason: Some(WaitReason::AuthExpired),
                },
            );
            self.emit(e_st)?;
            let e_att = self.build_envelope(
                Principal::Kernel,
                Some(target_ref),
                Some(wid),
                Some(attempt_id),
                rev_to,
                rev_to,
                now_ms,
                KernelDomainEvent::AttentionRaised {
                    attention: AttentionRequired {
                        key: self.attention_key(
                            AttentionScope::Attempt(attempt_id),
                            AttentionKind::AuthExpired,
                            "",
                        ),
                        dedupe_key: format!("auth-expired:{}", attempt_id.0),
                        reason: WaitReason::AuthExpired,
                        blocking: true,
                        work_item_id: Some(wid),
                        attempt_id: Some(attempt_id),
                        request_id: None,
                        summary: format!("Upstream authentication expired: {reason}"),
                        manifest_digest_hex: None,
                        protected_paths: Vec::new(),
                    },
                },
            );
            self.emit(e_att)?;
            return Ok(AttemptState::WaitingHuman);
        }

        if can_cooldown {
            {
                let a = self.attempts.get_mut(&attempt_id).unwrap();
                a.cooldown_retries_used += 1;
                a.state = AttemptState::Cooldown;
                a.state_revision = rev_to;
            }
            let e_st = self.build_envelope(
                Principal::Kernel,
                Some(target_ref),
                Some(wid),
                Some(attempt_id),
                rev_from,
                rev_to,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: from_state,
                    to: AttemptState::Cooldown,
                    epoch,
                    reason: None,
                },
            );
            self.emit(e_st)?;
            return Ok(AttemptState::Cooldown);
        }

        let cause = InterruptionCause {
            reason: InterruptionReason::CooldownExhausted,
            exit_status: None,
            retry_after_ms,
            raw_cause: reason.to_string(),
        };
        self.interrupt_attempt(attempt_id, cause, turn, true, now_ms)?;
        Ok(AttemptState::WaitingHuman)
    }

    /// 3-tier resume from `Cooldown`, `WaitingHuman`, or `Recovering` (F-14 budget-gated):
    /// All resume tiers require active wall-clock & turn budgets; exhausted budgets ALWAYS escalate.
    /// 1. `NativeSessionResume(SessionRef)` when `native_resume_ok && session_ref.is_some()`
    /// 2. `ColdStartWithSpecAndDiff` when within budgets
    /// 3. `EscalateToHuman` when budgets are exhausted.
    pub fn resume_from_cooldown_or_suspension(
        &mut self,
        attempt_id: AttemptId,
        native_resume_ok: bool,
        now_ms: u64,
    ) -> Result<ResumeStrategy, KernelError> {
        self.ensure_not_interrupted(attempt_id)?;
        let (
            wid,
            target_ref,
            work_title,
            from_state,
            rev_from,
            epoch,
            session_ref,
            admitted_amount,
            spec_rev,
            base_oid,
            cand_oid,
            last_diff,
        ) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            if !matches!(
                a.state,
                AttemptState::Cooldown | AttemptState::WaitingHuman | AttemptState::Recovering
            ) {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} cannot resume from state {:?}",
                    attempt_id.0, a.state
                )));
            }
            let w = self.work_items.get(&a.work_item_id).unwrap();
            let turn = self.plan_turn(attempt_id, self.attempt_turn_kind(attempt_id), true).ok();
            (
                w.id,
                w.target_ref.clone(),
                w.title.clone(),
                a.state,
                a.state_revision,
                a.epoch,
                a.session_ref.clone(),
                turn,
                a.spec_revision,
                a.base_oid.clone(),
                a.candidate_oid.clone(),
                a.last_diff_summary.clone(),
            )
        };

        let rev_to = rev_from + 1;
        let Some(turn_amount) = admitted_amount else {
            {
                let a = self.attempts.get_mut(&attempt_id).unwrap();
                a.state = AttemptState::WaitingHuman;
                a.state_revision = rev_to;
            }
            let e_st = self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_from,
                rev_to,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: from_state,
                    to: AttemptState::WaitingHuman,
                    epoch,
                    reason: Some(WaitReason::BudgetExhausted),
                },
            );
            self.emit(e_st)?;
            let e_att = self.build_envelope(
                Principal::Kernel,
                Some(target_ref),
                Some(wid),
                Some(attempt_id),
                rev_to,
                rev_to,
                now_ms,
                KernelDomainEvent::AttentionRaised {
                    attention: AttentionRequired {
                        key: self.attention_key(
                            AttentionScope::Attempt(attempt_id),
                            AttentionKind::BudgetExhausted,
                            "",
                        ),
                        dedupe_key: format!("resume-escalate:{}", attempt_id.0),
                        reason: WaitReason::BudgetExhausted,
                        blocking: true,
                        work_item_id: Some(wid),
                        attempt_id: Some(attempt_id),
                        request_id: None,
                        summary: "Resume budget exhausted; escalating attempt to human arbiter"
                            .to_string(),
                        manifest_digest_hex: None,
                        protected_paths: Vec::new(),
                    },
                },
            );
            self.emit(e_att)?;
            return Ok(ResumeStrategy::EscalateToHuman);
        };
        let turn_kind = self.attempt_turn_kind(attempt_id);
        let e_budget = self.reservation_event(attempt_id, turn_kind, true, turn_amount, now_ms);

        if native_resume_ok {
            if let Some(sref) = session_ref {
                let e_st = self.build_envelope(
                    Principal::Kernel,
                    Some(target_ref),
                    Some(wid),
                    Some(attempt_id),
                    rev_from,
                    rev_to,
                    now_ms,
                    KernelDomainEvent::AttemptStateChanged {
                        from: from_state,
                        to: AttemptState::Executing,
                        epoch,
                        reason: None,
                    },
                );
                self.append_atomic(vec![e_budget, e_st])?;
                {
                    let a = self.attempts.get_mut(&attempt_id).unwrap();
                    a.state = AttemptState::Executing;
                    a.state_revision = rev_to;
                }
                self.sync_work_item_running(wid, attempt_id, now_ms)?;
                return Ok(ResumeStrategy::NativeSessionResume(sref));
            }
        }

        let e_st = self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(wid),
            Some(attempt_id),
            rev_from,
            rev_to,
            now_ms,
            KernelDomainEvent::AttemptStateChanged {
                from: from_state,
                to: AttemptState::Executing,
                epoch,
                reason: None,
            },
        );
        self.append_atomic(vec![e_budget, e_st])?;
        {
            let a = self.attempts.get_mut(&attempt_id).unwrap();
            a.state = AttemptState::Executing;
            a.state_revision = rev_to;
        }
        self.sync_work_item_running(wid, attempt_id, now_ms)?;
        let diff_excerpt: String = last_diff
            .unwrap_or_default()
            .chars()
            .take(500)
            .collect();
        let summary = format!(
            "Cold-start resume for WorkItem #{} ({}, spec_rev={}, base={:?}, candidate={:?}); diff_excerpt={}",
            wid.0, work_title, spec_rev, base_oid, cand_oid, diff_excerpt
        );
        Ok(ResumeStrategy::ColdStartWithSpecAndDiff { summary })
    }

    /// Commits all changes in an isolated workspace working tree (`git add -A && git commit --no-verify`)
    /// after verifying `.git/config` contains zero untrusted local filter/hook overrides (F-08).
    pub fn commit_working_tree_if_dirty(
        &self,
        ws_path: &Path,
        message: &str,
    ) -> Result<bool, KernelError> {
        verify_no_untrusted_local_git_config(ws_path)?;
        let status = git_stdout(ws_path, GitOpClass::ReadOnly, &["status", "--porcelain"])?;
        if status.trim().is_empty() {
            return Ok(false);
        }
        run_safe_git(ws_path, GitOpClass::WorktreeLocal, &["add", "-A"])?;
        run_safe_git(
            ws_path,
            GitOpClass::WorktreeLocal,
            &[
                "-c",
                "user.name=TOMO Agent",
                "-c",
                "user.email=tomo-agent@local",
                "commit",
                "--no-verify",
                "-m",
                message,
            ],
        )?;
        Ok(true)
    }

    /// Moves a `Running` WorkItem to `WaitingHuman` once no attempt can make progress without a
    /// human. A `Failed` attempt still accepts follow-ups, so it also leaves the WorkItem waiting
    /// instead of stranding it in `Running`.
    fn sync_work_item_waiting_human(
        &mut self,
        wid: WorkItemId,
        trigger_attempt: AttemptId,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let Some(target_ref) = self.work_items.get(&wid).and_then(|w| {
            if w.state == WorkState::Running {
                Some(w.target_ref.clone())
            } else {
                None
            }
        }) else {
            return Ok(());
        };
        let mut open_states = self
            .attempts
            .values()
            .filter(|a| {
                a.work_item_id == wid
                    && (!a.state.is_terminal() || a.state == AttemptState::Failed)
            })
            .map(|a| a.state)
            .peekable();
        if open_states.peek().is_none()
            || !open_states
                .all(|s| matches!(s, AttemptState::WaitingHuman | AttemptState::Failed))
        {
            return Ok(());
        }
        let e_work = self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(wid),
            Some(trigger_attempt),
            1,
            2,
            now_ms,
            KernelDomainEvent::WorkStateChanged {
                from: WorkState::Running,
                to: WorkState::WaitingHuman,
                winner_attempt_id: None,
            },
        );
        self.emit(e_work)?;
        if let Some(w) = self.work_items.get_mut(&wid) {
            w.state = WorkState::WaitingHuman;
        }
        Ok(())
    }

    fn sync_work_item_running(
        &mut self,
        wid: WorkItemId,
        trigger_attempt: AttemptId,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let Some((prev_state, target_ref)) = self.work_items.get(&wid).and_then(|w| {
            if matches!(w.state, WorkState::Runnable | WorkState::WaitingHuman) {
                Some((w.state, w.target_ref.clone()))
            } else {
                None
            }
        }) else {
            return Ok(());
        };
        let e_work = self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(wid),
            Some(trigger_attempt),
            1,
            2,
            now_ms,
            KernelDomainEvent::WorkStateChanged {
                from: prev_state,
                to: WorkState::Running,
                winner_attempt_id: None,
            },
        );
        self.emit(e_work)?;
        if let Some(w) = self.work_items.get_mut(&wid) {
            w.state = WorkState::Running;
        }
        Ok(())
    }

    /// Transitions an Attempt to `WaitingHuman` with a blocking `AttentionRequired` notice
    /// (used for driver startup failures, non-zero exits, or turn timeouts — F-14).
    pub fn escalate_attempt_to_human(
        &mut self,
        attempt_id: AttemptId,
        reason: WaitReason,
        dedupe_prefix: &str,
        summary: String,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let (wid, target_ref, from_state, rev_from, epoch) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            if a.state.is_terminal() || self.current_interruption(attempt_id).is_some() {
                return Ok(());
            }
            let w = self.work_items.get(&a.work_item_id).unwrap();
            (
                w.id,
                w.target_ref.clone(),
                a.state,
                a.state_revision,
                a.epoch,
            )
        };
        let rev_to = rev_from + 1;
        if let Some(a) = self.attempts.get_mut(&attempt_id) {
            a.state = AttemptState::WaitingHuman;
            a.state_revision = rev_to;
        }
        let e_st = self.build_envelope(
            Principal::Kernel,
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_from,
            rev_to,
            now_ms,
            KernelDomainEvent::AttemptStateChanged {
                from: from_state,
                to: AttemptState::WaitingHuman,
                epoch,
                reason: Some(reason),
            },
        );
        self.emit(e_st)?;
        let e_att = self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(wid),
            Some(attempt_id),
            rev_to,
            rev_to,
            now_ms,
            KernelDomainEvent::AttentionRaised {
                attention: AttentionRequired {
                    key: self.attention_key(
                        AttentionScope::Attempt(attempt_id),
                        AttentionKind::DriverEscalation,
                        dedupe_prefix,
                    ),
                    dedupe_key: format!("{dedupe_prefix}:{}", attempt_id.0),
                    reason,
                    blocking: true,
                    work_item_id: Some(wid),
                    attempt_id: Some(attempt_id),
                    request_id: None,
                    summary,
                    manifest_digest_hex: None,
                    protected_paths: Vec::new(),
                },
            },
        );
        self.emit(e_att)?;
        self.sync_work_item_waiting_human(wid, attempt_id, now_ms)?;
        Ok(())
    }

    /// Fetches the current candidate commit from an Attempt's isolated workspace and persists
    /// `DiffUpdated` without transitioning the Attempt out of `Executing`.
    pub(super) fn capture_candidate(
        &mut self,
        attempt_id: AttemptId,
        now_ms: u64,
    ) -> Result<CapturedCandidate, KernelError> {
        let (wid, target_ref, ws_id, base_oid, rev_from, epoch, state) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            if a.state != AttemptState::Executing {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} must be Executing to record candidate (is {:?})",
                    attempt_id.0, a.state
                )));
            }
            let ws_id = a
                .workspace_id
                .ok_or_else(|| KernelError::InvalidState("attempt has no workspace".to_string()))?;
            let base_oid = a
                .initial_base_oid
                .clone()
                .or_else(|| a.base_oid.clone())
                .ok_or_else(|| KernelError::InvalidState("attempt has no base_oid".to_string()))?;
            let w = self.work_items.get(&a.work_item_id).unwrap();
            (
                w.id,
                w.target_ref.clone(),
                ws_id,
                base_oid,
                a.state_revision,
                a.epoch,
                a.state,
            )
        };

        // F-06: Refuse verification on quarantined or invalid-state workspaces (e.g. after WAL replay).
        match self.workspaces.state(ws_id) {
            Some(WorkspaceState::Leased | WorkspaceState::Retained) => {}
            Some(other) => {
                return Err(KernelError::InvalidState(format!(
                    "workspace {} is in state {:?} and cannot be verified until reconciled",
                    ws_id.0, other
                )));
            }
            None => return Err(KernelError::NotFound(format!("workspace {}", ws_id.0))),
        }

        let ws_path = self
            .workspaces
            .path(ws_id)
            .ok_or_else(|| KernelError::NotFound(format!("workspace {}", ws_id.0)))?
            .to_path_buf();
        let branch = format!("ade/attempt-{}", attempt_id.0);
        let fetched = self.private_integration.fetch_candidate(
            &ws_path,
            &branch,
            &base_oid,
            &format!("attempt-{}", attempt_id.0),
        )?;
        let protected_hits =
            ade_policy::find_protected_paths(&fetched.changed_paths, self.policy.protected_paths());
        let safe_diff = sanitize_diff_for_event(&fetched.diff_text);

        // F-10: Persist DiffUpdated to WAL BEFORE mutating visible in-memory Attempt fields.
        let e_diff = self.build_envelope(
            Principal::Kernel,
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_from,
            rev_from,
            now_ms,
            KernelDomainEvent::DiffUpdated {
                base_oid: fetched.base_oid.clone(),
                candidate_oid: fetched.head_oid.clone(),
                changed_paths: fetched.changed_paths.clone(),
                protected_paths: protected_hits.clone(),
                diff_summary: safe_diff.clone(),
            },
        );
        self.emit(e_diff)?;

        if let Some(a) = self.attempts.get_mut(&attempt_id) {
            a.candidate_oid = Some(fetched.head_oid.clone());
            a.candidate_tree_oid = Some(fetched.tree_oid.clone());
            a.last_diff_summary = Some(safe_diff);
        }

        Ok(CapturedCandidate {
            work_item_id: wid,
            target_ref,
            workspace_id: ws_id,
            base_oid,
            rev_from,
            epoch,
            state,
            branch,
            fetched,
            protected_hits,
        })
    }

    /// Records what an attempt has changed so far without changing its state.
    pub fn refresh_candidate_diff(
        &mut self,
        attempt_id: AttemptId,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        self.capture_candidate(attempt_id, now_ms).map(drop)
    }

    /// Fetches the current candidate commit from an Attempt's isolated workspace, emits `DiffUpdated`,
    /// and raises `AttentionRequired` ONLY when the Attempt is still `Executing` (F-14).
    pub fn record_candidate_diff_and_attention(
        &mut self,
        attempt_id: AttemptId,
        summary_note: &str,
        now_ms: u64,
    ) -> Result<Vec<String>, KernelError> {
        let CapturedCandidate {
            work_item_id: wid,
            target_ref,
            workspace_id: ws_id,
            base_oid,
            rev_from,
            epoch,
            state,
            branch,
            fetched,
            protected_hits,
        } = self.capture_candidate(attempt_id, now_ms)?;

        if !protected_hits.is_empty() && state == AttemptState::Executing {
            let req_id = self.next_request_id();
            let lease_gen = self.workspaces.generation(ws_id).unwrap_or(1);
            let manifest = ActionManifest {
                request_id: req_id,
                attempt_id,
                attempt_epoch: epoch,
                lease_generation: lease_gen,
                action_class: ActionClass::ProtectedPathWrite,
                exe_path: "tomo-driver".to_string(),
                exe_digest: [0; 32],
                argv: vec!["candidate-review".to_string(), branch],
                cwd_rel: ".".to_string(),
                env_hash: [0; 32],
                tree_oid: fetched.tree_oid.clone(),
                target_resource: target_ref.0.clone(),
                expected_old: Some(base_oid),
                policy_deps: self.action_policy_deps(attempt_id)?,
                affected_paths: protected_hits.clone(),
                identity: Default::default(),
            };
            let note = bound_attention_note(summary_note);
            let _ = self.request_action_with_note(attempt_id, manifest, Some(note), now_ms)?;
            self.sync_work_item_waiting_human(wid, attempt_id, now_ms)?;
        } else {
            let rev_to = rev_from + 1;
            let e_st = self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_from,
                rev_to,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: AttemptState::Executing,
                    to: AttemptState::WaitingHuman,
                    epoch,
                    reason: Some(WaitReason::Approval),
                },
            );
            // F-10: Persist state transition to WAL before updating in-memory AttemptState.
            self.emit(e_st)?;
            if let Some(a) = self.attempts.get_mut(&attempt_id) {
                a.state = AttemptState::WaitingHuman;
                a.state_revision = rev_to;
            }
            let e_att = self.build_envelope(
                Principal::Kernel,
                Some(target_ref),
                Some(wid),
                Some(attempt_id),
                rev_to,
                rev_to,
                now_ms,
                KernelDomainEvent::AttentionRaised {
                    attention: AttentionRequired {
                        key: self.attention_key(
                            AttentionScope::Attempt(attempt_id),
                            AttentionKind::ReviewReady,
                            "",
                        ),
                        dedupe_key: format!("review-ready:{}", attempt_id.0),
                        reason: WaitReason::Approval,
                        blocking: false,
                        work_item_id: Some(wid),
                        attempt_id: Some(attempt_id),
                        request_id: None,
                        summary: if fetched.changed_paths.is_empty() {
                            format!(
                                "Finished without code changes; nothing to merge: {}",
                                bound_attention_note(summary_note)
                            )
                        } else {
                            format!(
                                "Ready for review & merge ({} changed file(s)): {}",
                                fetched.changed_paths.len(),
                                bound_attention_note(summary_note)
                            )
                        },
                        manifest_digest_hex: None,
                        protected_paths: Vec::new(),
                    },
                },
            );
            self.emit(e_att)?;
            self.sync_work_item_waiting_human(wid, attempt_id, now_ms)?;
        }

        Ok(fetched.changed_paths)
    }

    /// Surfaces a blocking work-item-level attention item in the Arbiter Inbox (e.g. failed DAG auto-dispatch).
    pub fn raise_work_item_attention(
        &mut self,
        work_item_id: WorkItemId,
        reason: WaitReason,
        dedupe_key: String,
        summary: String,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let target_ref = self
            .work_items
            .get(&work_item_id)
            .ok_or_else(|| KernelError::NotFound(format!("work item {}", work_item_id.0)))?
            .target_ref
            .clone();
        let key = self.attention_key(
            AttentionScope::WorkItem(work_item_id),
            AttentionKind::DispatchBlocked,
            &dedupe_key,
        );
        let e_att = self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(work_item_id),
            None,
            1,
            1,
            now_ms,
            KernelDomainEvent::AttentionRaised {
                attention: AttentionRequired {
                    key,
                    dedupe_key,
                    reason,
                    blocking: true,
                    work_item_id: Some(work_item_id),
                    attempt_id: None,
                    request_id: None,
                    summary,
                    manifest_digest_hex: None,
                    protected_paths: Vec::new(),
                },
            },
        );
        self.emit(e_att)?;
        Ok(())
    }

    /// Provisions an isolated `GIT_DIR` workspace and acquires an unforgeable `ExclusiveWorktreeLease`.
    pub fn start_attempt(
        &mut self,
        attempt_id: AttemptId,
        now_ms: u64,
    ) -> Result<(WorkspaceId, PathBuf), KernelError> {
        let (wid, epoch, target_ref) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            if a.state != AttemptState::Queued {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} must be Queued to start (is {:?})",
                    attempt_id.0, a.state
                )));
            }
            let w = self
                .work_items
                .get(&a.work_item_id)
                .ok_or_else(|| KernelError::NotFound(format!("work item {}", a.work_item_id.0)))?;
            if w.state == WorkState::Blocked {
                return Err(KernelError::InvalidState(
                    "upstream DAG not succeeded".to_string(),
                ));
            }
            (a.work_item_id, a.epoch, w.target_ref.clone())
        };
        // B11: without budget for a whole turn nothing is provisioned.
        let turn_kind = self.attempt_turn_kind(attempt_id);
        let turn_amount = match self.plan_turn(attempt_id, turn_kind, true) {
            Ok(amount) => amount,
            Err(e) => return Err(self.refuse_turn(attempt_id, e, now_ms)),
        };

        let branch = format!("ade/attempt-{}", attempt_id.0);
        let ws_id = self.workspaces.provision_from_ref(
            self.repo_id,
            &self.authoritative_repo,
            &branch,
            Some(target_ref.0.as_str()),
        )?;
        let lease = self
            .workspaces
            .acquire_lease(ws_id, LeaseHolder::Attempt(attempt_id), epoch)?;
        let ws_path = lease.path().to_path_buf();
        let gen = lease.generation();
        let base_oid = self.workspaces.base_oid(ws_id).unwrap_or("").to_string();
        self.active_leases.insert(attempt_id, lease);

        let rev_from = self.attempts[&attempt_id].state_revision;
        let rev_to = rev_from + 1;
        let prev_work_state = self
            .work_items
            .get(&wid)
            .map(|w| w.state)
            .unwrap_or(WorkState::Runnable);

        let mut envs = vec![
            self.reservation_event(attempt_id, turn_kind, true, turn_amount, now_ms),
            self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_from,
                rev_to,
                now_ms,
                KernelDomainEvent::WorkspaceTransitioned {
                    workspace_id: ws_id,
                    from: WorkspaceState::Idle,
                    to: WorkspaceState::Leased,
                    generation: gen,
                    base_oid: Some(base_oid.clone()),
                },
            ),
            self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_to,
                rev_to,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: AttemptState::Queued,
                    to: AttemptState::Executing,
                    epoch,
                    reason: None,
                },
            ),
        ];
        if prev_work_state != WorkState::Running {
            envs.push(self.build_envelope(
                Principal::Kernel,
                Some(target_ref),
                Some(wid),
                Some(attempt_id),
                1,
                2,
                now_ms,
                KernelDomainEvent::WorkStateChanged {
                    from: prev_work_state,
                    to: WorkState::Running,
                    winner_attempt_id: None,
                },
            ));
        }
        self.append_atomic(envs)?;
        if let Some(a) = self.attempts.get_mut(&attempt_id) {
            a.state_revision = rev_to;
            a.state = AttemptState::Executing;
            a.workspace_id = Some(ws_id);
            a.initial_base_oid = Some(base_oid.clone());
            a.base_oid = Some(base_oid);
        }
        if let Some(w) = self.work_items.get_mut(&wid) {
            w.state = WorkState::Running;
        }
        Ok((ws_id, ws_path))
    }

    pub fn next_request_id(&mut self) -> RequestId {
        let id = RequestId(self.next_req_id);
        self.next_req_id += 1;
        id
    }

    /// Authenticated human OneShotApproval: mints single-use `ApprovalToken`, atomically consumes
    /// it in `Tx1` alongside `EffectRecord(Intent)`, binds the exact workspace tree/base/policy/lease
    /// proof (F-02), and returns the Attempt strictly to `Executing`.
    pub fn approve_one_shot(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::ApproveOneShot>,
        attempt_id: AttemptId,
        request_id: RequestId,
        expires_at_ms: u64,
        now_ms: u64,
    ) -> Result<EffectId, KernelError> {
        self.ensure_not_interrupted(attempt_id)?;
        let human = self.admit_human(
            &decision,
            &arbiter::ApproveOneShot {
                attempt_id,
                request_id,
                expires_at_ms,
            },
        )?;
        let (wid, target_ref, rev_from, manifest, ws_id_opt, base_oid_opt, expected_t1_opt) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            if a.state != AttemptState::WaitingHuman {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} not in WaitingHuman",
                    attempt_id.0
                )));
            }
            let m = a
                .pending_manifest
                .clone()
                .ok_or_else(|| KernelError::InvalidState("no pending manifest".to_string()))?;
            if m.request_id != request_id {
                return Err(KernelError::InvalidState("request_id mismatch".to_string()));
            }
            let w = self.work_items.get(&a.work_item_id).unwrap();
            (
                w.id,
                w.target_ref.clone(),
                a.state_revision,
                m,
                a.workspace_id,
                a.base_oid.clone(),
                a.pending_approval_tree_oid.clone(),
            )
        };

        self.recheck_before_approval(&manifest, now_ms)?;

        // F-02 TOCTOU check: verify live working tree STILL equals manifest T1 captured at request_action!
        // NEVER silently rebind to a mutated T2!
        let expected_t1 = expected_t1_opt.unwrap_or_else(|| manifest.tree_oid.clone());
        if let Some(ws_path) = ws_id_opt.and_then(|wid_ws| self.workspaces.path(wid_ws)) {
            let current_tree = compute_working_tree_oid(ws_path)?;
            if current_tree != expected_t1 {
                if let Some(a) = self.attempts.get_mut(&attempt_id) {
                    a.pending_manifest = None;
                    a.pending_approval_tree_oid = None;
                    a.approved_protected_proof = None;
                }
                return Err(KernelError::InvalidState(
                    "TOCTOU: working tree changed since approval request".to_string(),
                ));
            }
        }

        let card = self.build_card(&manifest, now_ms)?;
        if !card.offered_tiers.contains(&ApprovalTier::Once) {
            return Err(KernelError::TierNotOffered(ApprovalTier::Once));
        }
        let approver = decision.user().0.clone();
        let token_id = TokenId(self.next_token_id);
        self.next_token_id += 1;
        let tok = arbiter::mint_token(decision, token_id, &manifest, expires_at_ms)?;

        let mut e_issue = self.build_envelope(
            human.clone(),
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_from,
            rev_from,
            now_ms,
            KernelDomainEvent::TokenIssued {
                token_id,
                request_id,
                epoch: manifest.attempt_epoch,
                policy_revision: manifest.policy_deps.issued_at_rev,
            },
        );

        let ef = self.new_effect(
            &manifest,
            AuthorizationSource::Token(token_id),
            format!("approved by {approver}"),
        );
        let effect_id = ef.effect_id;
        let rev_to = rev_from + 1;
        let mut e_consume = self.build_envelope(
            human.clone(),
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_from,
            rev_to,
            now_ms,
            KernelDomainEvent::TokenConsumedAndEffectIntent {
                token_id,
                request_id,
                epoch: manifest.attempt_epoch,
                policy_revision: manifest.policy_deps.issued_at_rev,
                effect_id,
                action_class: manifest.action_class,
                target_resource: manifest.target_resource.clone(),
            },
        );
        let mut e_decided = self.build_envelope(
            human.clone(),
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_from,
            rev_to,
            now_ms,
            rule_ops::decided(&card, ApprovalTier::Once),
        );
        // Issue and consumption are one transaction, so a refused token leaves no trace.
        let tx_id = e_issue.seq_id;
        for env in [&mut e_issue, &mut e_consume, &mut e_decided] {
            env.transaction_id = tx_id;
        }
        let envs = [e_issue, e_consume, e_decided];
        self.wal
            .tx1_consume_token_and_record_intent(tok, &manifest, &ef, &envs, now_ms)?;
        for env in envs {
            self.record_already_persisted(env);
        }

        // Bind approved protected paths strictly to verified manifest T1 (NEVER recomputed T2 — F-02).
        let bound_lease_gen = ws_id_opt
            .and_then(|wid_ws| self.workspaces.generation(wid_ws))
            .unwrap_or(manifest.lease_generation);
        let mut norm_paths = BTreeSet::new();
        for p in &manifest.affected_paths {
            let norm = ade_policy::normalize_repo_path(p)
                .unwrap_or_else(|| p.to_ascii_lowercase());
            norm_paths.insert(norm);
        }

        {
            let a = self.attempts.get_mut(&attempt_id).unwrap();
            a.state = AttemptState::Executing;
            a.state_revision = rev_to;
            a.pending_manifest = None;
            a.pending_approval_tree_oid = None;
            a.approved_protected_proof = Some(ApprovedProtectedProof {
                tree_oid: expected_t1,
                base_oid: base_oid_opt,
                policy_deps: manifest.policy_deps,
                lease_generation: bound_lease_gen,
                paths: norm_paths,
            });
        }
        let e_res = self.build_envelope(
            human.clone(),
            Some(target_ref),
            Some(wid),
            Some(attempt_id),
            rev_to,
            rev_to,
            now_ms,
            KernelDomainEvent::AttentionResolved {
                key: AttentionKey::new(
                    AttentionScope::Attempt(attempt_id),
                    AttentionKind::Approval,
                    request_id.0.to_string(),
                ),
                resolution: "approved".to_string(),
            },
        );
        self.emit(e_res)?;
        self.sync_work_item_running(wid, attempt_id, now_ms)?;
        Ok(effect_id)
    }

    pub fn comment_and_reject(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::CommentAndReject>,
        attempt_id: AttemptId,
        request_id: RequestId,
        comment: String,
        fail_attempt: bool,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        self.ensure_not_interrupted(attempt_id)?;
        let human = self.admit_human(
            &decision,
            &arbiter::CommentAndReject {
                attempt_id,
                request_id,
                comment: comment.clone(),
                fail_attempt,
            },
        )?;
        let (wid, target_ref, rev_from, epoch) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            // F-11: Require WaitingHuman state AND exact matching pending request_id.
            if a.state != AttemptState::WaitingHuman {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} must be WaitingHuman to reject approval (is {:?})",
                    attempt_id.0, a.state
                )));
            }
            let pending_req_id = a.pending_manifest.as_ref().map(|m| m.request_id);
            if pending_req_id != Some(request_id) {
                return Err(KernelError::InvalidState(format!(
                    "stale or mismatched approval request_id {} for attempt {} (pending: {:?})",
                    request_id.0, attempt_id.0, pending_req_id
                )));
            }
            let w = self.work_items.get(&a.work_item_id).unwrap();
            (w.id, w.target_ref.clone(), a.state_revision, a.epoch)
        };
        let rev_to = rev_from + 1;
        let next_state = if fail_attempt {
            AttemptState::Failed
        } else {
            AttemptState::Executing
        };
        let e1 = self.build_envelope(
            human.clone(),
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_from,
            rev_to,
            now_ms,
            KernelDomainEvent::AttemptStateChanged {
                from: AttemptState::WaitingHuman,
                to: next_state,
                epoch,
                reason: Some(WaitReason::Approval),
            },
        );
        // F-10: Persist state transition to WAL BEFORE mutating visible Attempt state.
        self.emit(e1)?;
        if let Some(a) = self.attempts.get_mut(&attempt_id) {
            a.pending_manifest = None;
            a.pending_approval_tree_oid = None;
            // Invalidate any prior protected-path approval on rejection (F-02)
            a.approved_protected_proof = None;
            a.state_revision = rev_to;
            a.state = next_state;
        }
        let e2 = self.build_envelope(
            human.clone(),
            Some(target_ref),
            Some(wid),
            Some(attempt_id),
            rev_to,
            rev_to,
            now_ms,
            KernelDomainEvent::AttentionResolved {
                key: AttentionKey::new(
                    AttentionScope::Attempt(attempt_id),
                    AttentionKind::Approval,
                    request_id.0.to_string(),
                ),
                resolution: format!("rejected: {comment}"),
            },
        );
        self.emit(e2)?;
        if fail_attempt {
            self.sync_work_item_waiting_human(wid, attempt_id, now_ms)?;
        } else {
            self.sync_work_item_running(wid, attempt_id, now_ms)?;
        }
        Ok(())
    }

    pub fn steer_attempt(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::SteerAttempt>,
        attempt_id: AttemptId,
        instruction: String,
        now_ms: u64,
    ) -> Result<u64, KernelError> {
        self.ensure_not_interrupted(attempt_id)?;
        let human = self.admit_human(
            &decision,
            &arbiter::SteerAttempt {
                attempt_id,
                instruction: instruction.clone(),
            },
        )?;
        let (wid, target_ref, rev_from, epoch, cmd_seq) = {
            let a = self
                .attempts
                .get_mut(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            a.command_seq += 1;
            let seq = a.command_seq;
            let epoch = a.epoch;
            a.pending_manifest = None;
            a.queued_steers.push((seq, instruction));
            if a.state == AttemptState::WaitingHuman {
                a.state = AttemptState::Executing;
                a.state_revision += 1;
            }
            let w = self.work_items.get(&a.work_item_id).unwrap();
            (w.id, w.target_ref.clone(), a.state_revision, epoch, seq)
        };
        let ev = self.build_envelope(
            human,
            Some(target_ref),
            Some(wid),
            Some(attempt_id),
            rev_from,
            rev_from,
            now_ms,
            KernelDomainEvent::AttemptStateChanged {
                from: AttemptState::WaitingHuman,
                to: AttemptState::Executing,
                epoch,
                reason: None,
            },
        );
        self.emit(ev)?;
        self.sync_work_item_running(wid, attempt_id, now_ms)?;
        Ok(cmd_seq)
    }

    /// Resumes an idle/paused Attempt (`WaitingHuman | Cooldown | Failed`) for a human multi-turn
    /// follow-up inside its existing leased isolated workspace.
    ///
    /// Enforces T1/T2/T4/T6 invariants (F-02, F-09, F-10, F-11):
    /// - Rejects `Integrated`, `Cancelled`, `Verifying`, `Executing`, `Cancelling`, etc.
    /// - Enforces turn & active wall-clock budgets (`turns_used < max_turns`, `active_wall_ms < active_wall_timeout_ms`).
    /// - Rejects if parent `WorkItem` is `Succeeded`, `Cancelled`, `Failed`, `Blocked`, or `IntegrationPending`,
    ///   if any upstream DAG dependency is not `Succeeded`, or if `spec_revision` drifted.
    /// - Requires an active `ExclusiveWorktreeLease` matching a `WorkspaceState::Leased` workspace
    ///   with unchanged generation and verified physical identity.
    /// - Persists WAL events BEFORE mutating visible in-memory state (F-10) and resolves any superseded
    ///   `approval:{attempt_id}:{request_id}` attention item (F-11).
    /// - Reserves the whole turn in the same transaction (B11). A refused turn raises an inbox notice.
    /// - Returns `(workspace_id, workspace_path, session_ref, next_turn_id)`.
    pub fn resume_attempt_for_followup(
        &mut self,
        authority: DecisionAuthority<arbiter::FollowUpAttempt>,
        attempt_id: AttemptId,
        instruction: &str,
        now_ms: u64,
    ) -> Result<(WorkspaceId, PathBuf, Option<SessionRef>, u32), KernelError> {
        self.resume_attempt_for_followup_with_trust(authority, attempt_id, instruction, None, now_ms)
    }

    /// Resumes an attempt for follow-up while monotonically folding any planner-derived memory
    /// trust into `execution_trust` and persisting `AttemptTrustDowngraded` atomically in WAL
    /// (Lean 4 `T4.4-d` / `t4_untrusted_input_blocks_auto_allow`, R1-03).
    pub fn resume_attempt_for_followup_with_trust(
        &mut self,
        authority: DecisionAuthority<arbiter::FollowUpAttempt>,
        attempt_id: AttemptId,
        instruction: &str,
        derived_trust: Option<TrustLevel>,
        now_ms: u64,
    ) -> Result<(WorkspaceId, PathBuf, Option<SessionRef>, u32), KernelError> {
        self.ensure_not_interrupted(attempt_id)?;
        let actor = self.admit_authority(
            &authority,
            &arbiter::FollowUpAttempt {
                attempt_id,
                instruction: instruction.to_string(),
            },
        )?;
        if !matches!(authority, DecisionAuthority::Human(_)) && self.has_open_approval(attempt_id) {
            return Err(KernelError::InvalidState(format!(
                "attempt {} is waiting for a human approval; only a human can supersede it",
                attempt_id.0
            )));
        }
        let (
            wid,
            target_ref,
            ws_id,
            from_state,
            rev_from,
            epoch,
            session_ref,
            next_turn_id,
            superseded_req_id,
            work_was_runnable,
            prev_exec_trust,
        ) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            if !matches!(
                a.state,
                AttemptState::WaitingHuman | AttemptState::Cooldown | AttemptState::Failed
            ) {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} cannot resume for follow-up from state {:?}",
                    attempt_id.0, a.state
                )));
            }
            if a.turns_used >= a.max_turns {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} exhausted turn budget ({}/{})",
                    attempt_id.0, a.turns_used, a.max_turns
                )));
            }
            if a.active_wall_ms >= a.active_wall_timeout_ms {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} exhausted active wall-clock budget ({}ms/{}ms)",
                    attempt_id.0, a.active_wall_ms, a.active_wall_timeout_ms
                )));
            }
            let w = self
                .work_items
                .get(&a.work_item_id)
                .ok_or_else(|| KernelError::NotFound(format!("work item {}", a.work_item_id.0)))?;
            if !matches!(
                w.state,
                WorkState::Runnable | WorkState::Running | WorkState::WaitingHuman
            ) {
                return Err(KernelError::InvalidState(format!(
                    "work item {} is in state {:?} and cannot accept follow-ups",
                    w.id.0, w.state
                )));
            }
            for dep in &w.dependencies {
                let dep_ok = self
                    .work_items
                    .get(dep)
                    .map(|dw| dw.state == WorkState::Succeeded)
                    .unwrap_or(false);
                if !dep_ok {
                    return Err(KernelError::InvalidState(format!(
                        "work item {} dependency {} is not Succeeded",
                        w.id.0, dep.0
                    )));
                }
            }
            if a.spec_revision != w.spec_revision {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} spec_revision {} drifted from work item {} spec_revision {}",
                    attempt_id.0, a.spec_revision, w.id.0, w.spec_revision
                )));
            }
            let ws_id = a.workspace_id.ok_or_else(|| {
                KernelError::InvalidState(format!("attempt {} has no workspace", attempt_id.0))
            })?;
            (
                w.id,
                w.target_ref.clone(),
                ws_id,
                a.state,
                a.state_revision,
                a.epoch,
                a.session_ref.clone(),
                a.turns_used.saturating_add(1),
                a.pending_manifest.as_ref().map(|m| m.request_id),
                w.state == WorkState::Runnable,
                a.execution_trust,
            )
        };
        let next_exec_trust = derived_trust
            .map_or(prev_exec_trust, |dt| TrustLevel::min_trust(prev_exec_trust, dt));

        let lease_gen = {
            let lease = self.active_leases.get(&attempt_id).ok_or_else(|| {
                KernelError::InvalidState(format!(
                    "attempt {} has no active workspace lease (released or quarantined)",
                    attempt_id.0
                ))
            })?;
            if lease.workspace_id() != ws_id {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} lease workspace mismatch",
                    attempt_id.0
                )));
            }
            lease.generation()
        };

        match self.workspaces.state(ws_id) {
            Some(WorkspaceState::Leased) => {}
            Some(other) => {
                return Err(KernelError::InvalidState(format!(
                    "workspace {} is in state {:?} and cannot resume for follow-up",
                    ws_id.0, other
                )));
            }
            None => return Err(KernelError::NotFound(format!("workspace {}", ws_id.0))),
        }
        if self.workspaces.generation(ws_id) != Some(lease_gen) {
            return Err(KernelError::InvalidState(format!(
                "workspace {} lease generation changed (e.g. human takeover active)",
                ws_id.0
            )));
        }
        // F-02: Verify live physical directory identity (dev/ino & containment) before resuming.
        let ws_path = self.workspaces.verify_workspace_identity(ws_id)?;
        let autonomous = !matches!(authority, DecisionAuthority::Human(_));
        let turn_kind = self.attempt_turn_kind(attempt_id);
        let turn_amount = match self.plan_turn(attempt_id, turn_kind, autonomous) {
            Ok(amount) => amount,
            Err(e) => return Err(self.refuse_turn(attempt_id, e, now_ms)),
        };

        let rev_to = rev_from + 1;
        let e_st = self.build_envelope(
            actor.clone(),
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_from,
            rev_to,
            now_ms,
            KernelDomainEvent::AttemptStateChanged {
                from: from_state,
                to: AttemptState::Executing,
                epoch,
                reason: None,
            },
        );
        // F-10 & T4.4-d: Persist state transition and monotone trust downgrade atomically
        // to WAL BEFORE mutating visible Attempt state.
        let mut atomic_events = vec![e_st];
        atomic_events.push(self.reservation_event(
            attempt_id,
            turn_kind,
            autonomous,
            turn_amount,
            now_ms,
        ));
        if next_exec_trust != prev_exec_trust {
            let e_trust = self.build_envelope(
                actor.clone(),
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_to,
                rev_to,
                now_ms,
                KernelDomainEvent::AttemptTrustDowngraded {
                    from: prev_exec_trust,
                    to: next_exec_trust,
                },
            );
            atomic_events.push(e_trust);
        }
        self.append_atomic(atomic_events)?;

        {
            let a = self.attempts.get_mut(&attempt_id).unwrap();
            a.command_seq = a.command_seq.saturating_add(1);
            let cmd_seq = a.command_seq;
            a.queued_steers.push((cmd_seq, instruction.to_string()));
            // Invalidate any stale approval manifest/proof before starting a new editing turn (F-02).
            a.pending_manifest = None;
            a.pending_approval_tree_oid = None;
            a.approved_protected_proof = None;
            a.execution_trust = next_exec_trust;
            a.turn_from_human = !autonomous;
            a.state = AttemptState::Executing;
            a.state_revision = rev_to;
        }

        // F-11: Resolve the superseded approval and review-ready items if they are open.
        let scope = AttentionScope::Attempt(attempt_id);
        let superseded = [
            superseded_req_id.and_then(|r| {
                self.open_attention_key(scope, AttentionKind::Approval, &r.0.to_string())
                    .map(|k| (k, "superseded-by-followup"))
            }),
            self.open_attention_key(scope, AttentionKind::ReviewReady, "")
                .map(|k| (k, "resumed-for-followup")),
        ];
        for (key, resolution) in superseded.into_iter().flatten() {
            let e_res = self.build_envelope(
                actor.clone(),
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_to,
                rev_to,
                now_ms,
                KernelDomainEvent::AttentionResolved {
                    key,
                    resolution: resolution.to_string(),
                },
            );
            self.emit(e_res)?;
        }
        // The new turn also supersedes failed-verify, conflict, and driver-error notices.
        self.resolve_all_open_attentions_for_attempt(attempt_id, "resumed-for-followup", now_ms)?;

        if work_was_runnable || matches!(self.work_items.get(&wid).map(|w| w.state), Some(WorkState::WaitingHuman)) {
            self.sync_work_item_running(wid, attempt_id, now_ms)?;
        }

        Ok((ws_id, ws_path, session_ref, next_turn_id))
    }

    pub fn abort_attempt(
        &mut self,
        authority: DecisionAuthority<arbiter::AbortAttempt>,
        attempt_id: AttemptId,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        self.abort_attempt_with_stop_confirmation(authority, attempt_id, true, now_ms)
    }

    /// Cancels an Attempt. Releases its exclusive workspace lease ONLY if `confirmed_stopped == true`;
    /// otherwise transitions into `Cancelling` and holds the lease conservatively (F-07 / T6).
    pub fn abort_attempt_with_stop_confirmation(
        &mut self,
        authority: DecisionAuthority<arbiter::AbortAttempt>,
        attempt_id: AttemptId,
        confirmed_stopped: bool,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let actor = self.admit_authority(&authority, &arbiter::AbortAttempt { attempt_id })?;
        let target_state = if confirmed_stopped {
            AttemptState::Cancelled
        } else {
            AttemptState::Cancelling
        };
        let (wid, target_ref, from_state, rev_from, epoch) = {
            let a = self
                .attempts
                .get_mut(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            let from_state = a.state;
            let rev_from = a.state_revision;
            let epoch = a.epoch;
            a.pending_manifest = None;
            a.pending_approval_tree_oid = None;
            a.approved_protected_proof = None;
            a.interruption = None;
            a.state = target_state;
            a.state_revision += 1;
            let w = self.work_items.get(&a.work_item_id).unwrap();
            (w.id, w.target_ref.clone(), from_state, rev_from, epoch)
        };
        self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
        if confirmed_stopped {
            if let Some(lease) = self.active_leases.remove(&attempt_id) {
                let _ = self.workspaces.release_to_retained(lease)?;
            }
        }
        // #16: Persist abort transition + ALL unresolved AttentionResolved rows atomically in ONE SQLite tx.
        let mut unresolved_keys: BTreeSet<AttentionKey> =
            self.wal.peek_open_attentions(attempt_id)?.into_iter().collect();
        unresolved_keys.extend(
            self.open_attention_keys()
                .filter(|k| k.scope == AttentionScope::Attempt(attempt_id))
                .cloned(),
        );
        let mut envs = Vec::with_capacity(1 + unresolved_keys.len());
        envs.push(self.build_envelope(
            actor.clone(),
            Some(target_ref),
            Some(wid),
            Some(attempt_id),
            rev_from,
            rev_from + 1,
            now_ms,
            KernelDomainEvent::AttemptStateChanged {
                from: from_state,
                to: target_state,
                epoch,
                reason: None,
            },
        ));
        for key in unresolved_keys {
            envs.push(self.build_envelope(
                actor.clone(),
                None,
                Some(wid),
                Some(attempt_id),
                rev_from + 1,
                rev_from + 1,
                now_ms,
                KernelDomainEvent::AttentionResolved {
                    key,
                    resolution: "aborted".to_string(),
                },
            ));
        }
        if confirmed_stopped {
            envs.extend(self.close_turns_events(attempt_id, now_ms));
        }
        self.wal
            .append_events_and_clear_attentions_atomic(&envs, &[attempt_id.0])?;
        for env in envs {
            self.record_already_persisted(env);
        }

        // If the parent WorkItem has no remaining non-terminal attempts and isn't terminal yet,
        // transition it to Cancelled so Board/Inbox/Badges stay consistent.
        let has_live_attempt = self.attempts.values().any(|a| {
            a.work_item_id == wid
                && matches!(
                    a.state,
                    AttemptState::Queued
                        | AttemptState::Executing
                        | AttemptState::WaitingChildren
                        | AttemptState::WaitingHuman
                        | AttemptState::Cooldown
                        | AttemptState::Verifying
                        | AttemptState::ReadyToMerge
                        | AttemptState::Integrating
                        | AttemptState::Cancelling
                        | AttemptState::Recovering
                )
        });
        if !has_live_attempt {
            let prev_w_state = self.work_items.get(&wid).map(|w| w.state);
            if let Some(prev_state) = prev_w_state {
                if !matches!(
                    prev_state,
                    WorkState::Succeeded | WorkState::Failed | WorkState::Cancelled
                ) {
                    if let Some(w) = self.work_items.get_mut(&wid) {
                        w.state = WorkState::Cancelled;
                    }
                    let e_ws = self.build_envelope(
                        actor.clone(),
                        None,
                        Some(wid),
                        Some(attempt_id),
                        1,
                        2,
                        now_ms,
                        KernelDomainEvent::WorkStateChanged {
                            from: prev_state,
                            to: WorkState::Cancelled,
                            winner_attempt_id: None,
                        },
                    );
                    self.emit(e_ws)?;
                    // #17: Cascade-cancel downstream Blocked / Pending deferred DAG dependents transitively.
                    let mut queue = std::collections::VecDeque::new();
                    queue.push_back(wid);
                    while let Some(cancelled_wid) = queue.pop_front() {
                        let dependents: Vec<WorkItemId> = self
                            .work_items
                            .values()
                            .filter(|w| {
                                w.state == WorkState::Blocked
                                    && w.dependencies.contains(&cancelled_wid)
                            })
                            .map(|w| w.id)
                            .collect();
                        for dep_wid in dependents {
                            let is_deferred_pending = self
                                .work_items
                                .get(&dep_wid)
                                .and_then(|w| w.deferred_phase)
                                == Some(DeferredLaunchPhase::Pending);
                            if is_deferred_pending {
                                let _ = self.wal.cancel_deferred_launch(dep_wid.0);
                            }
                            let dep_tgt = if let Some(dw) = self.work_items.get_mut(&dep_wid) {
                                dw.state = WorkState::Cancelled;
                                if dw.deferred_phase == Some(DeferredLaunchPhase::Pending) {
                                    dw.deferred_phase = Some(DeferredLaunchPhase::Cancelled);
                                }
                                Some(dw.target_ref.clone())
                            } else {
                                None
                            };
                            let e_dep = self.build_envelope(
                                Principal::Kernel,
                                dep_tgt,
                                Some(dep_wid),
                                None,
                                1,
                                2,
                                now_ms,
                                KernelDomainEvent::WorkStateChanged {
                                    from: WorkState::Blocked,
                                    to: WorkState::Cancelled,
                                    winner_attempt_id: None,
                                },
                            );
                            self.emit(e_dep)?;
                            queue.push_back(dep_wid);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Human reconciliation of an `Unknown` effect, attributed to the human and linked to the
    /// attempt that originally requested the effect.
    pub fn resolve_unknown_effect(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::ResolveUnknownEffect>,
        effect_id: EffectId,
        mark_committed: bool,
        receipt_id: &str,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let human = self.admit_human(
            &decision,
            &arbiter::ResolveUnknownEffect {
                effect_id,
                mark_committed,
                receipt_id: receipt_id.to_string(),
            },
        )?;
        let from = self.wal.get_effect_phase(effect_id)?;
        if from != EffectPhase::Unknown {
            return Err(KernelError::EffectNotDispatchable(effect_id.0, from));
        }
        let to = if mark_committed {
            EffectPhase::Committed
        } else {
            EffectPhase::FailedProven
        };
        let attempt_id = self.wal.get_effect_attempt(effect_id)?;
        let (wid, target_ref, rev) = match self.attempts.get(&attempt_id) {
            Some(a) => (
                Some(a.work_item_id),
                self.work_items
                    .get(&a.work_item_id)
                    .map(|w| w.target_ref.clone()),
                a.state_revision,
            ),
            None => (None, None, 0),
        };
        let env = self.build_envelope(
            human,
            target_ref,
            wid,
            Some(attempt_id),
            rev,
            rev,
            now_ms,
            KernelDomainEvent::EffectPhaseChanged {
                effect_id,
                from,
                to,
                detail: receipt_id.to_string(),
            },
        );
        self.wal
            .tx3_finalize_effect(effect_id, from, to, receipt_id, &env)?;
        self.record_already_persisted(env);
        Ok(())
    }

    /// Leases a workspace to the authenticated human who sent the command.
    pub fn take_over_workspace(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::TakeOverWorkspace>,
        workspace_id: WorkspaceId,
    ) -> Result<String, KernelError> {
        self.admit_human(&decision, &arbiter::TakeOverWorkspace { workspace_id })?;
        Ok(self
            .workspaces
            .human_takeover(workspace_id, decision.into_lease_holder())?)
    }

    pub fn return_workspace(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::ReturnWorkspace>,
        workspace_id: WorkspaceId,
    ) -> Result<ade_workspace::HumanEditRecord, KernelError> {
        self.admit_human(&decision, &arbiter::ReturnWorkspace { workspace_id })?;
        Ok(self.workspaces.human_return(workspace_id)?)
    }

    fn has_valid_protected_approval(
        &self,
        attempt_id: AttemptId,
        tree_oid: &str,
        base_oid: &str,
        protected_hits: &[String],
    ) -> bool {
        if protected_hits.is_empty() {
            return true;
        }
        let Some(a) = self.attempts.get(&attempt_id) else {
            return false;
        };
        let Some(ref proof) = a.approved_protected_proof else {
            return false;
        };
        let cur_lease_gen = a
            .workspace_id
            .and_then(|ws| self.workspaces.generation(ws))
            .unwrap_or(0);
        if proof.tree_oid != tree_oid
            || proof.base_oid.as_deref() != Some(base_oid)
            || !self.action_deps_valid(attempt_id, &proof.policy_deps)
            || proof.lease_generation != cur_lease_gen
        {
            return false;
        }
        protected_hits.iter().all(|p| {
            let norm = ade_policy::normalize_repo_path(p)
                .unwrap_or_else(|| p.to_ascii_lowercase());
            proof.paths.contains(&norm)
        })
    }

    fn evaluate_candidate_tamper_and_protected(
        &self,
        attempt_id: AttemptId,
        base_oid: &str,
        tree_oid: &str,
        changed_paths: &[String],
        diff_text: &str,
    ) -> (Vec<String>, Vec<String>) {
        let protected_hits =
            ade_policy::find_protected_paths(changed_paths, self.policy.protected_paths());
        let mut reasons = Vec::new();
        let approved_exact =
            self.has_valid_protected_approval(attempt_id, tree_oid, base_oid, &protected_hits);

        if !protected_hits.is_empty() && !approved_exact {
            reasons.push(format!(
                "unapproved or modified protected path(s): {}",
                protected_hits.join(", ")
            ));
        }

        let paths_for_recipe_check: Vec<String> = if approved_exact {
            changed_paths
                .iter()
                .filter(|p| !protected_hits.contains(*p))
                .cloned()
                .collect()
        } else {
            changed_paths.to_vec()
        };
        let report = inspect_anti_tampering(
            diff_text,
            &paths_for_recipe_check,
            self.policy.protected_paths(),
            None,
            None,
        );
        reasons.extend(report.reasons);
        (protected_hits, reasons)
    }

    pub(crate) fn control_plane_denied_read_paths(&self) -> Vec<PathBuf> {
        vec![
            self.state_dir.clone(),
            self.authoritative_repo.clone(),
            self.workspaces_dir.clone(),
        ]
    }

    /// Stage 1 of lock-free verification (F-02, F-03, F-04, F-18):
    /// Fetches/validates candidate, checks exact protected-path approval & A6 diff rules,
    /// acquires a heavy permit, transitions `Executing -> Verifying`, and returns a frozen
    /// `PreparedVerification` that executes outside the `Kernel` mutex.
    ///
    /// Returns [`KernelError::NoCodeChanges`] before any state change when the candidate diff is
    /// empty.
    pub fn prepare_candidate_verification(
        &mut self,
        attempt_id: AttemptId,
        recipe: &VerificationRecipe,
        now_ms: u64,
    ) -> Result<PrepareVerifyResult, KernelError> {
        self.ensure_not_interrupted(attempt_id)?;
        let stale = self.wal.peek_open_attentions(attempt_id)?;
        let log_len = self.event_log.len();
        let res = self.prepare_candidate_verification_inner(attempt_id, recipe, now_ms)?;
        if matches!(res, PrepareVerifyResult::Blocked(_)) {
            self.settle_unmerged_verification(attempt_id, &stale, log_len, now_ms)?;
        }
        Ok(res)
    }

    /// Borrows a non-merge heavy permit for pre-handoff verification without changing AttemptState.
    pub(crate) fn acquire_preflight_permit(
        &mut self,
        attempt_id: AttemptId,
    ) -> Result<u64, KernelError> {
        self.permits.acquire(attempt_id, false)
    }

    /// Runs after a verification that did not merge: closes the attention items it superseded
    /// (keeping any it raised itself) and moves the WorkItem out of `Running`.
    fn settle_unmerged_verification(
        &mut self,
        attempt_id: AttemptId,
        stale_keys: &[AttentionKey],
        log_len_before: usize,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let Some((wid, rev)) = self
            .attempts
            .get(&attempt_id)
            .filter(|a| matches!(a.state, AttemptState::WaitingHuman | AttemptState::Failed))
            .map(|a| (a.work_item_id, a.state_revision))
        else {
            return Ok(());
        };
        let raised_since: BTreeSet<AttentionKey> = self.event_log[log_len_before..]
            .iter()
            .filter_map(|ev| match &ev.payload {
                KernelDomainEvent::AttentionRaised { attention }
                    if attention.attempt_id == Some(attempt_id) =>
                {
                    Some(attention.key.clone())
                }
                _ => None,
            })
            .collect();
        let target_ref = self.work_items.get(&wid).map(|w| w.target_ref.clone());
        for key in stale_keys.iter().filter(|k| !raised_since.contains(*k)) {
            let ev = self.build_envelope(
                Principal::Kernel,
                target_ref.clone(),
                Some(wid),
                Some(attempt_id),
                rev,
                rev,
                now_ms,
                KernelDomainEvent::AttentionResolved {
                    key: key.clone(),
                    resolution: "superseded-by-verification".to_string(),
                },
            );
            self.emit(ev)?;
        }
        self.sync_work_item_waiting_human(wid, attempt_id, now_ms)
    }

    fn prepare_candidate_verification_inner(
        &mut self,
        attempt_id: AttemptId,
        recipe: &VerificationRecipe,
        now_ms: u64,
    ) -> Result<PrepareVerifyResult, KernelError> {
        let (
            wid,
            target_ref,
            ws_id,
            initial_base_oid,
            cur_base_oid,
            cur_cand_oid,
            cur_tree_oid,
            from_state,
            rev_from,
            epoch,
        ) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            if a.parent_attempt_id.is_some() {
                return Err(KernelError::InvalidState(format!(
                    "child worker attempt {} cannot enter verification or merge pipeline",
                    attempt_id.0
                )));
            }
            let can_verify = a.state == AttemptState::Executing
                || (a.state == AttemptState::WaitingHuman && a.pending_manifest.is_none());
            if !can_verify {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} must be Executing (or WaitingHuman without pending approval) to verify (is {:?})",
                    attempt_id.0, a.state
                )));
            }
            let ws_id = a
                .workspace_id
                .ok_or_else(|| KernelError::InvalidState("attempt has no workspace".to_string()))?;
            let base_oid = a
                .base_oid
                .clone()
                .ok_or_else(|| KernelError::InvalidState("attempt has no base_oid".to_string()))?;
            let init_base = a
                .initial_base_oid
                .clone()
                .unwrap_or_else(|| base_oid.clone());
            let w = self.work_items.get(&a.work_item_id).unwrap();
            (
                w.id,
                w.target_ref.clone(),
                ws_id,
                init_base,
                base_oid,
                a.candidate_oid.clone(),
                a.candidate_tree_oid.clone(),
                a.state,
                a.state_revision,
                a.epoch,
            )
        };

        // F-06: Refuse verification on quarantined or invalid-state workspaces (e.g. after WAL replay).
        match self.workspaces.state(ws_id) {
            Some(WorkspaceState::Leased | WorkspaceState::Retained) => {}
            Some(other) => {
                return Err(KernelError::InvalidState(format!(
                    "workspace {} is in state {:?} and cannot be verified until reconciled",
                    ws_id.0, other
                )));
            }
            None => return Err(KernelError::NotFound(format!("workspace {}", ws_id.0))),
        }

        let ws_path = self
            .workspaces
            .path(ws_id)
            .ok_or_else(|| KernelError::NotFound(format!("workspace {}", ws_id.0)))?
            .to_path_buf();
        verify_no_untrusted_local_git_config(&ws_path)?;

        // F-03 recovery consistency: if a previous CAS re-merge created a valid candidate `(H, M)`
        // in private_integration (where base advanced beyond initial_base_oid), preserve `(H, M)`
        // instead of re-fetching stale workspace `(H, C)` which would drop concurrent commits!
        let (base_oid, head_oid, tree_oid, changed_paths, diff_text) = if cur_base_oid
            != initial_base_oid
        {
            if let (Some(cand_oid), Some(cand_tree)) = (cur_cand_oid, cur_tree_oid) {
                if self.private_integration.is_ancestor(&cur_base_oid, &cand_oid) {
                    let (changed, diff) = self
                        .private_integration
                        .changed_paths_and_diff(&cur_base_oid, &cand_oid)?;
                    (cur_base_oid, cand_oid, cand_tree, changed, diff)
                } else {
                    let branch = format!("ade/attempt-{}", attempt_id.0);
                    let fetched = self.private_integration.fetch_candidate(
                        &ws_path,
                        &branch,
                        &initial_base_oid,
                        &format!("attempt-{}", attempt_id.0),
                    )?;
                    (
                        fetched.base_oid,
                        fetched.head_oid,
                        fetched.tree_oid,
                        fetched.changed_paths,
                        fetched.diff_text,
                    )
                }
            } else {
                let branch = format!("ade/attempt-{}", attempt_id.0);
                let fetched = self.private_integration.fetch_candidate(
                    &ws_path,
                    &branch,
                    &initial_base_oid,
                    &format!("attempt-{}", attempt_id.0),
                )?;
                (
                    fetched.base_oid,
                    fetched.head_oid,
                    fetched.tree_oid,
                    fetched.changed_paths,
                    fetched.diff_text,
                )
            }
        } else {
            let branch = format!("ade/attempt-{}", attempt_id.0);
            let fetched = self.private_integration.fetch_candidate(
                &ws_path,
                &branch,
                &initial_base_oid,
                &format!("attempt-{}", attempt_id.0),
            )?;
            (
                fetched.base_oid,
                fetched.head_oid,
                fetched.tree_oid,
                fetched.changed_paths,
                fetched.diff_text,
            )
        };

        if changed_paths.is_empty() {
            return Err(KernelError::NoCodeChanges(attempt_id.0));
        }

        let (protected_hits, pre_tamper_reasons) = self.evaluate_candidate_tamper_and_protected(
            attempt_id,
            &base_oid,
            &tree_oid,
            &changed_paths,
            &diff_text,
        );
        let safe_diff = sanitize_diff_for_event(&diff_text);

        if let Some(a) = self.attempts.get_mut(&attempt_id) {
            a.base_oid = Some(base_oid.clone());
            a.candidate_oid = Some(head_oid.clone());
            a.candidate_tree_oid = Some(tree_oid.clone());
            a.last_diff_summary = Some(safe_diff.clone());
        }

        let e_diff = self.build_envelope(
            Principal::Kernel,
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_from,
            rev_from,
            now_ms,
            KernelDomainEvent::DiffUpdated {
                base_oid: base_oid.clone(),
                candidate_oid: head_oid.clone(),
                changed_paths: changed_paths.clone(),
                protected_paths: protected_hits.clone(),
                diff_summary: safe_diff,
            },
        );
        self.emit(e_diff)?;

        // Pre-execution A6 / unapproved protected-path block (F-02): refuse before running/merging!
        if !pre_tamper_reasons.is_empty() {
            let reason_text = pre_tamper_reasons.join("; ");
            let rev_tamper = rev_from + 1;
            {
                let a = self.attempts.get_mut(&attempt_id).unwrap();
                a.state = AttemptState::WaitingHuman;
                a.state_revision = rev_tamper;
            }
            let ver_id = format!("ver-{}", self.next_verify_id);
            self.next_verify_id += 1;
            let e_vdone = self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_from,
                rev_tamper,
                now_ms,
                KernelDomainEvent::VerificationCompleted {
                    verification_id: ver_id,
                    base_oid,
                    candidate_oid: head_oid,
                    tree_oid,
                    outcome: VerifyOutcome::Invalidated,
                    policy_revision: self.policy.revision(),
                    env_id: "pre-check".to_string(),
                    evidence_ref: format!("anti-tamper/protected-path blocked: {reason_text}"),
                },
            );
            self.emit(e_vdone)?;
            let e_st = self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_from,
                rev_tamper,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: from_state,
                    to: AttemptState::WaitingHuman,
                    epoch,
                    reason: Some(WaitReason::Approval),
                },
            );
            self.emit(e_st)?;
            let e_att = self.build_envelope(
                Principal::Kernel,
                Some(target_ref),
                Some(wid),
                Some(attempt_id),
                rev_tamper,
                rev_tamper,
                now_ms,
                KernelDomainEvent::AttentionRaised {
                    attention: AttentionRequired {
                        key: self.attention_key(
                            AttentionScope::Attempt(attempt_id),
                            AttentionKind::AntiTamper,
                            "",
                        ),
                        dedupe_key: format!("anti-tamper:{}", attempt_id.0),
                        reason: WaitReason::Approval,
                        blocking: true,
                        work_item_id: Some(wid),
                        attempt_id: Some(attempt_id),
                        request_id: None,
                        summary: format!("Anti-tamper/protected-path gate blocked merge: {reason_text}"),
                        manifest_digest_hex: None,
                        protected_paths: protected_hits,
                    },
                },
            );
            self.emit(e_att)?;
            return Ok(PrepareVerifyResult::Blocked(VerifyOutcome::Invalidated));
        }

        self.sync_default_branch();
        let policy_deps = self.candidate_policy_deps(&target_ref)?;
        let permit_id = self.permits.acquire(attempt_id, true)?;
        let rev_ver = rev_from + 1;
        {
            let a = self.attempts.get_mut(&attempt_id).unwrap();
            a.state = AttemptState::Verifying;
            a.state_revision = rev_ver;
        }
        let e_sub = self.build_envelope(
            Principal::Kernel,
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_from,
            rev_ver,
            now_ms,
            KernelDomainEvent::AttemptStateChanged {
                from: from_state,
                to: AttemptState::Verifying,
                epoch,
                reason: None,
            },
        );
        self.emit(e_sub)?;
        self.sync_work_item_running(wid, attempt_id, now_ms)?;

        let verification_id = format!("ver-{}", self.next_verify_id);
        self.next_verify_id += 1;
        let mut isolated_recipe = recipe.clone();
        let mut denied = self.control_plane_denied_read_paths();
        denied.extend(isolated_recipe.denied_read_paths.iter().cloned());
        isolated_recipe.denied_read_paths = denied;

        Ok(PrepareVerifyResult::Ready(Box::new(PreparedVerification {
            attempt_id,
            work_item_id: wid,
            target_ref,
            epoch,
            base_oid,
            head_oid,
            tree_oid,
            changed_paths,
            protected_hits,
            pre_tamper_reasons,
            permit_id,
            verification_id,
            policy_deps,
            private_integration_path: self.private_integration.path().to_path_buf(),
            repo_id: self.repo_id,
            recipe: isolated_recipe,
            rev_ver,
        })))
    }

    /// Stage 2 of lock-free verification (F-18, F-21): executes external sandboxed verification
    /// WITHOUT holding any lock on `Kernel`. Consumes `PreparedVerification` by value (move)
    /// so a single heavy permit can NEVER launch concurrent verification subprocesses.
    pub async fn execute_prepared_verification(
        prepared: PreparedVerification,
        sandbox: &dyn SandboxProvider,
    ) -> Result<(PreparedVerification, VerificationExecutionResult), KernelError> {
        let vres = execute_sandboxed_verification_without_permit(
            prepared.binding(),
            &prepared.private_integration_path,
            &prepared.recipe,
            sandbox,
            prepared.verification_id.clone(),
        )
        .await?;
        Ok((prepared, vres))
    }

    /// Stage 3 of lock-free verification (F-03, F-07, F-12, F-14, F-18, F-20):
    /// Releases heavy permit, validates `(state == Verifying, epoch, state_revision)` against
    /// concurrent `Abort`/state mutations (F-20), persists `MergeCasCommitted` BEFORE downstream
    /// state changes, and transitions racing Best-of-N siblings to `Cancelling` holding their leases
    /// until the caller confirms physical driver stop via `complete_sibling_cancellation` (F-07).
    pub fn finalize_prepared_verification(
        &mut self,
        prepared: PreparedVerification,
        vres: VerificationExecutionResult,
        env_tier: SandboxTier,
        now_ms: u64,
    ) -> Result<FinalizeVerifyStep, KernelError> {
        self.finalize_prepared_verification_inner(
            prepared,
            vres,
            env_tier,
            false,
            now_ms,
            None,
            (ActorStamp::from(Principal::Kernel), MergeAuthorization::Unattributed),
        )
    }

    /// Variant of [`Self::finalize_prepared_verification`] that re-checks an external
    /// `shutting_down` gate immediately before `commit_head` so a stalled verification task
    /// cannot advance authoritative HEAD after shutdown begins (F-01).
    pub fn finalize_prepared_verification_with_shutdown(
        &mut self,
        prepared: PreparedVerification,
        vres: VerificationExecutionResult,
        env_tier: SandboxTier,
        now_ms: u64,
        shutting_down: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<FinalizeVerifyStep, KernelError> {
        self.finalize_prepared_verification_inner(
            prepared,
            vres,
            env_tier,
            false,
            now_ms,
            shutting_down,
            (ActorStamp::from(Principal::Kernel), MergeAuthorization::Unattributed),
        )
    }

    /// Variant of [`Self::finalize_prepared_verification_with_shutdown`] that records the
    /// authenticated human `VerifyMerge` command on the durable merge intent and receipt.
    pub fn finalize_prepared_verification_with_human(
        &mut self,
        prepared: PreparedVerification,
        vres: VerificationExecutionResult,
        env_tier: SandboxTier,
        now_ms: u64,
        shutting_down: Option<&std::sync::atomic::AtomicBool>,
        decision: &AuthenticatedHumanDecision<arbiter::VerifyMerge>,
    ) -> Result<FinalizeVerifyStep, KernelError> {
        let actor = ActorStamp {
            principal: Principal::Human(decision.user().0.clone()),
            command_id: Some(decision.command_id()),
            auth_method: Some(decision.auth_method()),
        };
        let auth = MergeAuthorization::Human {
            command_id: decision.command_id(),
        };
        self.finalize_prepared_verification_inner(
            prepared,
            vres,
            env_tier,
            false,
            now_ms,
            shutting_down,
            (actor, auth),
        )
    }

    /// Aborts a `PreparedVerification` before `commit_head` / `MergeCasCommitted` when server
    /// shutdown or quarantine intervenes (F-01), releasing its heavy permit and transitioning
    /// the attempt back from `Verifying` to `WaitingHuman` if still at the expected revision.
    pub fn abort_prepared_verification_on_shutdown(
        &mut self,
        prepared: PreparedVerification,
        confirmed_stopped: bool,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        self.abort_prepared_verification(prepared, confirmed_stopped, now_ms)
    }

    /// Drops a verification without a usable result and hands the attempt back to a human.
    fn abort_prepared_verification(
        &mut self,
        prepared: PreparedVerification,
        confirmed_stopped: bool,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        self.permits.finalize(prepared.permit_id, confirmed_stopped);
        self.merge_queue
            .remove(&self.repo_id, &prepared.target_ref, prepared.attempt_id);
        let still_valid = self
            .attempts
            .get(&prepared.attempt_id)
            .map(|a| {
                a.state == AttemptState::Verifying
                    && a.epoch == prepared.epoch
                    && a.state_revision == prepared.rev_ver
            })
            .unwrap_or(false);
        if still_valid {
            let next_rev = prepared.rev_ver + 1;
            if let Some(a) = self.attempts.get_mut(&prepared.attempt_id) {
                a.state = AttemptState::WaitingHuman;
                a.state_revision = next_rev;
            }
            let e_st = self.build_envelope(
                Principal::Kernel,
                Some(prepared.target_ref),
                Some(prepared.work_item_id),
                Some(prepared.attempt_id),
                prepared.rev_ver,
                next_rev,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: AttemptState::Verifying,
                    to: AttemptState::WaitingHuman,
                    epoch: prepared.epoch,
                    reason: Some(WaitReason::FlakyOrInfra),
                },
            );
            let _ = self.emit(e_st);
            let _ = self.sync_work_item_waiting_human(
                prepared.work_item_id,
                prepared.attempt_id,
                now_ms,
            );
        }
        Ok(())
    }

    /// Completes cancellation of a Best-of-N sibling Attempt after its physical driver process
    /// is confirmed stopped (F-07). Releases the sibling's exclusive lease ONLY if `confirmed_stopped == true`.
    pub fn complete_sibling_cancellation(
        &mut self,
        sibling_id: AttemptId,
        confirmed_stopped: bool,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        if !confirmed_stopped {
            return Ok(());
        }
        let (wid, target_ref, prev_state, sib_epoch, sib_rev) = {
            let Some(a) = self.attempts.get_mut(&sibling_id) else {
                return Ok(());
            };
            if a.state != AttemptState::Cancelling {
                return Ok(());
            }
            let prev = a.state;
            let rev = a.state_revision;
            let epoch = a.epoch;
            a.state = AttemptState::Cancelled;
            a.state_revision = rev + 1;
            let w = self.work_items.get(&a.work_item_id).unwrap();
            (w.id, w.target_ref.clone(), prev, epoch, rev)
        };
        self.merge_queue.remove(&self.repo_id, &target_ref, sibling_id);
        if let Some(sib_lease) = self.active_leases.remove(&sibling_id) {
            let _ = self.workspaces.release_to_retained(sib_lease)?;
        }
        let e_sib = self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(wid),
            Some(sibling_id),
            sib_rev,
            sib_rev + 1,
            now_ms,
            KernelDomainEvent::AttemptStateChanged {
                from: prev_state,
                to: AttemptState::Cancelled,
                epoch: sib_epoch,
                reason: None,
            },
        );
        self.emit(e_sib)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize_prepared_verification_inner(
        &mut self,
        prepared: PreparedVerification,
        vres: VerificationExecutionResult,
        env_tier: SandboxTier,
        release_sibling_leases_immediately: bool,
        now_ms: u64,
        shutting_down: Option<&std::sync::atomic::AtomicBool>,
        merge_auth: (ActorStamp, MergeAuthorization),
    ) -> Result<FinalizeVerifyStep, KernelError> {
        let attempt_id = prepared.attempt_id;
        let stale = self
            .wal
            .peek_open_attentions(attempt_id)
            .unwrap_or_default();
        let log_len = self.event_log.len();
        let step = self.apply_verification_result(
            prepared,
            vres,
            env_tier,
            release_sibling_leases_immediately,
            now_ms,
            shutting_down,
            merge_auth,
        );
        match &step {
            Ok(FinalizeVerifyStep::Completed(VerifyOutcome::Passed))
            | Ok(FinalizeVerifyStep::NeedsReverify(_)) => {}
            Ok(FinalizeVerifyStep::Completed(_)) => {
                self.settle_unmerged_verification(attempt_id, &stale, log_len, now_ms)?;
            }
            Err(_) => {
                // Keep the original error; settling is best effort when the WAL itself failed.
                let _ = self.settle_unmerged_verification(attempt_id, &stale, log_len, now_ms);
            }
        }
        step
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_verification_result(
        &mut self,
        prepared: PreparedVerification,
        mut vres: VerificationExecutionResult,
        env_tier: SandboxTier,
        release_sibling_leases_immediately: bool,
        now_ms: u64,
        shutting_down: Option<&std::sync::atomic::AtomicBool>,
        merge_auth: (ActorStamp, MergeAuthorization),
    ) -> Result<FinalizeVerifyStep, KernelError> {
        let (merge_actor, authorization_source) = merge_auth;
        // R20: the result must come from this very candidate. Whether the processes behind a
        // foreign result stopped says nothing about this permit, so it stays held as Unknown.
        if vres.verification_id != prepared.verification_id
            || vres
                .verified
                .as_ref()
                .is_some_and(|p| *p.binding() != prepared.binding())
        {
            let rejected = KernelError::VerificationRejected(format!(
                "verification result {} does not belong to candidate of attempt {}",
                vres.verification_id, prepared.attempt_id.0
            ));
            self.abort_prepared_verification(prepared, false, now_ms)?;
            return Err(rejected);
        }
        self.permits.finalize(prepared.permit_id, vres.confirmed_stopped);
        vres.anti_tamper_reasons.extend(prepared.pre_tamper_reasons);

        let attempt_id = prepared.attempt_id;
        let wid = prepared.work_item_id;
        let target_ref = prepared.target_ref;
        let epoch = prepared.epoch;
        let rev_ver = prepared.rev_ver;

        // F-20 optimistic concurrency guard: if Attempt left Verifying or epoch/state_revision moved
        // while external verification ran unlocked (e.g. concurrent Abort), abort finalization cleanly!
        let still_valid = self
            .attempts
            .get(&attempt_id)
            .map(|a| {
                a.state == AttemptState::Verifying
                    && a.epoch == epoch
                    && a.state_revision == rev_ver
            })
            .unwrap_or(false);
        if !still_valid {
            self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
            return Err(KernelError::InvalidState(format!(
                "verification invalidated by state change for attempt {}",
                attempt_id.0
            )));
        }

        // Unified anti-tamper gate for BOTH initial verify AND CAS reverify (F-03)
        if !vres.anti_tamper_reasons.is_empty() {
            self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
            let reason_text = vres.anti_tamper_reasons.join("; ");
            let rev_tamper = rev_ver + 1;
            if let Some(a) = self.attempts.get_mut(&attempt_id) {
                a.state = AttemptState::WaitingHuman;
                a.state_revision = rev_tamper;
            }
            let e_vdone = self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_ver,
                rev_tamper,
                now_ms,
                KernelDomainEvent::VerificationCompleted {
                    verification_id: prepared.verification_id,
                    base_oid: prepared.base_oid,
                    candidate_oid: prepared.head_oid,
                    tree_oid: prepared.tree_oid,
                    outcome: VerifyOutcome::Invalidated,
                    policy_revision: self.policy.revision(),
                    env_id: format!("{env_tier:?}"),
                    evidence_ref: format!("anti-tamper blocked: {reason_text}"),
                },
            );
            self.emit(e_vdone)?;
            let e_st = self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_ver,
                rev_tamper,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: AttemptState::Verifying,
                    to: AttemptState::WaitingHuman,
                    epoch,
                    reason: Some(WaitReason::Approval),
                },
            );
            self.emit(e_st)?;
            let e_att = self.build_envelope(
                Principal::Kernel,
                Some(target_ref),
                Some(wid),
                Some(attempt_id),
                rev_tamper,
                rev_tamper,
                now_ms,
                KernelDomainEvent::AttentionRaised {
                    attention: AttentionRequired {
                        key: self.attention_key(
                            AttentionScope::Attempt(attempt_id),
                            AttentionKind::AntiTamper,
                            "",
                        ),
                        dedupe_key: format!("anti-tamper:{}", attempt_id.0),
                        reason: WaitReason::Approval,
                        blocking: true,
                        work_item_id: Some(wid),
                        attempt_id: Some(attempt_id),
                        request_id: None,
                        summary: format!("Anti-tamper gate blocked merge: {reason_text}"),
                        manifest_digest_hex: None,
                        protected_paths: prepared.protected_hits,
                    },
                },
            );
            self.emit(e_att)?;
            self.sync_work_item_waiting_human(wid, attempt_id, now_ms)?;
            return Ok(FinalizeVerifyStep::Completed(VerifyOutcome::Invalidated));
        }

        let raw_outcome: VerifyOutcome = vres.outcome.into();
        let effective_outcome = if vres.verified.is_none() && raw_outcome == VerifyOutcome::Passed {
            // Never emit or return Passed without a valid VerifiedCandidate credential (F-03)
            VerifyOutcome::Invalidated
        } else {
            raw_outcome
        };

        let rev_after_ver = rev_ver + 1;
        let e_vdone = self.build_envelope(
            Principal::Kernel,
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_ver,
            rev_after_ver,
            now_ms,
            KernelDomainEvent::VerificationCompleted {
                verification_id: prepared.verification_id,
                base_oid: prepared.base_oid.clone(),
                candidate_oid: prepared.head_oid.clone(),
                tree_oid: prepared.tree_oid.clone(),
                outcome: effective_outcome,
                policy_revision: self.policy.revision(),
                env_id: format!("{env_tier:?}"),
                evidence_ref: vres.evidence_summary.clone(),
            },
        );
        self.emit(e_vdone)?;

        let Some(proof) = vres.verified else {
            self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
            let target_state = match effective_outcome {
                VerifyOutcome::Flaky | VerifyOutcome::InfraError | VerifyOutcome::Invalidated => {
                    AttemptState::WaitingHuman
                }
                _ => AttemptState::Failed,
            };
            let e_st = self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_ver,
                rev_after_ver,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: AttemptState::Verifying,
                    to: target_state,
                    epoch,
                    reason: if target_state == AttemptState::WaitingHuman {
                        Some(WaitReason::FlakyOrInfra)
                    } else {
                        None
                    },
                },
            );
            if target_state == AttemptState::Failed {
                // T9.5: Commit AttemptState::Failed AND clear all open attentions in ONE atomic
                // WAL transaction so a crash between them can never leave an orphan attention.
                let mut batch_envs = vec![e_st];
                for key in self.wal.peek_open_attentions(attempt_id)? {
                    batch_envs.push(self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(wid),
                        Some(attempt_id),
                        rev_after_ver,
                        rev_after_ver,
                        now_ms,
                        KernelDomainEvent::AttentionResolved {
                            key,
                            resolution: "verify-failed".to_string(),
                        },
                    ));
                }
                self.wal
                    .append_events_and_clear_attentions_atomic(&batch_envs, &[attempt_id.0])?;
                for env in batch_envs {
                    self.record_already_persisted(env);
                }
                if let Some(a) = self.attempts.get_mut(&attempt_id) {
                    a.state = target_state;
                    a.state_revision = rev_after_ver;
                }
            } else {
                if let Some(a) = self.attempts.get_mut(&attempt_id) {
                    a.state = target_state;
                    a.state_revision = rev_after_ver;
                }
                self.emit(e_st)?;
                let e_att = self.build_envelope(
                    Principal::Kernel,
                    Some(target_ref),
                    Some(wid),
                    Some(attempt_id),
                    rev_after_ver,
                    rev_after_ver,
                    now_ms,
                    KernelDomainEvent::AttentionRaised {
                        attention: AttentionRequired {
                            key: self.attention_key(
                                AttentionScope::Attempt(attempt_id),
                                AttentionKind::FlakyOrInfra,
                                "",
                            ),
                            dedupe_key: format!("flaky-or-infra:{}", attempt_id.0),
                            reason: WaitReason::FlakyOrInfra,
                            blocking: true,
                            work_item_id: Some(wid),
                            attempt_id: Some(attempt_id),
                            request_id: None,
                            summary: format!(
                                "Verification ended with {effective_outcome:?}: {}",
                                bound_attention_note(&vres.evidence_summary)
                            ),
                            manifest_digest_hex: None,
                            protected_paths: Vec::new(),
                        },
                    },
                );
                self.emit(e_att)?;
            }
            return Ok(FinalizeVerifyStep::Completed(effective_outcome));
        };

        // F-01: Final shared shutdown gate immediately before transitioning ReadyToMerge /
        // calling commit_head so a verification task that stalled on WAL/Git cannot advance HEAD
        // after shutdown starts.
        if shutting_down
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire))
        {
            self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
            let rev_abort = rev_after_ver + 1;
            if let Some(a) = self.attempts.get_mut(&attempt_id) {
                a.state = AttemptState::WaitingHuman;
                a.state_revision = rev_abort;
            }
            let e_st = self.build_envelope(
                Principal::Kernel,
                Some(target_ref),
                Some(wid),
                Some(attempt_id),
                rev_after_ver,
                rev_abort,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: AttemptState::Verifying,
                    to: AttemptState::WaitingHuman,
                    epoch,
                    reason: Some(WaitReason::FlakyOrInfra),
                },
            );
            let _ = self.emit(e_st);
            return Err(KernelError::InvalidState(
                "verify-merge aborted before commit_head due to server shutdown".to_string(),
            ));
        }

        if let Some(a) = self.attempts.get_mut(&attempt_id) {
            a.state = AttemptState::ReadyToMerge;
            a.state_revision = rev_after_ver;
        }
        self.merge_queue
            .enqueue(self.repo_id, target_ref.clone(), attempt_id);

        self.sync_default_branch();
        // B21: Record DurableMergeIntent BEFORE CAS (Unattributed — NEVER synthesize Human auth).
        let op_id = self.allocate_merge_op_id();
        let recipe_hash = *proof.recipe_hash();
        let intent_digest = {
            let mut h = Sha256::new();
            h.update(b"ADE-MERGE-VERIFY-CTX-V1\0");
            for s in [
                proof.evidence_ref(),
                proof.env_id(),
                proof.base_oid(),
                proof.head_oid(),
                proof.tree_oid(),
            ] {
                h.update((s.len() as u64).to_be_bytes());
                h.update(s.as_bytes());
            }
            h.update(recipe_hash);
            h.finalize().into()
        };
        let intent = DurableMergeIntent {
            merge_operation_id: op_id,
            repo_instance_id: self.repo_instance_id.clone(),
            canonical_target_identity: target_ref.clone(),
            work_item_id: wid,
            attempt_id,
            attempt_epoch: epoch,
            old_oid: proof.base_oid().to_string(),
            candidate_oid: proof.head_oid().to_string(),
            tree_oid: proof.tree_oid().to_string(),
            verification_context_digest: intent_digest,
            review_proof_digest: None,
            authorization_source,
            policy_deps: *proof.policy_deps(),
        };
        let e_intent = self.build_envelope(
            merge_actor.clone(),
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_after_ver,
            rev_after_ver,
            now_ms,
            KernelDomainEvent::MergeIntentRecorded { intent },
        );
        self.emit(e_intent)?;

        match self.merge_queue.commit_head_with_op(
            wid,
            attempt_id,
            proof,
            &self.policy,
            &self.private_integration,
            &self.authoritative_repo,
            op_id,
        ) {
            Ok(receipt) => {
                let rev_int = rev_after_ver + 1;
                if let Some(a) = self.attempts.get_mut(&attempt_id) {
                    a.state = AttemptState::Integrated;
                    a.state_revision = rev_int;
                }
                let prev_work_state = self
                    .work_items
                    .get(&wid)
                    .map(|w| w.state)
                    .unwrap_or(WorkState::Running);
                if let Some(w) = self.work_items.get_mut(&wid) {
                    w.state = WorkState::Succeeded;
                    w.winner_attempt_id = Some(attempt_id);
                    w.completion_kind = Some(CompletionKind::VerifiedMerge);
                }

                // F-12, F-23 & B21 WAL ordering: persist MergeReceiptRecorded + MergeCasCommitted +
                // Integrated + winner + post-merge closure (attentions, siblings, DAG unblocks)
                // in ONE atomic SQLite tx BEFORE deleting refs/tomo/merge-ops/<op> or syncing the
                // checked-out working tree!
                let mut batch_envs = vec![
                    self.build_envelope(
                        merge_actor.clone(),
                        Some(target_ref.clone()),
                        Some(wid),
                        Some(attempt_id),
                        rev_after_ver,
                        rev_int,
                        now_ms,
                        KernelDomainEvent::MergeReceiptRecorded {
                            merge_operation_id: op_id,
                            old_oid: receipt.old_oid().to_string(),
                            new_oid: receipt.new_oid().to_string(),
                            tree_oid: receipt.tree_oid().to_string(),
                            authorization_source,
                        },
                    ),
                    self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(wid),
                        Some(attempt_id),
                        rev_after_ver,
                        rev_int,
                        now_ms,
                        KernelDomainEvent::MergeCasCommitted {
                            old_oid: receipt.old_oid().to_string(),
                            new_oid: receipt.new_oid().to_string(),
                            tree_oid: receipt.tree_oid().to_string(),
                            verification_id: receipt.verification_id().to_string(),
                        },
                    ),
                    self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(wid),
                        Some(attempt_id),
                        rev_int,
                        rev_int,
                        now_ms,
                        KernelDomainEvent::AttemptStateChanged {
                            from: AttemptState::ReadyToMerge,
                            to: AttemptState::Integrated,
                            epoch,
                            reason: None,
                        },
                    ),
                    self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(wid),
                        Some(attempt_id),
                        1,
                        2,
                        now_ms,
                        KernelDomainEvent::WorkStateChanged {
                            from: prev_work_state,
                            to: WorkState::Succeeded,
                            winner_attempt_id: Some(attempt_id),
                        },
                    ),
                ];

                let closure = self.build_post_merge_closure(
                    wid,
                    attempt_id,
                    &target_ref,
                    rev_int,
                    release_sibling_leases_immediately,
                    now_ms,
                )?;
                batch_envs.extend(closure.envelopes.iter().cloned());
                let tx_id = batch_envs[0].seq_id;
                for env in &mut batch_envs {
                    env.transaction_id = tx_id;
                }
                self.wal.append_events_and_clear_attentions_atomic(
                    &batch_envs,
                    &closure.clear_attention_attempt_ids,
                )?;
                for env in batch_envs {
                    self.record_already_persisted(env);
                }
                let _ = PrivateIntegrationRepo::delete_merge_op_ref(
                    &self.authoritative_repo,
                    op_id.0,
                );
                if let Err(err) = ade_workspace::sync_checked_out_branch_after_cas(
                    &self.authoritative_repo,
                    &target_ref.0,
                    receipt.old_oid(),
                    receipt.new_oid(),
                ) {
                    tracing::warn!(
                        work_item_id = wid.0,
                        attempt_id = attempt_id.0,
                        target_ref = %target_ref.0,
                        error = %err,
                        "post-CAS working tree sync skipped or failed after MergeCasCommitted WAL persistence"
                    );
                }

                // Release exclusive lease of winning attempt to Retained
                if let Some(lease) = self.active_leases.remove(&attempt_id) {
                    let _ = self.workspaces.release_to_retained(lease)?;
                }
                self.apply_post_merge_closure_state(
                    &target_ref,
                    &closure,
                    release_sibling_leases_immediately,
                )?;

                Ok(FinalizeVerifyStep::Completed(VerifyOutcome::Passed))
            }
            Err(KernelError::Workspace(WorkspaceError::CasMismatch { .. })) => {
                let e_cancel = self.build_envelope(
                    Principal::Kernel,
                    Some(target_ref.clone()),
                    Some(wid),
                    Some(attempt_id),
                    rev_after_ver,
                    rev_after_ver,
                    now_ms,
                    KernelDomainEvent::MergeIntentCancelled {
                        merge_operation_id: op_id,
                        reason: "CAS mismatch; target HEAD moved".to_string(),
                    },
                );
                let _ = self.emit(e_cancel);
                let budget = self
                    .attempts
                    .get(&attempt_id)
                    .map(|a| a.reverify_budget)
                    .unwrap_or(0);
                if budget == 0 {
                    self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
                    let next_rev = rev_after_ver + 1;
                    if let Some(a) = self.attempts.get_mut(&attempt_id) {
                        a.state = AttemptState::WaitingHuman;
                        a.state_revision = next_rev;
                    }
                    let e_st = self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(wid),
                        Some(attempt_id),
                        rev_after_ver,
                        next_rev,
                        now_ms,
                        KernelDomainEvent::AttemptStateChanged {
                            from: AttemptState::ReadyToMerge,
                            to: AttemptState::WaitingHuman,
                            epoch,
                            reason: Some(WaitReason::ReverifyExhausted),
                        },
                    );
                    self.emit(e_st)?;
                    let e_att = self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref),
                        Some(wid),
                        Some(attempt_id),
                        next_rev,
                        next_rev,
                        now_ms,
                        KernelDomainEvent::AttentionRaised {
                            attention: AttentionRequired {
                                key: self.attention_key(
                                    AttentionScope::Attempt(attempt_id),
                                    AttentionKind::ReverifyExhausted,
                                    "",
                                ),
                                dedupe_key: format!("reverify-exhausted:{}", attempt_id.0),
                                reason: WaitReason::ReverifyExhausted,
                                blocking: true,
                                work_item_id: Some(wid),
                                attempt_id: Some(attempt_id),
                                request_id: None,
                                summary: "Reverify budget exhausted after target HEAD moved"
                                    .to_string(),
                                manifest_digest_hex: None,
                                protected_paths: Vec::new(),
                            },
                        },
                    );
                    self.emit(e_att)?;
                    return Ok(FinalizeVerifyStep::Completed(VerifyOutcome::Invalidated));
                }

                if let Some(a) = self.attempts.get_mut(&attempt_id) {
                    a.reverify_budget -= 1;
                }

                let latest_head = match PrivateIntegrationRepo::target_head_oid(
                    &self.authoritative_repo,
                    &target_ref.0,
                ) {
                    Ok(h) => h,
                    Err(err) => {
                        self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
                        let _ = self.escalate_attempt_to_human(
                            attempt_id,
                            WaitReason::FlakyOrInfra,
                            "reverify-head-error",
                            format!("Failed to read latest target HEAD during reverify: {err}"),
                            now_ms,
                        );
                        return Err(err.into());
                    }
                };

                let (merged_oid, merged_tree_oid) = match self
                    .private_integration
                    .rebase_or_merge_candidate_onto(
                        &prepared.base_oid,
                        &prepared.head_oid,
                        &latest_head,
                        &self.authoritative_repo,
                    ) {
                    Ok(pair) => pair,
                    Err(err) => {
                        self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
                        let next_rev = rev_after_ver + 1;
                        if let Some(a) = self.attempts.get_mut(&attempt_id) {
                            a.state = AttemptState::WaitingHuman;
                            a.state_revision = next_rev;
                        }
                        let e_st = self.build_envelope(
                            Principal::Kernel,
                            Some(target_ref.clone()),
                            Some(wid),
                            Some(attempt_id),
                            rev_after_ver,
                            next_rev,
                            now_ms,
                            KernelDomainEvent::AttemptStateChanged {
                                from: AttemptState::ReadyToMerge,
                                to: AttemptState::WaitingHuman,
                                epoch,
                                reason: Some(WaitReason::MergeConflict),
                            },
                        );
                        self.emit(e_st)?;
                        let e_att = self.build_envelope(
                            Principal::Kernel,
                            Some(target_ref),
                            Some(wid),
                            Some(attempt_id),
                            next_rev,
                            next_rev,
                            now_ms,
                            KernelDomainEvent::AttentionRaised {
                                attention: AttentionRequired {
                                    key: self.attention_key(
                                        AttentionScope::Attempt(attempt_id),
                                        AttentionKind::MergeConflict,
                                        "",
                                    ),
                                    dedupe_key: format!("merge-conflict:{}", attempt_id.0),
                                    reason: WaitReason::MergeConflict,
                                    blocking: true,
                                    work_item_id: Some(wid),
                                    attempt_id: Some(attempt_id),
                                    request_id: None,
                                    summary: format!(
                                        "Merge conflict while re-merging onto {}: {err}",
                                        &latest_head[..latest_head.len().min(12)]
                                    ),
                                    manifest_digest_hex: None,
                                    protected_paths: Vec::new(),
                                },
                            },
                        );
                        self.emit(e_att)?;
                        return Ok(FinalizeVerifyStep::Completed(VerifyOutcome::Invalidated));
                    }
                };

                // F-03: recompute FRESH diff, changed paths, protected paths & A6 on (latest_head, merged_oid)!
                let (re_changed_paths, re_diff_text) = match self
                    .private_integration
                    .changed_paths_and_diff(&latest_head, &merged_oid)
                {
                    Ok(pair) => pair,
                    Err(err) => {
                        self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
                        let _ = self.escalate_attempt_to_human(
                            attempt_id,
                            WaitReason::FlakyOrInfra,
                            "reverify-diff-error",
                            format!("Failed to recompute merged diff during reverify: {err}"),
                            now_ms,
                        );
                        return Err(err.into());
                    }
                };

                let (re_protected_hits, re_tamper_reasons) = self
                    .evaluate_candidate_tamper_and_protected(
                        attempt_id,
                        &latest_head,
                        &merged_tree_oid,
                        &re_changed_paths,
                        &re_diff_text,
                    );
                let safe_re_diff = sanitize_diff_for_event(&re_diff_text);

                if let Some(a) = self.attempts.get_mut(&attempt_id) {
                    a.base_oid = Some(latest_head.clone());
                    a.candidate_oid = Some(merged_oid.clone());
                    a.candidate_tree_oid = Some(merged_tree_oid.clone());
                    a.last_diff_summary = Some(safe_re_diff.clone());
                }

                let e_re_diff = self.build_envelope(
                    Principal::Kernel,
                    Some(target_ref.clone()),
                    Some(wid),
                    Some(attempt_id),
                    rev_after_ver,
                    rev_after_ver,
                    now_ms,
                    KernelDomainEvent::DiffUpdated {
                        base_oid: latest_head.clone(),
                        candidate_oid: merged_oid.clone(),
                        changed_paths: re_changed_paths.clone(),
                        protected_paths: re_protected_hits.clone(),
                        diff_summary: safe_re_diff,
                    },
                );
                self.emit(e_re_diff)?;

                if !re_tamper_reasons.is_empty() {
                    self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
                    let reason_text = re_tamper_reasons.join("; ");
                    let next_rev = rev_after_ver + 1;
                    if let Some(a) = self.attempts.get_mut(&attempt_id) {
                        a.state = AttemptState::WaitingHuman;
                        a.state_revision = next_rev;
                    }
                    let e_st = self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(wid),
                        Some(attempt_id),
                        rev_after_ver,
                        next_rev,
                        now_ms,
                        KernelDomainEvent::AttemptStateChanged {
                            from: AttemptState::ReadyToMerge,
                            to: AttemptState::WaitingHuman,
                            epoch,
                            reason: Some(WaitReason::Approval),
                        },
                    );
                    self.emit(e_st)?;
                    let e_att = self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref),
                        Some(wid),
                        Some(attempt_id),
                        next_rev,
                        next_rev,
                        now_ms,
                        KernelDomainEvent::AttentionRaised {
                            attention: AttentionRequired {
                                key: self.attention_key(
                                    AttentionScope::Attempt(attempt_id),
                                    AttentionKind::ReverifyTamper,
                                    "",
                                ),
                                dedupe_key: format!("reverify-tamper:{}", attempt_id.0),
                                reason: WaitReason::Approval,
                                blocking: true,
                                work_item_id: Some(wid),
                                attempt_id: Some(attempt_id),
                                request_id: None,
                                summary: format!(
                                    "Re-merged candidate blocked by anti-tamper/protected-path gate: {reason_text}"
                                ),
                                manifest_digest_hex: None,
                                protected_paths: re_protected_hits,
                            },
                        },
                    );
                    self.emit(e_att)?;
                    return Ok(FinalizeVerifyStep::Completed(VerifyOutcome::Invalidated));
                }

                let policy_deps = self.candidate_policy_deps(&target_ref)?;
                let next_permit = match self.permits.acquire(attempt_id, true) {
                    Ok(p) => p,
                    Err(err) => {
                        self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
                        let _ = self.escalate_attempt_to_human(
                            attempt_id,
                            WaitReason::FlakyOrInfra,
                            "reverify-permit",
                            format!("Heavy permit unavailable for reverify: {err}"),
                            now_ms,
                        );
                        return Err(err);
                    }
                };

                let rev_reverify = rev_after_ver + 1;
                if let Some(a) = self.attempts.get_mut(&attempt_id) {
                    a.state = AttemptState::Verifying;
                    a.state_revision = rev_reverify;
                }
                let e_re_st = self.build_envelope(
                    Principal::Kernel,
                    Some(target_ref.clone()),
                    Some(wid),
                    Some(attempt_id),
                    rev_after_ver,
                    rev_reverify,
                    now_ms,
                    KernelDomainEvent::AttemptStateChanged {
                        from: AttemptState::ReadyToMerge,
                        to: AttemptState::Verifying,
                        epoch,
                        reason: None,
                    },
                );
                self.emit(e_re_st)?;

                let rever_id = format!("ver-{}", self.next_verify_id);
                self.next_verify_id += 1;

                Ok(FinalizeVerifyStep::NeedsReverify(Box::new(PreparedVerification {
                    attempt_id,
                    work_item_id: wid,
                    target_ref,
                    epoch,
                    base_oid: latest_head,
                    head_oid: merged_oid,
                    tree_oid: merged_tree_oid,
                    changed_paths: re_changed_paths,
                    protected_hits: re_protected_hits,
                    pre_tamper_reasons: re_tamper_reasons,
                    permit_id: next_permit,
                    verification_id: rever_id,
                    policy_deps,
                    private_integration_path: self.private_integration.path().to_path_buf(),
                    repo_id: self.repo_id,
                    recipe: prepared.recipe,
                    rev_ver: rev_reverify,
                })))
            }
            Err(other) => {
                let e_cancel = self.build_envelope(
                    Principal::Kernel,
                    Some(target_ref.clone()),
                    Some(wid),
                    Some(attempt_id),
                    rev_after_ver,
                    rev_after_ver,
                    now_ms,
                    KernelDomainEvent::MergeIntentCancelled {
                        merge_operation_id: op_id,
                        reason: other.to_string(),
                    },
                );
                let _ = self.emit(e_cancel);
                // F-12: always remove head-of-line entry and leave Attempt in an explicit recoverable state
                self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
                let _ = self.escalate_attempt_to_human(
                    attempt_id,
                    WaitReason::FlakyOrInfra,
                    "merge-error",
                    format!("Merge queue error: {other}"),
                    now_ms,
                );
                Err(other)
            }
        }
    }

    /// Fetches candidate from isolated Attempt repo, executes kernel-owned sandboxed verification,
    /// and commits via authoritative Git CAS (T7). Enforces Best-of-N unique winner (T1).
    pub async fn verify_and_merge(
        &mut self,
        attempt_id: AttemptId,
        recipe: &VerificationRecipe,
        sandbox: &dyn SandboxProvider,
        now_ms: u64,
    ) -> Result<VerifyOutcome, KernelError> {
        let mut prepared = match self.prepare_candidate_verification(attempt_id, recipe, now_ms)? {
            PrepareVerifyResult::Blocked(out) => return Ok(out),
            PrepareVerifyResult::Ready(p) => *p,
        };
        loop {
            let (prepared_back, vres) = Self::execute_prepared_verification(prepared, sandbox).await?;
            // F-07: Never silently release sibling leases inside convenience API before confirming stop.
            match self.finalize_prepared_verification_inner(
                prepared_back,
                vres,
                sandbox.tier(),
                false,
                now_ms,
                None,
                (ActorStamp::from(Principal::Kernel), MergeAuthorization::Unattributed),
            )? {
                FinalizeVerifyStep::Completed(out) => return Ok(out),
                FinalizeVerifyStep::NeedsReverify(next_p) => prepared = *next_p,
            }
        }
    }

    /// Reconciles a restart-replayed `Quarantined` workspace back to `Retained` so `safe_gc`
    /// can back it up and remove it cleanly for terminal attempts.
    pub fn reconcile_quarantined_workspace_for_gc(
        &mut self,
        ws_id: WorkspaceId,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        self.workspaces.reconcile_quarantined_for_gc(ws_id)?;
        let ev = self.build_envelope(
            Principal::Kernel,
            None,
            None,
            None,
            0,
            0,
            now_ms,
            KernelDomainEvent::WorkspaceTransitioned {
                workspace_id: ws_id,
                from: WorkspaceState::Quarantined,
                to: WorkspaceState::Retained,
                generation: self.workspaces.generation(ws_id).unwrap_or(0),
                base_oid: None,
            },
        );
        self.emit(ev)?;
        Ok(())
    }

    /// Releases an idle lease held by an already-terminal attempt back to `Retained` for GC.
    pub fn release_terminal_attempt_lease_for_gc(
        &mut self,
        attempt_id: AttemptId,
    ) -> Result<(), KernelError> {
        let is_term = self
            .attempts
            .get(&attempt_id)
            .map(|a| a.state.is_terminal())
            .unwrap_or(false);
        if !is_term {
            return Err(KernelError::InvalidState(format!(
                "attempt #{} is not terminal",
                attempt_id.0
            )));
        }
        if let Some(lease) = self.active_leases.remove(&attempt_id) {
            let _ = self.workspaces.release_to_retained(lease)?;
        }
        Ok(())
    }

    pub fn safe_gc_workspace(
        &mut self,
        ws_id: WorkspaceId,
        confirmed_stopped: bool,
        now_ms: u64,
    ) -> Result<String, KernelError> {
        // B10: while an interruption is open, the workspace manager refuses to delete its scene.
        let in_use = self
            .attempts
            .values()
            .any(|a| a.workspace_id == Some(ws_id) && !a.state.is_terminal());
        if !in_use {
            self.workspaces.release_interruption_hold(ws_id);
        }
        let backup_ref =
            self.workspaces
                .safe_gc(ws_id, &self.private_integration, confirmed_stopped)?;
        // The workspace is gone either way, so a leftover temp folder must not fail the GC.
        if let Some(path) = self.workspaces.path(ws_id) {
            if let Err(err) = ade_harness::remove_scratch_dir(path) {
                tracing::warn!(ws_id = ws_id.0, error = %err, "failed to remove the temp folder of a reclaimed workspace");
            }
        }
        let ev = self.build_envelope(
            Principal::Kernel,
            None,
            None,
            None,
            0,
            0,
            now_ms,
            KernelDomainEvent::WorkspaceTransitioned {
                workspace_id: ws_id,
                from: WorkspaceState::Retained,
                to: WorkspaceState::Absent,
                generation: self.workspaces.generation(ws_id).unwrap_or(0),
                base_oid: None,
            },
        );
        self.emit(ev)?;
        Ok(backup_ref)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn publish_artifact(
        &mut self,
        artifact_ref: ArtifactRef,
        kind: &str,
        producer: Principal,
        derived_from: Vec<ArtifactRef>,
        content: &str,
        base_trust: TrustLevel,
        now_ms: u64,
    ) -> Result<(TrustLevel, bool), KernelError> {
        // #5: Reject unknown attempt producers; clamp known attempt-authored artifact trust by execution_trust.
        let effective_base_trust = match producer {
            Principal::Attempt(aid) => {
                let a = self
                    .attempts
                    .get(&aid)
                    .ok_or_else(|| KernelError::NotFound(format!("attempt {}", aid.0)))?;
                TrustLevel::min_trust(base_trust, a.execution_trust)
            }
            _ => base_trust,
        };
        let (trust, quarantined) = self.wal.publish_artifact(
            &artifact_ref,
            kind,
            &producer,
            &derived_from,
            content,
            effective_base_trust,
        )?;
        let ev = self.build_envelope(
            producer,
            None,
            None,
            None,
            0,
            0,
            now_ms,
            KernelDomainEvent::ArtifactPublished {
                artifact_ref,
                kind: kind.to_string(),
                trust,
                derived_from,
                quarantined,
            },
        );
        self.emit(ev)?;
        Ok((trust, quarantined))
    }

    // ==================== v2.1 (Wave E) Core Kernel Operations ====================

    /// Current WAL-bound `(repo_instance_id, mount_generation)` identity fence (E7/F14).
    pub fn repo_binding(&self) -> (&RepoInstanceId, u64) {
        (&self.repo_instance_id, self.mount_generation)
    }

    /// Validates an incoming mutating request's repository binding strictly (E7/F14).
    pub fn verify_repo_binding(
        &self,
        actual_instance: &str,
        actual_gen: u64,
    ) -> Result<(), KernelError> {
        if actual_instance != self.repo_instance_id.as_str() || actual_gen != self.mount_generation
        {
            return Err(KernelError::StaleRepoBinding {
                expected_instance: self.repo_instance_id.as_str().to_string(),
                actual_instance: actual_instance.to_string(),
                expected_gen: self.mount_generation,
                actual_gen,
            });
        }
        Ok(())
    }

    /// Atomically creates a WorkItem AND persists its `Pending` deferred DAG launch intent (E1/F02).
    #[allow(clippy::too_many_arguments)]
    pub fn create_work_item_with_deferred_launch(
        &mut self,
        title: impl Into<String>,
        target_ref: TargetRef,
        declared_trust: TrustLevel,
        dependencies: Vec<WorkItemId>,
        spawn_budget: u32,
        candidate_count: u32,
        verify_recipe_digest: [u8; 32],
        now_ms: u64,
    ) -> Result<WorkItemId, KernelError> {
        let budget = self.direct_budget(spawn_budget);
        self.create_root_work_item(
            NewWorkItem {
                title: title.into(),
                target_ref,
                declared_trust,
                dependencies,
                budget,
                plan_id: None,
                dispatch_origin: None,
                deferred_launch: Some((candidate_count, verify_recipe_digest)),
            },
            now_ms,
        )
    }

    /// Atomically claims a `Pending` deferred launch once when Runnable with sufficient budget (E1/F01).
    pub fn claim_deferred_launch(
        &mut self,
        work_item_id: WorkItemId,
        candidate_count: u32,
        now_ms: u64,
    ) -> Result<Vec<AttemptId>, KernelError> {
        let (target_ref, deps_ok, budget, trust, spec_rev) = {
            let w = self
                .work_items
                .get(&work_item_id)
                .ok_or_else(|| KernelError::NotFound(format!("work item {}", work_item_id.0)))?;
            if w.deferred_phase != Some(DeferredLaunchPhase::Pending) {
                return Err(KernelError::InvalidState(format!(
                    "work item {} deferred launch is not Pending",
                    work_item_id.0
                )));
            }
            if w.state != WorkState::Runnable {
                return Err(KernelError::InvalidState(format!(
                    "work item {} must be Runnable to claim deferred launch",
                    work_item_id.0
                )));
            }
            let deps_ok = w.dependencies.iter().all(|d| {
                self.work_items
                    .get(d)
                    .map(|dw| dw.state == WorkState::Succeeded)
                    .unwrap_or(false)
            });
            (
                w.target_ref.clone(),
                deps_ok,
                self.budget.available(work_item_id).spawns,
                w.trust,
                w.spec_revision,
            )
        };
        if !deps_ok {
            return Err(KernelError::InvalidState(format!(
                "work item {} has unsatisfied dependencies",
                work_item_id.0
            )));
        }
        if candidate_count == 0 || u64::from(candidate_count) > budget {
            return Err(KernelError::SpawnBudgetExhausted(work_item_id.0));
        }

        // #14: Save sequence & attempt watermarks so a rejected claim leaves zero seq_id gaps.
        let saved_next_seq = self.next_seq;
        let saved_next_attempt_id = self.next_attempt_id;
        let mut claimed = Vec::with_capacity(candidate_count as usize);
        let mut raw_ids = Vec::with_capacity(candidate_count as usize);
        let mut envs = Vec::with_capacity(candidate_count as usize + 1);
        for _ in 0..candidate_count {
            let aid = AttemptId(self.next_attempt_id);
            self.next_attempt_id += 1;
            claimed.push(aid);
            raw_ids.push(aid.0);
            envs.push(self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(work_item_id),
                Some(aid),
                0,
                0,
                now_ms,
                KernelDomainEvent::AttemptCreated {
                    parent_attempt_id: None,
                    spec_revision: spec_rev,
                    epoch: AttemptEpoch(1),
                },
            ));
        }

        envs.push(self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(work_item_id),
            None,
            spec_rev,
            spec_rev,
            now_ms,
            KernelDomainEvent::DeferredLaunchClaimed {
                phase: DeferredLaunchPhase::Launched,
                claimed_attempt_ids: claimed.clone(),
            },
        ));
        let claim_res = self
            .wal
            .claim_deferred_launch_atomic(work_item_id.0, candidate_count, &raw_ids, &envs);
        match claim_res {
            Ok(true) => {}
            Ok(false) => {
                self.next_seq = saved_next_seq;
                self.next_attempt_id = saved_next_attempt_id;
                return Err(KernelError::InvalidState(format!(
                    "deferred launch for work item {} already claimed or candidate_count mismatch",
                    work_item_id.0
                )));
            }
            Err(e) => {
                self.next_seq = saved_next_seq;
                self.next_attempt_id = saved_next_attempt_id;
                return Err(e);
            }
        }
        for env in envs {
            self.record_already_persisted(env);
        }

        for &aid in &claimed {
            self.cap_tree
                .insert_root(aid, CapSet::DEFAULT_LOCAL_SAFE);
            self.attempts.insert(
                aid,
                AttemptRecord {
                    id: aid,
                    work_item_id,
                    parent_attempt_id: None,
                    epoch: AttemptEpoch(1),
                    state: AttemptState::Queued,
                    state_revision: 0,
                    spec_revision: spec_rev,
                    workspace_id: None,
                    initial_base_oid: None,
                    base_oid: None,
                    candidate_oid: None,
                    candidate_tree_oid: None,
                    last_diff_summary: None,
                    pending_manifest: None,
                    pending_approval_tree_oid: None,
                    max_turns: ATTEMPT_MAX_TURNS,
                    turns_used: 0,
                    max_cooldown_retries: 3,
                    cooldown_retries_used: 0,
                    reverify_budget: 2,
                    command_seq: 0,
                    queued_steers: Vec::new(),
                    depth: 0,
                    max_depth: 3,
                    active_wall_ms: 0,
                    active_wall_timeout_ms: ATTEMPT_WALL_MS,
                    cooldown_deadline_ms: now_ms.saturating_add(3_600_000),
                    session_ref: None,
                    approved_protected_proof: None,
                    delegation_gen: DelegationGen(1),
                    child_delegation_gen: None,
                    execution_trust: trust,
                    return_evidence_ref: None,
                    active_turn_id: None,
                    active_driver_instance_id: None,
                    last_yielded_turn_id: None,
                    max_consecutive_failures: MAX_CONSECUTIVE_FAILURES,
                    no_progress: NoProgress::default(),
                    published_digests: BTreeSet::new(),
                    published_since_settle: false,
                interruption: None,
                resume_count: 0,
                last_turn_tree: None,
                turn_from_human: false,
                awaits_resumed_children: false,
                },
            );
        }
        if let Some(w) = self.work_items.get_mut(&work_item_id) {
            w.deferred_phase = Some(DeferredLaunchPhase::Launched);
        }
        Ok(claimed)
    }

    /// Atomically spawns a child worker attempt, deducts budget, enforces unique `call_id`,
    /// computes 4-way `CapSet::effective_specialist`, and yields parent into `WaitingChildren` (E2/F05/F08).
    /// Delegates to [`Self::spawn_workers_with_floor`] with `k = 1` (`v2.2 B02`).
    pub fn spawn_worker_v3(
        &mut self,
        req: &SpawnWorkerRequest,
        settings_floor: CapSet,
        now_ms: u64,
    ) -> Result<SpawnWorkerOutcome, KernelError> {
        self.spawn_single_from_batch(req, settings_floor, now_ms)
    }

    /// Binds the currently active driver instance and turn ID to an `Executing` attempt (F05/F08).
    pub fn bind_active_turn(
        &mut self,
        attempt_id: AttemptId,
        turn_id: TurnId,
        driver_instance_id: u64,
    ) -> Result<(), KernelError> {
        let a = self
            .attempts
            .get_mut(&attempt_id)
            .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
        if a.state != AttemptState::Executing {
            return Err(KernelError::InvalidState(format!(
                "attempt {} must be Executing to bind active turn",
                attempt_id.0
            )));
        }
        a.active_turn_id = Some(turn_id);
        a.active_driver_instance_id = Some(driver_instance_id);
        Ok(())
    }

    /// Marks a child worker as `Returned` using WAL-verified artifact metadata (checking stored hash,
    /// producer identity, quarantine, and tombstone — never trusting caller-supplied trust!).
    pub fn complete_child_attempt(
        &mut self,
        child_id: AttemptId,
        return_evidence_ref: ArtifactRef,
        _caller_trust_ignored: TrustLevel,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let (parent_id, wid, target_ref, deleg_gen, rev_from, base_trust) = {
            let c = self
                .attempts
                .get(&child_id)
                .ok_or_else(|| KernelError::NotFound(format!("child attempt {}", child_id.0)))?;
            let parent_id = c.parent_attempt_id.ok_or_else(|| {
                KernelError::InvalidState("only child worker attempts may enter Returned".to_string())
            })?;
            if c.state != AttemptState::Executing {
                return Err(KernelError::InvalidState(format!(
                    "child attempt {} must be Executing to return",
                    child_id.0
                )));
            }
            let w = self.work_items.get(&c.work_item_id).unwrap();
            (
                parent_id,
                w.id,
                w.target_ref.clone(),
                c.child_delegation_gen.unwrap_or(DelegationGen(1)),
                c.state_revision,
                c.execution_trust,
            )
        };

        // Verify stored artifact hash, producer, quarantine, and tombstone directly from WAL (F06/F13).
        let Some(meta) = self.wal.load_artifact_meta(&return_evidence_ref)? else {
            return Err(KernelError::NotFound(format!(
                "return evidence artifact {}@{}",
                return_evidence_ref.id.0, return_evidence_ref.version
            )));
        };
        if meta.tombstoned {
            return Err(KernelError::InvalidState(
                "cannot return tombstoned artifact as evidence".to_string(),
            ));
        }
        if meta.quarantined {
            return Err(KernelError::InvalidState(
                "cannot return quarantined artifact as evidence".to_string(),
            ));
        }
        let expected_hash_hex = hex::encode(return_evidence_ref.content_hash);
        if meta.content_hash != expected_hash_hex {
            return Err(KernelError::InvalidState(
                "return evidence content_hash does not match WAL artifact".to_string(),
            ));
        }
        let producer: Principal = serde_json::from_str(&meta.producer_json)?;
        if producer != Principal::Attempt(child_id) {
            return Err(KernelError::InvalidState(format!(
                "return evidence artifact must be produced by child attempt {}",
                child_id.0
            )));
        }
        let child_trust = TrustLevel::min_trust(base_trust, meta.trust);

        let resolved_keys = self.wal.peek_open_attentions(child_id)?;
        let mut envs = Vec::with_capacity(1 + resolved_keys.len());
        envs.push(self.build_envelope(
            Principal::Attempt(child_id),
            Some(target_ref.clone()),
            Some(wid),
            Some(child_id),
            rev_from,
            rev_from + 1,
            now_ms,
            KernelDomainEvent::ChildReturned {
                parent_attempt_id: parent_id,
                child_attempt_id: child_id,
                delegation_gen: deleg_gen,
                return_evidence_ref: return_evidence_ref.clone(),
                trust: child_trust,
            },
        ));
        for key in &resolved_keys {
            envs.push(self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(child_id),
                rev_from + 1,
                rev_from + 1,
                now_ms,
                KernelDomainEvent::AttentionResolved {
                    key: key.clone(),
                    resolution: "child returned".to_string(),
                },
            ));
        }
        self.wal
            .append_events_and_clear_attentions_atomic(&envs, &[child_id.0])?;
        for env in envs {
            self.record_already_persisted(env);
        }
        if let Some(c) = self.attempts.get_mut(&child_id) {
            c.state = AttemptState::Returned;
            c.state_revision = rev_from + 1;
            c.execution_trust = child_trust;
            c.return_evidence_ref = Some(return_evidence_ref);
        }
        // #18: Release returned child's active workspace lease so subsequent GC can reclaim it;
        // if tree computation fails, explicitly quarantine the workspace rather than leaving it silently leased.
        if let Some(lease) = self.active_leases.remove(&child_id) {
            let ws_id = lease.workspace_id();
            if let Err(err) = self.workspaces.release_to_retained(lease) {
                tracing::warn!(child_id = child_id.0, ws_id = ws_id.0, error = %err, "failed to release returned child lease; quarantining workspace");
                let _ = self.workspaces.mark_quarantined(ws_id);
            }
        }
        Ok(())
    }

    /// Resumes a `WaitingChildren` parent atomically once ALL children of the current
    /// `delegation_gen` have terminated or are interrupted (B03), lowering parent trust by `min_trust` (E2/F04 + E6/F13).
    pub fn resume_parent_from_children(
        &mut self,
        parent_id: AttemptId,
        now_ms: u64,
    ) -> Result<ChildrenDigest, KernelError> {
        let (wid, target_ref, deleg_gen, rev_from, parent_trust, children) = {
            let p = self
                .attempts
                .get(&parent_id)
                .ok_or_else(|| KernelError::NotFound(format!("parent attempt {}", parent_id.0)))?;
            if p.state != AttemptState::WaitingChildren {
                return Err(KernelError::InvalidState(format!(
                    "parent attempt {} is not WaitingChildren",
                    parent_id.0
                )));
            }
            // #10: Lease map entry must correspond to a non-Quarantined `Leased` workspace.
            let Some(lease) = self.active_leases.get(&parent_id) else {
                return Err(KernelError::InvalidState(format!(
                    "parent attempt {} does not hold an active workspace lease",
                    parent_id.0
                )));
            };
            if self.workspaces.state(lease.workspace_id()) != Some(WorkspaceState::Leased) {
                return Err(KernelError::InvalidState(format!(
                    "parent attempt {} workspace {} is not Leased (may be Quarantined)",
                    parent_id.0,
                    lease.workspace_id().0
                )));
            }
            let w = self.work_items.get(&p.work_item_id).unwrap();
            if w.winner_attempt_id.is_some() {
                return Err(KernelError::WinnerAlreadySelected(w.id.0));
            }
            if w.state != WorkState::Running && w.state != WorkState::Runnable {
                return Err(KernelError::InvalidState(format!(
                    "work item {} is not active",
                    w.id.0
                )));
            }
            if p.spec_revision != w.spec_revision {
                return Err(KernelError::InvalidState(
                    "parent spec_revision drifted".to_string(),
                ));
            }
            let deps_ok = w.dependencies.iter().all(|d| {
                self.work_items
                    .get(d)
                    .map(|dw| dw.state == WorkState::Succeeded)
                    .unwrap_or(false)
            });
            if !deps_ok {
                return Err(KernelError::InvalidState(
                    "parent dependencies are no longer Succeeded".to_string(),
                ));
            }
            let kids: Vec<ChildReturnSummary> = self
                .attempts
                .values()
                .filter(|c| {
                    c.parent_attempt_id == Some(parent_id)
                        && c.child_delegation_gen == Some(p.delegation_gen)
                })
                .map(|c| ChildReturnSummary {
                    child_attempt_id: c.id,
                    terminal_state: c.state,
                    trust: c.execution_trust,
                    artifact_ref: c.return_evidence_ref.clone(),
                    summary: match self.current_interruption(c.id) {
                        Some(_) => format!("child {} was interrupted", c.id.0),
                        None => format!("child {} finished with {:?}", c.id.0, c.state),
                    },
                    interruption: self.current_interruption(c.id).cloned(),
                })
                .collect();
            if kids.is_empty() {
                return Err(KernelError::InvalidState(
                    "parent has no children in current delegation_gen".to_string(),
                ));
            }
            // F04 condition 1 (B03): an interrupted child does not hold its siblings' results back.
            if !kids
                .iter()
                .all(|k| k.terminal_state.is_terminal() || k.interruption.is_some())
            {
                return Err(KernelError::InvalidState(
                    "not all children are terminal or interrupted yet".to_string(),
                ));
            }
            (
                w.id,
                w.target_ref.clone(),
                p.delegation_gen,
                p.state_revision,
                p.execution_trust,
                kids,
            )
        };

        let turn_kind = self.attempt_turn_kind(parent_id);
        let turn_amount = self.plan_turn(parent_id, turn_kind, true)?;

        let mut eff_trust = parent_trust;
        for c in &children {
            eff_trust = TrustLevel::min_trust(eff_trust, c.trust);
        }

        let env = self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(wid),
            Some(parent_id),
            rev_from,
            rev_from + 1,
            now_ms,
            KernelDomainEvent::ParentResumedFromChildren {
                parent_attempt_id: parent_id,
                delegation_gen: deleg_gen,
                child_count: children.len() as u32,
                effective_trust: eff_trust,
            },
        );
        let e_budget = self.reservation_event(parent_id, turn_kind, true, turn_amount, now_ms);
        self.append_atomic(vec![env, e_budget])?;

        if let Some(p) = self.attempts.get_mut(&parent_id) {
            p.state = AttemptState::Executing;
            p.state_revision = rev_from + 1;
            p.execution_trust = eff_trust;
            p.delegation_gen = DelegationGen(deleg_gen.0.saturating_add(1));
            p.active_turn_id = None;
            p.active_driver_instance_id = None;
            p.turn_from_human = false;
        }
        self.carry_interrupted_children(parent_id, deleg_gen);

        Ok(ChildrenDigest {
            delegation_gen: deleg_gen,
            children,
        })
    }

    /// Final report a teammate handed in, for its lead.
    pub fn worker_report(&self, child: &ChildReturnSummary) -> Option<String> {
        self.artifact_text(child.artifact_ref.as_ref()?)
    }

    /// Text of an artifact, unless it was quarantined or withdrawn.
    pub fn artifact_text(&self, artifact: &ArtifactRef) -> Option<String> {
        let (text, quarantined, tombstoned) = self.wal.load_artifact_content(artifact).ok()??;
        (!quarantined && !tombstoned).then_some(text)
    }

    /// Adopts a non-code decision atomically inside the kernel WAL (E4/F09/F10/F11 + E5/F12).
    /// Requires:
    /// - root attempt (never a child worker),
    /// - no winner yet on the work item,
    /// - no sibling in `Integrating` (pending Git CAS window),
    /// - `base_tree_oid == candidate_tree_oid` (kernel-verified zero diff),
    /// - closes winner + cancelled siblings + ALL open attentions in ONE SQLite transaction.
    pub fn adopt_attempt_non_code(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::AdoptOption>,
        attempt_id: AttemptId,
        base_tree_oid: &str,
        candidate_tree_oid: &str,
        decision_summary: &str,
        now_ms: u64,
    ) -> Result<Vec<AttemptId>, KernelError> {
        self.ensure_not_interrupted(attempt_id)?;
        let work_item_id = self
            .attempts
            .get(&attempt_id)
            .map(|a| a.work_item_id)
            .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
        let human = self.admit_human(
            &decision,
            &arbiter::AdoptOption {
                work_item_id,
                attempt_id,
            },
        )?;
        if base_tree_oid.trim().is_empty() || candidate_tree_oid.trim().is_empty() {
            return Err(KernelError::AdoptionRequiresVerifiedMerge(
                "missing tree OID".to_string(),
            ));
        }
        if base_tree_oid != candidate_tree_oid {
            return Err(KernelError::AdoptionRequiresVerifiedMerge(format!(
                "candidate tree {candidate_tree_oid} differs from base tree {base_tree_oid}"
            )));
        }

        if self
            .open_merge_intents()
            .any(|i| i.work_item_id == work_item_id)
        {
            return Err(KernelError::InvalidState(format!(
                "work item {} has an unresolved merge intent requiring reconciliation before adoption",
                work_item_id.0
            )));
        }
        let (wid, target_ref, rev_from, siblings) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            if a.parent_attempt_id.is_some() {
                return Err(KernelError::InvalidState(
                    "child worker attempt cannot be adopted as work winner".to_string(),
                ));
            }
            if !matches!(
                a.state,
                AttemptState::Executing | AttemptState::WaitingHuman
            ) {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} in state {:?} cannot be adopted as non-code decision",
                    attempt_id.0, a.state
                )));
            }
            // F09/#1: Require bound workspace + authoritative base commit tree; verify live tree,
            // caller base_tree_oid, and caller candidate_tree_oid ALL match authoritative base tree.
            let ws_id = a.workspace_id.ok_or_else(|| {
                KernelError::AdoptionRequiresVerifiedMerge(format!(
                    "attempt {} has no bound workspace",
                    attempt_id.0
                ))
            })?;
            let ws_path = self.workspaces.path(ws_id).ok_or_else(|| {
                KernelError::AdoptionRequiresVerifiedMerge(format!(
                    "workspace {} path unavailable for attempt {}",
                    ws_id.0, attempt_id.0
                ))
            })?;
            let base_commit = a
                .initial_base_oid
                .as_deref()
                .or(a.base_oid.as_deref())
                .ok_or_else(|| {
                    KernelError::AdoptionRequiresVerifiedMerge(format!(
                        "attempt {} has no authoritative base commit",
                        attempt_id.0
                    ))
                })?;
            // Resolve authoritative base commit tree from authoritative_repo with replace refs disabled.
            let auth_base_tree = git_stdout(
                &self.authoritative_repo,
                GitOpClass::ReadOnly,
                &["--no-replace-objects", "rev-parse", &format!("{base_commit}^{{tree}}")],
            )
                .map(|s| s.trim().to_string())
                .map_err(|e| {
                    KernelError::AdoptionRequiresVerifiedMerge(format!(
                        "failed to resolve authoritative base tree for {base_commit}: {e}"
                    ))
                })?;
            let live_tree = compute_working_tree_oid(ws_path)?;
            if live_tree != auth_base_tree
                || base_tree_oid != auth_base_tree
                || candidate_tree_oid != auth_base_tree
            {
                return Err(KernelError::AdoptionRequiresVerifiedMerge(format!(
                    "zero-diff proof mismatch: authoritative base tree {auth_base_tree}, live {live_tree}, claimed ({base_tree_oid} / {candidate_tree_oid})"
                )));
            }
            let w = self.work_items.get(&a.work_item_id).unwrap();
            if w.winner_attempt_id.is_some() {
                return Err(KernelError::WinnerAlreadySelected(w.id.0));
            }
            if self
                .attempts
                .values()
                .any(|s| s.work_item_id == w.id && s.state == AttemptState::Integrating)
            {
                return Err(KernelError::InvalidState(
                    "cannot adopt non-code decision while a sibling is in Integrating CAS window"
                        .to_string(),
                ));
            }
            let sibs: Vec<(AttemptId, AttemptState, u64, AttemptEpoch)> = self
                .attempts
                .values()
                .filter(|s| s.work_item_id == w.id && s.id != attempt_id && !s.state.is_terminal())
                .map(|s| (s.id, s.state, s.state_revision, s.epoch))
                .collect();
            (w.id, w.target_ref.clone(), a.state_revision, sibs)
        };

        let mut envs = Vec::new();
        let mut clear_ids = vec![attempt_id.0];
        let tx_id = self.next_seq;
        // F10/#3: Verify MergeQueue has no conflicting winner BEFORE WAL commit; register winner AFTER WAL commit.
        if let Some(existing) = self.merge_queue.winner(wid) {
            if existing != attempt_id {
                return Err(KernelError::WinnerAlreadySelected(wid.0));
            }
        }
        envs.push(self.build_envelope(
            human,
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_from,
            rev_from + 1,
            now_ms,
            KernelDomainEvent::NonCodeDecisionAdopted {
                winner_attempt_id: attempt_id,
                base_tree_oid: base_tree_oid.to_string(),
                candidate_tree_oid: candidate_tree_oid.to_string(),
                completion_kind: CompletionKind::NonCodeDecision,
                decision_summary: decision_summary.to_string(),
            },
        ));
        let winner_attn_keys = self.wal.peek_open_attentions(attempt_id)?;
        for key in winner_attn_keys {
            envs.push(self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_from + 1,
                rev_from + 1,
                now_ms,
                KernelDomainEvent::AttentionResolved {
                    key,
                    resolution: "non-code decision adopted".to_string(),
                },
            ));
        }

        let mut cancelled_ids = Vec::with_capacity(siblings.len());
        for (sib_id, prev_state, sib_rev, sib_epoch) in siblings {
            cancelled_ids.push(sib_id);
            clear_ids.push(sib_id.0);
            envs.push(self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
                Some(wid),
                Some(sib_id),
                sib_rev,
                sib_rev + 1,
                now_ms,
                KernelDomainEvent::AttemptStateChanged {
                    from: prev_state,
                    to: AttemptState::Cancelled,
                    epoch: sib_epoch,
                    reason: None,
                },
            ));
            let sib_attn_keys = self.wal.peek_open_attentions(sib_id)?;
            for key in sib_attn_keys {
                envs.push(self.build_envelope(
                    Principal::Kernel,
                    Some(target_ref.clone()),
                    Some(wid),
                    Some(sib_id),
                    sib_rev + 1,
                    sib_rev + 1,
                    now_ms,
                    KernelDomainEvent::AttentionResolved {
                        key,
                        resolution: "sibling cancelled after adoption".to_string(),
                    },
                ));
            }
        }

        envs.push(self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(wid),
            None,
            1,
            2,
            now_ms,
            KernelDomainEvent::WorkStateChanged {
                from: WorkState::Running,
                to: WorkState::Succeeded,
                winner_attempt_id: Some(attempt_id),
            },
        ));

        // T1.4/#15: Unlock downstream Blocked DAG dependents whose deps are ALL Succeeded.
        let now_runnable: Vec<(WorkItemId, TargetRef)> = self
            .work_items
            .values()
            .filter(|w| {
                w.state == WorkState::Blocked
                    && w.dependencies.iter().all(|d| {
                        *d == wid
                            || self
                                .work_items
                                .get(d)
                                .map(|dw| dw.state == WorkState::Succeeded)
                                .unwrap_or(false)
                    })
            })
            .map(|w| (w.id, w.target_ref.clone()))
            .collect();
        for (rid, rtgt) in &now_runnable {
            envs.push(self.build_envelope(
                Principal::Kernel,
                Some(rtgt.clone()),
                Some(*rid),
                None,
                1,
                2,
                now_ms,
                KernelDomainEvent::WorkStateChanged {
                    from: WorkState::Blocked,
                    to: WorkState::Runnable,
                    winner_attempt_id: None,
                },
            ));
        }

        for env in &mut envs {
            env.transaction_id = tx_id;
        }
        self.wal
            .append_events_and_clear_attentions_atomic(&envs, &clear_ids)?;
        self.merge_queue.record_adopted_winner(wid, attempt_id)?;
        for env in envs {
            self.record_already_persisted(env);
        }

        if let Some(a) = self.attempts.get_mut(&attempt_id) {
            a.state = AttemptState::Integrated;
            a.state_revision = rev_from + 1;
        }
        if let Some(lease) = self.active_leases.remove(&attempt_id) {
            let _ = self.workspaces.release_to_retained(lease);
        }
        for sib_id in &cancelled_ids {
            if let Some(s) = self.attempts.get_mut(sib_id) {
                s.state = AttemptState::Cancelled;
                s.state_revision += 1;
            }
            if let Some(sib_lease) = self.active_leases.remove(sib_id) {
                let _ = self.workspaces.release_to_retained(sib_lease);
            }
        }
        if let Some(w) = self.work_items.get_mut(&wid) {
            w.state = WorkState::Succeeded;
            w.winner_attempt_id = Some(attempt_id);
            w.completion_kind = Some(CompletionKind::NonCodeDecision);
        }
        for (rid, _) in now_runnable {
            if let Some(rw) = self.work_items.get_mut(&rid) {
                rw.state = WorkState::Runnable;
            }
        }
        Ok(cancelled_ids)
    }

    /// Resolves and persists `AttentionResolved` for every open attention item on an attempt (E5/F12).
    pub fn resolve_all_open_attentions_for_attempt(
        &mut self,
        attempt_id: AttemptId,
        resolution: &str,
        now_ms: u64,
    ) -> Result<usize, KernelError> {
        let keys = self.wal.peek_open_attentions(attempt_id)?;
        if keys.is_empty() {
            return Ok(0);
        }
        let (wid, target_ref, rev) = self
            .attempts
            .get(&attempt_id)
            .map(|a| {
                let tgt = self
                    .work_items
                    .get(&a.work_item_id)
                    .map(|w| w.target_ref.clone());
                (Some(a.work_item_id), tgt, a.state_revision)
            })
            .unwrap_or((None, None, 0));
        let mut envs = Vec::with_capacity(keys.len());
        for key in &keys {
            envs.push(self.build_envelope(
                Principal::Kernel,
                target_ref.clone(),
                wid,
                Some(attempt_id),
                rev,
                rev,
                now_ms,
                KernelDomainEvent::AttentionResolved {
                    key: key.clone(),
                    resolution: resolution.to_string(),
                },
            ));
        }
        self.wal
            .append_events_and_clear_attentions_atomic(&envs, &[attempt_id.0])?;
        for env in envs {
            self.record_already_persisted(env);
        }
        Ok(keys.len())
    }
}
