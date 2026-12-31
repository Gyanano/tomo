//! Stage 4 (`docs/ade-spec.md` v2.2 B03, B05, B10, B15, B39, T5.2, T6.3 g): interruptions, resume
//! fences and the preserved workspace, against a real repository and WAL. W31 needs a policy
//! switch that nothing outside the kernel can set, so it lives in
//! `src/orchestrator/interruption_ops_tests.rs`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use ade_kernel::orchestrator::{
    InterruptOutcome, InterruptionCause, InterruptionTarget, Kernel, NewWorkItem, ResumeNote,
    ResumeRequester,
};
use ade_kernel::{EffectRecord, KernelError, TurnUsage};
use ade_policy::arbiter::{
    AbandonInterrupted, AcceptDispatchPlan, DecisionAuthority, MessageBot, ResumeInterrupted,
};
use ade_policy::{CapSet, MAX_RESUMES};
use ade_proto::{
    ActionClass, ActorToolCaller, ArtifactId, ArtifactRef, AttemptEpoch, AttemptId, AttemptState,
    AttentionKind,
    AuthorizationSource, BotId, DispatchOrigin, EffectId, EffectPhase, InterruptionReason,
    KernelDomainEvent, Principal, RepoId, ResumeAuthority, ResumeRejection, RootBudget, TargetRef,
    TokenId, TrustLevel, TurnId, WaitReason, WorkItemId, WorkState, WorkspaceState,
};
use ade_workspace::CloneStrategy;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

mod common;
use common::{decide, human_abort, human_followup};

const SEC: u64 = 1_000;

