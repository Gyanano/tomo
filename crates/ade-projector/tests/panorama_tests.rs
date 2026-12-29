use ade_projector::{
    BlockerReason, PanoramaBucket, PanoramaProducer, PanoramaProjector, PanoramaSnapshot,
    PanoramaUsage, ProjectionError, ViewProjector,
};
use ade_proto::{
    ArtifactId, ArtifactRef, AttemptEpoch, AttemptId, AttemptState, AttentionKey, AttentionKind,
    AttentionRequired, AttentionScope, BotId, BudgetTurnKind, CompletionKind, DelegationGen,
    DispatchOrigin, EventEnvelope, InterruptionEffects, InterruptionFact, InterruptionId,
    InterruptionObservation, InterruptionReason, InterruptedWorkspace, KernelDomainEvent,
    Principal, RepoId, ResumeAuthority, RootBudget, SpanId, TrustLevel, TurnId, WaitReason,
    WorkItemId, WorkState, WorkspaceId,
};
use serde_json::json;

fn ev(
    seq_id: u64,
    work_item_id: Option<WorkItemId>,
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
        span_id: SpanId(seq_id),
        parent_span_id: None,
        correlation_id: None,
        principal: Principal::Kernel,
        auth_method: None,
        origin_mount_generation: Some(1),
        repo_id: RepoId(1),
        target_ref: None,
        work_item_id,
        attempt_id,
        state_revision_from: seq_id.saturating_sub(1),
        state_revision_to: seq_id,
        timestamp_ms: seq_id * 100,
        payload,
    }
}

fn create_task_ev(
    seq_id: u64,
    wid: u64,
    title: &str,
    deps: Vec<WorkItemId>,
    origin: Option<DispatchOrigin>,
) -> EventEnvelope {
    ev(
        seq_id,
        Some(WorkItemId(wid)),
        None,
        KernelDomainEvent::WorkItemCreated {
            title: title.to_string(),
            spec_revision: 1,
            payload_hash: [0u8; 32],
            trust: TrustLevel::HumanAuthored,
            dependencies: deps,
            root_budget: Some(RootBudget {
                turns: 20,
                tokens: 100_000,
                active_wall_ms: 60_000,
                spawns: 5,
                teammate_calls: 5,
            }),
            plan_id: origin.as_ref().map(|o| o.plan_id),
            dispatch_origin: origin,
        },
    )
}

fn work_state_ev(seq_id: u64, wid: u64, from: WorkState, to: WorkState) -> EventEnvelope {
    ev(
        seq_id,
        Some(WorkItemId(wid)),
        None,
        KernelDomainEvent::WorkStateChanged {
            from,
            to,
            winner_attempt_id: None,
        },
    )
}

fn attempt_created_ev(
    seq_id: u64,
    wid: u64,
    aid: u64,
    parent: Option<u64>,
) -> EventEnvelope {
    ev(
        seq_id,
        Some(WorkItemId(wid)),
        Some(AttemptId(aid)),
        KernelDomainEvent::AttemptCreated {
            parent_attempt_id: parent.map(AttemptId),
            spec_revision: 1,
            epoch: AttemptEpoch(1),
        },
    )
}

fn attempt_state_ev(
    seq_id: u64,
    wid: u64,
    aid: u64,
    from: AttemptState,
    to: AttemptState,
    reason: Option<WaitReason>,
) -> EventEnvelope {
    ev(
        seq_id,
        Some(WorkItemId(wid)),
        Some(AttemptId(aid)),
        KernelDomainEvent::AttemptStateChanged {
            from,
            to,
            epoch: AttemptEpoch(1),
            reason,
        },
    )
}

fn interruption_fact(aid: u64, iid: u64) -> InterruptionFact {
    InterruptionFact {
        interruption_id: InterruptionId(iid),
        attempt_id: AttemptId(aid),
        attempt_epoch: AttemptEpoch(1),
        turn_id: TurnId(1),
        observed: InterruptionObservation {
            exit_status: Some(1),
            normalized_reason: InterruptionReason::RateLimited,
            retry_after_ms: Some(1_000),
            raw_cause_digest: [1u8; 32],
            evidence_ref: ArtifactRef {
                id: ArtifactId(format!("err-{iid}")),
                version: 1,
                content_hash: [2u8; 32],
            },
        },
        effects: InterruptionEffects::default(),
        workspace: InterruptedWorkspace {
            workspace_id: WorkspaceId(1),
            generation: 1,
            snapshot_ref: format!("refs/ade/snap/{iid}"),
            dirty: false,
        },
        session_ref: None,
        budget_left: RootBudget {
            turns: 10,
            tokens: 50_000,
            active_wall_ms: 30_000,
            spawns: 2,
            teammate_calls: 2,
        },
        resume_count: 0,
        not_before_ms: 0,
    }
}

fn budget_reserved_ev(
    seq_id: u64,
    wid: u64,
    aid: u64,
    reservation_id: u64,
    kind: BudgetTurnKind,
    reserved_tokens: u64,
) -> EventEnvelope {
    ev(
        seq_id,
        Some(WorkItemId(wid)),
        Some(AttemptId(aid)),
        KernelDomainEvent::BudgetReserved {
            reservation_id,
            turn_id: TurnId(reservation_id),
            kind,
            autonomous: true,
            amount: RootBudget {
                turns: 1,
                tokens: reserved_tokens,
                active_wall_ms: 5_000,
                spawns: 0,
                teammate_calls: 0,
            },
        },
    )
}

