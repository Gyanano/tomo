//! v2.2 stage 2 regressions: root budget (B11), top-up (B12), plan total (B13), no-progress
//! breaker (B14), plus the stage 1 leftovers R20 and R23.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use ade_harness::auto_select_sandbox;
use ade_kernel::error::KernelError;
use ade_kernel::history::decode_history;
use ade_kernel::orchestrator::{Kernel, NewWorkItem};
use ade_kernel::recovery::{recover_from_wal, EffectReconciler, ProbeOutcome};
use ade_kernel::verify::VerificationRecipe;
use ade_kernel::wal::{EffectRecord, WalStore};
use ade_kernel::{FinalizeVerifyStep, PrepareVerifyResult, TurnCaps, TurnUsage};
use ade_policy::arbiter::{
    AcceptDispatchPlan, DecisionAuthority, KernelCleanupReason, TopUpRootBudget,
};
use ade_policy::CapSet;
use ade_proto::{
    ArtifactId, ArtifactRef, AttemptId, AttemptState, AttentionKind, EventEnvelope,
    KernelDomainEvent, Principal, RepoId, RootBudget, SandboxTier, TargetRef, TrustLevel,
    VerifyOutcome, WorkItemId, WorkState,
};
use ade_workspace::CloneStrategy;
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};

mod common;
use common::{decide, decide_as, human_abort, human_followup};

const CAPS: TurnCaps = TurnCaps {
    tokens: 100,
    coding_wall_ms: 1_000,
    assist_wall_ms: 400,
};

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
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.name", "t"]);
        git(&repo, &["config", "user.email", "t@local"]);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "init"]);
        Self {
            state: dir.path().join("state"),
            repo,
            _dir: dir,
        }
    }

    fn open(&self) -> Kernel {
        let mut k = Kernel::new(
            RepoId(1),
            self.repo.clone(),
            &self.state,
            CloneStrategy::CowLocalNoHardlinks,
            4,
        )
        .unwrap();
        k.turn_caps = CAPS;
        k
    }

    fn db(&self) -> PathBuf {
        self.state.join("ade-kernel.db")
    }
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}");
}

fn target() -> TargetRef {
    TargetRef("refs/heads/main".into())
}

fn budget(turns: u64, tokens: u64, wall: u64, spawns: u64) -> RootBudget {
    RootBudget {
        turns,
        tokens,
        active_wall_ms: wall,
        spawns,
        teammate_calls: 0,
    }
}

fn root(k: &mut Kernel, budget: RootBudget) -> WorkItemId {
    let item = NewWorkItem {
        title: "task".into(),
        target_ref: target(),
        declared_trust: TrustLevel::HumanAuthored,
        dependencies: vec![],
        budget,
        plan_id: None,
        dispatch_origin: None,
        deferred_launch: None,
    };
    k.create_root_work_item(item, 10).unwrap()
}

fn spawn(k: &mut Kernel, wid: WorkItemId) -> AttemptId {
    k.spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11).unwrap()
}

fn used(tokens: Option<u64>, wall: u64) -> TurnUsage {
    TurnUsage {
        tokens,
        active_wall_ms: wall,
        tree_oid: None,
    }
}

fn auto<C: ade_policy::arbiter::ArbiterCommand>() -> DecisionAuthority<C> {
    DecisionAuthority::Kernel(KernelCleanupReason::ChatAutoDispatch)
}

fn is_exhausted<T: std::fmt::Debug>(r: Result<T, KernelError>, part: &str) {
    match r {
        Err(KernelError::BudgetExhausted { detail, .. }) => assert_eq!(detail, part),
        other => panic!("expected BudgetExhausted({part}), got {other:?}"),
    }
}

fn budget_notices(k: &Kernel) -> usize {
    k.open_attention_keys()
        .filter(|key| key.kind == AttentionKind::BudgetExhausted)
        .count()
}

/// Ends the current turn the way the server does and leaves the attempt waiting for review.
fn end_turn(k: &mut Kernel, aid: AttemptId, tree: &str) {
    let turn = k.take_admitted_turn(aid).unwrap();
    k.record_candidate_diff_and_attention(aid, "done", 20)
        .unwrap();
    let usage = TurnUsage {
        tokens: Some(1),
        active_wall_ms: 1,
        tree_oid: Some(tree.into()),
    };
    k.settle_turn(aid, turn.reservation_id, usage, 21).unwrap();
}

