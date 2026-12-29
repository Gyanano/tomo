//! W31 lives inside the crate because switching `auto_continue` on needs presence, which nothing
//! outside it can report.

use std::process::Command;

use tempfile::TempDir;

use super::interruption_ops::*;
use super::policy_ops_tests::{decide, decide_present};
use super::*;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn open(dir: &TempDir) -> Kernel {
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["-c", "user.name=t", "-c", "user.email=t@local", "commit", "--allow-empty", "-m", "i"]);
    let state = dir.path().join("state");
    Kernel::new(RepoId(1), repo, &state, CloneStrategy::CowLocalNoHardlinks, 4).unwrap()
}

fn switch_on_auto_continue(k: &mut Kernel) {
    let terms = arbiter::AmendPolicy {
        expected_revision: k.policy().revision(),
        cap_after_bits: k.policy().host_cap().0,
        summary: "resume without the owner".into(),
        protected_paths: None,
        protected_branches: None,
        auto_continue: Some(true),
        auto_complete_noncode: None,
        auto_merge: None,
    };
    let without_presence = decide(k, &terms);
    assert!(matches!(
        k.amend_policy(without_presence, terms.clone(), 1),
        Err(KernelError::Policy(PolicyError::PresenceRequired))
    ));
    assert!(!k.policy().auto_continue());
    let decision = decide_present(k, &terms);
    k.amend_policy(decision, terms, 1).unwrap();
}

fn interrupted(k: &mut Kernel, now_ms: u64) -> InterruptionTarget {
    let target = TargetRef("refs/heads/main".into());
    let wid = k
        .create_work_item("t", target, TrustLevel::HumanAuthored, vec![], 4, 10)
        .unwrap();
    let aid = k.spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11).unwrap();
    k.start_attempt(aid, 12).unwrap();
    stop(k, aid, now_ms)
}

fn stop(k: &mut Kernel, aid: AttemptId, now_ms: u64) -> InterruptionTarget {
    let cause = InterruptionCause {
        reason: InterruptionReason::DriverExited,
        exit_status: Some(1),
        retry_after_ms: None,
        raw_cause: "x".into(),
    };
    k.interrupt_attempt(aid, cause, None, true, now_ms).unwrap();
    let f = k.current_interruption(aid).unwrap();
    InterruptionTarget {
        attempt_id: aid,
        interruption_id: f.interruption_id,
        attempt_epoch: f.attempt_epoch,
    }
}

#[test]
fn w31_own_bot_resumes_after_the_backoff_and_then_waits_for_the_human() {
    let dir = TempDir::new().unwrap();
    let mut k = open(&dir);
    let t = interrupted(&mut k, 100);
    let due = 100 + 30_000;
    assert!(k.due_self_resumes(due).is_empty(), "off by default");

    switch_on_auto_continue(&mut k);
    assert!(k.due_self_resumes(due - 1).is_empty());
    assert_eq!(k.due_self_resumes(due), vec![t]);
    let before = k.root_budget(k.attempts[&t.attempt_id].work_item_id).turns;
    k.resume_interrupted(ResumeRequester::SelfTriage, t, None, due).unwrap();
    assert!(k.due_self_resumes(due).is_empty());
    let wid = k.attempts[&t.attempt_id].work_item_id;
    assert_eq!(k.root_budget(wid).turns, before - 1);

    // The turn ends with the default outcome: the attempt waits for the human.
    k.record_candidate_diff_and_attention(t.attempt_id, "needs a decision", due + 1).unwrap();
    assert_eq!(k.attempts[&t.attempt_id].state, AttemptState::WaitingHuman);
    assert!(k.current_interruption(t.attempt_id).is_none());
    let humans = k.event_log().iter().filter(|e| matches!(e.principal, Principal::Human(_)));
    assert_eq!(humans.count(), 1, "only the amendment");
}

#[test]
fn self_resume_stops_at_the_limit_and_skips_tainted_attempts() {
    let dir = TempDir::new().unwrap();
    let mut k = open(&dir);
    switch_on_auto_continue(&mut k);
    let mut t = interrupted(&mut k, 100);
    let mut now = 100;
    for _ in 0..ade_policy::MAX_RESUMES {
        now = k.current_interruption(t.attempt_id).unwrap().not_before_ms;
        assert_eq!(k.due_self_resumes(now), vec![t]);
        k.resume_interrupted(ResumeRequester::SelfTriage, t, None, now).unwrap();
        t = stop(&mut k, t.attempt_id, now + 1);
    }
    assert!(k.due_self_resumes(now + 10_000_000).is_empty());

    let tainted = interrupted(&mut k, 100);
    k.fold_execution_trust(tainted.attempt_id, TrustLevel::UntrustedExternal, 101).unwrap();
    assert!(k.due_self_resumes(now + 10_000_000).is_empty());
}
