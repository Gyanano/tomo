//! Policy proofs for autonomous turn continuation, non-code completion, and auto-merge
//! (`docs/ade-spec.md` v2.2 §3 Domain 1 B04, Domain 7 B20-B24, T1.5, T4.6, T7.5).
//!
//! None of these evaluators read `AutonomyGrant.text` or `TurnOutcome::AskHuman` free text (T4.6).

use std::collections::BTreeSet;

use ade_proto::{
    AttemptId, AutoMergeMode, PolicyDecisionKind, TargetRef, TrustLevel, WorkItemId,
};
use sha2::{Digest, Sha256};

use crate::capset::PolicyError;
use crate::envelope::{DepObject, PolicyEnvelope};
use crate::evidence::{PolicyDecisionProof, PolicyTarget};
use crate::protected_paths::{
    is_protected_branch, matches_target_pattern, normalize_branch_name,
};

/// Kernel-derived facts required to prove `PolicyDecisionKind::ContinueTurn` (B04).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContinueFacts {
    pub attempt_id: AttemptId,
    pub repo_instance_id: String,
    pub execution_trust: TrustLevel,
    pub budget_reserved: bool,
    pub protected_path_hit: bool,
    pub has_unknown_effect: bool,
    pub multiple_candidates: bool,
}

/// Kernel-derived facts required to prove `PolicyDecisionKind::CompleteNonCode` (B24, T1.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NonCodeFacts {
    pub attempt_id: AttemptId,
    pub work_item_id: WorkItemId,
    pub repo_instance_id: String,
    pub is_root_attempt: bool,
    pub execution_trust: TrustLevel,
    pub base_tree_oid: String,
    pub candidate_tree_oid: String,
    pub workspace_generation: u64,
    pub attempt_revision: u64,
    pub clean_snapshot: bool,
    pub single_candidate: bool,
    pub protected_path_hit: bool,
    pub has_unknown_effect: bool,
}

/// Kernel-derived facts required to prove `PolicyDecisionKind::EnqueueAutoMerge` (B20-B23, T7.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoMergeFacts {
    pub attempt_id: AttemptId,
    pub repo_instance_id: String,
    pub target_ref: TargetRef,
    pub candidate_oid: String,
    pub tree_oid: String,
    pub base_oid: String,
    pub execution_trust: TrustLevel,
    pub verified_passed: bool,
    pub verification_deps_valid: bool,
    pub review_approved: bool,
    pub review_independent: bool,
    pub review_family_distinct: bool,
    pub touches_entry_closure: bool,
    pub test_count_decreased: bool,
    pub added_skip: bool,
    pub test_config_changed: bool,
    pub protected_path_hit: bool,
    pub has_unknown_effect: bool,
}

fn put_str(h: &mut Sha256, s: &str) {
    h.update((s.len() as u64).to_be_bytes());
    h.update(s.as_bytes());
}

fn continue_digest(facts: &ContinueFacts) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"ADE-CONTINUE-TURN-V1\0");
    h.update(facts.attempt_id.0.to_be_bytes());
    put_str(&mut h, &facts.repo_instance_id);
    h.update([
        facts.execution_trust as u8,
        u8::from(facts.budget_reserved),
        u8::from(facts.protected_path_hit),
        u8::from(facts.has_unknown_effect),
        u8::from(facts.multiple_candidates),
    ]);
    h.finalize().into()
}

fn noncode_digest(facts: &NonCodeFacts) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"ADE-COMPLETE-NONCODE-V1\0");
    h.update(facts.attempt_id.0.to_be_bytes());
    h.update(facts.work_item_id.0.to_be_bytes());
    put_str(&mut h, &facts.repo_instance_id);
    put_str(&mut h, &facts.base_tree_oid);
    put_str(&mut h, &facts.candidate_tree_oid);
    h.update(facts.workspace_generation.to_be_bytes());
    h.update(facts.attempt_revision.to_be_bytes());
    h.update([
        u8::from(facts.is_root_attempt),
        facts.execution_trust as u8,
        u8::from(facts.clean_snapshot),
        u8::from(facts.single_candidate),
        u8::from(facts.protected_path_hit),
        u8::from(facts.has_unknown_effect),
    ]);
    h.finalize().into()
}

