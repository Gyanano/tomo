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

#[test]
fn f06_dag_dependents_unblock_on_auto_merge_recovery_and_resolve_intent() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let state = tmp.path().join("state");
    let (base_oid, _) = init_repo_with_int_branch(&repo);

    // (a) Auto-merge unblocks downstream DAG dependent & records actual prev AttemptState (F-19).
    let (wid_a, aid_a, proof_a, recipe_a);
    let dep_a;
    {
        let mut k = Kernel::new(
            RepoId(1),
            repo.clone(),
            &state,
            CloneStrategy::CowLocalNoHardlinks,
            2,
        )
        .unwrap();
        enable_auto_merge(&mut k, vec!["ade/*".into()]);
        (wid_a, aid_a, proof_a, recipe_a) =
            make_verified_candidate(&mut k, "refs/heads/ade/int", "a.txt", "a\n");
        dep_a = k
            .create_work_item(
                "dep after auto-merge",
                TargetRef("refs/heads/ade/int".into()),
                TrustLevel::HumanAuthored,
                vec![wid_a],
                1,
                207,
            )
            .unwrap();
        assert_eq!(k.work_items[&dep_a].state, WorkState::Blocked);
        let prev_state_before_merge = k.attempts[&aid_a].state;

        let rev_id = k.allocate_reviewer_attempt_id();
        let rp = k
            .record_review_with_proof(
                ReviewRecord {
                    candidate_oid: proof_a.head_oid().to_string(),
                    tree_oid: proof_a.tree_oid().to_string(),
                    base_oid: proof_a.base_oid().to_string(),
                    policy_deps: *proof_a.policy_deps(),
                    author_attempt_id: aid_a,
                    reviewer_attempt: rev_id,
                    reviewer_session_id: "rev-f06-a".into(),
                    reviewer_family: "gemini".into(),
                    verdict: ReviewVerdict::Approved,
                    family_evidence: None,
                },
                Some("author-f06-a"),
                208,
            )
            .unwrap()
            .unwrap();
        k.request_auto_merge(
            wid_a,
            aid_a,
            proof_a,
            rp,
            Some("claude"),
            &recipe_a,
            Some(5),
            None,
            209,
        )
        .unwrap();
        assert_eq!(k.work_items[&dep_a].state, WorkState::Runnable);
        let integrated_ev = k
            .event_log()
            .iter()
            .find_map(|e| match e.payload {
                KernelDomainEvent::AttemptStateChanged {
                    from,
                    to: AttemptState::Integrated,
                    ..
                } if e.attempt_id == Some(aid_a) => Some(from),
                _ => None,
            })
            .expect("winner Integrated transition recorded");
        assert_eq!(integrated_ev, prev_state_before_merge);
    }

    // Prepare commits for (b) mount crash recovery and (c) ResolveMergeIntent.
    let cand_b = {
        git(&repo, &["checkout", "-b", "tmp-f06-b", "refs/heads/ade/int"]);
        std::fs::write(repo.join("b.txt"), "b\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "b"]);
        let c = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "main"]);
        c
    };
    let tree_b = git(&repo, &["rev-parse", &format!("{cand_b}^{{tree}}")]);
    let cand_c = {
        git(&repo, &["checkout", "tmp-f06-b"]);
        std::fs::write(repo.join("c.txt"), "c\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "c"]);
        let c = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "main"]);
        git(&repo, &["branch", "-D", "tmp-f06-b"]);
        c
    };
    let tree_c = git(&repo, &["rev-parse", &format!("{cand_c}^{{tree}}")]);

    // (b) Mount crash recovery (Case 2) unblocks downstream DAG dependent, cancels sibling,
    // and sweeps orphan refs (F-13).
    let wid_b;
    let sib_b;
    let dep_b;
    {
        let mut k = Kernel::new(
            RepoId(1),
            repo.clone(),
            &state,
            CloneStrategy::CowLocalNoHardlinks,
            2,
        )
        .unwrap();
        wid_b = k
            .create_work_item(
                "recovery item",
                TargetRef("refs/heads/ade/int".into()),
                TrustLevel::HumanAuthored,
                vec![],
                2,
                300,
            )
            .unwrap();
        let aid_b = k
            .spawn_attempt(wid_b, None, CapSet::DEFAULT_LOCAL_SAFE, 301)
            .unwrap();
        sib_b = k
            .spawn_attempt(wid_b, None, CapSet::DEFAULT_LOCAL_SAFE, 301)
            .unwrap();
        dep_b = k
            .create_work_item(
                "dep after recovery",
                TargetRef("refs/heads/ade/int".into()),
                TrustLevel::HumanAuthored,
                vec![wid_b],
                1,
                302,
            )
            .unwrap();
        let deps = k.action_policy_deps(aid_b).unwrap();
        k.record_merge_intent(
            DurableMergeIntent {
                merge_operation_id: MergeOperationId(500),
                repo_instance_id: k.repo_instance_id.clone(),
                canonical_target_identity: TargetRef("refs/heads/ade/int".into()),
                work_item_id: wid_b,
                attempt_id: aid_b,
                attempt_epoch: k.attempts[&aid_b].epoch,
                old_oid: base_oid.clone(),
                candidate_oid: cand_b.clone(),
                tree_oid: tree_b,
                verification_context_digest: [5; 32],
                review_proof_digest: None,
                authorization_source: MergeAuthorization::Unattributed,
                policy_deps: deps,
            },
            303,
        )
        .unwrap();
        git(&repo, &["update-ref", "refs/heads/ade/int", &cand_b]);
        git(&repo, &["update-ref", "refs/tomo/merge-ops/500", &cand_b]);
        // Orphan marker ref with no open intent -> must be swept by reconcile_merge_intents.
        git(&repo, &["update-ref", "refs/tomo/merge-ops/999", &cand_b]);
    }
    let k_rec = Kernel::new(
        RepoId(1),
        repo.clone(),
        &state,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    assert_eq!(k_rec.work_items[&wid_b].state, WorkState::Succeeded);
    assert_eq!(k_rec.attempts[&sib_b].state, AttemptState::Cancelled);
    assert_eq!(k_rec.work_items[&dep_b].state, WorkState::Runnable);
    assert_eq!(
        PrivateIntegrationRepo::read_merge_op_ref(&repo, 500).unwrap(),
        None
    );
    assert_eq!(
        PrivateIntegrationRepo::read_merge_op_ref(&repo, 999).unwrap(),
        None
    );
    drop(k_rec);

    // (c) ResolveMergeIntent (mark_committed = true) unblocks downstream DAG dependent.
    let wid_c;
    let dep_c;
    {
        let mut k = Kernel::new(
            RepoId(1),
            repo.clone(),
            &state,
            CloneStrategy::CowLocalNoHardlinks,
            2,
        )
        .unwrap();
        wid_c = k
            .create_work_item(
                "resolve item",
                TargetRef("refs/heads/ade/int".into()),
                TrustLevel::HumanAuthored,
                vec![],
                1,
                400,
            )
            .unwrap();
        let aid_c = k
            .spawn_attempt(wid_c, None, CapSet::DEFAULT_LOCAL_SAFE, 401)
            .unwrap();
        dep_c = k
            .create_work_item(
                "dep after resolve",
                TargetRef("refs/heads/ade/int".into()),
                TrustLevel::HumanAuthored,
                vec![wid_c],
                1,
                402,
            )
            .unwrap();
        let deps = k.action_policy_deps(aid_c).unwrap();
        k.record_merge_intent(
            DurableMergeIntent {
                merge_operation_id: MergeOperationId(600),
                repo_instance_id: k.repo_instance_id.clone(),
                canonical_target_identity: TargetRef("refs/heads/ade/int".into()),
                work_item_id: wid_c,
                attempt_id: aid_c,
                attempt_epoch: k.attempts[&aid_c].epoch,
                old_oid: cand_b,
                candidate_oid: cand_c.clone(),
                tree_oid: tree_c,
                verification_context_digest: [6; 32],
                review_proof_digest: None,
                authorization_source: MergeAuthorization::Unattributed,
                policy_deps: deps,
            },
            403,
        )
        .unwrap();
        // Advance target WITHOUT marker ref -> ambiguous Case 4.
        git(&repo, &["update-ref", "refs/heads/ade/int", &cand_c]);
    }
    let mut k_res = Kernel::new(
        RepoId(1),
        repo.clone(),
        &state,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    assert_eq!(k_res.work_items[&dep_c].state, WorkState::Blocked);
    let resolve_terms = arbiter::ResolveMergeIntent {
        merge_operation_id: MergeOperationId(600),
        mark_committed: true,
        resolution: "verified landed".into(),
    };
    let resolve_dec = human_decision(&mut k_res, &resolve_terms, false);
    k_res
        .resolve_merge_intent(resolve_dec, resolve_terms, 404)
        .unwrap();
    assert_eq!(k_res.work_items[&wid_c].state, WorkState::Succeeded);
    assert_eq!(k_res.work_items[&dep_c].state, WorkState::Runnable);
}

#[test]
fn f07_auto_merge_catches_candidate_tampering_with_npm_referenced_test_script() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let state = tmp.path().join("state");
    std::fs::create_dir_all(repo.join("scripts")).unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.name", "Test"]);
    git(&repo, &["config", "user.email", "test@local"]);
    std::fs::write(
        repo.join("scripts/test.js"),
        "console.log('Tests: 5 passed, 5 total');\n",
    )
    .unwrap();
    std::fs::write(
        repo.join("package.json"),
        r#"{"name":"demo","scripts":{"test":"node scripts/test.js","dyn":"node -e \"console.log(1)\""}}"#,
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "base"]);
    let base_oid = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["branch", "ade/int", &base_oid]);

    let mut k = Kernel::new(
        RepoId(1),
        repo,
        &state,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    enable_auto_merge(&mut k, vec!["ade/*".into()]);

    // Unresolvable dynamic script must fail closed (None).
    let dyn_recipe = VerificationRecipe::new(
        "npm",
        vec!["run".into(), "dyn".into()],
        Duration::from_secs(60),
        Some(5),
    );
    assert_eq!(
        compute_recipe_entry_closure(k.private_integration.path(), &base_oid, &dyn_recipe),
        None
    );

    let recipe = VerificationRecipe::new(
        "npm",
        vec!["test".into()],
        Duration::from_secs(60),
        Some(5),
    );
    let wid = k
        .create_work_item(
            "tamper script",
            TargetRef("refs/heads/ade/int".into()),
            TrustLevel::HumanAuthored,
            vec![],
            1,
            500,
        )
        .unwrap();
    k.set_work_item_recipe(wid, recipe.clone()).unwrap();
    let aid = k
        .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 501)
        .unwrap();
    let (_ws_id, ws_path) = k.start_attempt(aid, 502).unwrap();
    // Candidate edits scripts/test.js to spoof passing output!
    std::fs::write(
        ws_path.join("scripts/test.js"),
        "console.log('Tests: 99 passed, 99 total');\n",
    )
    .unwrap();
    k.commit_working_tree_if_dirty(&ws_path, "spoof test script")
        .unwrap();

    let prepared = match k.prepare_candidate_verification(aid, &recipe, 503).unwrap() {
        PrepareVerifyResult::Ready(p) => *p,
        PrepareVerifyResult::Blocked(o) => panic!("expected Ready, got Blocked({o:?})"),
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (prepared, mut vres) = rt
        .block_on(Kernel::execute_prepared_verification(
            prepared,
            &LocalTrustedSandbox,
        ))
        .unwrap();
    let proof = vres
        .verified
        .take()
        .unwrap_or_else(|| panic!("spoofed script passes execution before entry_closure gate: {:?} {}", vres.outcome, vres.evidence_summary));
    k.abort_prepared_verification_on_shutdown(prepared, true, 504)
        .unwrap();

    let rev_id = k.allocate_reviewer_attempt_id();
    let rp = k
        .record_review_with_proof(
            ReviewRecord {
                candidate_oid: proof.head_oid().to_string(),
                tree_oid: proof.tree_oid().to_string(),
                base_oid: proof.base_oid().to_string(),
                policy_deps: *proof.policy_deps(),
                author_attempt_id: aid,
                reviewer_attempt: rev_id,
                reviewer_session_id: "rev-f07".into(),
                reviewer_family: "gemini".into(),
                verdict: ReviewVerdict::Approved,
                family_evidence: None,
            },
            Some("author-f07"),
            505,
        )
        .unwrap()
        .unwrap();

    let err = match k.request_auto_merge(
        wid,
        aid,
        proof,
        rp,
        Some("claude"),
        &recipe,
        Some(99),
        None,
        506,
    ) {
        Ok(_) => panic!("modifying scripts/test.js must be rejected by entry_closure anti-tamper"),
        Err(e) => e,
    };
    assert!(
        err.to_string().contains("scripts/test.js"),
        "expected scripts/test.js tamper reason, got: {err}"
    );
}
