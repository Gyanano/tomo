//! v2.2 stage 1 regressions: B07/B09/B34/B35 principals, B40 attention keys, B43 history decoding.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ade_kernel::error::KernelError;
use ade_kernel::history::decode_history;
use ade_kernel::orchestrator::Kernel;
use ade_kernel::recovery::{recover_from_wal, EffectReconciler, ProbeOutcome};
use ade_kernel::wal::{EffectRecord, WalStore};
use ade_policy::arbiter::{
    AbortAttempt, DecisionAuthority, FollowUpAttempt, KernelCleanupReason,
    TakeOverWorkspace,
};
use ade_policy::CapSet;
use ade_projector::{ArbiterInboxProjector, ViewProjector};
use ade_proto::{
    ActionClass, ActionManifest, AttemptEpoch, AttemptId, AttemptState, AttentionKey,
    AttentionKind, AttentionScope, AuthMethod, EffectPhase, EventEnvelope, KernelCommand,
    KernelDomainEvent, PolicyDecisionKind, Principal, RepoId, TargetRef, TrustLevel,
    WaitReason,
};
use ade_workspace::CloneStrategy;
use rusqlite::{params, Connection};
use serde_json::Value;

mod common;
use common::{grant, decide, decide_as, human_abort, human_followup};

struct Fixture {
    _dir: tempfile::TempDir,
    repo: PathBuf,
    state: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("app.txt"), "v0\n").unwrap();
        for args in [
            &["init", "-b", "main"][..],
            &["config", "user.name", "t"],
            &["config", "user.email", "t@local"],
            &["add", "."],
            &["commit", "-m", "init"],
        ] {
            let out = std::process::Command::new("git")
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        }
        Self {
            state: dir.path().join("state"),
            repo,
            _dir: dir,
        }
    }

    fn try_open(&self) -> Result<Kernel, KernelError> {
        Kernel::new(
            RepoId(1),
            self.repo.clone(),
            &self.state,
            CloneStrategy::CowLocalNoHardlinks,
            2,
        )
    }

    fn open(&self) -> Kernel {
        self.try_open().unwrap()
    }

    fn db(&self) -> Connection {
        Connection::open(self.state.join("ade-kernel.db")).unwrap()
    }

    fn rows(&self) -> Vec<(i64, i64, String)> {
        let db = self.db();
        let mut stmt = db
            .prepare("SELECT seq_id, schema_version, envelope_json FROM wal_events ORDER BY seq_id")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        rows.map(Result::unwrap).collect()
    }

    /// Rewrites every stored row to the exact shape a v3 kernel wrote.
    fn downgrade_to_v3(&self) {
        let db = self.db();
        for column in [
            "scoped_grants DROP COLUMN work_item_id",
            "scoped_grants DROP COLUMN root_attempt_id",
            "scoped_grants DROP COLUMN mount_generation",
            "scoped_grants DROP COLUMN taint_ack",
            "scoped_grants DROP COLUMN policy_deps_json",
            "scoped_grants DROP COLUMN revoked_at_ms",
            "effect_ledger DROP COLUMN authorization_json",
            "effect_ledger DROP COLUMN policy_deps_json",
            "effect_ledger DROP COLUMN exe_digest",
        ] {
            db.execute(&format!("ALTER TABLE {column}"), []).unwrap();
        }
        for (seq, _, json) in self.rows() {
            let mut v: Value = serde_json::from_str(&json).unwrap();
            v["schema_version"] = 3.into();
            v["command_id"] = Value::Null;
            let obj = v.as_object_mut().unwrap();
            obj.remove("auth_method");
            obj.remove("origin_mount_generation");
            let payload = obj.get_mut("payload").unwrap();
            if payload.get("BudgetReserved").is_some() || payload.get("BudgetSettled").is_some() {
                db.execute("DELETE FROM wal_events WHERE seq_id = ?1", params![seq]).unwrap();
                continue;
            }
            if let Some(w) = payload.get_mut("WorkItemCreated") {
                let w = w.as_object_mut().unwrap();
                w.remove("root_budget");
                w.remove("plan_id");
            }
            if let Some(g) = payload.get_mut("ScopedGrantIssued") {
                let g = g.as_object_mut().unwrap();
                for field in ["scope", "taint_ack", "policy_deps"] {
                    g.remove(field);
                }
            }
            if let Some(a) = payload.pointer_mut("/AttentionRaised/attention") {
                a.as_object_mut().unwrap().remove("key");
            }
            if let Some(r) = payload.get_mut("AttentionResolved") {
                let key: AttentionKey = serde_json::from_value(r["key"].clone()).unwrap();
                let r = r.as_object_mut().unwrap();
                r.remove("key");
                r.insert("dedupe_key".into(), v3_label(&key).into());
            }
            db.execute(
                "UPDATE wal_events SET schema_version = 3, envelope_json = ?1 WHERE seq_id = ?2",
                params![v.to_string(), seq],
            )
            .unwrap();
        }
        let open: Vec<(i64, String)> = {
            let mut stmt = db
                .prepare("SELECT attempt_id, dedupe_key FROM open_attentions")
                .unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            rows.map(Result::unwrap).collect()
        };
        for (aid, text) in open {
            let key: AttentionKey = serde_json::from_str(&text).unwrap();
            db.execute(
                "UPDATE open_attentions SET dedupe_key = ?1 WHERE attempt_id = ?2 AND dedupe_key = ?3",
                params![v3_label(&key), aid, text],
            )
            .unwrap();
        }
    }
}