fn budget_settled_ev(
    seq_id: u64,
    wid: u64,
    aid: u64,
    reservation_id: u64,
    reported_tokens: Option<u64>,
    charged_tokens: u64,
) -> EventEnvelope {
    ev(
        seq_id,
        Some(WorkItemId(wid)),
        Some(AttemptId(aid)),
        KernelDomainEvent::BudgetSettled {
            reservation_id,
            reported_tokens,
            charged: RootBudget {
                turns: 1,
                tokens: charged_tokens,
                active_wall_ms: 1_000,
                spawns: 0,
                teammate_calls: 0,
            },
            active_wall_ms: 1_000,
            tree_oid: None,
            new_deliverable: false,
        },
    )
}

fn attention_raised_ev(
    seq_id: u64,
    wid: u64,
    aid: Option<u64>,
    kind: AttentionKind,
    local_id: &str,
    reason: WaitReason,
    blocking: bool,
) -> EventEnvelope {
    let scope = aid
        .map(|id| AttentionScope::Attempt(AttemptId(id)))
        .unwrap_or(AttentionScope::WorkItem(WorkItemId(wid)));
    ev(
        seq_id,
        Some(WorkItemId(wid)),
        aid.map(AttemptId),
        KernelDomainEvent::AttentionRaised {
            attention: AttentionRequired {
                key: AttentionKey::new(scope, kind, local_id),
                dedupe_key: local_id.to_string(),
                reason,
                blocking,
                work_item_id: Some(WorkItemId(wid)),
                attempt_id: aid.map(AttemptId),
                request_id: None,
                summary: format!("{kind:?}"),
                manifest_digest_hex: None,
                protected_paths: vec![],
            },
        },
    )
}

fn assert_partition(snap: &PanoramaSnapshot) {
    let counts = snap.bucket_counts();
    assert_eq!(counts.len(), 4);
    let total: usize = counts.values().sum();
    assert_eq!(total, snap.tasks.len());
}

#[test]
fn json_contract_exact_tags_and_no_host_only_fields() {
    assert_eq!(serde_json::to_value(PanoramaBucket::NeedsYou).unwrap(), json!("needs_you"));
    assert_eq!(serde_json::to_value(PanoramaBucket::Active).unwrap(), json!("active"));
    assert_eq!(serde_json::to_value(PanoramaBucket::Failed).unwrap(), json!("failed"));
    assert_eq!(serde_json::to_value(PanoramaBucket::Done).unwrap(), json!("done"));

    assert_eq!(serde_json::to_value(PanoramaProducer::Human).unwrap(), json!({ "kind": "human" }));
    assert_eq!(
        serde_json::to_value(PanoramaProducer::Bot {
            bot_id: BotId("coder".to_string()),
            plan_id: 7,
        })
        .unwrap(),
        json!({ "kind": "bot", "bot_id": "coder", "plan_id": 7 })
    );
    assert_eq!(
        serde_json::to_value(PanoramaProducer::External {
            source: "github".to_string(),
        })
        .unwrap(),
        json!({ "kind": "external", "source": "github" })
    );

    let blockers = vec![
        (BlockerReason::None, json!({ "kind": "none" })),
        (
            BlockerReason::WaitingUpstream {
                work_item_ids: vec![WorkItemId(1), WorkItemId(2)],
            },
            json!({ "kind": "waiting_upstream", "work_item_ids": [1, 2] }),
        ),
        (BlockerReason::WaitingSlot, json!({ "kind": "waiting_slot" })),
        (BlockerReason::WaitingHuman, json!({ "kind": "waiting_human" })),
        (
            BlockerReason::Interrupted {
                attempt_id: AttemptId(3),
                interruption_id: InterruptionId(9),
            },
            json!({ "kind": "interrupted", "attempt_id": 3, "interruption_id": 9 }),
        ),
        (BlockerReason::RateLimited, json!({ "kind": "rate_limited" })),
        (BlockerReason::BudgetExhausted, json!({ "kind": "budget_exhausted" })),
        (
            BlockerReason::WaitingWorkers { count: 2 },
            json!({ "kind": "waiting_workers", "count": 2 }),
        ),
    ];
    for (variant, expected) in blockers {
        assert_eq!(serde_json::to_value(&variant).unwrap(), expected);
        let decoded: BlockerReason = serde_json::from_value(expected).unwrap();
        assert_eq!(decoded, variant);
    }

    let mut p = PanoramaProjector::new();
    p.apply_checked(&create_task_ev(1, 1, "check fields", vec![], None))
        .unwrap();
    let (_, snap) = p.snapshot();
    let task_json = serde_json::to_value(&snap.tasks[&1]).unwrap();
    let obj = task_json.as_object().unwrap();
    for forbidden in ["bot_id", "driver", "model", "reasoning_effort", "archived"] {
        assert!(!obj.contains_key(forbidden), "host-only field {forbidden} must be omitted");
    }
}

