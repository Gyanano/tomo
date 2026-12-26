use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ade_harness::SandboxProvider;
use ade_policy::{
    arbiter::{self, AuthenticatedHumanDecision},
    evaluate_action, CapSet, CapabilityTree, PolicyAmendmentProof, PolicyEvalContext, ScopedGrant,
    AuthorizationDecision,
};
use ade_proto::{
    ActionClass, ActionManifest, ArtifactRef, AttentionRequired, AttemptEpoch, AttemptId,
    AttemptState, EffectId, EffectPhase, EventEnvelope, GitOpClass, GrantId, KernelDomainEvent,
    Principal, RepoId, RequestId, SandboxTier, SessionRef, SpanId, TargetRef, TokenId, TrustLevel,
    VerifyOutcome, WaitReason, WorkItemId, WorkState, WorkspaceId, WorkspaceState,
};
use ade_workspace::{
    detect_default_target_ref, git_stdout, run_safe_git, CloneStrategy, ExclusiveWorktreeLease,
    PrivateIntegrationRepo, WorkspaceError, WorkspaceLayout, WorkspaceManager,
};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;

use crate::credentials::{AttemptMachine, QueuedState};
use crate::error::KernelError;
use crate::merge_queue::MergeQueue;
use crate::verify::{
    inspect_anti_tampering, run_sandboxed_verification, HeavyPermitLedger, VerificationRecipe,
};
use crate::wal::{EffectRecord, WalStore};

