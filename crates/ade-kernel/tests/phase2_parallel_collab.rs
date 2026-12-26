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
    git(&["config", "user.name", "TOMO Test"]);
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

    // 5e. Exhaust cooldown retries -> WaitingHuman + AttentionRequired(RateLimitExhausted)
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
                    && attention.reason == WaitReason::RateLimitExhausted
        )
    });
    assert!(saw_rl_exhausted);

    // 5f. Tier-3 EscalateToHuman when active_wall_ms >= active_wall_timeout_ms
    {
        let rec = kernel.attempts.get_mut(&a5).unwrap();
        rec.active_wall_ms = rec.active_wall_timeout_ms;
    }
    let strat3 = kernel.resume_from_cooldown_or_suspension(a5, false, 400).unwrap();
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