struct Fixture {
    dir: TempDir,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

impl Fixture {
    fn new() -> Self {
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

    fn open(&self) -> Kernel {
        let state = self.dir.path().join("state");
        Kernel::new(
            RepoId(1),
            self.dir.path().join("repo"),
            &state,
            CloneStrategy::CowLocalNoHardlinks,
            16,
        )
        .unwrap()
    }
}

fn main_ref() -> TargetRef {
    TargetRef("refs/heads/main".into())
}

fn running(k: &mut Kernel) -> (AttemptId, PathBuf) {
    let wid = k
        .create_work_item("t", main_ref(), TrustLevel::HumanAuthored, vec![], 8, 10)
        .unwrap();
    start(k, wid)
}

fn start(k: &mut Kernel, wid: WorkItemId) -> (AttemptId, PathBuf) {
    let aid = k.spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11).unwrap();
    let (_, path) = k.start_attempt(aid, 12).unwrap();
    (aid, path)
}

fn exited(code: i32) -> InterruptionCause {
    InterruptionCause {
        reason: InterruptionReason::DriverExited,
        exit_status: Some(code),
        retry_after_ms: None,
        raw_cause: "upstream said: secret-looking noise".into(),
    }
}

fn interrupt(k: &mut Kernel, aid: AttemptId, now: u64) -> InterruptionTarget {
    let out = k.interrupt_attempt(aid, exited(1), None, true, now).unwrap();
    assert!(matches!(out, InterruptOutcome::Interrupted(_)));
    target(k, aid)
}

fn target(k: &Kernel, aid: AttemptId) -> InterruptionTarget {
    let f = k.current_interruption(aid).unwrap();
    InterruptionTarget {
        attempt_id: aid,
        interruption_id: f.interruption_id,
        attempt_epoch: f.attempt_epoch,
    }
}

fn by_human(k: &mut Kernel, t: InterruptionTarget) -> ResumeRequester<ResumeInterrupted> {
    ResumeRequester::Human(decide(
        k,
        &ResumeInterrupted {
            attempt_id: t.attempt_id,
            interruption_id: t.interruption_id,
            attempt_epoch: t.attempt_epoch,
            instruction: None,
        },
    ))
}

/// Requester for a running attempt, bound to its live turn like a bridge session.
fn as_attempt<C: ade_policy::arbiter::ArbiterCommand>(
    k: &mut Kernel,
    aid: AttemptId,
    bot: Option<&str>,
) -> ResumeRequester<C> {
    let turn = TurnId(u64::from(k.attempts[&aid].turns_used));
    k.bind_active_turn(aid, turn, 7).unwrap();
    ResumeRequester::OwnerAttempt {
        caller: ActorToolCaller {
            attempt_id: aid,
            attempt_epoch: k.attempts[&aid].epoch,
            turn_id: turn,
            driver_instance_id: 7,
            call_id: "c".into(),
        },
        bot: bot.map(|b| BotId(b.into())),
    }
}

fn as_messaged_bot(k: &mut Kernel, bot: &str) -> ResumeRequester<ResumeInterrupted> {
    let message = MessageBot {
        bot_id: BotId(bot.into()),
        message_digest: [4; 32],
    };
    ResumeRequester::OwnerMessage {
        decision: decide(k, &message),
        message,
    }
}

fn return_child(k: &mut Kernel, child: AttemptId, now: u64) {
    let content = format!("report {}", child.0);
    let art = ArtifactRef {
        id: ArtifactId(format!("r{}", child.0)),
        version: 1,
        content_hash: Sha256::digest(content.as_bytes()).into(),
    };
    k.publish_artifact(
        art.clone(),
        "report",
        Principal::Attempt(child),
        vec![],
        &content,
        TrustLevel::InternalDerived,
        now,
    )
    .unwrap();
    k.complete_child_attempt(child, art, TrustLevel::InternalDerived, now).unwrap();
}

/// Work item dispatched by `owner` through an accepted plan.
fn dispatched(k: &mut Kernel, owner: &str) -> WorkItemId {
    let digest = [5; 32];
    let command = decide(k, &AcceptDispatchPlan { plan_digest: digest });
    let command_id = command.command_id();
    let plan_id = k
        .accept_dispatch_plan(DecisionAuthority::Human(command), digest, 5)
        .unwrap();
    k.create_root_work_item(
        NewWorkItem {
            title: "dispatched".into(),
            target_ref: main_ref(),
            declared_trust: TrustLevel::HumanAuthored,
            dependencies: vec![],
            budget: k.plan_share(plan_id, 2, 4).unwrap(),
            plan_id: Some(plan_id),
            dispatch_origin: Some(DispatchOrigin {
                plan_id,
                owner_bot_id: BotId(owner.into()),
                owner_work_item_id: None,
                origin_command_id: command_id,
                plan_digest: digest,
            }),
            deferred_launch: None,
        },
        10,
    )
    .unwrap()
}

fn assert_rejected<T: std::fmt::Debug>(
    k: &Kernel,
    res: Result<T, KernelError>,
    want: ResumeRejection,
) {
    assert!(
        matches!(&res, Err(KernelError::ResumeRejected(r)) if *r == want),
        "{res:?}, expected {want:?}"
    );
    let last = k.event_log().last().unwrap();
    assert_eq!(last.principal, Principal::Kernel);
    assert!(
        matches!(&last.payload, KernelDomainEvent::ResumeRejected { reason, .. } if *reason == want)
    );
}

fn state(k: &Kernel, aid: AttemptId) -> AttemptState {
    k.attempts[&aid].state
}

#[test]
fn w29_parent_wakes_with_facts_and_resumes_two_children() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let (parent, _) = running(&mut k);
    let kids: Vec<AttemptId> = (0..3)
        .map(|i| {
            let c = k
                .spawn_child_attempt(parent, CapSet::DEFAULT_LOCAL_SAFE, 20 + i)
                .unwrap();
            k.start_attempt(c, 30 + i).unwrap();
            c
        })
        .collect();

    interrupt(&mut k, kids[0], 100);
    assert!(k.resume_parent_from_children(parent, 101).is_err(), "two children still run");
    interrupt(&mut k, kids[1], 102);
    assert_eq!(state(&k, kids[2]), AttemptState::Executing);
    return_child(&mut k, kids[2], 103);

    let digest = k.resume_parent_from_children(parent, 104).unwrap();
    assert_eq!(state(&k, parent), AttemptState::Executing);
    let facts: Vec<_> = digest.children.iter().filter_map(|c| c.interruption.as_ref()).collect();
    assert_eq!(facts.iter().map(|f| f.attempt_id).collect::<Vec<_>>(), kids[..2]);
    assert_eq!(facts[0].observed.exit_status, Some(1));

