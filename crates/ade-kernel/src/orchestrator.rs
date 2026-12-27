use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ade_harness::SandboxProvider;
use ade_policy::{
    arbiter::{self, AuthenticatedHumanDecision},
    evaluate_action, AuthorizationDecision, CapSet, CapabilityTree, PolicyAmendmentProof,
    PolicyEvalContext, ScopedGrant,
};
use ade_proto::{
    ActionClass, ActionManifest, ArtifactRef, AttentionRequired, AttemptEpoch, AttemptId,
    AttemptState, EffectId, EffectPhase, EventEnvelope, GitOpClass, GrantId, KernelDomainEvent,
    Principal, RepoId, RequestId, SandboxTier, SessionRef, SpanId, TargetRef, TokenId, TrustLevel,
    VerifyOutcome, WaitReason, WorkItemId, WorkState, WorkspaceId, WorkspaceState,
};
use ade_workspace::{
    compute_working_tree_oid, detect_default_target_ref,
    git_safe::verify_no_untrusted_local_git_config, git_stdout, run_safe_git, CloneStrategy,
    ExclusiveWorktreeLease, PrivateIntegrationRepo, WorkspaceError, WorkspaceLayout,
    WorkspaceManager,
};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;

use crate::credentials::{AttemptMachine, QueuedState};
use crate::error::KernelError;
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
/// Valid ONLY for the exact `(tree_oid, base_oid, policy_revision, lease_generation)` approved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovedProtectedProof {
    pub tree_oid: String,
    pub base_oid: Option<String>,
    pub policy_revision: u64,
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
    policy_revision: u64,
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
}

pub enum PrepareVerifyResult {
    Ready(Box<PreparedVerification>),
    Blocked(VerifyOutcome),
}

pub enum FinalizeVerifyStep {
    Completed(VerifyOutcome),
    NeedsReverify(Box<PreparedVerification>),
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
    pub spawn_budget_remaining: u32,
    pub winner_attempt_id: Option<AttemptId>,
    pub verify_recipe: Option<VerificationRecipe>,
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
}

/// Core ADE v2.0 microkernel orchestrating WorkItems, Attempts, Policy, Workspaces,
/// Verification, MergeQueue, Two-Phase Effects, SQLite WAL, and non-blocking event broadcast.
pub struct Kernel {
    pub repo_id: RepoId,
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
    pub policy_revision: u64,
    pub protected_branch_patterns: Vec<String>,
    pub extra_recipe_paths: Vec<String>,
    pub work_items: BTreeMap<WorkItemId, WorkItemRecord>,
    pub attempts: BTreeMap<AttemptId, AttemptRecord>,
    active_leases: BTreeMap<AttemptId, ExclusiveWorktreeLease>,
    next_seq: u64,
    next_work_id: u64,
    next_attempt_id: u64,
    next_req_id: u64,
    next_token_id: u64,
    next_grant_id: u64,
    next_effect_id: u64,
    next_verify_id: u64,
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
        let canon_repo = std::fs::canonicalize(&layout.canonical_repo)?;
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
        let mut replayed_events = Vec::with_capacity(raw_rows.len());
        let mut max_seq = 0u64;
        let mut max_work = 0u64;
        let mut max_attempt = 0u64;
        let mut max_req = 0u64;
        let mut max_tok = 0u64;
        let mut max_grant = 0u64;
        let mut max_effect = 0u64;
        let mut max_verify = 0u64;
        let mut max_ws_id = 0u64;
        let mut max_ws_gen = 0u64;

        for (seq_id, schema_ver, json_str) in raw_rows {
            if schema_ver > EventEnvelope::CURRENT_SCHEMA_VERSION {
                return Err(KernelError::RecoveryBlocked(format!(
                    "unsupported WAL schema_version {schema_ver} at seq {seq_id}"
                )));
            }
            let env: EventEnvelope = serde_json::from_str(&json_str)?;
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
                }
                KernelDomainEvent::ScopedGrantUsedAndEffectIntent {
                    grant_id,
                    effect_id,
                    ..
                } => {
                    max_grant = max_grant.max(grant_id.0);
                    max_effect = max_effect.max(effect_id.0);
                }
                KernelDomainEvent::EffectPhaseChanged { effect_id, .. } => {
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
            replayed_events.push(env);
        }

        let grants = wal.load_scoped_grants()?;
        for g in &grants {
            max_grant = max_grant.max(g.grant_id.0);
        }

        let workspaces = WorkspaceManager::new_with_watermarks(
            &workspaces_dir,
            strategy,
            max_ws_id.saturating_add(1),
            max_ws_gen.saturating_add(1),
        )?;
        let (events_tx, _) = broadcast::channel(1024);

        let mut kernel = Self {
            repo_id,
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
            policy_revision: 1,
            protected_branch_patterns: Vec::new(),
            extra_recipe_paths: Vec::new(),
            work_items: BTreeMap::new(),
            attempts: BTreeMap::new(),
            active_leases: BTreeMap::new(),
            next_seq: max_seq.saturating_add(1),
            next_work_id: max_work.saturating_add(1),
            next_attempt_id: max_attempt.saturating_add(1),
            next_req_id: max_req.saturating_add(1),
            next_token_id: max_tok.saturating_add(1),
            next_grant_id: max_grant.saturating_add(1),
            next_effect_id: max_effect.saturating_add(1),
            next_verify_id: max_verify.saturating_add(1),
            events_tx,
            event_log: Vec::new(),
        };

