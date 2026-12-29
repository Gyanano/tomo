use ade_projector::{
    ArbiterInboxProjector, DagAttemptNode, DagTopologyDelta, DagTopologyProjector,
    DiffArtifactProjector, KanbanBoardDelta, KanbanBoardProjector, ProjectionError,
    TimelineSwimlaneDelta, TimelineSwimlaneProjector, ViewProjector,
};
use ade_proto::{
    ActionClass, ActionManifest, AttemptEpoch, AttemptId, AttemptState, AttentionKey, AttentionKind, AttentionRequired, AttentionScope,
    CompletionKind, EventEnvelope, KernelDomainEvent, Principal, RepoId, RequestId, SpanId,
    TrustLevel, WaitReason, WorkItemId, WorkState,
};
use proptest::prelude::*;

fn make_event_with_ids(
    seq_id: u64,
    work_item_id: Option<WorkItemId>,
    attempt_id: Option<AttemptId>,
    payload: KernelDomainEvent,
) -> EventEnvelope {
    EventEnvelope {
        schema_version: 2,
        event_id: seq_id,
        seq_id,
        command_id: None,
        causation_id: None,
        transaction_id: seq_id,
        span_id: SpanId(seq_id),
        parent_span_id: None,
        correlation_id: None,
        principal: Principal::Kernel,
        auth_method: None,
        origin_mount_generation: None,
        repo_id: RepoId(1),
        target_ref: None,
        work_item_id,
        attempt_id,
        state_revision_from: seq_id.saturating_sub(1),
        state_revision_to: seq_id,
        timestamp_ms: seq_id * 10,
        payload,
    }
}

fn make_event(seq_id: u64, payload: KernelDomainEvent) -> EventEnvelope {
    make_event_with_ids(seq_id, Some(WorkItemId(1)), None, payload)
}

fn work_state_from_idx(idx: u8) -> WorkState {
    match idx % 8 {
        0 => WorkState::Blocked,
        1 => WorkState::Runnable,
        2 => WorkState::Running,
        3 => WorkState::WaitingHuman,
        4 => WorkState::IntegrationPending,
        5 => WorkState::Succeeded,
        6 => WorkState::Failed,
        _ => WorkState::Cancelled,
    }
}

fn attempt_state_from_idx(idx: u8) -> AttemptState {
    match idx % 13 {
        0 => AttemptState::Queued,
        1 => AttemptState::Executing,
        2 => AttemptState::WaitingChildren,
        3 => AttemptState::WaitingHuman,
        4 => AttemptState::Cooldown,
        5 => AttemptState::Verifying,
        6 => AttemptState::ReadyToMerge,
        7 => AttemptState::Integrating,
        8 => AttemptState::Cancelling,
        9 => AttemptState::Recovering,
        10 => AttemptState::Integrated,
        11 => AttemptState::Failed,
        _ => AttemptState::Cancelled,
    }
}

fn trust_from_idx(idx: u8) -> TrustLevel {
    match idx % 4 {
        0 => TrustLevel::UntrustedExternal,
        1 => TrustLevel::InternalDerived,
        2 => TrustLevel::HumanAuthored,
        _ => TrustLevel::TrustedKernel,
    }
}

fn wait_reason_from_idx(idx: u8) -> Option<WaitReason> {
    match idx % 13 {
        0 => None,
        1 => Some(WaitReason::Approval),
        2 => Some(WaitReason::Clarification),
        3 => Some(WaitReason::DependencyFailure),
        4 => Some(WaitReason::BudgetExhausted),
        5 => Some(WaitReason::RateLimitExhausted),
        6 => Some(WaitReason::MergeConflict),
        7 => Some(WaitReason::ReverifyExhausted),
        8 => Some(WaitReason::ExternalSpecDrift),
        9 => Some(WaitReason::RecoveryUnknown),
        10 => Some(WaitReason::FlakyOrInfra),
        11 => Some(WaitReason::AuthExpired),
        _ => Some(WaitReason::Interrupted(ade_proto::InterruptionId(u64::from(idx)))),
    }
}