    // The parent decides during its own turn; its state does not change by resuming a child.
    let later = 104 + 31 * SEC;
    for c in &kids[..2] {
        let t = target(&k, *c);
        let who = as_attempt(&mut k, parent, None);
        k.resume_interrupted(who, t, None, later).unwrap();
        assert_eq!(state(&k, *c), AttemptState::Executing);
        assert_eq!(state(&k, parent), AttemptState::Executing);
    }
    let resumed: Vec<_> = k
        .event_log()
        .iter()
        .filter(|e| matches!(&e.payload, KernelDomainEvent::AttemptResumed {
            authority: ResumeAuthority::Owner { attempt_id, .. }, ..
        } if *attempt_id == Some(parent)))
        .collect();
    assert_eq!(resumed.len(), 2);
    assert!(resumed.iter().all(|e| matches!(e.principal, Principal::Policy(_))));

    assert!(k.yield_to_resumed_children(parent, later + 1).unwrap());
    assert_eq!(state(&k, parent), AttemptState::WaitingChildren);
    return_child(&mut k, kids[0], later + 2);
    assert!(k.resume_parent_from_children(parent, later + 3).is_err());
    return_child(&mut k, kids[1], later + 4);
    let digest = k.resume_parent_from_children(parent, later + 5).unwrap();
    assert_eq!(digest.children.len(), 2, "both resumed children report to the next generation");
    for c in kids {
        assert_eq!(state(&k, c), AttemptState::Returned);
    }
    assert!(!k.yield_to_resumed_children(parent, later + 6).unwrap());
}

#[test]
fn w30_owner_bot_resumes_dispatched_work_after_a_human_message() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let wid = dispatched(&mut k, "lead");
    let (aid, _) = start(&mut k, wid);
    k.bind_attempt_bots(aid, vec![(BotId("coder".into()), [1; 32])]).unwrap();
    let t = interrupt(&mut k, aid, 100);
    let later = 100 + 30 * SEC;

    // The Bot that runs the work did not dispatch it, so a message to it is not enough.
    let who = as_messaged_bot(&mut k, "coder");
    let res = k.resume_interrupted(who, t, None, later);
    assert_rejected(&k, res, ResumeRejection::NotOwnerOfTarget);

    let who = as_messaged_bot(&mut k, "lead");
    let note = ResumeNote { text: "go on".into(), trust: TrustLevel::HumanAuthored };
    let turn = k.resume_interrupted(who, t, Some(note), later).unwrap();
    assert_eq!(turn.fact.attempt_id, aid);
    assert_eq!(state(&k, aid), AttemptState::Executing);
    // The text comes from a Bot, whatever trust it claims.
    assert_eq!(k.attempts[&aid].execution_trust, TrustLevel::InternalDerived);

    let since = k.event_log().iter().rposition(|e| {
        matches!(&e.payload, KernelDomainEvent::ResumeRejected { .. })
    });
    let events = &k.event_log()[since.unwrap()..];
    assert!(events.iter().all(|e| !matches!(e.principal, Principal::Human(_))));

    let origin = k.work_items[&wid].dispatch_origin.clone();
    assert!(origin.is_some());
    drop(k);
    let k = fx.open();
    assert_eq!(k.work_items[&wid].dispatch_origin, origin);
}

#[test]
fn w30_owner_attempt_acts_only_in_a_turn_a_human_asked_for() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let wid = dispatched(&mut k, "lead");
    let (target_id, _) = start(&mut k, wid);
    let t = interrupt(&mut k, target_id, 100);
    let (own, _) = running(&mut k);
    k.bind_attempt_bots(own, vec![(BotId("lead".into()), [1; 32])]).unwrap();
    let later = 100 + 30 * SEC;

    let who = as_attempt(&mut k, own, Some("lead"));
    let res = k.resume_interrupted(who, t, None, later);
    assert_rejected(&k, res, ResumeRejection::NotOwnerOfTarget);

    k.record_candidate_diff_and_attention(own, "done", 101).unwrap();
    let human = human_followup(&mut k, own, "how is it going?");
    k.resume_attempt_for_followup(human, own, "how is it going?", 102).unwrap();
    // Claiming the owner's name without being bound to it does not help.
    let who = as_attempt(&mut k, own, Some("other"));
    assert!(k.resume_interrupted(who, t, None, later).is_err());
    let who = as_attempt(&mut k, own, Some("lead"));
    k.resume_interrupted(who, t, None, later).unwrap();
}

