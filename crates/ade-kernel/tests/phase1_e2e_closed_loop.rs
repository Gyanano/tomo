use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use ade_harness::auto_select_sandbox;
use ade_kernel::{export_wal_events_to_jsonl, JsonRpcTicketClient, Kernel, VerificationRecipe};
use ade_policy::{arbiter, CapSet};
use ade_proto::{
    ActionClass, ActionManifest, AttemptEpoch, AttemptId, EffectPhase, ExternalTicketSnapshot,
    LogicalOperation, RepoId, SandboxTier, TargetRef, TrustLevel, VerifyOutcome, WorkState,
    WritebackOutcome,
};
use ade_workspace::CloneStrategy;
use serde_json::json;
use tempfile::TempDir;

mod common;
use common::{grant, decide, human_abort};

fn init_repo(dir: &Path) -> String {
    let git = |args: &[&str]| {
        let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "ADE Test"]);
    git(&["config", "user.email", "ade@local"]);
    fs::write(dir.join("app.txt"), "v0\n").unwrap();
    git(&["add", "app.txt"]);
    git(&["commit", "-m", "init"]);
    git(&["rev-parse", "HEAD"])
}

fn commit_in(dir: &Path, file: &str, content: &str, msg: &str) {
    let full = dir.join(file);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(full, content).unwrap();
    assert!(Command::new("git").current_dir(dir).args(["add", file]).status().unwrap().success());
    assert!(Command::new("git").current_dir(dir).args(["commit", "--no-verify", "-m", msg]).status().unwrap().success());
}

fn mk_manifest(
    k: &Kernel,
    req: ade_proto::RequestId,
    aid: AttemptId,
    class: ActionClass,
    target: &str,
    affected: Vec<&str>,
) -> ActionManifest {
    ActionManifest {
        request_id: req,
        attempt_id: aid,
        attempt_epoch: AttemptEpoch(1),
        lease_generation: 1,
        action_class: class,
        exe_path: "/usr/bin/git".into(),
        exe_digest: [1; 32],
        argv: vec!["push".into(), target.into()],
        cwd_rel: ".".into(),
        env_hash: [2; 32],
        tree_oid: "tree-oid".into(),
        target_resource: target.into(),
        expected_old: None,
        policy_deps: k.action_policy_deps(aid).unwrap(),
        affected_paths: affected.into_iter().map(str::to_string).collect(),
        identity: Default::default(),
    }
}