/// 3-tier long-session suspension & resume strategy (`docs/ade-spec.md` v2.0 §3 Domain 3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResumeStrategy {
    NativeSessionResume(SessionRef),
    ColdStartWithSpecAndDiff { summary: String },
    EscalateToHuman,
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
    pub base_oid: Option<String>,
    pub candidate_oid: Option<String>,
    pub candidate_tree_oid: Option<String>,
    pub pending_manifest: Option<ActionManifest>,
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
    pub approved_protected_paths: BTreeSet<String>,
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
    /// ensuring zero TOMO/ADE runtime files are created inside the target repository.
    pub fn new_with_layout(
        repo_id: RepoId,
        layout: &WorkspaceLayout,
        strategy: CloneStrategy,
        max_heavy_permits: usize,
    ) -> Result<Self, KernelError> {
        std::fs::create_dir_all(&layout.state_dir)?;
        std::fs::create_dir_all(&layout.workspaces_dir)?;
        if layout.private_integration_dir.exists() {
            let _ = std::fs::remove_dir_all(&layout.private_integration_dir);
        }
        let default_target_ref = detect_default_target_ref(&layout.canonical_repo)?;
        Self::init_internal(
            repo_id,
            layout.canonical_repo.clone(),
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
        let private_integration = PrivateIntegrationRepo::init_from(&authoritative_repo, &priv_dir)?;
        let workspaces = WorkspaceManager::new(&workspaces_dir, strategy)?;
        let wal = WalStore::open(&wal_path)?;
        let (events_tx, _) = broadcast::channel(1024);

        Ok(Self {
            repo_id,
            authoritative_repo,
            state_dir,
            workspaces_dir,
            default_target_ref,
            private_integration,
            workspaces,
            wal,
            cap_tree: CapabilityTree::new(CapSet::DEFAULT_LOCAL_SAFE),
            grants: Vec::new(),
            merge_queue: MergeQueue::new(),
            permits: HeavyPermitLedger::new(max_heavy_permits, 1),
            policy_revision: 1,
            protected_branch_patterns: Vec::new(),
            extra_recipe_paths: Vec::new(),
            work_items: BTreeMap::new(),
            attempts: BTreeMap::new(),
            active_leases: BTreeMap::new(),
            next_seq: 1,
            next_work_id: 1,
            next_attempt_id: 1,
            next_req_id: 1,
            next_token_id: 1,
            next_grant_id: 1,
            next_effect_id: 1,
            next_verify_id: 1,
            events_tx,
            event_log: Vec::new(),
        })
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

        // DAG cycle check
        for dep in &dependencies {
            if !self.work_items.contains_key(dep) {
                return Err(KernelError::NotFound(format!("dependency work item {}", dep.0)));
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

        // Notify blocked direct dependents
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

    pub fn spawn_attempt(
        &mut self,
        work_item_id: WorkItemId,
        parent_attempt_id: Option<AttemptId>,
        local_cap: CapSet,
        now_ms: u64,
    ) -> Result<AttemptId, KernelError> {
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

        let (depth, max_depth) = if let Some(pid) = parent_attempt_id {
            let p = self
                .attempts
                .get(&pid)
                .ok_or_else(|| KernelError::NotFound(format!("parent attempt {}", pid.0)))?;
            (p.depth + 1, p.max_depth)
        } else {
            (0, 3)
        };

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
                base_oid: None,
                candidate_oid: None,
                candidate_tree_oid: None,
                pending_manifest: None,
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
                approved_protected_paths: BTreeSet::new(),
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
        let (wid, parent_state, parent_rev, parent_epoch, parent_depth, parent_max_depth) = {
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
            // Acyclic parent chain verification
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
            (
                p.work_item_id,
                p.state,
                p.state_revision,
                p.epoch,
                p.depth,
                p.max_depth,
            )
        };

        let child_depth = parent_depth + 1;
        if child_depth > parent_max_depth {
            return Err(KernelError::InvalidState(format!(
                "delegation depth {child_depth} exceeds max_depth {parent_max_depth}"
            )));
        }

        let (spec_rev, target_ref) = {
            let w = self
                .work_items
                .get_mut(&wid)
                .ok_or_else(|| KernelError::NotFound(format!("work item {}", wid.0)))?;
            if w.spawn_budget_remaining == 0 {
                return Err(KernelError::SpawnBudgetExhausted(wid.0));
            }
            w.spawn_budget_remaining -= 1;
            (w.spec_revision, w.target_ref.clone())
        };

        let child_id = AttemptId(self.next_attempt_id);
        self.next_attempt_id += 1;
        let _machine =
            AttemptMachine::<QueuedState>::new_queued(child_id, wid, AttemptEpoch(1));

        self.cap_tree
            .insert_child(child_id, parent_attempt_id, local_cap, CapSet::TOP)?;

        self.attempts.insert(
            child_id,
            AttemptRecord {
                id: child_id,
                work_item_id: wid,
                parent_attempt_id: Some(parent_attempt_id),
                epoch: AttemptEpoch(1),
                state: AttemptState::Queued,
                state_revision: 0,
                spec_revision: spec_rev,
                workspace_id: None,
                base_oid: None,
                candidate_oid: None,
                candidate_tree_oid: None,
                pending_manifest: None,
                max_turns: 20,
                turns_used: 0,
                max_cooldown_retries: 3,
                cooldown_retries_used: 0,
                reverify_budget: 2,
                command_seq: 0,
                queued_steers: Vec::new(),
                depth: child_depth,
                max_depth: parent_max_depth,
                active_wall_ms: 0,
                active_wall_timeout_ms: 3_600_000,
                cooldown_deadline_ms: now_ms.saturating_add(3_600_000),
                session_ref: None,
                approved_protected_paths: BTreeSet::new(),
            },
        );

        // Release parent execution slot into WaitingChildren per T6
        if parent_state != AttemptState::WaitingChildren {
            let next_rev = parent_rev + 1;
            if let Some(p) = self.attempts.get_mut(&parent_attempt_id) {
                p.state = AttemptState::WaitingChildren;
                p.state_revision = next_rev;
            }
            let e_parent = self.build_envelope(
                Principal::Kernel,
                Some(target_ref.clone()),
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

        let e_child = self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(wid),
            Some(child_id),
            0,
            0,
            now_ms,
            KernelDomainEvent::AttemptCreated {
                parent_attempt_id: Some(parent_attempt_id),
                spec_revision: spec_rev,
                epoch: AttemptEpoch(1),
            },
        );
        self.emit(e_child)?;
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

    /// 3-tier resume from `Cooldown`, `WaitingHuman`, or `Recovering`:
    /// 1. `NativeSessionResume(SessionRef)` when `native_resume_ok && session_ref.is_some()`
    /// 2. `ColdStartWithSpecAndDiff` when within active wall-clock & turn budgets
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
            )
        };

        let rev_to = rev_from + 1;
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
                return Ok(ResumeStrategy::NativeSessionResume(sref));
            }
        }

        if within_budget {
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
            let summary = format!(
                "Cold-start resume for WorkItem #{wid_id} ({work_title}, spec_rev={spec_rev}, base={base:?}, candidate={cand:?})",
                wid_id = wid.0,
                base = base_oid,
                cand = cand_oid,
            );
            return Ok(ResumeStrategy::ColdStartWithSpecAndDiff { summary });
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
                    summary: "Resume budget exhausted; escalating attempt to human arbiter".to_string(),
                    manifest_digest_hex: None,
                    protected_paths: Vec::new(),
                },
            },
        );
        self.emit(e_att)?;
        Ok(ResumeStrategy::EscalateToHuman)
    }

    /// Commits all changes in an isolated workspace working tree (`git add -A && git commit --no-verify`)
    /// if the working tree has staged, unstaged, or untracked changes.
    pub fn commit_working_tree_if_dirty(
        &self,
        ws_path: &Path,
        message: &str,
    ) -> Result<bool, KernelError> {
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

    /// Fetches the current candidate commit from an Attempt's isolated workspace, emits `DiffUpdated`,
    /// and raises `AttentionRequired` (either a frozen `ProtectedPathWrite` approval gate if protected
    /// paths were touched, or a ready-for-review inbox item otherwise).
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
            let ws_id = a
                .workspace_id
                .ok_or_else(|| KernelError::InvalidState("attempt has no workspace".to_string()))?;
            let base_oid = a
                .base_oid
                .clone()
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
        if let Some(a) = self.attempts.get_mut(&attempt_id) {
            a.candidate_oid = Some(fetched.head_oid.clone());
            a.candidate_tree_oid = Some(fetched.tree_oid.clone());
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
                base_oid: fetched.base_oid.clone(),
                candidate_oid: fetched.head_oid.clone(),
                changed_paths: fetched.changed_paths.clone(),
                protected_paths: protected_hits.clone(),
                diff_summary: fetched.diff_text.chars().take(4000).collect(),
            },
        );
        self.emit(e_diff)?;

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
        } else {
            let e_att = self.build_envelope(
                Principal::Kernel,
                Some(target_ref),
                Some(wid),
                Some(attempt_id),
                rev_from,
                rev_from,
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
        }

        Ok(fetched.changed_paths)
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
                return Err(KernelError::InvalidState("upstream DAG not succeeded".to_string()));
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
        let base_oid = self
            .workspaces
            .base_oid(ws_id)
            .unwrap_or("")
            .to_string();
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
            a.base_oid = Some(base_oid.clone());
        }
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
        let e_work = self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(wid),
            Some(attempt_id),
            1,
            2,
            now_ms,
            KernelDomainEvent::WorkStateChanged {
                from: WorkState::Runnable,
                to: WorkState::Running,
                winner_attempt_id: None,
            },
        );
        self.emit(e_work)?;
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
        sandbox_tier: ade_proto::SandboxTier,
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
            AuthorizationDecision::RequireHumanApproval {
                reason,
                ..
            }
            | AuthorizationDecision::Deny { reason } => {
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
    /// it in `Tx1` alongside `EffectRecord(Intent)`, and returns the Attempt strictly to `Executing`.
    pub fn approve_one_shot(
        &mut self,
        decision: &AuthenticatedHumanDecision,
        attempt_id: AttemptId,
        request_id: RequestId,
        expires_at_ms: u64,
        now_ms: u64,
    ) -> Result<EffectId, KernelError> {
        let (wid, target_ref, rev_from, manifest) = {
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
            (w.id, w.target_ref.clone(), a.state_revision, m)
        };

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

        {
            let a = self.attempts.get_mut(&attempt_id).unwrap();
            a.state = AttemptState::Executing;
            a.state_revision = rev_to;
            a.pending_manifest = None;
            for p in &manifest.affected_paths {
                let norm = ade_policy::normalize_repo_path(p)
                    .unwrap_or_else(|| p.to_ascii_lowercase());
                a.approved_protected_paths.insert(norm);
            }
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
                .get_mut(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            let rev_from = a.state_revision;
            let epoch = a.epoch;
            a.pending_manifest = None;
            a.state_revision += 1;
            a.state = if fail_attempt {
                AttemptState::Failed
            } else {
                AttemptState::Executing
            };
            let w = self.work_items.get(&a.work_item_id).unwrap();
            (w.id, w.target_ref.clone(), rev_from, epoch)
        };
        let rev_to = rev_from + 1;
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
                to: if fail_attempt {
                    AttemptState::Failed
                } else {
                    AttemptState::Executing
                },
                epoch,
                reason: Some(WaitReason::Approval),
            },
        );
        self.emit(e1)?;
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
        Ok(cmd_seq)
    }

    pub fn abort_attempt(
        &mut self,
        decision: &AuthenticatedHumanDecision,
        attempt_id: AttemptId,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let (wid, target_ref, from_state, rev_from, epoch, ws_opt) = {
            let a = self
                .attempts
                .get_mut(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            let from_state = a.state;
            let rev_from = a.state_revision;
            let epoch = a.epoch;
            a.pending_manifest = None;
            a.state = AttemptState::Cancelled;
            a.state_revision += 1;
            let w = self.work_items.get(&a.work_item_id).unwrap();
            (w.id, w.target_ref.clone(), from_state, rev_from, epoch, a.workspace_id)
        };
        self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
        if let Some(lease) = self.active_leases.remove(&attempt_id) {
            let _ = self.workspaces.release_to_retained(lease)?;
        } else if let Some(_ws_id) = ws_opt {
            // already released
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
                to: AttemptState::Cancelled,
                epoch,
                reason: None,
            },
        );
        self.emit(ev)?;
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

    /// Fetches candidate from isolated Attempt repo, executes kernel-owned sandboxed verification,
    /// and commits via authoritative Git CAS (T7). Enforces Best-of-N unique winner (T1).
    pub async fn verify_and_merge(
        &mut self,
        attempt_id: AttemptId,
        recipe: &VerificationRecipe,
        sandbox: &dyn SandboxProvider,
        now_ms: u64,
    ) -> Result<VerifyOutcome, KernelError> {
        let (wid, target_ref, ws_id, base_oid, rev_from, epoch) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            if a.state != AttemptState::Executing {
                return Err(KernelError::InvalidState(format!(
                    "attempt {} must be Executing to verify",
                    attempt_id.0
                )));
            }
            let ws_id = a
                .workspace_id
                .ok_or_else(|| KernelError::InvalidState("attempt has no workspace".to_string()))?;
            let base_oid = a
                .base_oid
                .clone()
                .ok_or_else(|| KernelError::InvalidState("attempt has no base_oid".to_string()))?;
            let w = self.work_items.get(&a.work_item_id).unwrap();
            (w.id, w.target_ref.clone(), ws_id, base_oid, a.state_revision, a.epoch)
        };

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
        let approved_paths = self
            .attempts
            .get(&attempt_id)
            .map(|a| a.approved_protected_paths.clone())
            .unwrap_or_default();
        let unapproved_changed_paths: Vec<String> = fetched
            .changed_paths
            .iter()
            .filter(|p| {
                let norm = ade_policy::normalize_repo_path(p)
                    .unwrap_or_else(|| p.to_ascii_lowercase());
                !approved_paths.contains(&norm)
            })
            .cloned()
            .collect();
        let tamper_report = inspect_anti_tampering(
            &fetched.diff_text,
            &unapproved_changed_paths,
            &self.extra_recipe_paths,
            None,
            None,
        );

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
                diff_summary: fetched.diff_text.chars().take(4000).collect(),
            },
        );
        self.emit(e_diff)?;

        // Executing -> Verifying
        let rev_ver = rev_from + 1;
        {
            let a = self.attempts.get_mut(&attempt_id).unwrap();
            a.candidate_oid = Some(fetched.head_oid.clone());
            a.candidate_tree_oid = Some(fetched.tree_oid.clone());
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
                from: AttemptState::Executing,
                to: AttemptState::Verifying,
                epoch,
                reason: None,
            },
        );
        self.emit(e_sub)?;

        let verification_id = format!("ver-{}", self.next_verify_id);
        self.next_verify_id += 1;
        let mut vres = run_sandboxed_verification(
            self.repo_id,
            &target_ref,
            self.private_integration.path(),
            &fetched.base_oid,
            &fetched.head_oid,
            &fetched.tree_oid,
            self.policy_revision,
            recipe,
            sandbox,
            &mut self.permits,
            attempt_id,
            verification_id.clone(),
        )
        .await?;
        vres.anti_tamper_reasons.extend(tamper_report.reasons);

        // A6 anti-tampering gate: never merge suspicious test-skip / recipe-edit / count-drop candidates.
        if !vres.anti_tamper_reasons.is_empty() {
            let reason_text = vres.anti_tamper_reasons.join("; ");
            let rev_tamper = rev_ver + 1;
            {
                let a = self.attempts.get_mut(&attempt_id).unwrap();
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
                    verification_id,
                    base_oid: fetched.base_oid.clone(),
                    candidate_oid: fetched.head_oid.clone(),
                    tree_oid: fetched.tree_oid.clone(),
                    outcome: VerifyOutcome::Invalidated,
                    policy_revision: self.policy_revision,
                    env_id: format!("{:?}", sandbox.tier()),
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
                        protected_paths: protected_hits,
                    },
                },
            );
            self.emit(e_att)?;
            return Ok(VerifyOutcome::Invalidated);
        }

        let verify_outcome: VerifyOutcome = vres.outcome.into();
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
                verification_id,
                base_oid: fetched.base_oid.clone(),
                candidate_oid: fetched.head_oid.clone(),
                tree_oid: fetched.tree_oid.clone(),
                outcome: verify_outcome,
                policy_revision: self.policy_revision,
                env_id: format!("{:?}", sandbox.tier()),
                evidence_ref: vres.evidence_summary,
            },
        );
        self.emit(e_vdone)?;

        let Some(proof) = vres.verified else {
            let target_state = match verify_outcome {
                VerifyOutcome::Flaky | VerifyOutcome::InfraError => AttemptState::WaitingHuman,
                _ => AttemptState::Failed,
            };
            {
                let a = self.attempts.get_mut(&attempt_id).unwrap();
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
                            summary: format!("Verification ended with {verify_outcome:?}"),
                            manifest_digest_hex: None,
                            protected_paths: Vec::new(),
                        },
                    },
                );
                self.emit(e_att)?;
            }
            return Ok(verify_outcome);
        };

        {
            let a = self.attempts.get_mut(&attempt_id).unwrap();
            a.state = AttemptState::ReadyToMerge;
            a.state_revision = rev_after_ver;
        }
        self.merge_queue.enqueue(self.repo_id, target_ref.clone(), attempt_id);

        let mut current_proof = proof;
        let mut current_base_oid = fetched.base_oid.clone();
        let mut current_candidate_oid = fetched.head_oid.clone();
        let mut current_rev = rev_after_ver;

        let receipt = loop {
            match self.merge_queue.commit_head(
                wid,
                attempt_id,
                current_proof,
                self.policy_revision,
                &self.private_integration,
                &self.authoritative_repo,
            ) {
                Ok(r) => break r,
                Err(KernelError::Workspace(WorkspaceError::CasMismatch { .. })) => {
                    let budget = self
                        .attempts
                        .get(&attempt_id)
                        .map(|a| a.reverify_budget)
                        .unwrap_or(0);
                    if budget == 0 {
                        self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
                        let next_rev = current_rev + 1;
                        if let Some(a) = self.attempts.get_mut(&attempt_id) {
                            a.state = AttemptState::WaitingHuman;
                            a.state_revision = next_rev;
                        }
                        let e_st = self.build_envelope(
                            Principal::Kernel,
                            Some(target_ref.clone()),
                            Some(wid),
                            Some(attempt_id),
                            current_rev,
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
                                    summary: "Reverify budget exhausted after target HEAD moved".to_string(),
                                    manifest_digest_hex: None,
                                    protected_paths: Vec::new(),
                                },
                            },
                        );
                        self.emit(e_att)?;
                        return Ok(VerifyOutcome::Invalidated);
                    }

                    if let Some(a) = self.attempts.get_mut(&attempt_id) {
                        a.reverify_budget -= 1;
                    }

                    let latest_head = PrivateIntegrationRepo::target_head_oid(
                        &self.authoritative_repo,
                        &target_ref.0,
                    )?;
                    let (merged_oid, merged_tree_oid) = match self
                        .private_integration
                        .rebase_or_merge_candidate_onto(
                            &current_base_oid,
                            &current_candidate_oid,
                            &latest_head,
                            &self.authoritative_repo,
                        ) {
                        Ok(pair) => pair,
                        Err(err) => {
                            self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
                            let next_rev = current_rev + 1;
                            if let Some(a) = self.attempts.get_mut(&attempt_id) {
                                a.state = AttemptState::WaitingHuman;
                                a.state_revision = next_rev;
                            }
                            let e_st = self.build_envelope(
                                Principal::Kernel,
                                Some(target_ref.clone()),
                                Some(wid),
                                Some(attempt_id),
                                current_rev,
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
                            return Ok(VerifyOutcome::Invalidated);
                        }
                    };

                    let rev_reverify = current_rev + 1;
                    {
                        let a = self.attempts.get_mut(&attempt_id).unwrap();
                        a.base_oid = Some(latest_head.clone());
                        a.candidate_oid = Some(merged_oid.clone());
                        a.candidate_tree_oid = Some(merged_tree_oid.clone());
                        a.state = AttemptState::Verifying;
                        a.state_revision = rev_reverify;
                    }
                    let e_re_diff = self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(wid),
                        Some(attempt_id),
                        current_rev,
                        current_rev,
                        now_ms,
                        KernelDomainEvent::DiffUpdated {
                            base_oid: latest_head.clone(),
                            candidate_oid: merged_oid.clone(),
                            changed_paths: fetched.changed_paths.clone(),
                            protected_paths: protected_hits.clone(),
                            diff_summary: fetched.diff_text.chars().take(4000).collect(),
                        },
                    );
                    self.emit(e_re_diff)?;
                    let e_re_st = self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(wid),
                        Some(attempt_id),
                        current_rev,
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
                    let rev_res = run_sandboxed_verification(
                        self.repo_id,
                        &target_ref,
                        self.private_integration.path(),
                        &latest_head,
                        &merged_oid,
                        &merged_tree_oid,
                        self.policy_revision,
                        recipe,
                        sandbox,
                        &mut self.permits,
                        attempt_id,
                        rever_id.clone(),
                    )
                    .await?;

                    let rev_outcome: VerifyOutcome = rev_res.outcome.into();
                    let rev_after_reverify = rev_reverify + 1;
                    let e_rev_done = self.build_envelope(
                        Principal::Kernel,
                        Some(target_ref.clone()),
                        Some(wid),
                        Some(attempt_id),
                        rev_reverify,
                        rev_after_reverify,
                        now_ms,
                        KernelDomainEvent::VerificationCompleted {
                            verification_id: rever_id,
                            base_oid: latest_head.clone(),
                            candidate_oid: merged_oid.clone(),
                            tree_oid: merged_tree_oid.clone(),
                            outcome: rev_outcome,
                            policy_revision: self.policy_revision,
                            env_id: format!("{:?}", sandbox.tier()),
                            evidence_ref: rev_res.evidence_summary,
                        },
                    );
                    self.emit(e_rev_done)?;

                    let Some(new_proof) = rev_res.verified else {
                        self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
                        let target_state = match rev_outcome {
                            VerifyOutcome::Flaky | VerifyOutcome::InfraError => {
                                AttemptState::WaitingHuman
                            }
                            _ => AttemptState::Failed,
                        };
                        if let Some(a) = self.attempts.get_mut(&attempt_id) {
                            a.state = target_state;
                            a.state_revision = rev_after_reverify;
                        }
                        return Ok(rev_outcome);
                    };

                    if let Some(a) = self.attempts.get_mut(&attempt_id) {
                        a.state = AttemptState::ReadyToMerge;
                        a.state_revision = rev_after_reverify;
                    }
                    current_base_oid = latest_head;
                    current_candidate_oid = merged_oid;
                    current_proof = new_proof;
                    current_rev = rev_after_reverify;
                }
                Err(other) => {
                    self.merge_queue.remove(&self.repo_id, &target_ref, attempt_id);
                    return Err(other);
                }
            }
        };

        let rev_int = current_rev + 1;
        {
            let a = self.attempts.get_mut(&attempt_id).unwrap();
            a.state = AttemptState::Integrated;
            a.state_revision = rev_int;
        }
        if let Some(w) = self.work_items.get_mut(&wid) {
            w.state = WorkState::Succeeded;
            w.winner_attempt_id = Some(attempt_id);
        }

        // Release exclusive lease to Retained and cancel sibling racing attempts (Best-of-N T1).
        if let Some(lease) = self.active_leases.remove(&attempt_id) {
            let _ = self.workspaces.release_to_retained(lease)?;
        }
        let siblings: Vec<(AttemptId, AttemptState, AttemptEpoch, u64)> = self
            .attempts
            .values()
            .filter(|a| a.work_item_id == wid && a.id != attempt_id && !a.state.is_terminal())
            .map(|a| (a.id, a.state, a.epoch, a.state_revision))
            .collect();
        for (sib, prev_state, sib_epoch, sib_rev) in siblings {
            self.merge_queue.remove(&self.repo_id, &target_ref, sib);
            if let Some(sib_lease) = self.active_leases.remove(&sib) {
                let _ = self.workspaces.release_to_retained(sib_lease)?;
            }
            if let Some(sa) = self.attempts.get_mut(&sib) {
                sa.state = AttemptState::Cancelled;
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
                    to: AttemptState::Cancelled,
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

        let e_merge = self.build_envelope(
            Principal::Kernel,
            Some(target_ref.clone()),
            Some(wid),
            Some(attempt_id),
            current_rev,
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
            Some(target_ref),
            Some(wid),
            Some(attempt_id),
            1,
            2,
            now_ms,
            KernelDomainEvent::WorkStateChanged {
                from: WorkState::Running,
                to: WorkState::Succeeded,
                winner_attempt_id: Some(attempt_id),
            },
        );
        self.emit(e_win)?;
        Ok(VerifyOutcome::Passed)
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