#[test]
fn w32_only_a_human_resumes_after_three_resumes_without_progress() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let wid = dispatched(&mut k, "lead");
    let (aid, _) = start(&mut k, wid);
    let mut now = 100;
    for n in 0..MAX_RESUMES {
        let t = interrupt(&mut k, aid, now);
        let f = k.current_interruption(aid).unwrap().clone();
        assert_eq!(f.resume_count, n);
        assert_eq!(f.not_before_ms, now + 30 * SEC * (1 << n));

        let who = as_messaged_bot(&mut k, "lead");
        let res = k.resume_interrupted(who, t, None, f.not_before_ms - 1);
        assert_rejected(&k, res, ResumeRejection::BackoffNotElapsed);
        now = f.not_before_ms;
        let who = as_messaged_bot(&mut k, "lead");
        k.resume_interrupted(who, t, None, now).unwrap();
        now += 1;
    }
    let t = interrupt(&mut k, aid, now);
    let who = as_messaged_bot(&mut k, "lead");
    let res = k.resume_interrupted(who, t, None, now + 1_000 * SEC);
    assert_rejected(&k, res, ResumeRejection::MaxResumesReached);
    assert_eq!(state(&k, aid), AttemptState::WaitingHuman);
    assert!(k.open_attention_keys().any(|key| key.kind == AttentionKind::Interrupted));

    // Neither the limit nor the backoff applies to a human.
    let who = by_human(&mut k, t);
    k.resume_interrupted(who, t, None, now + 1).unwrap();
    assert_eq!(state(&k, aid), AttemptState::Executing);
    assert!(!k.open_attention_keys().any(|key| key.kind == AttentionKind::Interrupted));
    let resumed = k.event_log().iter().rfind(|e| {
        matches!(e.payload, KernelDomainEvent::AttemptResumed { .. })
    });
    assert!(matches!(resumed.unwrap().principal, Principal::Human(_)));
}

#[test]
fn progress_restores_automatic_resumes() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let (parent, _) = running(&mut k);
    let c = k.spawn_child_attempt(parent, CapSet::DEFAULT_LOCAL_SAFE, 20).unwrap();
    let (_, path) = k.start_attempt(c, 21).unwrap();
    interrupt(&mut k, c, 100);
    k.resume_parent_from_children(parent, 101).unwrap();
    let t = target(&k, c);
    let who = as_attempt(&mut k, parent, None);
    k.resume_interrupted(who, t, None, 100 + 30 * SEC).unwrap();
    assert_eq!(k.attempts[&c].resume_count, 1);
    std::fs::write(path.join("new.txt"), "progress").unwrap();
    interrupt(&mut k, c, 200 * SEC);
    assert_eq!(k.current_interruption(c).unwrap().resume_count, 0);
}

#[test]
fn unrelated_attempts_own_nothing() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let (victim, _) = running(&mut k);
    let (stranger, _) = running(&mut k);
    let t = interrupt(&mut k, victim, 100);
    let later = 100 + 60 * SEC;
    let before = k.attempts[&victim].state_revision;

    let who = as_attempt(&mut k, stranger, Some("lead"));
    let res = k.resume_interrupted(who, t, None, later);
    assert_rejected(&k, res, ResumeRejection::NotOwnerOfTarget);
    let who = as_attempt::<AbandonInterrupted>(&mut k, stranger, Some("lead"));
    let res = k.abandon_interrupted(who, t, later);
    assert_rejected(&k, res, ResumeRejection::NotOwnerOfTarget);
    let res = k.resume_interrupted(ResumeRequester::SelfTriage, t, None, later);
    assert_rejected(&k, res, ResumeRejection::SelfResumeNotPermitted);
    assert_eq!(k.attempts[&victim].state_revision, before);

    // A session that is not the live turn is refused before ownership is even considered.
    let who = as_attempt(&mut k, stranger, None);
    k.bind_active_turn(stranger, TurnId(9), 8).unwrap();
    let res = k.resume_interrupted(who, t, None, later);
    assert!(matches!(res, Err(KernelError::ReplayDetected(_))));
}

