use std::path::Path;
use std::process::Command;
use std::time::Duration;

use ade_harness::LocalTrustedSandbox;
use ade_kernel::verify::{
    check_auto_merge_anti_tamper, compute_recipe_entry_closure, AutoMergeTamperStatus,
};
use ade_kernel::{
    FinalizeVerifyStep, Kernel, KernelError, PrepareVerifyResult, VerificationRecipe,
};
use ade_policy::arbiter::{
    self, verify_arbiter_channel, ArbiterChannelRequest, AuthenticatedHumanDecision,
};
use ade_policy::presence::{PresenceAttestation, PresenceProvider};
use ade_policy::{CapSet, PolicyError};
use ade_proto::{
    AttemptId, AttemptState, AttentionKind, AutoMergeMode, CompletionKind, DurableMergeIntent,
    KernelDomainEvent, MergeAuthorization, MergeOperationId, RepoId, ReviewRecord, ReviewVerdict,
    TargetRef, TrustLevel, UserId, VerifyOutcome, WorkState,
};
use ade_workspace::{CloneStrategy, PrivateIntegrationRepo};
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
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
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn init_repo_with_int_branch(repo: &Path) -> (String, String) {
    std::fs::create_dir_all(repo).unwrap();
    git(repo, &["init", "-b", "main"]);
    git(repo, &["config", "user.name", "Test"]);
    git(repo, &["config", "user.email", "test@local"]);
    std::fs::write(repo.join("verify.sh"), "#!/bin/sh\necho 'Tests: 5 passed, 5 total'\n").unwrap();
    std::fs::write(repo.join("app.txt"), "base\n").unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "base"]);
    let base_oid = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["branch", "ade/int", &base_oid]);
    let int_oid = git(repo, &["rev-parse", "refs/heads/ade/int"]);
    (base_oid, int_oid)
}

fn human_decision<C: arbiter::ArbiterCommand>(
    k: &mut Kernel,
    payload: &C,
    with_presence: bool,
) -> AuthenticatedHumanDecision<C> {
    let cmd_id = k.allocate_command_id();
    let ev = verify_arbiter_channel(
        ArbiterChannelRequest {
            presented_session_token: "tok",
            expected_session_token: "tok",
            presented_repo_instance: k.repo_instance_id.as_str(),
            presented_mount_generation: k.mount_generation,
            live_repo_instance: k.repo_instance_id.as_str(),
            live_mount_generation: k.mount_generation,
            user: UserId("alice".into()),
            command_id: cmd_id,
        },
        payload,
    )
    .unwrap();
    let dec = AuthenticatedHumanDecision::from_evidence(ev);
    if !with_presence {
        return dec;
    }
    let user = UserId("alice".into());
    let nonce = k.issue_presence_challenge(payload, &user, 1).unwrap();
    let report = PresenceAttestation {
        provider: PresenceProvider::LocalOs,
        nonce,
        cached: false,
    };
    let evidence = k.verify_presence(payload, &user, report, 2).unwrap();
    dec.with_presence(evidence).ok().unwrap().into_decision()
}

fn enable_auto_merge(k: &mut Kernel, patterns: Vec<String>) {
    let terms = arbiter::AmendPolicy {
        expected_revision: k.policy().revision(),
        cap_after_bits: k.policy().host_cap().0,
        summary: "enable auto_merge".into(),
        protected_paths: None,
        protected_branches: None,
        auto_continue: None,
        auto_complete_noncode: None,
        auto_merge: Some(AutoMergeMode::On {
            target_patterns: patterns,
        }),
    };
    let dec = human_decision(k, &terms, true);
    k.amend_policy(dec, terms, 100).unwrap();
}