#[test]
fn producer_derivation_human_and_bot() {
    let mut p = PanoramaProjector::new();
    p.apply_checked(&create_task_ev(1, 1, "human task", vec![], None))
        .unwrap();
    p.apply_checked(&create_task_ev(
        2,
        2,
        "bot task",
        vec![],
        Some(DispatchOrigin {
            plan_id: 42,
            owner_bot_id: BotId("planner".to_string()),
            owner_work_item_id: Some(WorkItemId(1)),
            origin_command_id: 99,
            plan_digest: [7u8; 32],
        }),
    ))
    .unwrap();

    let (_, snap) = p.snapshot();
    assert_eq!(snap.tasks[&1].producer, PanoramaProducer::Human);
    assert_eq!(
        snap.tasks[&2].producer,
        PanoramaProducer::Bot {
            bot_id: BotId("planner".to_string()),
            plan_id: 42,
        }
    );
}

#[test]
fn all_eight_blocker_variants_and_strict_bucket_partition() {
    let mut p = PanoramaProjector::new();
    let mut seq = 1u64;
    let mut next = || {
        let s = seq;
        seq += 1;
        s
    };

    // Task 1: None (Running + Executing) -> Active
    p.apply_checked(&create_task_ev(next(), 1, "executing", vec![], None)).unwrap();
    p.apply_checked(&work_state_ev(next(), 1, WorkState::Blocked, WorkState::Running)).unwrap();
    p.apply_checked(&attempt_created_ev(next(), 1, 10, None)).unwrap();
    p.apply_checked(&attempt_state_ev(next(), 1, 10, AttemptState::Queued, AttemptState::Executing, None)).unwrap();

    // Task 2: WaitingSlot (Queued attempt) -> Active
    p.apply_checked(&create_task_ev(next(), 2, "queued", vec![], None)).unwrap();
    p.apply_checked(&work_state_ev(next(), 2, WorkState::Blocked, WorkState::Runnable)).unwrap();
    p.apply_checked(&attempt_created_ev(next(), 2, 20, None)).unwrap();

    // Task 3: WaitingWorkers (2 active children) -> Active
    p.apply_checked(&create_task_ev(next(), 3, "waiting workers", vec![], None)).unwrap();
    p.apply_checked(&work_state_ev(next(), 3, WorkState::Blocked, WorkState::Running)).unwrap();
    p.apply_checked(&attempt_created_ev(next(), 3, 30, None)).unwrap();
    p.apply_checked(&attempt_state_ev(next(), 3, 30, AttemptState::Queued, AttemptState::Executing, None)).unwrap();
    p.apply_checked(&ev(
        next(),
        Some(WorkItemId(3)),
        Some(AttemptId(30)),
        KernelDomainEvent::WorkerSpawned {
            parent_attempt_id: AttemptId(30),
            child_attempt_id: AttemptId(31),
            delegation_gen: DelegationGen(1),
            call_id: "c1".to_string(),
            yielded_turn_id: TurnId(1),
        },
    ))
    .unwrap();
    p.apply_checked(&ev(
        next(),
        Some(WorkItemId(3)),
        Some(AttemptId(30)),
        KernelDomainEvent::WorkerSpawned {
            parent_attempt_id: AttemptId(30),
            child_attempt_id: AttemptId(32),
            delegation_gen: DelegationGen(1),
            call_id: "c2".to_string(),
            yielded_turn_id: TurnId(1),
        },
    ))
    .unwrap();

    // Task 4: WaitingUpstream (depends on Task 1 which is Running) -> Active
    p.apply_checked(&create_task_ev(next(), 4, "upstream", vec![WorkItemId(1)], None)).unwrap();

    // Task 5: RateLimited (Cooldown) -> Active
    p.apply_checked(&create_task_ev(next(), 5, "rate limited", vec![], None)).unwrap();
    p.apply_checked(&work_state_ev(next(), 5, WorkState::Blocked, WorkState::Running)).unwrap();
    p.apply_checked(&attempt_created_ev(next(), 5, 50, None)).unwrap();
    p.apply_checked(&attempt_state_ev(
        next(),
        5,
        50,
        AttemptState::Executing,
        AttemptState::Cooldown,
        Some(WaitReason::RateLimitExhausted),
    ))
    .unwrap();

    // Task 6: WaitingHuman (Approval) -> NeedsYou
    p.apply_checked(&create_task_ev(next(), 6, "needs human", vec![], None)).unwrap();
    p.apply_checked(&work_state_ev(next(), 6, WorkState::Blocked, WorkState::WaitingHuman)).unwrap();
    p.apply_checked(&attempt_created_ev(next(), 6, 60, None)).unwrap();
    p.apply_checked(&attempt_state_ev(
        next(),
        6,
        60,
        AttemptState::Executing,
        AttemptState::WaitingHuman,
        Some(WaitReason::Approval),
    ))
    .unwrap();

    // Task 7: BudgetExhausted -> NeedsYou
    p.apply_checked(&create_task_ev(next(), 7, "no budget", vec![], None)).unwrap();
    p.apply_checked(&work_state_ev(next(), 7, WorkState::Blocked, WorkState::WaitingHuman)).unwrap();
    p.apply_checked(&attempt_created_ev(next(), 7, 70, None)).unwrap();
    p.apply_checked(&attempt_state_ev(
        next(),
        7,
        70,
        AttemptState::Executing,
        AttemptState::WaitingHuman,
        Some(WaitReason::BudgetExhausted),
    ))
    .unwrap();

    // Task 8: Interrupted -> Failed
    p.apply_checked(&create_task_ev(next(), 8, "interrupted", vec![], None)).unwrap();
    p.apply_checked(&work_state_ev(next(), 8, WorkState::Blocked, WorkState::WaitingHuman)).unwrap();
    p.apply_checked(&attempt_created_ev(next(), 8, 80, None)).unwrap();
    p.apply_checked(&ev(
        next(),
        Some(WorkItemId(8)),
        Some(AttemptId(80)),
        KernelDomainEvent::AttemptInterrupted {
            fact: interruption_fact(80, 501),
        },
    ))
    .unwrap();

    // Task 9: Done (Succeeded) -> Done
    p.apply_checked(&create_task_ev(next(), 9, "done", vec![], None)).unwrap();
    p.apply_checked(&work_state_ev(next(), 9, WorkState::Running, WorkState::Succeeded)).unwrap();

    // Task 10: Cancelled -> Failed
    p.apply_checked(&create_task_ev(next(), 10, "cancelled", vec![], None)).unwrap();
    p.apply_checked(&work_state_ev(next(), 10, WorkState::Running, WorkState::Cancelled)).unwrap();

    // Task 11: Failed -> Failed
    p.apply_checked(&create_task_ev(next(), 11, "failed", vec![], None)).unwrap();
    p.apply_checked(&work_state_ev(next(), 11, WorkState::Running, WorkState::Failed)).unwrap();

    let (_, snap) = p.snapshot();
    assert_eq!(snap.tasks[&1].blocker, BlockerReason::None);
    assert_eq!(snap.tasks[&1].bucket, PanoramaBucket::Active);

    assert_eq!(snap.tasks[&2].blocker, BlockerReason::WaitingSlot);
    assert_eq!(snap.tasks[&2].bucket, PanoramaBucket::Active);

    assert_eq!(snap.tasks[&3].blocker, BlockerReason::WaitingWorkers { count: 2 });
    assert_eq!(snap.tasks[&3].bucket, PanoramaBucket::Active);
    assert_eq!(snap.tasks[&3].attempts.len(), 1);
    assert_eq!(snap.tasks[&3].attempts[0].workers.len(), 2);
    assert_eq!(snap.tasks[&3].attempts[0].workers[0].parent_attempt_id, AttemptId(30));

    assert_eq!(
        snap.tasks[&4].blocker,
        BlockerReason::WaitingUpstream {
            work_item_ids: vec![WorkItemId(1)]
        }
    );
    assert_eq!(snap.tasks[&4].bucket, PanoramaBucket::Active);

    assert_eq!(snap.tasks[&5].blocker, BlockerReason::RateLimited);
    assert_eq!(snap.tasks[&5].bucket, PanoramaBucket::Active);

    assert_eq!(snap.tasks[&6].blocker, BlockerReason::WaitingHuman);
    assert_eq!(snap.tasks[&6].bucket, PanoramaBucket::NeedsYou);

    assert_eq!(snap.tasks[&7].blocker, BlockerReason::BudgetExhausted);
    assert_eq!(snap.tasks[&7].bucket, PanoramaBucket::NeedsYou);

    assert_eq!(
        snap.tasks[&8].blocker,
        BlockerReason::Interrupted {
            attempt_id: AttemptId(80),
            interruption_id: InterruptionId(501),
        }
    );
    assert_eq!(snap.tasks[&8].bucket, PanoramaBucket::Failed);

    assert_eq!(snap.tasks[&9].blocker, BlockerReason::None);
    assert_eq!(snap.tasks[&9].bucket, PanoramaBucket::Done);

    assert_eq!(snap.tasks[&10].blocker, BlockerReason::None);
    assert_eq!(snap.tasks[&10].bucket, PanoramaBucket::Failed);

    assert_eq!(snap.tasks[&11].blocker, BlockerReason::None);
    assert_eq!(snap.tasks[&11].bucket, PanoramaBucket::Failed);

    let counts = snap.bucket_counts();
    assert_eq!(counts[&PanoramaBucket::Active], 5);
    assert_eq!(counts[&PanoramaBucket::NeedsYou], 2);
    assert_eq!(counts[&PanoramaBucket::Failed], 3);
    assert_eq!(counts[&PanoramaBucket::Done], 1);
    assert_partition(&snap);

    // Returning one worker decrements WaitingWorkers count from 2 to 1.
    p.apply_checked(&ev(
        next(),
        Some(WorkItemId(3)),
        Some(AttemptId(31)),
        KernelDomainEvent::ChildReturned {
            parent_attempt_id: AttemptId(30),
            child_attempt_id: AttemptId(31),
            delegation_gen: DelegationGen(1),
            return_evidence_ref: ArtifactRef {
                id: ArtifactId("ret-31".to_string()),
                version: 1,
                content_hash: [3u8; 32],
            },
            trust: TrustLevel::InternalDerived,
        },
    ))
    .unwrap();
    let (_, snap2) = p.snapshot();
    assert_eq!(snap2.tasks[&3].blocker, BlockerReason::WaitingWorkers { count: 1 });
    assert_eq!(snap2.tasks[&3].attempts[0].workers[0].state, AttemptState::Returned);

    // Completing upstream Task 1 unblocks Task 4 automatically.
    p.apply_checked(&work_state_ev(next(), 1, WorkState::Running, WorkState::Succeeded))
        .unwrap();
    let (_, snap3) = p.snapshot();
    assert_eq!(snap3.tasks[&4].blocker, BlockerReason::None);
    assert_eq!(snap3.tasks[&1].bucket, PanoramaBucket::Done);
    assert_partition(&snap3);
}

