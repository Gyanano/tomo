use std::collections::{BTreeMap, BTreeSet};

use ade_kernel::{
    recover_from_wal, EffectReconciler, EffectRecord, KernelError, ProbeOutcome, WalStore,
};
use ade_proto::{
    ActionClass, ArtifactId, ArtifactRef, AttemptEpoch, AttemptId, AttemptState, EffectId,
    EffectPhase, EventEnvelope, KernelDomainEvent, Principal, RepoId, SpanId, TrustLevel,
    WaitReason, WorkspaceId, WorkspaceState,
};

struct MapReconciler {
    outcomes: BTreeMap<u64, ProbeOutcome>,
}

impl EffectReconciler for MapReconciler {
    fn probe_effect(&self, effect: &EffectRecord) -> ProbeOutcome {
        self.outcomes
            .get(&effect.effect_id.0)
            .cloned()
            .unwrap_or(ProbeOutcome::Inconclusive {
                reason: "timeout".to_string(),
            })
    }
}

fn mk_ev(seq: u64, attempt_id: Option<AttemptId>, payload: KernelDomainEvent) -> EventEnvelope {
    EventEnvelope {
        schema_version: 2,
        event_id: seq,
        seq_id: seq,
        command_id: None,
        causation_id: None,
        transaction_id: seq,
        span_id: SpanId(seq),
        parent_span_id: None,
        correlation_id: None,
        principal: Principal::Kernel,
        auth_method: None,
        origin_mount_generation: None,
        repo_id: RepoId(1),
        target_ref: None,
        work_item_id: None,
        attempt_id,
        state_revision_from: 0,
        state_revision_to: seq,
        timestamp_ms: seq * 10,
        payload,
    }
}