fn make_verified_candidate(
    k: &mut Kernel,
    target_ref: &str,
    file_name: &str,
    content: &str,
) -> (
    ade_proto::WorkItemId,
    AttemptId,
    ade_kernel::VerifiedCandidate,
    VerificationRecipe,
) {
    let recipe = VerificationRecipe::new(
        "/bin/sh",
        vec!["verify.sh".into()],
        Duration::from_secs(10),
        Some(5),
    );
    let target = TargetRef(target_ref.into());
    let wid = k
        .create_work_item(
            "auto merge item",
            target.clone(),
            TrustLevel::HumanAuthored,
            vec![],
            3,
            200,
        )
        .unwrap();
    k.set_work_item_recipe(wid, recipe.clone()).unwrap();
    let aid = k
        .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 201)
        .unwrap();
    let (_ws_id, ws_path) = k.start_attempt(aid, 202).unwrap();
    let full_path = ws_path.join(file_name);
    if let Some(parent) = full_path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(full_path, content).unwrap();
    let _oid = k.commit_working_tree_if_dirty(&ws_path, "cand").unwrap();
    let prepared = match k.prepare_candidate_verification(aid, &recipe, 204).unwrap() {
        PrepareVerifyResult::Ready(p) => *p,
        PrepareVerifyResult::Blocked(o) => panic!("expected Ready, got Blocked({o:?})"),
    };
    let sandbox = LocalTrustedSandbox;
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (prepared, mut vres) = rt
        .block_on(Kernel::execute_prepared_verification(prepared, &sandbox))
        .unwrap();
    let proof = vres.verified.take().expect("verification should mint VerifiedCandidate");
    // Release the heavy permit cleanly after capturing the unforgeable proof for test assertions.
    k.abort_prepared_verification_on_shutdown(prepared, true, 205)
        .unwrap();
    (wid, aid, proof, recipe)
}

#[test]
fn d03_amend_policy_cannot_remove_main_master_or_default_branch() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let state = tmp.path().join("state");
    init_repo_with_int_branch(&repo);
    let mut k = Kernel::new(RepoId(1), repo, &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();

    for forbidden in [
        vec!["master".into()],
        vec!["main".into()],
        vec!["develop".into()],
    ] {
        let terms = arbiter::AmendPolicy {
            expected_revision: k.policy().revision(),
            cap_after_bits: k.policy().host_cap().0,
            summary: "drop protected branch".into(),
            protected_paths: None,
            protected_branches: Some(forbidden),
            auto_continue: None,
            auto_complete_noncode: None,
            auto_merge: None,
        };
        let dec = human_decision(&mut k, &terms, true);
        assert!(k.amend_policy(dec, terms, 10).is_err());
    }

    // Enabling auto_merge on main or refs/heads/Main MUST be rejected.
    for pat in ["main", "refs/heads/Main", "master"] {
        let terms = arbiter::AmendPolicy {
            expected_revision: k.policy().revision(),
            cap_after_bits: k.policy().host_cap().0,
            summary: "bad auto_merge".into(),
            protected_paths: None,
            protected_branches: None,
            auto_continue: None,
            auto_complete_noncode: None,
            auto_merge: Some(AutoMergeMode::On {
                target_patterns: vec![pat.into()],
            }),
        };
        let dec = human_decision(&mut k, &terms, true);
        assert!(matches!(
            k.amend_policy(dec, terms, 20),
            Err(KernelError::Policy(PolicyError::AutoMergeProtectedBranchDenied(_)))
        ));
    }
}