#[test]
fn blocker_priority_order_unwinds_from_highest_to_lowest() {
    let mut p = PanoramaProjector::new();
    let mut seq = 1u64;
    let mut next = || {
        let s = seq;
        seq += 1;
        s
    };

    // Upstream task (never succeeds during this test).
    p.apply_checked(&create_task_ev(next(), 1, "upstream", vec![], None)).unwrap();

    // Task 2 accumulates EVERY blocker simultaneously, then unwinds them one by one.
    p.apply_checked(&create_task_ev(next(), 2, "stacked", vec![WorkItemId(1)], None)).unwrap();
    p.apply_checked(&work_state_ev(next(), 2, WorkState::Blocked, WorkState::WaitingHuman)).unwrap();

    // Queued attempt -> WaitingSlot (Wait: upstream is already present so upstream beats slot!)
    p.apply_checked(&attempt_created_ev(next(), 2, 100, None)).unwrap();
    // Spawn worker -> WaitingWorkers (Wait: upstream still beats workers!)
    p.apply_checked(&ev(
        next(),
        Some(WorkItemId(2)),
        Some(AttemptId(100)),
        KernelDomainEvent::WorkerSpawned {
            parent_attempt_id: AttemptId(100),
            child_attempt_id: AttemptId(101),
            delegation_gen: DelegationGen(1),
            call_id: "w".to_string(),
            yielded_turn_id: TurnId(1),
        },
    ))
    .unwrap();
    // Rate limited attention -> beats upstream!
    p.apply_checked(&attention_raised_ev(
        next(),
        2,
        Some(100),
        AttentionKind::RateLimitExhausted,
        "rate-1",
        WaitReason::RateLimitExhausted,
        true,
    ))
    .unwrap();
    assert_eq!(p.snapshot().1.tasks[&2].blocker, BlockerReason::RateLimited);
    assert_eq!(p.snapshot().1.tasks[&2].bucket, PanoramaBucket::NeedsYou);

    // WaitingHuman attention -> beats RateLimited!
    p.apply_checked(&attention_raised_ev(
        next(),
        2,
        Some(100),
        AttentionKind::Approval,
        "appr-1",
        WaitReason::Approval,
        true,
    ))
    .unwrap();
    assert_eq!(p.snapshot().1.tasks[&2].blocker, BlockerReason::WaitingHuman);

    // BudgetExhausted attention -> beats WaitingHuman!
    p.apply_checked(&attention_raised_ev(
        next(),
        2,
        Some(100),
        AttentionKind::BudgetExhausted,
        "bud-1",
        WaitReason::BudgetExhausted,
        true,
    ))
    .unwrap();
    assert_eq!(p.snapshot().1.tasks[&2].blocker, BlockerReason::BudgetExhausted);

    // Interrupted -> beats BudgetExhausted (and moves bucket to Failed)!
    p.apply_checked(&ev(
        next(),
        Some(WorkItemId(2)),
        Some(AttemptId(100)),
        KernelDomainEvent::AttemptInterrupted {
            fact: interruption_fact(100, 777),
        },
    ))
    .unwrap();
    assert_eq!(
        p.snapshot().1.tasks[&2].blocker,
        BlockerReason::Interrupted {
            attempt_id: AttemptId(100),
            interruption_id: InterruptionId(777),
        }
    );
    assert_eq!(p.snapshot().1.tasks[&2].bucket, PanoramaBucket::Failed);

    // Unwind Interrupted -> BudgetExhausted (NeedsYou)
    p.apply_checked(&ev(
        next(),
        Some(WorkItemId(2)),
        Some(AttemptId(100)),
        KernelDomainEvent::AttemptResumed {
            interruption_id: InterruptionId(777),
            authority: ResumeAuthority::Human,
        },
    ))
    .unwrap();
    assert_eq!(p.snapshot().1.tasks[&2].blocker, BlockerReason::BudgetExhausted);
    assert_eq!(p.snapshot().1.tasks[&2].bucket, PanoramaBucket::NeedsYou);

    // Unwind BudgetExhausted -> WaitingHuman
    p.apply_checked(&ev(
        next(),
        Some(WorkItemId(2)),
        Some(AttemptId(100)),
        KernelDomainEvent::AttentionResolved {
            key: AttentionKey::new(
                AttentionScope::Attempt(AttemptId(100)),
                AttentionKind::BudgetExhausted,
                "bud-1",
            ),
            resolution: "topped up".to_string(),
        },
    ))
    .unwrap();
    assert_eq!(p.snapshot().1.tasks[&2].blocker, BlockerReason::WaitingHuman);

    // Unwind WaitingHuman -> RateLimited
    p.apply_checked(&ev(
        next(),
        Some(WorkItemId(2)),
        Some(AttemptId(100)),
        KernelDomainEvent::AttentionResolved {
            key: AttentionKey::new(
                AttentionScope::Attempt(AttemptId(100)),
                AttentionKind::Approval,
                "appr-1",
            ),
            resolution: "approved".to_string(),
        },
    ))
    .unwrap();
    assert_eq!(p.snapshot().1.tasks[&2].blocker, BlockerReason::RateLimited);

    // Unwind RateLimited -> WaitingUpstream
    p.apply_checked(&ev(
        next(),
        Some(WorkItemId(2)),
        Some(AttemptId(100)),
        KernelDomainEvent::AttentionResolved {
            key: AttentionKey::new(
                AttentionScope::Attempt(AttemptId(100)),
                AttentionKind::RateLimitExhausted,
                "rate-1",
            ),
            resolution: "cleared".to_string(),
        },
    ))
    .unwrap();
    p.apply_checked(&work_state_ev(next(), 2, WorkState::WaitingHuman, WorkState::Running))
        .unwrap();
    assert_eq!(
        p.snapshot().1.tasks[&2].blocker,
        BlockerReason::WaitingUpstream {
            work_item_ids: vec![WorkItemId(1)]
        }
    );
    assert_eq!(p.snapshot().1.tasks[&2].bucket, PanoramaBucket::Active);

    // Unwind WaitingUpstream -> WaitingWorkers
    p.apply_checked(&work_state_ev(next(), 1, WorkState::Blocked, WorkState::Succeeded))
        .unwrap();
    assert_eq!(
        p.snapshot().1.tasks[&2].blocker,
        BlockerReason::WaitingWorkers { count: 1 }
    );

    // Unwind WaitingWorkers -> WaitingSlot (worker returns, parent resumes, another attempt is queued)
    p.apply_checked(&ev(
        next(),
        Some(WorkItemId(2)),
        Some(AttemptId(101)),
        KernelDomainEvent::ChildReturned {
            parent_attempt_id: AttemptId(100),
            child_attempt_id: AttemptId(101),
            delegation_gen: DelegationGen(1),
            return_evidence_ref: ArtifactRef {
                id: ArtifactId("ret-101".to_string()),
                version: 1,
                content_hash: [4u8; 32],
            },
            trust: TrustLevel::InternalDerived,
        },
    ))
    .unwrap();
    p.apply_checked(&attempt_created_ev(next(), 2, 102, None)).unwrap();
    p.apply_checked(&ev(
        next(),
        Some(WorkItemId(2)),
        Some(AttemptId(100)),
        KernelDomainEvent::ParentResumedFromChildren {
            parent_attempt_id: AttemptId(100),
            delegation_gen: DelegationGen(1),
            child_count: 1,
            effective_trust: TrustLevel::InternalDerived,
        },
    ))
    .unwrap();
    assert_eq!(p.snapshot().1.tasks[&2].blocker, BlockerReason::WaitingSlot);

    // Unwind WaitingSlot -> None
    p.apply_checked(&attempt_state_ev(
        next(),
        2,
        102,
        AttemptState::Queued,
        AttemptState::Executing,
        None,
    ))
    .unwrap();
    assert_eq!(p.snapshot().1.tasks[&2].blocker, BlockerReason::None);
    assert_eq!(p.snapshot().1.tasks[&2].bucket, PanoramaBucket::Active);
}