fn v3_label(key: &AttentionKey) -> String {
    let aid = key.attempt_id().unwrap().0;
    match key.kind {
        AttentionKind::ReviewReady => format!("review-ready:{aid}"),
        AttentionKind::Approval => format!("approval:{aid}:{}", key.local_id),
        other => panic!("fixture does not cover {other:?}"),
    }
}

/// One attempt that finished its turn and waits for review.
fn review_ready_attempt(k: &mut Kernel) -> AttemptId {
    let target = TargetRef("refs/heads/main".into());
    let wid = k
        .create_work_item("task", target, TrustLevel::HumanAuthored, vec![], 3, 10)
        .unwrap();
    let aid = k
        .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11)
        .unwrap();
    k.start_attempt(aid, 12).unwrap();
    k.record_candidate_diff_and_attention(aid, "done", 13)
        .unwrap();
    aid
}

fn issue_grant(k: &mut Kernel, pattern: &str) -> AttemptId {
    let target = TargetRef("refs/heads/main".into());
    let wid = k
        .create_work_item("granted", target, TrustLevel::HumanAuthored, vec![], 3, 10)
        .unwrap();
    let aid = k.spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11).unwrap();
    grant(k, aid, ActionClass::TicketWriteback, pattern, 20).unwrap();
    aid
}

fn is_human(ev: &EventEnvelope) -> bool {
    matches!(ev.principal, Principal::Human(_))
}

/// T9.5: the kernel index, the SQLite side table and the projector agree on open attempt keys.
fn assert_attention_views_agree(k: &Kernel, aid: AttemptId) -> BTreeSet<AttentionKey> {
    let mut projector = ArbiterInboxProjector::new();
    for ev in k.event_log() {
        projector.apply(ev);
    }
    let scoped = |key: &&AttentionKey| key.scope == AttentionScope::Attempt(aid);
    let projected: BTreeSet<AttentionKey> = projector
        .pending_items()
        .iter()
        .map(|i| &i.attention.key)
        .filter(scoped)
        .cloned()
        .collect();
    let indexed: BTreeSet<AttentionKey> = k.open_attention_keys().filter(scoped).cloned().collect();
    let stored: BTreeSet<AttentionKey> =
        k.wal.peek_open_attentions(aid).unwrap().into_iter().collect();
    assert_eq!(indexed, projected);
    assert_eq!(indexed, stored);
    indexed
}

