use std::collections::BTreeSet;

use ade_policy::{
    arbiter::{self, AuthenticatedHumanDecision, IssueScopedGrant},
    canonical_branch, check_cap_change, evaluate_action, is_protected_branch, is_protected_path,
    normalize_repo_path, AuthorizationDecision, CapSet, CapabilityTree, DepObject,
    EntryBlobs, PolicyChange, PolicyEnvelope, PolicyError, PolicyEvalContext, ScopedGrant,
};
use ade_proto::{
    ActionClass, ActionManifest, AttemptEpoch, AttemptId, AuthMethod, AuthorizationSource, BotId,
    DenyReason, GrantId, IsolationCapabilities, PolicyDeps, Principal, RepoInstanceId, RequestId, SandboxTier, TargetRef,
    TokenId, TrustLevel, WorkItemId,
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
        policy_deps: PolicyDeps { issued_at_rev: 1, deps_digest: [7; 32] },
        affected_paths: affected.into_iter().map(str::to_string).collect(),
        identity: Default::default(),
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

const HOUR_MS: u64 = 3_600_000;

fn isolation(all: bool) -> IsolationCapabilities {
    IsolationCapabilities {
        tier: SandboxTier::NativeLightweight,
        network_denied: all,
        workspace_only_write: all,
        git_dir_readonly: all,
        bot_home_readonly: all,
        ..IsolationCapabilities::tier0_local("test", "")
    }
}

/// State of one root attempt (`AttemptId(1)` in work item 7) with every guard satisfied.
struct World {
    policy: PolicyEnvelope,
    chain: BTreeSet<BotId>,
    isolation: IsolationCapabilities,
    repo: RepoInstanceId,
    bot: BotId,
    blobs: EntryBlobs,
}

impl World {
    fn new() -> Self {
        Self {
            policy: PolicyEnvelope::new(
                CapSet::DEFAULT_LOCAL_SAFE,
                &TargetRef("refs/heads/main".into()),
            ),
            chain: BTreeSet::from([BotId::unassigned()]),
            isolation: isolation(true),
            repo: RepoInstanceId("repo-a".into()),
            bot: BotId::unassigned(),
            blobs: EntryBlobs::new(),
        }
    }

    fn ctx(&self) -> PolicyEvalContext<'_> {
        PolicyEvalContext {
            policy: &self.policy,
            cap_chain: &self.chain,
            root_cap_chain: &self.chain,
            effective_cap: CapSet::DEFAULT_LOCAL_SAFE,
            trust: TrustLevel::HumanAuthored,
            isolation: &self.isolation,
            work_item_id: WorkItemId(7),
            lineage: &[AttemptId(1)],
            work_live: true,
            mount_generation: 3,
            now_ms: 1_000,
            resolved_target: None,
            repo_instance_id: &self.repo,
            bot: &self.bot,
            entry_blobs: &self.blobs,
        }
    }

    fn manifest(&self, class: ActionClass, target: &str, affected: Vec<&str>) -> ActionManifest {
        ActionManifest {
            policy_deps: self.policy.issue_deps(&DepObject::Action, &self.chain).unwrap(),
            ..sample_manifest(class, target, affected)
        }
    }

    fn grant(&self, terms: IssueScopedGrant) -> Result<ScopedGrant, PolicyError> {
        ScopedGrant::issue(GrantId(4), &terms, Principal::Human("alice".into()), &self.ctx())
    }
}

fn terms(action_class: ActionClass, pattern: &str) -> IssueScopedGrant {
    IssueScopedGrant {
        work_item_id: WorkItemId(7),
        root_attempt_id: AttemptId(1),
        action_class,
        target_pattern: pattern.into(),
        max_uses: 2,
        expires_at_ms: 1_000 + HOUR_MS,
        taint_ack: false,
    }
}

