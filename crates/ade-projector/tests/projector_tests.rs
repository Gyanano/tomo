use ade_projector::{ArbiterInboxProjector, DiffArtifactProjector, ProjectionError, ViewProjector};
use ade_proto::{
    AttentionRequired, EventEnvelope, KernelDomainEvent, Principal, RepoId, SpanId, WaitReason,
    WorkItemId,
};
use proptest::prelude::*;

fn make_event(seq_id: u64, payload: KernelDomainEvent) -> EventEnvelope {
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
        repo_id: RepoId(1),
        target_ref: None,
        work_item_id: Some(WorkItemId(1)),
        attempt_id: None,
        state_revision_from: seq_id.saturating_sub(1),
        state_revision_to: seq_id,
        timestamp_ms: seq_id * 10,
        payload,
    }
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
                    dedupe_key: format!("k-{}", i % 4),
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
