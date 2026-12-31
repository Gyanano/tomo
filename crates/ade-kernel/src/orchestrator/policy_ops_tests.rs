//! Integration tests of the policy operations against a real repository, WAL and verifier. They
//! live inside the crate because nothing outside it can report presence, which most standing rules
//! need.

use std::process::Command;
use std::time::Duration;

use ade_harness::LocalTrustedSandbox;
use ade_policy::arbiter::{verify_arbiter_channel, ArbiterChannelRequest};
use ade_policy::{PresenceAttestation, PresenceProvider};
use ade_proto::{ActionPredicate, ArgvTail, DenyReason, RuleActionClass, RuleBots, RuleId, UserId};
use tempfile::TempDir;

use super::*;

pub(super) struct Fixture {
    pub(super) dir: TempDir,
}

pub(super) fn git(dir: &Path, args: &[&str]) -> String {
    let out = ade_proto::os::git().current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

impl Fixture {
    pub(super) fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.name", "t"]);
        git(&repo, &["config", "user.email", "t@local"]);
        std::fs::write(repo.join("app.txt"), "v0\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "init"]);
        Self { dir }
    }

    pub(super) fn repo(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    pub(super) fn open(&self) -> Kernel {
        let state = self.dir.path().join("state");
        Kernel::new(RepoId(1), self.repo(), &state, CloneStrategy::CowLocalNoHardlinks, 16).unwrap()
    }
}

pub(super) fn decide<C: ArbiterCommand>(k: &mut Kernel, payload: &C) -> AuthenticatedHumanDecision<C> {
    let command_id = k.allocate_command_id();
    let request = ArbiterChannelRequest {
        presented_session_token: "s",
        expected_session_token: "s",
        presented_repo_instance: k.repo_instance_id.as_str(),
        presented_mount_generation: k.mount_generation,
        live_repo_instance: k.repo_instance_id.as_str(),
        live_mount_generation: k.mount_generation,
        user: UserId("alice".into()),
        command_id,
    };
    AuthenticatedHumanDecision::from_evidence(verify_arbiter_channel(request, payload).unwrap())
}

/// Like [`decide`], after a completed presence challenge.
pub(super) fn decide_present<C: ArbiterCommand>(
    k: &mut Kernel,
    payload: &C,
) -> AuthenticatedHumanDecision<C> {
    let user = UserId("alice".into());
    let nonce = k.issue_presence_challenge(payload, &user, 1).unwrap();
    let report = PresenceAttestation { provider: PresenceProvider::LocalOs, nonce, cached: false };
    let evidence = k.verify_presence(payload, &user, report, 2).unwrap();
    decide(k, payload).with_presence(evidence).ok().unwrap().into_decision()
}

pub(super) fn work(k: &mut Kernel, target: &str) -> WorkItemId {
    let target = TargetRef(format!("refs/heads/{target}"));
    k.create_work_item("t", target, TrustLevel::HumanAuthored, vec![], 8, 10).unwrap()
}

pub(super) fn running(k: &mut Kernel, wid: WorkItemId) -> AttemptId {
    let aid = k.spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11).unwrap();
    k.start_attempt(aid, 12).unwrap();
    aid
}

pub(super) fn attempt(k: &mut Kernel) -> AttemptId {
    let wid = work(k, "main");
    running(k, wid)
}

pub(super) fn manifest(k: &mut Kernel, aid: AttemptId, class: ActionClass, target: &str) -> ActionManifest {
    ActionManifest {
        request_id: k.next_request_id(),
        attempt_id: aid,
        attempt_epoch: AttemptEpoch(1),
        lease_generation: 1,
        action_class: class,
        exe_path: "tool".into(),
        exe_digest: [0; 32],
        argv: vec![],
        cwd_rel: ".".into(),
        env_hash: [0; 32],
        tree_oid: "live".into(),
        target_resource: target.into(),
        expected_old: None,
        policy_deps: k.action_policy_deps(aid).unwrap(),
        affected_paths: match class {
            ActionClass::WorkspaceFileWrite => vec![target.into()],
            _ => vec![],
        },
        identity: Default::default(),
    }
}

fn terms(k: &Kernel, root: AttemptId, class: ActionClass, pattern: &str) -> arbiter::IssueScopedGrant {
    arbiter::IssueScopedGrant {
        work_item_id: k.attempts[&root].work_item_id,
        root_attempt_id: root,
        action_class: class,
        target_pattern: pattern.into(),
        max_uses: 5,
        expires_at_ms: 60_000,
        taint_ack: false,
    }
}

pub(super) fn issue(k: &mut Kernel, terms: arbiter::IssueScopedGrant) -> Result<GrantId, KernelError> {
    let decision = decide(k, &terms);
    k.issue_scoped_grant(decision, terms, 20)
}

/// Raises a card for a ticket writeback that no grant covers.
pub(super) fn card(k: &mut Kernel, aid: AttemptId) -> RequestId {
    let m = manifest(k, aid, ActionClass::TicketWriteback, "ticket:card/1");
    let request_id = m.request_id;
    assert_eq!(k.request_action(aid, m, 30).unwrap(), None);
    request_id
}

pub(super) fn approve(k: &mut Kernel, aid: AttemptId, request_id: RequestId) -> Result<EffectId, KernelError> {
    let payload = arbiter::ApproveOneShot { attempt_id: aid, request_id, expires_at_ms: 50_000 };
    let decision = decide(k, &payload);
    k.approve_one_shot(decision, aid, request_id, 50_000, 40)
}

fn use_grant(k: &mut Kernel, aid: AttemptId, target: &str) -> Result<Option<EffectId>, KernelError> {
    let m = manifest(k, aid, ActionClass::TicketWriteback, target);
    k.request_action(aid, m, 45)
}

fn amend(
    k: &mut Kernel,
    cap_after: CapSet,
    paths: Option<Vec<String>>,
    branches: Option<Vec<String>>,
) -> Result<u64, KernelError> {
    let terms = arbiter::AmendPolicy {
        expected_revision: k.policy().revision(),
        cap_after_bits: cap_after.0,
        summary: "tighten".into(),
        protected_paths: paths,
        protected_branches: branches,
        auto_continue: None,
        auto_complete_noncode: None,
        auto_merge: None,
    };
    let decision = decide(k, &terms);
    k.amend_policy(decision, terms, 50).map(|(revision, _)| revision)
}

pub(super) fn ticket_predicate(target: &str) -> ActionPredicate {
    ActionPredicate {
        action_class: BTreeSet::from([RuleActionClass::K4]),
        exe_digest: None,
        argv_prefix: vec![],
        argv_tail: ArgvTail::Exact,
        cwd_rel: ".".into(),
        env_policy_digest: [0; 32],
        path_scope: vec![],
        tool_id: None,
        target_pattern: Some(target.into()),
        entry_closure: vec![],
    }
}

/// Creates the next rule on the rules page. It covers `ticket:rule-<id>/*`.
fn create_rule(k: &mut Kernel, rule: RuleId) {
    let terms = arbiter::CreateStandingRule {
        expected_revision: k.policy().revision(),
        predicate: ticket_predicate(&format!("ticket:rule-{}/*", rule.0)),
        bots: RuleBots::One(BotId::unassigned()),
        replaces: None,
    };
    let decision = decide_present(k, &terms);
    assert_eq!(k.create_standing_rule(decision, terms, 15).unwrap(), rule);
}

/// An intent that rests on `rule`.
fn rule_intent(k: &mut Kernel, aid: AttemptId, rule: RuleId) -> EffectId {
    let target = format!("ticket:rule-{}/1", rule.0);
    let m = manifest(k, aid, ActionClass::TicketWriteback, &target);
    let effect = k.request_action(aid, m, 41).unwrap().expect("the rule applies");
    let source = k.wal.load_effect(effect).unwrap().authorization;
    assert!(matches!(source, Some(AuthorizationSource::Rule(r, _)) if r == rule));
    effect
}

pub(super) fn phase(k: &Kernel, effect: EffectId) -> EffectPhase {
    k.wal.get_effect_phase(effect).unwrap()
}

pub(super) fn enforced() -> IsolationCapabilities {
    IsolationCapabilities {
        tier: SandboxTier::NativeLightweight,
        network_denied: true,
        workspace_only_write: true,
        git_dir_readonly: true,
        bot_home_readonly: true,
        ..IsolationCapabilities::tier0_local("test", "")
    }
}

/// W27: 8 parallel attempts each hold a card, a grant and a verified candidate. A rule for a 9th
/// action leaves all 24 objects usable.
#[tokio::test]
async fn w27_an_unrelated_rule_keeps_cards_grants_and_verified_candidates_valid() {
    let fx = Fixture::new();
    for i in 0..8 {
        git(&fx.repo(), &["branch", &format!("int-{i}")]);
    }
    let mut k = fx.open();
    let recipe = VerificationRecipe::new("/bin/sh", vec!["-c".into(), "true".into()], Duration::from_secs(20), None);

    let mut lanes = Vec::new();
    for i in 0..8 {
        let wid = work(&mut k, &format!("int-{i}"));
        // A verifying attempt cannot also wait for a card, so its sibling in the same work item
        // holds the card and the grant.
        let (waiting, verifying) = (running(&mut k, wid), running(&mut k, wid));
        let ws = k.workspaces.path(k.attempts[&verifying].workspace_id.unwrap()).unwrap().to_path_buf();
        std::fs::write(ws.join("feature.txt"), format!("{i}\n")).unwrap();
        assert!(k.commit_working_tree_if_dirty(&ws, "work").unwrap());
        let PrepareVerifyResult::Ready(prepared) =
            k.prepare_candidate_verification(verifying, &recipe, 25).unwrap()
        else {
            panic!("candidate {i} was not ready");
        };
        let verified =
            Kernel::execute_prepared_verification(*prepared, &LocalTrustedSandbox).await.unwrap();
        assert!(verified.1.verified.is_some(), "{}", verified.1.evidence_summary);
        let granted = terms(&k, waiting, ActionClass::TicketWriteback, "ticket:granted/*");
        issue(&mut k, granted).unwrap();
        let request = card(&mut k, waiting);
        lanes.push((waiting, request, verified));
    }

    let ninth = attempt(&mut k);
    let revision = k.policy().revision();
    create_rule(&mut k, RuleId(1));
    assert!(k.policy().revision() > revision);
    let by_rule = rule_intent(&mut k, ninth, RuleId(1));
    k.mark_effect_dispatching(by_rule, ninth, 42).unwrap();

    for (i, (waiting, request, (prepared, result))) in lanes.into_iter().enumerate() {
        let approved = approve(&mut k, waiting, request).unwrap();
        k.mark_effect_dispatching(approved, waiting, 43).unwrap();
        let granted = use_grant(&mut k, waiting, "ticket:granted/1").unwrap().expect("grant applies");
        k.mark_effect_dispatching(granted, waiting, 46).unwrap();
        let step = k
            .finalize_prepared_verification(prepared, result, SandboxTier::LocalTrusted, 47)
            .unwrap();
        assert!(matches!(step, FinalizeVerifyStep::Completed(VerifyOutcome::Passed)), "lane {i}");
        let merged = git(&fx.repo(), &["show", &format!("int-{i}:feature.txt")]);
        assert_eq!(merged, i.to_string());
    }
}

/// W28: revoking a rule cancels exactly the undispatched intents that rest on it.
#[test]
fn w28_revoking_a_rule_cancels_only_its_own_undispatched_intents() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = attempt(&mut k);
    create_rule(&mut k, RuleId(1));
    create_rule(&mut k, RuleId(2));
    let granted = terms(&k, aid, ActionClass::TicketWriteback, "ticket:granted/*");
    issue(&mut k, granted).unwrap();
    let of_grant = use_grant(&mut k, aid, "ticket:granted/1").unwrap().unwrap();
    let dispatched = rule_intent(&mut k, aid, RuleId(1));
    k.mark_effect_dispatching(dispatched, aid, 42).unwrap();
    let doomed = [rule_intent(&mut k, aid, RuleId(1)), rule_intent(&mut k, aid, RuleId(1))];
    let other = rule_intent(&mut k, aid, RuleId(2));
    let bystander = attempt(&mut k);
    let request = card(&mut k, bystander);

    let payload = arbiter::RevokeStandingRule { rule_id: RuleId(1) };
    let decision = decide(&mut k, &payload);
    k.revoke_standing_rule(decision, RuleId(1), 50).unwrap();
    for effect in doomed {
        assert_eq!(phase(&k, effect), EffectPhase::CancelledBeforeDispatch);
        assert!(k.mark_effect_dispatching(effect, aid, 51).is_err());
    }
    let cancellations = k.event_log().iter().filter(|e| {
        matches!(
            e.payload,
            KernelDomainEvent::EffectPhaseChanged { to: EffectPhase::CancelledBeforeDispatch, .. }
        )
    });
    assert_eq!(cancellations.count(), 2);

    // What was dispatched keeps being reconciled; everything else goes on.
    assert_eq!(phase(&k, dispatched), EffectPhase::Dispatching);
    k.finalize_effect(dispatched, aid, EffectPhase::Committed, "ok", 52).unwrap();
    k.mark_effect_dispatching(other, aid, 53).unwrap();
    k.mark_effect_dispatching(of_grant, aid, 54).unwrap();
    approve(&mut k, bystander, request).unwrap();
    let decision = decide(&mut k, &payload);
    assert!(k.revoke_standing_rule(decision, RuleId(1), 55).is_err(), "already revoked");

    // The cancellation is durable, and the log still replays.
    drop(k);
    let k = fx.open();
    assert_eq!(phase(&k, doomed[0]), EffectPhase::CancelledBeforeDispatch);
}

