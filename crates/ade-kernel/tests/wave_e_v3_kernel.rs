use std::time::Duration;

use ade_policy::{
    arbiter::{self, AuthMethod, AuthenticatedHumanDecision},
    CapSet,
};
use ade_proto::{
    ActionClass, ActionManifest, ActorToolCaller, ArtifactId, ArtifactRef, AttemptEpoch,
    AttemptState, CompletionKind, DeferredLaunchPhase, DelegationGen, Principal, RepoId,
    RequestId, SandboxTier, SpawnWorkerRequest, SpecialistSpec, TargetRef, TrustLevel, TurnId,
    WorkState,
};
use ade_workspace::{compute_working_tree_oid, CloneStrategy};
use sha2::{Digest, Sha256};

use ade_kernel::error::KernelError;
use ade_kernel::orchestrator::Kernel;
use ade_kernel::verify::VerificationRecipe;

fn init_temp_repo() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let state = dir.path().join("state");
    std::fs::create_dir_all(&repo).unwrap();
    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.email", "test@tomo.local"]);
    run(&["config", "user.name", "TOMO Test"]);
    std::fs::write(repo.join("README.md"), "hello tomo\n").unwrap();
    run(&["add", "."]);
    run(&["commit", "-m", "initial commit"]);
    (dir, repo, state)
}