#[test]
fn unresolved_effects_block_every_requester() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let (aid, _) = running(&mut k);
    let id = EffectId(900);
    let record = EffectRecord {
        effect_id: id,
        attempt_id: aid,
        action_class: ActionClass::TicketWriteback,
        target_resource: "ticket:1".into(),
        operation_id: "op".into(),
        phase: EffectPhase::Unknown,
        detail: String::new(),
        authorization: Some(AuthorizationSource::Token(TokenId(1))),
        policy_deps: None,
        exe_digest: None,
    };
    let db = rusqlite::Connection::open(fx.dir.path().join("state/ade-kernel.db")).unwrap();
    db.execute(
        "INSERT INTO effect_ledger (effect_id, attempt_id, action_class, target_resource, operation_id, phase, detail)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, '')",
        rusqlite::params![
            id.0 as i64,
            aid.0 as i64,
            serde_json::to_string(&record.action_class).unwrap(),
            record.target_resource,
            record.operation_id,
            serde_json::to_string(&record.phase).unwrap(),
        ],
    )
    .unwrap();
    let t = interrupt(&mut k, aid, 100);
    assert_eq!(k.current_interruption(aid).unwrap().effects.unknown, vec![id]);

    let who = by_human(&mut k, t);
    let res = k.resume_interrupted(who, t, None, 101);
    assert_rejected(&k, res, ResumeRejection::ResumeBlockedByUnresolvedEffect);

    let payload = ade_policy::arbiter::ResolveUnknownEffect {
        effect_id: id,
        mark_committed: false,
        receipt_id: "checked".into(),
    };
    let decision = decide(&mut k, &payload);
    k.resolve_unknown_effect(decision, id, false, "checked", 102).unwrap();
    let who = by_human(&mut k, t);
    k.resume_interrupted(who, t, None, 103).unwrap();
}

#[test]
fn retry_after_only_postpones_and_the_reason_is_never_consulted() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let reasons = [
        InterruptionReason::RateLimited,
        InterruptionReason::DriverStartFailed,
        InterruptionReason::TurnTimedOut,
        InterruptionReason::AuthExpired,
    ];
    for (i, reason) in reasons.into_iter().enumerate() {
        let wid = dispatched(&mut k, "lead");
        let (aid, _) = start(&mut k, wid);
        let cause = InterruptionCause {
            reason,
            exit_status: None,
            retry_after_ms: Some(if i % 2 == 0 { 90 * SEC } else { 1 }),
            raw_cause: String::new(),
        };
        k.interrupt_attempt(aid, cause, None, true, 100).unwrap();
        let due = if i % 2 == 0 { 100 + 90 * SEC } else { 100 + 30 * SEC };
        let t = target(&k, aid);
        let who = as_messaged_bot(&mut k, "lead");
        let res = k.resume_interrupted(who, t, None, due - 1);
        assert_rejected(&k, res, ResumeRejection::BackoffNotElapsed);
        let who = as_messaged_bot(&mut k, "lead");
        k.resume_interrupted(who, t, None, due).unwrap();
    }
}