struct NoProbe;
impl EffectReconciler for NoProbe {
    fn probe_effect(&self, _: &EffectRecord) -> ProbeOutcome {
        ProbeOutcome::ConfirmedNotApplied
    }
}

#[test]
fn admission_reserves_the_whole_turn_and_settlement_refunds_the_rest() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let wid = root(&mut k, budget(5, 1_000, 10_000, 3));
    let aid = spawn(&mut k, wid);
    let before = k.event_log().len();
    k.start_attempt(aid, 12).unwrap();
    assert_eq!(k.root_budget(wid), budget(4, 900, 9_000, 2));
    // The reservation shares one transaction with the admission.
    let new = &k.event_log()[before..];
    assert!(matches!(new[0].payload, KernelDomainEvent::BudgetReserved { .. }));
    assert!(new.iter().any(|e| matches!(
        e.payload,
        KernelDomainEvent::AttemptStateChanged { to: AttemptState::Executing, .. }
    )));
    assert!(new.iter().all(|e| e.transaction_id == new[0].transaction_id));

    let turn = k.take_admitted_turn(aid).unwrap();
    assert_eq!(turn.wall_ms, 1_000);
    assert!(k.take_admitted_turn(aid).is_err(), "one turn runs one driver");
    k.settle_turn(aid, turn.reservation_id, used(Some(30), 250), 13).unwrap();
    assert_eq!(k.root_budget(wid), budget(4, 970, 9_750, 2));
    // A closed reservation cannot refund twice.
    k.settle_turn(aid, turn.reservation_id, used(Some(0), 0), 14).unwrap();
    assert_eq!(k.root_budget(wid), budget(4, 970, 9_750, 2));

    // Reviews pay from the same budget. Unreported tokens cost the full reservation.
    let review = k.admit_review_turn(aid, 15).unwrap();
    assert_eq!(review.wall_ms, 400);
    k.settle_turn(aid, review.reservation_id, used(None, 100), 16).unwrap();
    assert_eq!(k.root_budget(wid), budget(3, 870, 9_650, 2));
    let a = &k.attempts[&aid];
    assert_eq!((a.turns_used, a.active_wall_ms), (1, 250));
}

#[test]
fn a_turn_without_full_budget_never_starts_in_any_component() {
    for (b, part) in [
        (budget(0, 1_000, 10_000, 3), "turns"),
        (budget(5, 99, 10_000, 3), "tokens"),
        (budget(5, 1_000, 999, 3), "active_wall_ms"),
    ] {
        let fx = Fixture::new();
        let mut k = fx.open();
        let wid = root(&mut k, b);
        let aid = spawn(&mut k, wid);
        is_exhausted(k.start_attempt(aid, 12), part);
        assert_eq!(k.attempts[&aid].state, AttemptState::Queued);
        assert!(k.attempts[&aid].workspace_id.is_none());
        assert!(k.take_admitted_turn(aid).is_err(), "no driver may run");
        assert_eq!(k.root_budget(wid), RootBudget { spawns: 2, ..b });
        assert_eq!(budget_notices(&k), 1, "the refusal must be visible");
    }
}

#[test]
fn concurrent_attempts_never_overdraw_the_root() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let wid = root(&mut k, budget(10, 350, 100_000, 5));
    let ids: Vec<_> = (0..5).map(|_| spawn(&mut k, wid)).collect();
    assert!(matches!(
        k.spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11),
        Err(KernelError::SpawnBudgetExhausted(_))
    ));
    let mut turns = Vec::new();
    for aid in &ids[..3] {
        k.start_attempt(*aid, 12).unwrap();
        turns.push((*aid, k.take_admitted_turn(*aid).unwrap()));
    }
    is_exhausted(k.start_attempt(ids[3], 12), "tokens");
    assert_eq!(k.root_budget(wid).tokens, 50);
    // Reported overuse takes only free budget, so the other running turns stay covered.
    for (i, (aid, turn)) in turns.into_iter().enumerate() {
        k.settle_turn(aid, turn.reservation_id, used(Some(u64::MAX), u64::MAX), 13).unwrap();
        let charged: u64 = k
            .event_log()
            .iter()
            .filter_map(|e| match &e.payload {
                KernelDomainEvent::BudgetSettled { charged, .. } => Some(charged.tokens),
                _ => None,
            })
            .sum();
        assert_eq!(charged, [150, 250, 350][i]);
        assert_eq!(k.root_budget(wid).tokens, 0);
    }
    is_exhausted(k.start_attempt(ids[4], 14), "tokens");
}