        kernel.hydrate_from_replayed_events(replayed_events);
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
                } => {
                    if let Some(wid) = ev.work_item_id {
                        self.work_items.insert(
                            wid,
                            WorkItemRecord {
                                id: wid,
                                repo_id: ev.repo_id,
                                target_ref: ev
                                    .target_ref
                                    .clone()
                                    .unwrap_or_else(|| self.default_target_ref.clone()),
                                title: title.clone(),
                                state: WorkState::Blocked,
                                spec_revision: *spec_revision,
                                payload_hash: *payload_hash,
                                trust: *trust,
                                dependencies: dependencies.clone(),
                                spawn_budget_remaining: 0,
                                winner_attempt_id: None,
                                verify_recipe: None,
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
                        // F-06 fail-closed conservative default: NEVER re-seed DEFAULT_LOCAL_SAFE on replay!
                        match parent_attempt_id {
                            Some(pid) => {
                                let _ = self.cap_tree.insert_child(
                                    aid,
                                    *pid,
                                    CapSet::BOTTOM,
                                    CapSet::BOTTOM,
                                );
                            }
                            None => self.cap_tree.insert_root(aid, CapSet::BOTTOM),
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
                                max_turns: 20,
                                turns_used: 0,
                                max_cooldown_retries: 3,
                                cooldown_retries_used: 0,
                                reverify_budget: 2,
                                command_seq: 0,
                                queued_steers: Vec::new(),
                                depth,
                                max_depth: 3,
                                active_wall_ms: 0,
                                active_wall_timeout_ms: 3_600_000,
                                cooldown_deadline_ms: ev.timestamp_ms.saturating_add(3_600_000),
                                session_ref: None,
                                approved_protected_proof: None,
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
                KernelDomainEvent::PolicyAmended { new_revision, .. } => {
                    self.policy_revision = self.policy_revision.max(*new_revision);
                }
                _ => {}
            }
            self.event_log.push(ev);
        }

        for (ws_id, (repo_id, ws_state, gen, base_oid)) in replayed_ws {
            if ws_state != WorkspaceState::Absent {
                self.workspaces
                    .register_replayed_quarantined(ws_id, repo_id, gen, base_oid);
            }
        }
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
        principal: Principal,
        target_ref: Option<TargetRef>,
        work_item_id: Option<WorkItemId>,
        attempt_id: Option<AttemptId>,
        rev_from: u64,
        rev_to: u64,
        now_ms: u64,
        payload: KernelDomainEvent,
    ) -> EventEnvelope {
        let seq = self.next_seq;
        self.next_seq += 1;
        EventEnvelope {
            schema_version: EventEnvelope::CURRENT_SCHEMA_VERSION,
            event_id: seq,
            seq_id: seq,
            command_id: None,
            causation_id: None,
            transaction_id: seq,
            span_id: SpanId(seq),
            parent_span_id: None,
            correlation_id: None,
            principal,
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
        self.wal.append_event(&env)?;
        self.event_log.push(env.clone());
        // Non-blocking send: slow read-plane consumers NEVER block kernel writes (T9).
        let _ = self.events_tx.send(env);
        Ok(())
    }

    fn record_already_persisted(&mut self, env: EventEnvelope) {
        self.event_log.push(env.clone());
        let _ = self.events_tx.send(env);
    }

    fn hash_payload(title: &str) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(title.as_bytes());
        h.finalize().into()
    }

    pub fn create_work_item(
        &mut self,
        title: impl Into<String>,
        target_ref: TargetRef,
        trust: TrustLevel,
        dependencies: Vec<WorkItemId>,
        spawn_budget: u32,
        now_ms: u64,
    ) -> Result<WorkItemId, KernelError> {
        let title = title.into();
        let id = WorkItemId(self.next_work_id);
        self.next_work_id += 1;

        for dep in &dependencies {
            if !self.work_items.contains_key(dep) {
                return Err(KernelError::NotFound(format!(
                    "dependency work item {}",
                    dep.0
                )));
            }
            if self.reaches(*dep, id) {
                return Err(KernelError::DagCycle(id.0));
            }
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
        let payload_hash = Self::hash_payload(&title);
        self.work_items.insert(
            id,
            WorkItemRecord {
                id,
                repo_id: self.repo_id,
                target_ref: target_ref.clone(),
                title: title.clone(),
                state: init_state,
                spec_revision: 1,
                payload_hash,
                trust,
                dependencies: dependencies.clone(),
                spawn_budget_remaining: spawn_budget,
                winner_attempt_id: None,
                verify_recipe: None,
            },
        );

        let e1 = self.build_envelope(
            Principal::Kernel,
            Some(target_ref.clone()),
            Some(id),
            None,
            0,
            1,
            now_ms,
            KernelDomainEvent::WorkItemCreated {
                title,
                spec_revision: 1,
                payload_hash,
                trust,
                dependencies,
            },
        );
        self.emit(e1)?;
        let e2 = self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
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
        );
        self.emit(e2)?;
        Ok(id)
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
                .get_mut(&work_item_id)
                .ok_or_else(|| KernelError::NotFound(format!("work item {}", work_item_id.0)))?;
            if w.state == WorkState::Blocked {
                return Err(KernelError::InvalidState(format!(
                    "work item {} dependencies not Succeeded",
                    work_item_id.0
                )));
            }
            if w.spawn_budget_remaining == 0 {
                return Err(KernelError::SpawnBudgetExhausted(work_item_id.0));
            }
            w.spawn_budget_remaining -= 1;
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
                max_turns: 20,
                turns_used: 0,
                max_cooldown_retries: 3,
                cooldown_retries_used: 0,
                reverify_budget: 2,
                command_seq: 0,
                queued_steers: Vec::new(),
                depth,
                max_depth,
                active_wall_ms: 0,
                active_wall_timeout_ms: 3_600_000,
                cooldown_deadline_ms: now_ms.saturating_add(3_600_000),
                session_ref: None,
                approved_protected_proof: None,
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
    /// - Otherwise: transitions to `WaitingHuman` + `AttentionRequired(RateLimitExhausted)`.
    pub fn handle_rate_limit_or_offline(
        &mut self,
        attempt_id: AttemptId,
        reason: &str,
        auth_expired: bool,
        retry_after_ms: Option<u64>,
        now_ms: u64,
    ) -> Result<AttemptState, KernelError> {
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
                    reason: Some(WaitReason::RateLimitExhausted),
                },
            );
            self.emit(e_st)?;
            let _ = retry_after_ms;
            return Ok(AttemptState::Cooldown);
        }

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
                reason: Some(WaitReason::RateLimitExhausted),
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
                    dedupe_key: format!("rate-limit-exhausted:{}", attempt_id.0),
                    reason: WaitReason::RateLimitExhausted,
                    blocking: true,
                    work_item_id: Some(wid),
                    attempt_id: Some(attempt_id),
                    request_id: None,
                    summary: format!(
                        "Rate limit / offline cooldown exhausted ({reason}); retry_after_ms={retry_after_ms:?}"
                    ),
                    manifest_digest_hex: None,
                    protected_paths: Vec::new(),
                },
            },
        );
        self.emit(e_att)?;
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
        let (
            wid,
            target_ref,
            work_title,
            from_state,
            rev_from,
            epoch,
            session_ref,
            within_budget,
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
            let within = a.active_wall_ms < a.active_wall_timeout_ms && a.turns_used < a.max_turns;
            (
                w.id,
                w.target_ref.clone(),
                w.title.clone(),
                a.state,
                a.state_revision,
                a.epoch,
                a.session_ref.clone(),
                within,
                a.spec_revision,
                a.base_oid.clone(),
                a.candidate_oid.clone(),
                a.last_diff_summary.clone(),
            )
        };

        let rev_to = rev_from + 1;
        if !within_budget {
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
        }

        if native_resume_ok {
            if let Some(sref) = session_ref {
                {
                    let a = self.attempts.get_mut(&attempt_id).unwrap();
                    a.state = AttemptState::Executing;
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
                        to: AttemptState::Executing,
                        epoch,
                        reason: None,
                    },
                );
                self.emit(e_st)?;
                self.sync_work_item_running(wid, attempt_id, now_ms)?;
                return Ok(ResumeStrategy::NativeSessionResume(sref));
            }
        }

        {
            let a = self.attempts.get_mut(&attempt_id).unwrap();
            a.state = AttemptState::Executing;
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
                to: AttemptState::Executing,
                epoch,
                reason: None,
            },
        );
        self.emit(e_st)?;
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
        let non_terminal: Vec<AttemptState> = self
            .attempts
            .values()
            .filter(|a| a.work_item_id == wid && !a.state.is_terminal())
            .map(|a| a.state)
            .collect();
        if non_terminal.is_empty()
            || !non_terminal
                .iter()
                .all(|s| *s == AttemptState::WaitingHuman)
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
            if a.state.is_terminal() {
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

    /// Fetches the current candidate commit from an Attempt's isolated workspace, emits `DiffUpdated`,
    /// and raises `AttentionRequired` ONLY when the Attempt is still `Executing` (F-14).
    pub fn record_candidate_diff_and_attention(
        &mut self,
        attempt_id: AttemptId,
        summary_note: &str,
        sandbox_tier: SandboxTier,
        now_ms: u64,
    ) -> Result<Vec<String>, KernelError> {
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
            ade_policy::find_protected_paths(&fetched.changed_paths, &self.extra_recipe_paths);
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
                policy_revision: self.policy_revision,
                affected_paths: protected_hits.clone(),
            };
            let _ = self.request_action(attempt_id, manifest, sandbox_tier, now_ms)?;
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
                        dedupe_key: format!("review-ready:{}", attempt_id.0),
                        reason: WaitReason::Approval,
                        blocking: false,
                        work_item_id: Some(wid),
                        attempt_id: Some(attempt_id),
                        request_id: None,
                        summary: format!(
                            "Ready for review & merge ({} changed file(s)): {summary_note}",
                            fetched.changed_paths.len()
                        ),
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

    pub fn issue_scoped_grant(
        &mut self,
        decision: &AuthenticatedHumanDecision,
        action_class: ActionClass,
        target_pattern: String,
        max_uses: u32,
        expires_at_ms: u64,
        now_ms: u64,
    ) -> Result<GrantId, KernelError> {
        let gid = GrantId(self.next_grant_id);
        self.next_grant_id += 1;
        let grant = ScopedGrant::new(
            gid,
            action_class,
            target_pattern.clone(),
            max_uses,
            expires_at_ms,
            self.policy_revision,
            Principal::Human(decision.principal().to_string()),
            &self.protected_branch_patterns,
        )?;
        let env = self.build_envelope(
            Principal::Human(decision.principal().to_string()),
            None,
            None,
            None,
            self.policy_revision,
            self.policy_revision,
            now_ms,
            KernelDomainEvent::ScopedGrantIssued {
                grant_id: gid,
                action_class,
                target_pattern,
                max_uses,
                expires_at_ms,
                policy_revision: self.policy_revision,
            },
        );
        self.wal.persist_scoped_grant(&grant, &env)?;
        self.record_already_persisted(env);
        self.grants.push(grant);
        Ok(gid)
    }

    pub fn amend_policy(
        &mut self,
        decision: &AuthenticatedHumanDecision,
        proof: &PolicyAmendmentProof,
        summary: String,
        now_ms: u64,
    ) -> Result<u64, KernelError> {
        let _delta = proof.validate(self.policy_revision)?;
        let old_rev = self.policy_revision;
        let new_rev = old_rev + 1;
        self.policy_revision = new_rev;
        let env = self.build_envelope(
            Principal::Human(decision.principal().to_string()),
            None,
            None,
            None,
            old_rev,
            new_rev,
            now_ms,
            KernelDomainEvent::PolicyAmended {
                old_revision: old_rev,
                new_revision: new_rev,
                summary,
            },
        );
        self.emit(env)?;
        Ok(new_rev)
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

        let branch = format!("ade/attempt-{}", attempt_id.0);
        let ws_id = self
            .workspaces
            .provision(self.repo_id, &self.authoritative_repo, &branch)?;
        let lease = self
            .workspaces
            .acquire_lease(ws_id, Principal::Attempt(attempt_id), epoch)?;
        let ws_path = lease.path().to_path_buf();
        let gen = lease.generation();
        let base_oid = self.workspaces.base_oid(ws_id).unwrap_or("").to_string();
        self.active_leases.insert(attempt_id, lease);

        let rev_from;
        let rev_to;
        {
            let a = self.attempts.get_mut(&attempt_id).unwrap();
            rev_from = a.state_revision;
            rev_to = rev_from + 1;
            a.state_revision = rev_to;
            a.state = AttemptState::Executing;
            a.workspace_id = Some(ws_id);
            a.initial_base_oid = Some(base_oid.clone());
            a.base_oid = Some(base_oid.clone());
        }
        let prev_work_state = self
            .work_items
            .get(&wid)
            .map(|w| w.state)
            .unwrap_or(WorkState::Runnable);
        if let Some(w) = self.work_items.get_mut(&wid) {
            w.state = WorkState::Running;
        }

        let e_ws = self.build_envelope(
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
                base_oid: Some(base_oid),
            },
        );
        self.emit(e_ws)?;
        let e_st = self.build_envelope(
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
        );
        self.emit(e_st)?;
        if prev_work_state != WorkState::Running {
            let e_work = self.build_envelope(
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
            );
            self.emit(e_work)?;
        }
        Ok((ws_id, ws_path))
    }

    pub fn next_request_id(&mut self) -> RequestId {
        let id = RequestId(self.next_req_id);
        self.next_req_id += 1;
        id
    }

    /// Evaluates a capability request: either atomically deducts an eligible `ScopedGrant` (`Tx1`),
    /// or freezes the Attempt in `WaitingHuman(Approval)` and posts `AttentionRequired` to inbox.
    #[allow(clippy::too_many_arguments)]
    pub fn request_action(
        &mut self,
        attempt_id: AttemptId,
        manifest: ActionManifest,
        sandbox_tier: SandboxTier,
        now_ms: u64,
    ) -> Result<Option<EffectId>, KernelError> {
        let (wid, trust, target_ref, rev_from) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            if a.state != AttemptState::Executing {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} must be Executing",
                    attempt_id.0
                )));
            }
            let w = self.work_items.get(&a.work_item_id).unwrap();
            (w.id, w.trust, w.target_ref.clone(), a.state_revision)
        };

        let eff_cap = self.cap_tree.effective_cap(attempt_id)?;
        let decision = {
            let ctx = PolicyEvalContext {
                effective_cap: eff_cap,
                trust,
                sandbox_tier,
                policy_revision: self.policy_revision,
                now_ms,
                protected_branch_patterns: &self.protected_branch_patterns,
                extra_recipe_paths: &self.extra_recipe_paths,
                grants: &self.grants,
            };
            evaluate_action(&manifest, &ctx)
        };

        match decision {
            AuthorizationDecision::AuthorizedByScopedGrant { grant_id, .. } => {
                let effect_id = EffectId(self.next_effect_id);
                self.next_effect_id += 1;
                let ef = EffectRecord {
                    effect_id,
                    attempt_id,
                    action_class: manifest.action_class,
                    target_resource: manifest.target_resource.clone(),
                    operation_id: format!("op-{}-{}", attempt_id.0, effect_id.0),
                    phase: EffectPhase::Intent,
                    detail: format!("scoped grant {}", grant_id.0),
                };
                let seq = self.next_seq;
                self.next_seq += 1;
                let grant_idx = self
                    .grants
                    .iter()
                    .position(|g| g.grant_id == grant_id)
                    .ok_or_else(|| KernelError::NotFound(format!("grant {}", grant_id.0)))?;
                let env = EventEnvelope {
                    schema_version: EventEnvelope::CURRENT_SCHEMA_VERSION,
                    event_id: seq,
                    seq_id: seq,
                    command_id: None,
                    causation_id: None,
                    transaction_id: seq,
                    span_id: SpanId(seq),
                    parent_span_id: None,
                    correlation_id: None,
                    principal: Principal::Kernel,
                    repo_id: self.repo_id,
                    target_ref: Some(target_ref),
                    work_item_id: Some(wid),
                    attempt_id: Some(attempt_id),
                    state_revision_from: rev_from,
                    state_revision_to: rev_from,
                    timestamp_ms: now_ms,
                    payload: KernelDomainEvent::ScopedGrantUsedAndEffectIntent {
                        grant_id,
                        effect_id,
                        action_class: manifest.action_class,
                        target_resource: manifest.target_resource.clone(),
                        remaining_uses: self.grants[grant_idx].remaining_uses.saturating_sub(1),
                    },
                };
                self.wal.tx1_deduct_scoped_grant_and_record_intent(
                    &mut self.grants[grant_idx],
                    manifest.action_class,
                    &manifest.target_resource,
                    self.policy_revision,
                    now_ms,
                    &self.protected_branch_patterns,
                    &ef,
                    &env,
                )?;
                self.record_already_persisted(env);
                Ok(Some(effect_id))
            }
            AuthorizationDecision::RequireHumanApproval { reason, .. }
            | AuthorizationDecision::Deny { reason } => {
                // F-02: Capture authoritative T1 working tree OID at request_action time
                // so approve_one_shot can reject any TOCTOU tree mutation between request & approval!
                let live_tree = self
                    .attempts
                    .get(&attempt_id)
                    .and_then(|a| a.workspace_id)
                    .and_then(|ws| self.workspaces.path(ws))
                    .and_then(|p| compute_working_tree_oid(p).ok());
                let manifest_is_hex_oid = manifest.tree_oid.len() == 40
                    && manifest.tree_oid.chars().all(|c| c.is_ascii_hexdigit());
                if manifest_is_hex_oid {
                    if let Some(ref lt) = live_tree {
                        if lt != &manifest.tree_oid {
                            return Err(KernelError::InvalidState(
                                "manifest tree_oid does not match live workspace tree".to_string(),
                            ));
                        }
                    }
                }
                let frozen_t1_tree = if manifest_is_hex_oid {
                    manifest.tree_oid.clone()
                } else {
                    live_tree.unwrap_or_else(|| manifest.tree_oid.clone())
                };

                let protected_paths = ade_policy::find_protected_paths(
                    &manifest.affected_paths,
                    &self.extra_recipe_paths,
                );
                let digest_hex = manifest.canonical_digest_hex();
                let req_id = manifest.request_id;
                let rev_to = rev_from + 1;
                {
                    let a = self.attempts.get_mut(&attempt_id).unwrap();
                    a.state = AttemptState::WaitingHuman;
                    a.state_revision = rev_to;
                    a.pending_manifest = Some(manifest.clone());
                    a.pending_approval_tree_oid = Some(frozen_t1_tree);
                }
                let e_req = self.build_envelope(
                    Principal::Attempt(attempt_id),
                    Some(target_ref.clone()),
                    Some(wid),
                    Some(attempt_id),
                    rev_from,
                    rev_to,
                    now_ms,
                    KernelDomainEvent::ApprovalRequested {
                        request_id: req_id,
                        manifest,
                        protected_paths: protected_paths.clone(),
                    },
                );
                self.emit(e_req)?;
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
                            dedupe_key: format!("approval:{}:{}", attempt_id.0, req_id.0),
                            reason: WaitReason::Approval,
                            blocking: true,
                            work_item_id: Some(wid),
                            attempt_id: Some(attempt_id),
                            request_id: Some(req_id),
                            summary: reason,
                            manifest_digest_hex: Some(digest_hex),
                            protected_paths,
                        },
                    },
                );
                self.emit(e_att)?;
                Ok(None)
            }
            AuthorizationDecision::AutoAllow { .. } => {
                let effect_id = EffectId(self.next_effect_id);
                self.next_effect_id += 1;
                let ef = EffectRecord {
                    effect_id,
                    attempt_id,
                    action_class: manifest.action_class,
                    target_resource: manifest.target_resource.clone(),
                    operation_id: format!("op-{}-{}", attempt_id.0, effect_id.0),
                    phase: EffectPhase::Intent,
                    detail: "auto-allowed low-risk write".to_string(),
                };
                let seq = self.next_seq;
                self.next_seq += 1;
                let env = EventEnvelope {
                    schema_version: EventEnvelope::CURRENT_SCHEMA_VERSION,
                    event_id: seq,
                    seq_id: seq,
                    command_id: None,
                    causation_id: None,
                    transaction_id: seq,
                    span_id: SpanId(seq),
                    parent_span_id: None,
                    correlation_id: None,
                    principal: Principal::Kernel,
                    repo_id: self.repo_id,
                    target_ref: Some(target_ref),
                    work_item_id: Some(wid),
                    attempt_id: Some(attempt_id),
                    state_revision_from: rev_from,
                    state_revision_to: rev_from,
                    timestamp_ms: now_ms,
                    payload: KernelDomainEvent::EffectPhaseChanged {
                        effect_id,
                        from: EffectPhase::Intent,
                        to: EffectPhase::Intent,
                        detail: "auto-allow intent".to_string(),
                    },
                };
                self.wal.tx1_record_auto_allow_intent(&ef, &env)?;
                self.record_already_persisted(env);
                Ok(Some(effect_id))
            }
        }
    }

    /// Authenticated human OneShotApproval: mints single-use `ApprovalToken`, atomically consumes
    /// it in `Tx1` alongside `EffectRecord(Intent)`, binds the exact workspace tree/base/policy/lease
    /// proof (F-02), and returns the Attempt strictly to `Executing`.
    pub fn approve_one_shot(
        &mut self,
        decision: &AuthenticatedHumanDecision,
        attempt_id: AttemptId,
        request_id: RequestId,
        expires_at_ms: u64,
        now_ms: u64,
    ) -> Result<EffectId, KernelError> {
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

        let token_id = TokenId(self.next_token_id);
        self.next_token_id += 1;
        let tok = arbiter::mint_token(decision, token_id, &manifest, expires_at_ms);

        let e_issue = self.build_envelope(
            Principal::Human(decision.principal().to_string()),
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
                policy_revision: manifest.policy_revision,
            },
        );
        self.emit(e_issue)?;

        let effect_id = EffectId(self.next_effect_id);
        self.next_effect_id += 1;
        let ef = EffectRecord {
            effect_id,
            attempt_id,
            action_class: manifest.action_class,
            target_resource: manifest.target_resource.clone(),
            operation_id: format!("op-{}-{}", attempt_id.0, effect_id.0),
            phase: EffectPhase::Intent,
            detail: format!("approved by {}", decision.principal()),
        };
        let rev_to = rev_from + 1;
        let seq = self.next_seq;
        self.next_seq += 1;
        let env_consume = EventEnvelope {
            schema_version: EventEnvelope::CURRENT_SCHEMA_VERSION,
            event_id: seq,
            seq_id: seq,
            command_id: None,
            causation_id: None,
            transaction_id: seq,
            span_id: SpanId(seq),
            parent_span_id: None,
            correlation_id: None,
            principal: Principal::Human(decision.principal().to_string()),
            repo_id: self.repo_id,
            target_ref: Some(target_ref.clone()),
            work_item_id: Some(wid),
            attempt_id: Some(attempt_id),
            state_revision_from: rev_from,
            state_revision_to: rev_to,
            timestamp_ms: now_ms,
            payload: KernelDomainEvent::TokenConsumedAndEffectIntent {
                token_id,
                request_id,
                epoch: manifest.attempt_epoch,
                policy_revision: manifest.policy_revision,
                effect_id,
                action_class: manifest.action_class,
                target_resource: manifest.target_resource.clone(),
            },
        };
        self.wal
            .tx1_consume_token_and_record_intent(tok, &manifest, &ef, &env_consume, now_ms)?;
        self.record_already_persisted(env_consume);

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
                policy_revision: self.policy_revision,
                lease_generation: bound_lease_gen,
                paths: norm_paths,
            });
        }
        let e_res = self.build_envelope(
            Principal::Human(decision.principal().to_string()),
            Some(target_ref),
            Some(wid),
            Some(attempt_id),
            rev_to,
            rev_to,
            now_ms,
            KernelDomainEvent::AttentionResolved {
                dedupe_key: format!("approval:{}:{}", attempt_id.0, request_id.0),
                resolution: "approved".to_string(),
            },
        );
        self.emit(e_res)?;
        self.sync_work_item_running(wid, attempt_id, now_ms)?;
        Ok(effect_id)
    }

    pub fn comment_and_reject(
        &mut self,
        decision: &AuthenticatedHumanDecision,
        attempt_id: AttemptId,
        request_id: RequestId,
        comment: String,
        fail_attempt: bool,
        now_ms: u64,
    ) -> Result<(), KernelError> {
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
            Principal::Human(decision.principal().to_string()),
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
            Principal::Human(decision.principal().to_string()),
            Some(target_ref),
            Some(wid),
            Some(attempt_id),
            rev_to,
            rev_to,
            now_ms,
            KernelDomainEvent::AttentionResolved {
                dedupe_key: format!("approval:{}:{}", attempt_id.0, request_id.0),
                resolution: format!("rejected: {comment}"),
            },
        );
        self.emit(e2)?;
        if !fail_attempt {
            self.sync_work_item_running(wid, attempt_id, now_ms)?;
        }
        Ok(())
    }

    pub fn steer_attempt(
        &mut self,
        decision: &AuthenticatedHumanDecision,
        attempt_id: AttemptId,
        instruction: String,
        now_ms: u64,
    ) -> Result<u64, KernelError> {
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
            Principal::Human(decision.principal().to_string()),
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
    /// - Returns `(workspace_id, workspace_path, session_ref, next_turn_id)` without incrementing
    ///   `turns_used` (the spawned driver task increments `turns_used` when execution begins).
    pub fn resume_attempt_for_followup(
        &mut self,
        decision: &AuthenticatedHumanDecision,
        attempt_id: AttemptId,
        instruction: &str,
        now_ms: u64,
    ) -> Result<(WorkspaceId, PathBuf, Option<SessionRef>, u32), KernelError> {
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
            )
        };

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

        let rev_to = rev_from + 1;
        let human = Principal::Human(decision.principal().to_string());
        let e_st = self.build_envelope(
            human.clone(),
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
        // F-10: Persist state transition to WAL BEFORE mutating visible Attempt state.
        self.emit(e_st)?;

        {
            let a = self.attempts.get_mut(&attempt_id).unwrap();
            a.command_seq = a.command_seq.saturating_add(1);
            let cmd_seq = a.command_seq;
            a.queued_steers.push((cmd_seq, instruction.to_string()));
            // Invalidate any stale approval manifest/proof before starting a new editing turn (F-02).
            a.pending_manifest = None;
            a.pending_approval_tree_oid = None;
            a.approved_protected_proof = None;
            a.state = AttemptState::Executing;
            a.state_revision = rev_to;
        }

        // F-11: Resolve exact superseded pending approval attention item if one existed.
        if let Some(req_id) = superseded_req_id {
            let e_res_approval = self.build_envelope(
                human.clone(),
                Some(target_ref.clone()),
                Some(wid),
                Some(attempt_id),
                rev_to,
                rev_to,
                now_ms,
                KernelDomainEvent::AttentionResolved {
                    dedupe_key: format!("approval:{}:{}", attempt_id.0, req_id.0),
                    resolution: "superseded-by-followup".to_string(),
                },
            );
            self.emit(e_res_approval)?;
        }

        let e_res = self.build_envelope(
            human,
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            rev_to,
            rev_to,
            now_ms,
            KernelDomainEvent::AttentionResolved {
                dedupe_key: format!("review-ready:{}", attempt_id.0),
                resolution: "resumed-for-followup".to_string(),
            },
        );
        self.emit(e_res)?;

        if work_was_runnable || matches!(self.work_items.get(&wid).map(|w| w.state), Some(WorkState::WaitingHuman)) {
            self.sync_work_item_running(wid, attempt_id, now_ms)?;
        }

        Ok((ws_id, ws_path, session_ref, next_turn_id))
    }

    pub fn abort_attempt(
        &mut self,
        decision: &AuthenticatedHumanDecision,
        attempt_id: AttemptId,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        self.abort_attempt_with_stop_confirmation(decision, attempt_id, true, now_ms)
    }

    /// Cancels an Attempt. Releases its exclusive workspace lease ONLY if `confirmed_stopped == true`;
    /// otherwise transitions into `Cancelling` and holds the lease conservatively (F-07 / T6).
    pub fn abort_attempt_with_stop_confirmation(
        &mut self,
        decision: &AuthenticatedHumanDecision,
        attempt_id: AttemptId,
        confirmed_stopped: bool,
        now_ms: u64,
    ) -> Result<(), KernelError> {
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
        let ev = self.build_envelope(
            Principal::Human(decision.principal().to_string()),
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
        );
        self.emit(ev)?;

        // Resolve any unresolved AttentionRaised items belonging to this aborted attempt
        // so residual cards clear cleanly from ArbiterInboxProjector (preserving T9 replay).
        let mut unresolved_keys: BTreeSet<String> = BTreeSet::new();
        for env in &self.event_log {
            match &env.payload {
                KernelDomainEvent::AttentionRaised { attention }
                    if attention.attempt_id == Some(attempt_id) =>
                {
                    unresolved_keys.insert(attention.dedupe_key.clone());
                }
                KernelDomainEvent::AttentionResolved { dedupe_key, .. } => {
                    unresolved_keys.remove(dedupe_key);
                }
                _ => {}
            }
        }
        for dedupe_key in unresolved_keys {
            let e_res = self.build_envelope(
                Principal::Human(decision.principal().to_string()),
                None,
                Some(wid),
                Some(attempt_id),
                rev_from + 1,
                rev_from + 1,
                now_ms,
                KernelDomainEvent::AttentionResolved {
                    dedupe_key,
                    resolution: "aborted".to_string(),
                },
            );
            self.emit(e_res)?;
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
                        Principal::Human(decision.principal().to_string()),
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
                }
            }
        }
        Ok(())
    }

    pub fn mark_effect_dispatching(
        &mut self,
        effect_id: EffectId,
        attempt_id: AttemptId,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let seq = self.next_seq;
        self.next_seq += 1;
        let env = EventEnvelope {
            schema_version: EventEnvelope::CURRENT_SCHEMA_VERSION,
            event_id: seq,
            seq_id: seq,
            command_id: None,
            causation_id: None,
            transaction_id: seq,
            span_id: SpanId(seq),
            parent_span_id: None,
            correlation_id: None,
            principal: Principal::Kernel,
            repo_id: self.repo_id,
            target_ref: None,
            work_item_id: None,
            attempt_id: Some(attempt_id),
            state_revision_from: 0,
            state_revision_to: 0,
            timestamp_ms: now_ms,
            payload: KernelDomainEvent::EffectPhaseChanged {
                effect_id,
                from: EffectPhase::Intent,
                to: EffectPhase::Dispatching,
                detail: "dispatching".to_string(),
            },
        };
        self.wal.tx2_mark_dispatching(effect_id, &env)?;
        self.record_already_persisted(env);
        Ok(())
    }

    pub fn finalize_effect(
        &mut self,
        effect_id: EffectId,
        attempt_id: AttemptId,
        from: EffectPhase,
        to: EffectPhase,
        detail: &str,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let seq = self.next_seq;
        self.next_seq += 1;
        let env = EventEnvelope {
            schema_version: EventEnvelope::CURRENT_SCHEMA_VERSION,
            event_id: seq,
            seq_id: seq,
            command_id: None,
            causation_id: None,
            transaction_id: seq,
            span_id: SpanId(seq),
            parent_span_id: None,
            correlation_id: None,
            principal: Principal::Kernel,
            repo_id: self.repo_id,
            target_ref: None,
            work_item_id: None,
            attempt_id: Some(attempt_id),
            state_revision_from: 0,
            state_revision_to: 0,
            timestamp_ms: now_ms,
            payload: KernelDomainEvent::EffectPhaseChanged {
                effect_id,
                from,
                to,
                detail: detail.to_string(),
            },
        };
        self.wal.tx3_finalize_effect(effect_id, to, detail, &env)?;
        self.record_already_persisted(env);
        Ok(())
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
            || proof.policy_revision != self.policy_revision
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
            ade_policy::find_protected_paths(changed_paths, &self.extra_recipe_paths);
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
            &self.extra_recipe_paths,
            None,
            None,
        );
        reasons.extend(report.reasons);
        (protected_hits, reasons)
    }

    fn control_plane_denied_read_paths(&self) -> Vec<PathBuf> {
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
    pub fn prepare_candidate_verification(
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
                    policy_revision: self.policy_revision,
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
            policy_revision: self.policy_revision,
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
            prepared.repo_id,
            &prepared.target_ref,
            &prepared.private_integration_path,
            &prepared.base_oid,
            &prepared.head_oid,
            &prepared.tree_oid,
            prepared.policy_revision,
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
        self.finalize_prepared_verification_inner(prepared, vres, env_tier, false, now_ms, None)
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

    fn finalize_prepared_verification_inner(
        &mut self,
        prepared: PreparedVerification,
        mut vres: VerificationExecutionResult,
        env_tier: SandboxTier,
        release_sibling_leases_immediately: bool,
        now_ms: u64,
        shutting_down: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<FinalizeVerifyStep, KernelError> {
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
                    policy_revision: self.policy_revision,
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
                policy_revision: self.policy_revision,
                env_id: format!("{env_tier:?}"),
                evidence_ref: vres.evidence_summary,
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
            if let Some(a) = self.attempts.get_mut(&attempt_id) {
                a.state = target_state;
                a.state_revision = rev_after_ver;
            }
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
            self.emit(e_st)?;
            if target_state == AttemptState::WaitingHuman {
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
                            dedupe_key: format!("flaky-or-infra:{}", attempt_id.0),
                            reason: WaitReason::FlakyOrInfra,
                            blocking: true,
                            work_item_id: Some(wid),
                            attempt_id: Some(attempt_id),
                            request_id: None,
                            summary: format!("Verification ended with {effective_outcome:?}"),
                            manifest_digest_hex: None,
                            protected_paths: Vec::new(),
                        },
                    },
                );
                self.emit(e_att)?;
                self.sync_work_item_waiting_human(wid, attempt_id, now_ms)?;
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

        match self.merge_queue.commit_head(
            wid,
            attempt_id,
            proof,
            self.policy_revision,
            &self.private_integration,
            &self.authoritative_repo,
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
                }

                // F-12 & F-23 WAL ordering: persist MergeCasCommitted receipt FIRST before syncing
                // the checked-out working tree or emitting derived sibling/DAG transitions!
                let e_merge = self.build_envelope(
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
                );
                self.emit(e_merge)?;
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
                let e_int_st = self.build_envelope(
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
                );
                self.emit(e_int_st)?;
                let e_res_review = self.build_envelope(
                    Principal::Kernel,
                    Some(target_ref.clone()),
                    Some(wid),
                    Some(attempt_id),
                    rev_int,
                    rev_int,
                    now_ms,
                    KernelDomainEvent::AttentionResolved {
                        dedupe_key: format!("review-ready:{}", attempt_id.0),
                        resolution: "verified-and-merged".to_string(),
                    },
                );
                self.emit(e_res_review)?;
                let e_win = self.build_envelope(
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
                );
                self.emit(e_win)?;

                // Release exclusive lease of winning attempt to Retained
                if let Some(lease) = self.active_leases.remove(&attempt_id) {
                    let _ = self.workspaces.release_to_retained(lease)?;
                }

                // F-07: Cancel racing Best-of-N siblings (skipping WaitingChildren ancestors).
                // When live drivers may still be running (`!release_sibling_leases_immediately`),
                // transition siblings to `Cancelling` and HOLD their leases until stop confirmation!
                let sibling_target_state = if release_sibling_leases_immediately {
                    AttemptState::Cancelled
                } else {
                    AttemptState::Cancelling
                };
                let siblings: Vec<(AttemptId, AttemptState, AttemptEpoch, u64)> = self
                    .attempts
                    .values()
                    .filter(|a| {
                        a.work_item_id == wid
                            && a.id != attempt_id
                            && !a.state.is_terminal()
                            && !self.is_ancestor_attempt(a.id, attempt_id)
                    })
                    .map(|a| (a.id, a.state, a.epoch, a.state_revision))
                    .collect();
                for (sib, prev_state, sib_epoch, sib_rev) in siblings {
                    self.merge_queue.remove(&self.repo_id, &target_ref, sib);
                    if release_sibling_leases_immediately {
                        if let Some(sib_lease) = self.active_leases.remove(&sib) {
                            let _ = self.workspaces.release_to_retained(sib_lease)?;
                        }
                    }
                    if let Some(sa) = self.attempts.get_mut(&sib) {
                        sa.state = sibling_target_state;
                        sa.state_revision = sib_rev + 1;
                    }
                    let e_sib = self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(wid),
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
                    );
                    self.emit(e_sib)?;
                }

                // Unlock downstream DAG dependents whose deps are ALL Succeeded
                let now_runnable: Vec<WorkItemId> = self
                    .work_items
                    .values()
                    .filter(|w| {
                        w.state == WorkState::Blocked
                            && w.dependencies.iter().all(|d| {
                                self.work_items
                                    .get(d)
                                    .map(|dw| dw.state == WorkState::Succeeded)
                                    .unwrap_or(false)
                            })
                    })
                    .map(|w| w.id)
                    .collect();
                for rid in now_runnable {
                    let rtgt = if let Some(rw) = self.work_items.get_mut(&rid) {
                        rw.state = WorkState::Runnable;
                        Some(rw.target_ref.clone())
                    } else {
                        None
                    };
                    let e_unblock = self.build_envelope(
                        Principal::Kernel,
                        rtgt,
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
                    );
                    self.emit(e_unblock)?;
                }

                Ok(FinalizeVerifyStep::Completed(VerifyOutcome::Passed))
            }
            Err(KernelError::Workspace(WorkspaceError::CasMismatch { .. })) => {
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
                    policy_revision: self.policy_revision,
                    private_integration_path: self.private_integration.path().to_path_buf(),
                    repo_id: self.repo_id,
                    recipe: prepared.recipe,
                    rev_ver: rev_reverify,
                })))
            }
            Err(other) => {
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
            )? {
                FinalizeVerifyStep::Completed(out) => return Ok(out),
                FinalizeVerifyStep::NeedsReverify(next_p) => prepared = *next_p,
            }
        }
    }

    pub fn safe_gc_workspace(
        &mut self,
        ws_id: WorkspaceId,
        confirmed_stopped: bool,
        now_ms: u64,
    ) -> Result<String, KernelError> {
        let backup_ref =
            self.workspaces
                .safe_gc(ws_id, &self.private_integration, confirmed_stopped)?;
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
        let (trust, quarantined) = self.wal.publish_artifact(
            &artifact_ref,
            kind,
            &producer,
            &derived_from,
            content,
            base_trust,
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
}