#[test]
fn interruption_saves_the_scene_and_touches_no_sibling() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let wid = k
        .create_work_item("t", main_ref(), TrustLevel::HumanAuthored, vec![], 8, 10)
        .unwrap();
    let (a, path) = start(&mut k, wid);
    let (b, _) = start(&mut k, wid);
    std::fs::write(path.join("untracked.txt"), "keep me").unwrap();
    let sibling = (state(&k, b), k.attempts[&b].state_revision);
    let turn = k.take_admitted_turn(a).unwrap();
    let before = k.root_budget(wid);
    let usage = TurnUsage { tokens: Some(100), active_wall_ms: 50, tree_oid: None };
    let settled = Some((turn.reservation_id, usage));
    let out = k.interrupt_attempt(a, exited(1), settled, true, 100).unwrap();
    let InterruptOutcome::Interrupted(id) = out else {
        panic!("{out:?}");
    };

    assert_eq!((state(&k, b), k.attempts[&b].state_revision), sibling);
    assert_eq!(k.work_items[&wid].state, WorkState::Running);
    let f = k.current_interruption(a).unwrap().clone();
    assert!(f.workspace.dirty);
    assert_eq!(f.budget_left, k.root_budget(wid));
    let refund = k.turn_caps.tokens - 100;
    assert_eq!(k.root_budget(wid).tokens, before.tokens + refund);
    let saved = format!("{}:untracked.txt", f.workspace.snapshot_ref);
    assert_eq!(git(k.private_integration.path(), &["show", &saved]), "keep me");

    // One transaction holds the whole transition, and the raw text is not part of it.
    let tx: Vec<_> = {
        let log = k.event_log();
        let at = log.iter().position(|e| matches!(&e.payload, KernelDomainEvent::AttemptInterrupted { .. })).unwrap();
        log.iter().filter(|e| e.transaction_id == log[at].transaction_id).collect()
    };
    let has = |p: fn(&KernelDomainEvent) -> bool| tx.iter().any(|e| p(&e.payload));
    assert!(has(|p| matches!(p, KernelDomainEvent::BudgetSettled { .. })));
    assert!(has(|p| matches!(p, KernelDomainEvent::WorkspaceTransitioned { to: WorkspaceState::Retained, .. })));
    assert!(has(|p| matches!(p, KernelDomainEvent::AttentionRaised { .. })));
    assert!(tx.iter().any(|e| matches!(&e.payload, KernelDomainEvent::AttemptStateChanged {
        to: AttemptState::WaitingHuman, reason: Some(WaitReason::Interrupted(i)), ..
    } if *i == id)));
    assert!(!serde_json::to_string(k.event_log()).unwrap().contains("secret-looking"));
    assert!(k.interruption_evidence(&f).unwrap().unwrap().contains("secret-looking"));

    // GC is refused until the interruption is over.
    let ws = f.workspace.workspace_id;
    assert!(k.safe_gc_workspace(ws, true, 101).is_err());
    assert!(path.join("untracked.txt").exists());
    // Interrupting again is a no-op, and nothing else may move the attempt.
    let again = k.interrupt_attempt(a, exited(2), None, true, 102).unwrap();
    assert_eq!(again, InterruptOutcome::Unchanged);
    let followup = human_followup(&mut k, a, "x");
    assert!(k.resume_attempt_for_followup(followup, a, "x", 103).is_err());

    let t = target(&k, a);
    let payload = AbandonInterrupted {
        attempt_id: a,
        interruption_id: t.interruption_id,
        attempt_epoch: t.attempt_epoch,
    };
    let who = ResumeRequester::Human(decide(&mut k, &payload));
    k.abandon_interrupted(who, t, 104).unwrap();
    assert_eq!(state(&k, a), AttemptState::Failed);
    assert_eq!(state(&k, b), AttemptState::Executing);
    assert!(!k.open_attention_keys().any(|key| key.attempt_id() == Some(a)));
    k.safe_gc_workspace(ws, true, 105).unwrap();
}

#[test]
fn a_repeated_command_does_not_start_a_second_turn() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let (aid, path) = running(&mut k);
    let first = interrupt(&mut k, aid, 100);
    let who = by_human(&mut k, first);
    let turn = k.resume_interrupted(who, first, None, 101).unwrap();
    assert_eq!(turn.workspace_path, ade_proto::os::canonicalize(&path).unwrap());
    let used = k.attempts[&aid].turns_used;

    let who = by_human(&mut k, first);
    let res = k.resume_interrupted(who, first, None, 102);
    assert_rejected(&k, res, ResumeRejection::StaleInterruption);
    let second = interrupt(&mut k, aid, 103);
    assert_ne!(first.interruption_id, second.interruption_id);
    let old_epoch = InterruptionTarget { attempt_epoch: AttemptEpoch(9), ..second };
    for stale in [first, old_epoch] {
        let who = by_human(&mut k, stale);
        let res = k.resume_interrupted(who, stale, None, 104);
        assert_rejected(&k, res, ResumeRejection::StaleInterruption);
    }
    assert_eq!(k.attempts[&aid].turns_used, used);
}

