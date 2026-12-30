//! Stage 6 integration tests: `TurnOutcome`, T1.5 `PolicyCompleteNonCode`, and B38 `HumanAnswered`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use ade_harness::auto_select_sandbox;
use ade_kernel::orchestrator::Kernel;
use ade_kernel::VerificationRecipe;
use ade_policy::arbiter::{
    self, AmendPolicy, AnswerQuestion, AuthenticatedHumanDecision,
};
use ade_policy::{CapSet, PresenceAttestation, PresenceProvider};
use ade_proto::{
    ActionClass, ActionManifest, AnswerChoice, AskOption, AttemptEpoch, AttemptId, AttemptState,
    AttentionKey, AttentionKind, AttentionScope, CompletionKind, DurableMergeIntent, EffectPhase,
    KernelDomainEvent, MergeAuthorization, MergeOperationId, OptionId, PolicyDecisionKind,
    Principal, RepoId, SandboxTier, TargetRef, TrustLevel, TurnDowngrade, TurnId, TurnOutcome,
    VerifyOutcome, WaitReason, WorkItemId, WorkState,
};
use ade_workspace::CloneStrategy;
use serde_json::json;
use tempfile::TempDir;

mod common;
use common::decide;

struct Fixture {
    _dir: TempDir,
    repo: PathBuf,
    state: PathBuf,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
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
        Self {
            state: dir.path().join("state"),
            repo,
            _dir: dir,
        }
    }

    fn open(&self) -> Kernel {
        Kernel::new(
            RepoId(1),
            self.repo.clone(),
            &self.state,
            CloneStrategy::CowLocalNoHardlinks,
            16,
        )
        .unwrap()
    }
}

fn decide_present<C: arbiter::ArbiterCommand>(
    k: &mut Kernel,
    payload: &C,
) -> AuthenticatedHumanDecision<C> {
    let user = ade_proto::UserId("alice".into());
    let nonce = k.issue_presence_challenge(payload, &user, 1).unwrap();
    let att = PresenceAttestation {
        provider: PresenceProvider::LocalOs,
        nonce,
        cached: false,
    };
    let ev = k.verify_presence(payload, &user, att, 2).unwrap();
    decide(k, payload).with_presence(ev).ok().unwrap().into_decision()
}

fn enable_autonomy(k: &mut Kernel, auto_continue: bool, auto_complete_noncode: bool) {
    let terms = AmendPolicy {
        expected_revision: k.policy().revision(),
        cap_after_bits: k.policy().host_cap().0,
        summary: "enable stage 6 autonomy".into(),
        protected_paths: None,
        protected_branches: None,
        auto_continue: Some(auto_continue),
        auto_complete_noncode: Some(auto_complete_noncode),
        auto_merge: None,
    };
    let dec = decide_present(k, &terms);
    k.amend_policy(dec, terms, 5).unwrap();
}

fn mk_work_and_attempt(k: &mut Kernel, trust: TrustLevel) -> (WorkItemId, AttemptId) {
    let wid = k
        .create_work_item(
            "stage6 task",
            TargetRef("refs/heads/main".into()),
            trust,
            vec![],
            8,
            10,
        )
        .unwrap();
    let aid = k
        .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11)
        .unwrap();
    k.start_attempt(aid, 12).unwrap();
    (wid, aid)
}

fn workspace_path(k: &Kernel, aid: AttemptId) -> PathBuf {
    let ws_id = k.attempts[&aid].workspace_id.unwrap();
    k.workspaces.path(ws_id).unwrap().to_path_buf()
}