#[test]
fn usage_counts_all_turns_sums_only_reported_tokens_and_marks_estimated() {
    let mut p = PanoramaProjector::new();
    p.apply_checked(&create_task_ev(1, 1, "usage task", vec![], None)).unwrap();
    p.apply_checked(&attempt_created_ev(2, 1, 10, None)).unwrap();
    p.apply_checked(&ev(
        3,
        Some(WorkItemId(1)),
        Some(AttemptId(10)),
        KernelDomainEvent::WorkerSpawned {
            parent_attempt_id: AttemptId(10),
            child_attempt_id: AttemptId(11),
            delegation_gen: DelegationGen(1),
            call_id: "w1".to_string(),
            yielded_turn_id: TurnId(1),
        },
    ))
    .unwrap();

    // Coding turn on root (reported 1_200 tokens, reserved 5_000, charged 1_500)
    p.apply_checked(&budget_reserved_ev(4, 1, 10, 1, BudgetTurnKind::Coding, 5_000))
        .unwrap();
    p.apply_checked(&budget_settled_ev(5, 1, 10, 1, Some(1_200), 1_500))
        .unwrap();

    // Review turn on root (reported 300 tokens)
    p.apply_checked(&budget_reserved_ev(6, 1, 10, 2, BudgetTurnKind::Review, 2_000))
        .unwrap();
    p.apply_checked(&budget_settled_ev(7, 1, 10, 2, Some(300), 400))
        .unwrap();

    // In-flight turn on worker (reserved, NOT settled yet -> counts turn, NOT estimated yet)
    p.apply_checked(&budget_reserved_ev(8, 1, 11, 3, BudgetTurnKind::Worker, 4_000))
        .unwrap();
    let (_, snap_mid) = p.snapshot();
    assert_eq!(
        snap_mid.tasks[&1].usage,
        PanoramaUsage {
            turns: 3,
            tokens_reported: 1_500,
            is_estimated: false,
        }
    );

    // Worker turn settles with reported_tokens = None (charged 4_000 MUST NOT be summed!)
    p.apply_checked(&budget_settled_ev(9, 1, 11, 3, None, 4_000))
        .unwrap();
    // Subsequent reported turn keeps is_estimated = true (sticky lower bound).
    p.apply_checked(&budget_reserved_ev(10, 1, 10, 4, BudgetTurnKind::Coding, 1_000))
        .unwrap();
    p.apply_checked(&budget_settled_ev(11, 1, 10, 4, Some(500), 500))
        .unwrap();

    let (_, snap) = p.snapshot();
    let task = &snap.tasks[&1];
    assert_eq!(
        task.usage,
        PanoramaUsage {
            turns: 4,
            tokens_reported: 2_000,
            is_estimated: true,
        }
    );
    assert_eq!(
        task.attempts[0].usage,
        PanoramaUsage {
            turns: 3,
            tokens_reported: 2_000,
            is_estimated: false,
        }
    );
    assert_eq!(
        task.attempts[0].workers[0].usage,
        PanoramaUsage {
            turns: 1,
            tokens_reported: 0,
            is_estimated: true,
        }
    );
}