fn auto_merge_digest(facts: &AutoMergeFacts) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"ADE-ENQUEUE-AUTO-MERGE-V1\0");
    h.update(facts.attempt_id.0.to_be_bytes());
    put_str(&mut h, &facts.repo_instance_id);
    put_str(&mut h, &normalize_branch_name(&facts.target_ref.0));
    put_str(&mut h, &facts.base_oid);
    put_str(&mut h, &facts.candidate_oid);
    put_str(&mut h, &facts.tree_oid);
    h.update([
        facts.execution_trust as u8,
        u8::from(facts.verified_passed),
        u8::from(facts.verification_deps_valid),
        u8::from(facts.review_approved),
        u8::from(facts.review_independent),
        u8::from(facts.review_family_distinct),
        u8::from(facts.touches_entry_closure),
        u8::from(facts.test_count_decreased),
        u8::from(facts.added_skip),
        u8::from(facts.test_config_changed),
        u8::from(facts.protected_path_hit),
        u8::from(facts.has_unknown_effect),
    ]);
    h.finalize().into()
}

/// Proves that `policy` allows an autonomous follow-up turn (`B04`).
pub fn prove_continue_turn(
    policy: &PolicyEnvelope,
    facts: &ContinueFacts,
) -> Result<PolicyDecisionProof, PolicyError> {
    if !policy.auto_continue() {
        return Err(PolicyError::AutonomyDenied("auto_continue is disabled"));
    }
    if facts.execution_trust < TrustLevel::InternalDerived {
        return Err(PolicyError::TrustViolation("attempt trust is below InternalDerived"));
    }
    if !facts.budget_reserved {
        return Err(PolicyError::AutonomyDenied("root budget reservation is required"));
    }
    if facts.protected_path_hit {
        return Err(PolicyError::AutonomyDenied("protected path hit forces AskHuman"));
    }
    if facts.has_unknown_effect {
        return Err(PolicyError::AutonomyDenied("unknown effect forces AskHuman"));
    }
    if facts.multiple_candidates {
        return Err(PolicyError::AutonomyDenied("multiple candidates force AskHuman"));
    }
    let deps = policy
        .issue_deps(&DepObject::ContinueTurn, &BTreeSet::new())
        .ok_or(PolicyError::StalePolicyDeps)?;
    Ok(PolicyDecisionProof::issue(
        PolicyDecisionKind::ContinueTurn,
        facts.attempt_id,
        facts.repo_instance_id.clone(),
        PolicyTarget::Attempt(facts.attempt_id),
        continue_digest(facts),
        deps,
    ))
}

/// Proves that `policy` allows autonomous completion of a clean, empty-diff root attempt (`B24`, T1.5).
pub fn prove_complete_noncode(
    policy: &PolicyEnvelope,
    facts: &NonCodeFacts,
) -> Result<PolicyDecisionProof, PolicyError> {
    if !policy.auto_complete_noncode() {
        return Err(PolicyError::AutonomyDenied("auto_complete_noncode is disabled"));
    }
    if !facts.is_root_attempt {
        return Err(PolicyError::AutonomyDenied("only a root attempt may complete a work item"));
    }
    if facts.execution_trust < TrustLevel::InternalDerived {
        return Err(PolicyError::TrustViolation("attempt trust is below InternalDerived"));
    }
    if facts.base_tree_oid.is_empty() || facts.base_tree_oid != facts.candidate_tree_oid {
        return Err(PolicyError::AutonomyDenied("non-code completion requires unchanged tree oid"));
    }
    if !facts.clean_snapshot {
        return Err(PolicyError::AutonomyDenied("non-code completion requires a clean snapshot"));
    }
    if !facts.single_candidate {
        return Err(PolicyError::AutonomyDenied("multiple candidates force AskHuman"));
    }
    if facts.protected_path_hit {
        return Err(PolicyError::AutonomyDenied("protected path hit forces AskHuman"));
    }
    if facts.has_unknown_effect {
        return Err(PolicyError::AutonomyDenied("unknown effect forces AskHuman"));
    }
    let deps = policy
        .issue_deps(&DepObject::CompleteNonCode, &BTreeSet::new())
        .ok_or(PolicyError::StalePolicyDeps)?;
    Ok(PolicyDecisionProof::issue(
        PolicyDecisionKind::CompleteNonCode,
        facts.attempt_id,
        facts.repo_instance_id.clone(),
        PolicyTarget::WorkItem(facts.work_item_id),
        noncode_digest(facts),
        deps,
    ))
}

