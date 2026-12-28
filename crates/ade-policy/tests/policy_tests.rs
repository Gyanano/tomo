use ade_policy::{
    arbiter::{self, AuthMethod, AuthenticatedHumanDecision},
    evaluate_action, is_protected_branch, is_protected_path, normalize_repo_path,
    CapSet, CapabilityTree, PolicyAmendmentProof, PolicyError, PolicyEvalContext, ScopedGrant,
};
use ade_proto::{
    ActionClass, ActionManifest, AttemptEpoch, AttemptId, GrantId, Principal, RequestId,
    SandboxTier, TokenId, TrustLevel,
};
use proptest::prelude::*;

fn sample_manifest(class: ActionClass, target: &str, affected: Vec<&str>) -> ActionManifest {
    ActionManifest {
        request_id: RequestId(10),
        attempt_id: AttemptId(1),
        attempt_epoch: AttemptEpoch(1),
        lease_generation: 3,
        action_class: class,
        exe_path: "/usr/bin/git".to_string(),
        exe_digest: [0x11; 32],
        argv: vec!["push".to_string(), "origin".to_string(), target.to_string()],
        cwd_rel: ".".to_string(),
        env_hash: [0x22; 32],
        tree_oid: "abc123tree".to_string(),
        target_resource: target.to_string(),
        expected_old: Some("000000".to_string()),
        policy_revision: 1,
        affected_paths: affected.into_iter().map(str::to_string).collect(),
    }
}

#[test]
fn exhaustive_4096_lattice_triples() {
    let vals: Vec<CapSet> = (0u64..16).map(CapSet).collect();
    for &a in &vals {
        assert!(a.le(a));
        assert_eq!(a.meet(a), a);
        assert_eq!(a.join(a), a);
        assert_eq!(a.meet(CapSet::TOP), a);
        assert_eq!(a.join(CapSet::BOTTOM), a);
        for &b in &vals {
            assert_eq!(a.meet(b), b.meet(a));
            assert_eq!(a.join(b), b.join(a));
            assert_eq!(a.meet(a.join(b)), a);
            assert_eq!(a.join(a.meet(b)), a);
            if a.le(b) && b.le(a) {
                assert_eq!(a, b);
            }
            for &c in &vals {
                assert_eq!(a.meet(b).meet(c), a.meet(b.meet(c)));
                assert_eq!(a.join(b).join(c), a.join(b.join(c)));
                if a.le(b) && b.le(c) {
                    assert!(a.le(c));
                }
            }
        }
    }
}

#[test]
fn exhaustive_1296_parent_child_realtime_meet() {
    let vals: Vec<CapSet> = (0u64..6).map(CapSet).collect();
    let mut naive_violations = 0usize;
    let mut realtime_violations = 0usize;

    for &parent in &vals {
        for &child_local in &vals {
            for &p_limit in &vals {
                for &res in &vals {
                    let cached_child = CapSet::effective_child(child_local, parent, res);
                    let new_parent = parent.ratchet(p_limit);
                    if !cached_child.le(new_parent) {
                        naive_violations += 1;
                    }
                    let real_child = CapSet::effective_child(child_local, new_parent, res);
                    if !real_child.le(new_parent) {
                        realtime_violations += 1;
                    }
                }
            }
        }
    }
    assert!(naive_violations > 0);
    assert_eq!(realtime_violations, 0);
}

#[test]
fn capability_tree_prevents_bot_out_of_subtree_ratchet_dos() {
    let mut tree = CapabilityTree::new(CapSet::DEFAULT_LOCAL_SAFE);
    let root = AttemptId(1);
    let child = AttemptId(2);
    let sibling = AttemptId(3);
    tree.insert_root(root, CapSet::DEFAULT_LOCAL_SAFE);
    tree.insert_child(child, root, CapSet::DEFAULT_LOCAL_SAFE, CapSet::TOP)
        .unwrap();
    tree.insert_root(sibling, CapSet::DEFAULT_LOCAL_SAFE);

    // Child may ratchet self
    let after_self = tree
        .bot_ratchet(child, child, CapSet::CAP_READ_REPO)
        .unwrap();
    assert_eq!(after_self, CapSet::CAP_READ_REPO);

    // Child MUST NOT ratchet parent or sibling
    assert_eq!(
        tree.bot_ratchet(child, root, CapSet::BOTTOM),
        Err(PolicyError::OutOfSubtreeRatchet)
    );
    assert_eq!(
        tree.bot_ratchet(child, sibling, CapSet::BOTTOM),
        Err(PolicyError::OutOfSubtreeRatchet)
    );

    // Root tightening immediately constrains descendant
    let root_limit = CapSet(CapSet::CAP_READ_REPO.0 | CapSet::CAP_WRITE_WORKTREE.0);
    tree.kernel_ratchet(root, root_limit).unwrap();
    let child2 = AttemptId(4);
    tree.insert_child(child2, root, CapSet::TOP, CapSet::TOP)
        .unwrap();
    assert!(tree.effective_cap(child2).unwrap().le(root_limit));
}