#[test]
fn scoped_grant_blocks_forbidden_classes_targets_and_limits() {
    let w = World::new();
    for cls in [
        ActionClass::ProtectedBranchPush,
        ActionClass::PolicyRelax,
        ActionClass::ProtectedPathWrite,
        ActionClass::CredentialOrSandboxWeaken,
        ActionClass::DestructiveDelete,
        ActionClass::UnknownExternalWrite,
    ] {
        assert!(matches!(
            w.grant(terms(cls, "ade/*")),
            Err(PolicyError::ForbiddenForScopedGrant(_))
        ));
    }
    let push = ActionClass::NonProtectedBranchPush;
    for pat in ["", "*", "refs/heads/*", "main", "Main", "m*", "release/v1*", "rel*", "HEAD", "a*b"] {
        assert!(
            matches!(w.grant(terms(push, pat)), Err(PolicyError::ForbiddenGrantTarget(_))),
            "{pat}"
        );
    }
    assert!(w.grant(terms(ActionClass::WorkspaceShell, "cargo *")).is_err());
    assert!(w.grant(terms(ActionClass::WorkspaceShell, "cargo test")).is_ok());

    let limits = |max_uses, lifetime, taint_ack| {
        w.grant(IssueScopedGrant {
            max_uses,
            expires_at_ms: 1_000 + lifetime,
            taint_ack,
            ..terms(ActionClass::Proposal, "rule")
        })
        .is_ok()
    };
    for (uses, lifetime, taint_ack, ok) in [
        (0, 1, false, false),
        (50, 24 * HOUR_MS, false, true),
        (51, 1, false, false),
        (1, 24 * HOUR_MS + 1, false, false),
        (1, 0, false, false),
        (10, HOUR_MS, true, true),
        (11, HOUR_MS, true, false),
        (10, HOUR_MS + 1, true, false),
    ] {
        assert_eq!(limits(uses, lifetime, taint_ack), ok, "{uses} {lifetime} {taint_ack}");
    }
    let past = IssueScopedGrant { expires_at_ms: 0, ..terms(push, "ade/*") };
    assert!(w.grant(past).is_err());
    // K4 is outside what a tainted attempt may ever do through a grant.
    let k4 = IssueScopedGrant { taint_ack: true, ..terms(push, "ade/*") };
    assert!(w.grant(k4).is_err());
}

#[test]
fn every_deduction_guard_is_necessary() {
    let w = World::new();
    let push = ActionClass::NonProtectedBranchPush;
    let grant = w.grant(terms(push, "ade/*")).unwrap();
    let m = w.manifest(push, "refs/heads/ade/t1", vec!["src/lib.rs"]);
    assert_eq!(grant.check(&m, &w.ctx()), Ok(()));

    let child = PolicyEvalContext { lineage: &[AttemptId(2), AttemptId(1)], ..w.ctx() };
    assert_eq!(grant.check(&m, &child), Ok(()), "descendants are in scope");
    for (name, ctx) in [
        ("sibling", PolicyEvalContext { lineage: &[AttemptId(2)], ..w.ctx() }),
        ("other work item", PolicyEvalContext { work_item_id: WorkItemId(8), ..w.ctx() }),
        ("terminal or drifted", PolicyEvalContext { work_live: false, ..w.ctx() }),
        ("remounted", PolicyEvalContext { mount_generation: 4, ..w.ctx() }),
        ("expired", PolicyEvalContext { now_ms: 1_000 + HOUR_MS, ..w.ctx() }),
        ("capability", PolicyEvalContext { effective_cap: CapSet::CAP_READ_REPO, ..w.ctx() }),
        ("tainted", PolicyEvalContext { trust: TrustLevel::UntrustedExternal, ..w.ctx() }),
        ("symbolic main", PolicyEvalContext { resolved_target: Some("main"), ..w.ctx() }),
    ] {
        assert!(grant.check(&m, &ctx).is_err(), "{name}");
    }
    let spent = ScopedGrant { remaining_uses: 0, ..grant.clone() };
    assert!(spent.check(&m, &w.ctx()).is_err());
    let revoked = ScopedGrant { revoked_at_ms: Some(1), ..grant.clone() };
    assert_eq!(revoked.check(&m, &w.ctx()), Err(PolicyError::GrantRevoked));
    let mut other = m.clone();
    other.target_resource = "refs/heads/main".into();
    assert!(grant.check(&other, &w.ctx()).is_err());

    // A tightened host section kills the grant; an unrelated section does not.
    let mut w2 = World::new();
    let auto_continue = Some(true);
    w2.policy = w2.policy.amend(PolicyChange { auto_continue, ..Default::default() }).unwrap();
    assert_eq!(grant.check(&m, &w2.ctx()), Ok(()));
    let host_cap = Some(CapSet::CAP_PUSH_NON_PROTECTED);
    w2.policy = w2.policy.amend(PolicyChange { host_cap, ..Default::default() }).unwrap();
    assert_eq!(grant.check(&m, &w2.ctx()), Err(PolicyError::StalePolicyDeps));
}

