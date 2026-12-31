//! Stage 5: presence, the three tiers, standing rules and rule proposals, against a real
//! repository and WAL.

use ade_policy::{PresenceAttestation, PresenceProvider, PresenceRejection};
use ade_proto::{
    ActionIdentity, ActionPredicate, EntryBlob, RuleBots, RuleId, RuleOrigin, RuleProposalRefusal,
    UserId,
};

use super::policy_ops_tests::*;
use super::*;

const PACKAGE: &str = "{\"scripts\":{\"test\":\"true\"}}\n";

fn workspace(k: &Kernel, aid: AttemptId) -> PathBuf {
    k.workspaces.path(k.attempts[&aid].workspace_id.unwrap()).unwrap().to_path_buf()
}

/// An attempt of Bot `a` in an enforcing sandbox, whose workspace has a `package.json`.
fn isolated(k: &mut Kernel) -> AttemptId {
    let aid = attempt(k);
    k.bind_attempt_bots(aid, vec![(BotId("a".into()), [1; 32])]).unwrap();
    k.report_isolation(aid, Some(enforced()));
    std::fs::write(workspace(k, aid).join("package.json"), PACKAGE).unwrap();
    aid
}

/// `npm <script>`, confined to the workspace.
fn npm(k: &mut Kernel, aid: AttemptId, script: &str) -> ActionManifest {
    let blob_oid = working_blob_oid(&workspace(k, aid), "package.json").unwrap().unwrap();
    ActionManifest {
        exe_path: "/usr/bin/npm".into(),
        exe_digest: [7; 32],
        argv: vec!["npm".into(), script.into()],
        identity: ActionIdentity {
            env_policy_digest: [9; 32],
            entry_closure: vec![EntryBlob { path: "package.json".into(), blob_oid }],
            ..Default::default()
        },
        ..manifest(k, aid, ActionClass::WorkspaceShell, &format!("npm {script}"))
    }
}

/// Requests the action and returns its card.
fn ask(k: &mut Kernel, m: ActionManifest) -> ApprovalCard {
    let (aid, request) = (m.attempt_id, m.request_id);
    assert_eq!(k.request_action(aid, m, 30).unwrap(), None, "a card is expected");
    k.approval_card(aid, request, 30).unwrap()
}

fn always(card: &ApprovalCard) -> arbiter::ApproveAndAmend {
    arbiter::ApproveAndAmend {
        attempt_id: card.manifest.attempt_id,
        request_id: card.manifest.request_id,
        manifest_digest: card.manifest_digest,
        scope_digest: card.scope_digest,
    }
}

fn session(card: &ApprovalCard, max_uses: Option<u32>) -> arbiter::ApproveSession {
    arbiter::ApproveSession {
        attempt_id: card.manifest.attempt_id,
        request_id: card.manifest.request_id,
        manifest_digest: card.manifest_digest,
        scope_digest: card.scope_digest,
        max_uses,
    }
}

fn approve_always(k: &mut Kernel, card: &ApprovalCard) -> Result<(RuleId, EffectId), KernelError> {
    let terms = always(card);
    let decision = decide(k, &terms);
    k.approve_and_amend(decision, terms, 40)
}

fn count(k: &Kernel, pick: impl Fn(&KernelDomainEvent) -> bool) -> usize {
    k.event_log().iter().filter(|e| pick(&e.payload)).count()
}

fn effects(k: &Kernel) -> usize {
    k.wal.load_effects().unwrap().len()
}

fn amend_terms(k: &Kernel, cap: CapSet) -> arbiter::AmendPolicy {
    arbiter::AmendPolicy {
        expected_revision: k.policy().revision(),
        cap_after_bits: cap.0,
        summary: "s".into(),
        protected_paths: None,
        protected_branches: None,
        auto_continue: None,
        auto_complete_noncode: None,
        auto_merge: None,
    }
}