#[test]
fn scoped_grant_allows_routine_and_blocks_all_forbidden_classes() {
    let forbidden = [
        ActionClass::ProtectedBranchPush,
        ActionClass::PolicyRelax,
        ActionClass::ProtectedPathWrite,
        ActionClass::CredentialOrSandboxWeaken,
        ActionClass::DestructiveDelete,
        ActionClass::UnknownExternalWrite,
    ];
    for cls in forbidden {
        assert!(matches!(
            ScopedGrant::new(
                GrantId(1),
                cls,
                "ade/*".to_string(),
                5,
                1000,
                1,
                Principal::Human("alice".to_string()),
                &[],
            ),
            Err(PolicyError::ForbiddenForScopedGrant(_))
        ));
    }

    // Wildcard '*' and protected branch patterns are rejected
    assert!(matches!(
        ScopedGrant::new(
            GrantId(2),
            ActionClass::NonProtectedBranchPush,
            "*".to_string(),
            5,
            1000,
            1,
            Principal::Human("alice".to_string()),
            &[],
        ),
        Err(PolicyError::ForbiddenGrantTarget(_))
    ));
    assert!(matches!(
        ScopedGrant::new(
            GrantId(3),
            ActionClass::NonProtectedBranchPush,
            "main".to_string(),
            5,
            1000,
            1,
            Principal::Human("alice".to_string()),
            &[],
        ),
        Err(PolicyError::ForbiddenGrantTarget(_))
    ));

    let mut grant = ScopedGrant::new(
        GrantId(4),
        ActionClass::NonProtectedBranchPush,
        "ade/*".to_string(),
        2,
        10_000,
        1,
        Principal::Human("alice".to_string()),
        &[],
    )
    .unwrap();
    assert_eq!(
        grant.try_deduct(
            ActionClass::NonProtectedBranchPush,
            CapSet::DEFAULT_LOCAL_SAFE,
            "refs/heads/ade/t1",
            1,
            500,
            &[]
        ),
        Ok(GrantId(4))
    );
    assert_eq!(grant.remaining_uses, 1);
    assert!(grant
        .try_deduct(
            ActionClass::NonProtectedBranchPush,
            CapSet::DEFAULT_LOCAL_SAFE,
            "refs/heads/main",
            1,
            500,
            &[]
        )
        .is_err());
    assert_eq!(grant.remaining_uses, 1);
}

#[test]
fn evaluator_blocks_untrusted_tier0_and_protected_paths() {
    let grant = ScopedGrant::new(
        GrantId(10),
        ActionClass::NonProtectedBranchPush,
        "ade/*".to_string(),
        5,
        10_000,
        1,
        Principal::Human("alice".to_string()),
        &[],
    )
    .unwrap();

    // Case-insensitive protected path hit overrides ScopedGrant
    let m_prot = sample_manifest(
        ActionClass::NonProtectedBranchPush,
        "ade/task-1",
        vec![".GITHUB/Workflows/ci.yml"],
    );
    let ctx = PolicyEvalContext {
        effective_cap: CapSet::DEFAULT_LOCAL_SAFE,
        trust: TrustLevel::HumanAuthored,
        sandbox_tier: SandboxTier::NativeLightweight,
        policy_revision: 1,
        now_ms: 100,
        protected_branch_patterns: &[],
        extra_recipe_paths: &[],
        grants: std::slice::from_ref(&grant),
    };
    match evaluate_action(&m_prot, &ctx) {
        ade_policy::AuthorizationDecision::RequireHumanApproval { protected_paths, .. } => {
            assert_eq!(protected_paths, vec![".GITHUB/Workflows/ci.yml".to_string()]);
        }
        other => panic!("expected RequireHumanApproval, got {other:?}"),
    }

    // UntrustedExternal + Tier 0 LocalTrusted must NOT AutoAllow or bypass approval
    let m_ok = sample_manifest(
        ActionClass::TicketWriteback,
        "ticket:local/1",
        vec!["src/lib.rs"],
    );
    let ctx_t0 = PolicyEvalContext {
        trust: TrustLevel::UntrustedExternal,
        sandbox_tier: SandboxTier::LocalTrusted,
        ..ctx.clone()
    };
    assert!(matches!(
        evaluate_action(&m_ok, &ctx_t0),
        ade_policy::AuthorizationDecision::RequireHumanApproval { .. }
    ));

    // Routine NonProtectedBranchPush with ScopedGrant succeeds
    let m_push = sample_manifest(
        ActionClass::NonProtectedBranchPush,
        "ade/task-1",
        vec!["src/lib.rs"],
    );
    assert_eq!(
        evaluate_action(&m_push, &ctx),
        ade_policy::AuthorizationDecision::AuthorizedByScopedGrant {
            grant_id: GrantId(10),
            risk: ade_proto::RiskLevel::Medium,
        }
    );
}