/// W28, second half: tightening `Cap(Host)` or `Protected` ends every dependent object at once.
#[test]
fn tightening_host_or_protected_sections_ends_cards_grants_and_intents() {
    type Tighten = fn(&mut Kernel) -> Result<u64, KernelError>;
    let cases: [(&str, Tighten); 3] = [
        ("host", |k| {
            let cap = k.policy().host_cap().diff(CapSet::CAP_PUSH_NON_PROTECTED);
            amend(k, cap, None, None)
        }),
        ("paths", |k| {
            let cap = k.policy().host_cap();
            amend(k, cap, Some(vec!["ci/check.sh".into()]), None)
        }),
        ("branches", |k| {
            let cap = k.policy().host_cap();
            let mut branches = k.policy().protected_branches().to_vec();
            branches.push("staging".into());
            amend(k, cap, None, Some(branches))
        }),
    ];
    for (name, tighten) in cases {
        let fx = Fixture::new();
        let mut k = fx.open();
        let (aid, waiting) = (attempt(&mut k), attempt(&mut k));
        let granted = terms(&k, aid, ActionClass::TicketWriteback, "ticket:granted/*");
        issue(&mut k, granted).unwrap();
        let intent = use_grant(&mut k, aid, "ticket:granted/1").unwrap().unwrap();
        let request = card(&mut k, waiting);
        let tokens = |k: &Kernel| {
            let issued = |e: &&EventEnvelope| matches!(e.payload, KernelDomainEvent::TokenIssued { .. });
            k.event_log().iter().filter(issued).count()
        };

        let revision = tighten(&mut k).unwrap();
        assert_eq!(phase(&k, intent), EffectPhase::CancelledBeforeDispatch, "{name}");
        // The capability itself is still there; only the card was drawn under another policy.
        assert!(matches!(
            approve(&mut k, waiting, request),
            Err(KernelError::AuthorizationDenied(DenyReason::StalePolicyDeps))
        ));
        assert_eq!(tokens(&k), 0, "{name}: no token may exist");
        assert_eq!(k.attempts[&waiting].state, AttemptState::WaitingHuman);
        assert_eq!(use_grant(&mut k, aid, "ticket:granted/2").unwrap(), None, "{name}");

        // The tightened policy survives a restart.
        let policy = k.policy().clone();
        drop(k);
        let k = fx.open();
        assert_eq!(k.policy().revision(), revision);
        assert_eq!(k.policy().host_cap(), policy.host_cap());
        assert_eq!(k.policy().protected_paths(), policy.protected_paths());
        for branch in policy.protected_branches() {
            assert!(k.policy().protected_branches().contains(branch), "{name}: {branch}");
        }
    }
}