#[test]
fn e1_deferred_launch_single_claim_and_taint_fold() {
    let (_dir, repo, state) = init_temp_repo();
    let mut k = Kernel::new(
        RepoId(1),
        repo,
        &state,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();

    // Upstream work item is UntrustedExternal
    let upstream = k
        .create_work_item(
            "external issue",
            TargetRef("refs/heads/main".into()),
            TrustLevel::UntrustedExternal,
            vec![],
            2,
            100,
        )
        .unwrap();

    // Record deferred launch claiming HumanAuthored -> taint fold must lower to UntrustedExternal
    let digest: [u8; 32] = Sha256::digest(b"recipe-v1").into();
    let child_w = k
        .create_work_item_with_deferred_launch(
            "downstream task",
            TargetRef("refs/heads/main".into()),
            TrustLevel::HumanAuthored,
            vec![upstream],
            2,
            1,
            digest,
            101,
        )
        .unwrap();
    assert_eq!(
        k.work_items.get(&child_w).unwrap().trust,
        TrustLevel::UntrustedExternal
    );
    assert_eq!(
        k.work_items.get(&child_w).unwrap().deferred_phase,
        Some(DeferredLaunchPhase::Pending)
    );

    // #14: Ordinary spawn_attempt is blocked while deferred launch is Pending
    assert!(k
        .spawn_attempt(child_w, None, CapSet::DEFAULT_LOCAL_SAFE, 101)
        .is_err());

    // Cannot claim while Blocked
    assert!(k.claim_deferred_launch(child_w, 1, 102).is_err());

    // Complete upstream via non-code adoption with a real started workspace & live tree OID
    let u_att = k
        .spawn_attempt(upstream, None, CapSet::DEFAULT_LOCAL_SAFE, 103)
        .unwrap();
    let (_u_ws_id, u_ws_path) = k.start_attempt(u_att, 103).unwrap();
    let u_tree = compute_working_tree_oid(&u_ws_path).unwrap();
    let dec = AuthenticatedHumanDecision::from_verified_channel(
        "human".into(),
        AuthMethod::IpcSessionSecret,
    )
    .unwrap();
    k.adopt_attempt_non_code(&dec, u_att, &u_tree, &u_tree, "upstream decided", 104)
        .unwrap();
    assert_eq!(
        k.work_items.get(&upstream).unwrap().completion_kind,
        Some(CompletionKind::NonCodeDecision)
    );

    // #15: Downstream automatically unlocked to Runnable without manual override!
    assert_eq!(
        k.work_items.get(&child_w).unwrap().state,
        WorkState::Runnable
    );

    // #14: Claiming more candidates than recorded count (1) is rejected WITHOUT consuming seq_ids
    let seq_before = k.next_seq_id();
    assert!(k.claim_deferred_launch(child_w, 2, 105).is_err());
    assert_eq!(k.next_seq_id(), seq_before);

    let claimed = k.claim_deferred_launch(child_w, 1, 105).unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(k.work_items.get(&child_w).unwrap().spawn_budget_remaining, 1);

    // Double claim rejected
    assert!(k.claim_deferred_launch(child_w, 1, 106).is_err());

    // #12/#21: Dependency-free deferred launch persists Runnable across restart
    let (_d2, repo2, state2) = init_temp_repo();
    let free_w = {
        let mut k2 = Kernel::new(
            RepoId(2),
            repo2.clone(),
            &state2,
            CloneStrategy::CowLocalNoHardlinks,
            2,
        )
        .unwrap();
        let fw = k2
            .create_work_item_with_deferred_launch(
                "dep-free deferred",
                TargetRef("refs/heads/main".into()),
                TrustLevel::HumanAuthored,
                vec![],
                2,
                1,
                digest,
                200,
            )
            .unwrap();
        assert_eq!(k2.work_items.get(&fw).unwrap().state, WorkState::Runnable);
        fw
    };
    let k2_re = Kernel::new(
        RepoId(2),
        repo2,
        &state2,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    assert_eq!(
        k2_re.work_items.get(&free_w).unwrap().state,
        WorkState::Runnable
    );
}

#[test]
fn e2_spawn_worker_return_and_resume_with_taint_and_replay_guard() {
    let (_dir, repo, state) = init_temp_repo();
    let mut k = Kernel::new(
        RepoId(1),
        repo,
        &state,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();

    let wid = k
        .create_work_item(
            "feature",
            TargetRef("refs/heads/main".into()),
            TrustLevel::HumanAuthored,
            vec![],
            3,
            100,
        )
        .unwrap();
    let parent = k
        .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 101)
        .unwrap();
    let (_p_ws_id, p_ws_path) = k.start_attempt(parent, 102).unwrap();

    let req = SpawnWorkerRequest {
        caller: ActorToolCaller {
            attempt_id: parent,
            attempt_epoch: AttemptEpoch(1),
            turn_id: TurnId(1),
            driver_instance_id: 7,
            call_id: "call-uniq-1".into(),
        },
        prompt: "inspect code".into(),
        specialist: Some(SpecialistSpec {
            name: "Inspector".into(),
            role: "reviewer".into(),
            instructions: "read only".into(),
            skills: vec![],
            materials: vec![],
            requested_cap_bits: CapSet::TOP.0,
            requested_tier: SandboxTier::NativeLightweight,
            allowed_repo_paths: vec![],
            driver_override: None,
        }),
        persist_bot_proposal: false,
    };

    // #6: Unbound active turn/driver session MUST be rejected fail-closed
    assert!(matches!(
        k.spawn_worker_v3(&req, CapSet::CAP_READ_REPO, 103),
        Err(KernelError::ReplayDetected(_))
    ));
    k.bind_active_turn(parent, TurnId(1), 7).unwrap();

    let outcome = k
        .spawn_worker_v3(&req, CapSet::CAP_READ_REPO, 103)
        .unwrap();
    assert!(outcome.yielded);
    assert_eq!(outcome.delegation_gen, DelegationGen(1));
    assert_eq!(
        k.attempts.get(&parent).unwrap().state,
        AttemptState::WaitingChildren
    );
    // Child cap bounded by settings_floor (CAP_READ_REPO) even though requested TOP!
    let child_eff = k.cap_tree.effective_cap(outcome.child_attempt_id).unwrap();
    assert_eq!(child_eff, CapSet::CAP_READ_REPO);

    // Replayed call_id rejected
    assert!(matches!(
        k.spawn_worker_v3(&req, CapSet::CAP_READ_REPO, 104),
        Err(KernelError::ReplayDetected(_))
    ));

    // Start child by acquiring a workspace
    let _cws = k.start_attempt(outcome.child_attempt_id, 105).unwrap();

    // #2: Child worker is rejected from candidate verification / merge path
    let recipe = VerificationRecipe {
        program: "true".into(),
        args: vec![],
        timeout: Duration::from_secs(5),
        min_test_count: None,
        baseline_rerun_on_failure: false,
        denied_read_paths: vec![],
        recipe_hash: [0u8; 32],
    };
    assert!(k
        .prepare_candidate_verification(outcome.child_attempt_id, &recipe, 105)
        .is_err());

    // Publish real return evidence artifact (UntrustedExternal taints parent upon resume!)
    let content = "review complete";
    let art_ref = ArtifactRef {
        id: ArtifactId("child-report".into()),
        version: 1,
        content_hash: Sha256::digest(content.as_bytes()).into(),
    };
    k.publish_artifact(
        art_ref.clone(),
        "report",
        Principal::Attempt(outcome.child_attempt_id),
        vec![],
        content,
        TrustLevel::UntrustedExternal,
        106,
    )
    .unwrap();

    // #5: Forged artifact hash is rejected even when caller claims HumanAuthored
    let mut forged_hash = art_ref.clone();
    forged_hash.content_hash = [0xAA; 32];
    assert!(k
        .complete_child_attempt(
            outcome.child_attempt_id,
            forged_hash,
            TrustLevel::HumanAuthored,
            106,
        )
        .is_err());

    // #5: Artifact produced by a different principal (parent) is rejected
    let wrong_prod_content = "parent note";
    let wrong_prod_ref = ArtifactRef {
        id: ArtifactId("parent-note".into()),
        version: 1,
        content_hash: Sha256::digest(wrong_prod_content.as_bytes()).into(),
    };
    k.publish_artifact(
        wrong_prod_ref.clone(),
        "note",
        Principal::Attempt(parent),
        vec![],
        wrong_prod_content,
        TrustLevel::HumanAuthored,
        106,
    )
    .unwrap();
    assert!(k
        .complete_child_attempt(
            outcome.child_attempt_id,
            wrong_prod_ref,
            TrustLevel::HumanAuthored,
            106,
        )
        .is_err());

    // Cannot resume before child finishes
    assert!(k.resume_parent_from_children(parent, 107).is_err());

    // Real artifact succeeds, ignores caller's claimed HumanAuthored trust, keeps UntrustedExternal
    k.complete_child_attempt(
        outcome.child_attempt_id,
        art_ref.clone(),
        TrustLevel::HumanAuthored,
        108,
    )
    .unwrap();
    assert_eq!(
        k.attempts.get(&outcome.child_attempt_id).unwrap().state,
        AttemptState::Returned
    );

    let digest = k.resume_parent_from_children(parent, 109).unwrap();
    assert_eq!(digest.children.len(), 1);
    assert_eq!(
        k.attempts.get(&parent).unwrap().state,
        AttemptState::Executing
    );
    // ExecutionTrust monotonically lowered by untrusted child artifact!
    assert_eq!(
        k.attempts.get(&parent).unwrap().execution_trust,
        TrustLevel::UntrustedExternal
    );

    // #4: After untrusted child return, TicketWriteback MUST NOT AutoAllow (freezes in WaitingHuman -> Ok(None))
    let p_tree = compute_working_tree_oid(&p_ws_path).unwrap();
    let manifest = ActionManifest {
        request_id: RequestId(1),
        attempt_id: parent,
        attempt_epoch: AttemptEpoch(1),
        lease_generation: 1,
        action_class: ActionClass::TicketWriteback,
        exe_path: "/usr/bin/true".into(),
        exe_digest: [0u8; 32],
        argv: vec![],
        cwd_rel: ".".into(),
        env_hash: [0u8; 32],
        tree_oid: p_tree,
        target_resource: "linear:TOMO-1".into(),
        expected_old: None,
        policy_revision: k.policy_revision,
        affected_paths: vec![],
    };
    let auto_eff = k
        .request_action(parent, manifest, SandboxTier::NativeLightweight, 110)
        .unwrap();
    assert!(
        auto_eff.is_none(),
        "untrusted execution_trust must block AutoAllow"
    );
    assert_eq!(
        k.attempts.get(&parent).unwrap().state,
        AttemptState::WaitingHuman
    );

    // #4: Legacy spawn_child_attempt from a tainted parent inherits UntrustedExternal
    let legacy_child = k
        .spawn_child_attempt(parent, CapSet::CAP_READ_REPO, 111)
        .unwrap_err();
    assert!(matches!(legacy_child, KernelError::InvalidState(_)));
}

#[test]
fn e2_quarantined_parent_lease_blocks_resume_and_legacy_taint_inherits() {
    let (_dir, repo, state) = init_temp_repo();
    let mut k = Kernel::new(
        RepoId(1),
        repo,
        &state,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let wid = k
        .create_work_item(
            "quarantine check",
            TargetRef("refs/heads/main".into()),
            TrustLevel::HumanAuthored,
            vec![],
            4,
            100,
        )
        .unwrap();
    let parent = k
        .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 101)
        .unwrap();
    let (p_ws_id, _p_ws_path) = k.start_attempt(parent, 102).unwrap();
    k.bind_active_turn(parent, TurnId(1), 7).unwrap();

    let req = SpawnWorkerRequest {
        caller: ActorToolCaller {
            attempt_id: parent,
            attempt_epoch: AttemptEpoch(1),
            turn_id: TurnId(1),
            driver_instance_id: 7,
            call_id: "call-q-1".into(),
        },
        prompt: "inspect".into(),
        specialist: None,
        persist_bot_proposal: false,
    };
    let out = k.spawn_worker_v3(&req, CapSet::CAP_READ_REPO, 103).unwrap();
    k.start_attempt(out.child_attempt_id, 104).unwrap();
    let content = "ok";
    let art_ref = ArtifactRef {
        id: ArtifactId("q-art".into()),
        version: 1,
        content_hash: Sha256::digest(content.as_bytes()).into(),
    };
    k.publish_artifact(
        art_ref.clone(),
        "report",
        Principal::Attempt(out.child_attempt_id),
        vec![],
        content,
        TrustLevel::UntrustedExternal,
        105,
    )
    .unwrap();
    k.complete_child_attempt(
        out.child_attempt_id,
        art_ref,
        TrustLevel::UntrustedExternal,
        106,
    )
    .unwrap();

    // #10: Quarantining parent workspace blocks resume even though lease map entry remains
    k.workspaces.mark_quarantined(p_ws_id).unwrap();
    assert!(k.resume_parent_from_children(parent, 107).is_err());

    // #4: Lowered trust is inherited by legacy spawn_child_attempt as well
    let wid2 = k
        .create_work_item(
            "legacy taint",
            TargetRef("refs/heads/main".into()),
            TrustLevel::HumanAuthored,
            vec![],
            3,
            200,
        )
        .unwrap();
    let p2 = k
        .spawn_attempt(wid2, None, CapSet::DEFAULT_LOCAL_SAFE, 201)
        .unwrap();
    k.start_attempt(p2, 202).unwrap();
    k.attempts.get_mut(&p2).unwrap().execution_trust = TrustLevel::UntrustedExternal;
    let c2 = k
        .spawn_child_attempt(p2, CapSet::CAP_READ_REPO, 203)
        .unwrap();
    assert_eq!(
        k.attempts.get(&c2).unwrap().execution_trust,
        TrustLevel::UntrustedExternal
    );
}

#[test]
fn e2_stale_turn_and_driver_binding_rejected() {
    let (_dir, repo, state) = init_temp_repo();
    let mut k = Kernel::new(
        RepoId(1),
        repo,
        &state,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let wid = k
        .create_work_item(
            "turn binding",
            TargetRef("refs/heads/main".into()),
            TrustLevel::HumanAuthored,
            vec![],
            4,
            100,
        )
        .unwrap();
    let parent = k
        .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 101)
        .unwrap();
    let _ws = k.start_attempt(parent, 102).unwrap();
    k.bind_active_turn(parent, TurnId(1), 42).unwrap();

    // Wrong driver_instance_id rejected
    let wrong_driver = SpawnWorkerRequest {
        caller: ActorToolCaller {
            attempt_id: parent,
            attempt_epoch: AttemptEpoch(1),
            turn_id: TurnId(1),
            driver_instance_id: 99,
            call_id: "call-wrong-driver".into(),
        },
        prompt: "x".into(),
        specialist: None,
        persist_bot_proposal: false,
    };
    assert!(matches!(
        k.spawn_worker_v3(&wrong_driver, CapSet::CAP_READ_REPO, 103),
        Err(KernelError::ReplayDetected(_))
    ));

    // Correct driver & turn succeeds
    let req1 = SpawnWorkerRequest {
        caller: ActorToolCaller {
            attempt_id: parent,
            attempt_epoch: AttemptEpoch(1),
            turn_id: TurnId(1),
            driver_instance_id: 42,
            call_id: "call-ok-1".into(),
        },
        prompt: "ok".into(),
        specialist: None,
        persist_bot_proposal: false,
    };
    let out1 = k.spawn_worker_v3(&req1, CapSet::CAP_READ_REPO, 104).unwrap();
    k.start_attempt(out1.child_attempt_id, 105).unwrap();
    let content = "done";
    let art_ref = ArtifactRef {
        id: ArtifactId("c1".into()),
        version: 1,
        content_hash: Sha256::digest(content.as_bytes()).into(),
    };
    k.publish_artifact(
        art_ref.clone(),
        "report",
        Principal::Attempt(out1.child_attempt_id),
        vec![],
        content,
        TrustLevel::InternalDerived,
        106,
    )
    .unwrap();
    k.complete_child_attempt(out1.child_attempt_id, art_ref, TrustLevel::InternalDerived, 107)
        .unwrap();
    k.resume_parent_from_children(parent, 108).unwrap();

    // #6: Stale turn_id (1) with a FRESH call_id is rejected after parent resume
    let stale_turn = SpawnWorkerRequest {
        caller: ActorToolCaller {
            attempt_id: parent,
            attempt_epoch: AttemptEpoch(1),
            turn_id: TurnId(1),
            driver_instance_id: 42,
            call_id: "call-fresh-but-stale-turn".into(),
        },
        prompt: "stale".into(),
        specialist: None,
        persist_bot_proposal: false,
    };
    assert!(matches!(
        k.spawn_worker_v3(&stale_turn, CapSet::CAP_READ_REPO, 109),
        Err(KernelError::ReplayDetected(_))
    ));
}

#[test]
fn e4_e7_noncode_adoption_and_repo_binding() {
    let (_dir, repo, state) = init_temp_repo();
    let (inst1, gen1) = {
        let mut k = Kernel::new(
            RepoId(1),
            repo.clone(),
            &state,
            CloneStrategy::CowLocalNoHardlinks,
            2,
        )
        .unwrap();
        let wid = k
            .create_work_item(
                "design decision",
                TargetRef("refs/heads/main".into()),
                TrustLevel::HumanAuthored,
                vec![],
                3,
                100,
            )
            .unwrap();
        let a1 = k
            .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 101)
            .unwrap();
        let a2 = k
            .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 102)
            .unwrap();
        let dec = arbiter::AuthenticatedHumanDecision::from_verified_channel(
            "human".into(),
            AuthMethod::IpcSessionSecret,
        )
        .unwrap();

        // #1: Queued (unstarted) attempt cannot be adopted
        assert!(k
            .adopt_attempt_non_code(&dec, a1, "tree-a", "tree-a", "unstarted", 102)
            .is_err());

        let (_ws_id, ws_path) = k.start_attempt(a1, 102).unwrap();
        let clean_tree = compute_working_tree_oid(&ws_path).unwrap();

        // Non-zero diff rejected
        assert!(matches!(
            k.adopt_attempt_non_code(&dec, a1, &clean_tree, "tree-b", "nope", 103),
            Err(KernelError::AdoptionRequiresVerifiedMerge(_))
        ));

        // #1: Dirty workspace tree rejected even when caller passes the dirty tree OID TWICE
        std::fs::write(ws_path.join("dirty.txt"), "uncommitted").unwrap();
        let dirty_tree = compute_working_tree_oid(&ws_path).unwrap();
        assert_ne!(dirty_tree, clean_tree);
        assert!(matches!(
            k.adopt_attempt_non_code(&dec, a1, &dirty_tree, &dirty_tree, "dirty twice", 103),
            Err(KernelError::AdoptionRequiresVerifiedMerge(_))
        ));
        std::fs::remove_file(ws_path.join("dirty.txt")).unwrap();

        // Clean zero diff matching live tree succeeds, cancels sibling a2
        let cancelled = k
            .adopt_attempt_non_code(&dec, a1, &clean_tree, &clean_tree, "approved option A", 104)
            .unwrap();
        assert_eq!(cancelled, vec![a2]);
        assert_eq!(
            k.attempts.get(&a2).unwrap().state,
            AttemptState::Cancelled
        );

        // #3: Second attempt cannot be spawned after adoption winner is recorded
        assert!(k
            .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 105)
            .is_err());

        let (i, g) = k.repo_binding();
        assert!(k.verify_repo_binding(i.as_str(), g).is_ok());
        assert!(matches!(
            k.verify_repo_binding("wrong-instance", g),
            Err(KernelError::StaleRepoBinding { .. })
        ));
        assert!(matches!(
            k.verify_repo_binding(i.as_str(), g + 1),
            Err(KernelError::StaleRepoBinding { .. })
        ));
        (i.as_str().to_string(), g)
    };

    // Reopening persists repo_instance_id and increments mount_generation
    let k2 = Kernel::new(
        RepoId(1),
        repo.clone(),
        &state,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let (inst2, gen2) = k2.repo_binding();
    assert_eq!(inst1, inst2.as_str());
    assert_eq!(gen2, gen1 + 1);
    assert!(matches!(
        k2.verify_repo_binding(&inst1, gen1),
        Err(KernelError::StaleRepoBinding { .. })
    ));

    // #9: Replacing the physical repository at the EXACT SAME canonical path with old WAL is rejected
    drop(k2);
    std::fs::remove_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let run_git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success());
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.email", "swap@tomo.local"]);
    run_git(&["config", "user.name", "Swap Repo"]);
    std::fs::write(repo.join("README.md"), "swapped repo\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "swapped initial commit"]);
    let swapped = Kernel::new(
        RepoId(1),
        repo,
        &state,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    );
    assert!(
        swapped.is_err(),
        "swapped repo at identical path must fail physical_repo_hash check"
    );

    // #9: Copying WAL into a different repo directory is rejected
    let (_dir_b, repo_b, state_b) = init_temp_repo();
    std::fs::create_dir_all(&state_b).unwrap();
    std::fs::copy(state.join("ade-kernel.db"), state_b.join("ade-kernel.db")).unwrap();
    let copied = Kernel::new(
        RepoId(1),
        repo_b,
        &state_b,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    );
    assert!(copied.is_err(), "copied WAL must fail physical repo hash check");
}