#[test]
fn w02_auto_merge_and_review_proof_lifecycle_plus_m28_m29_d01_d02_m31() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let state = tmp.path().join("state");
    init_repo_with_int_branch(&repo);
    let mut k = Kernel::new(RepoId(1), repo.clone(), &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    enable_auto_merge(&mut k, vec!["ade/*".into()]);

    let (wid, aid, proof, recipe) =
        make_verified_candidate(&mut k, "refs/heads/ade/int", "app.txt", "updated\n");

    // Verify recipe entry_closure computed cleanly.
    let closure = compute_recipe_entry_closure(
        k.private_integration.path(),
        proof.base_oid(),
        &recipe,
    );
    assert_eq!(closure.as_deref(), Some(["verify.sh".to_string()].as_slice()));

    // Fail-closed anti-tamper: missing min_test_count or missing entry_closure -> Manual(reasons).
    assert!(matches!(
        check_auto_merge_anti_tamper("", &["app.txt".into()], &[], None, Some(5), closure.as_deref()),
        AutoMergeTamperStatus::Manual(_)
    ));
    assert!(matches!(
        check_auto_merge_anti_tamper("", &["app.txt".into()], &[], Some(5), Some(5), None),
        AutoMergeTamperStatus::Manual(_)
    ));
    // D02: touching entry_closure file -> Manual(reasons).
    assert!(matches!(
        check_auto_merge_anti_tamper("", &["verify.sh".into()], &[], Some(5), Some(5), closure.as_deref()),
        AutoMergeTamperStatus::Manual(_)
    ));

    // Allocate reviewer_attempt ID without creating an AttemptRecord.
    let rev_id = k.allocate_reviewer_attempt_id();
    assert!(!k.attempts.contains_key(&rev_id));
    let review = ReviewRecord {
        candidate_oid: proof.head_oid().to_string(),
        tree_oid: proof.tree_oid().to_string(),
        base_oid: proof.base_oid().to_string(),
        policy_deps: *proof.policy_deps(),
        author_attempt_id: aid,
        reviewer_attempt: rev_id,
        reviewer_session_id: "review-sess-1".into(),
        reviewer_family: "gemini".into(),
        verdict: ReviewVerdict::Approved,
        family_evidence: None,
    };

    // Reject self-review (same attempt ID).
    let mut bad_self = review.clone();
    bad_self.reviewer_attempt = aid;
    assert!(k.record_review_with_proof(bad_self, Some("author-sess"), 210).is_err());

    // Reject same session ID.
    assert!(k.record_review_with_proof(review.clone(), Some("review-sess-1"), 211).is_err());

    // Valid review mints unforgeable ReviewProof.
    let review_proof = k
        .record_review_with_proof(review.clone(), Some("author-sess"), 212)
        .unwrap()
        .expect("Approved verdict mints ReviewProof");

    // W02: positive AutoMerge witness succeeds and cleans up refs/tomo/merge-ops/<op>.
    let receipt = k
        .request_auto_merge(
            wid,
            aid,
            proof,
            review_proof,
            Some("claude"),
            &recipe,
            Some(5),
            None,
            220,
        )
        .unwrap();
    assert_eq!(git(&repo, &["rev-parse", "refs/heads/ade/int"]), receipt.new_oid());
    assert_eq!(k.work_items[&wid].winner_attempt_id, Some(aid));
    assert_eq!(k.work_items[&wid].completion_kind, Some(CompletionKind::VerifiedMerge));
    assert_eq!(k.attempts[&aid].state, AttemptState::Integrated);
    assert!(k.open_merge_intents().next().is_none());
    assert!(k.event_log().iter().any(|e| matches!(
        e.payload,
        KernelDomainEvent::MergeReceiptRecorded {
            authorization_source: MergeAuthorization::AutoMerge(_),
            ..
        }
    )));
    // No leftover refs/tomo/merge-ops/* refs.
    assert_eq!(
        PrivateIntegrationRepo::read_merge_op_ref(&repo, 1).unwrap(),
        None
    );

    // Replay preserves max reviewer_attempt ID watermark so next ID > rev_id.
    drop(k);
    let mut reopened =
        Kernel::new(RepoId(1), repo, &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    let next_rev_id = reopened.allocate_reviewer_attempt_id();
    assert!(next_rev_id.0 > rev_id.0);
}

#[test]
fn m28_rebase_invalidates_review_proof_and_m29_policy_drift_rejected_at_cas() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let state = tmp.path().join("state");
    init_repo_with_int_branch(&repo);
    let mut k = Kernel::new(RepoId(1), repo.clone(), &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    enable_auto_merge(&mut k, vec!["ade/*".into()]);

    // M28: ReviewProof bound to stale OID (e.g. after rebase) is rejected.
    let (wid, aid, proof, recipe) =
        make_verified_candidate(&mut k, "refs/heads/ade/int", "app.txt", "rebased-cand\n");
    let rev_id = k.allocate_reviewer_attempt_id();
    let stale_review = ReviewRecord {
        candidate_oid: "000000000000000000000000000000000000dead".into(),
        tree_oid: proof.tree_oid().to_string(),
        base_oid: proof.base_oid().to_string(),
        policy_deps: *proof.policy_deps(),
        author_attempt_id: aid,
        reviewer_attempt: rev_id,
        reviewer_session_id: "rev-stale".into(),
        reviewer_family: "gemini".into(),
        verdict: ReviewVerdict::Approved,
        family_evidence: None,
    };
    let stale_rp = k
        .record_review_with_proof(stale_review, Some("author-s"), 230)
        .unwrap()
        .unwrap();
    assert!(matches!(
        k.request_auto_merge(
            wid,
            aid,
            proof,
            stale_rp,
            Some("claude"),
            &recipe,
            Some(5),
            None,
            231
        ),
        Err(KernelError::VerificationRejected(_))
    ));

    // M29: Turning auto_merge Off or adding protected path after verification rejects at CAS.
    let (wid2, aid2, proof2, recipe2) =
        make_verified_candidate(&mut k, "refs/heads/ade/int", "feature.txt", "ok\n");
    let rev_id2 = k.allocate_reviewer_attempt_id();
    let good_review = ReviewRecord {
        candidate_oid: proof2.head_oid().to_string(),
        tree_oid: proof2.tree_oid().to_string(),
        base_oid: proof2.base_oid().to_string(),
        policy_deps: *proof2.policy_deps(),
        author_attempt_id: aid2,
        reviewer_attempt: rev_id2,
        reviewer_session_id: "rev-2".into(),
        reviewer_family: "gemini".into(),
        verdict: ReviewVerdict::Approved,
        family_evidence: None,
    };
    let rp2 = k
        .record_review_with_proof(good_review, Some("author-s2"), 240)
        .unwrap()
        .unwrap();
    // Simulate recipe drift before CAS.
    let drifted_recipe = recipe2.clone().with_min_test_count(99);
    assert!(matches!(
        k.request_auto_merge(
            wid2,
            aid2,
            proof2,
            rp2,
            Some("claude"),
            &drifted_recipe,
            Some(5),
            None,
            241
        ),
        Err(KernelError::VerificationRejected(_))
    ));
}

#[test]
fn d01_protected_path_hit_and_accumulated_diff_rejected() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let state = tmp.path().join("state");
    init_repo_with_int_branch(&repo);
    let mut k =
        Kernel::new(RepoId(1), repo.clone(), &state, CloneStrategy::CowLocalNoHardlinks, 2)
            .unwrap();
    enable_auto_merge(&mut k, vec!["ade/*".into()]);

    // Default protected path `.github/workflows/ci.yml` is caught by accumulated_protected_hits.
    let base_oid = git(&repo, &["rev-parse", "refs/heads/ade/int"]);
    let ci_oid = {
        git(&repo, &["checkout", "-b", "tmp-ci", "refs/heads/ade/int"]);
        std::fs::create_dir_all(repo.join(".github/workflows")).unwrap();
        std::fs::write(repo.join(".github/workflows/ci.yml"), "name: evil\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "ci"]);
        let c = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "main"]);
        git(&repo, &["branch", "-D", "tmp-ci"]);
        c
    };
    k.private_integration
        .fetch_object_to_ref(&repo, &ci_oid, "refs/ade-test/ci")
        .unwrap();
    let hits = k.accumulated_protected_hits(&base_oid, &ci_oid).unwrap();
    assert_eq!(hits, vec![".github/workflows/ci.yml".to_string()]);

    // D01 + M29: candidate passes verification touching `src/critical.rs`, then `src/critical.rs`
    // is protected via AmendPolicy before AutoMerge CAS -> rejected!
    let (wid, aid, proof, recipe) = make_verified_candidate(
        &mut k,
        "refs/heads/ade/int",
        "src/critical.rs",
        "pub fn auth() {}\n",
    );
    let rev_id = k.allocate_reviewer_attempt_id();
    let review = ReviewRecord {
        candidate_oid: proof.head_oid().to_string(),
        tree_oid: proof.tree_oid().to_string(),
        base_oid: proof.base_oid().to_string(),
        policy_deps: *proof.policy_deps(),
        author_attempt_id: aid,
        reviewer_attempt: rev_id,
        reviewer_session_id: "rev-prot".into(),
        reviewer_family: "gemini".into(),
        verdict: ReviewVerdict::Approved,
        family_evidence: None,
    };
    let rp = k
        .record_review_with_proof(review, Some("author-prot"), 250)
        .unwrap()
        .unwrap();

    // Protect `src/critical.rs` after verification & review (tightening -> no presence needed).
    let protect_terms = arbiter::AmendPolicy {
        expected_revision: k.policy().revision(),
        cap_after_bits: k.policy().host_cap().0,
        summary: "protect critical path".into(),
        protected_paths: Some(vec!["src/critical.rs".into()]),
        protected_branches: None,
        auto_continue: None,
        auto_complete_noncode: None,
        auto_merge: None,
    };
    let protect_dec = human_decision(&mut k, &protect_terms, false);
    k.amend_policy(protect_dec, protect_terms, 250).unwrap();
    assert_eq!(
        k.accumulated_protected_hits(proof.base_oid(), proof.head_oid())
            .unwrap(),
        vec!["src/critical.rs".to_string()]
    );

    assert!(matches!(
        k.request_auto_merge(
            wid,
            aid,
            proof,
            rp,
            Some("claude"),
            &recipe,
            Some(5),
            None,
            251
        ),
        Err(KernelError::VerificationRejected(_))
    ));
}