#[test]
fn losing_a_capability_after_the_card_blocks_approval_and_dispatch() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let (waiting, approved) = (attempt(&mut k), attempt(&mut k));
    let request = card(&mut k, waiting);
    let pending = card(&mut k, approved);
    let effect = approve(&mut k, approved, pending).unwrap();
    // A runtime ratchet is no policy section: only re-evaluation notices it.
    for aid in [waiting, approved] {
        k.cap_tree.bot_ratchet(aid, aid, CapSet::CAP_READ_REPO).unwrap();
    }
    assert!(matches!(
        approve(&mut k, waiting, request),
        Err(KernelError::AuthorizationDenied(DenyReason::ExceedsEffectiveCap))
    ));
    assert!(matches!(
        k.mark_effect_dispatching(effect, approved, 60),
        Err(KernelError::CancelledBeforeDispatch(..))
    ));
    assert_eq!(phase(&k, effect), EffectPhase::CancelledBeforeDispatch);
}

#[test]
fn a_denial_is_final_and_raises_no_card() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = attempt(&mut k);
    let open_before = k.open_attention_keys().count();
    let push = ActionClass::NonProtectedBranchPush;
    for (class, target, expected) in [
        (ActionClass::PolicyRelax, "policy", DenyReason::PolicyRelaxation),
        (push, "refs/heads/Main", DenyReason::ProtectedBranchAlias),
    ] {
        let m = manifest(&mut k, aid, class, target);
        let (request_id, digest) = (m.request_id, m.canonical_digest());
        match k.request_action(aid, m, 30) {
            Err(KernelError::AuthorizationDenied(reason)) => assert_eq!(reason, expected),
            other => panic!("expected a denial, got {other:?}"),
        }
        let last = k.event_log().last().unwrap();
        assert_eq!(last.principal, Principal::Kernel);
        assert_eq!(
            last.payload,
            KernelDomainEvent::AuthorizationDenied {
                request_id,
                manifest_digest: digest,
                reason: expected
            }
        );
        assert_eq!(k.attempts[&aid].state, AttemptState::Executing);
        assert!(approve(&mut k, aid, request_id).is_err(), "nothing to approve");
    }
    assert_eq!(k.open_attention_keys().count(), open_before);

    // A branch that merely points to main needs a human like main itself.
    git(&fx.repo(), &["symbolic-ref", "refs/heads/ade/innocent", "refs/heads/main"]);
    let granted = terms(&k, aid, push, "ade/*");
    issue(&mut k, granted).unwrap();
    let m = manifest(&mut k, aid, push, "ade/innocent");
    assert_eq!(k.request_action(aid, m, 31).unwrap(), None);
}