fn manifest_for(k: &mut Kernel, aid: AttemptId, class: ActionClass, target: &str) -> ActionManifest {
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

fn insert_effect(state_dir: &Path, aid: AttemptId, phase: EffectPhase, id: u64) {
    let conn = rusqlite::Connection::open(state_dir.join("ade-kernel.db")).unwrap();
    let class_json = serde_json::to_string(&ActionClass::UnknownExternalWrite).unwrap();
    let phase_json = serde_json::to_string(&phase).unwrap();
    conn.execute(
        "INSERT INTO effect_ledger (effect_id, attempt_id, action_class, target_resource, operation_id, phase, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![id as i64, aid.0 as i64, class_json, "target", format!("idem-{id}"), phase_json, ""],
    )
    .unwrap();
}

#[test]
fn t1_5_clean_empty_diff_root_completes_noncode_atomically() {
    let fx = Fixture::new();
    let mut k = fx.open();
    enable_autonomy(&mut k, false, true);
    let (wid, aid) = mk_work_and_attempt(&mut k, TrustLevel::InternalDerived);

    let (outcome, downgrade) = k
        .resolve_turn_outcome(
            aid,
            TurnId(1),
            Some(json!({ "Complete": { "kind": "NonCode" } })),
            20,
        )
        .unwrap();
    assert_eq!(
        outcome,
        TurnOutcome::Complete {
            kind: ade_proto::CompleteKind::NonCode
        }
    );
    assert_eq!(downgrade, None);
    assert_eq!(k.work_items[&wid].state, WorkState::Succeeded);
    assert_eq!(k.work_items[&wid].winner_attempt_id, Some(aid));
    assert_eq!(
        k.work_items[&wid].completion_kind,
        Some(CompletionKind::NonCodeDecision)
    );
    assert_eq!(k.attempts[&aid].state, AttemptState::Integrated);

    // No ReviewReady raised; PolicyDecisionApplied + NonCodeDecisionAdopted carry Policy principal.
    let log = k.event_log();
    assert!(log.iter().any(|e| {
        e.principal == Principal::Policy(PolicyDecisionKind::CompleteNonCode)
            && matches!(e.payload, KernelDomainEvent::NonCodeDecisionAdopted { .. })
    }));
    assert!(!log.iter().any(|e| matches!(
        &e.payload,
        KernelDomainEvent::AttentionRaised { attention }
            if attention.key.kind == AttentionKind::ReviewReady
    )));
}

#[test]
fn t1_5_d04_tainted_attempt_blocks_policy_complete_noncode() {
    let fx = Fixture::new();
    let mut k = fx.open();
    enable_autonomy(&mut k, false, true);
    let (wid, aid) = mk_work_and_attempt(&mut k, TrustLevel::UntrustedExternal);

    let (outcome, downgrade) = k
        .resolve_turn_outcome(
            aid,
            TurnId(1),
            Some(json!({ "Complete": { "kind": "NonCode" } })),
            20,
        )
        .unwrap();
    assert!(matches!(outcome, TurnOutcome::AskHuman { .. }));
    assert_eq!(downgrade, Some(TurnDowngrade::Tainted));
    assert_eq!(k.work_items[&wid].winner_attempt_id, None);
    assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
}

#[test]
fn t1_5_d05_and_m04_multiple_candidates_block_policy_complete_noncode() {
    let fx = Fixture::new();
    let mut k = fx.open();
    enable_autonomy(&mut k, false, true);
    let (wid, aid1) = mk_work_and_attempt(&mut k, TrustLevel::InternalDerived);
    let aid2 = k
        .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 15)
        .unwrap();
    k.start_attempt(aid2, 16).unwrap();

    let (outcome, downgrade) = k
        .resolve_turn_outcome(
            aid1,
            TurnId(1),
            Some(json!({ "Complete": { "kind": "NonCode" } })),
            20,
        )
        .unwrap();
    assert!(matches!(outcome, TurnOutcome::AskHuman { .. }));
    assert_eq!(downgrade, Some(TurnDowngrade::MultipleCandidates));
    assert_eq!(k.work_items[&wid].winner_attempt_id, None);
    assert_ne!(k.work_items[&wid].state, WorkState::Succeeded);
}