#[test]
fn restart_never_restores_spent_or_reserved_budget() {
    let fx = Fixture::new();
    let (wid, aid, settled, reserved) = {
        let mut k = fx.open();
        let wid = root(&mut k, budget(5, 1_000, 10_000, 3));
        let (a, b) = (spawn(&mut k, wid), spawn(&mut k, wid));
        k.start_attempt(a, 12).unwrap();
        let turn = k.take_admitted_turn(a).unwrap();
        k.settle_turn(a, turn.reservation_id, used(Some(40), 100), 13).unwrap();
        let settled = k.root_budget(wid);
        k.start_attempt(b, 14).unwrap();
        (wid, a, settled, k.root_budget(wid))
    };
    assert!(reserved.fits_within(settled) && reserved != settled);
    for _ in 0..3 {
        let k = fx.open();
        // The turn that was running when the process died is charged in full.
        assert_eq!(k.root_budget(wid), reserved);
        assert_eq!(k.issued_root_budget(wid), budget(5, 1_000, 10_000, 3));
        let a = &k.attempts[&aid];
        assert_eq!((a.turns_used, a.active_wall_ms), (1, 100));
        assert_eq!(k.attempts[&AttemptId(aid.0 + 1)].active_wall_ms, 1_000);
    }
    let mut wal = WalStore::open(&fx.db()).unwrap();
    let state = recover_from_wal(&mut wal, &NoProbe, &BTreeSet::new()).unwrap();
    assert_eq!(state.available_budgets[&wid], reserved);
}

#[test]
fn abort_refunds_a_turn_no_driver_took_and_charges_one_that_ran() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let wid = root(&mut k, budget(5, 1_000, 10_000, 3));
    let (idle, ran) = (spawn(&mut k, wid), spawn(&mut k, wid));
    k.start_attempt(idle, 12).unwrap();
    k.start_attempt(ran, 12).unwrap();
    k.take_admitted_turn(ran).unwrap();
    let auth = human_abort(&mut k, idle);
    k.abort_attempt(auth, idle, 13).unwrap();
    assert_eq!(k.root_budget(wid), budget(3, 900, 9_000, 1));
    let auth = human_abort(&mut k, ran);
    k.abort_attempt(auth, ran, 14).unwrap();
    assert_eq!(k.root_budget(wid), budget(3, 900, 9_000, 1));
}