#[test]
fn e1_abort_upstream_cascades_deferred_dependent_cancel() {
    let (_dir, repo, state) = init_temp_repo();
    let mut k = Kernel::new(
        RepoId(1),
        repo,
        &state,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let up = k
        .create_work_item(
            "upstream",
            TargetRef("refs/heads/main".into()),
            TrustLevel::HumanAuthored,
            vec![],
            2,
            100,
        )
        .unwrap();
    let digest: [u8; 32] = Sha256::digest(b"recipe-cascade").into();
    let dn = k
        .create_work_item_with_deferred_launch(
            "downstream",
            TargetRef("refs/heads/main".into()),
            TrustLevel::HumanAuthored,
            vec![up],
            2,
            1,
            digest,
            101,
        )
        .unwrap();
    let up_att = k
        .spawn_attempt(up, None, CapSet::DEFAULT_LOCAL_SAFE, 102)
        .unwrap();
    let dec = AuthenticatedHumanDecision::from_verified_channel(
        "human".into(),
        AuthMethod::IpcSessionSecret,
    )
    .unwrap();
    k.abort_attempt_with_stop_confirmation(&dec, up_att, true, 103)
        .unwrap();
    assert_eq!(k.work_items.get(&up).unwrap().state, WorkState::Cancelled);
    let dw = k.work_items.get(&dn).unwrap();
    assert_eq!(dw.state, WorkState::Cancelled);
    assert_eq!(dw.deferred_phase, Some(DeferredLaunchPhase::Cancelled));
}

#[test]
fn e2_returned_child_releases_lease_for_gc() {
    let (_dir, repo, state) = init_temp_repo();
    let mut k = Kernel::new(
        RepoId(1),
        repo,
        &state,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let wid = k
        .create_work_item(
            "child gc",
            TargetRef("refs/heads/main".into()),
            TrustLevel::HumanAuthored,
            vec![],
            3,
            100,
        )
        .unwrap();
    let parent = k
        .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 101)
        .unwrap();
    k.start_attempt(parent, 102).unwrap();
    k.bind_active_turn(parent, TurnId(1), 5).unwrap();
    let req = SpawnWorkerRequest {
        caller: ActorToolCaller {
            attempt_id: parent,
            attempt_epoch: AttemptEpoch(1),
            turn_id: TurnId(1),
            driver_instance_id: 5,
            call_id: "call-gc-1".into(),
        },
        prompt: "inspect".into(),
        specialist: None,
        persist_bot_proposal: false,
    };
    let out = k.spawn_worker_v3(&req, CapSet::CAP_READ_REPO, 103).unwrap();
    let (child_ws_id, _) = k.start_attempt(out.child_attempt_id, 104).unwrap();
    let body = "child ok";
    let art_ref = ArtifactRef {
        id: ArtifactId("gc-art".into()),
        version: 1,
        content_hash: Sha256::digest(body.as_bytes()).into(),
    };
    k.publish_artifact(
        art_ref.clone(),
        "report",
        Principal::Attempt(out.child_attempt_id),
        vec![],
        body,
        TrustLevel::InternalDerived,
        105,
    )
    .unwrap();
    k.complete_child_attempt(out.child_attempt_id, art_ref, TrustLevel::InternalDerived, 106)
        .unwrap();
    assert_eq!(
        k.attempts.get(&out.child_attempt_id).unwrap().state,
        AttemptState::Returned
    );
    // #18: Returned child's workspace lease was released to Retained so safe_gc_workspace succeeds!
    assert!(k.safe_gc_workspace(child_ws_id, true, 107).is_ok());
}