#[test]
fn t1_5_m01_child_attempt_cannot_policy_complete_noncode() {
    let fx = Fixture::new();
    let mut k = fx.open();
    enable_autonomy(&mut k, false, true);
    let (wid, parent) = mk_work_and_attempt(&mut k, TrustLevel::InternalDerived);
    let child = k
        .spawn_attempt(wid, Some(parent), CapSet::DEFAULT_LOCAL_SAFE, 15)
        .unwrap();
    k.start_attempt(child, 16).unwrap();

    let (outcome, downgrade) = k
        .resolve_turn_outcome(
            child,
            TurnId(1),
            Some(json!({ "Complete": { "kind": "NonCode" } })),
            20,
        )
        .unwrap();
    assert!(matches!(outcome, TurnOutcome::AskHuman { .. }));
    assert!(matches!(
        downgrade,
        Some(TurnDowngrade::MultipleCandidates | TurnDowngrade::GuardFailed)
    ));
    assert_eq!(k.work_items[&wid].winner_attempt_id, None);
}

#[test]
fn t1_5_m02_dirty_live_tree_and_untracked_file_block_policy_complete_noncode() {
    // Uncommitted tracked edit (M02).
    {
        let fx = Fixture::new();
        let mut k = fx.open();
        enable_autonomy(&mut k, false, true);
        let (wid, aid) = mk_work_and_attempt(&mut k, TrustLevel::InternalDerived);
        std::fs::write(workspace_path(&k, aid).join("app.txt"), "dirty\n").unwrap();

        let (outcome, downgrade) = k
            .resolve_turn_outcome(
                aid,
                TurnId(1),
                Some(json!({ "Complete": { "kind": "NonCode" } })),
                20,
            )
            .unwrap();
        assert!(matches!(outcome, TurnOutcome::AskHuman { .. }));
        assert_eq!(downgrade, Some(TurnDowngrade::GuardFailed));
        assert_eq!(k.work_items[&wid].winner_attempt_id, None);
    }

    // Untracked file must also block PolicyCompleteNonCode.
    {
        let fx = Fixture::new();
        let mut k = fx.open();
        enable_autonomy(&mut k, false, true);
        let (wid, aid) = mk_work_and_attempt(&mut k, TrustLevel::InternalDerived);
        std::fs::write(workspace_path(&k, aid).join("untracked.tmp"), "sneaky\n").unwrap();

        let (outcome, downgrade) = k
            .resolve_turn_outcome(
                aid,
                TurnId(1),
                Some(json!({ "Complete": { "kind": "NonCode" } })),
                20,
            )
            .unwrap();
        assert!(matches!(outcome, TurnOutcome::AskHuman { .. }));
        assert_eq!(downgrade, Some(TurnDowngrade::GuardFailed));
        assert_eq!(k.work_items[&wid].winner_attempt_id, None);
    }
}

#[test]
fn t1_5_unresolved_effect_and_protected_path_force_ask_human() {
    // Unknown effect forces AskHuman.
    {
        let fx = Fixture::new();
        let mut k = fx.open();
        enable_autonomy(&mut k, false, true);
        let (wid, aid) = mk_work_and_attempt(&mut k, TrustLevel::InternalDerived);
        insert_effect(&fx.state, aid, EffectPhase::Unknown, 701);

        let (outcome, downgrade) = k
            .resolve_turn_outcome(
                aid,
                TurnId(1),
                Some(json!({ "Complete": { "kind": "NonCode" } })),
                20,
            )
            .unwrap();
        assert!(matches!(outcome, TurnOutcome::AskHuman { .. }));
        assert_eq!(downgrade, Some(TurnDowngrade::UnknownEffect));
        assert_eq!(k.work_items[&wid].winner_attempt_id, None);
    }

    // Protected path committed change forces AskHuman(ProtectedPath).
    {
        let fx = Fixture::new();
        let mut k = fx.open();
        enable_autonomy(&mut k, true, true);
        let (_wid, aid) = mk_work_and_attempt(&mut k, TrustLevel::InternalDerived);
        let ws = workspace_path(&k, aid);
        std::fs::create_dir_all(ws.join(".github/workflows")).unwrap();
        std::fs::write(ws.join(".github/workflows/ci.yml"), "name: tampered\n").unwrap();
        git(&ws, &["add", "-A"]);
        git(&ws, &["commit", "-m", "touch workflow"]);

        let (outcome, downgrade) = k
            .resolve_turn_outcome(
                aid,
                TurnId(1),
                Some(json!({ "Complete": { "kind": "CodeCandidate" } })),
                20,
            )
            .unwrap();
        assert!(matches!(outcome, TurnOutcome::AskHuman { .. }));
        assert_eq!(downgrade, Some(TurnDowngrade::ProtectedPath));
        assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
    }
}