#[test]
fn only_a_fresh_human_command_tops_up_and_it_does_so_once() {
    let fx = Fixture::new();
    let add = budget(2, 200, 2_000, 1);
    let (wid, command_id, after) = {
        let mut k = fx.open();
        let wid = root(&mut k, budget(1, 100, 1_000, 1));
        let aid = spawn(&mut k, wid);
        k.start_attempt(aid, 12).unwrap();
        end_turn(&mut k, aid, "t0");
        let follow = human_followup(&mut k, aid, "more");
        is_exhausted(k.resume_attempt_for_followup(follow, aid, "more", 22), "turns");
        assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
        assert_eq!(budget_notices(&k), 1);

        let payload = TopUpRootBudget { work_item_id: wid, amounts: add };
        let command_id = k.allocate_command_id();
        // Evidence for other amounts does not authorize these.
        let other = TopUpRootBudget { work_item_id: wid, amounts: budget(9, 9, 9, 9) };
        let forged = decide(&mut k, &other);
        assert!(k.top_up_budget(forged, wid, add, 23).is_err());
        let d = decide_as(&k, &payload, command_id);
        let after = k.top_up_budget(d, wid, add, 23).unwrap();
        assert_eq!(after, budget(2, 299, 2_999, 1));
        assert_eq!(k.issued_root_budget(wid).spawns, 2, "IssuedSpawnBudget grows with the top-up");
        assert_eq!(budget_notices(&k), 0);
        let d = decide_as(&k, &payload, command_id);
        assert!(matches!(
            k.top_up_budget(d, wid, add, 24),
            Err(KernelError::ReplayDetected(_))
        ));
        // Zero, overflowing and unknown-target top-ups change nothing.
        for (w, amounts) in [
            (wid, RootBudget::ZERO),
            (wid, budget(u64::MAX, 0, 0, 0)),
            (WorkItemId(99), add),
        ] {
            let d = decide(&mut k, &TopUpRootBudget { work_item_id: w, amounts });
            assert!(k.top_up_budget(d, w, amounts, 25).is_err());
        }
        assert_eq!(k.root_budget(wid), after);
        let follow = human_followup(&mut k, aid, "more");
        k.resume_attempt_for_followup(follow, aid, "more", 26).unwrap();
        (wid, command_id, k.root_budget(wid))
    };
    let mut k = fx.open();
    assert_eq!(k.root_budget(wid), after);
    let d = decide_as(&k, &TopUpRootBudget { work_item_id: wid, amounts: add }, command_id);
    assert!(matches!(
        k.top_up_budget(d, wid, add, 30),
        Err(KernelError::ReplayDetected(_))
    ));
    assert_eq!(k.root_budget(wid), after);
}

#[test]
fn wal_refuses_budget_events_from_the_wrong_principal() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let wid = root(&mut k, budget(1, 100, 1_000, 1));
    let template = k.event_log().last().unwrap().clone();
    let refused = |k: &mut Kernel, principal: Principal, command: Option<u64>, payload| {
        let mut env: EventEnvelope = template.clone();
        env.seq_id = 900;
        env.event_id = 900;
        env.transaction_id = 900;
        env.work_item_id = Some(wid);
        env.attempt_id = Some(AttemptId(1));
        env.auth_method = matches!(principal, Principal::Human(_))
            .then_some(ade_proto::AuthMethod::ChannelSession);
        env.principal = principal;
        env.command_id = command;
        env.payload = payload;
        assert!(k.wal.append_event(&env).is_err());
    };
    let top_up = || KernelDomainEvent::BudgetToppedUp {
        command_id: 7,
        amounts: budget(1, 1, 1, 1),
    };
    refused(&mut k, Principal::Kernel, Some(7), top_up());
    refused(&mut k, Principal::Attempt(AttemptId(1)), None, top_up());
    refused(&mut k, Principal::Human("alice".into()), Some(8), top_up());
    refused(
        &mut k,
        Principal::Attempt(AttemptId(1)),
        None,
        KernelDomainEvent::BudgetSettled {
            reservation_id: 1,
            reported_tokens: Some(0),
            charged: RootBudget::ZERO,
            active_wall_ms: 0,
            tree_oid: None,
            new_deliverable: false,
        },
    );
    refused(
        &mut k,
        Principal::Human("alice".into()),
        Some(8),
        KernelDomainEvent::DispatchPlanAccepted {
            plan_id: 1,
            plan_digest: [0; 32],
            origin_command_id: Some(7),
            plan_budget: budget(1, 1, 1, 1),
        },
    );
    assert_eq!(k.root_budget(wid), budget(1, 100, 1_000, 1));
}

