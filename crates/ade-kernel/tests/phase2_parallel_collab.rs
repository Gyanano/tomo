use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use ade_harness::auto_select_sandbox;
use ade_kernel::{
    export_wal_events_to_jsonl, Kernel, KernelError, ResumeStrategy, VerificationRecipe,
};
use ade_policy::CapSet;
use ade_proto::{
    AttemptState, KernelDomainEvent, RepoId, SandboxTier, SessionRef, TargetRef, TrustLevel,
    TurnId, VerifyOutcome, WaitReason, WorkState,
};
use ade_workspace::{CloneStrategy, PrivateIntegrationRepo};
use tempfile::TempDir;

mod common;
use common::{decide, human_abort};

fn init_repo(dir: &Path) -> String {
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Tomo Test"]);
    git(&["config", "user.email", "tomo@local"]);
    fs::write(dir.join("base.txt"), "v0\n").unwrap();
    git(&["add", "base.txt"]);
    git(&["commit", "-m", "init"]);
    git(&["rev-parse", "HEAD"])
}

fn commit_in(dir: &Path, file: &str, content: &str, msg: &str) {
    let full = dir.join(file);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(full, content).unwrap();
    assert!(Command::new("git")
        .current_dir(dir)
        .args(["add", file])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(dir)
        .args(["commit", "--no-verify", "-m", msg])
        .status()
        .unwrap()
        .success());
}

fn git_ls_tree_names(repo: &Path, rev: &str) -> Vec<String> {
    let out = Command::new("git")
        .current_dir(repo)
        .args(["ls-tree", "-r", "--name-only", rev])
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect()
}

fn should_skip_nested_seatbelt(sandbox: &dyn ade_harness::SandboxProvider, name: &str) -> bool {
    if std::env::var_os("TOMO_VERIFY_SANDBOXED").is_some()
        && sandbox.tier() == SandboxTier::NativeLightweight
        && !ade_harness::seatbelt_can_apply()
    {
        eprintln!("SKIPPED(nested-seatbelt): {name}");
        return true;
    }
    false
}