#[test]
fn resume_is_paid_by_the_root_budget() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let budget = RootBudget { turns: 1, spawns: 2, ..k.root_budget_default };
    let wid = k
        .create_root_work_item(
            NewWorkItem {
                title: "small".into(),
                target_ref: main_ref(),
                declared_trust: TrustLevel::HumanAuthored,
                dependencies: vec![],
                budget,
                plan_id: None,
                dispatch_origin: None,
                deferred_launch: None,
            },
            10,
        )
        .unwrap();
    let (aid, _) = start(&mut k, wid);
    let t = interrupt(&mut k, aid, 100);
    let who = by_human(&mut k, t);
    let res = k.resume_interrupted(who, t, None, 101);
    assert!(matches!(res, Err(KernelError::BudgetExhausted { .. })), "{res:?}");
    assert_eq!(target(&k, aid), t);
}

#[test]
fn an_unconfirmed_process_is_quarantined_and_not_interrupted() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let (aid, _) = running(&mut k);
    let out = k.interrupt_attempt(aid, exited(1), None, false, 100).unwrap();
    assert_eq!(out, InterruptOutcome::Quarantined);
    assert!(k.current_interruption(aid).is_none());
    let ws = k.attempts[&aid].workspace_id.unwrap();
    assert_eq!(k.workspaces.state(ws), Some(WorkspaceState::Quarantined));
    assert!(k.safe_gc_workspace(ws, true, 101).is_err());
}

#[test]
fn restart_keeps_open_interruptions_and_reconciles_active_attempts() {
    let fx = Fixture::new();
    let (held, stopped, unknown, parent, child, before) = {
        let mut k = fx.open();
        let (held, _) = running(&mut k);
        interrupt(&mut k, held, 100);
        let (stopped, _) = running(&mut k);
        let (unknown, _) = running(&mut k);
        let (parent, _) = running(&mut k);
        let child = k.spawn_child_attempt(parent, CapSet::DEFAULT_LOCAL_SAFE, 20).unwrap();
        k.start_attempt(child, 21).unwrap();
        (held, stopped, unknown, parent, child, k.current_interruption(held).cloned())
    };
    let mut k = fx.open();
    assert_eq!(k.current_interruption(held).cloned(), before);
    let confirmed = BTreeSet::from([stopped, parent, child]);
    let wake = k.reconcile_after_restart(&confirmed, 200).unwrap();
    assert_eq!(wake, vec![parent]);
    let f = k.current_interruption(stopped).unwrap();
    assert_eq!(f.observed.normalized_reason, InterruptionReason::HostRestarted);
    assert!(k.current_interruption(unknown).is_none());
    assert_eq!(state(&k, unknown), AttemptState::WaitingHuman);

    let digest = k.resume_parent_from_children(parent, 201).unwrap();
    assert!(digest.children[0].interruption.is_some());
    for aid in [held, stopped, child] {
        let t = target(&k, aid);
        let who = by_human(&mut k, t);
        k.resume_interrupted(who, t, None, 202).unwrap();
    }

    // The resume count survives the replay too.
    drop(k);
    let k = fx.open();
    assert_eq!(k.attempts[&held].resume_count, 1);
    assert!(k.current_interruption(held).is_none());
}

#[test]
fn cooldown_deadline_interrupts_instead_of_failing() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let (aid, _) = running(&mut k);
    let st = k.handle_rate_limit_or_offline(aid, "429", false, Some(5), 100).unwrap();
    assert_eq!(st, AttemptState::Cooldown);
    let deadline = k.attempts[&aid].cooldown_deadline_ms;
    assert!(k.expire_cooldowns(deadline - 1).unwrap().is_empty());
    assert_eq!(k.expire_cooldowns(deadline).unwrap(), vec![aid]);
    let f = k.current_interruption(aid).unwrap();
    assert_eq!(f.observed.normalized_reason, InterruptionReason::CooldownExhausted);
}