/// Proves that `policy` allows enqueueing an auto-merge into a non-protected branch (`B20-B23`, T7.5).
pub fn prove_enqueue_auto_merge(
    policy: &PolicyEnvelope,
    facts: &AutoMergeFacts,
) -> Result<PolicyDecisionProof, PolicyError> {
    let target_patterns = match policy.auto_merge() {
        AutoMergeMode::Off => {
            return Err(PolicyError::AutonomyDenied("auto_merge is disabled"));
        }
        AutoMergeMode::On { target_patterns } => target_patterns,
    };
    let canonical = normalize_branch_name(&facts.target_ref.0);
    if is_protected_branch(&facts.target_ref.0, policy.protected_branches()) {
        return Err(PolicyError::AutoMergeProtectedBranchDenied(
            facts.target_ref.0.clone(),
        ));
    }
    if !target_patterns
        .iter()
        .any(|pat| matches_target_pattern(pat, &canonical))
    {
        return Err(PolicyError::AutonomyDenied(
            "target branch does not match auto_merge target_patterns",
        ));
    }
    if facts.execution_trust < TrustLevel::InternalDerived {
        return Err(PolicyError::TrustViolation("attempt trust is below InternalDerived"));
    }
    if facts.base_oid.is_empty() || facts.candidate_oid.is_empty() || facts.tree_oid.is_empty() {
        return Err(PolicyError::AutonomyDenied("auto_merge requires concrete base/candidate/tree oids"));
    }
    if !facts.verified_passed || !facts.verification_deps_valid {
        return Err(PolicyError::AutonomyDenied("auto_merge requires valid passed verification"));
    }
    if !facts.review_approved || !facts.review_independent {
        return Err(PolicyError::AutonomyDenied("auto_merge requires independent approved review"));
    }
    if !facts.review_family_distinct {
        return Err(PolicyError::AutonomyDenied("auto_merge requires distinct reviewer model family"));
    }
    if facts.touches_entry_closure
        || facts.test_count_decreased
        || facts.added_skip
        || facts.test_config_changed
    {
        return Err(PolicyError::AutonomyDenied("auto_merge rejected due to verification tamper signal"));
    }
    if facts.protected_path_hit {
        return Err(PolicyError::AutonomyDenied("protected path hit forces AskHuman"));
    }
    if facts.has_unknown_effect {
        return Err(PolicyError::AutonomyDenied("unknown effect forces AskHuman"));
    }
    let normalized_target = TargetRef(canonical);
    let deps = policy
        .issue_deps(
            &DepObject::EnqueueAutoMerge(normalized_target.clone()),
            &BTreeSet::new(),
        )
        .ok_or(PolicyError::StalePolicyDeps)?;
    Ok(PolicyDecisionProof::issue(
        PolicyDecisionKind::EnqueueAutoMerge,
        facts.attempt_id,
        facts.repo_instance_id.clone(),
        PolicyTarget::TargetRef(normalized_target),
        auto_merge_digest(facts),
        deps,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::amendment::{check_amendment, review_amendment};
    use crate::capset::CapSet;
    use crate::envelope::PolicyChange;
    use ade_proto::{AuthMethod, SectionKey};

    fn base_policy() -> PolicyEnvelope {
        let mut p = PolicyEnvelope::new(
            CapSet::DEFAULT_LOCAL_SAFE,
            &TargetRef("refs/heads/main".into()),
        );
        p.track_target(&TargetRef("refs/heads/ade/int".into()));
        p
    }

    fn continue_facts() -> ContinueFacts {
        ContinueFacts {
            attempt_id: AttemptId(1),
            repo_instance_id: "repo-1".into(),
            execution_trust: TrustLevel::InternalDerived,
            budget_reserved: true,
            protected_path_hit: false,
            has_unknown_effect: false,
            multiple_candidates: false,
        }
    }

    fn noncode_facts() -> NonCodeFacts {
        NonCodeFacts {
            attempt_id: AttemptId(1),
            work_item_id: WorkItemId(10),
            repo_instance_id: "repo-1".into(),
            is_root_attempt: true,
            execution_trust: TrustLevel::InternalDerived,
            base_tree_oid: "tree-a".into(),
            candidate_tree_oid: "tree-a".into(),
            workspace_generation: 2,
            attempt_revision: 3,
            clean_snapshot: true,
            single_candidate: true,
            protected_path_hit: false,
            has_unknown_effect: false,
        }
    }

    fn merge_facts() -> AutoMergeFacts {
        AutoMergeFacts {
            attempt_id: AttemptId(1),
            repo_instance_id: "repo-1".into(),
            target_ref: TargetRef("refs/heads/ade/int".into()),
            candidate_oid: "cand-1".into(),
            tree_oid: "tree-1".into(),
            base_oid: "base-1".into(),
            execution_trust: TrustLevel::InternalDerived,
            verified_passed: true,
            verification_deps_valid: true,
            review_approved: true,
            review_independent: true,
            review_family_distinct: true,
            touches_entry_closure: false,
            test_count_decreased: false,
            added_skip: false,
            test_config_changed: false,
            protected_path_hit: false,
            has_unknown_effect: false,
        }
    }

    #[test]
    fn continue_turn_enforces_every_guard() {
        let p_off = base_policy();
        assert!(prove_continue_turn(&p_off, &continue_facts()).is_err());

        let p_on = p_off
            .amend(PolicyChange {
                auto_continue: Some(true),
                ..Default::default()
            })
            .unwrap();
        let proof = prove_continue_turn(&p_on, &continue_facts()).unwrap();
        let deps = p_on
            .deps_digest(&crate::envelope::dep_keys(&DepObject::ContinueTurn, &BTreeSet::new()).unwrap());
        assert!(proof
            .verify(
                PolicyDecisionKind::ContinueTurn,
                AttemptId(1),
                "repo-1",
                &PolicyTarget::Attempt(AttemptId(1)),
                &continue_digest(&continue_facts()),
                deps,
            )
            .is_ok());

        for mutate in [
            |f: &mut ContinueFacts| f.execution_trust = TrustLevel::UntrustedExternal,
            |f: &mut ContinueFacts| f.budget_reserved = false,
            |f: &mut ContinueFacts| f.protected_path_hit = true,
            |f: &mut ContinueFacts| f.has_unknown_effect = true,
            |f: &mut ContinueFacts| f.multiple_candidates = true,
        ] {
            let mut f = continue_facts();
            mutate(&mut f);
            assert!(prove_continue_turn(&p_on, &f).is_err());
        }
    }

    #[test]
    fn complete_noncode_enforces_every_guard() {
        let p_off = base_policy();
        assert!(prove_complete_noncode(&p_off, &noncode_facts()).is_err());

        let p_on = p_off
            .amend(PolicyChange {
                auto_complete_noncode: Some(true),
                ..Default::default()
            })
            .unwrap();
        assert!(prove_complete_noncode(&p_on, &noncode_facts()).is_ok());

        for mutate in [
            |f: &mut NonCodeFacts| f.is_root_attempt = false,
            |f: &mut NonCodeFacts| f.execution_trust = TrustLevel::UntrustedExternal,
            |f: &mut NonCodeFacts| f.candidate_tree_oid = "tree-b".into(),
            |f: &mut NonCodeFacts| f.clean_snapshot = false,
            |f: &mut NonCodeFacts| f.single_candidate = false,
            |f: &mut NonCodeFacts| f.protected_path_hit = true,
            |f: &mut NonCodeFacts| f.has_unknown_effect = true,
        ] {
            let mut f = noncode_facts();
            mutate(&mut f);
            assert!(prove_complete_noncode(&p_on, &f).is_err());
        }
    }

    #[test]
    fn auto_merge_rejects_protected_branches_and_enforces_guards() {
        let p_off = base_policy();
        assert!(prove_enqueue_auto_merge(&p_off, &merge_facts()).is_err());

        // Protected branch and case alias are rejected at amendment time.
        for bad in ["main", "refs/heads/Main", "master", "release/*", "ade/../main"] {
            let res = p_off.amend(PolicyChange {
                auto_merge: Some(AutoMergeMode::On {
                    target_patterns: vec![bad.into()],
                }),
                ..Default::default()
            });
            assert!(
                matches!(res, Err(PolicyError::AutoMergeProtectedBranchDenied(_))),
                "{bad}: {res:?}"
            );
        }

        let p_on = p_off
            .amend(PolicyChange {
                auto_merge: Some(AutoMergeMode::On {
                    target_patterns: vec!["ade/*".into()],
                }),
                ..Default::default()
            })
            .unwrap();
        let review = review_amendment(&p_off, &p_on, None);
        assert!(review.delta_auto.auto_merge);
        assert!(review.presence_required);
        assert_eq!(review.changed_sections, vec![SectionKey::Autonomy]);
        assert!(matches!(
            check_amendment(&p_off, &p_on, p_off.revision(), None, AuthMethod::ChannelSession),
            Err(PolicyError::PresenceRequired)
        ));
        assert!(check_amendment(&p_off, &p_on, p_off.revision(), None, AuthMethod::Presence).is_ok());

        assert!(prove_enqueue_auto_merge(&p_on, &merge_facts()).is_ok());

        for mutate in [
            |f: &mut AutoMergeFacts| f.target_ref = TargetRef("refs/heads/Main".into()),
            |f: &mut AutoMergeFacts| f.target_ref = TargetRef("refs/heads/other".into()),
            |f: &mut AutoMergeFacts| f.execution_trust = TrustLevel::UntrustedExternal,
            |f: &mut AutoMergeFacts| f.verified_passed = false,
            |f: &mut AutoMergeFacts| f.verification_deps_valid = false,
            |f: &mut AutoMergeFacts| f.review_approved = false,
            |f: &mut AutoMergeFacts| f.review_independent = false,
            |f: &mut AutoMergeFacts| f.review_family_distinct = false,
            |f: &mut AutoMergeFacts| f.touches_entry_closure = true,
            |f: &mut AutoMergeFacts| f.test_count_decreased = true,
            |f: &mut AutoMergeFacts| f.added_skip = true,
            |f: &mut AutoMergeFacts| f.test_config_changed = true,
            |f: &mut AutoMergeFacts| f.protected_path_hit = true,
            |f: &mut AutoMergeFacts| f.has_unknown_effect = true,
        ] {
            let mut f = merge_facts();
            mutate(&mut f);
            assert!(prove_enqueue_auto_merge(&p_on, &f).is_err());
        }
    }

    #[test]
    fn widening_noncode_requires_presence_and_changes_autonomy_digest() {
        let p_off = base_policy();
        let p_on = p_off
            .amend(PolicyChange {
                auto_complete_noncode: Some(true),
                ..Default::default()
            })
            .unwrap();
        let review = review_amendment(&p_off, &p_on, None);
        assert!(review.delta_auto.auto_complete_noncode);
        assert!(review.presence_required);
        assert_eq!(review.changed_sections, vec![SectionKey::Autonomy]);
        assert!(matches!(
            check_amendment(&p_off, &p_on, p_off.revision(), None, AuthMethod::ChannelSession),
            Err(PolicyError::PresenceRequired)
        ));
    }

    #[test]
    fn replay_does_not_enable_noncode_or_auto_merge_without_presence() {
        let mut p = base_policy();
        p.replay_amendment(
            2,
            PolicyChange {
                auto_complete_noncode: Some(true),
                auto_merge: Some(AutoMergeMode::On {
                    target_patterns: vec!["ade/*".into()],
                }),
                ..Default::default()
            },
            false,
        );
        assert!(!p.auto_complete_noncode());
        assert_eq!(p.auto_merge(), &AutoMergeMode::Off);

        p.replay_amendment(
            3,
            PolicyChange {
                auto_complete_noncode: Some(true),
                auto_merge: Some(AutoMergeMode::On {
                    target_patterns: vec!["ade/*".into(), "main".into()],
                }),
                ..Default::default()
            },
            true,
        );
        assert!(p.auto_complete_noncode());
        assert_eq!(
            p.auto_merge(),
            &AutoMergeMode::On {
                target_patterns: vec!["ade/*".into()],
            }
        );
    }
}