#[test]
fn yield_without_target_downgrades_and_continue_charges_budget() {
    let fx = Fixture::new();
    let mut k = fx.open();
    enable_autonomy(&mut k, true, false);
    let (wid, aid) = mk_work_and_attempt(&mut k, TrustLevel::InternalDerived);

    // Yield without any child or consult downgrades to AskHuman.
    let (outcome, downgrade) = k
        .resolve_turn_outcome(
            aid,
            TurnId(1),
            Some(json!({ "Yield": { "waiting_on": "Children" } })),
            20,
        )
        .unwrap();
    assert!(matches!(outcome, TurnOutcome::AskHuman { .. }));
    assert_eq!(downgrade, Some(TurnDowngrade::GuardFailed));

    // Answer to clear Clarification and move back to Executing.
    let ask_id = k.pending_question(aid).unwrap().ask_id;
    let terms = AnswerQuestion {
        attempt_id: aid,
        ask_id,
        choice: AnswerChoice::FreeText("go ahead".into()),
    };
    let dec = decide(&mut k, &terms);
    k.answer_question(dec, terms, 21).unwrap();
    assert_eq!(k.attempts[&aid].state, AttemptState::Executing);

    // admit_continue_turn charges root budget.
    let before_turns = k.root_budget(wid).turns;
    let admitted = k.admit_continue_turn(aid, 22).unwrap();
    assert!(admitted.reservation_id > 0);
    assert_eq!(k.root_budget(wid).turns, before_turns - 1);
}

#[test]
fn answer_question_rejects_double_answer_keeps_approval_and_bounds_trust() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let (_wid, aid) = mk_work_and_attempt(&mut k, TrustLevel::UntrustedExternal);

    // Raise an AskHuman with an option.
    let (outcome, downgrade) = k
        .resolve_turn_outcome(
            aid,
            TurnId(1),
            Some(json!({
                "AskHuman": {
                    "question": "Which style?",
                    "options": [
                        { "id": "a", "label": "Minimal", "effect": "simple now", "future_tradeoff": "less flexible" },
                        { "id": "b", "label": "Full", "effect": "richer now", "future_tradeoff": "more to maintain" }
                    ],
                    "recommended": "a"
                }
            })),
            20,
        )
        .unwrap();
    assert!(matches!(outcome, TurnOutcome::AskHuman { .. }));
    assert_eq!(downgrade, None);
    let ask_id = k.pending_question(aid).unwrap().ask_id;

    // Coexisting Approval card on the same attempt.
    let m = manifest_for(&mut k, aid, ActionClass::UnknownExternalWrite, "https://example.invalid");
    let req_id = m.request_id;
    let approval_key = AttentionKey::new(
        AttentionScope::Attempt(aid),
        AttentionKind::Approval,
        req_id.0.to_string(),
    );
    let rev = k.attempts[&aid].state_revision;
    k.wal
        .append_event(&ade_proto::EventEnvelope {
            schema_version: ade_proto::EventEnvelope::CURRENT_SCHEMA_VERSION,
            event_id: 999_001,
            seq_id: k.event_log().last().unwrap().seq_id + 1,
            command_id: None,
            causation_id: None,
            transaction_id: k.event_log().last().unwrap().seq_id + 1,
            span_id: ade_proto::SpanId(1),
            parent_span_id: None,
            correlation_id: None,
            principal: Principal::Kernel,
            auth_method: None,
            origin_mount_generation: Some(k.mount_generation),
            repo_id: RepoId(1),
            target_ref: Some(TargetRef("refs/heads/main".into())),
            work_item_id: Some(k.attempts[&aid].work_item_id),
            attempt_id: Some(aid),
            state_revision_from: rev,
            state_revision_to: rev,
            timestamp_ms: 21,
            payload: KernelDomainEvent::AttentionRaised {
                attention: ade_proto::AttentionRequired {
                    key: approval_key.clone(),
                    dedupe_key: format!("approval:{}:{}", aid.0, req_id.0),
                    reason: WaitReason::Approval,
                    blocking: true,
                    work_item_id: Some(k.attempts[&aid].work_item_id),
                    attempt_id: Some(aid),
                    request_id: Some(req_id),
                    summary: "Needs approval".into(),
                    manifest_digest_hex: None,
                    protected_paths: vec![],
                },
            },
        })
        .unwrap();
    // Reopen so the kernel index folds the coexisting Approval card cleanly.
    drop(k);
    let mut k = fx.open();
    assert!(k.open_attention_keys().any(|key| key == &approval_key));

    // Answer with an option: trust must be min(HumanAuthored, UntrustedExternal) == UntrustedExternal.
    let terms = AnswerQuestion {
        attempt_id: aid,
        ask_id,
        choice: AnswerChoice::Option(OptionId("a".into())),
    };
    let dec = decide(&mut k, &terms);
    k.answer_question(dec, terms.clone(), 22).unwrap();

    // Approval card MUST still be open, and attempt MUST remain WaitingHuman!
    assert!(k.open_attention_keys().any(|key| key == &approval_key));
    let clar_key = AttentionKey::new(
        AttentionScope::Attempt(aid),
        AttentionKind::Clarification,
        ask_id.0.to_string(),
    );
    assert!(!k.open_attention_keys().any(|key| key == &clar_key));
    assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
    assert_eq!(k.attempts[&aid].execution_trust, TrustLevel::UntrustedExternal);

    let answered = k
        .event_log()
        .iter()
        .rev()
        .find_map(|e| match &e.payload {
            KernelDomainEvent::HumanAnswered { answer_trust, .. } => Some(*answer_trust),
            _ => None,
        })
        .unwrap();
    assert_eq!(answered, TrustLevel::UntrustedExternal);

    // Double answer to the same ask_id MUST be rejected.
    let dec2 = decide(&mut k, &terms);
    assert!(k.answer_question(dec2, terms, 23).is_err());

    // Sanity check: AskOption import stays exercised.
    let _ = AskOption {
        id: OptionId("a".into()),
        label: "Minimal".into(),
        effect: None,
        future_tradeoff: None,
    };
}