#[test]
fn grants_are_bound_to_tree_mount_trust_and_human_revocation() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let wid = work(&mut k, "main");
    let (aid, sibling, other) = (running(&mut k, wid), running(&mut k, wid), attempt(&mut k));
    let ticket = ActionClass::TicketWriteback;

    let mismatched = arbiter::IssueScopedGrant {
        work_item_id: k.attempts[&other].work_item_id,
        ..terms(&k, aid, ticket, "ticket:x/*")
    };
    assert!(issue(&mut k, mismatched).is_err());
    let granted = terms(&k, aid, ticket, "ticket:x/*");
    let gid = issue(&mut k, granted).unwrap();
    for outsider in [sibling, other] {
        assert_eq!(use_grant(&mut k, outsider, "ticket:x/1").unwrap(), None);
    }

    // The WAL row decides, even if memory still shows uses left.
    let first = use_grant(&mut k, aid, "ticket:x/1").unwrap().unwrap();
    assert_eq!(k.grants[0].remaining_uses, 4);
    let stale = k.grants[0].clone();
    for _ in 0..4 {
        use_grant(&mut k, aid, "ticket:x/1").unwrap().unwrap();
    }
    k.grants[0] = stale;
    assert!(matches!(use_grant(&mut k, aid, "ticket:x/1"), Err(KernelError::Policy(_))));
    assert!(!k.wal.is_halted());

    let again = terms(&k, aid, ticket, "ticket:y/*");
    let second = issue(&mut k, again.clone()).unwrap();
    let undispatched = use_grant(&mut k, aid, "ticket:y/1").unwrap().unwrap();
    let decision = decide(&mut k, &arbiter::RevokeScopedGrant { grant_id: second });
    k.revoke_scoped_grant(decision, second, 50).unwrap();
    assert_eq!(phase(&k, undispatched), EffectPhase::CancelledBeforeDispatch);
    assert_eq!(phase(&k, first), EffectPhase::Intent, "grant {gid:?} is another grant");

    // External content read after the grant was issued ends it, before and after deduction.
    let mut ids = Vec::new();
    for _ in 0..9 {
        ids.push(issue(&mut k, again.clone()).unwrap());
    }
    assert!(matches!(issue(&mut k, again.clone()), Err(KernelError::Policy(_))), "10 per work item");
    let undispatched = use_grant(&mut k, aid, "ticket:y/1").unwrap().unwrap();
    k.fold_execution_trust(aid, TrustLevel::UntrustedExternal, 51).unwrap();
    assert_eq!(
        k.fold_execution_trust(aid, TrustLevel::TrustedKernel, 51).unwrap(),
        TrustLevel::UntrustedExternal,
        "trust never rises"
    );
    assert!(matches!(
        k.mark_effect_dispatching(undispatched, aid, 52),
        Err(KernelError::CancelledBeforeDispatch(..))
    ));
    k.report_isolation(aid, Some(enforced()));
    assert_eq!(use_grant(&mut k, aid, "ticket:y/1").unwrap(), None);

    // Nothing survives a restart, however long the grant was valid.
    drop(k);
    let mut k = fx.open();
    assert_eq!(k.attempts[&aid].execution_trust, TrustLevel::UntrustedExternal);
    assert!(k.grants.iter().all(|g| g.mount_generation != k.mount_generation));
    assert!(k.grants.iter().any(|g| g.revoked_at_ms == Some(50)));
    assert!(matches!(
        k.mark_effect_dispatching(first, aid, 53),
        Err(KernelError::CancelledBeforeDispatch(..))
    ));
}