#[test]
fn frozen_v4_attention_key_does_not_reopen_after_json_snapshot_restore() {
    let mut p = PanoramaProjector::new();
    p.apply_checked(&create_task_ev(1, 1, "attn", vec![], None)).unwrap();
    p.apply_checked(&work_state_ev(2, 1, WorkState::Blocked, WorkState::Running)).unwrap();
    p.apply_checked(&attention_raised_ev(
        3,
        1,
        None,
        AttentionKind::Approval,
        "req-1",
        WaitReason::Approval,
        true,
    ))
    .unwrap();
    p.apply_checked(&ev(
        4,
        Some(WorkItemId(1)),
        None,
        KernelDomainEvent::AttentionResolved {
            key: AttentionKey::new(
                AttentionScope::WorkItem(WorkItemId(1)),
                AttentionKind::Approval,
                "req-1",
            ),
            resolution: "approved".to_string(),
        },
    ))
    .unwrap();

    // Round-trip via JSON snapshot persistence.
    let (cur, snap) = p.snapshot();
    let encoded = serde_json::to_string(&snap).unwrap();
    let decoded: PanoramaSnapshot = serde_json::from_str(&encoded).unwrap();
    let mut restored = PanoramaProjector::from_snapshot(cur, decoded);

    // Re-raising the closed v4 key MUST remain closed.
    let batch = restored
        .apply_checked(&attention_raised_ev(
            5,
            1,
            None,
            AttentionKind::Approval,
            "req-1",
            WaitReason::Approval,
            true,
        ))
        .unwrap();
    assert!(batch.delta.is_none());
    let (_, after) = restored.snapshot();
    assert_eq!(after.tasks[&1].blocker, BlockerReason::None);
    assert_eq!(after.tasks[&1].bucket, PanoramaBucket::Active);
}