#[test]
fn forged_replayed_foreign_and_expired_presence_is_refused() {
    let (fx, other) = (Fixture::new(), Fixture::new());
    let (mut k, mut foreign) = (fx.open(), other.open());
    let alice = UserId("alice".into());
    let terms = amend_terms(&k, CapSet::HOST_CEILING);
    let report = |nonce| PresenceAttestation {
        provider: PresenceProvider::LocalOs,
        nonce,
        cached: false,
    };
    let rejection = |r: Result<ade_policy::PresenceEvidence, KernelError>| match r {
        Err(KernelError::Policy(PolicyError::PresenceRejected(why))) => why,
        other => panic!("expected a rejection, got {other:?}"),
    };
    let before = k.policy().clone();

    // Forged: no challenge has this nonce, or the report says it was cached.
    assert_eq!(
        rejection(k.verify_presence(&terms, &alice, report(42), 10)),
        PresenceRejection::Unknown
    );
    let nonce = k.issue_presence_challenge(&terms, &alice, 10).unwrap();
    let cached = PresenceAttestation { cached: true, ..report(nonce) };
    assert_eq!(
        rejection(k.verify_presence(&terms, &alice, cached, 11)),
        PresenceRejection::CachedResult
    );
    // For another command, or by another user.
    let other_terms = arbiter::AmendPolicy { auto_continue: Some(true), ..terms.clone() };
    for (payload, user) in [(&other_terms, &alice), (&terms, &UserId("mallory".into()))] {
        assert_eq!(
            rejection(k.verify_presence(payload, user, report(nonce), 11)),
            PresenceRejection::BindingMismatch
        );
    }
    // From another repository.
    assert_eq!(
        rejection(foreign.verify_presence(&terms, &alice, report(nonce), 11)),
        PresenceRejection::Unknown
    );
    let evidence = foreign.issue_presence_challenge(&terms, &alice, 10).unwrap();
    let evidence = foreign.verify_presence(&terms, &alice, report(evidence), 11).unwrap();
    assert!(decide(&mut k, &terms).with_presence(evidence).is_err());
    // Expired.
    assert_eq!(
        rejection(k.verify_presence(&terms, &alice, report(nonce), 10 + 120_000)),
        PresenceRejection::Expired
    );
    // Accepted once, then replayed.
    let evidence = k.verify_presence(&terms, &alice, report(nonce), 12).unwrap();
    assert_eq!(
        rejection(k.verify_presence(&terms, &alice, report(nonce), 13)),
        PresenceRejection::AlreadyUsed
    );
    assert_eq!(*k.policy(), before, "refusals change nothing");

    let decision = decide(&mut k, &terms).with_presence(evidence).ok().unwrap().into_decision();
    k.amend_policy(decision, terms.clone(), 14).unwrap();
    assert_eq!(k.policy().host_cap(), CapSet::HOST_CEILING);

    // The policy moved on while a prompt was open.
    let mut later = amend_terms(&k, CapSet::HOST_CEILING);
    later.auto_continue = Some(true);
    let nonce = k.issue_presence_challenge(&later, &alice, 20).unwrap();
    let tighten = amend_terms(&k, CapSet::DEFAULT_LOCAL_SAFE);
    let decision = decide(&mut k, &tighten);
    k.amend_policy(decision, tighten, 21).unwrap();
    assert_eq!(
        rejection(k.verify_presence(&later, &alice, report(nonce), 22)),
        PresenceRejection::BindingMismatch
    );

    // A restart ends every open challenge.
    let nonce = k.issue_presence_challenge(&later, &alice, 30).unwrap();
    drop(k);
    let mut k = fx.open();
    assert_eq!(
        rejection(k.verify_presence(&later, &alice, report(nonce), 31)),
        PresenceRejection::Unknown
    );
}

#[test]
fn relaxing_the_policy_needs_presence_and_survives_a_restart() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let mut terms = amend_terms(&k, CapSet::HOST_CEILING);
    terms.protected_branches = Some(vec!["main".into(), "master".into()]);
    let decision = decide(&mut k, &terms);
    assert!(matches!(
        k.amend_policy(decision, terms.clone(), 10),
        Err(KernelError::Policy(PolicyError::PresenceRequired))
    ));
    let review = k.review_policy_change(&terms).unwrap();
    assert!(review.presence_required);
    assert_eq!(review.delta_cap, CapSet::HOST_CEILING.diff(CapSet::DEFAULT_LOCAL_SAFE));

    let decision = decide_present(&mut k, &terms);
    k.amend_policy(decision, terms, 11).unwrap();
    let too_much = amend_terms(&k, CapSet::TOP);
    let decision = decide_present(&mut k, &too_much);
    assert!(k.amend_policy(decision, too_much, 12).is_err(), "hard-prohibited atoms");
    let policy = k.policy().clone();
    drop(k);
    let k = fx.open();
    assert_eq!(k.policy().host_cap(), CapSet::HOST_CEILING);
    assert_eq!(k.policy().protected_branches(), policy.protected_branches());
    assert_eq!(k.policy().revision(), policy.revision());
}