struct NoProbe;
impl EffectReconciler for NoProbe {
    fn probe_effect(&self, _: &EffectRecord) -> ProbeOutcome {
        ProbeOutcome::Inconclusive { reason: "offline".into() }
    }
}

#[test]
fn mixed_v3_and_v4_wal_replays_and_v3_grants_stay_dead() {
    let fx = Fixture::new();
    let aid = {
        let mut k = fx.open();
        issue_grant(&mut k, "ticket:v3/*");
        review_ready_attempt(&mut k)
    };
    fx.downgrade_to_v3();
    let v3_rows = fx.rows();
    assert!(v3_rows.iter().any(|(_, _, j)| j.contains("\"Human\"")));

    // First v4 mount over pure v3 history.
    let (human_command, v4_grants) = {
        let mut k = fx.open();
        assert!(k.grants.is_empty(), "a v3 ScopedGrant must not come back to life");
        assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
        let open = assert_attention_views_agree(&k, aid);
        let legacy = AttentionKey::from_legacy(Some(aid), &format!("review-ready:{}", aid.0));
        assert_eq!(open, BTreeSet::from([legacy.clone()]));
        for ev in k.event_log().iter().filter(|e| is_human(e)) {
            assert_eq!((ev.schema_version, ev.command_id, ev.auth_method), (3, None, None));
        }

        // v4 activity on top closes the v3 notice and issues a v4 grant.
        issue_grant(&mut k, "ticket:v4/*");
        let abort = human_abort(&mut k, aid);
        k.abort_attempt(abort, aid, 30).unwrap();
        assert!(assert_attention_views_agree(&k, aid).is_empty());
        let last_human = k.event_log().iter().rev().find(|e| is_human(e)).unwrap();
        assert_eq!(last_human.schema_version, 4);
        assert_eq!(last_human.auth_method, Some(AuthMethod::ChannelSession));
        assert_eq!(last_human.origin_mount_generation, Some(k.mount_generation));
        (last_human.command_id.unwrap(), k.grants.clone())
    };

    // Second mount: a genuinely mixed log.
    let mut k = fx.open();
    let versions: BTreeSet<u16> = k.event_log().iter().map(|e| e.schema_version).collect();
    assert_eq!(versions, BTreeSet::from([3, 4]));
    assert_eq!(k.grants, v4_grants);
    assert_eq!(k.grants.len(), 1);
    assert_eq!(k.grants[0].target_pattern, "ticket:v4/*");
    assert_eq!(k.attempts[&aid].state, AttemptState::Cancelled);
    assert!(assert_attention_views_agree(&k, aid).is_empty());
    assert!(k.allocate_command_id() > human_command, "command IDs survive a restart");

    // The recovery pipeline reads the same history through the same decoder.
    let rec = recover_from_wal(&mut k.wal, &NoProbe, &BTreeSet::new()).unwrap();
    assert!(!rec.blocked_unknown_schema);
    assert_eq!(rec.attempt_states[&aid], AttemptState::Cancelled);
    assert_eq!(rec.invalidated_legacy_grants.len(), 1);
    drop(k);

    // Migration is read-time only.
    assert_eq!(fx.rows()[..v3_rows.len()], v3_rows[..]);
}

