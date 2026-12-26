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
    EffectId, EffectPhase, EventEnvelope, GrantId, KernelDomainEvent, Principal, RepoId,
    RequestId, SpanId, TargetRef, TokenId, TrustLevel, VerifyOutcome, WaitReason, WorkItemId,
    WorkState, WorkspaceId, WorkspaceState, AttemptState,
};
use ade_workspace::{
    CloneStrategy, ExclusiveWorktreeLease, PrivateIntegrationRepo, WorkspaceManager,
};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;

use crate::credentials::{AttemptMachine, QueuedState};
use crate::error::KernelError;
use crate::merge_queue::MergeQueue;
use crate::verify::{run_sandboxed_verification, HeavyPermitLedger, VerificationRecipe};
use crate::wal::{EffectRecord, WalStore};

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
}

/// Core ADE v2.0 microkernel orchestrating WorkItems, Attempts, Policy, Workspaces,
/// Verification, MergeQueue, Two-Phase Effects, SQLite WAL, and non-blocking event broadcast.
pub struct Kernel {
    pub repo_id: RepoId,
    pub authoritative_repo: PathBuf,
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
        let private_integration = PrivateIntegrationRepo::init_from(&authoritative_repo, &priv_dir)?;
        let workspaces = WorkspaceManager::new(&ws_dir, strategy)?;
        let wal = WalStore::open(&wal_path)?;
        let (events_tx, _) = broadcast::channel(1024);

        Ok(Self {
            repo_id,
            authoritative_repo,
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
            Some(target_ref),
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
                protected_paths: protected_hits,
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
        let vres = run_sandboxed_verification(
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
            let a = self.attempts.get_mut(&attempt_id).unwrap();
            a.state = target_state;
            a.state_revision = rev_after_ver;
            return Ok(verify_outcome);
        };

        {
            let a = self.attempts.get_mut(&attempt_id).unwrap();
            a.state = AttemptState::ReadyToMerge;
            a.state_revision = rev_after_ver;
        }
        self.merge_queue.enqueue(self.repo_id, target_ref.clone(), attempt_id);

        let receipt = self.merge_queue.commit_head(
            wid,
            attempt_id,
            proof,
            self.policy_revision,
            &self.private_integration,
            &self.authoritative_repo,
        )?;

        let rev_int = rev_after_ver + 1;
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
        let siblings: Vec<AttemptId> = self
            .attempts
            .values()
            .filter(|a| a.work_item_id == wid && a.id != attempt_id && !a.state.is_terminal())
            .map(|a| a.id)
            .collect();
        for sib in siblings {
            self.merge_queue.remove(&self.repo_id, &target_ref, sib);
            if let Some(sib_lease) = self.active_leases.remove(&sib) {
                let _ = self.workspaces.release_to_retained(sib_lease)?;
            }
            if let Some(sa) = self.attempts.get_mut(&sib) {
                sa.state = AttemptState::Cancelled;
            }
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
            if let Some(rw) = self.work_items.get_mut(&rid) {
                rw.state = WorkState::Runnable;
            }
        }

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
