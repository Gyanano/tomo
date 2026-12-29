use std::collections::{BTreeMap, BTreeSet};

use ade_proto::{
    AttemptId, AttemptState, AttentionKey, AttentionKind, AttentionStatus, BotId, DeltaBatch,
    EventEnvelope, InterruptionId, KernelDomainEvent, WaitReason, WorkItemId, WorkState,
};
use serde::{Deserialize, Serialize};

use crate::ViewProjector;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanoramaBucket {
    NeedsYou,
    Active,
    Failed,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PanoramaProducer {
    Human,
    Bot { bot_id: BotId, plan_id: u64 },
    External { source: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BlockerReason {
    None,
    WaitingUpstream {
        work_item_ids: Vec<WorkItemId>,
    },
    WaitingSlot,
    WaitingHuman,
    Interrupted {
        attempt_id: AttemptId,
        interruption_id: InterruptionId,
    },
    RateLimited,
    BudgetExhausted,
    WaitingWorkers {
        count: u32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanoramaUsage {
    pub turns: u64,
    pub tokens_reported: u64,
    pub is_estimated: bool,
}

impl PanoramaUsage {
    fn record_turn(&mut self) {
        self.turns = self.turns.saturating_add(1);
    }

    fn record_settlement(&mut self, reported_tokens: Option<u64>) {
        match reported_tokens {
            Some(tokens) => {
                self.tokens_reported = self.tokens_reported.saturating_add(tokens);
            }
            None => {
                self.is_estimated = true;
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanoramaWorker {
    pub attempt_id: AttemptId,
    pub parent_attempt_id: AttemptId,
    pub state: AttemptState,
    pub usage: PanoramaUsage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanoramaAttempt {
    pub attempt_id: AttemptId,
    pub state: AttemptState,
    pub usage: PanoramaUsage,
    pub workers: Vec<PanoramaWorker>,
}

/// Pure WAL projection of one work item for the panorama view.
/// Host-only enrichment fields (`bot_id`, `driver`, `model`, `reasoning_effort`, `archived`)
/// are intentionally omitted here and overlaid by the host layer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanoramaTask {
    pub work_item_id: WorkItemId,
    pub title: String,
    pub state: WorkState,
    pub producer: PanoramaProducer,
    pub bucket: PanoramaBucket,
    pub blocker: BlockerReason,
    pub usage: PanoramaUsage,
    pub dependencies: Vec<WorkItemId>,
    pub winner_attempt_id: Option<AttemptId>,
    pub attempts: Vec<PanoramaAttempt>,
    pub updated_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct TrackedAttention {
    key: AttentionKey,
    status: AttentionStatus,
    kind: AttentionKind,
    reason: WaitReason,
    blocking: bool,
    work_item_id: Option<WorkItemId>,
    attempt_id: Option<AttemptId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct AttemptMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent_attempt_id: Option<AttemptId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wait_reason: Option<WaitReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active_interruption: Option<InterruptionId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ReservationOwner {
    work_item_id: WorkItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attempt_id: Option<AttemptId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanoramaSnapshot {
    pub tasks: BTreeMap<u64, PanoramaTask>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    attention_state: Vec<TrackedAttention>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    attempt_meta: BTreeMap<u64, AttemptMeta>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    reservation_owners: BTreeMap<u64, ReservationOwner>,
}

impl PanoramaSnapshot {
    /// Strict partition counts across all 4 buckets; values always sum to `self.tasks.len()`.
    pub fn bucket_counts(&self) -> BTreeMap<PanoramaBucket, usize> {
        let mut counts = BTreeMap::new();
        counts.insert(PanoramaBucket::NeedsYou, 0);
        counts.insert(PanoramaBucket::Active, 0);
        counts.insert(PanoramaBucket::Failed, 0);
        counts.insert(PanoramaBucket::Done, 0);
        for task in self.tasks.values() {
            *counts.entry(task.bucket).or_insert(0) += 1;
        }
        counts
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PanoramaDelta {
    TaskUpdated(Box<PanoramaTask>),
}

#[derive(Clone, Debug, Default)]
pub struct PanoramaProjector {
    cursor: u64,
    tasks: BTreeMap<u64, PanoramaTask>,
    attempt_to_work: BTreeMap<u64, u64>,
    attentions: BTreeMap<AttentionKey, TrackedAttention>,
    attempt_meta: BTreeMap<u64, AttemptMeta>,
    reservation_owners: BTreeMap<u64, ReservationOwner>,
}

impl PanoramaProjector {
    pub fn new() -> Self {
        Self::default()
    }

    fn resolve_work_id_for_attempt(&self, attempt_id: AttemptId) -> Option<u64> {
        self.attempt_to_work.get(&attempt_id.0).copied()
    }

    fn find_root_attempt_id(&self, work_item_key: u64, parent_id: AttemptId) -> Option<AttemptId> {
        let task = self.tasks.get(&work_item_key)?;
        for att in &task.attempts {
            if att.attempt_id == parent_id {
                return Some(att.attempt_id);
            }
            if att.workers.iter().any(|w| w.attempt_id == parent_id) {
                return Some(att.attempt_id);
            }
        }
        None
    }

    fn set_attempt_state(&mut self, work_item_key: u64, attempt_id: AttemptId, state: AttemptState) -> bool {
        let Some(task) = self.tasks.get_mut(&work_item_key) else {
            return false;
        };
        for att in &mut task.attempts {
            if att.attempt_id == attempt_id {
                att.state = state;
                return true;
            }
            if let Some(worker) = att.workers.iter_mut().find(|w| w.attempt_id == attempt_id) {
                worker.state = state;
                return true;
            }
        }
        false
    }

    fn record_attempt_turn(&mut self, work_item_key: u64, attempt_id: Option<AttemptId>) {
        if let Some(task) = self.tasks.get_mut(&work_item_key) {
            task.usage.record_turn();
            if let Some(aid) = attempt_id {
                for att in &mut task.attempts {
                    if att.attempt_id == aid {
                        att.usage.record_turn();
                        return;
                    }
                    if let Some(worker) = att.workers.iter_mut().find(|w| w.attempt_id == aid) {
                        worker.usage.record_turn();
                        return;
                    }
                }
            }
        }
    }

    fn record_attempt_settlement(
        &mut self,
        work_item_key: u64,
        attempt_id: Option<AttemptId>,
        reported_tokens: Option<u64>,
    ) {
        if let Some(task) = self.tasks.get_mut(&work_item_key) {
            task.usage.record_settlement(reported_tokens);
            if let Some(aid) = attempt_id {
                for att in &mut task.attempts {
                    if att.attempt_id == aid {
                        att.usage.record_settlement(reported_tokens);
                        return;
                    }
                    if let Some(worker) = att.workers.iter_mut().find(|w| w.attempt_id == aid) {
                        worker.usage.record_settlement(reported_tokens);
                        return;
                    }
                }
            }
        }
    }

    fn upsert_attempt_under_parent(
        &mut self,
        work_item_key: u64,
        attempt_id: AttemptId,
        parent_attempt_id: Option<AttemptId>,
    ) {
        // Reassign attempt_to_work if it moved from another work item.
        if let Some(prev_wid) = self.attempt_to_work.insert(attempt_id.0, work_item_key) {
            if prev_wid != work_item_key {
                self.remove_attempt_from_task(prev_wid, attempt_id);
            }
        }
        self.attempt_meta
            .entry(attempt_id.0)
            .or_default()
            .parent_attempt_id = parent_attempt_id;

        let root_parent = parent_attempt_id
            .and_then(|pid| self.find_root_attempt_id(work_item_key, pid));

        let Some(task) = self.tasks.get_mut(&work_item_key) else {
            return;
        };

        if let (Some(pid), Some(root_id)) = (parent_attempt_id, root_parent) {
            if root_id == attempt_id {
                // Guard against self-parenting cycle.
                return;
            }
            // Extract existing attempt/worker state if already present.
            let mut extracted_state = AttemptState::Queued;
            let mut extracted_usage = PanoramaUsage::default();
            let mut orphaned_workers = Vec::new();

            if let Some(idx) = task.attempts.iter().position(|a| a.attempt_id == attempt_id) {
                let removed = task.attempts.remove(idx);
                extracted_state = removed.state;
                extracted_usage = removed.usage;
                orphaned_workers = removed.workers;
            } else {
                for att in &mut task.attempts {
                    if let Some(widx) = att.workers.iter().position(|w| w.attempt_id == attempt_id) {
                        let removed = att.workers.remove(widx);
                        extracted_state = removed.state;
                        extracted_usage = removed.usage;
                        break;
                    }
                }
            }

            if let Some(root) = task.attempts.iter_mut().find(|a| a.attempt_id == root_id) {
                root.workers.push(PanoramaWorker {
                    attempt_id,
                    parent_attempt_id: pid,
                    state: extracted_state,
                    usage: extracted_usage,
                });
                for orphan in orphaned_workers {
                    if !root.workers.iter().any(|w| w.attempt_id == orphan.attempt_id) {
                        root.workers.push(orphan);
                    }
                }
                root.workers.sort_by_key(|w| w.attempt_id.0);
            }
        } else {
            let exists_as_root = task.attempts.iter().any(|a| a.attempt_id == attempt_id);
            let exists_as_worker = task
                .attempts
                .iter()
                .any(|a| a.workers.iter().any(|w| w.attempt_id == attempt_id));
            if !exists_as_root && !exists_as_worker {
                task.attempts.push(PanoramaAttempt {
                    attempt_id,
                    state: AttemptState::Queued,
                    usage: PanoramaUsage::default(),
                    workers: Vec::new(),
                });
                task.attempts.sort_by_key(|a| a.attempt_id.0);
            }
        }

        // Adopt any previously orphaned top-level attempts waiting on this attempt as their parent.
        let orphan_ids: Vec<(AttemptId, AttemptId)> = self
            .attempt_meta
            .iter()
            .filter_map(|(&aid, meta)| {
                let pid = meta.parent_attempt_id?;
                if pid == attempt_id && self.attempt_to_work.get(&aid) == Some(&work_item_key) {
                    Some((AttemptId(aid), pid))
                } else {
                    None
                }
            })
            .collect();
        for (child_id, pid) in orphan_ids {
            if child_id != attempt_id {
                self.upsert_attempt_under_parent(work_item_key, child_id, Some(pid));
            }
        }
    }

    fn remove_attempt_from_task(&mut self, work_item_key: u64, attempt_id: AttemptId) {
        if let Some(task) = self.tasks.get_mut(&work_item_key) {
            task.attempts.retain(|a| a.attempt_id != attempt_id);
            for att in &mut task.attempts {
                att.workers.retain(|w| w.attempt_id != attempt_id);
            }
        }
    }

    fn clear_interruption(&mut self, interruption_id: InterruptionId, scope_wid: Option<u64>) -> Vec<u64> {
        let mut touched = BTreeSet::new();
        for (&aid, meta) in &mut self.attempt_meta {
            let wid = self.attempt_to_work.get(&aid).copied();
            if scope_wid.is_some() && wid != scope_wid {
                continue;
            }
            if meta.active_interruption == Some(interruption_id) {
                meta.active_interruption = None;
                if meta.wait_reason == Some(WaitReason::Interrupted(interruption_id)) {
                    meta.wait_reason = None;
                }
                if let Some(w) = wid {
                    touched.insert(w);
                }
            }
        }
        touched.into_iter().collect()
    }

    fn resolve_attention_work_id(&self, att: &TrackedAttention) -> Option<u64> {
        att.work_item_id
            .map(|w| w.0)
            .or_else(|| att.attempt_id.and_then(|a| self.resolve_work_id_for_attempt(a)))
            .or_else(|| att.key.attempt_id().and_then(|a| self.resolve_work_id_for_attempt(a)))
    }

    fn compute_task_derived(&self, work_item_key: u64) -> Option<(BlockerReason, PanoramaBucket)> {
        let task = self.tasks.get(&work_item_key)?;

        // Succeeded tasks are always Done with no blocker.
        if task.state == WorkState::Succeeded {
            return Some((BlockerReason::None, PanoramaBucket::Done));
        }

        // Collect all attempts (root + workers) belonging to this task in deterministic order.
        let mut attempts: Vec<(AttemptId, AttemptState)> = Vec::new();
        for att in &task.attempts {
            attempts.push((att.attempt_id, att.state));
            for worker in &att.workers {
                attempts.push((worker.attempt_id, worker.state));
            }
        }
        attempts.sort_by_key(|(id, _)| id.0);

        // Priority 1: Interrupted { attempt_id, interruption_id }
        let mut best_interruption: Option<(AttemptId, InterruptionId)> = None;
        for (aid, state) in &attempts {
            if state.is_terminal() {
                continue;
            }
            if let Some(iid) = self.attempt_meta.get(&aid.0).and_then(|m| m.active_interruption) {
                let candidate = (*aid, iid);
                if best_interruption.is_none_or(|b| (candidate.0 .0, candidate.1 .0) < (b.0 .0, b.1 .0)) {
                    best_interruption = Some(candidate);
                }
            }
        }

        let mut has_budget_exhausted_att = false;
        let mut has_rate_limited_att = false;
        let mut has_blocking_human_att = false;

        for att in self.attentions.values() {
            if att.status != AttentionStatus::Open {
                continue;
            }
            if self.resolve_attention_work_id(att) != Some(work_item_key) {
                continue;
            }
            if let WaitReason::Interrupted(iid) = att.reason {
                let aid = att
                    .attempt_id
                    .or_else(|| att.key.attempt_id())
                    .unwrap_or(AttemptId(0));
                let candidate = (aid, iid);
                if best_interruption.is_none_or(|b| (candidate.0 .0, candidate.1 .0) < (b.0 .0, b.1 .0)) {
                    best_interruption = Some(candidate);
                }
            } else if att.kind == AttentionKind::BudgetExhausted
                || att.reason == WaitReason::BudgetExhausted
            {
                has_budget_exhausted_att = true;
            } else if att.kind == AttentionKind::RateLimitExhausted
                || att.reason == WaitReason::RateLimitExhausted
            {
                has_rate_limited_att = true;
            } else if att.blocking {
                has_blocking_human_att = true;
            }
        }

        if let Some((attempt_id, interruption_id)) = best_interruption {
            return Some((
                BlockerReason::Interrupted {
                    attempt_id,
                    interruption_id,
                },
                PanoramaBucket::Failed,
            ));
        }

        // Terminal Failed / Cancelled tasks without active interruption.
        if matches!(task.state, WorkState::Failed | WorkState::Cancelled) {
            return Some((BlockerReason::None, PanoramaBucket::Failed));
        }

        // Attempt-derived flags for priorities 2..=7.
        let mut has_budget_exhausted_attempt = false;
        let mut has_waiting_human_attempt = false;
        let mut has_rate_limited_attempt = false;
        let mut waiting_workers_count: u32 = 0;
        let mut has_waiting_children = false;
        let mut has_queued_attempt = false;
        let mut has_executing_slot_attempt = false;

        for att in &task.attempts {
            if !att.state.is_terminal() {
                let reason = self.attempt_meta.get(&att.attempt_id.0).and_then(|m| m.wait_reason);
                match att.state {
                    AttemptState::WaitingHuman => match reason {
                        Some(WaitReason::BudgetExhausted) => has_budget_exhausted_attempt = true,
                        Some(WaitReason::RateLimitExhausted) => has_rate_limited_attempt = true,
                        Some(WaitReason::Interrupted(_)) => {}
                        _ => has_waiting_human_attempt = true,
                    },
                    AttemptState::Cooldown => {
                        if reason == Some(WaitReason::BudgetExhausted) {
                            has_budget_exhausted_attempt = true;
                        } else {
                            has_rate_limited_attempt = true;
                        }
                    }
                    AttemptState::WaitingChildren => {
                        has_waiting_children = true;
                        let active_children = att
                            .workers
                            .iter()
                            .filter(|w| !w.state.is_terminal())
                            .count() as u32;
                        waiting_workers_count = waiting_workers_count.saturating_add(active_children);
                    }
                    AttemptState::Queued => {
                        has_queued_attempt = true;
                    }
                    state if state.holds_execution_slot() => {
                        has_executing_slot_attempt = true;
                    }
                    _ => {}
                }
            }
            for worker in &att.workers {
                if worker.state.is_terminal() {
                    continue;
                }
                let reason = self.attempt_meta.get(&worker.attempt_id.0).and_then(|m| m.wait_reason);
                match worker.state {
                    AttemptState::WaitingHuman => match reason {
                        Some(WaitReason::BudgetExhausted) => has_budget_exhausted_attempt = true,
                        Some(WaitReason::RateLimitExhausted) => has_rate_limited_attempt = true,
                        Some(WaitReason::Interrupted(_)) => {}
                        _ => has_waiting_human_attempt = true,
                    },
                    AttemptState::Cooldown => {
                        if reason == Some(WaitReason::BudgetExhausted) {
                            has_budget_exhausted_attempt = true;
                        } else {
                            has_rate_limited_attempt = true;
                        }
                    }
                    AttemptState::WaitingChildren => {
                        has_waiting_children = true;
                    }
                    AttemptState::Queued => {
                        has_queued_attempt = true;
                    }
                    state if state.holds_execution_slot() => {
                        has_executing_slot_attempt = true;
                    }
                    _ => {}
                }
            }
        }

        let has_budget_exhausted = has_budget_exhausted_att || has_budget_exhausted_attempt;
        let has_rate_limited = has_rate_limited_att || has_rate_limited_attempt;
        let has_waiting_human = has_blocking_human_att
            || has_waiting_human_attempt
            || (task.state == WorkState::WaitingHuman && !has_budget_exhausted && !has_rate_limited);

        let blocker = if has_budget_exhausted {
            // Priority 2: budget_exhausted
            BlockerReason::BudgetExhausted
        } else if has_waiting_human {
            // Priority 3: waiting_human
            BlockerReason::WaitingHuman
        } else if has_rate_limited {
            // Priority 4: rate_limited
            BlockerReason::RateLimited
        } else {
            // Priority 5: waiting_upstream
            let mut unresolved: Vec<WorkItemId> = task
                .dependencies
                .iter()
                .copied()
                .filter(|dep| self.tasks.get(&dep.0).map(|t| t.state) != Some(WorkState::Succeeded))
                .collect();
            unresolved.sort_by_key(|id| id.0);
            unresolved.dedup();
            if !unresolved.is_empty() {
                BlockerReason::WaitingUpstream {
                    work_item_ids: unresolved,
                }
            } else if has_waiting_children {
                // Priority 6: waiting_workers
                BlockerReason::WaitingWorkers {
                    count: waiting_workers_count,
                }
            } else if has_queued_attempt
                || (task.state == WorkState::Runnable && !has_executing_slot_attempt)
            {
                // Priority 7: waiting_slot
                BlockerReason::WaitingSlot
            } else {
                // Priority 8: none
                BlockerReason::None
            }
        };

        let bucket = if task.state == WorkState::WaitingHuman
            || has_blocking_human_att
            || has_budget_exhausted
            || has_rate_limited_att
            || matches!(blocker, BlockerReason::WaitingHuman | BlockerReason::BudgetExhausted)
        {
            PanoramaBucket::NeedsYou
        } else {
            PanoramaBucket::Active
        };

        Some((blocker, bucket))
    }

    fn recompute_task(&mut self, work_item_key: u64) -> Option<PanoramaTask> {
        let (blocker, bucket) = self.compute_task_derived(work_item_key)?;
        let task = self.tasks.get_mut(&work_item_key)?;
        task.blocker = blocker;
        task.bucket = bucket;
        Some(task.clone())
    }

    fn recompute_dependents(&mut self, upstream_key: u64) {
        let dependents: Vec<u64> = self
            .tasks
            .iter()
            .filter(|(&wid, task)| {
                wid != upstream_key && task.dependencies.iter().any(|d| d.0 == upstream_key)
            })
            .map(|(&wid, _)| wid)
            .collect();
        for dep_wid in dependents {
            let _ = self.recompute_task(dep_wid);
        }
    }

    fn touch_updated_at(&mut self, work_item_key: u64, timestamp_ms: u64) {
        if let Some(task) = self.tasks.get_mut(&work_item_key) {
            if timestamp_ms > task.updated_at_ms {
                task.updated_at_ms = timestamp_ms;
            }
        }
    }
}

impl ViewProjector for PanoramaProjector {
    type Snapshot = PanoramaSnapshot;
    type Delta = PanoramaDelta;
    const PROJECTOR_VERSION: u32 = 1;

    fn cursor(&self) -> u64 {
        self.cursor
    }

    fn from_snapshot(cursor: u64, snapshot: Self::Snapshot) -> Self {
        let mut attempt_to_work = BTreeMap::new();
        for (&wid, task) in &snapshot.tasks {
            for att in &task.attempts {
                attempt_to_work.insert(att.attempt_id.0, wid);
                for worker in &att.workers {
                    attempt_to_work.insert(worker.attempt_id.0, wid);
                }
            }
        }
        let attentions = snapshot
            .attention_state
            .into_iter()
            .map(|a| (a.key.clone(), a))
            .collect();
        let mut proj = Self {
            cursor,
            tasks: snapshot.tasks,
            attempt_to_work,
            attentions,
            attempt_meta: snapshot.attempt_meta,
            reservation_owners: snapshot.reservation_owners,
        };
        let all_ids: Vec<u64> = proj.tasks.keys().copied().collect();
        for wid in all_ids {
            let _ = proj.recompute_task(wid);
        }
        proj
    }

    fn apply(&mut self, event: &EventEnvelope) -> DeltaBatch<Self::Delta> {
        let from = self.cursor;
        if event.seq_id <= from {
            return DeltaBatch {
                projector_version: Self::PROJECTOR_VERSION,
                from_cursor_exclusive: from,
                to_cursor_inclusive: from,
                delta: None,
            };
        }
        self.cursor = event.seq_id;

        let updated_wid: Option<u64> = match &event.payload {
            KernelDomainEvent::WorkItemCreated {
                title,
                dependencies,
                dispatch_origin,
                ..
            } => event.work_item_id.map(|wid| {
                let producer = match dispatch_origin {
                    Some(origin) => PanoramaProducer::Bot {
                        bot_id: origin.owner_bot_id.clone(),
                        plan_id: origin.plan_id,
                    },
                    None => PanoramaProducer::Human,
                };
                if let Some(prev) = self.tasks.remove(&wid.0) {
                    for att in prev.attempts {
                        self.attempt_to_work.remove(&att.attempt_id.0);
                        for worker in att.workers {
                            self.attempt_to_work.remove(&worker.attempt_id.0);
                        }
                    }
                }
                let mut deps = dependencies.clone();
                deps.sort_by_key(|d| d.0);
                deps.dedup();
                self.tasks.insert(
                    wid.0,
                    PanoramaTask {
                        work_item_id: wid,
                        title: title.clone(),
                        state: WorkState::Blocked,
                        producer,
                        bucket: PanoramaBucket::Active,
                        blocker: BlockerReason::None,
                        usage: PanoramaUsage::default(),
                        dependencies: deps,
                        winner_attempt_id: None,
                        attempts: Vec::new(),
                        updated_at_ms: event.timestamp_ms,
                    },
                );
                self.recompute_dependents(wid.0);
                wid.0
            }),
            KernelDomainEvent::WorkStateChanged {
                to,
                winner_attempt_id,
                ..
            } => event.work_item_id.and_then(|wid| {
                let task = self.tasks.get_mut(&wid.0)?;
                task.state = *to;
                if winner_attempt_id.is_some() {
                    task.winner_attempt_id = *winner_attempt_id;
                }
                self.touch_updated_at(wid.0, event.timestamp_ms);
                self.recompute_dependents(wid.0);
                Some(wid.0)
            }),
            KernelDomainEvent::AttemptCreated {
                parent_attempt_id, ..
            } => match (event.work_item_id, event.attempt_id) {
                (Some(wid), Some(aid)) if self.tasks.contains_key(&wid.0) => {
                    self.upsert_attempt_under_parent(wid.0, aid, *parent_attempt_id);
                    self.touch_updated_at(wid.0, event.timestamp_ms);
                    Some(wid.0)
                }
                _ => None,
            },
            KernelDomainEvent::AttemptStateChanged { to, reason, .. } => {
                event.attempt_id.and_then(|aid| {
                    let wid_key = event
                        .work_item_id
                        .map(|w| w.0)
                        .or_else(|| self.resolve_work_id_for_attempt(aid))?;
                    if !self.set_attempt_state(wid_key, aid, *to) {
                        return None;
                    }
                    let meta = self.attempt_meta.entry(aid.0).or_default();
                    if let Some(WaitReason::Interrupted(iid)) = reason {
                        meta.active_interruption = Some(*iid);
                        meta.wait_reason = Some(WaitReason::Interrupted(*iid));
                    } else if *to != AttemptState::WaitingHuman || reason.is_some() {
                        meta.active_interruption = None;
                        meta.wait_reason = *reason;
                    }
                    self.touch_updated_at(wid_key, event.timestamp_ms);
                    Some(wid_key)
                })
            }
            KernelDomainEvent::WorkerSpawned {
                parent_attempt_id,
                child_attempt_id,
                ..
            } => {
                let wid_key = event
                    .work_item_id
                    .map(|w| w.0)
                    .or_else(|| self.resolve_work_id_for_attempt(*parent_attempt_id));
                if let Some(wid) = wid_key {
                    if self.tasks.contains_key(&wid) {
                        self.set_attempt_state(wid, *parent_attempt_id, AttemptState::WaitingChildren);
                        self.upsert_attempt_under_parent(wid, *child_attempt_id, Some(*parent_attempt_id));
                        self.touch_updated_at(wid, event.timestamp_ms);
                        Some(wid)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            KernelDomainEvent::ChildReturned {
                child_attempt_id, ..
            } => {
                let wid_key = event
                    .work_item_id
                    .map(|w| w.0)
                    .or_else(|| self.resolve_work_id_for_attempt(*child_attempt_id));
                if let Some(wid) = wid_key {
                    if self.set_attempt_state(wid, *child_attempt_id, AttemptState::Returned) {
                        if let Some(meta) = self.attempt_meta.get_mut(&child_attempt_id.0) {
                            meta.active_interruption = None;
                            meta.wait_reason = None;
                        }
                        self.touch_updated_at(wid, event.timestamp_ms);
                        Some(wid)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            KernelDomainEvent::ParentResumedFromChildren {
                parent_attempt_id, ..
            } => {
                let wid_key = event
                    .work_item_id
                    .map(|w| w.0)
                    .or_else(|| self.resolve_work_id_for_attempt(*parent_attempt_id));
                if let Some(wid) = wid_key {
                    if self.set_attempt_state(wid, *parent_attempt_id, AttemptState::Executing) {
                        if let Some(meta) = self.attempt_meta.get_mut(&parent_attempt_id.0) {
                            meta.active_interruption = None;
                            meta.wait_reason = None;
                        }
                        self.touch_updated_at(wid, event.timestamp_ms);
                        Some(wid)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            KernelDomainEvent::NonCodeDecisionAdopted {
                winner_attempt_id, ..
            } => {
                let wid_key = event
                    .work_item_id
                    .map(|w| w.0)
                    .or_else(|| self.resolve_work_id_for_attempt(*winner_attempt_id));
                if let Some(wid) = wid_key {
                    if let Some(task) = self.tasks.get_mut(&wid) {
                        task.winner_attempt_id = Some(*winner_attempt_id);
                    }
                    self.set_attempt_state(wid, *winner_attempt_id, AttemptState::Integrated);
                    if let Some(meta) = self.attempt_meta.get_mut(&winner_attempt_id.0) {
                        meta.active_interruption = None;
                        meta.wait_reason = None;
                    }
                    self.touch_updated_at(wid, event.timestamp_ms);
                    Some(wid)
                } else {
                    None
                }
            }
            KernelDomainEvent::BudgetReserved { reservation_id, .. } => {
                let wid_key = event
                    .work_item_id
                    .map(|w| w.0)
                    .or_else(|| event.attempt_id.and_then(|a| self.resolve_work_id_for_attempt(a)));
                if let Some(wid) = wid_key {
                    self.reservation_owners.insert(
                        *reservation_id,
                        ReservationOwner {
                            work_item_id: WorkItemId(wid),
                            attempt_id: event.attempt_id,
                        },
                    );
                    if self.tasks.contains_key(&wid) {
                        self.record_attempt_turn(wid, event.attempt_id);
                        self.touch_updated_at(wid, event.timestamp_ms);
                        Some(wid)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            KernelDomainEvent::BudgetSettled {
                reservation_id,
                reported_tokens,
                ..
            } => {
                let owner = self.reservation_owners.get(reservation_id).copied();
                let wid_key = event
                    .work_item_id
                    .map(|w| w.0)
                    .or_else(|| owner.map(|o| o.work_item_id.0))
                    .or_else(|| event.attempt_id.and_then(|a| self.resolve_work_id_for_attempt(a)));
                let aid = event.attempt_id.or_else(|| owner.and_then(|o| o.attempt_id));
                if let Some(wid) = wid_key {
                    if self.tasks.contains_key(&wid) {
                        self.record_attempt_settlement(wid, aid, *reported_tokens);
                        self.touch_updated_at(wid, event.timestamp_ms);
                        Some(wid)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            KernelDomainEvent::BudgetToppedUp { .. } => {
                if let Some(wid) = event.work_item_id {
                    let mut touched = false;
                    if let Some(task) = self.tasks.get(&wid.0) {
                        let attempt_ids: Vec<u64> = task
                            .attempts
                            .iter()
                            .flat_map(|a| {
                                std::iter::once(a.attempt_id.0)
                                    .chain(a.workers.iter().map(|w| w.attempt_id.0))
                            })
                            .collect();
                        for aid in attempt_ids {
                            if let Some(meta) = self.attempt_meta.get_mut(&aid) {
                                if meta.wait_reason == Some(WaitReason::BudgetExhausted) {
                                    meta.wait_reason = None;
                                    touched = true;
                                }
                            }
                        }
                    }
                    if touched {
                        self.touch_updated_at(wid.0, event.timestamp_ms);
                        Some(wid.0)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            KernelDomainEvent::AttemptInterrupted { fact } => {
                let wid_key = event
                    .work_item_id
                    .map(|w| w.0)
                    .or_else(|| self.resolve_work_id_for_attempt(fact.attempt_id));
                let meta = self.attempt_meta.entry(fact.attempt_id.0).or_default();
                meta.active_interruption = Some(fact.interruption_id);
                meta.wait_reason = Some(WaitReason::Interrupted(fact.interruption_id));
                if let Some(wid) = wid_key {
                    if self.tasks.contains_key(&wid) {
                        self.touch_updated_at(wid, event.timestamp_ms);
                        Some(wid)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            KernelDomainEvent::AttemptResumed {
                interruption_id, ..
            }
            | KernelDomainEvent::InterruptedAbandoned {
                interruption_id, ..
            } => {
                let scope_wid = event
                    .work_item_id
                    .map(|w| w.0)
                    .or_else(|| event.attempt_id.and_then(|a| self.resolve_work_id_for_attempt(a)));
                let touched = self.clear_interruption(*interruption_id, scope_wid);
                for &wid in &touched {
                    self.touch_updated_at(wid, event.timestamp_ms);
                }
                if touched.len() > 1 {
                    for &wid in &touched[1..] {
                        let _ = self.recompute_task(wid);
                    }
                }
                touched.first().copied()
            }
            KernelDomainEvent::AttentionRaised { attention } => {
                let prev = self.attentions.get(&attention.key).map(|a| a.status);
                match AttentionStatus::on_raised(prev, attention.key.kind) {
                    AttentionStatus::Closed => None,
                    AttentionStatus::Open => {
                        let tracked = TrackedAttention {
                            key: attention.key.clone(),
                            status: AttentionStatus::Open,
                            kind: attention.key.kind,
                            reason: attention.reason,
                            blocking: attention.blocking,
                            work_item_id: attention.work_item_id.or(event.work_item_id),
                            attempt_id: attention.attempt_id.or(event.attempt_id),
                        };
                        let wid_key = self.resolve_attention_work_id(&tracked);
                        self.attentions.insert(attention.key.clone(), tracked);
                        wid_key.filter(|wid| {
                            if self.tasks.contains_key(wid) {
                                self.touch_updated_at(*wid, event.timestamp_ms);
                                true
                            } else {
                                false
                            }
                        })
                    }
                }
            }
            KernelDomainEvent::AttentionResolved { key, .. } => {
                let prev = self.attentions.get(key).map(|a| a.status);
                if AttentionStatus::is_effective_close(prev) {
                    let wid_key = if let Some(entry) = self.attentions.get_mut(key) {
                        entry.status = AttentionStatus::Closed;
                        let cloned = entry.clone();
                        self.resolve_attention_work_id(&cloned)
                    } else {
                        None
                    };
                    wid_key.filter(|wid| {
                        if self.tasks.contains_key(wid) {
                            self.touch_updated_at(*wid, event.timestamp_ms);
                            true
                        } else {
                            false
                        }
                    })
                } else {
                    None
                }
            }
            _ => None,
        };

        let delta = updated_wid
            .and_then(|wid| self.recompute_task(wid))
            .map(|task| PanoramaDelta::TaskUpdated(Box::new(task)));

        DeltaBatch {
            projector_version: Self::PROJECTOR_VERSION,
            from_cursor_exclusive: from,
            to_cursor_inclusive: self.cursor,
            delta,
        }
    }

    fn snapshot(&self) -> (u64, Self::Snapshot) {
        (
            self.cursor,
            PanoramaSnapshot {
                tasks: self.tasks.clone(),
                attention_state: self.attentions.values().cloned().collect(),
                attempt_meta: self.attempt_meta.clone(),
                reservation_owners: self.reservation_owners.clone(),
            },
        )
    }
}