#[test]
fn acknowledged_taint_covers_low_classes_only_while_isolation_is_enforced() {
    let mut w = World::new();
    let ack = IssueScopedGrant { taint_ack: true, ..terms(ActionClass::WorkspaceFileWrite, "src/*") };
    let grant = w.grant(ack.clone()).unwrap();
    let plain = w.grant(IssueScopedGrant { taint_ack: false, ..ack }).unwrap();
    let m = w.manifest(ActionClass::WorkspaceFileWrite, "src/a.rs", vec!["src/a.rs"]);
    let tainted = |w: &World, g: &ScopedGrant, m: &ActionManifest| {
        let ctx = PolicyEvalContext { trust: TrustLevel::UntrustedExternal, ..w.ctx() };
        evaluate_action(m, &ctx, std::slice::from_ref(g))
    };
    let allowed = |d: &AuthorizationDecision| matches!(d, AuthorizationDecision::Allow { .. });
    assert!(allowed(&tainted(&w, &grant, &m)));
    assert!(!allowed(&tainted(&w, &plain, &m)), "taint was not acknowledged");
    for paths in [vec!["src/a.rs", "docs/x"], vec![], vec!["/etc/passwd"], vec!["src/../.git/config"]] {
        let mut wide = m.clone();
        wide.affected_paths = paths.iter().map(|p| p.to_string()).collect();
        assert!(!allowed(&tainted(&w, &grant, &wide)), "{paths:?}");
    }

    // Losing any single enforced capability after issue ends the grant, whatever the tier label.
    for missing in 0..4 {
        let mut iso = isolation(true);
        iso.tier = SandboxTier::ContainerOrRemote;
        *[
            &mut iso.network_denied,
            &mut iso.workspace_only_write,
            &mut iso.git_dir_readonly,
            &mut iso.bot_home_readonly,
        ][missing] = false;
        assert_eq!(iso.effective_tier(), SandboxTier::LocalTrusted);
        assert!(!iso.enforced_isolation());
        w.isolation = iso;
        assert!(!allowed(&tainted(&w, &grant, &m)), "capability {missing}");
    }
    let mut label_only = isolation(true);
    label_only.tier = SandboxTier::LocalTrusted;
    assert!(!label_only.enforced_isolation());

    // K1b claims confinement, so even a trusted attempt needs the sandbox to enforce it.
    w.isolation = isolation(true);
    let shell = w.grant(terms(ActionClass::WorkspaceShell, "cargo fmt")).unwrap();
    let m = w.manifest(ActionClass::WorkspaceShell, "cargo fmt", vec![]);
    assert_eq!(shell.check(&m, &w.ctx()), Ok(()));
    w.isolation = isolation(false);
    assert_eq!(shell.check(&m, &w.ctx()), Err(PolicyError::IsolationNotEnforced));
}

#[test]
fn evaluation_is_a_strict_three_way_split() {
    let w = World::new();
    let push = ActionClass::NonProtectedBranchPush;
    let grant = w.grant(terms(push, "ade/*")).unwrap();
    let eval = |m: &ActionManifest, ctx: &PolicyEvalContext<'_>| {
        evaluate_action(m, ctx, std::slice::from_ref(&grant))
    };
    let denied = |m: &ActionManifest, ctx: &PolicyEvalContext<'_>| match eval(m, ctx) {
        AuthorizationDecision::Deny { reason } => reason,
        other => panic!("expected Deny, got {other:?}"),
    };
    let ok = w.manifest(push, "ade/task-1", vec!["src/lib.rs"]);
    assert_eq!(
        eval(&ok, &w.ctx()),
        AuthorizationDecision::Allow {
            source: AuthorizationSource::Grant(GrantId(4)),
            risk: ade_proto::RiskLevel::Medium,
        }
    );

    // Case-insensitive protected path hit overrides the grant.
    let protected = w.manifest(push, "ade/task-1", vec![".GITHUB/Workflows/ci.yml"]);
    match eval(&protected, &w.ctx()) {
        AuthorizationDecision::RequireHumanApproval { protected_paths, .. } => {
            assert_eq!(protected_paths, vec![".GITHUB/Workflows/ci.yml".to_string()]);
        }
        other => panic!("expected RequireHumanApproval, got {other:?}"),
    }
    // No authorization source means a human decides, however low the risk and high the trust.
    let ticket = w.manifest(ActionClass::TicketWriteback, "ticket:local/1", vec![]);
    let main = w.manifest(push, "main", vec![]);
    for m in [&ticket, &main] {
        assert!(matches!(
            eval(m, &w.ctx()),
            AuthorizationDecision::RequireHumanApproval { .. }
        ));
    }

    let weak = PolicyEvalContext { effective_cap: CapSet::CAP_READ_REPO, ..w.ctx() };
    assert_eq!(denied(&ok, &weak), DenyReason::ExceedsEffectiveCap);
    assert_eq!(denied(&protected, &weak), DenyReason::ExceedsEffectiveCap);
    for k9 in [ActionClass::PolicyRelax, ActionClass::CredentialOrSandboxWeaken] {
        let top = PolicyEvalContext { effective_cap: CapSet::TOP, ..w.ctx() };
        assert_eq!(denied(&w.manifest(k9, "x", vec![]), &top), DenyReason::PolicyRelaxation);
    }
    for alias in ["refs/heads/Main", "MASTER", "Release/v1"] {
        assert_eq!(
            denied(&w.manifest(push, alias, vec![]), &w.ctx()),
            DenyReason::ProtectedBranchAlias
        );
    }
    let mut stale = ok.clone();
    stale.policy_deps = PolicyDeps::unknown();
    assert_eq!(denied(&stale, &w.ctx()), DenyReason::StalePolicyDeps);
    let mut foreign = ok.clone();
    foreign.attempt_id = AttemptId(9);
    assert_eq!(denied(&foreign, &w.ctx()), DenyReason::ManifestMismatch);
}