fn assert_t9_equivalence<P: ViewProjector>(events: &[EventEnvelope], split: usize, init: fn() -> P) {
    let k = split.min(events.len());
    let mut full = init();
    for ev in events {
        full.apply_checked(ev).unwrap();
    }
    let mut prefix = init();
    for ev in &events[..k] {
        prefix.apply_checked(ev).unwrap();
    }
    let (cur, snap) = prefix.snapshot();
    let mut resumed = P::from_snapshot(cur, snap);
    for ev in &events[k..] {
        resumed.apply_checked(ev).unwrap();
    }
    assert_eq!(full.snapshot(), resumed.snapshot());
}

fn assert_watermark_duplicate_and_gap<P: ViewProjector>(mut projector: P) {
    let e1 = make_event(1, KernelDomainEvent::HeartbeatTick { workspace_id: None });
    let b1 = projector.apply_checked(&e1).unwrap();
    assert_eq!(b1.projector_version, P::PROJECTOR_VERSION);
    assert_eq!(b1.from_cursor_exclusive, 0);
    assert_eq!(b1.to_cursor_inclusive, 1);
    assert!(b1.delta.is_none());
    assert_eq!(projector.cursor(), 1);

    let snap_before_dup = projector.snapshot();
    let b_dup = projector.apply_checked(&e1).unwrap();
    assert_eq!(b_dup.from_cursor_exclusive, 1);
    assert_eq!(b_dup.to_cursor_inclusive, 1);
    assert!(b_dup.delta.is_none());
    assert_eq!(projector.snapshot(), snap_before_dup);

    let e3 = make_event(3, KernelDomainEvent::HeartbeatTick { workspace_id: None });
    assert_eq!(
        projector.apply_checked(&e3),
        Err(ProjectionError::Gap { expected: 2, got: 3 })
    );
    assert_eq!(projector.cursor(), 1);
}

/// Two attempts, two local ids each, mixing frozen v4 keys with reusable legacy keys.
fn inbox_key(i: usize) -> AttentionKey {
    let scope = AttentionScope::Attempt(AttemptId((i % 2) as u64));
    let kind = if i.is_multiple_of(3) { AttentionKind::Legacy } else { AttentionKind::Approval };
    AttentionKey::new(scope, kind, format!("k-{}", i % 4 / 2))
}

proptest! {
    #[test]
    fn t9_inbox_snapshot_delta_prefix_equivalence(
        ops in prop::collection::vec(0u8..3, 1..25),
        split in 0usize..25,
    ) {
        let events: Vec<EventEnvelope> = ops.iter().enumerate().map(|(i, op)| {
            let seq = (i + 1) as u64;
            match op {
                0 => make_event(seq, KernelDomainEvent::AttentionRaised {
                    attention: AttentionRequired {
                        key: inbox_key(i),
                        dedupe_key: format!("k-{}", i % 4),
                        reason: WaitReason::Approval,
                        blocking: true,
                        work_item_id: Some(WorkItemId(1)),
                        attempt_id: None,
                        request_id: None,
                        summary: format!("s-{i}"),
                        manifest_digest_hex: None,
                        protected_paths: vec![],
                    },
                }),
                1 => make_event(seq, KernelDomainEvent::AttentionResolved {
                    key: inbox_key(i),
                    resolution: "ok".to_string(),
                }),
                _ => make_event(seq, KernelDomainEvent::HeartbeatTick { workspace_id: None }),
            }
        }).collect();

        let k = split.min(events.len());
        let mut full = ArbiterInboxProjector::new();
        for ev in &events {
            full.apply_checked(ev).unwrap();
        }
        let mut prefix = ArbiterInboxProjector::new();
        for ev in &events[..k] {
            prefix.apply_checked(ev).unwrap();
        }
        let (cur, snap) = prefix.snapshot();
        let mut resumed = ArbiterInboxProjector::from_snapshot(cur, snap);
        for ev in &events[k..] {
            resumed.apply_checked(ev).unwrap();
        }
        prop_assert_eq!(full.snapshot(), resumed.snapshot());
    }
}

