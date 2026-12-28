use std::collections::{BTreeMap, BTreeSet};

use ade_harness::ProcessIdentity;
use ade_proto::{
    AttentionRequired, AttemptId, AttemptState, EffectId, EffectPhase, EventEnvelope, HeavyPhase,
    KernelDomainEvent, WaitReason, WorkItemId, WorkspaceId, WorkspaceState,
};

use crate::error::KernelError;
use crate::wal::{EffectRecord, WalStore};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeOutcome {
    ConfirmedCommitted { receipt_id: String },
    ConfirmedNotApplied,
    Inconclusive { reason: String },
}

/// External reconciler queried during Stage 3 of WAL recovery for `Dispatching`/`Unknown` effects (T8).
pub trait EffectReconciler: Send + Sync {
    fn probe_effect(&self, effect: &EffectRecord) -> ProbeOutcome;
}

/// Stage 2 -> Stage 4 output: strictly NEVER contains forged `ApprovalToken`, `ExclusiveWorktreeLease`,
/// or `VerifiedCandidate` credentials!
#[derive(Clone, Debug, Default)]
pub struct RevalidatedRuntimeState {
    pub last_seq_id: u64,
    pub blocked_unknown_schema: bool,
    pub attempt_states: BTreeMap<AttemptId, AttemptState>,
    pub attempt_parents: BTreeMap<AttemptId, AttemptId>,
    pub attempt_workspaces: BTreeMap<AttemptId, WorkspaceId>,
    pub quarantined_workspaces: BTreeSet<WorkspaceId>,
    pub reconciled_effects: BTreeMap<EffectId, EffectPhase>,
    pub conservative_heavy_permits_held: usize,
    pub cascaded_children: Vec<AttemptId>,
    pub attention_required: Vec<AttentionRequired>,
}