#[test]
fn snapshot_restore_incremental_fold_and_duplicate_idempotency() {
    let events = vec![
        create_task_ev(1, 1, "first", vec![], None),
        create_task_ev(2, 2, "second", vec![WorkItemId(1)], None),
        attempt_created_ev(3, 1, 10, None),
        budget_reserved_ev(4, 1, 10, 1, BudgetTurnKind::Coding, 3_000),
        ev(
            5,
            Some(WorkItemId(1)),
            Some(AttemptId(10)),
            KernelDomainEvent::HeartbeatTick { workspace_id: None },
        ),
        budget_settled_ev(6, 1, 10, 1, None, 3_000),
        ev(
            7,
            Some(WorkItemId(1)),
            Some(AttemptId(10)),
            KernelDomainEvent::WorkerSpawned {
                parent_attempt_id: AttemptId(10),
                child_attempt_id: AttemptId(11),
                delegation_gen: DelegationGen(1),
                call_id: "c".to_string(),
                yielded_turn_id: TurnId(2),
            },
        ),
        ev(
            8,
            Some(WorkItemId(1)),
            Some(AttemptId(10)),
            KernelDomainEvent::NonCodeDecisionAdopted {
                winner_attempt_id: AttemptId(10),
                base_tree_oid: "a".to_string(),
                candidate_tree_oid: "b".to_string(),
                completion_kind: CompletionKind::NonCodeDecision,
                decision_summary: "ok".to_string(),
            },
        ),
        work_state_ev(9, 1, WorkState::Running, WorkState::Succeeded),
    ];

    let mut full = PanoramaProjector::new();
    for e in &events {
        full.apply_checked(e).unwrap();
    }

    // Check every split point through JSON round-trip.
    for split in 0..=events.len() {
        let mut prefix = PanoramaProjector::new();
        for e in &events[..split] {
            prefix.apply_checked(e).unwrap();
        }
        let (cur, snap) = prefix.snapshot();
        let roundtripped: PanoramaSnapshot =
            serde_json::from_str(&serde_json::to_string(&snap).unwrap()).unwrap();
        let mut resumed = PanoramaProjector::from_snapshot(cur, roundtripped);
        for e in &events[split..] {
            resumed.apply_checked(e).unwrap();
        }
        assert_eq!(full.snapshot(), resumed.snapshot(), "T9 mismatch at split {split}");
    }

    // Duplicate delivery is idempotent; gaps return ProjectionError::Gap.
    let before = full.snapshot();
    let dup = full.apply_checked(&events[0]).unwrap();
    assert_eq!(dup.from_cursor_exclusive, 9);
    assert_eq!(dup.to_cursor_inclusive, 9);
    assert!(dup.delta.is_none());
    assert_eq!(full.snapshot(), before);

    assert_eq!(
        full.apply_checked(&ev(
            11,
            None,
            None,
            KernelDomainEvent::HeartbeatTick { workspace_id: None },
        )),
        Err(ProjectionError::Gap {
            expected: 10,
            got: 11,
        })
    );
    assert_eq!(full.cursor(), 9);
}