#[test]
fn filtered_event_advances_watermark_and_duplicate_is_idempotent() {
    let mut p = DiffArtifactProjector::new();
    let e1 = make_event(1, KernelDomainEvent::HeartbeatTick { workspace_id: None });
    let b1 = p.apply_checked(&e1).unwrap();
    assert_eq!(b1.from_cursor_exclusive, 0);
    assert_eq!(b1.to_cursor_inclusive, 1);
    assert!(b1.delta.is_none());

    // Duplicate delivery skipped idempotently
    let b_dup = p.apply_checked(&e1).unwrap();
    assert_eq!(b_dup.to_cursor_inclusive, 1);
    assert!(b_dup.delta.is_none());

    // Gap rejected cleanly
    let e3 = make_event(3, KernelDomainEvent::HeartbeatTick { workspace_id: None });
    assert_eq!(p.apply_checked(&e3), Err(ProjectionError::Gap { expected: 2, got: 3 }));
}


proptest! {
    #[test]
    fn t9_kanban_snapshot_delta_prefix_equivalence(
        ops in prop::collection::vec((0u8..4, 1u64..=5, 0u8..8, 0u8..4, proptest::option::of(1u64..=10)), 1..30),
        split in 0usize..30,
    ) {
        let events: Vec<EventEnvelope> = ops.iter().enumerate().map(|(i, (op, wid, st, trust, winner))| {
            let seq = (i + 1) as u64;
            let work_id = WorkItemId(*wid);
            match op {
                0 => make_event_with_ids(
                    seq,
                    Some(work_id),
                    None,
                    KernelDomainEvent::WorkItemCreated {
                        title: format!("task-{wid}-{seq}"),
                        spec_revision: 1,
                        payload_hash: [0u8; 32],
                        trust: trust_from_idx(*trust),
                        dependencies: vec![],
                        root_budget: None,
                        plan_id: None,
                        dispatch_origin: None,
                    },
                ),
                1 | 2 => make_event_with_ids(
                    seq,
                    Some(work_id),
                    None,
                    KernelDomainEvent::WorkStateChanged {
                        from: WorkState::Blocked,
                        to: work_state_from_idx(*st),
                        winner_attempt_id: winner.map(AttemptId),
                    },
                ),
                _ => make_event_with_ids(
                    seq,
                    Some(work_id),
                    None,
                    KernelDomainEvent::HeartbeatTick { workspace_id: None },
                ),
            }
        }).collect();

        assert_t9_equivalence(&events, split, KanbanBoardProjector::new);

        let mut p = KanbanBoardProjector::new();
        for ev in &events {
            p.apply_checked(ev).unwrap();
        }
        let (_, snap) = p.snapshot();
        for (col_name, cards) in &snap.columns {
            for w in cards.windows(2) {
                prop_assert!(w[0].work_item_id.0 < w[1].work_item_id.0);
            }
            for c in cards {
                prop_assert_eq!(format!("{:?}", c.state), col_name.as_str());
            }
        }
    }

    #[test]
    fn t9_dag_snapshot_delta_prefix_equivalence(
        ops in prop::collection::vec((0u8..5, 1u64..=4, 1u64..=6, 0u8..13, proptest::bool::ANY), 1..30),
        split in 0usize..30,
    ) {
        let events: Vec<EventEnvelope> = ops.iter().enumerate().map(|(i, (op, wid, aid, st, include_wid))| {
            let seq = (i + 1) as u64;
            let work_id = WorkItemId(*wid);
            let attempt_id = AttemptId(*aid);
            match op {
                0 => make_event_with_ids(
                    seq,
                    Some(work_id),
                    None,
                    KernelDomainEvent::WorkItemCreated {
                        title: format!("dag-{wid}-{seq}"),
                        spec_revision: 1,
                        payload_hash: [0u8; 32],
                        trust: TrustLevel::HumanAuthored,
                        dependencies: if *wid > 1 { vec![WorkItemId(wid - 1)] } else { vec![] },
                        root_budget: None,
                        plan_id: None,
                        dispatch_origin: None,
                    },
                ),
                1 => make_event_with_ids(
                    seq,
                    Some(work_id),
                    None,
                    KernelDomainEvent::WorkStateChanged {
                        from: WorkState::Blocked,
                        to: work_state_from_idx(*st),
                        winner_attempt_id: None,
                    },
                ),
                2 => make_event_with_ids(
                    seq,
                    Some(work_id),
                    Some(attempt_id),
                    KernelDomainEvent::AttemptCreated {
                        parent_attempt_id: if *aid > 1 { Some(AttemptId(aid - 1)) } else { None },
                        spec_revision: 1,
                        epoch: AttemptEpoch(1),
                    },
                ),
                3 => make_event_with_ids(
                    seq,
                    if *include_wid { Some(work_id) } else { None },
                    Some(attempt_id),
                    KernelDomainEvent::AttemptStateChanged {
                        from: AttemptState::Queued,
                        to: attempt_state_from_idx(*st),
                        epoch: AttemptEpoch(1),
                        reason: wait_reason_from_idx(*st),
                    },
                ),
                _ => make_event_with_ids(
                    seq,
                    None,
                    None,
                    KernelDomainEvent::HeartbeatTick { workspace_id: None },
                ),
            }
        }).collect();

        assert_t9_equivalence(&events, split, DagTopologyProjector::new);
    }

    #[test]
    fn t9_timeline_snapshot_delta_prefix_equivalence(
        ops in prop::collection::vec((0u8..3, 1u64..=5, 0u8..13, 0u8..13, 0u8..12), 1..30),
        split in 0usize..30,
    ) {
        let events: Vec<EventEnvelope> = ops.iter().enumerate().map(|(i, (op, aid, from_idx, to_idx, reason_idx))| {
            let seq = (i + 1) as u64;
            match op {
                0 | 1 => make_event_with_ids(
                    seq,
                    Some(WorkItemId(1)),
                    Some(AttemptId(*aid)),
                    KernelDomainEvent::AttemptStateChanged {
                        from: attempt_state_from_idx(*from_idx),
                        to: attempt_state_from_idx(*to_idx),
                        epoch: AttemptEpoch(1),
                        reason: wait_reason_from_idx(*reason_idx),
                    },
                ),
                _ => make_event_with_ids(
                    seq,
                    Some(WorkItemId(1)),
                    None,
                    KernelDomainEvent::HeartbeatTick { workspace_id: None },
                ),
            }
        }).collect();

        assert_t9_equivalence(&events, split, TimelineSwimlaneProjector::new);
    }
}