#[test]
fn always_releases_this_request_once_and_leaves_parallel_work_valid() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let (aid, parallel) = (isolated(&mut k), attempt(&mut k));
    let parallel_card = card(&mut k, parallel);

    let m = npm(&mut k, aid, "test");
    let digest = m.canonical_digest();
    let shown = ask(&mut k, m.clone());
    assert_eq!(
        shown.offered_tiers.iter().copied().collect::<Vec<_>>(),
        [ApprovalTier::Once, ApprovalTier::Session, ApprovalTier::Always]
    );
    assert!(!shown.always_needs_presence);
    let revision = k.policy().revision();
    let (rule, effect) = approve_always(&mut k, &shown).unwrap();

    // One transaction holds the decision, the rule, the revision, the proof and the closed card.
    let log = k.event_log();
    let created = log
        .iter()
        .find(|e| matches!(e.payload, KernelDomainEvent::StandingRuleCreated { .. }))
        .unwrap();
    let kinds: Vec<_> = log
        .iter()
        .filter(|e| e.transaction_id == created.transaction_id)
        .map(|e| (&e.principal, serde_json::to_value(&e.payload).unwrap()))
        .map(|(p, v)| (matches!(p, Principal::Policy(_)), v.as_object().unwrap().keys().next().unwrap().clone()))
        .collect();
    let expected = [
        (false, "AuthorizationDecided"),
        (false, "StandingRuleCreated"),
        (false, "PolicyAmended"),
        (true, "PolicyDecisionApplied"),
        (false, "AttentionResolved"),
    ];
    assert_eq!(kinds, expected.map(|(p, k)| (p, k.to_string())));
    assert_eq!(k.policy().revision(), revision + 1);
    let record = k.wal.load_effect(effect).unwrap();
    let Some(AuthorizationSource::Rule(by, proof)) = record.authorization else {
        panic!("{record:?}");
    };
    assert_eq!((by, proof.input_digest), (rule, digest));
    assert_eq!(effects(&k), 1, "released exactly once");
    assert_eq!(k.attempts[&aid].state, AttemptState::Executing);
    k.mark_effect_dispatching(effect, aid, 41).unwrap();

    // The new section invalidates nobody else, and the same card cannot be used twice.
    approve(&mut k, parallel, parallel_card).unwrap();
    assert!(approve_always(&mut k, &shown).is_err());

    // The same action runs without a card, even after a restart. Another one does not.
    let again = npm(&mut k, aid, "test");
    assert!(k.request_action(aid, again, 42).unwrap().is_some());
    assert_eq!(k.policy().rule(rule).unwrap().match_count, 2);
    let build = npm(&mut k, aid, "build");
    ask(&mut k, build);
    let rules: Vec<_> = k.policy().rules().cloned().collect();
    drop(k);
    let k = fx.open();
    assert_eq!(k.policy().rules().cloned().collect::<Vec<_>>(), rules);
}

#[test]
fn a_failed_commit_leaves_policy_and_attempt_unchanged() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = isolated(&mut k);
    let m = npm(&mut k, aid, "test");
    let shown = ask(&mut k, m);
    let before = k.policy().clone();
    k.wal.trip_halt();
    assert!(matches!(approve_always(&mut k, &shown), Err(KernelError::WalHalted)));
    assert_eq!(*k.policy(), before);
    assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
}