#[test]
fn unreadable_history_blocks_both_readers() {
    type Corrupt = fn(&mut Value, &mut i64);
    let cases: BTreeMap<&str, Corrupt> = BTreeMap::from([
        ("future version", (|v, col| {
            v["schema_version"] = 5.into();
            *col = 5;
        }) as Corrupt),
        ("version that wraps to 4 in u16", |_, col| *col = 65_536 + 4),
        ("version below v2", |v, col| {
            v["schema_version"] = 1.into();
            *col = 1;
        }),
        ("unknown security event", |v, _| {
            v["payload"] = serde_json::json!({ "AuthorityGrantedByFutureKernel": {} });
        }),
        ("unknown principal", |v, _| v["principal"] = serde_json::json!({ "Robot": 1 })),
        ("column and envelope disagree", |_, col| *col = 3),
        ("seq mismatch", |v, _| v["seq_id"] = 9_999.into()),
        ("effect before cause", |v, _| v["causation_id"] = 9_999.into()),
        ("transaction from the future", |v, _| v["transaction_id"] = 9_999.into()),
        ("v4 Human without command", |v, _| v["principal"] = serde_json::json!({ "Human": "eve" })),
        ("v4 without mount generation", |v, _| v["origin_mount_generation"] = Value::Null),
    ]);
    for (name, corrupt) in cases {
        let fx = Fixture::new();
        let aid = review_ready_attempt(&mut fx.open());
        let (seq, mut col, json) = fx.rows().pop().unwrap();
        let mut v: Value = serde_json::from_str(&json).unwrap();
        corrupt(&mut v, &mut col);
        fx.db()
            .execute(
                "UPDATE wal_events SET schema_version = ?1, envelope_json = ?2 WHERE seq_id = ?3",
                params![col, v.to_string(), seq],
            )
            .unwrap();

        assert!(
            matches!(fx.try_open(), Err(KernelError::RecoveryBlocked(_))),
            "kernel must refuse: {name}"
        );
        let mut wal = WalStore::open(&fx.state.join("ade-kernel.db")).unwrap();
        let (_, block) = decode_history(&wal.load_raw_events().unwrap());
        assert_eq!(block.unwrap().attempt_id, Some(aid), "{name}");
        let rec = recover_from_wal(&mut wal, &NoProbe, &BTreeSet::new()).unwrap();
        assert!(rec.blocked_unknown_schema, "recovery must refuse: {name}");
        assert!(rec.attention_required.iter().any(|a| a.blocking
            && a.key.kind == AttentionKind::RecoveryBlocked
            && a.reason == WaitReason::RecoveryUnknown));
    }
}

#[test]
fn v3_rows_cannot_smuggle_v4_evidence() {
    let fx = Fixture::new();
    issue_grant(&mut fx.open(), "ticket:x/*");
    let (seq, _, json) = fx.rows().pop().unwrap();
    let mut v: Value = serde_json::from_str(&json).unwrap();
    v["schema_version"] = 3.into();
    let (events, block) = decode_history(&[(seq as u64, 3, v.to_string())]);
    assert_eq!(block, None);
    let ev = &events[0];
    assert!(is_human(ev), "the historical principal is preserved");
    assert_eq!((ev.command_id, ev.auth_method, ev.origin_mount_generation), (None, None, None));

    v["principal"] = serde_json::json!({ "Policy": "ContinueTurn" });
    assert!(decode_history(&[(seq as u64, 3, v.to_string())]).1.is_some());
}