#[test]
fn all_three_new_projectors_watermark_duplicate_and_gap() {
    assert_watermark_duplicate_and_gap(KanbanBoardProjector::new());
    assert_watermark_duplicate_and_gap(DagTopologyProjector::new());
    assert_watermark_duplicate_and_gap(TimelineSwimlaneProjector::new());
}

#[test]
fn kanban_groups_by_state_and_sorts_by_work_item_id() {
    let mut p = KanbanBoardProjector::new();

    let e1 = make_event_with_ids(
        1,
        Some(WorkItemId(10)),
        None,
        KernelDomainEvent::WorkItemCreated {
            title: "later-id".to_string(),
            spec_revision: 1,
            payload_hash: [0u8; 32],
            trust: TrustLevel::HumanAuthored,
            dependencies: vec![],
            root_budget: None,
            plan_id: None,
            dispatch_origin: None,
        },
    );
    let e2 = make_event_with_ids(
        2,
        Some(WorkItemId(2)),
        None,
        KernelDomainEvent::WorkItemCreated {
            title: "earlier-id".to_string(),
            spec_revision: 1,
            payload_hash: [0u8; 32],
            trust: TrustLevel::TrustedKernel,
            dependencies: vec![],
            root_budget: None,
            plan_id: None,
            dispatch_origin: None,
        },
    );
    let e3 = make_event_with_ids(
        3,
        Some(WorkItemId(2)),
        None,
        KernelDomainEvent::WorkStateChanged {
            from: WorkState::Blocked,
            to: WorkState::Succeeded,
            winner_attempt_id: Some(AttemptId(99)),
        },
    );

    let b1 = p.apply_checked(&e1).unwrap();
    assert_eq!(
        b1.delta,
        Some(KanbanBoardDelta {
            work_item_id: WorkItemId(10),
            state: WorkState::Blocked,
            completion_kind: None,
        })
    );
    p.apply_checked(&e2).unwrap();
    let b3 = p.apply_checked(&e3).unwrap();
    assert_eq!(
        b3.delta,
        Some(KanbanBoardDelta {
            work_item_id: WorkItemId(2),
            state: WorkState::Succeeded,
            completion_kind: None,
        })
    );

    let (cur, snap) = p.snapshot();
    assert_eq!(cur, 3);
    assert_eq!(snap.columns["Blocked"].len(), 1);
    assert_eq!(snap.columns["Blocked"][0].work_item_id, WorkItemId(10));
    assert_eq!(snap.columns["Succeeded"].len(), 1);
    assert_eq!(
        snap.columns["Succeeded"][0].winner_attempt_id,
        Some(AttemptId(99))
    );
}