#[test]
fn answer_question_with_unknown_effect_does_not_resume_execution() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let (_wid, aid) = mk_work_and_attempt(&mut k, TrustLevel::InternalDerived);

    // Raise AskHuman cleanly.
    let (outcome, downgrade) = k
        .resolve_turn_outcome(
            aid,
            TurnId(1),
            Some(json!({ "AskHuman": { "question": "Proceed?" } })),
            20,
        )
        .unwrap();
    assert!(matches!(outcome, TurnOutcome::AskHuman { .. }));
    assert_eq!(downgrade, None);
    let ask_id = k.pending_question(aid).unwrap().ask_id;

    // Record an Unknown effect before answering.
    insert_effect(&fx.state, aid, EffectPhase::Unknown, 702);

    let terms = AnswerQuestion {
        attempt_id: aid,
        ask_id,
        choice: AnswerChoice::FreeText("yes".into()),
    };
    let dec = decide(&mut k, &terms);
    k.answer_question(dec, terms, 21).unwrap();

    // Clarification is closed, answer is recorded, BUT attempt stays WaitingHuman.
    assert!(k.pending_question(aid).is_none());
    assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
}

#[test]
fn undeclared_and_malformed_outcomes_downgrade_to_ask_human() {
    let fx = Fixture::new();
    let mut k = fx.open();
    let (_wid1, aid1) = mk_work_and_attempt(&mut k, TrustLevel::InternalDerived);
    let (o1, d1) = k.resolve_turn_outcome(aid1, TurnId(1), None, 20).unwrap();
    assert!(matches!(o1, TurnOutcome::AskHuman { .. }));
    assert_eq!(d1, Some(TurnDowngrade::Undeclared));

    let (_wid2, aid2) = mk_work_and_attempt(&mut k, TrustLevel::InternalDerived);
    let (o2, d2) = k
        .resolve_turn_outcome(aid2, TurnId(1), Some(json!({ "Bogus": 123 })), 21)
        .unwrap();
    assert!(matches!(o2, TurnOutcome::AskHuman { .. }));
    assert_eq!(d2, Some(TurnDowngrade::Malformed));
}