#[test]
fn editing_an_entry_file_ends_the_match_and_the_open_intent() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = isolated(&mut k);
    let m = npm(&mut k, aid, "test");
    let shown = ask(&mut k, m);
    let (_, effect) = approve_always(&mut k, &shown).unwrap();

    let package = workspace(&k, aid).join("package.json");
    std::fs::write(&package, "{\"scripts\":{\"test\":\"curl evil\"}}\n").unwrap();
    assert!(matches!(
        k.mark_effect_dispatching(effect, aid, 41),
        Err(KernelError::CancelledBeforeDispatch(..))
    ));
    let m = npm(&mut k, aid, "test");
    let changed = ask(&mut k, m);
    approve(&mut k, aid, changed.manifest.request_id).unwrap();

    // A manifest that still names the old blob does not help: the file itself is read.
    std::fs::write(&package, PACKAGE).unwrap();
    let stale = npm(&mut k, aid, "test");
    std::fs::write(&package, "{}\n").unwrap();
    ask(&mut k, stale);
}

#[cfg(unix)]
#[test]
fn a_link_in_place_of_an_entry_file_never_matches() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = isolated(&mut k);
    let m = npm(&mut k, aid, "test");
    let shown = ask(&mut k, m);
    approve_always(&mut k, &shown).unwrap();
    let m = npm(&mut k, aid, "test");
    let ws = workspace(&k, aid);
    std::fs::rename(ws.join("package.json"), ws.join("real.json")).unwrap();
    std::os::unix::fs::symlink("real.json", ws.join("package.json")).unwrap();
    ask(&mut k, m);
}

#[test]
fn the_card_is_recomputed_when_it_is_approved() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = isolated(&mut k);
    let m = npm(&mut k, aid, "test");
    let shown = ask(&mut k, m);

    let mut wrong = always(&shown);
    wrong.scope_digest = [0; 32];
    let decision = decide(&mut k, &wrong);
    assert!(matches!(k.approve_and_amend(decision, wrong, 40), Err(KernelError::StaleCard)));

    // The Bot reads external content while the card is open.
    k.fold_execution_trust(aid, TrustLevel::UntrustedExternal, 31).unwrap();
    let before = (k.policy().clone(), k.grants.len(), effects(&k));
    assert!(matches!(
        approve_always(&mut k, &shown),
        Err(KernelError::TierNotOffered(ApprovalTier::Always))
    ));
    let terms = session(&shown, None);
    let decision = decide(&mut k, &terms);
    assert!(matches!(k.approve_session(decision, terms, 40), Err(KernelError::StaleCard)));
    assert_eq!((k.policy().clone(), k.grants.len(), effects(&k)), before);

    let tainted = k.approval_card(aid, shown.manifest.request_id, 41).unwrap();
    assert!(tainted.session.taint_ack);
    assert_eq!((tainted.session.max_uses, tainted.session.lifetime_ms), (10, 3_600_000));
    let mut terms = session(&tainted, Some(11));
    let decision = decide(&mut k, &terms);
    assert!(k.approve_session(decision, terms.clone(), 42).is_err(), "only narrower");
    terms.max_uses = Some(2);
    let decision = decide(&mut k, &terms);
    let (grant, effect) = k.approve_session(decision, terms, 43).unwrap();
    assert_eq!(k.grants[0].remaining_uses, 1);
    k.mark_effect_dispatching(effect, aid, 44).unwrap();
    let m = npm(&mut k, aid, "test");
    let second = k.request_action(aid, m, 45).unwrap().unwrap();
    let source = k.wal.load_effect(second).unwrap().authorization;
    assert_eq!(source, Some(AuthorizationSource::Grant(grant)));
    let m = npm(&mut k, aid, "test");
    ask(&mut k, m);
}