#[test]
fn dag_tracks_dependencies_attempts_and_state_transitions() {
    let mut p = DagTopologyProjector::new();
    let e1 = make_event_with_ids(
        1,
        Some(WorkItemId(1)),
        None,
        KernelDomainEvent::WorkItemCreated {
            title: "root".to_string(),
            spec_revision: 1,
            payload_hash: [0u8; 32],
            trust: TrustLevel::HumanAuthored,
            dependencies: vec![],
            root_budget: None,
            plan_id: None,
            dispatch_origin: None,
        },
    );
    let e2 = make_event_with_ids(
        2,
        Some(WorkItemId(2)),
        None,
        KernelDomainEvent::WorkItemCreated {
            title: "child".to_string(),
            spec_revision: 1,
            payload_hash: [0u8; 32],
            trust: TrustLevel::InternalDerived,
            dependencies: vec![WorkItemId(1)],
            root_budget: None,
            plan_id: None,
            dispatch_origin: None,
        },
    );
    let e3 = make_event_with_ids(
        3,
        Some(WorkItemId(2)),
        Some(AttemptId(50)),
        KernelDomainEvent::AttemptCreated {
            parent_attempt_id: None,
            spec_revision: 1,
            epoch: AttemptEpoch(1),
        },
    );
    let e4 = make_event_with_ids(
        4,
        None,
        Some(AttemptId(50)),
        KernelDomainEvent::AttemptStateChanged {
            from: AttemptState::Queued,
            to: AttemptState::Executing,
            epoch: AttemptEpoch(1),
            reason: None,
        },
    );

    p.apply_checked(&e1).unwrap();
    p.apply_checked(&e2).unwrap();
    let b3 = p.apply_checked(&e3).unwrap();
    assert_eq!(
        b3.delta,
        Some(DagTopologyDelta::AttemptNodeUpdated {
            work_item_id: WorkItemId(2),
            attempt: DagAttemptNode {
                attempt_id: AttemptId(50),
                parent_attempt_id: None,
                state: AttemptState::Queued,
            },
        })
    );
    let b4 = p.apply_checked(&e4).unwrap();
    assert_eq!(
        b4.delta,
        Some(DagTopologyDelta::AttemptNodeUpdated {
            work_item_id: WorkItemId(2),
            attempt: DagAttemptNode {
                attempt_id: AttemptId(50),
                parent_attempt_id: None,
                state: AttemptState::Executing,
            },
        })
    );

    let (cur, snap) = p.snapshot();
    assert_eq!(cur, 4);
    assert_eq!(snap.nodes[&2].dependencies, vec![WorkItemId(1)]);
    assert_eq!(snap.nodes[&2].attempts[0].state, AttemptState::Executing);
}