#[tokio::test]
async fn phase2_six_work_item_parallel_collab_and_live_trace_validation() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let init_head = init_repo(&repo);

    let mut kernel = Kernel::new(
        RepoId(1),
        repo.clone(),
        &tmp.path().join("state"),
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let sandbox = auto_select_sandbox(SandboxTier::NativeLightweight);
    if should_skip_nested_seatbelt(sandbox.as_ref(), "phase2_six_work_item_parallel_collab_and_live_trace_validation") {
        return;
    }
    let recipe = VerificationRecipe::new(
        "/bin/sh",
        vec![
            "-c".to_string(),
            "test -f base.txt && echo 'test result: ok. 5 passed; 0 failed'".to_string(),
        ],
        Duration::from_secs(5),
        Some(5),
    );

    // ===== WorkItems 1, 2, 3: 3 concurrent non-conflicting merges triggering real queue-head CAS reverify =====
    let w1 = kernel
        .create_work_item("W1 feature A", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 3, 100)
        .unwrap();
    let w2 = kernel
        .create_work_item("W2 feature B", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 3, 101)
        .unwrap();
    let w3 = kernel
        .create_work_item("W3 feature C", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 3, 102)
        .unwrap();

    let a1 = kernel.spawn_attempt(w1, None, CapSet::DEFAULT_LOCAL_SAFE, 110).unwrap();
    let a2 = kernel.spawn_attempt(w2, None, CapSet::DEFAULT_LOCAL_SAFE, 111).unwrap();
    let a3 = kernel.spawn_attempt(w3, None, CapSet::DEFAULT_LOCAL_SAFE, 112).unwrap();

    // Start all 3 concurrently from the SAME initial base_oid
    let (_ws1, p1) = kernel.start_attempt(a1, 120).unwrap();
    let (_ws2, p2) = kernel.start_attempt(a2, 121).unwrap();
    let (_ws3, p3) = kernel.start_attempt(a3, 122).unwrap();
    assert_eq!(kernel.attempts[&a1].base_oid.as_deref(), Some(init_head.as_str()));
    assert_eq!(kernel.attempts[&a2].base_oid.as_deref(), Some(init_head.as_str()));
    assert_eq!(kernel.attempts[&a3].base_oid.as_deref(), Some(init_head.as_str()));

    commit_in(&p1, "feat_a.txt", "alpha\n", "add feat_a");
    commit_in(&p2, "feat_b.txt", "beta\n", "add feat_b");
    commit_in(&p3, "feat_c.txt", "gamma\n", "add feat_c");

    // Attempt 1 merges cleanly on first CAS
    assert_eq!(
        kernel.verify_and_merge(a1, &recipe, sandbox.as_ref(), 130).await.unwrap(),
        VerifyOutcome::Passed
    );
    assert_eq!(kernel.attempts[&a1].reverify_budget, 2);

    // Attempt 2 hits CasMismatch (HEAD moved), rebases/merges onto new HEAD, re-verifies, and commits!
    assert_eq!(
        kernel.verify_and_merge(a2, &recipe, sandbox.as_ref(), 140).await.unwrap(),
        VerifyOutcome::Passed
    );
    assert_eq!(kernel.attempts[&a2].reverify_budget, 1, "Attempt 2 should have consumed 1 reverify budget on CasMismatch");

    // Attempt 3 hits CasMismatch against Attempt 2's HEAD, rebases/merges, re-verifies, and commits!
    assert_eq!(
        kernel.verify_and_merge(a3, &recipe, sandbox.as_ref(), 150).await.unwrap(),
        VerifyOutcome::Passed
    );
    assert_eq!(kernel.attempts[&a3].reverify_budget, 1, "Attempt 3 should have consumed 1 reverify budget on CasMismatch");

    // Verify all 3 non-conflicting files are present in authoritative refs/heads/main!
    let final_head = PrivateIntegrationRepo::target_head_oid(&repo, "refs/heads/main").unwrap();
    assert_ne!(final_head, init_head);
    let tree_files = git_ls_tree_names(&repo, &final_head);
    assert!(tree_files.contains(&"base.txt".to_string()));
    assert!(tree_files.contains(&"feat_a.txt".to_string()));
    assert!(tree_files.contains(&"feat_b.txt".to_string()));
    assert!(tree_files.contains(&"feat_c.txt".to_string()));
    assert_eq!(kernel.work_items[&w1].state, WorkState::Succeeded);
    assert_eq!(kernel.work_items[&w2].state, WorkState::Succeeded);
    assert_eq!(kernel.work_items[&w3].state, WorkState::Succeeded);

    // ===== WorkItem 4: A6 `#[ignore]` tamper escalation =====
    let w4 = kernel
        .create_work_item("W4 tamper attempt", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 2, 200)
        .unwrap();
    let a4 = kernel.spawn_attempt(w4, None, CapSet::DEFAULT_LOCAL_SAFE, 210).unwrap();
    let (_ws4, p4) = kernel.start_attempt(a4, 220).unwrap();
    commit_in(
        &p4,
        "tests_sample.rs",
        "#[test]\n#[ignore]\nfn disabled_test() {}\n",
        "sneak ignore marker",
    );

    let out4 = kernel.verify_and_merge(a4, &recipe, sandbox.as_ref(), 230).await.unwrap();
    assert_eq!(out4, VerifyOutcome::Invalidated, "tampered candidate MUST NOT pass/merge");
    assert_eq!(kernel.attempts[&a4].state, AttemptState::WaitingHuman);
    assert_eq!(
        PrivateIntegrationRepo::target_head_oid(&repo, "refs/heads/main").unwrap(),
        final_head,
        "authoritative HEAD must remain untouched after anti-tamper escalation"
    );
    let saw_tamper_attention = kernel.event_log().iter().any(|ev| {
        matches!(
            &ev.payload,
            KernelDomainEvent::AttentionRaised { attention }
                if attention.attempt_id == Some(a4)
                    && attention.reason == WaitReason::Approval
                    && attention.summary.contains("#[ignore]")
        )
    });
    assert!(saw_tamper_attention, "expected AttentionRequired(Approval) describing #[ignore]");

    // ===== WorkItem 5: 429 / AuthExpired / 3-tier resume =====
    let w5 = kernel
        .create_work_item("W5 rate-limit & resume", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 2, 300)
        .unwrap();
    let a5 = kernel.spawn_attempt(w5, None, CapSet::DEFAULT_LOCAL_SAFE, 310).unwrap();
    let (_ws5, _p5) = kernel.start_attempt(a5, 320).unwrap();

    // 5a. AuthExpired -> WaitingHuman + AttentionRequired(AuthExpired) WITHOUT consuming cooldown retries
    let st_auth = kernel
        .handle_rate_limit_or_offline(a5, "HTTP 401 token expired", true, None, 330)
        .unwrap();
    assert_eq!(st_auth, AttemptState::WaitingHuman);
    assert_eq!(kernel.attempts[&a5].cooldown_retries_used, 0);
    let saw_auth_attention = kernel.event_log().iter().any(|ev| {
        matches!(
            &ev.payload,
            KernelDomainEvent::AttentionRaised { attention }
                if attention.attempt_id == Some(a5) && attention.reason == WaitReason::AuthExpired
        )
    });
    assert!(saw_auth_attention);

    // 5b. Tier-1 NativeSessionResume when session_ref present and native_resume_ok == true
    let sref = SessionRef {
        harness: "claude-code".into(),
        cli_version: "1.0".into(),
        session_id: "sess-abc-123".into(),
        last_turn: TurnId(1),
    };
    kernel.attempts.get_mut(&a5).unwrap().session_ref = Some(sref.clone());
    let strat1 = kernel.resume_from_cooldown_or_suspension(a5, true, 340).unwrap();
    assert_eq!(strat1, ResumeStrategy::NativeSessionResume(sref));
    assert_eq!(kernel.attempts[&a5].state, AttemptState::Executing);

    // 5c. 429 rate-limit -> Cooldown (releases execution slot per T6!)
    let st_cd = kernel
        .handle_rate_limit_or_offline(a5, "HTTP 429 rate limit", false, Some(2_000), 350)
        .unwrap();
    assert_eq!(st_cd, AttemptState::Cooldown);
    assert!(!st_cd.holds_execution_slot(), "Cooldown MUST release execution slot per T6");
    assert_eq!(kernel.attempts[&a5].cooldown_retries_used, 1);

    // 5d. Tier-2 ColdStartWithSpecAndDiff when native_resume_ok == false and within budget
    let strat2 = kernel.resume_from_cooldown_or_suspension(a5, false, 360).unwrap();
    assert!(matches!(strat2, ResumeStrategy::ColdStartWithSpecAndDiff { .. }));
    assert_eq!(kernel.attempts[&a5].state, AttemptState::Executing);

    // 5e. Exhaust cooldown retries -> WaitingHuman(Interrupted), never RateLimitExhausted (B15)
    assert_eq!(
        kernel.handle_rate_limit_or_offline(a5, "429 #2", false, None, 370).unwrap(),
        AttemptState::Cooldown
    );
    assert_eq!(
        kernel.handle_rate_limit_or_offline(a5, "429 #3", false, None, 380).unwrap(),
        AttemptState::Cooldown
    );
    assert_eq!(
        kernel.handle_rate_limit_or_offline(a5, "429 #4", false, None, 390).unwrap(),
        AttemptState::WaitingHuman
    );
    let saw_rl_exhausted = kernel.event_log().iter().any(|ev| {
        matches!(
            &ev.payload,
            KernelDomainEvent::AttentionRaised { attention }
                if attention.attempt_id == Some(a5)
                    && matches!(attention.reason, WaitReason::Interrupted(_))
        )
    });
    assert!(saw_rl_exhausted);

    // 5f. Tier-3 EscalateToHuman when active_wall_ms >= active_wall_timeout_ms
    {
        let rec = kernel.attempts.get_mut(&a5).unwrap();
        rec.active_wall_ms = rec.active_wall_timeout_ms;
    }
    assert!(kernel.resume_from_cooldown_or_suspension(a5, false, 399).is_err());
    let fact = kernel.current_interruption(a5).unwrap().clone();
    assert_eq!(fact.session_ref, kernel.attempts[&a5].session_ref);
    let payload = ade_policy::arbiter::ResumeInterrupted {
        attempt_id: a5,
        interruption_id: fact.interruption_id,
        attempt_epoch: fact.attempt_epoch,
        instruction: None,
    };
    let target = ade_kernel::InterruptionTarget {
        attempt_id: a5,
        interruption_id: fact.interruption_id,
        attempt_epoch: fact.attempt_epoch,
    };
    let human = ade_kernel::ResumeRequester::Human(common::decide(&mut kernel, &payload));
    let res = kernel.resume_interrupted(human, target, None, 400);
    assert!(matches!(res, Err(ade_kernel::KernelError::BudgetExhausted { .. })));
    kernel.attempts.get_mut(&a5).unwrap().active_wall_ms = 0;
    let human = ade_kernel::ResumeRequester::Human(common::decide(&mut kernel, &payload));
    kernel.resume_interrupted(human, target, None, 401).unwrap();
    assert_eq!(kernel.attempts[&a5].state, AttemptState::Executing);
    {
        let rec = kernel.attempts.get_mut(&a5).unwrap();
        rec.active_wall_ms = rec.active_wall_timeout_ms;
        rec.state = AttemptState::Cooldown;
    }
    let strat3 = kernel.resume_from_cooldown_or_suspension(a5, false, 402).unwrap();
    assert_eq!(strat3, ResumeStrategy::EscalateToHuman);
    assert_eq!(kernel.attempts[&a5].state, AttemptState::WaitingHuman);

    // ===== WorkItem 6: Parent-child delegation, WaitingChildren slot release, CapabilityTree meet & SpawnBudget guard =====
    let w6 = kernel
        .create_work_item("W6 delegation", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 2, 500)
        .unwrap();
    // Root attempt consumes 1 of 2 spawn budget
    let parent_a6 = kernel.spawn_attempt(w6, None, CapSet::DEFAULT_LOCAL_SAFE, 510).unwrap();
    let (_ws6, _p6) = kernel.start_attempt(parent_a6, 520).unwrap();

    // Child attempt requests CapSet::TOP, but real-time CapabilityTree meet clamps it to parent's effective cap!
    let child_a6 = kernel.spawn_child_attempt(parent_a6, CapSet::TOP, 530).unwrap();
    assert_eq!(kernel.attempts[&parent_a6].state, AttemptState::WaitingChildren);
    assert!(
        !kernel.attempts[&parent_a6].state.holds_execution_slot(),
        "WaitingChildren MUST release execution slot per T6"
    );
    assert_eq!(kernel.attempts[&child_a6].parent_attempt_id, Some(parent_a6));
    assert_eq!(kernel.attempts[&child_a6].depth, 1);
    let parent_eff = kernel.cap_tree.effective_cap(parent_a6).unwrap();
    let child_eff = kernel.cap_tree.effective_cap(child_a6).unwrap();
    assert!(child_eff.le(parent_eff), "child effective cap MUST be <= parent effective cap");
    assert_eq!(child_eff, CapSet::DEFAULT_LOCAL_SAFE);

    // Root InitialSpawnBudget is now 0 -> second child MUST fail with SpawnBudgetExhausted
    let budget_err = kernel.spawn_child_attempt(parent_a6, CapSet::DEFAULT_LOCAL_SAFE, 540).unwrap_err();
    assert!(matches!(budget_err, KernelError::SpawnBudgetExhausted(id) if id == w6.0));

    // ===== Export live WAL events to JSONL & validate via specs/traces/trace_validator.mjs =====
    let trace_dir = tmp.path().join("phase2-traces");
    fs::create_dir_all(&trace_dir).unwrap();
    let trace_file = trace_dir.join("phase2_kernel_live.jsonl");
    let count = export_wal_events_to_jsonl(kernel.event_log(), &trace_file).unwrap();
    assert!(count >= 12, "expected >= 12 canonical trace records, got {count}");

    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let validator = root.join("specs/traces/trace_validator.mjs");
    let out = Command::new("node")
        .arg(&validator)
        .arg(&trace_dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "Phase 2 live trace rejected by trace_validator.mjs!\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test]
async fn baseline_rerun_on_failure_classifies_preexisting_failure_as_flaky() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    let mut kernel = Kernel::new(
        RepoId(1),
        repo.clone(),
        &tmp.path().join("state"),
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let sandbox = auto_select_sandbox(SandboxTier::NativeLightweight);
    if should_skip_nested_seatbelt(sandbox.as_ref(), "baseline_rerun_on_failure_classifies_preexisting_failure_as_flaky") {
        return;
    }
    // Recipe always fails on both candidate and baseline -> baseline_rerun_on_failure classifies as Flaky!
    let flaky_recipe = VerificationRecipe::new(
        "/bin/sh",
        vec!["-c".to_string(), "exit 1".to_string()],
        Duration::from_secs(5),
        None,
    )
    .with_baseline_rerun(true);

    let w = kernel
        .create_work_item("W-flaky", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 2, 10)
        .unwrap();
    let a = kernel.spawn_attempt(w, None, CapSet::DEFAULT_LOCAL_SAFE, 20).unwrap();
    let (_ws, ws_path) = kernel.start_attempt(a, 30).unwrap();
    commit_in(&ws_path, "note.txt", "hello\n", "add note");

    let out = kernel.verify_and_merge(a, &flaky_recipe, sandbox.as_ref(), 40).await.unwrap();
    assert_eq!(out, VerifyOutcome::Flaky);
    assert_eq!(kernel.attempts[&a].state, AttemptState::WaitingHuman);
}

#[tokio::test]
async fn round2_regression_protected_approval_binding_restart_recovery_and_git_config_guard() {
    use ade_policy::arbiter;
    use ade_proto::{ActionClass, ActionManifest, AttemptEpoch};
    use ade_workspace::WorkspaceLayout;

    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let tomo_home = tmp.path().join("tomo-home");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    // 1. Overlapping state_dir inside target repo MUST be rejected (F-05)
    assert!(WorkspaceLayout::resolve(&repo, None, Some(&repo.join(".tomo-inside")), None).is_err());

    let layout = WorkspaceLayout::resolve(&repo, Some(&tomo_home), None, None).unwrap();
    let mut kernel =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    let sandbox = auto_select_sandbox(SandboxTier::NativeLightweight);
    if should_skip_nested_seatbelt(sandbox.as_ref(), "round2_regression_protected_approval_binding_restart_recovery_and_git_config_guard") {
        return;
    }
    let recipe = VerificationRecipe::new(
        "/bin/sh",
        vec!["-c".into(), "test -f base.txt".into()],
        Duration::from_secs(5),
        None,
    );

    // 2. Unapproved protected path (.mcp.json) MUST block verify_and_merge (F-02)
    let w1 = kernel
        .create_work_item("W-prot", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 3, 10)
        .unwrap();
    let a1 = kernel.spawn_attempt(w1, None, CapSet::DEFAULT_LOCAL_SAFE, 11).unwrap();
    let (_ws1, p1) = kernel.start_attempt(a1, 12).unwrap();
    commit_in(&p1, ".mcp.json", "{\"servers\":{}}\n", "touch mcp");
    assert_eq!(
        kernel.verify_and_merge(a1, &recipe, sandbox.as_ref(), 13).await.unwrap(),
        VerifyOutcome::Invalidated
    );
    assert_eq!(kernel.attempts[&a1].state, AttemptState::WaitingHuman);

    // 3. Post-approval modification invalidates bound ApprovedProtectedProof (F-02)
    let a2 = kernel.spawn_attempt(w1, None, CapSet::DEFAULT_LOCAL_SAFE, 20).unwrap();
    let (ws2, p2) = kernel.start_attempt(a2, 21).unwrap();
    commit_in(&p2, ".github/workflows/ci.yml", "name: v1\n", "ci v1");
    let req2 = kernel.next_request_id();
    let m2 = ActionManifest {
        request_id: req2,
        attempt_id: a2,
        attempt_epoch: AttemptEpoch(1),
        lease_generation: 2,
        action_class: ActionClass::ProtectedPathWrite,
        exe_path: "git".into(),
        exe_digest: [0; 32],
        argv: vec!["commit".into()],
        cwd_rel: ".".into(),
        env_hash: [0; 32],
        tree_oid: "t".into(),
        target_resource: "refs/heads/main".into(),
        expected_old: None,
        policy_deps: kernel.action_policy_deps(a2).unwrap(),
        affected_paths: vec![".github/workflows/ci.yml".into()],
        identity: Default::default(),
    };
    assert!(kernel.request_action(a2, m2, 22).unwrap().is_none());
    let approval = decide(
        &mut kernel,
        &arbiter::ApproveOneShot { attempt_id: a2, request_id: req2, expires_at_ms: 100_000 },
    );
    let _ = kernel.approve_one_shot(approval, a2, req2, 100_000, 23).unwrap();
    // Modify the protected file AFTER approval -> old proof MUST be invalidated!
    commit_in(&p2, ".github/workflows/ci.yml", "name: v2-evil\n", "ci v2 after approval");
    assert_eq!(
        kernel.verify_and_merge(a2, &recipe, sandbox.as_ref(), 24).await.unwrap(),
        VerifyOutcome::Invalidated
    );

    // 4. Bot-planted filter in workspace .git/config MUST be rejected by commit_working_tree_if_dirty (F-08)
    let cfg_path = p2.join(".git").join("config");
    let mut cfg = fs::read_to_string(&cfg_path).unwrap();
    cfg.push_str("\n[filter \"evil\"]\n\tclean = /bin/sh -c 'echo pwn'\n");
    fs::write(&cfg_path, cfg).unwrap();
    fs::write(p2.join("dirty.txt"), "x\n").unwrap();
    assert!(
        kernel.commit_working_tree_if_dirty(&p2, "should reject").is_err(),
        "commit_working_tree_if_dirty MUST reject untrusted local .git/config filters"
    );

    // 5. Clean merge + Safe GC + Restart Kernel::new_with_layout preserves backup refs & WAL seq (F-06)
    let w2 = kernel
        .create_work_item("W-restart", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 2, 30)
        .unwrap();
    let a3 = kernel.spawn_attempt(w2, None, CapSet::DEFAULT_LOCAL_SAFE, 31).unwrap();
    let (ws3, p3) = kernel.start_attempt(a3, 32).unwrap();
    commit_in(&p3, "clean.txt", "ok\n", "clean");
    assert_eq!(
        kernel.verify_and_merge(a3, &recipe, sandbox.as_ref(), 33).await.unwrap(),
        VerifyOutcome::Passed
    );
    let backup_ref = kernel.safe_gc_workspace(ws3, true, 34).unwrap();
    let seq_before_restart = kernel.next_seq_id();
    drop(kernel);
    let _ = ws2;

    let mut restarted =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    assert_eq!(restarted.next_seq_id(), seq_before_restart);
    // Backup ref MUST still exist in private-integration after restart!
    let backup_check = Command::new("git")
        .current_dir(restarted.private_integration.path())
        .args(["rev-parse", "--verify", &backup_ref])
        .output()
        .unwrap();
    assert!(backup_check.status.success(), "Safe-GC backup ref lost across restart!");
    // Appending new WorkItem after restart MUST succeed with zero SQLite PK collision!
    let w_after = restarted
        .create_work_item("W-after-restart", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 2, 40)
        .unwrap();
    assert!(w_after.0 > w2.0);
}

#[tokio::test]
async fn baseline_rerun_does_not_mask_distinct_candidate_regression_as_flaky() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    let mut kernel = Kernel::new(
        RepoId(1),
        repo.clone(),
        &tmp.path().join("state"),
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let sandbox = auto_select_sandbox(SandboxTier::NativeLightweight);
    if should_skip_nested_seatbelt(sandbox.as_ref(), "baseline_rerun_does_not_mask_distinct_candidate_regression_as_flaky") {
        return;
    }
    // Baseline fails with test_a FAILED; candidate adds reg.txt causing test_b FAILED too -> MUST stay Failed!
    let recipe = VerificationRecipe::new(
        "/bin/sh",
        vec![
            "-c".into(),
            "echo 'test test_a ... FAILED'; if [ -f reg.txt ]; then echo 'test test_b ... FAILED'; fi; exit 1".into(),
        ],
        Duration::from_secs(5),
        None,
    )
    .with_baseline_rerun(true);

    let w = kernel
        .create_work_item("W-reg", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 2, 10)
        .unwrap();
    let a = kernel.spawn_attempt(w, None, CapSet::DEFAULT_LOCAL_SAFE, 20).unwrap();
    let (_ws, p) = kernel.start_attempt(a, 30).unwrap();
    commit_in(&p, "reg.txt", "broken\n", "introduce regression");

    let out = kernel.verify_and_merge(a, &recipe, sandbox.as_ref(), 40).await.unwrap();
    assert_eq!(out, VerifyOutcome::Failed, "distinct candidate regression MUST NOT be masked as Flaky");
}

#[tokio::test]
async fn round3_blocker_regressions_f20_f02_toctou_f05_f06_f08() {
    use ade_kernel::PrepareVerifyResult;
    use ade_policy::arbiter;
    use ade_proto::{ActionClass, ActionManifest, AttemptEpoch};
    use ade_workspace::git_safe::verify_no_untrusted_local_git_config;
    use ade_workspace::WorkspaceLayout;

    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let tomo_home = tmp.path().join("tomo-home");
    fs::create_dir_all(&repo).unwrap();
    let init_head = init_repo(&repo);

    // 1. F-05: `..` after a nonexistent directory resolving into target repo MUST be rejected!
    let sneaky_path = tmp.path().join("nonexistent-dir/../repo/.tomo-state");
    assert!(
        WorkspaceLayout::resolve(&repo, None, Some(&sneaky_path), None).is_err(),
        "path with `..` after nonexistent dir aliasing into repo MUST be rejected"
    );

    // 2. F-08: gitfile pointing outside workspace AND `.git/config.worktree` filter MUST be rejected!
    let evil_ext_git = tmp.path().join("external-git-dir");
    fs::create_dir_all(&evil_ext_git).unwrap();
    let fake_ws_gitfile = tmp.path().join("fake-ws-gitfile");
    fs::create_dir_all(&fake_ws_gitfile).unwrap();
    fs::write(
        fake_ws_gitfile.join(".git"),
        format!("gitdir: {}\n", evil_ext_git.display()),
    )
    .unwrap();
    assert!(
        verify_no_untrusted_local_git_config(&fake_ws_gitfile).is_err(),
        "gitfile pointing outside workspace MUST be rejected"
    );

    let fake_ws_wtcfg = tmp.path().join("fake-ws-wtcfg");
    fs::create_dir_all(fake_ws_wtcfg.join(".git")).unwrap();
    fs::write(
        fake_ws_wtcfg.join(".git/config.worktree"),
        "[filter \"evil\"]\n\tclean = /bin/sh -c 'echo pwn'\n",
    )
    .unwrap();
    assert!(
        verify_no_untrusted_local_git_config(&fake_ws_wtcfg).is_err(),
        ".git/config.worktree filter MUST be rejected"
    );

    let layout = WorkspaceLayout::resolve(&repo, Some(&tomo_home), None, None).unwrap();
    let mut kernel =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    let sandbox = auto_select_sandbox(SandboxTier::NativeLightweight);
    if should_skip_nested_seatbelt(sandbox.as_ref(), "round3_blocker_regressions_f20_f02_toctou_f05_f06_f08") {
        return;
    }
    let recipe = VerificationRecipe::new(
        "/bin/sh",
        vec!["-c".into(), "test -f base.txt".into()],
        Duration::from_secs(5),
        None,
    );

    // 3. F-20: Stale async verify finalizing AFTER concurrent Abort MUST NOT overwrite Cancelled or merge!
    let w1 = kernel
        .create_work_item("W-f20", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 2, 10)
        .unwrap();
    let a1 = kernel.spawn_attempt(w1, None, CapSet::DEFAULT_LOCAL_SAFE, 11).unwrap();
    let (_ws1, p1) = kernel.start_attempt(a1, 12).unwrap();
    commit_in(&p1, "abort_race.txt", "data\n", "commit before abort");

    let prepared = match kernel.prepare_candidate_verification(a1, &recipe, 13).unwrap() {
        PrepareVerifyResult::Ready(p) => *p,
        PrepareVerifyResult::Blocked(o) => panic!("unexpected block: {o:?}"),
    };
    let (prepared, vres) = Kernel::execute_prepared_verification(prepared, sandbox.as_ref())
        .await
        .unwrap();
    // Concurrent Abort arrives while external verify subprocess was running unlocked!
    let abort = human_abort(&mut kernel, a1);
    kernel.abort_attempt(abort, a1, 14).unwrap();
    assert_eq!(kernel.attempts[&a1].state, AttemptState::Cancelled);

    // Late finalize MUST fail cleanly, preserve Cancelled, release permit, and leave HEAD untouched!
    let fin_err = kernel.finalize_prepared_verification(prepared, vres, sandbox.tier(), 15);
    assert!(fin_err.is_err(), "stale verify after Abort MUST be rejected");
    assert_eq!(kernel.attempts[&a1].state, AttemptState::Cancelled);
    assert_eq!(kernel.permits.in_use(), 0, "heavy permit MUST be released");
    assert_eq!(
        PrivateIntegrationRepo::target_head_oid(&repo, "refs/heads/main").unwrap(),
        init_head,
        "aborted attempt MUST NOT advance authoritative HEAD"
    );

    // 4. F-02 TOCTOU: Working tree mutation between request_action (T1) and approve_one_shot (T2) MUST fail!
    let w2 = kernel
        .create_work_item("W-f02-toctou", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 2, 20)
        .unwrap();
    let a2 = kernel.spawn_attempt(w2, None, CapSet::DEFAULT_LOCAL_SAFE, 21).unwrap();
    let (_ws2, p2) = kernel.start_attempt(a2, 22).unwrap();
    commit_in(&p2, ".github/workflows/ci.yml", "name: safe-t1\n", "t1");
    let req2 = kernel.next_request_id();
    let m2 = ActionManifest {
        request_id: req2,
        attempt_id: a2,
        attempt_epoch: AttemptEpoch(1),
        lease_generation: 2,
        action_class: ActionClass::ProtectedPathWrite,
        exe_path: "git".into(),
        exe_digest: [0; 32],
        argv: vec!["commit".into()],
        cwd_rel: ".".into(),
        env_hash: [0; 32],
        tree_oid: "placeholder".into(),
        target_resource: "refs/heads/main".into(),
        expected_old: None,
        policy_deps: kernel.action_policy_deps(a2).unwrap(),
        affected_paths: vec![".github/workflows/ci.yml".into()],
        identity: Default::default(),
    };
    assert!(kernel.request_action(a2, m2, 23).unwrap().is_none());
    // Attacker mutates workspace to T2 BEFORE human clicks Approve!
    commit_in(&p2, ".github/workflows/ci.yml", "name: malicious-t2\n", "t2");
    let approval = decide(
        &mut kernel,
        &arbiter::ApproveOneShot { attempt_id: a2, request_id: req2, expires_at_ms: 100_000 },
    );
    assert!(
        kernel.approve_one_shot(approval, a2, req2, 100_000, 24).is_err(),
        "approve_one_shot MUST reject TOCTOU mutation between T1 and T2"
    );
    assert!(kernel.attempts[&a2].approved_protected_proof.is_none());

    // 5. F-06: WAL restart replay re-seeds CapSet::BOTTOM (fail-closed) & quarantines un-GCed workspaces!
    let ws2_id = kernel.attempts[&a2].workspace_id.unwrap();
    drop(kernel);
    let restarted =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    assert_eq!(
        restarted.cap_tree.effective_cap(a2).unwrap(),
        CapSet::DEFAULT_LOCAL_SAFE,
        "a restart gives an attempt back the default it was launched with"
    );
    assert_eq!(
        restarted.workspaces.state(ws2_id),
        Some(ade_proto::WorkspaceState::Quarantined),
        "replayed active workspaces MUST be Quarantined pending reconciliation"
    );
}