#[test]
fn budget_in_pre_v4_rows_is_never_honoured() {
    let fx = Fixture::new();
    let wid = {
        let mut k = fx.open();
        let wid = root(&mut k, budget(5, 1_000, 10_000, 3));
        let aid = spawn(&mut k, wid);
        k.start_attempt(aid, 12).unwrap();
        wid
    };
    let db = Connection::open(fx.db()).unwrap();
    let rows: Vec<(i64, String)> = {
        let mut stmt = db
            .prepare("SELECT seq_id, envelope_json FROM wal_events ORDER BY seq_id")
            .unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let as_v3 = |json: &str| json.replacen("\"schema_version\":4", "\"schema_version\":3", 1);
    let created = decode_history(&[(rows[0].0 as u64, 3, as_v3(&rows[0].1))]).0;
    assert!(matches!(
        &created[0].payload,
        KernelDomainEvent::WorkItemCreated { root_budget: None, plan_id: None, .. }
    ));
    let (seq, json) = rows.iter().find(|(_, j)| j.contains("BudgetReserved")).unwrap();
    assert!(decode_history(&[(*seq as u64, 3, as_v3(json))]).1.is_some());

    // A work item from before budgets existed reopens with an empty budget.
    for (seq, json) in &rows {
        if json.contains("BudgetReserved") {
            db.execute("DELETE FROM wal_events WHERE seq_id = ?1", params![seq]).unwrap();
        } else {
            db.execute(
                "UPDATE wal_events SET schema_version = 3, envelope_json = ?1 WHERE seq_id = ?2",
                params![as_v3(json), seq],
            )
            .unwrap();
        }
    }
    assert_eq!(fx.open().root_budget(wid), RootBudget::ZERO);
}

#[test]
fn work_items_of_one_plan_share_one_total() {
    let fx = Fixture::new();
    let total = budget(9, 900, 9_000, 7);
    let item = |plan_id, budget, dependencies| NewWorkItem {
        title: "step".into(),
        target_ref: target(),
        declared_trust: TrustLevel::HumanAuthored,
        dependencies,
        budget,
        plan_id: Some(plan_id),
        dispatch_origin: None,
        deferred_launch: None,
    };
    let plan = {
        let mut k = fx.open();
        k.root_budget_default = total;
        let digest = [7; 32];
        let command = decide(&mut k, &AcceptDispatchPlan { plan_digest: digest });
        let command_id = command.command_id();
        let plan = k
            .accept_dispatch_plan(DecisionAuthority::Human(command), digest, 5)
            .unwrap();
        let accepted = k.event_log().last().unwrap();
        assert!(matches!(accepted.principal, Principal::Human(_)));
        assert!(matches!(
            &accepted.payload,
            KernelDomainEvent::DispatchPlanAccepted { origin_command_id, plan_budget, .. }
                if *origin_command_id == Some(command_id) && *plan_budget == total
        ));
        // A later change of the default does not change an accepted plan.
        k.root_budget_default = budget(99, 99_999, 99_999, 99);

        let first = k.plan_share(plan, 2, 3).unwrap();
        assert_eq!(first, budget(4, 450, 4_500, 3));
        let w1 = k.create_root_work_item(item(plan, first, vec![]), 10).unwrap();
        let too_much = budget(9, 0, 0, 0);
        assert!(matches!(
            k.create_root_work_item(item(plan, too_much, vec![]), 11),
            Err(KernelError::PlanBudgetExceeded { detail: "turns", .. })
        ));
        assert!(k.create_root_work_item(item(plan + 1, first, vec![]), 11).is_err());
        let last = k.plan_share(plan, 1, 9).unwrap();
        k.create_root_work_item(item(plan, last, vec![w1]), 12).unwrap();
        assert_eq!(first.checked_add(last), Some(total));
        plan
    };
    let mut k = fx.open();
    assert_eq!(k.plan_budget_remaining(plan), Some(RootBudget::ZERO));
    assert!(k
        .create_root_work_item(item(plan, budget(1, 0, 0, 0), vec![]), 20)
        .is_err());
    // An automatic dispatch is recorded without a human command and gets its own ID.
    let next = k.accept_dispatch_plan(auto(), [8; 32], 21).unwrap();
    assert!(next > plan);
}

#[test]
fn repeated_trees_trip_the_breaker_and_a_human_clears_it() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let wid = root(&mut k, budget(50, 50_000, 500_000, 3));
    let aid = spawn(&mut k, wid);
    k.start_attempt(aid, 12).unwrap();
    k.attempts.get_mut(&aid).unwrap().max_consecutive_failures = 3;
    end_turn(&mut k, aid, "same");
    for failures in 1..=3 {
        assert_eq!(budget_notices(&k), 0);
        k.resume_attempt_for_followup(auto(), aid, "go on", 30).unwrap();
        end_turn(&mut k, aid, "same");
        assert_eq!(k.attempts[&aid].no_progress.failures(), failures);
    }
    assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
    assert_eq!(k.work_items[&wid].state, WorkState::WaitingHuman);
    assert_eq!(budget_notices(&k), 1);
    let turns = k.root_budget(wid).turns;
    is_exhausted(
        k.resume_attempt_for_followup(auto(), aid, "go on", 40),
        "no-progress limit",
    );
    assert_eq!(k.root_budget(wid).turns, turns);

    let follow = human_followup(&mut k, aid, "try the other file");
    k.resume_attempt_for_followup(follow, aid, "try the other file", 41).unwrap();
    assert_eq!(budget_notices(&k), 0);
    end_turn(&mut k, aid, "same");
    assert_eq!(k.attempts[&aid].no_progress.failures(), 0);
    k.resume_attempt_for_followup(auto(), aid, "go on", 42).unwrap();
}