/// 4-Stage Controlled WAL Recovery Pipeline (`docs/ade-spec.md` v2.0 §3 Domain 8, §5.2):
/// `SerializedEvent -> ValidatedHistoricalEvent -> ReplayedLogicalState -> ReconcileExternalResources -> RevalidatedRuntimeState`.
pub fn recover_from_wal(
    wal: &mut WalStore,
    reconciler: &dyn EffectReconciler,
    unconfirmed_workspaces: &BTreeSet<WorkspaceId>,
) -> Result<RevalidatedRuntimeState, KernelError> {
    let mut state = RevalidatedRuntimeState::default();

    // Stage 1 & 2: SerializedEvent -> ValidatedHistoricalEvent -> ReplayedLogicalState
    let raw_events = wal.load_raw_events()?;
    for (seq_id, schema_version, json) in raw_events {
        state.last_seq_id = state.last_seq_id.max(seq_id);
        if schema_version != 2 && schema_version != EventEnvelope::CURRENT_SCHEMA_VERSION {
            state.blocked_unknown_schema = true;
            state.attention_required.push(AttentionRequired {
                dedupe_key: format!("recovery:unknown-schema:{seq_id}"),
                reason: WaitReason::RecoveryUnknown,
                blocking: true,
                work_item_id: None,
                attempt_id: None,
                request_id: None,
                summary: format!(
                    "unknown WAL schema_version {schema_version} at seq {seq_id}; refusing credential synthesis"
                ),
                manifest_digest_hex: None,
                protected_paths: Vec::new(),
            });
            return Ok(state);
        }

        let env: EventEnvelope = match serde_json::from_str(&json) {
            Ok(e) => e,
            Err(err) => {
                state.blocked_unknown_schema = true;
                state.attention_required.push(AttentionRequired {
                    dedupe_key: format!("recovery:corrupt-event:{seq_id}"),
                    reason: WaitReason::RecoveryUnknown,
                    blocking: true,
                    work_item_id: None,
                    attempt_id: None,
                    request_id: None,
                    summary: format!("cannot decode historical event at seq {seq_id}: {err}"),
                    manifest_digest_hex: None,
                    protected_paths: Vec::new(),
                });
                return Ok(state);
            }
        };

        match env.payload {
            KernelDomainEvent::AttemptCreated {
                parent_attempt_id, ..
            } => {
                if let Some(aid) = env.attempt_id {
                    state.attempt_states.insert(aid, AttemptState::Queued);
                    if let Some(pid) = parent_attempt_id {
                        state.attempt_parents.insert(aid, pid);
                    }
                }
            }
            KernelDomainEvent::AttemptStateChanged { to, .. } => {
                if let Some(aid) = env.attempt_id {
                    // Stage 2 safety: NEVER resurrect ReadyToMerge without fresh revalidation,
                    // and NEVER pull a terminal attempt (including Returned) back to live state (F12).
                    let prev_terminal = state
                        .attempt_states
                        .get(&aid)
                        .is_some_and(|st| st.is_terminal());
                    if !prev_terminal {
                        let safe_state = if to == AttemptState::ReadyToMerge {
                            AttemptState::Recovering
                        } else {
                            to
                        };
                        state.attempt_states.insert(aid, safe_state);
                    }
                }
            }
            KernelDomainEvent::WorkerSpawned {
                parent_attempt_id,
                child_attempt_id,
                ..
            } => {
                state
                    .attempt_states
                    .insert(child_attempt_id, AttemptState::Queued);
                state
                    .attempt_parents
                    .insert(child_attempt_id, parent_attempt_id);
                if !state
                    .attempt_states
                    .get(&parent_attempt_id)
                    .is_some_and(|st| st.is_terminal())
                {
                    state
                        .attempt_states
                        .insert(parent_attempt_id, AttemptState::WaitingChildren);
                }
            }
            KernelDomainEvent::ChildReturned {
                child_attempt_id, ..
            } => {
                state
                    .attempt_states
                    .insert(child_attempt_id, AttemptState::Returned);
            }
            KernelDomainEvent::ParentResumedFromChildren {
                parent_attempt_id, ..
            } => {
                if !state
                    .attempt_states
                    .get(&parent_attempt_id)
                    .is_some_and(|st| st.is_terminal())
                {
                    state
                        .attempt_states
                        .insert(parent_attempt_id, AttemptState::Executing);
                }
            }
            KernelDomainEvent::NonCodeDecisionAdopted {
                winner_attempt_id, ..
            } => {
                state
                    .attempt_states
                    .insert(winner_attempt_id, AttemptState::Integrated);
            }
            KernelDomainEvent::WorkspaceTransitioned {
                workspace_id, to, ..
            } => {
                if let Some(aid) = env.attempt_id {
                    state.attempt_workspaces.insert(aid, workspace_id);
                }
                if to == WorkspaceState::Quarantined {
                    state.quarantined_workspaces.insert(workspace_id);
                }
            }
            _ => {}
        }
    }

    // Stage 3: ReconcileExternalResources (T8 effects + T6 heavy permits + T2 unconfirmed writers)
    let effects = wal.load_effects()?;
    for ef in effects {
        match ef.phase {
            EffectPhase::Dispatching | EffectPhase::Unknown => match reconciler.probe_effect(&ef) {
                ProbeOutcome::ConfirmedCommitted { receipt_id } => {
                    state.reconciled_effects.insert(ef.effect_id, EffectPhase::Committed);
                    let next_seq = state.last_seq_id + 1;
                    state.last_seq_id = next_seq;
                    let env = synthetic_recovery_event(
                        next_seq,
                        Some(ef.attempt_id),
                        KernelDomainEvent::EffectPhaseChanged {
                            effect_id: ef.effect_id,
                            from: ef.phase,
                            to: EffectPhase::Committed,
                            detail: format!("reconciled committed: {receipt_id}"),
                        },
                    );
                    wal.tx3_finalize_effect(
                        ef.effect_id,
                        EffectPhase::Committed,
                        &format!("reconciled committed: {receipt_id}"),
                        &env,
                    )?;
                }
                ProbeOutcome::ConfirmedNotApplied => {
                    state.reconciled_effects.insert(ef.effect_id, EffectPhase::FailedProven);
                    let next_seq = state.last_seq_id + 1;
                    state.last_seq_id = next_seq;
                    let env = synthetic_recovery_event(
                        next_seq,
                        Some(ef.attempt_id),
                        KernelDomainEvent::EffectPhaseChanged {
                            effect_id: ef.effect_id,
                            from: ef.phase,
                            to: EffectPhase::FailedProven,
                            detail: "reconciled not applied".to_string(),
                        },
                    );
                    wal.tx3_finalize_effect(
                        ef.effect_id,
                        EffectPhase::FailedProven,
                        "reconciled not applied",
                        &env,
                    )?;
                }
                ProbeOutcome::Inconclusive { reason } => {
                    // T8 hard rule: lock to Unknown and escalate; NEVER blindly retry!
                    state.reconciled_effects.insert(ef.effect_id, EffectPhase::Unknown);
                    let next_seq = state.last_seq_id + 1;
                    state.last_seq_id = next_seq;
                    let env = synthetic_recovery_event(
                        next_seq,
                        Some(ef.attempt_id),
                        KernelDomainEvent::EffectPhaseChanged {
                            effect_id: ef.effect_id,
                            from: ef.phase,
                            to: EffectPhase::Unknown,
                            detail: format!("inconclusive probe: {reason}"),
                        },
                    );
                    wal.tx3_finalize_effect(
                        ef.effect_id,
                        EffectPhase::Unknown,
                        &format!("inconclusive probe: {reason}"),
                        &env,
                    )?;
                    state.attention_required.push(AttentionRequired {
                        dedupe_key: format!("effect-unknown:{}", ef.effect_id.0),
                        reason: WaitReason::RecoveryUnknown,
                        blocking: true,
                        work_item_id: None,
                        attempt_id: Some(ef.attempt_id),
                        request_id: None,
                        summary: format!(
                            "effect {} outcome unknown after crash ({reason}); manual reconciliation required (blind retry blocked)",
                            ef.effect_id.0
                        ),
                        manifest_digest_hex: None,
                        protected_paths: Vec::new(),
                    });
                }
            },
            other => {
                state.reconciled_effects.insert(ef.effect_id, other);
            }
        }
    }

    // Reconcile heavy reservations conservatively (T6)
    for res in wal.load_heavy_reservations()? {
        if res.phase != HeavyPhase::ConfirmedStopped {
            let alive = res
                .os_identity_json
                .as_deref()
                .and_then(|j| serde_json::from_str::<ProcessIdentity>(j).ok())
                .map(|id| id.is_same_process_alive())
                .unwrap_or(true); // unknown OS identity => assume conservatively still held
            if alive {
                state.conservative_heavy_permits_held += 1;
            }
        }
    }

    // Stage 4: RevalidatedRuntimeState — quarantine unconfirmed writers AND cascade
    // dependent `Queued` children to `WaitingHuman(RecoveryUnknown)` (exact M2 TLC fix!).
    let mut quarantined_attempts = BTreeSet::new();
    for ws in unconfirmed_workspaces {
        state.quarantined_workspaces.insert(*ws);
    }
    for (aid, ws) in &state.attempt_workspaces {
        if state.quarantined_workspaces.contains(ws) {
            // F12: Never resurrect terminal attempts (Integrated / Returned / Failed / Cancelled).
            if state
                .attempt_states
                .get(aid)
                .is_some_and(|st| st.is_terminal())
            {
                continue;
            }
            state.attempt_states.insert(*aid, AttemptState::WaitingHuman);
            quarantined_attempts.insert(*aid);
            state.attention_required.push(AttentionRequired {
                dedupe_key: format!("quarantine:attempt:{}", aid.0),
                reason: WaitReason::RecoveryUnknown,
                blocking: true,
                work_item_id: None,
                attempt_id: Some(*aid),
                request_id: None,
                summary: format!(
                    "attempt {} workspace {} quarantined during recovery; unconfirmed physical writer",
                    aid.0, ws.0
                ),
                manifest_digest_hex: None,
                protected_paths: Vec::new(),
            });
        }
    }

    // Fixed-point cascade: any Queued child whose ancestor is quarantined moves to WaitingHuman.
    let mut changed = true;
    while changed {
        changed = false;
        let snapshot = state.attempt_states.clone();
        for (child, st) in snapshot {
            if st == AttemptState::Queued {
                if let Some(parent) = state.attempt_parents.get(&child) {
                    if quarantined_attempts.contains(parent) {
                        state.attempt_states.insert(child, AttemptState::WaitingHuman);
                        quarantined_attempts.insert(child);
                        state.cascaded_children.push(child);
                        state.attention_required.push(AttentionRequired {
                            dedupe_key: format!("cascade-quarantine:child:{}", child.0),
                            reason: WaitReason::RecoveryUnknown,
                            blocking: true,
                            work_item_id: None,
                            attempt_id: Some(child),
                            request_id: None,
                            summary: format!(
                                "queued child attempt {} escalated to WaitingHuman because parent attempt {} was quarantined",
                                child.0, parent.0
                            ),
                            manifest_digest_hex: None,
                            protected_paths: Vec::new(),
                        });
                        changed = true;
                    }
                }
            }
        }
    }

    let _ = WorkItemId(0);
    Ok(state)
}

fn synthetic_recovery_event(
    seq_id: u64,
    attempt_id: Option<AttemptId>,
    payload: KernelDomainEvent,
) -> EventEnvelope {
    EventEnvelope {
        schema_version: EventEnvelope::CURRENT_SCHEMA_VERSION,
        event_id: seq_id,
        seq_id,
        command_id: None,
        causation_id: None,
        transaction_id: seq_id,
        span_id: ade_proto::SpanId(seq_id),
        parent_span_id: None,
        correlation_id: None,
        principal: ade_proto::Principal::Kernel,
        repo_id: ade_proto::RepoId(0),
        target_ref: None,
        work_item_id: None,
        attempt_id,
        state_revision_from: 0,
        state_revision_to: 0,
        timestamp_ms: 0,
        payload,
    }
}