#[test]
fn v3_effect_intent_is_not_dispatched_after_migration() {
    let fx = Fixture::new();
    let (aid, effect) = {
        let mut k = fx.open();
        let wid = k
            .create_work_item(
                "t",
                TargetRef("refs/heads/main".into()),
                TrustLevel::HumanAuthored,
                vec![],
                2,
                10,
            )
            .unwrap();
        let aid = k
            .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11)
            .unwrap();
        k.start_attempt(aid, 12).unwrap();
        let request_id = k.next_request_id();
        let manifest = ActionManifest {
            request_id,
            attempt_id: aid,
            attempt_epoch: AttemptEpoch(1),
            lease_generation: 1,
            action_class: ActionClass::TicketWriteback,
            exe_path: "true".into(),
            exe_digest: [0; 32],
            argv: vec![],
            cwd_rel: ".".into(),
            env_hash: [0; 32],
            tree_oid: "t0".into(),
            target_resource: "ticket:local/1".into(),
            expected_old: None,
            policy_deps: k.action_policy_deps(aid).unwrap(),
            affected_paths: vec![],
            identity: Default::default(),
        };
        grant(&mut k, aid, ActionClass::TicketWriteback, "ticket:local/*", 13).unwrap();
        let effect = k
            .request_action(aid, manifest, 13)
            .unwrap()
            .expect("covered by the grant");
        (aid, effect)
    };
    fx.downgrade_to_v3();
    let mut k = fx.open();
    assert!(matches!(
        k.mark_effect_dispatching(effect, aid, 20),
        Err(KernelError::RecoveryBlocked(_))
    ));
    assert_eq!(k.wal.get_effect_phase(effect).unwrap(), EffectPhase::Intent);
    let rec = recover_from_wal(&mut k.wal, &NoProbe, &BTreeSet::new()).unwrap();
    assert!(rec
        .attention_required
        .iter()
        .any(|a| a.dedupe_key == format!("legacy-intent:{}", effect.0)));
}

#[test]
fn a_human_command_authorizes_once_and_only_its_own_payload() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = review_ready_attempt(&mut k);
    let events_before = k.event_log().len();

    // Evidence for another attempt.
    let wrong = DecisionAuthority::Human(decide(&mut k, &AbortAttempt { attempt_id: AttemptId(99) }));
    assert!(matches!(k.abort_attempt(wrong, aid, 20), Err(KernelError::Policy(_))));
    // Evidence whose text was changed after acceptance.
    let followup = human_followup(&mut k, aid, "add tests");
    assert!(k
        .resume_attempt_for_followup(followup, aid, "delete tests", 21)
        .is_err());
    assert_eq!(k.event_log().len(), events_before);

    // One command ID authorizes at most one transaction.
    let abort = AbortAttempt { attempt_id: aid };
    let cid = k.allocate_command_id();
    let (first, second) = (decide_as(&k, &abort, cid), decide_as(&k, &abort, cid));
    k.abort_attempt(DecisionAuthority::Human(first), aid, 22).unwrap();
    assert!(matches!(
        k.abort_attempt(DecisionAuthority::Human(second), aid, 23),
        Err(KernelError::ReplayDetected(_))
    ));

    // Evidence from the previous mount is dead, and a used ID stays used.
    let stale = decide(&mut k, &abort);
    drop(k);
    let mut k = fx.open();
    assert!(k.abort_attempt(DecisionAuthority::Human(stale), aid, 24).is_err());
    let reused = decide_as(&k, &abort, cid);
    assert!(matches!(
        k.abort_attempt(DecisionAuthority::Human(reused), aid, 25),
        Err(KernelError::ReplayDetected(_))
    ));
}

#[test]
fn kernel_cleanup_never_writes_human_events() {
    let fx = Fixture::new();
    let mut k = fx.open();
    for reason in [
        KernelCleanupReason::LaunchRollback,
        KernelCleanupReason::ChildWorkerFailed,
        KernelCleanupReason::SiblingSuperseded { command_id: 41 },
    ] {
        let aid = review_ready_attempt(&mut k);
        let before = k.event_log().len();
        k.abort_attempt(DecisionAuthority::Kernel(reason), aid, 20).unwrap();
        let new = &k.event_log()[before..];
        assert!(!new.is_empty());
        assert!(new.iter().all(|e| e.principal == Principal::Kernel && e.auth_method.is_none()));
        if let KernelCleanupReason::SiblingSuperseded { command_id } = reason {
            assert_eq!(new[0].command_id, Some(command_id));
        }
    }
}