#[test]
fn refs_heads_main_alias_rejected_and_m31_mismatched_proof_rejected() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let state = tmp.path().join("state");
    init_repo_with_int_branch(&repo);
    let mut k = Kernel::new(RepoId(1), repo.clone(), &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    enable_auto_merge(&mut k, vec!["ade/*".into()]);

    // Case alias refs/heads/Main MUST be rejected by resolve_branch_ref (B20).
    assert!(ade_workspace::resolve_branch_ref(&repo, "refs/heads/Main").is_err());

    let (_wid, _aid, proof, _recipe) =
        make_verified_candidate(&mut k, "refs/heads/ade/int", "x.txt", "alias\n");
    // M31: passing wrong work_item_id/attempt_id to authorize_human_merge is rejected.
    let other_wid = k
        .create_work_item(
            "other",
            TargetRef("refs/heads/ade/int".into()),
            TrustLevel::HumanAuthored,
            vec![],
            1,
            260,
        )
        .unwrap();
    let terms = arbiter::VerifyMerge {
        attempt_id: proof.attempt_id(),
        expected_revision: k.attempts[&proof.attempt_id()].state_revision,
    };
    let dec = human_decision(&mut k, &terms, false);
    assert!(matches!(
        k.authorize_human_merge(dec, terms, other_wid, proof, 261),
        Err(KernelError::VerificationRejected(_))
    ));
}