#[tokio::test]
async fn phase1_five_ticket_end_to_end_closed_loop_and_live_trace_validation() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    // 1. Spawn real out-of-process JSON-RPC 2.0 local ticket connector (token ONLY over stdin!)
    let connector_bin = env!("CARGO_BIN_EXE_ade-local-connector");
    let store_path = tmp.path().join("tickets.json");
    let mut connector = JsonRpcTicketClient::spawn_and_initialize(
        Path::new(connector_bin),
        &["--store", store_path.to_str().unwrap()],
        Some("super-secret-connector-token"),
    )
    .unwrap();
    assert!(connector.capabilities().supports_idempotency_key);
    let env_check = connector.call("check_env_has_secret", json!({})).unwrap();
    assert_eq!(env_check.get("leaked").and_then(|v| v.as_bool()), Some(false));

    connector
        .call(
            "upsert_ticket",
            serde_json::to_value(ExternalTicketSnapshot {
                provider: "local".into(),
                external_id: "T-1".into(),
                title: "Routine feature".into(),
                body: "Add line to app.txt".into(),
                remote_revision: 1,
                status: "open".into(),
                trust: TrustLevel::HumanAuthored,
                dependencies: vec![],
                affected_repo: "repo".into(),
                target_ref: "refs/heads/main".into(),
            })
            .unwrap(),
        )
        .unwrap();

    // 2. Boot real Kernel with SQLite WAL, isolated GIT_DIRs, private integration repo, and Tier 1 sandbox
    let mut kernel = Kernel::new(
        RepoId(1),
        repo.clone(),
        &tmp.path().join("state"),
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let sandbox = auto_select_sandbox(SandboxTier::NativeLightweight);
    if std::env::var_os("TOMO_VERIFY_SANDBOXED").is_some()
        && sandbox.tier() == SandboxTier::NativeLightweight
        && !ade_harness::seatbelt_can_apply()
    {
        eprintln!("SKIPPED(nested-seatbelt): phase1_e2e_closed_loop");
        return;
    }
    let recipe = VerificationRecipe::new(
        "/bin/sh".to_string(),
        vec!["-c".to_string(), "test -f app.txt".to_string()],
        Duration::from_secs(5),
        None,
    );

    // ===== Ticket 1: Routine ScopedGrant + sandbox verify + CAS merge + Safe GC =====
    let w1 = kernel
        .create_work_item("T-1 routine", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 3, 100)
        .unwrap();
    let a1 = kernel.spawn_attempt(w1, None, CapSet::DEFAULT_LOCAL_SAFE, 110).unwrap();
    let (ws1, ws1_path) = kernel.start_attempt(a1, 120).unwrap();
    commit_in(&ws1_path, "app.txt", "v0\nticket1\n", "ticket 1");

    let req1 = kernel.next_request_id();
    grant(&mut kernel, a1, ActionClass::TicketWriteback, "ticket:local/*", 125).unwrap();
    let m1 = mk_manifest(&kernel, req1, a1, ActionClass::TicketWriteback, "ticket:local/T-1", vec!["app.txt"]);
    let ef1 = kernel
        .request_action(a1, m1, 130)
        .unwrap()
        .expect("ScopedGrant should authorize routine ticket writeback");
    kernel.mark_effect_dispatching(ef1, a1, 131).unwrap();
    let wb_op = LogicalOperation {
        provider: "local".into(),
        account_scope: "default".into(),
        external_id: "T-1".into(),
        operation_id: "op-t1-in-progress".into(),
        operation_kind: "set_status".into(),
        payload_json: r#"{"status":"in_progress"}"#.into(),
        payload_digest: LogicalOperation::compute_payload_digest("set_status", r#"{"status":"in_progress"}"#),
        expected_remote_revision: 1,
    };
    let out1 = connector.writeback(&wb_op).unwrap();
    assert!(matches!(out1, WritebackOutcome::Applied { new_revision: 2, .. }));
    // Idempotent retry returns AlreadyApplied
    let out1_retry = connector.writeback(&wb_op).unwrap();
    assert!(matches!(out1_retry, WritebackOutcome::AlreadyApplied { revision: 2, .. }));
    kernel.finalize_effect(ef1, a1, EffectPhase::Committed, "applied r2", 132).unwrap();

    assert_eq!(kernel.verify_and_merge(a1, &recipe, sandbox.as_ref(), 140).await.unwrap(), VerifyOutcome::Passed);
    assert_eq!(kernel.work_items.get(&w1).unwrap().state, WorkState::Succeeded);
    let backup_ref = kernel.safe_gc_workspace(ws1, true, 150).unwrap();
    assert!(backup_ref.starts_with("refs/ade-backup/ws-"));

    // ===== Ticket 2: Protected path overrides ScopedGrant -> OneShotApproval -> Verify -> Merge =====
    let w2 = kernel
        .create_work_item("T-2 protected path", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 3, 200)
        .unwrap();
    let a2 = kernel.spawn_attempt(w2, None, CapSet::DEFAULT_LOCAL_SAFE, 210).unwrap();
    let (_ws2, ws2_path) = kernel.start_attempt(a2, 220).unwrap();
    commit_in(&ws2_path, ".github/workflows/ci.yml", "name: ci\n", "touch workflow");

    let req2 = kernel.next_request_id();
    grant(&mut kernel, a2, ActionClass::NonProtectedBranchPush, "ade/*", 225).unwrap();
    let m2 = mk_manifest(&kernel, req2, a2, ActionClass::NonProtectedBranchPush, "ade/attempt-2", vec![".github/workflows/ci.yml"]);
    let auto2 = kernel
        .request_action(a2, m2, 230)
        .unwrap();
    assert!(auto2.is_none(), "protected path MUST NOT be bypassed by ScopedGrant");
    let approval = decide(
        &mut kernel,
        &arbiter::ApproveOneShot { attempt_id: a2, request_id: req2, expires_at_ms: 10_000 },
    );
    let ef2 = kernel.approve_one_shot(approval, a2, req2, 10_000, 240).unwrap();
    kernel.mark_effect_dispatching(ef2, a2, 241).unwrap();
    kernel.finalize_effect(ef2, a2, EffectPhase::Committed, "ok", 242).unwrap();
    assert_eq!(kernel.verify_and_merge(a2, &recipe, sandbox.as_ref(), 250).await.unwrap(), VerifyOutcome::Passed);

    // ===== Ticket 3: UntrustedExternal under Tier 0 MUST require human approval =====
    let w3 = kernel
        .create_work_item("T-3 untrusted", TargetRef("refs/heads/main".into()), TrustLevel::UntrustedExternal, vec![], 3, 300)
        .unwrap();
    let a3 = kernel.spawn_attempt(w3, None, CapSet::DEFAULT_LOCAL_SAFE, 310).unwrap();
    let (_ws3, _ws3_path) = kernel.start_attempt(a3, 320).unwrap();
    let req3 = kernel.next_request_id();
    let m3 = mk_manifest(&kernel, req3, a3, ActionClass::TicketWriteback, "ticket:local/T-3", vec!["app.txt"]);
    let auto3 = kernel
        .request_action(a3, m3, 330)
        .unwrap();
    assert!(auto3.is_none(), "UntrustedExternal under Tier 0 must block AutoAllow/ScopedGrant");
    let rejection = decide(
        &mut kernel,
        &arbiter::CommentAndReject {
            attempt_id: a3,
            request_id: req3,
            comment: "switch to Tier 1 first".into(),
            fail_attempt: false,
        },
    );
    kernel.comment_and_reject(rejection, a3, req3, "switch to Tier 1 first".into(), false, 340).unwrap();
    let steer = decide(
        &mut kernel,
        &arbiter::SteerAttempt { attempt_id: a3, instruction: "avoid network calls".into() },
    );
    let _cmd_seq = kernel.steer_attempt(steer, a3, "avoid network calls".into(), 350).unwrap();
    let abort = human_abort(&mut kernel, a3);
    kernel.abort_attempt(abort, a3, 360).unwrap();

    // ===== Ticket 4: Protected branch push forbidden for ScopedGrant =====
    let w4 = kernel
        .create_work_item("T-4 push", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 1, 390)
        .unwrap();
    let a4 = kernel.spawn_attempt(w4, None, CapSet::DEFAULT_LOCAL_SAFE, 391).unwrap();
    for class in [ActionClass::ProtectedBranchPush, ActionClass::NonProtectedBranchPush] {
        assert!(grant(&mut kernel, a4, class, "refs/heads/main", 400).is_err());
    }

    // ===== Ticket 5: DAG guard (Succeeded-only) + DependencyUnsatisfiable + Best-of-N unique winner =====
    let w5_upstream_fail = kernel
        .create_work_item("T-5a upstream fail", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 2, 500)
        .unwrap();
    let w5_blocked = kernel
        .create_work_item("T-5b blocked child", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![w5_upstream_fail], 2, 510)
        .unwrap();
    assert!(kernel.spawn_attempt(w5_blocked, None, CapSet::DEFAULT_LOCAL_SAFE, 515).is_err());
    let affected = kernel.mark_work_failed(w5_upstream_fail, 520).unwrap();
    assert_eq!(affected, vec![w5_blocked]);

    // Best-of-N racing: 2 attempts for w5_race; winning attempt cancels sibling
    let w5_race = kernel
        .create_work_item("T-5c racing", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![w1], 3, 530)
        .unwrap();
    let r1 = kernel.spawn_attempt(w5_race, None, CapSet::DEFAULT_LOCAL_SAFE, 540).unwrap();
    let r2 = kernel.spawn_attempt(w5_race, None, CapSet::DEFAULT_LOCAL_SAFE, 541).unwrap();
    let (_wr1, wr1_path) = kernel.start_attempt(r1, 550).unwrap();
    let (_wr2, _wr2_path) = kernel.start_attempt(r2, 551).unwrap();
    commit_in(&wr1_path, "race.txt", "winner\n", "race winner");
    assert_eq!(kernel.verify_and_merge(r1, &recipe, sandbox.as_ref(), 560).await.unwrap(), VerifyOutcome::Passed);
    // F-07: Sibling holds lease in `Cancelling` until physical driver stop is confirmed!
    assert_eq!(kernel.attempts.get(&r2).unwrap().state, ade_proto::AttemptState::Cancelling);
    kernel.complete_sibling_cancellation(r2, true, 565).unwrap();
    assert_eq!(kernel.attempts.get(&r2).unwrap().state, ade_proto::AttemptState::Cancelled);
    assert_eq!(kernel.work_items.get(&w5_race).unwrap().winner_attempt_id, Some(r1));

    // 3. Export live WAL events to canonical JSONL and validate with `specs/traces/trace_validator.mjs`!
    let trace_dir = tmp.path().join("live-traces");
    fs::create_dir_all(&trace_dir).unwrap();
    let trace_file = trace_dir.join("phase1_kernel_live.jsonl");
    let count = export_wal_events_to_jsonl(kernel.event_log(), &trace_file).unwrap();
    assert!(count >= 10, "expected >= 10 canonical trace events, got {count}");

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
    let validator = root.join("specs/traces/trace_validator.mjs");
    let out = Command::new("node")
        .arg(&validator)
        .arg(&trace_dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "live kernel trace rejected by trace_validator.mjs!\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