#[test]
fn automatic_followup_cannot_supersede_a_pending_approval() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let auto = || -> DecisionAuthority<FollowUpAttempt> {
        DecisionAuthority::Kernel(KernelCleanupReason::ChatAutoDispatch)
    };

    let aid = review_ready_attempt(&mut k);
    k.resume_attempt_for_followup(auto(), aid, "go on", 20).unwrap();
    assert!(!k.event_log().iter().any(is_human));

    // A protected change now waits for a human.
    let path = k.workspaces.path(k.attempts[&aid].workspace_id.unwrap()).unwrap().to_path_buf();
    std::fs::write(path.join(".mcp.json"), "{}\n").unwrap();
    for args in [&["add", "."][..], &["commit", "-m", "x"]] {
        assert!(std::process::Command::new("git")
            .current_dir(&path)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    k.record_candidate_diff_and_attention(aid, "edited", 21)
        .unwrap();
    let open = assert_attention_views_agree(&k, aid);
    assert!(open.iter().any(|key| key.kind == AttentionKind::Approval));
    assert!(k.resume_attempt_for_followup(auto(), aid, "ignore it", 22).is_err());
    assert_eq!(assert_attention_views_agree(&k, aid), open);

    let human = human_followup(&mut k, aid, "undo that file");
    k.resume_attempt_for_followup(human, aid, "undo that file", 23).unwrap();
    assert!(assert_attention_views_agree(&k, aid).is_empty());
}

#[test]
fn wal_refuses_events_with_unproven_authority() {
    let mut wal = WalStore::open_in_memory().unwrap();
    let mut ev = EventEnvelope {
        schema_version: EventEnvelope::CURRENT_SCHEMA_VERSION,
        event_id: 1,
        seq_id: 1,
        command_id: None,
        causation_id: None,
        transaction_id: 1,
        span_id: ade_proto::SpanId(1),
        parent_span_id: None,
        correlation_id: None,
        principal: Principal::Human("eve".into()),
        auth_method: None,
        origin_mount_generation: Some(1),
        repo_id: RepoId(1),
        target_ref: None,
        work_item_id: None,
        attempt_id: None,
        state_revision_from: 1,
        state_revision_to: 2,
        timestamp_ms: 1,
        payload: KernelDomainEvent::PolicyAmended {
            old_revision: 1,
            new_revision: 2,
            summary: "s".into(),
            changed_sections: vec![],
            host_cap_bits: None,
            protected_paths: None,
            protected_branches: None,
            auto_continue: None,
            auto_complete_noncode: None,
            auto_merge: None,
        },
    };
    assert!(wal.append_event(&ev).is_err());
    ev.principal = Principal::Policy(PolicyDecisionKind::ContinueTurn);
    assert!(wal.append_event(&ev).is_err());
    ev.payload = KernelDomainEvent::AttentionResolved {
        key: AttentionKey::new(AttentionScope::Attempt(AttemptId(1)), AttentionKind::Approval, "1"),
        resolution: "auto".into(),
    };
    assert!(wal.append_event(&ev).is_err());
    assert!(wal.load_raw_events().unwrap().is_empty());
    assert!(!wal.is_halted(), "a refused event is not a storage failure");
}

#[test]
fn recurring_notice_gets_a_new_key_and_the_first_resolution_is_frozen() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = review_ready_attempt(&mut k);
    let first = assert_attention_views_agree(&k, aid);
    let human = human_followup(&mut k, aid, "again");
    k.resume_attempt_for_followup(human, aid, "again", 20).unwrap();
    k.record_candidate_diff_and_attention(aid, "done again", 21)
        .unwrap();
    let second = assert_attention_views_agree(&k, aid);
    assert_eq!((first.len(), second.len()), (1, 1));
    assert!(first.is_disjoint(&second));

    let mut projector = ArbiterInboxProjector::new();
    k.event_log().iter().for_each(|ev| {
        projector.apply(ev);
    });
    let old = first.first().unwrap();
    let mut late = k.event_log().last().unwrap().clone();
    late.seq_id += 1;
    late.payload = KernelDomainEvent::AttentionResolved {
        key: old.clone(),
        resolution: "rewritten".into(),
    };
    assert_eq!(projector.apply(&late).delta, None);
    let (_, snap) = projector.snapshot();
    assert_eq!(snap.items[old].resolution.as_deref(), Some("resumed-for-followup"));

    // Clients still find the live occurrence under its stable label.
    let wire = serde_json::to_value(&snap).unwrap();
    let live = &wire["items"][format!("review-ready:{}", aid.0)];
    assert_eq!(live["resolved"], false);
    assert_eq!(wire["items"].as_object().unwrap().len(), 2);
    assert_eq!(serde_json::from_value::<ade_projector::ArbiterInboxSnapshot>(wire).unwrap(), snap);
}