#[test]
fn t8_crash_recovery_probes_three_outcomes_and_blocks_unknown_blind_retry() {
    let mut wal = WalStore::open_in_memory().unwrap();

    // Seed 3 Dispatching effects (committed, not-applied, inconclusive)
    for eid in [1u64, 2, 3] {
        let m = ade_proto::ActionManifest {
            request_id: ade_proto::RequestId(eid),
            attempt_id: AttemptId(1),
            attempt_epoch: AttemptEpoch(1),
            lease_generation: 1,
            action_class: ActionClass::TicketWriteback,
            exe_path: "connector".into(),
            exe_digest: [0; 32],
            argv: vec![],
            cwd_rel: ".".into(),
            env_hash: [0; 32],
            tree_oid: "t".into(),
            target_resource: format!("ticket:local/{eid}"),
            expected_old: None,
            policy_deps: ade_proto::PolicyDeps::unknown(),
            affected_paths: vec![],
            identity: Default::default(),
        };
        let evidence = ade_policy::arbiter::verify_arbiter_channel(
            ade_policy::arbiter::ArbiterChannelRequest {
                presented_session_token: "s",
                expected_session_token: "s",
                presented_repo_instance: "r",
                presented_mount_generation: 1,
                live_repo_instance: "r",
                live_mount_generation: 1,
                user: ade_proto::UserId("alice".into()),
                command_id: eid,
            },
            &ade_policy::arbiter::ApproveOneShot {
                attempt_id: m.attempt_id,
                request_id: m.request_id,
                expires_at_ms: 9999,
            },
        )
        .unwrap();
        let dec = ade_policy::arbiter::AuthenticatedHumanDecision::from_evidence(evidence);
        let tok =
            ade_policy::arbiter::mint_token(dec, ade_proto::TokenId(eid), &m, 9999).unwrap();
        let ef = EffectRecord {
            effect_id: EffectId(eid),
            attempt_id: AttemptId(1),
            action_class: ActionClass::TicketWriteback,
            target_resource: format!("ticket:local/{eid}"),
            operation_id: format!("op-{eid}"),
            phase: EffectPhase::Intent,
            detail: "intent".into(),
            authorization: Some(ade_proto::AuthorizationSource::Token(ade_proto::TokenId(eid))),
            policy_deps: Some(m.policy_deps),
            exe_digest: Some(m.exe_digest),
        };
        wal.tx1_consume_token_and_record_intent(
            tok,
            &m,
            &ef,
            &[mk_ev(eid * 10, Some(AttemptId(1)), KernelDomainEvent::HeartbeatTick { workspace_id: None })],
            100,
        )
        .unwrap();
        wal.tx2_mark_dispatching(
            EffectId(eid),
            &mk_ev(eid * 10 + 1, Some(AttemptId(1)), KernelDomainEvent::HeartbeatTick { workspace_id: None }),
        )
        .unwrap();
    }

    let mut outcomes = BTreeMap::new();
    outcomes.insert(1, ProbeOutcome::ConfirmedCommitted { receipt_id: "r1".into() });
    outcomes.insert(2, ProbeOutcome::ConfirmedNotApplied);
    outcomes.insert(3, ProbeOutcome::Inconclusive { reason: "remote 503".into() });
    let rec = recover_from_wal(&mut wal, &MapReconciler { outcomes }, &BTreeSet::new()).unwrap();

    assert_eq!(rec.reconciled_effects.get(&EffectId(1)), Some(&EffectPhase::Committed));
    assert_eq!(rec.reconciled_effects.get(&EffectId(2)), Some(&EffectPhase::FailedProven));
    assert_eq!(rec.reconciled_effects.get(&EffectId(3)), Some(&EffectPhase::Unknown));
    assert!(rec.attention_required.iter().any(|a| a.dedupe_key == "effect-unknown:3"));

    // Blind retry on Unknown effect 3 MUST be refused!
    assert!(matches!(
        wal.tx2_mark_dispatching(
            EffectId(3),
            &mk_ev(999, Some(AttemptId(1)), KernelDomainEvent::HeartbeatTick { workspace_id: None })
        ),
        Err(KernelError::EffectNotDispatchable(3, EffectPhase::Unknown))
    ));
    // Neither can a late result overwrite one that is already settled (B42 Tx3).
    let late = mk_ev(1_000, None, KernelDomainEvent::HeartbeatTick { workspace_id: None });
    for (effect, from) in [(1, EffectPhase::Dispatching), (2, EffectPhase::Unknown)] {
        let to = EffectPhase::Committed;
        assert!(wal.tx3_finalize_effect(EffectId(effect), from, to, "late", &late).is_err());
    }
    assert_eq!(wal.get_effect_phase(EffectId(2)).unwrap(), EffectPhase::FailedProven);
    assert!(!wal.is_halted(), "a lost race is not a storage failure");
    assert!(wal.load_raw_events().unwrap().iter().all(|r| r.0 != 1_000));
}

#[test]
fn m2_parent_quarantine_cascades_queued_child_to_waiting_human() {
    let mut wal = WalStore::open_in_memory().unwrap();
    wal.append_event(&mk_ev(
        1,
        Some(AttemptId(10)),
        KernelDomainEvent::AttemptCreated {
            parent_attempt_id: None,
            spec_revision: 1,
            epoch: AttemptEpoch(1),
        },
    ))
    .unwrap();
    wal.append_event(&mk_ev(
        2,
        Some(AttemptId(10)),
        KernelDomainEvent::WorkspaceTransitioned {
            workspace_id: WorkspaceId(7),
            from: WorkspaceState::Idle,
            to: WorkspaceState::Leased,
            generation: 1,
            base_oid: Some("h0".into()),
        },
    ))
    .unwrap();
    wal.append_event(&mk_ev(
        3,
        Some(AttemptId(11)),
        KernelDomainEvent::AttemptCreated {
            parent_attempt_id: Some(AttemptId(10)),
            spec_revision: 1,
            epoch: AttemptEpoch(1),
        },
    ))
    .unwrap();

    let mut unconfirmed = BTreeSet::new();
    unconfirmed.insert(WorkspaceId(7));
    let rec = recover_from_wal(
        &mut wal,
        &MapReconciler { outcomes: BTreeMap::new() },
        &unconfirmed,
    )
    .unwrap();

    assert_eq!(rec.attempt_states.get(&AttemptId(10)), Some(&AttemptState::WaitingHuman));
    assert_eq!(rec.attempt_states.get(&AttemptId(11)), Some(&AttemptState::WaitingHuman));
    assert_eq!(rec.cascaded_children, vec![AttemptId(11)]);
    assert!(rec.attention_required.iter().any(|a| a.dedupe_key == "cascade-quarantine:child:11"));
}