#[test]
fn an_acknowledged_grant_needs_isolation_at_the_moment_of_use() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = attempt(&mut k);
    let write = ActionClass::WorkspaceFileWrite;
    let plain = terms(&k, aid, write, "src/*");
    issue(&mut k, plain.clone()).unwrap();
    k.fold_execution_trust(aid, TrustLevel::UntrustedExternal, 21).unwrap();
    assert!(issue(&mut k, plain.clone()).is_err(), "taint must be acknowledged");
    k.report_isolation(aid, Some(enforced()));
    let request = |k: &mut Kernel| {
        let m = manifest(k, aid, write, "src/a.rs");
        let request_id = m.request_id;
        let effect = k.request_action(aid, m, 30).unwrap();
        if effect.is_none() {
            // Clear the card so that the next request can be made.
            approve(k, aid, request_id).unwrap();
        }
        effect
    };
    assert_eq!(request(&mut k), None, "taint_ack = false is never deducted by a tainted attempt");

    let mut acknowledged = plain;
    acknowledged.taint_ack = true;
    issue(&mut k, acknowledged).unwrap();
    let effect = request(&mut k).expect("acknowledged and isolated");
    // The sandbox of the next process enforces less: both new uses and the open intent end.
    k.report_isolation(aid, Some(IsolationCapabilities { git_dir_readonly: false, ..enforced() }));
    assert_eq!(k.attempt_isolation(aid).effective_tier(), SandboxTier::LocalTrusted);
    assert!(matches!(
        k.mark_effect_dispatching(effect, aid, 31),
        Err(KernelError::CancelledBeforeDispatch(..))
    ));
    assert_eq!(request(&mut k), None);
    k.report_isolation(aid, None);
    assert_eq!(request(&mut k), None);
}