#[test]
fn settled_resolves_owner_from_reservation_and_top_up_clears_attempt_budget_wait() {
    let mut p = PanoramaProjector::new();
    p.apply_checked(&create_task_ev(1, 1, "topup", vec![], None)).unwrap();
    p.apply_checked(&work_state_ev(2, 1, WorkState::Blocked, WorkState::Running)).unwrap();
    p.apply_checked(&attempt_created_ev(3, 1, 10, None)).unwrap();
    p.apply_checked(&budget_reserved_ev(4, 1, 10, 42, BudgetTurnKind::Coding, 2_000))
        .unwrap();
    // BudgetSettled without work_item_id or attempt_id still attributes via reservation_id.
    p.apply_checked(&ev(
        5,
        None,
        None,
        KernelDomainEvent::BudgetSettled {
            reservation_id: 42,
            reported_tokens: Some(850),
            charged: RootBudget {
                turns: 1,
                tokens: 900,
                active_wall_ms: 500,
                spawns: 0,
                teammate_calls: 0,
            },
            active_wall_ms: 500,
            tree_oid: None,
            new_deliverable: false,
        },
    ))
    .unwrap();
    let (_, snap1) = p.snapshot();
    assert_eq!(snap1.tasks[&1].usage.turns, 1);
    assert_eq!(snap1.tasks[&1].usage.tokens_reported, 850);
    assert!(!snap1.tasks[&1].usage.is_estimated);
    assert_eq!(snap1.tasks[&1].attempts[0].usage.tokens_reported, 850);

    // WaitReason::BudgetExhausted set on attempt -> cleared by BudgetToppedUp.
    p.apply_checked(&attempt_state_ev(
        6,
        1,
        10,
        AttemptState::Executing,
        AttemptState::WaitingHuman,
        Some(WaitReason::BudgetExhausted),
    ))
    .unwrap();
    assert_eq!(p.snapshot().1.tasks[&1].blocker, BlockerReason::BudgetExhausted);
    assert_eq!(p.snapshot().1.tasks[&1].bucket, PanoramaBucket::NeedsYou);

    p.apply_checked(&ev(
        7,
        Some(WorkItemId(1)),
        None,
        KernelDomainEvent::BudgetToppedUp {
            command_id: 1,
            amounts: RootBudget {
                turns: 5,
                tokens: 10_000,
                active_wall_ms: 5_000,
                spawns: 1,
                teammate_calls: 1,
            },
        },
    ))
    .unwrap();
    assert_eq!(p.snapshot().1.tasks[&1].blocker, BlockerReason::WaitingHuman);

    // AttemptStateChanged with WaitReason::Interrupted sets Interrupted and Failed bucket.
    p.apply_checked(&attempt_state_ev(
        8,
        1,
        10,
        AttemptState::WaitingHuman,
        AttemptState::WaitingHuman,
        Some(WaitReason::Interrupted(InterruptionId(88))),
    ))
    .unwrap();
    assert_eq!(
        p.snapshot().1.tasks[&1].blocker,
        BlockerReason::Interrupted {
            attempt_id: AttemptId(10),
            interruption_id: InterruptionId(88),
        }
    );
    assert_eq!(p.snapshot().1.tasks[&1].bucket, PanoramaBucket::Failed);
}

#[test]
fn non_blocking_attention_and_reused_legacy_key_semantics() {
    let mut p = PanoramaProjector::new();
    p.apply_checked(&create_task_ev(1, 1, "legacy", vec![], None)).unwrap();
    p.apply_checked(&work_state_ev(2, 1, WorkState::Blocked, WorkState::Running)).unwrap();

    // Non-blocking attention does not trigger WaitingHuman or NeedsYou.
    p.apply_checked(&attention_raised_ev(
        3,
        1,
        None,
        AttentionKind::ReviewReady,
        "info-1",
        WaitReason::Approval,
        false,
    ))
    .unwrap();
    assert_eq!(p.snapshot().1.tasks[&1].blocker, BlockerReason::None);
    assert_eq!(p.snapshot().1.tasks[&1].bucket, PanoramaBucket::Active);

    // Legacy key may reopen after being closed (per AttentionStatus::on_raised).
    p.apply_checked(&attention_raised_ev(
        4,
        1,
        None,
        AttentionKind::Legacy,
        "legacy-1",
        WaitReason::Approval,
        true,
    ))
    .unwrap();
    assert_eq!(p.snapshot().1.tasks[&1].blocker, BlockerReason::WaitingHuman);
    assert_eq!(p.snapshot().1.tasks[&1].bucket, PanoramaBucket::NeedsYou);

    p.apply_checked(&ev(
        5,
        Some(WorkItemId(1)),
        None,
        KernelDomainEvent::AttentionResolved {
            key: AttentionKey::new(
                AttentionScope::WorkItem(WorkItemId(1)),
                AttentionKind::Legacy,
                "legacy-1",
            ),
            resolution: "done".to_string(),
        },
    ))
    .unwrap();
    assert_eq!(p.snapshot().1.tasks[&1].blocker, BlockerReason::None);

    p.apply_checked(&attention_raised_ev(
        6,
        1,
        None,
        AttentionKind::Legacy,
        "legacy-1",
        WaitReason::Approval,
        true,
    ))
    .unwrap();
    assert_eq!(p.snapshot().1.tasks[&1].blocker, BlockerReason::WaitingHuman);
    assert_eq!(p.snapshot().1.tasks[&1].bucket, PanoramaBucket::NeedsYou);
}