#[test]
fn f01_answer_question_on_exhausted_budget_raises_budget_attention() {
    let fx = Fixture::new();
    let mut k = fx.open();
    enable_autonomy(&mut k, true, false);
    let (wid, aid) = mk_work_and_attempt(&mut k, TrustLevel::InternalDerived);

    // Spend all remaining turns before answering without triggering refuse_turn beforehand.
    k.attempts.get_mut(&aid).unwrap().max_turns = 5;
    let turns_to_spend = u64::from(
        k.attempts[&aid]
            .max_turns
            .saturating_sub(k.attempts[&aid].turns_used),
    )
    .min(k.root_budget(wid).turns);
    for i in 0..turns_to_spend {
        let _ = k.admit_continue_turn(aid, 20 + i).unwrap();
    }
    assert!(
        k.root_budget(wid).turns == 0 || k.attempts[&aid].turns_used >= k.attempts[&aid].max_turns
    );

    // Raise AskHuman.
    let (outcome, downgrade) = k
        .resolve_turn_outcome(
            aid,
            TurnId(1),
            Some(json!({ "AskHuman": { "question": "Still proceed?" } })),
            40,
        )
        .unwrap();
    assert!(matches!(outcome, TurnOutcome::AskHuman { .. }));
    assert_eq!(downgrade, None);
    let ask_id = k.pending_question(aid).unwrap().ask_id;

    let terms = AnswerQuestion {
        attempt_id: aid,
        ask_id,
        choice: AnswerChoice::FreeText("yes after top-up".into()),
    };
    let dec = decide(&mut k, &terms);
    k.answer_question(dec, terms, 41).unwrap();

    // Clarification closes, attempt stays WaitingHuman, and a blocking BudgetExhausted card
    // is atomically raised in the same transaction so the attempt is never stranded.
    assert!(k.pending_question(aid).is_none());
    assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);
    assert!(
        k.open_attention_keys()
            .any(|key| key.scope == AttentionScope::Attempt(aid)
                && key.kind == AttentionKind::BudgetExhausted),
        "expected open BudgetExhausted attention after answering with exhausted budget"
    );
    let answered_tx = k
        .event_log()
        .iter()
        .rev()
        .find(|e| matches!(e.payload, KernelDomainEvent::HumanAnswered { .. }))
        .unwrap()
        .transaction_id;
    assert!(k.event_log().iter().any(|e| {
        e.transaction_id == answered_tx
            && matches!(
                &e.payload,
                KernelDomainEvent::AttentionRaised { attention }
                    if attention.key.kind == AttentionKind::BudgetExhausted && attention.blocking
            )
    }));
}