#[test]
fn a_replaced_executable_is_not_run() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = attempt(&mut k);
    let tool = fx.dir.path().join("tool.sh");
    std::fs::write(&tool, "#!/bin/sh\necho approved\n").unwrap();
    let mut m = manifest(&mut k, aid, ActionClass::TicketWriteback, "ticket:card/1");
    m.exe_digest = Sha256::digest(std::fs::read(&tool).unwrap()).into();
    let request_id = m.request_id;
    k.request_action(aid, m, 30).unwrap();
    let effect = approve(&mut k, aid, request_id).unwrap();
    assert!(k.pin_effect_executable(effect, &tool).is_err(), "not dispatched yet");
    k.mark_effect_dispatching(effect, aid, 41).unwrap();

    let pinned = k.pin_effect_executable(effect, &tool).unwrap();
    std::fs::write(&tool, "#!/bin/sh\necho replaced\n").unwrap();
    let out = Command::new(ade_proto::os::shell()).arg(pinned.path()).output().unwrap();
    assert_eq!(out.stdout, b"approved\n", "the private copy is unaffected");
    assert!(k.pin_effect_executable(effect, &tool).is_err());
}

#[test]
fn target_branches_are_canonical_and_the_default_branch_is_protected() {
    let fx = Fixture::new();
    git(&fx.repo(), &["branch", "ade/feature"]);
    git(&fx.repo(), &["symbolic-ref", "refs/heads/shadow", "refs/heads/main"]);
    let mut k = fx.open();
    let mut create = |target: &str| {
        let target = TargetRef(target.into());
        k.create_work_item("t", target, TrustLevel::HumanAuthored, vec![], 1, 10)
            .map(|wid| k.work_items[&wid].target_ref.0.clone())
    };
    for alias in ["refs/heads/Main", "MAIN", "refs/heads/Master", "refs/heads/ade/Feature"] {
        assert!(create(alias).is_err(), "{alias}");
    }
    assert_eq!(create("refs/heads/shadow").unwrap(), "refs/heads/main");
    assert_eq!(create("refs/heads/ade/feature").unwrap(), "refs/heads/ade/feature");

    let cap = k.policy().host_cap();
    for floor in ["main", "master"] {
        let rest = k.policy().protected_branches().iter().filter(|b| *b != floor).cloned().collect();
        assert!(amend(&mut k, cap, None, Some(rest)).is_err(), "{floor}");
    }

    // The repository switches to a new default branch while an attempt is running.
    let aid = attempt(&mut k);
    git(&fx.repo(), &["checkout", "-q", "-b", "trunk"]);
    k.sync_default_branch();
    assert!(k.policy().protected_branches().iter().any(|b| b == "trunk"));
    let m = manifest(&mut k, aid, ActionClass::NonProtectedBranchPush, "trunk");
    assert_eq!(k.request_action(aid, m, 30).unwrap(), None);
    assert!(k.policy().protected_branches().iter().any(|b| b == "main"));
}

#[test]
fn a_bot_section_only_affects_attempts_of_that_bot() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let (a, b) = (attempt(&mut k), attempt(&mut k));
    let bot = |id: &str| BotId(id.into());
    k.bind_attempt_bots(a, vec![(bot("a"), [1; 32])]).unwrap();
    k.bind_attempt_bots(b, vec![(bot("b"), [2; 32])]).unwrap();
    let (card_a, card_b) = (card(&mut k, a), card(&mut k, b));
    k.sync_bot_permissions(&BTreeMap::from([(bot("a"), [9; 32]), (bot("b"), [2; 32])]));
    assert!(approve(&mut k, a, card_a).is_err());
    approve(&mut k, b, card_b).unwrap();
    // A deleted Bot leaves no computable section, which fails closed.
    k.sync_bot_permissions(&BTreeMap::from([(bot("a"), [9; 32])]));
    assert!(k.action_policy_deps(b).is_err());
}
