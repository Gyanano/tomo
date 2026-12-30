use std::path::Path;
use std::process::Command;

use ade_kernel::budget::TurnUsage;
use ade_kernel::{Kernel, KernelError, NewWorkItem};
use ade_policy::CapSet;
use ade_proto::{
    ActorToolCaller, AttemptEpoch, AttemptState, BotId, BudgetTurnKind, KernelDomainEvent, RepoId,
    RootBudget, SpawnWorkerItem, SpawnWorkerRequest, SpawnWorkersRequest, TargetRef, TrustLevel,
    TurnId,
};
use ade_workspace::CloneStrategy;
use tempfile::TempDir;

fn init_git_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.name", "Test"]);
    run(&["config", "user.email", "test@local"]);
    std::fs::write(dir.join("README.md"), "init\n").unwrap();
    run(&["add", "."]);
    run(&["commit", "-m", "initial"]);
}

fn make_kernel(tmp: &TempDir) -> Kernel {
    let repo = tmp.path().join("repo");
    let state = tmp.path().join("state");
    init_git_repo(&repo);
    Kernel::new(
        RepoId(1),
        repo,
        &state,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap()
}

fn reopen_kernel(tmp: &TempDir) -> Kernel {
    let repo = tmp.path().join("repo");
    let state = tmp.path().join("state");
    Kernel::new(
        RepoId(1),
        repo,
        &state,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap()
}

fn setup_executing_root(k: &mut Kernel, budget: RootBudget) -> (ade_proto::WorkItemId, ade_proto::AttemptId) {
    let wid = k
        .create_root_work_item(
            NewWorkItem {
                title: "delegation task".into(),
                target_ref: TargetRef("refs/heads/main".into()),
                declared_trust: TrustLevel::HumanAuthored,
                dependencies: vec![],
                budget,
                plan_id: None,
                dispatch_origin: None,
                deferred_launch: None,
            },
            100,
        )
        .unwrap();
    let aid = k
        .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 101)
        .unwrap();
    k.start_attempt(aid, 102).unwrap();
    k.bind_active_turn(aid, TurnId(1), 42).unwrap();
    (wid, aid)
}

#[test]
fn spawn_workers_is_atomic_on_budget_failure_and_success() {
    let tmp = TempDir::new().unwrap();
    let mut k = make_kernel(&tmp);
    let budget = RootBudget {
        turns: 10,
        tokens: 1_000_000,
        active_wall_ms: 1_000_000_000,
        spawns: 3, // root takes 1 -> 2 remaining
        teammate_calls: 2,
    };
    let (wid, parent) = setup_executing_root(&mut k, budget);
    assert_eq!(k.root_budget(wid).spawns, 2);

    let caller = ActorToolCaller {
        attempt_id: parent,
        attempt_epoch: AttemptEpoch(1),
        turn_id: TurnId(1),
        driver_instance_id: 42,
        call_id: "batch-over".into(),
    };
    let over_req = SpawnWorkersRequest {
        caller: caller.clone(),
        workers: vec![
            SpawnWorkerItem { prompt: "w1".into(), specialist: None, persist_bot_proposal: false },
            SpawnWorkerItem { prompt: "w2".into(), specialist: None, persist_bot_proposal: false },
            SpawnWorkerItem { prompt: "w3".into(), specialist: None, persist_bot_proposal: false },
        ],
    };

    // k = 3 > remaining 2 -> rejected, ZERO children created, parent still Executing.
    assert!(matches!(
        k.spawn_workers(over_req, 103),
        Err(KernelError::SpawnBudgetExhausted(_))
    ));
    assert_eq!(k.attempts.len(), 1);
    assert_eq!(k.root_budget(wid).spawns, 2);
    assert_eq!(k.attempts[&parent].state, AttemptState::Executing);
    assert_eq!(k.attempts[&parent].active_turn_id, Some(TurnId(1)));
    assert_eq!(k.attempts[&parent].active_driver_instance_id, Some(42));
    assert!(k
        .event_log()
        .iter()
        .all(|e| !matches!(e.payload, KernelDomainEvent::WorkerSpawned { .. })));

    // k = 0 rejected -> 0 children created.
    let empty_req = SpawnWorkersRequest {
        caller: ActorToolCaller { call_id: "batch-empty".into(), ..caller.clone() },
        workers: vec![],
    };
    assert!(matches!(
        k.spawn_workers(empty_req, 104),
        Err(KernelError::InvalidState(_))
    ));
    assert_eq!(k.attempts.len(), 1);

    // k = 2 == remaining 2 -> single atomic transaction creating 2 children & yielding parent.
    let ok_req = SpawnWorkersRequest {
        caller: ActorToolCaller { call_id: "batch-ok".into(), ..caller.clone() },
        workers: vec![
            SpawnWorkerItem { prompt: "w1".into(), specialist: None, persist_bot_proposal: false },
            SpawnWorkerItem { prompt: "w2".into(), specialist: None, persist_bot_proposal: false },
        ],
    };
    let out = k.spawn_workers(ok_req.clone(), 105).unwrap();
    assert_eq!(out.child_attempt_ids.len(), 2);
    assert_eq!(k.root_budget(wid).spawns, 0);
    assert_eq!(k.attempts[&parent].state, AttemptState::WaitingChildren);
    assert_eq!(k.attempts[&parent].active_turn_id, None);
    assert_eq!(k.attempts[&parent].active_driver_instance_id, None);

    let spawned_tx_ids: Vec<u64> = k
        .event_log()
        .iter()
        .filter(|e| {
            matches!(
                e.payload,
                KernelDomainEvent::WorkerSpawned { .. }
            ) || matches!(
                e.payload,
                KernelDomainEvent::AttemptCreated { parent_attempt_id: Some(_), .. }
            )
        })
        .map(|e| e.transaction_id)
        .collect();
    assert_eq!(spawned_tx_ids.len(), 4);
    assert!(spawned_tx_ids.windows(2).all(|w| w[0] == w[1]));

    // Replay of same call_id rejected.
    assert!(matches!(
        k.spawn_workers(ok_req, 106),
        Err(KernelError::ReplayDetected(_))
    ));
}

#[test]
fn concurrent_spawn_requests_keep_budget_non_negative() {
    let tmp = TempDir::new().unwrap();
    let k = make_kernel(&tmp);
    let shared = std::sync::Arc::new(std::sync::Mutex::new(k));
    let budget = RootBudget {
        turns: 10,
        tokens: 1_000_000,
        active_wall_ms: 1_000_000_000,
        spawns: 3, // root takes 1 -> 2 remaining
        teammate_calls: 2,
    };
    let (wid, parent) = {
        let mut g = shared.lock().unwrap();
        setup_executing_root(&mut g, budget)
    };

    let handles: Vec<_> = (0..4)
        .map(|i| {
            let shared = std::sync::Arc::clone(&shared);
            std::thread::spawn(move || {
                let mut g = shared.lock().unwrap();
                let req = SpawnWorkersRequest {
                    caller: ActorToolCaller {
                        attempt_id: parent,
                        attempt_epoch: AttemptEpoch(1),
                        turn_id: TurnId(1),
                        driver_instance_id: 42,
                        call_id: format!("concurrent-{i}"),
                    },
                    workers: vec![
                        SpawnWorkerItem { prompt: "a".into(), specialist: None, persist_bot_proposal: false },
                        SpawnWorkerItem { prompt: "b".into(), specialist: None, persist_bot_proposal: false },
                    ],
                };
                g.spawn_workers(req, 200 + i as u64).is_ok()
            })
        })
        .collect();

    let winners: usize = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .filter(|ok| *ok)
        .count();
    assert_eq!(winners, 1);
    let g = shared.lock().unwrap();
    assert_eq!(g.root_budget(wid).spawns, 0);
    assert_eq!(
        g.attempts
            .values()
            .filter(|a| a.parent_attempt_id == Some(parent))
            .count(),
        2
    );
}

#[test]
fn spawn_worker_v3_delegates_to_batch_k1() {
    let tmp = TempDir::new().unwrap();
    let mut k = make_kernel(&tmp);
    let budget = RootBudget {
        turns: 10,
        tokens: 1_000_000,
        active_wall_ms: 1_000_000_000,
        spawns: 2, // root + 1 child
        teammate_calls: 1,
    };
    let (wid, parent) = setup_executing_root(&mut k, budget);
    let req = SpawnWorkerRequest {
        caller: ActorToolCaller {
            attempt_id: parent,
            attempt_epoch: AttemptEpoch(1),
            turn_id: TurnId(1),
            driver_instance_id: 42,
            call_id: "single-v3".into(),
        },
        prompt: "single child".into(),
        specialist: None,
        persist_bot_proposal: false,
    };
    let out = k
        .spawn_worker_v3(&req, CapSet::CAP_READ_REPO, 110)
        .unwrap();
    assert!(out.yielded);
    assert_eq!(k.root_budget(wid).spawns, 0);
    assert_eq!(k.attempts[&parent].state, AttemptState::WaitingChildren);
    assert_eq!(
        k.attempts[&out.child_attempt_id].parent_attempt_id,
        Some(parent)
    );
}

#[test]
fn ask_teammate_enforces_read_only_cap_depth_1_budget_and_trust_downgrade() {
    let tmp = TempDir::new().unwrap();
    let mut k = make_kernel(&tmp);
    let budget = RootBudget {
        turns: 10,
        tokens: 1_000_000,
        active_wall_ms: 1_000_000_000,
        spawns: 2,
        teammate_calls: 1,
    };
    let (wid, asker) = setup_executing_root(&mut k, budget);
    let answerer_cap = CapSet::DEFAULT_LOCAL_SAFE; // has write/exec bits beyond read-only
    let work_items_before = k.work_items.len();
    let attempts_before = k.attempts.len();

    let turns_before = k.root_budget(wid).turns;
    let (cid, admitted, eff_cap) = k
        .admit_consult(asker, BotId("reviewer".into()), answerer_cap, 120)
        .unwrap();
    // Effective cap MUST be bounded to CAP_READ_REPO (read-only).
    assert_eq!(eff_cap, CapSet::CAP_READ_REPO);
    // No WorkItem, no AttemptRecord, no workspace created for teammate consult.
    assert_eq!(k.work_items.len(), work_items_before);
    assert_eq!(k.attempts.len(), attempts_before);
    // Reserves 1 turn (Teammate) + 1 teammate_call while open (asker's Coding turn already took 1).
    assert_eq!(k.root_budget(wid).turns, turns_before - 1);
    assert_eq!(k.root_budget(wid).turns, 8);
    assert_eq!(k.root_budget(wid).teammate_calls, 0);
    assert!(k.event_log().iter().any(|e| matches!(
        e.payload,
        KernelDomainEvent::BudgetReserved {
            reservation_id,
            kind: BudgetTurnKind::Teammate,
            ..
        } if reservation_id == admitted.reservation_id
    )));

    // Depth limit 1: second consult while first is active is rejected.
    assert!(matches!(
        k.admit_consult(asker, BotId("other".into()), CapSet::CAP_READ_REPO, 121),
        Err(KernelError::InvalidState(_))
    ));

    // Finish consult with lower read_trust -> folds min(asker_trust, read_trust) into asker.
    let folded = k
        .finish_consult(
            cid,
            true,
            TrustLevel::UntrustedExternal,
            TurnUsage {
                tokens: Some(1234),
                active_wall_ms: 500,
                tree_oid: None,
            },
            122,
        )
        .unwrap();
    assert_eq!(folded, TrustLevel::UntrustedExternal);
    assert_eq!(k.attempts[&asker].execution_trust, TrustLevel::UntrustedExternal);
    assert_eq!(k.root_budget(wid).teammate_calls, 0);

    // Settling twice is rejected.
    assert!(k
        .finish_consult(cid, true, TrustLevel::HumanAuthored, TurnUsage::default(), 123)
        .is_err());

    // Further consults rejected once teammate_calls budget is exhausted.
    assert!(matches!(
        k.admit_consult(asker, BotId("reviewer".into()), CapSet::CAP_READ_REPO, 124),
        Err(KernelError::BudgetExhausted { detail: "teammate_calls", .. })
    ));

    // Replay preserves spent teammate_calls and downgraded trust.
    drop(k);
    let reopened = reopen_kernel(&tmp);
    assert_eq!(reopened.root_budget(wid).teammate_calls, 0);
    assert_eq!(
        reopened.attempts[&asker].execution_trust,
        TrustLevel::UntrustedExternal
    );
}