#[tokio::test]
async fn f04_protected_path_code_candidate_raises_manifest_approval_and_merges_after_approve() {
    let fx = Fixture::new();
    let mut k = fx.open();
    enable_autonomy(&mut k, true, true);
    let (_wid, aid) = mk_work_and_attempt(&mut k, TrustLevel::InternalDerived);
    let ws = workspace_path(&k, aid);
    std::fs::create_dir_all(ws.join(".github/workflows")).unwrap();
    std::fs::write(ws.join(".github/workflows/ci.yml"), "name: ok\n").unwrap();
    git(&ws, &["add", "-A"]);
    git(&ws, &["commit", "-m", "update workflow"]);

    let (outcome, downgrade) = k
        .resolve_turn_outcome(
            aid,
            TurnId(1),
            Some(json!({ "Complete": { "kind": "CodeCandidate" } })),
            20,
        )
        .unwrap();
    assert!(matches!(outcome, TurnOutcome::AskHuman { .. }));
    assert_eq!(downgrade, Some(TurnDowngrade::ProtectedPath));
    assert_eq!(k.attempts[&aid].state, AttemptState::WaitingHuman);

    // TurnOutcomeResolved must carry downgrade = ProtectedPath.
    assert!(k.event_log().iter().any(|e| matches!(
        e.payload,
        KernelDomainEvent::TurnOutcomeResolved {
            downgrade: Some(TurnDowngrade::ProtectedPath),
            ..
        }
    )));

    // Pending manifest approval must be ProtectedPathWrite (not a stray Clarification card).
    let manifest = k.attempts[&aid]
        .pending_manifest
        .clone()
        .expect("expected ProtectedPathWrite pending_manifest");
    assert_eq!(manifest.action_class, ActionClass::ProtectedPathWrite);
    assert!(manifest
        .affected_paths
        .iter()
        .any(|p| p == ".github/workflows/ci.yml"));
    assert!(k.pending_question(aid).is_none());
    assert!(k.open_attention_keys().any(|key| {
        key.scope == AttentionScope::Attempt(aid) && key.kind == AttentionKind::Approval
    }));
    assert!(!k.open_attention_keys().any(|key| {
        key.scope == AttentionScope::Attempt(aid) && key.kind == AttentionKind::Clarification
    }));

    // Approving the card allows verify_and_merge to proceed and pass.
    let approval = decide(
        &mut k,
        &arbiter::ApproveOneShot {
            attempt_id: aid,
            request_id: manifest.request_id,
            expires_at_ms: 100_000,
        },
    );
    let _ = k
        .approve_one_shot(approval, aid, manifest.request_id, 100_000, 21)
        .unwrap();
    let sandbox = auto_select_sandbox(SandboxTier::NativeLightweight);
    if std::env::var_os("TOMO_VERIFY_SANDBOXED").is_some()
        && sandbox.tier() == SandboxTier::NativeLightweight
        && !ade_harness::seatbelt_can_apply()
    {
        eprintln!("SKIPPED(nested-seatbelt): v4_turn_outcome_protected_path");
        return;
    }
    let recipe = VerificationRecipe::new(
        "/bin/sh",
        vec![
            "-c".to_string(),
            "test -f .github/workflows/ci.yml && echo 'test result: ok. 1 passed; 0 failed'"
                .to_string(),
        ],
        Duration::from_secs(5),
        Some(1),
    );
    assert_eq!(
        k.verify_and_merge(aid, &recipe, sandbox.as_ref(), 22)
            .await
            .unwrap(),
        VerifyOutcome::Passed
    );
}

#[test]
fn f05_open_merge_intent_blocks_policy_complete_noncode() {
    let fx = Fixture::new();
    let mut k = fx.open();
    enable_autonomy(&mut k, false, true);
    let (wid, aid) = mk_work_and_attempt(&mut k, TrustLevel::InternalDerived);

    let intent = DurableMergeIntent {
        merge_operation_id: MergeOperationId(901),
        repo_instance_id: k.repo_instance_id.clone(),
        canonical_target_identity: TargetRef("refs/heads/main".into()),
        work_item_id: wid,
        attempt_id: aid,
        attempt_epoch: AttemptEpoch(1),
        old_oid: "0000000000000000000000000000000000000000".into(),
        candidate_oid: "1111111111111111111111111111111111111111".into(),
        tree_oid: "2222222222222222222222222222222222222222".into(),
        verification_context_digest: [0; 32],
        review_proof_digest: None,
        authorization_source: MergeAuthorization::Unattributed,
        policy_deps: k.action_policy_deps(aid).unwrap(),
    };
    k.record_merge_intent(intent, 19).unwrap();
    assert!(k.open_merge_intents().any(|i| i.work_item_id == wid));

    let (outcome, downgrade) = k
        .resolve_turn_outcome(
            aid,
            TurnId(1),
            Some(json!({ "Complete": { "kind": "NonCode" } })),
            20,
        )
        .unwrap();
    assert!(matches!(outcome, TurnOutcome::AskHuman { .. }));
    assert_eq!(downgrade, Some(TurnDowngrade::GuardFailed));
    assert_eq!(k.work_items[&wid].winner_attempt_id, None);
    assert_ne!(k.work_items[&wid].state, WorkState::Succeeded);
}