#[test]
fn takeover_holder_comes_from_the_channel_and_not_from_the_body() {
    let body = |extra: &str| format!(r#"{{"kind":"TakeOverWorkspace","workspace_id":1{extra}}}"#);
    assert!(serde_json::from_str::<KernelCommand>(&body("")).is_ok());
    assert!(serde_json::from_str::<KernelCommand>(&body(r#","human_id":"eve""#)).is_err());

    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = review_ready_attempt(&mut k);
    let ws = k.attempts[&aid].workspace_id.unwrap();
    let abort = human_abort(&mut k, aid);
    k.abort_attempt(abort, aid, 20).unwrap();
    let other = decide(&mut k, &TakeOverWorkspace { workspace_id: ade_proto::WorkspaceId(77) });
    assert!(k.take_over_workspace(other, ws).is_err());
    let own = decide(&mut k, &TakeOverWorkspace { workspace_id: ws });
    k.take_over_workspace(own, ws).unwrap();
}

/// `HumanLeaseHolder` needs a public constructor because Rust has no friend crates. This keeps it
/// reachable from `ade-policy` only.
#[test]
fn human_authority_constructors_stay_inside_their_crates() {
    fn visit(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                visit(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for name in ["ade-proto", "ade-policy", "ade-workspace", "ade-harness", "ade-kernel", "ade-projector"] {
        visit(&crates.join(name).join("src"), &mut files);
    }
    visit(&crates.join("../desktop/src-tauri/src"), &mut files);
    let users = |needle: &str| -> Vec<String> {
        files
            .iter()
            .filter(|p| std::fs::read_to_string(p).unwrap().contains(needle))
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    };
    let mut holder = users("from_consumed_arbiter_decision");
    holder.sort();
    assert_eq!(holder, ["evidence.rs", "ids.rs"]);
    assert!(users("from_verified_channel").is_empty());
}

/// Cards from before dependencies were tracked still decode, but match no policy.
#[test]
fn manifests_without_policy_deps_decode_and_are_never_valid() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = issue_grant(&mut k, "ticket:x/*");
    let deps = k.action_policy_deps(aid).unwrap();
    let zeros = [0u8; 32];
    let mut old = serde_json::json!({
        "request_id": 1, "attempt_id": aid.0, "attempt_epoch": 1, "lease_generation": 1,
        "action_class": "TicketWriteback", "exe_path": "t", "exe_digest": zeros,
        "argv": [], "cwd_rel": ".", "env_hash": zeros, "tree_oid": "t",
        "target_resource": "ticket:x/1", "expected_old": null, "policy_revision": 1,
        "affected_paths": []
    });
    let manifest: ActionManifest = serde_json::from_value(old.clone()).unwrap();
    k.start_attempt(aid, 21).unwrap();
    assert!(matches!(
        k.request_action(aid, manifest, 22),
        Err(KernelError::AuthorizationDenied(ade_proto::DenyReason::StalePolicyDeps))
    ));
    old["policy_deps"] = serde_json::to_value(deps).unwrap();
    let manifest: ActionManifest = serde_json::from_value(old).unwrap();
    assert!(k.request_action(aid, manifest, 23).unwrap().is_some());
}