#[test]
fn breaker_stops_a_running_attempt_and_survives_restart() {
    let fx = Fixture::new();
    let aid = {
        let mut k = fx.open();
        let wid = root(&mut k, budget(50, 50_000, 500_000, 3));
        let aid = spawn(&mut k, wid);
        k.start_attempt(aid, 12).unwrap();
        k.attempts.get_mut(&aid).unwrap().max_consecutive_failures = 1;
        end_turn(&mut k, aid, "t");
        k.resume_attempt_for_followup(auto(), aid, "go on", 30).unwrap();
        let turn = k.take_admitted_turn(aid).unwrap();
        let usage = TurnUsage { tree_oid: Some("t".into()), ..used(Some(1), 1) };
        k.settle_turn(aid, turn.reservation_id, usage, 31).unwrap();
        assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
        assert_eq!(budget_notices(&k), 1);
        aid
    };
    let k = fx.open();
    assert_eq!(k.attempts[&aid].no_progress.failures(), 1);
    assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
    assert_eq!(budget_notices(&k), 1);
}

#[test]
fn alternating_trees_do_not_trip_the_breaker_but_run_out_of_turns() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let wid = root(&mut k, budget(6, 50_000, 500_000, 3));
    let aid = spawn(&mut k, wid);
    k.start_attempt(aid, 12).unwrap();
    end_turn(&mut k, aid, "a");
    for turn in 1..6 {
        k.resume_attempt_for_followup(auto(), aid, "go on", 30).unwrap();
        end_turn(&mut k, aid, ["a", "b"][turn % 2]);
        assert_eq!(k.attempts[&aid].no_progress.failures(), 0);
        assert_eq!(k.root_budget(wid).turns, 5 - turn as u64);
    }
    is_exhausted(k.resume_attempt_for_followup(auto(), aid, "go on", 40), "turns");
    assert_eq!(budget_notices(&k), 1);
}

#[test]
fn only_a_deliverable_with_a_new_digest_counts_as_progress() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let wid = root(&mut k, budget(50, 50_000, 500_000, 3));
    let aid = spawn(&mut k, wid);
    let publish = |k: &mut Kernel, version, content: &str| {
        let art = ArtifactRef {
            id: ArtifactId("report".into()),
            version,
            content_hash: Sha256::digest(content.as_bytes()).into(),
        };
        let trust = TrustLevel::InternalDerived;
        k.publish_artifact(art, "report", Principal::Attempt(aid), vec![], content, trust, 15)
            .unwrap();
    };
    k.start_attempt(aid, 12).unwrap();
    publish(&mut k, 1, "first");
    end_turn(&mut k, aid, "t");
    for (version, content, failures) in [(2, "second", 0), (3, "second", 1), (4, "first", 2)] {
        k.resume_attempt_for_followup(auto(), aid, "go on", 30).unwrap();
        publish(&mut k, version, content);
        end_turn(&mut k, aid, "t");
        assert_eq!(k.attempts[&aid].no_progress.failures(), failures, "{content}");
    }
}

// ==================== R23 ====================