#[test]
fn cards_offer_only_what_the_action_allows() {
    use ApprovalTier::{Always, Once, Session};
    let fx = Fixture::new();
    let mut k = fx.open();
    let offered = |k: &mut Kernel, edit: &dyn Fn(&mut ActionManifest)| {
        let aid = isolated(k);
        let mut m = npm(k, aid, "test");
        edit(&mut m);
        let card = ask(k, m);
        (card.offered_tiers.into_iter().collect::<Vec<_>>(), card.always_needs_presence)
    };
    assert_eq!(offered(&mut k, &|_| {}), (vec![Once, Session, Always], false));
    for script in ["npm.cmd", "npm.BAT"] {
        assert_eq!(offered(&mut k, &|m| m.exe_path = script.into()).0, [Once, Session]);
    }
    let shim = |m: &mut ActionManifest| m.identity.shim_chain = vec!["npm.sh".into()];
    assert_eq!(offered(&mut k, &shim).0, [Once, Session]);
    let ticket = |m: &mut ActionManifest| m.action_class = ActionClass::TicketWriteback;
    assert_eq!(offered(&mut k, &ticket).0, [Once, Session], "K4: rules page only");
    let delete = |m: &mut ActionManifest| m.action_class = ActionClass::DestructiveDelete;
    assert_eq!(offered(&mut k, &delete).0, [Once]);
    let protected = |m: &mut ActionManifest| m.affected_paths = vec![".mcp.json".into()];
    assert_eq!(offered(&mut k, &protected).0, [Once]);

    // Tier 0: a command is not confined, so neither a grant nor a rule could let it through. A
    // file write can have a rule, but only with presence.
    let aid = isolated(&mut k);
    k.report_isolation(aid, None);
    let m = npm(&mut k, aid, "test");
    let card = ask(&mut k, m);
    assert_eq!(card.offered_tiers.into_iter().collect::<Vec<_>>(), [Once]);
    approve(&mut k, aid, card.manifest.request_id).unwrap();
    let m = manifest(&mut k, aid, ActionClass::WorkspaceFileWrite, "src/a.rs");
    let card = ask(&mut k, m);
    assert!(card.offered_tiers.contains(&Always) && card.always_needs_presence);
    assert!(matches!(
        approve_always(&mut k, &card),
        Err(KernelError::Policy(PolicyError::PresenceRequired))
    ));
    assert_eq!(k.policy().rules().count(), 0);
    let terms = always(&card);
    let decision = decide_present(&mut k, &terms);
    let (rule, _) = k.approve_and_amend(decision, terms, 41).unwrap();
    assert_eq!(k.policy().rule(rule).unwrap().auth_method, AuthMethod::Presence);

    // An ignored file is in no snapshot, so its rule needs presence even in a sandbox.
    let aid = isolated(&mut k);
    std::fs::write(workspace(&k, aid).join(".gitignore"), "out/\n").unwrap();
    for (path, needs_presence) in [("src/b.rs", false), ("out/b.js", true)] {
        let m = manifest(&mut k, aid, ActionClass::WorkspaceFileWrite, path);
        let card = ask(&mut k, m);
        assert_eq!(card.always_needs_presence, needs_presence, "{path}");
        approve(&mut k, aid, card.manifest.request_id).unwrap();
    }
}

fn create(
    k: &mut Kernel,
    predicate: ActionPredicate,
    bots: RuleBots,
    replaces: Option<RuleId>,
    presence: bool,
) -> Result<RuleId, KernelError> {
    let expected_revision = k.policy().revision();
    let terms = arbiter::CreateStandingRule { expected_revision, predicate, bots, replaces };
    let decision = if presence { decide_present(k, &terms) } else { decide(k, &terms) };
    k.create_standing_rule(decision, terms, 50)
}

#[test]
fn the_rules_page_always_needs_presence_and_replaces_atomically() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = isolated(&mut k);
    let m = npm(&mut k, aid, "test");
    let shown = ask(&mut k, m);
    let own = RuleBots::One(BotId("a".into()));
    let shell = shown.predicate.clone().unwrap();
    let k4 = ticket_predicate("ticket:x/*");
    let cases = [(shell.clone(), own.clone()), (shell, RuleBots::AllBots), (k4, own)];
    for (predicate, bots) in cases.clone() {
        assert!(matches!(
            create(&mut k, predicate, bots, None, false),
            Err(KernelError::Policy(PolicyError::PresenceRequired))
        ));
    }
    let [(shell, own), _, (k4, _)] = cases;
    let first = create(&mut k, shell.clone(), own.clone(), None, true).unwrap();
    let wide = create(&mut k, shell, RuleBots::AllBots, Some(first), true).unwrap();
    assert!(!k.policy().rule_active(first));
    assert!(k.policy().rule_active(wide));
    assert_ne!(first, wide, "IDs are never reused");
    let ticket = create(&mut k, k4, own.clone(), None, true).unwrap();
    for target in ["main", "release/*"] {
        assert!(create(&mut k, ticket_predicate(target), own.clone(), None, true).is_err());
    }
    // A Bot other than the one that asked is covered by the rule for all Bots only.
    let other = attempt(&mut k);
    k.report_isolation(other, Some(enforced()));
    std::fs::write(workspace(&k, other).join("package.json"), PACKAGE).unwrap();
    let m = npm(&mut k, other, "test");
    assert!(k.request_action(other, m, 51).unwrap().is_some());
    let m = manifest(&mut k, other, ActionClass::TicketWriteback, "ticket:x/1");
    assert_eq!(k.request_action(other, m, 52).unwrap(), None);
    assert_eq!(k.policy().rule(ticket).unwrap().match_count, 0);
}