#[test]
fn timeline_records_entries_per_attempt_lane() {
    let mut p = TimelineSwimlaneProjector::new();
    let e1 = make_event_with_ids(
        1,
        Some(WorkItemId(1)),
        Some(AttemptId(7)),
        KernelDomainEvent::AttemptStateChanged {
            from: AttemptState::Queued,
            to: AttemptState::WaitingHuman,
            epoch: AttemptEpoch(1),
            reason: Some(WaitReason::Approval),
        },
    );
    let b1 = p.apply_checked(&e1).unwrap();
    match b1.delta {
        Some(TimelineSwimlaneDelta { entry }) => {
            assert_eq!(entry.seq_id, 1);
            assert_eq!(entry.timestamp_ms, 10);
            assert_eq!(entry.attempt_id, AttemptId(7));
            assert_eq!(entry.from, AttemptState::Queued);
            assert_eq!(entry.to, AttemptState::WaitingHuman);
            assert_eq!(entry.reason, Some(WaitReason::Approval));
        }
        None => panic!("expected timeline delta"),
    }
    let (cur, snap) = p.snapshot();
    assert_eq!(cur, 1);
    assert_eq!(snap.lanes[&7].len(), 1);
}

#[test]
fn non_code_decision_adopted_integrates_attempt_in_diff_and_timeline() {
    let aid = AttemptId(7);
    let at = |seq, payload| make_event_with_ids(seq, Some(WorkItemId(1)), Some(aid), payload);
    let events = [
        at(
            1,
            KernelDomainEvent::AttemptCreated {
                parent_attempt_id: None,
                spec_revision: 1,
                epoch: AttemptEpoch(1),
            },
        ),
        at(
            2,
            KernelDomainEvent::ApprovalRequested {
                request_id: RequestId(1),
                manifest: ActionManifest {
                    request_id: RequestId(1),
                    attempt_id: aid,
                    attempt_epoch: AttemptEpoch(1),
                    lease_generation: 1,
                    action_class: ActionClass::ProtectedPathWrite,
                    exe_path: "/usr/bin/git".to_string(),
                    exe_digest: [1; 32],
                    argv: Vec::new(),
                    cwd_rel: ".".to_string(),
                    env_hash: [2; 32],
                    tree_oid: "tree".to_string(),
                    target_resource: "Cargo.lock".to_string(),
                    expected_old: None,
                    policy_deps: ade_proto::PolicyDeps::unknown(),
                    affected_paths: Vec::new(),
                    identity: Default::default(),
                },
                protected_paths: vec!["Cargo.lock".to_string()],
                bot_note: None,
            },
        ),
        at(
            3,
            KernelDomainEvent::AttemptStateChanged {
                from: AttemptState::Executing,
                to: AttemptState::WaitingHuman,
                epoch: AttemptEpoch(1),
                reason: Some(WaitReason::Approval),
            },
        ),
    ];
    let mut diff = DiffArtifactProjector::new();
    let mut timeline = TimelineSwimlaneProjector::new();
    for e in &events {
        diff.apply_checked(e).unwrap();
        timeline.apply_checked(e).unwrap();
    }
    let (_, before) = diff.snapshot();
    assert_eq!(before.attempts[&7].state, AttemptState::WaitingHuman);
    assert!(before.attempts[&7].pending_manifest.is_some());

    // The payload names the winner, so the projectors must not rely on the envelope's attempt.
    let adopted = make_event(
        4,
        KernelDomainEvent::NonCodeDecisionAdopted {
            winner_attempt_id: aid,
            base_tree_oid: "tree".to_string(),
            candidate_tree_oid: "tree".to_string(),
            completion_kind: CompletionKind::NonCodeDecision,
            decision_summary: "adopted".to_string(),
        },
    );
    assert!(diff.apply_checked(&adopted).unwrap().delta.is_some());
    let entry = timeline
        .apply_checked(&adopted)
        .unwrap()
        .delta
        .unwrap()
        .entry;

    let (_, snap) = diff.snapshot();
    let after = &snap.attempts[&7];
    assert_eq!(after.state, AttemptState::Integrated);
    assert!(after.pending_manifest.is_none());
    assert!(after.pending_protected_paths.is_empty());

    assert_eq!((entry.seq_id, entry.timestamp_ms), (4, 40));
    assert_eq!(entry.attempt_id, aid);
    assert_eq!(entry.from, AttemptState::WaitingHuman);
    assert_eq!(entry.to, AttemptState::Integrated);
    assert_eq!(timeline.snapshot().1.lanes[&7].last(), Some(&entry));
}