#[test]
fn r23_every_creation_path_folds_dependency_trust() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let human = TrustLevel::HumanAuthored;
    let tainted = k
        .create_work_item("up", target(), TrustLevel::UntrustedExternal, vec![], 3, 10)
        .unwrap();
    // The upstream item was declared trusted, but the attempt that won it had read tainted text.
    let laundered = k.create_work_item("up2", target(), human, vec![], 3, 10).unwrap();
    let aid = spawn(&mut k, laundered);
    k.attempts.get_mut(&aid).unwrap().execution_trust = TrustLevel::UntrustedExternal;
    k.work_items.get_mut(&laundered).unwrap().winner_attempt_id = Some(aid);

    for state in [WorkState::Runnable, WorkState::Succeeded] {
        for dep in [tainted, laundered] {
            k.work_items.get_mut(&dep).unwrap().state = state;
            let plain = k.create_work_item("w", target(), human, vec![dep], 3, 20).unwrap();
            let deferred = k
                .create_work_item_with_deferred_launch(
                    "w", target(), human, vec![dep], 3, 1, [0; 32], 20,
                )
                .unwrap();
            for wid in [plain, deferred] {
                assert_eq!(k.work_items[&wid].trust, TrustLevel::UntrustedExternal);
                assert!(k.event_log().iter().any(|e| e.work_item_id == Some(wid)
                    && matches!(
                        e.payload,
                        KernelDomainEvent::WorkItemCreated {
                            trust: TrustLevel::UntrustedExternal,
                            ..
                        }
                    )));
            }
        }
    }
    let missing = k.create_work_item("w", target(), human, vec![WorkItemId(999)], 3, 20);
    assert!(matches!(missing, Err(KernelError::NotFound(_))));
}

// ==================== R20 ====================

#[tokio::test]
async fn r20_a_verification_result_cannot_be_credited_to_another_attempt() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let sandbox = auto_select_sandbox(SandboxTier::LocalTrusted);
    let recipe = VerificationRecipe::new(
        "/bin/sh",
        vec!["-c".into(), "test -f good.txt".into()],
        Duration::from_secs(10),
        None,
    );
    let mut prepared = Vec::new();
    for file in ["bad.txt", "good.txt"] {
        let wid = k
            .create_work_item(file, target(), TrustLevel::HumanAuthored, vec![], 3, 10)
            .unwrap();
        let aid = spawn(&mut k, wid);
        let (_, ws) = k.start_attempt(aid, 12).unwrap();
        std::fs::write(ws.join(file), "x\n").unwrap();
        k.commit_working_tree_if_dirty(&ws, "work").unwrap();
        match k.prepare_candidate_verification(aid, &recipe, 13).unwrap() {
            PrepareVerifyResult::Ready(p) => prepared.push((wid, aid, *p)),
            PrepareVerifyResult::Blocked(out) => panic!("blocked: {out:?}"),
        }
    }
    let (good_w, good_a, good) = prepared.pop().unwrap();
    let (bad_w, bad_a, bad) = prepared.pop().unwrap();
    let head = |fx: &Fixture| std::fs::read_to_string(fx.repo.join(".git/refs/heads/main")).unwrap();
    let before = head(&fx);

    let (good, passed) = Kernel::execute_prepared_verification(good, sandbox.as_ref()).await.unwrap();
    assert!(passed.verified.is_some());
    let proof = passed.verified.as_ref().unwrap();
    assert_eq!((proof.attempt_id(), proof.work_item_id()), (good_a, good_w));
    assert_eq!((proof.head_oid(), proof.tree_oid()), (good.head_oid(), good.tree_oid()));

    let res = k.finalize_prepared_verification(bad, passed, sandbox.tier(), 14);
    assert!(matches!(res, Err(KernelError::VerificationRejected(_))));
    assert_eq!(head(&fx), before, "nothing may be merged");
    assert!(k.work_items[&bad_w].winner_attempt_id.is_none());
    assert_eq!(k.attempts[&bad_a].state, AttemptState::WaitingHuman);

    // The proper pairing still merges.
    let (good, passed) = Kernel::execute_prepared_verification(good, sandbox.as_ref()).await.unwrap();
    let step = k.finalize_prepared_verification(good, passed, sandbox.tier(), 15).unwrap();
    assert!(matches!(step, FinalizeVerifyStep::Completed(VerifyOutcome::Passed)));
    assert_eq!(k.work_items[&good_w].winner_attempt_id, Some(good_a));
}