#[test]
fn merge_crash_recovery_all_four_cases_and_winner_recorded_once() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let state = tmp.path().join("state");
    let (base_oid, _) = init_repo_with_int_branch(&repo);

    // Create candidate commit and descendant commit inside authoritative repo.
    let cand_oid = {
        git(&repo, &["checkout", "-b", "tmp-cand", "refs/heads/ade/int"]);
        std::fs::write(repo.join("cand.txt"), "hello\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "cand"]);
        let c = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "main"]);
        c
    };
    let cand_tree = git(&repo, &["rev-parse", &format!("{cand_oid}^{{tree}}")]);
    let desc_oid = {
        git(&repo, &["checkout", "tmp-cand"]);
        std::fs::write(repo.join("after.txt"), "after\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "after"]);
        let d = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "main"]);
        git(&repo, &["branch", "-D", "tmp-cand"]);
        d
    };

    // Case 1: open intent, NO op_ref, target still at old_oid -> cancelled on mount.
    {
        let mut k =
            Kernel::new(RepoId(1), repo.clone(), &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
        let wid = k
            .create_work_item(
                "case1",
                TargetRef("refs/heads/ade/int".into()),
                TrustLevel::HumanAuthored,
                vec![],
                1,
                10,
            )
            .unwrap();
        let aid = k.spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11).unwrap();
        let deps = k.action_policy_deps(aid).unwrap();
        k.record_merge_intent(
            DurableMergeIntent {
                merge_operation_id: MergeOperationId(10),
                repo_instance_id: k.repo_instance_id.clone(),
                canonical_target_identity: TargetRef("refs/heads/ade/int".into()),
                work_item_id: wid,
                attempt_id: aid,
                attempt_epoch: k.attempts[&aid].epoch,
                old_oid: base_oid.clone(),
                candidate_oid: cand_oid.clone(),
                tree_oid: cand_tree.clone(),
                verification_context_digest: [1; 32],
                review_proof_digest: None,
                authorization_source: MergeAuthorization::Unattributed,
                policy_deps: deps,
            },
            12,
        )
        .unwrap();
    }
    let k1 = Kernel::new(RepoId(1), repo.clone(), &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    assert!(k1.open_merge_intents().next().is_none());
    assert!(k1.event_log().iter().any(|e| matches!(
        e.payload,
        KernelDomainEvent::MergeIntentCancelled {
            merge_operation_id: MergeOperationId(10),
            ..
        }
    )));
    drop(k1);

    // Case 2: open intent + op_ref == candidate_oid + target == candidate_oid -> winner ONCE, op_ref deleted.
    let wid2;
    let aid2;
    {
        let mut k =
            Kernel::new(RepoId(1), repo.clone(), &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
        wid2 = k
            .create_work_item(
                "case2",
                TargetRef("refs/heads/ade/int".into()),
                TrustLevel::HumanAuthored,
                vec![],
                1,
                20,
            )
            .unwrap();
        aid2 = k.spawn_attempt(wid2, None, CapSet::DEFAULT_LOCAL_SAFE, 21).unwrap();
        let deps = k.action_policy_deps(aid2).unwrap();
        k.record_merge_intent(
            DurableMergeIntent {
                merge_operation_id: MergeOperationId(20),
                repo_instance_id: k.repo_instance_id.clone(),
                canonical_target_identity: TargetRef("refs/heads/ade/int".into()),
                work_item_id: wid2,
                attempt_id: aid2,
                attempt_epoch: k.attempts[&aid2].epoch,
                old_oid: base_oid.clone(),
                candidate_oid: cand_oid.clone(),
                tree_oid: cand_tree.clone(),
                verification_context_digest: [2; 32],
                review_proof_digest: None,
                authorization_source: MergeAuthorization::Unattributed,
                policy_deps: deps,
            },
            22,
        )
        .unwrap();
        git(&repo, &["update-ref", "refs/heads/ade/int", &cand_oid]);
        git(&repo, &["update-ref", "refs/tomo/merge-ops/20", &cand_oid]);
    }
    let k2 = Kernel::new(RepoId(1), repo.clone(), &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    assert_eq!(k2.work_items[&wid2].winner_attempt_id, Some(aid2));
    assert_eq!(k2.work_items[&wid2].completion_kind, Some(CompletionKind::VerifiedMerge));
    assert_eq!(k2.attempts[&aid2].state, AttemptState::Integrated);
    assert_eq!(PrivateIntegrationRepo::read_merge_op_ref(&repo, 20).unwrap(), None);
    let win_count = k2
        .event_log()
        .iter()
        .filter(|e| {
            matches!(
                e.payload,
                KernelDomainEvent::WorkStateChanged {
                    to: WorkState::Succeeded,
                    winner_attempt_id: Some(a),
                    ..
                } if a == aid2
            )
        })
        .count();
    assert_eq!(win_count, 1);
    drop(k2);

    // Reopen again -> STILL exactly 1 winner!
    let k2b = Kernel::new(RepoId(1), repo.clone(), &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    let win_count_b = k2b
        .event_log()
        .iter()
        .filter(|e| {
            matches!(
                e.payload,
                KernelDomainEvent::WorkStateChanged {
                    to: WorkState::Succeeded,
                    winner_attempt_id: Some(a),
                    ..
                } if a == aid2
            )
        })
        .count();
    assert_eq!(win_count_b, 1);
    drop(k2b);

    // Case 3: target advanced past candidate_oid WITH matching op_ref -> winner recorded, op_ref deleted.
    let wid3;
    let aid3;
    {
        let mut k =
            Kernel::new(RepoId(1), repo.clone(), &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
        wid3 = k
            .create_work_item(
                "case3",
                TargetRef("refs/heads/ade/int".into()),
                TrustLevel::HumanAuthored,
                vec![],
                1,
                30,
            )
            .unwrap();
        aid3 = k.spawn_attempt(wid3, None, CapSet::DEFAULT_LOCAL_SAFE, 31).unwrap();
        let deps = k.action_policy_deps(aid3).unwrap();
        k.record_merge_intent(
            DurableMergeIntent {
                merge_operation_id: MergeOperationId(30),
                repo_instance_id: k.repo_instance_id.clone(),
                canonical_target_identity: TargetRef("refs/heads/ade/int".into()),
                work_item_id: wid3,
                attempt_id: aid3,
                attempt_epoch: k.attempts[&aid3].epoch,
                old_oid: base_oid.clone(),
                candidate_oid: cand_oid.clone(),
                tree_oid: cand_tree.clone(),
                verification_context_digest: [3; 32],
                review_proof_digest: None,
                authorization_source: MergeAuthorization::Unattributed,
                policy_deps: deps,
            },
            32,
        )
        .unwrap();
        git(&repo, &["update-ref", "refs/heads/ade/int", &desc_oid]);
        git(&repo, &["update-ref", "refs/tomo/merge-ops/30", &cand_oid]);
    }
    let k3 = Kernel::new(RepoId(1), repo.clone(), &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    assert_eq!(k3.work_items[&wid3].winner_attempt_id, Some(aid3));
    assert_eq!(PrivateIntegrationRepo::read_merge_op_ref(&repo, 30).unwrap(), None);
    drop(k3);

    // Case 4: target advanced WITHOUT refs/tomo/merge-ops/<op> -> MergeReconcile attention,
    // blocks adopt_attempt_non_code, NEVER synthesizes Human auth; resolved by human decision.
    let wid4;
    let aid4;
    {
        let mut k =
            Kernel::new(RepoId(1), repo.clone(), &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
        wid4 = k
            .create_work_item(
                "case4",
                TargetRef("refs/heads/ade/int".into()),
                TrustLevel::HumanAuthored,
                vec![],
                1,
                40,
            )
            .unwrap();
        aid4 = k.spawn_attempt(wid4, None, CapSet::DEFAULT_LOCAL_SAFE, 41).unwrap();
        let deps = k.action_policy_deps(aid4).unwrap();
        k.record_merge_intent(
            DurableMergeIntent {
                merge_operation_id: MergeOperationId(40),
                repo_instance_id: k.repo_instance_id.clone(),
                canonical_target_identity: TargetRef("refs/heads/ade/int".into()),
                work_item_id: wid4,
                attempt_id: aid4,
                attempt_epoch: k.attempts[&aid4].epoch,
                old_oid: base_oid,
                candidate_oid: cand_oid,
                tree_oid: cand_tree,
                verification_context_digest: [4; 32],
                review_proof_digest: None,
                authorization_source: MergeAuthorization::Unattributed,
                policy_deps: deps,
            },
            42,
        )
        .unwrap();
        // Target advanced without creating refs/tomo/merge-ops/40!
        git(&repo, &["update-ref", "refs/heads/ade/int", &desc_oid]);
    }
    let mut k4 =
        Kernel::new(RepoId(1), repo.clone(), &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    assert!(k4
        .open_attention_keys()
        .any(|key| key.kind == AttentionKind::MergeReconcile));
    assert!(k4.open_merge_intents().any(|i| i.merge_operation_id == MergeOperationId(40)));
    // Must NEVER fabricate Human auth receipt!
    assert!(!k4.event_log().iter().any(|e| matches!(
        e.payload,
        KernelDomainEvent::MergeReceiptRecorded {
            merge_operation_id: MergeOperationId(40),
            authorization_source: MergeAuthorization::Human { .. },
            ..
        }
    )));

    // Adoption MUST be blocked while merge intent 40 is unresolved.
    let adopt_terms = arbiter::AdoptOption {
        work_item_id: wid4,
        attempt_id: aid4,
    };
    let adopt_dec = human_decision(&mut k4, &adopt_terms, false);
    assert!(k4
        .adopt_attempt_non_code(adopt_dec, aid4, "t", "t", "try adopt", 43)
        .is_err());

    // Human reconciles intent 40 cleanly.
    let resolve_terms = arbiter::ResolveMergeIntent {
        merge_operation_id: MergeOperationId(40),
        mark_committed: false,
        resolution: "external push confirmed".into(),
    };
    let resolve_dec = human_decision(&mut k4, &resolve_terms, false);
    k4.resolve_merge_intent(resolve_dec, resolve_terms, 44).unwrap();
    assert!(k4.open_merge_intents().next().is_none());
    assert!(k4
        .open_attention_keys()
        .all(|key| key.kind != AttentionKind::MergeReconcile));
}

#[test]
fn finalize_prepared_verification_records_unattributed_dual_phase_merge() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let state = tmp.path().join("state");
    init_repo_with_int_branch(&repo);
    let mut k = Kernel::new(RepoId(1), repo.clone(), &state, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    let recipe = VerificationRecipe::new(
        "/bin/sh",
        vec!["verify.sh".into()],
        Duration::from_secs(10),
        Some(5),
    );
    let wid = k
        .create_work_item(
            "unattrib",
            TargetRef("refs/heads/main".into()),
            TrustLevel::HumanAuthored,
            vec![],
            1,
            300,
        )
        .unwrap();
    k.set_work_item_recipe(wid, recipe.clone()).unwrap();
    let aid = k
        .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 301)
        .unwrap();
    let (_ws_id, ws_path) = k.start_attempt(aid, 302).unwrap();
    std::fs::write(ws_path.join("ok.txt"), "ok\n").unwrap();
    k.commit_working_tree_if_dirty(&ws_path, "ok").unwrap();
    let prepared = match k.prepare_candidate_verification(aid, &recipe, 304).unwrap() {
        PrepareVerifyResult::Ready(p) => *p,
        PrepareVerifyResult::Blocked(o) => panic!("{o:?}"),
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (prepared, vres) = rt
        .block_on(Kernel::execute_prepared_verification(
            prepared,
            &LocalTrustedSandbox,
        ))
        .unwrap();
    let step = k
        .finalize_prepared_verification(
            prepared,
            vres,
            ade_proto::SandboxTier::LocalTrusted,
            305,
        )
        .unwrap();
    assert!(matches!(step, FinalizeVerifyStep::Completed(VerifyOutcome::Passed)));
    assert!(k.event_log().iter().any(|e| matches!(
        e.payload,
        KernelDomainEvent::MergeIntentRecorded {
            intent: DurableMergeIntent {
                authorization_source: MergeAuthorization::Unattributed,
                ..
            }
        }
    )));
    assert!(k.event_log().iter().any(|e| matches!(
        e.payload,
        KernelDomainEvent::MergeReceiptRecorded {
            authorization_source: MergeAuthorization::Unattributed,
            ..
        }
    )));
    assert!(k.open_merge_intents().next().is_none());
    let _ = CapSet::CAP_READ_REPO;
}