#[test]
fn wal_halt_blocks_side_effects_and_unknown_schema_blocks_recovery() {
    let mut wal = WalStore::open_in_memory().unwrap();
    wal.trip_halt();
    assert!(matches!(
        wal.append_event(&mk_ev(1, None, KernelDomainEvent::HeartbeatTick { workspace_id: None })),
        Err(KernelError::WalHalted)
    ));

    let mut wal2 = WalStore::open_in_memory().unwrap();
    let mut bad = mk_ev(1, None, KernelDomainEvent::HeartbeatTick { workspace_id: None });
    bad.schema_version = 99;
    wal2.append_event(&bad).unwrap();
    let rec = recover_from_wal(
        &mut wal2,
        &MapReconciler { outcomes: BTreeMap::new() },
        &BTreeSet::new(),
    )
    .unwrap();
    assert!(rec.blocked_unknown_schema);
    assert!(rec.attention_required.iter().any(|a| a.reason == WaitReason::RecoveryUnknown));
}

use sha2::{Digest, Sha256};

fn sha256_bytes(s: &str) -> [u8; 32] {
    Sha256::digest(s.as_bytes()).into()
}

#[test]
fn artifact_immutability_trust_propagation_and_patch_quarantine_no_redact() {
    let mut wal = WalStore::open_in_memory().unwrap();
    let ext_ref = ArtifactRef {
        id: ArtifactId("ticket".into()),
        version: 1,
        content_hash: sha256_bytes("external body"),
    };
    let (t1, q1) = wal
        .publish_artifact(
            &ext_ref,
            "ticket",
            &Principal::Connector("local".into()),
            &[],
            "external body",
            TrustLevel::UntrustedExternal,
        )
        .unwrap();
    assert_eq!(t1, TrustLevel::UntrustedExternal);
    assert!(!q1);

    // #5: Forged content_hash mismatched with content MUST conflict
    let mut forged_ref = ext_ref.clone();
    forged_ref.id = ArtifactId("forged".into());
    forged_ref.content_hash = [0xDD; 32];
    assert!(matches!(
        wal.publish_artifact(&forged_ref, "ticket", &Principal::Kernel, &[], "real body", TrustLevel::TrustedKernel),
        Err(KernelError::ArtifactConflict(_))
    ));

    // Same ref, different content hash MUST conflict (T3)
    let mut bad_ref = ext_ref.clone();
    bad_ref.content_hash = sha256_bytes("tamper");
    assert!(matches!(
        wal.publish_artifact(&bad_ref, "ticket", &Principal::Kernel, &[], "tamper", TrustLevel::TrustedKernel),
        Err(KernelError::ArtifactConflict(_))
    ));

    // Derived patch inherits UntrustedExternal AND secret hit quarantines WITHOUT mutating patch text!
    let patch_text = "+const token = \"ghp_1234567890abcdef\";\n";
    let patch_ref = ArtifactRef {
        id: ArtifactId("patch-1".into()),
        version: 1,
        content_hash: sha256_bytes(patch_text),
    };
    let (t2, q2) = wal
        .publish_artifact(
            &patch_ref,
            "patch",
            &Principal::Attempt(AttemptId(1)),
            &[ext_ref],
            patch_text,
            TrustLevel::TrustedKernel,
        )
        .unwrap();
    assert_eq!(t2, TrustLevel::UntrustedExternal);
    assert!(q2);
    let (stored, quarantined, tombstoned) = wal.load_artifact_content(&patch_ref).unwrap().unwrap();
    assert_eq!(stored, patch_text, "patch artifact must NEVER be rewritten with [REDACTED]!");
    assert!(quarantined);
    assert!(!tombstoned);
}