fn approve(
    m: &ActionManifest,
    expires_at_ms: u64,
) -> AuthenticatedHumanDecision<arbiter::ApproveOneShot> {
    let evidence = arbiter::verify_arbiter_channel(
        arbiter::ArbiterChannelRequest {
            presented_session_token: "s",
            expected_session_token: "s",
            presented_repo_instance: "r",
            presented_mount_generation: 1,
            live_repo_instance: "r",
            live_mount_generation: 1,
            user: ade_proto::UserId("alice".into()),
            command_id: 1,
        },
        &arbiter::ApproveOneShot {
            attempt_id: m.attempt_id,
            request_id: m.request_id,
            expires_at_ms,
        },
    )
    .unwrap();
    AuthenticatedHumanDecision::from_evidence(evidence)
}

#[test]
fn approval_of_one_request_cannot_mint_a_token_for_another() {
    let m = sample_manifest(ActionClass::ProtectedPathWrite, "ade/t2", vec![".mcp.json"]);
    let mut other = m.clone();
    other.request_id = ade_proto::RequestId(m.request_id.0 + 1);
    let mint = |manifest: &ActionManifest, expires| {
        arbiter::mint_token(approve(&m, 5000), TokenId(1), manifest, expires).err()
    };
    assert_eq!(mint(&other, 5000), Some(PolicyError::EvidencePayloadMismatch));
    assert_eq!(mint(&m, 9000), Some(PolicyError::EvidencePayloadMismatch));
    assert_eq!(mint(&m, 5000), None);
}

#[test]
fn approval_token_binding_and_amendment_proof() {
    let m = sample_manifest(ActionClass::ProtectedPathWrite, "ade/t2", vec![".mcp.json"]);
    let tok = arbiter::mint_token(approve(&m, 5000), TokenId(99), &m, 5000).unwrap();
    let mut tampered = m.clone();
    tampered.tree_oid = "tampered".to_string();
    assert_eq!(tok.consume(&tampered, 1000), Err(PolicyError::TokenBindingMismatch));

    let tok2 = arbiter::mint_token(approve(&m, 5000), TokenId(100), &m, 5000).unwrap();
    assert_eq!(tok2.consume(&m, 5000), Err(PolicyError::TokenExpired));

    let tok3 = arbiter::mint_token(approve(&m, 5000), TokenId(101), &m, 5000).unwrap();
    let receipt = tok3.consume(&m, 4999).unwrap();
    assert_eq!(receipt.token_id, TokenId(101));

    let (before, after) = (CapSet::CAP_READ_REPO, CapSet::DEFAULT_LOCAL_SAFE);
    let check = |after, auth| check_cap_change(1, 1, before, after, CapSet::HOST_CEILING, auth);
    assert_eq!(check(after, AuthMethod::ChannelSession), Err(PolicyError::PresenceRequired));
    assert_eq!(check(after, AuthMethod::Presence), Ok(after.diff(before)));
    assert_eq!(check(CapSet::BOTTOM, AuthMethod::ChannelSession), Ok(CapSet::BOTTOM));
    assert!(check(CapSet::TOP, AuthMethod::Presence).is_err(), "above the host ceiling");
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
    for p in [".git", ".GIT/config", ".git/hooks/pre-commit", "x/../.git/HEAD"] {
        assert!(is_protected_path(p, &[]), "{p}");
    }
    assert!(!is_protected_path(".gitignore", &[]));
    // The floor holds even if a configured set omits it, and names that are not one plain
    // branch count as protected.
    for b in ["main", "refs/heads/Main", "MASTER", "HEAD", "@", "refs/Heads/main", "heads/main",
        "refs/remotes/origin/x", "ade/x~1", "a..b", "a b", "", "x.lock", "ade/x:main"]
    {
        assert!(is_protected_branch(b, &["develop".to_string()]), "{b:?}");
    }
    assert_eq!(canonical_branch("refs/heads/ade/x").as_deref(), Some("ade/x"));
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