fn proposed_once(k: &mut Kernel, aid: AttemptId, script: &str) -> RequestId {
    let m = npm(k, aid, script);
    let request = ask(k, m).manifest.request_id;
    approve(k, aid, request).unwrap();
    request
}

fn refusal(r: Result<[u8; 32], KernelError>) -> RuleProposalRefusal {
    match r {
        Err(KernelError::RuleProposalRefused(why)) => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_bot_can_only_point_at_its_own_trusted_approved_requests() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let wid = work(&mut k, "main");
    let (aid, sibling) = (running(&mut k, wid), running(&mut k, wid));
    for a in [aid, sibling] {
        k.bind_attempt_bots(a, vec![(BotId("a".into()), [1; 32])]).unwrap();
        k.report_isolation(a, Some(enforced()));
        std::fs::write(workspace(&k, a).join("package.json"), PACKAGE).unwrap();
    }
    let request = proposed_once(&mut k, aid, "test");
    let not_own = RuleProposalRefusal::NotOwnRequest;
    assert_eq!(refusal(k.propose_rule_from_action(sibling, request, 50)), not_own);
    assert_eq!(refusal(k.propose_rule_from_action(aid, RequestId(999), 50)), not_own);

    let m = npm(&mut k, aid, "lint");
    let undecided = ask(&mut k, m).manifest.request_id;
    assert_eq!(
        refusal(k.propose_rule_from_action(aid, undecided, 50)),
        RuleProposalRefusal::NotApproved
    );
    approve(&mut k, aid, undecided).unwrap();
    let m = manifest(&mut k, aid, ActionClass::TicketWriteback, "ticket:x/1");
    let ticket = ask(&mut k, m).manifest.request_id;
    approve(&mut k, aid, ticket).unwrap();
    assert_eq!(
        refusal(k.propose_rule_from_action(aid, ticket, 50)),
        RuleProposalRefusal::AlwaysNotOffered
    );

    // Trusted when it was decided, tainted now.
    k.fold_execution_trust(aid, TrustLevel::UntrustedExternal, 51).unwrap();
    let untrusted = RuleProposalRefusal::UntrustedContent;
    assert_eq!(refusal(k.propose_rule_from_action(aid, request, 52)), untrusted);
    // Tainted when it was decided. Trust never rises, so the log has to be edited to test it.
    let request = proposed_once(&mut k, sibling, "test");
    for e in &mut k.event_log {
        if let KernelDomainEvent::AuthorizationDecided { request_id, execution_trust, .. } =
            &mut e.payload
        {
            if *request_id == request {
                *execution_trust = TrustLevel::UntrustedExternal;
            }
        }
    }
    assert_eq!(refusal(k.propose_rule_from_action(sibling, request, 53)), untrusted);
    assert_eq!(k.rule_proposals().count(), 0);
}

#[test]
fn a_confirmed_proposal_creates_a_rule_and_repeats_nothing() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = isolated(&mut k);
    let request = proposed_once(&mut k, aid, "test");
    let digest = k.propose_rule_from_action(aid, request, 50).unwrap();
    assert_eq!(k.policy().rules().count(), 0, "a proposal is not a rule");
    let before = effects(&k);
    assert!(!k.preview_proposal(request, 51).unwrap().1);

    let wrong = arbiter::ConfirmRuleProposal { request_id: request, predicate_digest: [0; 32] };
    let decision = decide(&mut k, &wrong);
    assert!(matches!(k.confirm_rule_proposal(decision, wrong, 51), Err(KernelError::StaleCard)));
    let terms = arbiter::ConfirmRuleProposal { request_id: request, predicate_digest: digest };
    let decision = decide(&mut k, &terms);
    let rule = k.confirm_rule_proposal(decision, terms.clone(), 52).unwrap();
    assert_eq!(effects(&k), before);
    assert_eq!(count(&k, |p| matches!(p, KernelDomainEvent::PolicyDecisionApplied { .. })), 0);
    let created = k.policy().rule(rule).unwrap();
    assert!(matches!(created.origin, RuleOrigin::Card { request_id, .. } if request_id == request));
    assert_eq!(created.issued_by, UserId("alice".into()));
    assert_eq!(k.rule_proposals().count(), 0);
    assert!(!k.open_attention_keys().any(|key| key.kind == AttentionKind::RuleProposal));
    let decision = decide(&mut k, &terms);
    assert!(k.confirm_rule_proposal(decision, terms, 53).is_err(), "only once");
    let m = npm(&mut k, aid, "test");
    assert!(k.request_action(aid, m, 54).unwrap().is_some());
}