#[test]
fn abort_ends_an_interruption_and_a_closed_parent_blocks_resume() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let (parent, _) = running(&mut k);
    let c = k.spawn_child_attempt(parent, CapSet::DEFAULT_LOCAL_SAFE, 20).unwrap();
    k.start_attempt(c, 21).unwrap();
    let t = interrupt(&mut k, c, 100);
    let abort = human_abort(&mut k, parent);
    k.abort_attempt(abort, parent, 101).unwrap();
    let who = by_human(&mut k, t);
    let res = k.resume_interrupted(who, t, None, 102);
    assert_rejected(&k, res, ResumeRejection::WorkNotActive);
    let abort = human_abort(&mut k, c);
    k.abort_attempt(abort, c, 103).unwrap();
    assert_eq!(state(&k, c), AttemptState::Cancelled);
    let ws = k.attempts[&c].workspace_id.unwrap();
    k.safe_gc_workspace(ws, true, 104).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn reclaiming_a_workspace_removes_only_its_own_temp_folder() {
    use ade_harness::{CommandSpec, MacOsSeatbeltSandbox, SandboxProvider};
    let temp_folder = |ws: &Path| {
        let spec = CommandSpec {
            program: "/usr/bin/true".into(),
            args: vec![],
            cwd: ws.to_path_buf(),
            env_allowlist: Default::default(),
            network_allowed: false,
            writable_paths: vec![],
            denied_read_paths: vec![],
            kernel_port: None,
            read_only_cwd: false,
            read_only_paths: vec![],
            auto_system_proxy: false,
            proxy_env_overrides: Default::default(),
        };
        let dir = PathBuf::from(&MacOsSeatbeltSandbox.prepare(&spec).unwrap().env["TMPDIR"]);
        assert!(dir.to_string_lossy().starts_with("/private/tmp/tomo-ws-"));
        std::fs::write(dir.join("file"), "x").unwrap();
        dir
    };
    let fx = Fixture::new();
    let mut k = fx.open();
    let (a, path_a) = running(&mut k);
    let (b, path_b) = running(&mut k);
    let (temp_a, temp_b) = (temp_folder(&path_a), temp_folder(&path_b));
    let ws = |k: &Kernel, aid| k.attempts[&aid].workspace_id.unwrap();
    let (ws_a, ws_b) = (ws(&k, a), ws(&k, b));

    // A refused GC keeps the temp folder together with the workspace.
    assert!(k.safe_gc_workspace(ws_a, true, 100).is_err());
    assert!(temp_a.join("file").exists());

    let abort = human_abort(&mut k, a);
    k.abort_attempt(abort, a, 101).unwrap();
    // The folder is still found after a restart.
    drop(k);
    let mut k = fx.open();
    k.reconcile_quarantined_workspace_for_gc(ws_a, 102).unwrap();
    k.safe_gc_workspace(ws_a, true, 102).unwrap();
    assert!(!path_a.exists() && !temp_a.exists());
    assert!(path_b.exists() && temp_b.join("file").exists());

    // Something unexpected in place of the folder does not fail the GC.
    std::fs::remove_dir_all(&temp_b).unwrap();
    std::os::unix::fs::symlink(fx.dir.path(), &temp_b).unwrap();
    let abort = human_abort(&mut k, b);
    k.abort_attempt(abort, b, 103).unwrap();
    k.reconcile_quarantined_workspace_for_gc(ws_b, 104).unwrap();
    let reclaimed = k.safe_gc_workspace(ws_b, true, 104);
    std::fs::remove_file(&temp_b).unwrap();
    reclaimed.unwrap();
    assert_eq!(k.workspaces.state(ws_b), Some(WorkspaceState::Absent));
    assert!(fx.dir.path().join("repo/app.txt").exists());
}