#[test]
fn approval_token_binding_and_amendment_proof() {
    let m = sample_manifest(ActionClass::ProtectedPathWrite, "ade/t2", vec![".mcp.json"]);
    let dec = AuthenticatedHumanDecision::from_verified_channel(
        "alice".to_string(),
        AuthMethod::IpcSessionSecret,
    )
    .unwrap();
    let tok = arbiter::mint_token(&dec, TokenId(99), &m, 5000);
    let mut tampered = m.clone();
    tampered.tree_oid = "tampered".to_string();
    assert_eq!(tok.consume(&tampered, 1000), Err(PolicyError::TokenBindingMismatch));

    let tok2 = arbiter::mint_token(&dec, TokenId(100), &m, 5000);
    assert_eq!(tok2.consume(&m, 5000), Err(PolicyError::TokenExpired));

    let tok3 = arbiter::mint_token(&dec, TokenId(101), &m, 5000);
    let receipt = tok3.consume(&m, 4999).unwrap();
    assert_eq!(receipt.token_id, TokenId(101));

    let proof = PolicyAmendmentProof {
        old_revision: 1,
        cap_before: CapSet::CAP_READ_REPO,
        cap_after: CapSet(CapSet::CAP_READ_REPO.0 | CapSet::CAP_WRITE_WORKTREE.0),
        host_max: CapSet::DEFAULT_LOCAL_SAFE,
        scope_covered: true,
        respects_host_isolation: true,
        os_presence_verified: false,
    };
    assert!(proof.validate(1).is_err());
    let mut ok_proof = proof;
    ok_proof.os_presence_verified = true;
    assert_eq!(ok_proof.validate(1), Ok(CapSet::CAP_WRITE_WORKTREE));
}

#[test]
fn protected_path_and_branch_edge_cases() {
    assert!(is_protected_path(".CLAUDE/settings.json", &[]));
    assert!(is_protected_path(".husky\\pre-commit", &[]));
    assert!(is_protected_path("a/../.mcp.json", &[]));
    assert!(is_protected_path("../../etc/passwd", &[]));
    assert!(is_protected_path("custom/verify.sh", &["custom/verify.sh".to_string()]));
    assert!(!is_protected_path("src/main.rs", &[]));
    assert_eq!(normalize_repo_path("src//./lib.rs").as_deref(), Some("src/lib.rs"));
    assert!(is_protected_branch("refs/heads/main", &[]));
    assert!(is_protected_branch("release/v2", &[]));
    assert!(!is_protected_branch("ade/task-42", &[]));
}

proptest! {
    #[test]
    fn canonical_digest_is_collision_resistant_across_argv_splits(
        a in "[a-zA-Z0-9_/.-]{0,16}",
        b in "[a-zA-Z0-9_/.-]{0,16}",
        c in "[a-zA-Z0-9_/.-]{0,16}",
    ) {
        prop_assume!(!b.is_empty());
        let mut m1 = sample_manifest(ActionClass::TicketWriteback, "t", vec![]);
        m1.argv = vec![format!("{a}{b}"), c.clone()];
        let mut m2 = m1.clone();
        m2.argv = vec![a, format!("{b}{c}")];
        prop_assert_ne!(m1.canonical_digest(), m2.canonical_digest());
    }
}