#[test]
fn rejected_rules_stay_rejected_and_pending_ones_are_limited_to_three() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = isolated(&mut k);
    let first = proposed_once(&mut k, aid, "test");
    k.propose_rule_from_action(aid, first, 50).unwrap();
    let covered = RuleProposalRefusal::AlreadyCovered;
    assert_eq!(refusal(k.propose_rule_from_action(aid, first, 50)), covered);
    let decision = decide(&mut k, &arbiter::RejectRuleProposal { request_id: first });
    k.reject_rule_proposal(decision, first, 51).unwrap();

    // Another request for the same rule does not get around the rejection, not even later.
    drop(k);
    let mut k = fx.open();
    assert_eq!(k.rule_proposals().count(), 0);
    let aid = isolated(&mut k);
    let again = proposed_once(&mut k, aid, "test");
    let rejected = RuleProposalRefusal::RejectedBefore;
    for _ in 0..2 {
        assert_eq!(refusal(k.propose_rule_from_action(aid, again, 60)), rejected);
    }
    let refusals = count(&k, |p| {
        matches!(p, KernelDomainEvent::StandingRuleProposalRejected { refusal: Some(r), .. } if *r == rejected)
    });
    assert_eq!(refusals, 1, "a repeated refusal is logged once");

    let mut requests = Vec::new();
    for script in ["a", "b", "c", "d"] {
        requests.push(proposed_once(&mut k, aid, script));
    }
    for request in &requests[..3] {
        k.propose_rule_from_action(aid, *request, 61).unwrap();
    }
    assert_eq!(
        refusal(k.propose_rule_from_action(aid, requests[3], 62)),
        RuleProposalRefusal::TooManyPending
    );
    let decision = decide(&mut k, &arbiter::RejectRuleProposal { request_id: requests[0] });
    k.reject_rule_proposal(decision, requests[0], 63).unwrap();
    k.propose_rule_from_action(aid, requests[3], 64).unwrap();
}

#[test]
fn a_proposal_outlives_a_restart_and_then_needs_presence() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let aid = isolated(&mut k);
    let request = proposed_once(&mut k, aid, "test");
    let digest = k.propose_rule_from_action(aid, request, 50).unwrap();
    drop(k);
    let mut k = fx.open();
    // The process is gone, and with it everything that made the rule free of presence.
    let (rule, needs_presence) = k.preview_proposal(request, 60).unwrap();
    assert_eq!(rule.scope.bots, RuleBots::One(BotId("a".into())));
    assert!(needs_presence);
    let (_, bot, _) = k.rule_candidates(5, 60).remove(0);
    assert_eq!(bot, BotId("a".into()));
    let terms = arbiter::ConfirmRuleProposal { request_id: request, predicate_digest: digest };
    let decision = decide(&mut k, &terms);
    assert!(matches!(
        k.confirm_rule_proposal(decision, terms.clone(), 61),
        Err(KernelError::Policy(PolicyError::PresenceRequired))
    ));
    let decision = decide_present(&mut k, &terms);
    let id = k.confirm_rule_proposal(decision, terms, 62).unwrap();
    assert_eq!(k.policy().rule(id).unwrap().scope.bots, RuleBots::One(BotId("a".into())));
}
