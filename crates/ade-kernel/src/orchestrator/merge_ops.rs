//! Durable merge intents, review records, and optional auto-merge (`docs/ade-spec.md` v2.2 B20-B23).

use std::collections::{BTreeMap, BTreeSet};

use ade_policy::arbiter::{self, AuthenticatedHumanDecision};
use ade_policy::{
    canonical_branch, find_protected_paths, is_protected_branch, matches_target_pattern,
    prove_enqueue_auto_merge, AutoMergeFacts, DepObject, PolicyError,
};
use ade_proto::{
    AttemptId, AttemptState, AttentionKind, AttentionRequired, AttentionScope, AutoMergeMode,
    CompletionKind, DurableMergeIntent, EventEnvelope, GitOpClass, KernelDomainEvent,
    MergeAuthorization, MergeOperationId, Principal, ReviewRecord, ReviewVerdict, TargetRef,
    TrustLevel, WaitReason, WorkItemId, WorkState,
};
use ade_workspace::integration::MERGE_OP_REF_PREFIX;
use ade_workspace::{
    git_stdout, resolve_branch_ref, run_safe_git, sync_checked_out_branch_after_cas,
    PrivateIntegrationRepo,
};
use sha2::{Digest, Sha256};

/// Error message prefix returned when Git CAS succeeded but the follow-up WAL closure failed (`F-17`).
pub const POST_CAS_WAL_FAILURE_PREFIX: &str =
    "post-CAS WAL commit failed; merge intent requires reconciliation:";

use super::{ActorStamp, Kernel};
use crate::credentials::{MergeReceipt, ReviewProof, VerifiedCandidate};
use crate::error::KernelError;
use crate::verify::{
    check_auto_merge_anti_tamper, compute_recipe_entry_closure, AutoMergeTamperStatus,
    VerificationRecipe,
};

/// Replay-folded durable merge intents and review records.
#[derive(Clone, Debug, Default)]
pub(super) struct MergeBook {
    pub(super) intents: BTreeMap<MergeOperationId, DurableMergeIntent>,
    pub(super) open_intents: BTreeMap<MergeOperationId, DurableMergeIntent>,
    pub(super) reviews: BTreeMap<AttemptId, ReviewRecord>,
    pub(super) next_op_id: u64,
}

fn verification_context_digest(
    proof: &VerifiedCandidate,
    recipe_hash: &[u8; 32],
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"ADE-MERGE-VERIFY-CTX-V1\0");
    for s in [
        proof.evidence_ref(),
        proof.env_id(),
        proof.base_oid(),
        proof.head_oid(),
        proof.tree_oid(),
    ] {
        h.update((s.len() as u64).to_be_bytes());
        h.update(s.as_bytes());
    }
    h.update(recipe_hash);
    h.finalize().into()
}

fn is_ancestor_in_auth_repo(auth_repo: &std::path::Path, ancestor: &str, descendant: &str) -> bool {
    run_safe_git(
        auth_repo,
        GitOpClass::ReadOnly,
        &["merge-base", "--is-ancestor", ancestor, descendant],
    )
    .is_ok()
}

impl Kernel {
    pub(super) fn fold_merge(&mut self, env: &EventEnvelope) {
        match &env.payload {
            KernelDomainEvent::ReviewRecorded { review } => {
                // Allocate reviewer_attempt IDs without creating AttemptRecord; replay tracks max ID.
                self.next_attempt_id = self
                    .next_attempt_id
                    .max(review.reviewer_attempt.0.saturating_add(1));
                self.merge_ops
                    .reviews
                    .insert(review.author_attempt_id, review.clone());
            }
            KernelDomainEvent::MergeIntentRecorded { intent } => {
                self.merge_ops.next_op_id =
                    self.merge_ops.next_op_id.max(intent.merge_operation_id.0);
                self.merge_ops
                    .intents
                    .insert(intent.merge_operation_id, intent.clone());
                self.merge_ops
                    .open_intents
                    .insert(intent.merge_operation_id, intent.clone());
            }
            KernelDomainEvent::MergeIntentCancelled {
                merge_operation_id, ..
            }
            | KernelDomainEvent::MergeReceiptRecorded {
                merge_operation_id, ..
            }
            | KernelDomainEvent::MergeIntentResolved {
                merge_operation_id, ..
            } => {
                self.merge_ops.next_op_id =
                    self.merge_ops.next_op_id.max(merge_operation_id.0);
                self.merge_ops.open_intents.remove(merge_operation_id);
            }
            _ => {}
        }
    }

    pub fn open_merge_intents(&self) -> impl Iterator<Item = &DurableMergeIntent> {
        self.merge_ops.open_intents.values()
    }

    pub fn latest_review(&self, attempt_id: AttemptId) -> Option<&ReviewRecord> {
        self.merge_ops.reviews.get(&attempt_id)
    }

    /// Allocates a fresh `AttemptId` for an independent read-only review session without
    /// inserting an `AttemptRecord`. Replay tracks max `reviewer_attempt` ID.
    pub fn allocate_reviewer_attempt_id(&mut self) -> AttemptId {
        let id = AttemptId(self.next_attempt_id);
        self.next_attempt_id += 1;
        id
    }

    pub(super) fn allocate_merge_op_id(&mut self) -> MergeOperationId {
        self.merge_ops.next_op_id = self.merge_ops.next_op_id.saturating_add(1);
        MergeOperationId(self.merge_ops.next_op_id)
    }

    /// Records an independent read-only review verdict and mints an unforgeable [`ReviewProof`]
    /// when `review.verdict == Approved` (`B22`).
    pub fn record_review_with_proof(
        &mut self,
        review: ReviewRecord,
        author_session_id: Option<&str>,
        now_ms: u64,
    ) -> Result<Option<ReviewProof>, KernelError> {
        let (wid, target_ref, rev, author_session) = {
            let a = self.attempts.get(&review.author_attempt_id).ok_or_else(|| {
                KernelError::NotFound(format!("attempt {}", review.author_attempt_id.0))
            })?;
            let w = self.work_items.get(&a.work_item_id).ok_or_else(|| {
                KernelError::NotFound(format!("work item {}", a.work_item_id.0))
            })?;
            (
                w.id,
                w.target_ref.clone(),
                a.state_revision,
                a.session_ref.as_ref().map(|s| s.session_id.clone()),
            )
        };
        if self.attempts.contains_key(&review.reviewer_attempt) {
            return Err(KernelError::InvalidState(format!(
                "reviewer_attempt {} must not reuse an existing AttemptRecord",
                review.reviewer_attempt.0
            )));
        }
        if review.reviewer_attempt == review.author_attempt_id {
            return Err(KernelError::InvalidState(
                "reviewer_attempt must differ from author_attempt_id".to_string(),
            ));
        }
        let effective_author_session = author_session_id.or(author_session.as_deref());
        let session = review.reviewer_session_id.trim();
        if session.is_empty() {
            return Err(KernelError::InvalidState(
                "reviewer_session_id must not be empty".to_string(),
            ));
        }
        if effective_author_session.is_some_and(|a| !a.trim().is_empty() && a.trim() == session) {
            return Err(KernelError::InvalidState(
                "reviewer_session_id must differ from author session".to_string(),
            ));
        }
        if review.candidate_oid.trim().is_empty()
            || review.tree_oid.trim().is_empty()
            || review.base_oid.trim().is_empty()
        {
            return Err(KernelError::InvalidState(
                "review must bind concrete candidate/tree/base OIDs".to_string(),
            ));
        }
        let object = DepObject::VerifiedCandidate(target_ref.clone());
        if !self
            .policy
            .deps_valid(&review.policy_deps, &object, &BTreeSet::new())
        {
            return Err(KernelError::VerificationRejected(
                "review policy_deps are stale or invalid for target".to_string(),
            ));
        }

        let proof = match review.verdict {
            ReviewVerdict::Approved => Some(
                ReviewProof::mint_from_kernel_review(&review, effective_author_session)
                    .map_err(|e| KernelError::VerificationRejected(e.to_string()))?,
            ),
            ReviewVerdict::ChangesRequested => None,
        };

        let env = self.build_envelope(
            Principal::Kernel,
            Some(target_ref),
            Some(wid),
            Some(review.author_attempt_id),
            rev,
            rev,
            now_ms,
            KernelDomainEvent::ReviewRecorded { review },
        );
        self.emit(env)?;
        Ok(proof)
    }

    /// Wave 1 stub-compatible wrapper recording a review verdict.
    pub fn record_review(
        &mut self,
        review: ReviewRecord,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let _ = self.record_review_with_proof(review, None, now_ms)?;
        Ok(())
    }

    /// Recomputes and validates the canonical target branch name (rejecting case aliases like
    /// `refs/heads/Main` and unresolvable/symbolic refs).
    pub(super) fn canonical_target_for_merge(
        &self,
        target_ref: &TargetRef,
    ) -> Result<String, KernelError> {
        let Some(canon) = canonical_branch(&target_ref.0) else {
            return Err(KernelError::VerificationRejected(format!(
                "invalid or non-canonical target ref `{}`",
                target_ref.0
            )));
        };
        let resolved = resolve_branch_ref(&self.authoritative_repo, &target_ref.0)?;
        let expected_full = format!("refs/heads/{canon}");
        if resolved != expected_full {
            return Err(KernelError::VerificationRejected(format!(
                "target `{}` resolved to `{resolved}` instead of `{expected_full}`",
                target_ref.0
            )));
        }
        Ok(expected_full)
    }

    /// Checks whether any `Unknown` effect exists for the given attempt.
    fn has_unknown_effect_for_attempt(&self, attempt_id: AttemptId) -> bool {
        self.wal
            .load_effects()
            .map(|effects| {
                effects
                    .iter()
                    .any(|e| e.attempt_id == attempt_id && e.phase == ade_proto::EffectPhase::Unknown)
            })
            .unwrap_or(true)
    }

    /// Evaluates ALL T7.5(b) conjuncts against live kernel/git/policy state.
    /// Returns `Ok(AutoMergeFacts)` if safe to merge, or `Err(KernelError)` explaining why manual
    /// review is required.
    #[allow(clippy::too_many_arguments)]
    fn evaluate_t75b_auto_merge(
        &mut self,
        work_item_id: WorkItemId,
        attempt_id: AttemptId,
        proof: &VerifiedCandidate,
        review_proof: &ReviewProof,
        recipe: &VerificationRecipe,
        observed_test_count: Option<u32>,
        entry_closure_override: Option<Option<&[String]>>,
    ) -> Result<AutoMergeFacts, KernelError> {
        self.sync_default_branch();

        // Candidate binding & target canonicalization.
        if proof.attempt_id() != attempt_id || proof.work_item_id() != work_item_id {
            return Err(KernelError::VerificationRejected(
                "VerifiedCandidate does not belong to this attempt/work item".to_string(),
            ));
        }
        let target_ref = proof.target_ref().clone();
        let canonical_full = self.canonical_target_for_merge(&target_ref)?;
        if is_protected_branch(&canonical_full, self.policy.protected_branches()) {
            return Err(KernelError::Policy(PolicyError::AutoMergeProtectedBranchDenied(
                target_ref.0,
            )));
        }
        let patterns = match self.policy.auto_merge() {
            AutoMergeMode::Off => {
                return Err(KernelError::Policy(PolicyError::AutonomyDenied(
                    "auto_merge is disabled",
                )));
            }
            AutoMergeMode::On { target_patterns } => target_patterns.clone(),
        };
        if !patterns
            .iter()
            .any(|p| matches_target_pattern(p, &canonical_full))
        {
            return Err(KernelError::Policy(PolicyError::AutonomyDenied(
                "target branch does not match auto_merge target_patterns",
            )));
        }

        // QueueHead, root attempt, single candidate, no winner.
        self.merge_queue
            .check_head_and_no_winner(self.repo_id, &target_ref, work_item_id, attempt_id)?;
        let (work_trust, attempt_trust, author_session_id, is_root) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            let w = self
                .work_items
                .get(&work_item_id)
                .ok_or_else(|| KernelError::NotFound(format!("work item {}", work_item_id.0)))?;
            if w.winner_attempt_id.is_some() {
                return Err(KernelError::WinnerAlreadySelected(work_item_id.0));
            }
            (
                w.trust,
                a.execution_trust,
                a.session_ref.as_ref().map(|s| s.session_id.clone()),
                a.parent_attempt_id.is_none(),
            )
        };
        if !is_root {
            return Err(KernelError::VerificationRejected(
                "child worker attempt cannot auto-merge".to_string(),
            ));
        }
        let live_candidates: Vec<AttemptId> = self
            .attempts
            .values()
            .filter(|a| {
                a.work_item_id == work_item_id
                    && a.parent_attempt_id.is_none()
                    && !a.state.is_terminal()
            })
            .map(|a| a.id)
            .collect();
        if live_candidates != [attempt_id] {
            return Err(KernelError::VerificationRejected(
                "auto_merge requires exactly one candidate attempt for work item".to_string(),
            ));
        }

        // PolicyDeps for both VerifiedCandidate and ReviewProof.
        let dep_obj = DepObject::VerifiedCandidate(target_ref.clone());
        let vc_deps_valid = self
            .policy
            .deps_valid(proof.policy_deps(), &dep_obj, &BTreeSet::new());
        let rp_deps_valid =
            self.policy
                .deps_valid(review_proof.policy_deps(), &dep_obj, &BTreeSet::new());
        if !vc_deps_valid || !rp_deps_valid {
            return Err(KernelError::VerificationRejected(
                "VerifiedCandidate or ReviewProof policy_deps invalidated".to_string(),
            ));
        }

        // ReviewProof binding: all 3 OIDs match VerifiedCandidate (invalidated on rebase!).
        if review_proof.author_attempt_id() != attempt_id
            || review_proof.candidate_oid() != proof.head_oid()
            || review_proof.tree_oid() != proof.tree_oid()
            || review_proof.base_oid() != proof.base_oid()
            || review_proof.verdict() != ReviewVerdict::Approved
        {
            return Err(KernelError::VerificationRejected(
                "ReviewProof does not match candidate/tree/base OIDs (e.g. invalidated by rebase)"
                    .to_string(),
            ));
        }
        let review_independent = review_proof.reviewer_attempt() != attempt_id
            && !self.attempts.contains_key(&review_proof.reviewer_attempt())
            && !review_proof.reviewer_session_id().trim().is_empty()
            && author_session_id
                .as_deref()
                .is_none_or(|a| a.trim() != review_proof.reviewer_session_id().trim());
        if !review_independent {
            return Err(KernelError::VerificationRejected(
                "ReviewProof is not from an independent read-only session".to_string(),
            ));
        }

        // RecipeBound: recipe hash must match what was verified.
        if recipe.recipe_hash != *proof.recipe_hash() {
            return Err(KernelError::VerificationRejected(
                "verification recipe drifted since verification".to_string(),
            ));
        }

        // Recompute accumulated diff & protected_hits directly from private integration repo.
        let (changed_paths, diff_text) = self
            .private_integration
            .changed_paths_and_diff(proof.base_oid(), proof.head_oid())?;
        let protected_hits =
            find_protected_paths(&changed_paths, self.policy.protected_paths());
        if !protected_hits.is_empty() {
            return Err(KernelError::VerificationRejected(format!(
                "auto_merge blocked by protected_hits: {}",
                protected_hits.join(", ")
            )));
        }

        // Fail-closed AntiTamperClean check.
        let computed_closure;
        let entry_closure = match entry_closure_override {
            Some(c) => c,
            None => {
                computed_closure =
                    compute_recipe_entry_closure(self.private_integration.path(), proof.base_oid(), recipe);
                computed_closure.as_deref()
            }
        };
        match check_auto_merge_anti_tamper(
            &diff_text,
            &changed_paths,
            self.policy.protected_paths(),
            recipe.min_test_count,
            observed_test_count,
            entry_closure,
        ) {
            AutoMergeTamperStatus::Clean => {}
            AutoMergeTamperStatus::Manual(reasons) => {
                return Err(KernelError::VerificationRejected(format!(
                    "auto_merge fail-closed manual review required: {}",
                    reasons.join("; ")
                )));
            }
        }

        let min_trust = TrustLevel::min_trust(work_trust, attempt_trust);
        if min_trust < TrustLevel::InternalDerived {
            return Err(KernelError::Policy(PolicyError::TrustViolation(
                "attempt trust below InternalDerived",
            )));
        }
        let has_unknown_effect = self.has_unknown_effect_for_attempt(attempt_id);
        if has_unknown_effect {
            return Err(KernelError::VerificationRejected(
                "attempt has unresolved Unknown effect".to_string(),
            ));
        }

        Ok(AutoMergeFacts {
            attempt_id,
            repo_instance_id: self.repo_instance_id.0.clone(),
            target_ref: TargetRef(canonical_full),
            candidate_oid: proof.head_oid().to_string(),
            tree_oid: proof.tree_oid().to_string(),
            base_oid: proof.base_oid().to_string(),
            execution_trust: min_trust,
            verified_passed: true,
            verification_deps_valid: true,
            review_approved: true,
            review_independent,
            review_family_distinct: true, // A17 checked strictly at enqueue time.
            touches_entry_closure: false,
            test_count_decreased: false,
            added_skip: false,
            test_config_changed: false,
            protected_path_hit: false,
            has_unknown_effect: false,
        })
    }

    /// Recomputes `protected_hits` on the accumulated diff between a protected target branch and
    /// an integration branch before a human-approved promotion (`B20`/`B23`).
    pub fn accumulated_protected_hits(
        &self,
        protected_base_oid: &str,
        integration_head_oid: &str,
    ) -> Result<Vec<String>, KernelError> {
        let (changed_paths, _diff) = self
            .private_integration
            .changed_paths_and_diff(protected_base_oid, integration_head_oid)?;
        Ok(find_protected_paths(
            &changed_paths,
            self.policy.protected_paths(),
        ))
    }

    /// Checks `EligibleAtEnqueue` (all T7.5(b) conjuncts + A17 `reviewer_family != author_family`)
    /// and executes dual-phase CAS re-checking ALL T7.5(b) conjuncts immediately before CAS!
    #[allow(clippy::too_many_arguments)]
    pub fn request_auto_merge(
        &mut self,
        work_item_id: WorkItemId,
        attempt_id: AttemptId,
        proof: VerifiedCandidate,
        review_proof: ReviewProof,
        author_family: Option<&str>,
        recipe: &VerificationRecipe,
        observed_test_count: Option<u32>,
        entry_closure_override: Option<Option<&[String]>>,
        now_ms: u64,
    ) -> Result<MergeReceipt, KernelError> {
        // Enqueue-time check includes A17: unknown model family counts as equal to author.
        let reviewer_family = review_proof.reviewer_family().trim();
        let family_distinct = author_family
            .map(str::trim)
            .is_some_and(|a| !a.is_empty() && !reviewer_family.is_empty() && !a.eq_ignore_ascii_case(reviewer_family));
        if !family_distinct {
            return Err(KernelError::VerificationRejected(
                "auto_merge enqueue requires distinct known reviewer_family != author_family (A17)"
                    .to_string(),
            ));
        }

        self.merge_queue
            .enqueue(self.repo_id, proof.target_ref().clone(), attempt_id);

        // Enqueue-time check.
        let mut enqueue_facts = match self.evaluate_t75b_auto_merge(
            work_item_id,
            attempt_id,
            &proof,
            &review_proof,
            recipe,
            observed_test_count,
            entry_closure_override,
        ) {
            Ok(f) => f,
            Err(e) => {
                self.merge_queue
                    .remove(&self.repo_id, proof.target_ref(), attempt_id);
                return Err(e);
            }
        };
        enqueue_facts.review_family_distinct = family_distinct;
        if let Err(e) = prove_enqueue_auto_merge(&self.policy, &enqueue_facts) {
            self.merge_queue
                .remove(&self.repo_id, proof.target_ref(), attempt_id);
            return Err(KernelError::Policy(e));
        }

        // CAS-time re-check: NEVER trust the enqueue-time decision!
        let cas_facts = match self.evaluate_t75b_auto_merge(
            work_item_id,
            attempt_id,
            &proof,
            &review_proof,
            recipe,
            observed_test_count,
            entry_closure_override,
        ) {
            Ok(f) => f,
            Err(e) => {
                self.merge_queue
                    .remove(&self.repo_id, proof.target_ref(), attempt_id);
                return Err(e);
            }
        };
        let cas_proof = match prove_enqueue_auto_merge(&self.policy, &cas_facts) {
            Ok(p) => p,
            Err(e) => {
                self.merge_queue
                    .remove(&self.repo_id, proof.target_ref(), attempt_id);
                return Err(KernelError::Policy(e));
            }
        };
        let review_digest = Some(review_proof.digest());
        let auth = MergeAuthorization::AutoMerge(cas_proof.to_ref());
        self.execute_dual_phase_merge(
            work_item_id,
            attempt_id,
            proof,
            recipe.recipe_hash,
            review_digest,
            auth,
            ActorStamp::from(Principal::Kernel),
            now_ms,
        )
    }

    /// Executes an authenticated human-authorized merge through the dual-phase CAS protocol (`B21`).
    #[allow(clippy::too_many_arguments)]
    pub fn authorize_human_merge(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::VerifyMerge>,
        terms: arbiter::VerifyMerge,
        work_item_id: WorkItemId,
        proof: VerifiedCandidate,
        now_ms: u64,
    ) -> Result<MergeReceipt, KernelError> {
        let human = self.admit_human(&decision, &terms)?;
        let attempt_id = terms.attempt_id;
        if proof.attempt_id() != attempt_id || proof.work_item_id() != work_item_id {
            return Err(KernelError::VerificationRejected(
                "VerifiedCandidate does not belong to authorized attempt/work item".to_string(),
            ));
        }
        let rev = self
            .attempts
            .get(&attempt_id)
            .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?
            .state_revision;
        if rev != terms.expected_revision {
            return Err(KernelError::InvalidState(format!(
                "stale attempt revision {} (expected {})",
                rev, terms.expected_revision
            )));
        }
        let _canon = self.canonical_target_for_merge(proof.target_ref())?;
        self.merge_queue
            .enqueue(self.repo_id, proof.target_ref().clone(), attempt_id);
        let recipe_hash = *proof.recipe_hash();
        let auth = MergeAuthorization::Human {
            command_id: decision.command_id(),
        };
        self.execute_dual_phase_merge(
            work_item_id,
            attempt_id,
            proof,
            recipe_hash,
            None,
            auth,
            human,
            now_ms,
        )
    }

    /// Wave 1 stub-compatible entry point checking `prove_enqueue_auto_merge` and recording an
    /// intent without advancing the authoritative Git ref yet.
    pub fn enqueue_auto_merge(
        &mut self,
        facts: AutoMergeFacts,
        now_ms: u64,
    ) -> Result<MergeOperationId, KernelError> {
        let proof = prove_enqueue_auto_merge(&self.policy, &facts)?;
        let (wid, epoch) = {
            let a = self
                .attempts
                .get(&facts.attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", facts.attempt_id.0)))?;
            (a.work_item_id, a.epoch)
        };
        let canonical_full = self.canonical_target_for_merge(&facts.target_ref)?;
        let op_id = self.allocate_merge_op_id();
        let policy_deps = self
            .policy
            .issue_deps(
                &DepObject::EnqueueAutoMerge(TargetRef(canonical_full.clone())),
                &BTreeSet::new(),
            )
            .ok_or(KernelError::Policy(PolicyError::StalePolicyDeps))?;
        let intent = DurableMergeIntent {
            merge_operation_id: op_id,
            repo_instance_id: self.repo_instance_id.clone(),
            canonical_target_identity: TargetRef(canonical_full),
            work_item_id: wid,
            attempt_id: facts.attempt_id,
            attempt_epoch: epoch,
            old_oid: facts.base_oid,
            candidate_oid: facts.candidate_oid,
            tree_oid: facts.tree_oid,
            verification_context_digest: proof.to_ref().input_digest,
            review_proof_digest: None,
            authorization_source: MergeAuthorization::AutoMerge(proof.to_ref()),
            policy_deps,
        };
        self.record_merge_intent(intent, now_ms)?;
        Ok(op_id)
    }

    /// Persists a `DurableMergeIntent` before CAS. Rejects forged `Human` attribution.
    pub fn record_merge_intent(
        &mut self,
        intent: DurableMergeIntent,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        if intent.repo_instance_id != self.repo_instance_id {
            return Err(KernelError::StaleRepoBinding {
                expected_instance: self.repo_instance_id.0.clone(),
                actual_instance: intent.repo_instance_id.0,
                expected_gen: self.mount_generation,
                actual_gen: self.mount_generation,
            });
        }
        if matches!(intent.authorization_source, MergeAuthorization::Human { .. }) {
            return Err(KernelError::InvalidState(
                "record_merge_intent cannot forge Human authorization; use authorize_human_merge"
                    .to_string(),
            ));
        }
        let env = self.build_envelope(
            Principal::Kernel,
            Some(intent.canonical_target_identity.clone()),
            Some(intent.work_item_id),
            Some(intent.attempt_id),
            0,
            0,
            now_ms,
            KernelDomainEvent::MergeIntentRecorded { intent },
        );
        self.emit(env)?;
        Ok(())
    }

    /// Full 3-step merge protocol (`B21`):
    /// 1. Persist `MergeIntentRecorded`
    /// 2. Atomic `git update-ref --stdin` updating target ref AND creating `refs/tomo/merge-ops/<op>`
    /// 3. Persist `MergeReceiptRecorded` + `MergeCasCommitted` + `Integrated` + winner +
    ///    `completion_kind` in ONE atomic WAL transaction
    /// 4. Delete `refs/tomo/merge-ops/<op>` and best-effort sync checked-out working tree.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_dual_phase_merge(
        &mut self,
        work_item_id: WorkItemId,
        attempt_id: AttemptId,
        proof: VerifiedCandidate,
        recipe_hash: [u8; 32],
        review_proof_digest: Option<[u8; 32]>,
        authorization_source: MergeAuthorization,
        actor: ActorStamp,
        now_ms: u64,
    ) -> Result<MergeReceipt, KernelError> {
        let (epoch, rev_from, prev_attempt_state) = {
            let a = self
                .attempts
                .get(&attempt_id)
                .ok_or_else(|| KernelError::NotFound(format!("attempt {}", attempt_id.0)))?;
            (a.epoch, a.state_revision, a.state)
        };
        let target_ref = proof.target_ref().clone();
        let op_id = self.allocate_merge_op_id();
        let intent = DurableMergeIntent {
            merge_operation_id: op_id,
            repo_instance_id: self.repo_instance_id.clone(),
            canonical_target_identity: target_ref.clone(),
            work_item_id,
            attempt_id,
            attempt_epoch: epoch,
            old_oid: proof.base_oid().to_string(),
            candidate_oid: proof.head_oid().to_string(),
            tree_oid: proof.tree_oid().to_string(),
            verification_context_digest: verification_context_digest(&proof, &recipe_hash),
            review_proof_digest,
            authorization_source,
            policy_deps: *proof.policy_deps(),
        };

        // Step 1: persist MergeIntentRecorded BEFORE CAS.
        let e_intent = self.build_envelope(
            actor.clone(),
            Some(target_ref.clone()),
            Some(work_item_id),
            Some(attempt_id),
            rev_from,
            rev_from,
            now_ms,
            KernelDomainEvent::MergeIntentRecorded { intent },
        );
        self.emit(e_intent)?;

        // Step 2: atomic dual-ref CAS updating target AND creating refs/tomo/merge-ops/<op>.
        let receipt = match self.merge_queue.commit_head_with_op(
            work_item_id,
            attempt_id,
            proof,
            &self.policy,
            &self.private_integration,
            &self.authoritative_repo,
            op_id,
        ) {
            Ok(r) => r,
            Err(err) => {
                let e_cancel = self.build_envelope(
                    Principal::Kernel,
                    Some(target_ref),
                    Some(work_item_id),
                    Some(attempt_id),
                    rev_from,
                    rev_from,
                    now_ms,
                    KernelDomainEvent::MergeIntentCancelled {
                        merge_operation_id: op_id,
                        reason: err.to_string(),
                    },
                );
                let _ = self.emit(e_cancel);
                return Err(err);
            }
        };

        // Step 3: persist MergeReceiptRecorded + MergeCasCommitted + Integrated + winner +
        // post-merge closure (attentions, siblings, DAG unblocks) in ONE atomic WAL transaction.
        let rev_int = rev_from + 1;
        let prev_work_state = self
            .work_items
            .get(&work_item_id)
            .map(|w| w.state)
            .unwrap_or(WorkState::Running);
        let post_cas_err = |err: KernelError| {
            KernelError::InvalidState(format!(
                "{POST_CAS_WAL_FAILURE_PREFIX} op={}, target={}, old_oid={}, new_oid={}, error={err}",
                op_id.0,
                target_ref.0,
                receipt.old_oid(),
                receipt.new_oid(),
            ))
        };
        let mut batch_envs = Vec::with_capacity(4);
        batch_envs.push(self.build_envelope(
            actor,
            Some(target_ref.clone()),
            Some(work_item_id),
            Some(attempt_id),
            rev_from,
            rev_int,
            now_ms,
            KernelDomainEvent::MergeReceiptRecorded {
                merge_operation_id: op_id,
                old_oid: receipt.old_oid().to_string(),
                new_oid: receipt.new_oid().to_string(),
                tree_oid: receipt.tree_oid().to_string(),
                authorization_source,
            },
        ));
        batch_envs.push(self.build_envelope(
            Principal::Kernel,
            Some(target_ref.clone()),
            Some(work_item_id),
            Some(attempt_id),
            rev_from,
            rev_int,
            now_ms,
            KernelDomainEvent::MergeCasCommitted {
                old_oid: receipt.old_oid().to_string(),
                new_oid: receipt.new_oid().to_string(),
                tree_oid: receipt.tree_oid().to_string(),
                verification_id: receipt.verification_id().to_string(),
            },
        ));
        batch_envs.push(self.build_envelope(
            Principal::Kernel,
            Some(target_ref.clone()),
            Some(work_item_id),
            Some(attempt_id),
            rev_from,
            rev_int,
            now_ms,
            KernelDomainEvent::AttemptStateChanged {
                from: prev_attempt_state,
                to: AttemptState::Integrated,
                epoch,
                reason: None,
            },
        ));
        batch_envs.push(self.build_envelope(
            Principal::Kernel,
            Some(target_ref.clone()),
            Some(work_item_id),
            Some(attempt_id),
            1,
            2,
            now_ms,
            KernelDomainEvent::WorkStateChanged {
                from: prev_work_state,
                to: WorkState::Succeeded,
                winner_attempt_id: Some(attempt_id),
            },
        ));
        let closure = self
            .build_post_merge_closure(work_item_id, attempt_id, &target_ref, rev_int, true, now_ms)
            .map_err(post_cas_err)?;
        batch_envs.extend(closure.envelopes.iter().cloned());
        let tx_id = batch_envs[0].seq_id;
        for env in &mut batch_envs {
            env.transaction_id = tx_id;
        }
        self.wal
            .append_events_and_clear_attentions_atomic(
                &batch_envs,
                &closure.clear_attention_attempt_ids,
            )
            .map_err(post_cas_err)?;
        for env in batch_envs {
            self.record_already_persisted(env);
        }
        if let Some(a) = self.attempts.get_mut(&attempt_id) {
            a.state = AttemptState::Integrated;
            a.state_revision = rev_int;
        }
        if let Some(w) = self.work_items.get_mut(&work_item_id) {
            w.state = WorkState::Succeeded;
            w.winner_attempt_id = Some(attempt_id);
            w.completion_kind = Some(CompletionKind::VerifiedMerge);
        }
        if let Some(lease) = self.active_leases.remove(&attempt_id) {
            let _ = self.workspaces.release_to_retained(lease)?;
        }
        self.apply_post_merge_closure_state(&target_ref, &closure, true)?;

        // Step 4: delete refs/tomo/merge-ops/<op> after WAL closure committed.
        if let Err(err) =
            PrivateIntegrationRepo::delete_merge_op_ref(&self.authoritative_repo, op_id.0)
        {
            tracing::warn!(
                merge_operation_id = op_id.0,
                error = %err,
                "failed to delete merge-op marker ref after WAL closure"
            );
        }
        let _ = sync_checked_out_branch_after_cas(
            &self.authoritative_repo,
            &target_ref.0,
            receipt.old_oid(),
            receipt.new_oid(),
        );
        Ok(receipt)
    }

    /// Replays and reconciles every open `DurableMergeIntent` during mount/recovery BEFORE any
    /// adoption decision (`B21`, 4-case crash recovery).
    /// Returns the IDs of ambiguous Case 4 intents left open for human reconciliation.
    pub fn reconcile_merge_intents(
        &mut self,
        now_ms: u64,
    ) -> Result<Vec<MergeOperationId>, KernelError> {
        let open: Vec<(MergeOperationId, DurableMergeIntent)> = self
            .merge_ops
            .open_intents
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        let mut ambiguous = Vec::new();

        for (op_id, intent) in open {
            let target_oid = PrivateIntegrationRepo::target_head_oid(
                &self.authoritative_repo,
                &intent.canonical_target_identity.0,
            )
            .ok();
            let op_ref_oid =
                PrivateIntegrationRepo::read_merge_op_ref(&self.authoritative_repo, op_id.0)
                    .ok()
                    .flatten();

            // Case 1: CAS definitely did NOT execute (no marker ref and target still at old_oid).
            if op_ref_oid.is_none() && target_oid.as_deref() == Some(intent.old_oid.as_str()) {
                let env = self.build_envelope(
                    Principal::Kernel,
                    Some(intent.canonical_target_identity.clone()),
                    Some(intent.work_item_id),
                    Some(intent.attempt_id),
                    0,
                    0,
                    now_ms,
                    KernelDomainEvent::MergeIntentCancelled {
                        merge_operation_id: op_id,
                        reason: "recovery: target ref unchanged at old_oid; CAS did not execute"
                            .to_string(),
                    },
                );
                self.emit(env)?;
                continue;
            }

            // Case 2 & Case 3: marker ref matches candidate_oid AND target is at candidate_oid
            // (Case 2) or has moved past candidate_oid as a descendant (Case 3).
            let marker_matches = op_ref_oid.as_deref() == Some(intent.candidate_oid.as_str());
            let target_at_or_past_candidate = target_oid.as_deref().is_some_and(|cur| {
                cur == intent.candidate_oid
                    || is_ancestor_in_auth_repo(
                        &self.authoritative_repo,
                        &intent.candidate_oid,
                        cur,
                    )
            });

            if marker_matches && target_at_or_past_candidate {
                let receipt_actor = self.actor_for_merge_receipt(&intent);
                if let Some(actor) = receipt_actor {
                    let already_won = self
                        .work_items
                        .get(&intent.work_item_id)
                        .is_some_and(|w| w.winner_attempt_id.is_some());
                    let prev_work_state = self
                        .work_items
                        .get(&intent.work_item_id)
                        .map(|w| w.state)
                        .unwrap_or(WorkState::Running);
                    let (rev_from, prev_attempt_state) = self
                        .attempts
                        .get(&intent.attempt_id)
                        .map(|a| (a.state_revision, a.state))
                        .unwrap_or((0, AttemptState::ReadyToMerge));
                    let rev_int = rev_from + 1;

                    let mut batch_envs = vec![self.build_envelope(
                        actor,
                        Some(intent.canonical_target_identity.clone()),
                        Some(intent.work_item_id),
                        Some(intent.attempt_id),
                        rev_from,
                        rev_int,
                        now_ms,
                        KernelDomainEvent::MergeReceiptRecorded {
                            merge_operation_id: op_id,
                            old_oid: intent.old_oid.clone(),
                            new_oid: intent.candidate_oid.clone(),
                            tree_oid: intent.tree_oid.clone(),
                            authorization_source: intent.authorization_source,
                        },
                    )];
                    let mut closure = None;
                    if !already_won {
                        batch_envs.push(self.build_envelope(
                            Principal::Kernel,
                            Some(intent.canonical_target_identity.clone()),
                            Some(intent.work_item_id),
                            Some(intent.attempt_id),
                            rev_from,
                            rev_int,
                            now_ms,
                            KernelDomainEvent::MergeCasCommitted {
                                old_oid: intent.old_oid.clone(),
                                new_oid: intent.candidate_oid.clone(),
                                tree_oid: intent.tree_oid.clone(),
                                verification_id: format!("recovery-op-{}", op_id.0),
                            },
                        ));
                        batch_envs.push(self.build_envelope(
                            Principal::Kernel,
                            Some(intent.canonical_target_identity.clone()),
                            Some(intent.work_item_id),
                            Some(intent.attempt_id),
                            rev_from,
                            rev_int,
                            now_ms,
                            KernelDomainEvent::AttemptStateChanged {
                                from: prev_attempt_state,
                                to: AttemptState::Integrated,
                                epoch: intent.attempt_epoch,
                                reason: None,
                            },
                        ));
                        batch_envs.push(self.build_envelope(
                            Principal::Kernel,
                            Some(intent.canonical_target_identity.clone()),
                            Some(intent.work_item_id),
                            Some(intent.attempt_id),
                            1,
                            2,
                            now_ms,
                            KernelDomainEvent::WorkStateChanged {
                                from: prev_work_state,
                                to: WorkState::Succeeded,
                                winner_attempt_id: Some(intent.attempt_id),
                            },
                        ));
                        let c = self.build_post_merge_closure(
                            intent.work_item_id,
                            intent.attempt_id,
                            &intent.canonical_target_identity,
                            rev_int,
                            true,
                            now_ms,
                        )?;
                        batch_envs.extend(c.envelopes.iter().cloned());
                        closure = Some(c);
                    }
                    let tx_id = batch_envs[0].seq_id;
                    for env in &mut batch_envs {
                        env.transaction_id = tx_id;
                    }
                    let clear_ids = closure
                        .as_ref()
                        .map(|c| c.clear_attention_attempt_ids.as_slice())
                        .unwrap_or(&[]);
                    self.wal
                        .append_events_and_clear_attentions_atomic(&batch_envs, clear_ids)?;
                    for env in batch_envs {
                        self.record_already_persisted(env);
                    }
                    if !already_won {
                        if let Some(a) = self.attempts.get_mut(&intent.attempt_id) {
                            a.state = AttemptState::Integrated;
                            a.state_revision = rev_int;
                        }
                        if let Some(w) = self.work_items.get_mut(&intent.work_item_id) {
                            w.state = WorkState::Succeeded;
                            w.winner_attempt_id = Some(intent.attempt_id);
                            w.completion_kind = Some(CompletionKind::VerifiedMerge);
                        }
                        if let Some(ref c) = closure {
                            self.apply_post_merge_closure_state(
                                &intent.canonical_target_identity,
                                c,
                                true,
                            )?;
                        }
                        let _ = self
                            .merge_queue
                            .record_adopted_winner(intent.work_item_id, intent.attempt_id);
                    }
                    let _ = PrivateIntegrationRepo::delete_merge_op_ref(
                        &self.authoritative_repo,
                        op_id.0,
                    );
                    if target_oid.as_deref() == Some(intent.candidate_oid.as_str()) {
                        let _ = sync_checked_out_branch_after_cas(
                            &self.authoritative_repo,
                            &intent.canonical_target_identity.0,
                            &intent.old_oid,
                            &intent.candidate_oid,
                        );
                    }
                    continue;
                }
            }

            // Case 4: Ambiguous (e.g. target advanced WITHOUT refs/tomo/merge-ops/<op>, mismatched
            // marker ref, unreadable target ref, or missing original Human intent attribution).
            // NEVER synthesize Human or Policy auth; escalate to human reconciliation!
            let subject = format!("merge-op:{}", op_id.0);
            if self
                .open_attention_key(AttentionScope::System, AttentionKind::MergeReconcile, &subject)
                .is_none()
            {
                let key = self.attention_key(
                    AttentionScope::System,
                    AttentionKind::MergeReconcile,
                    &subject,
                );
                let env = self.build_envelope(
                    Principal::Kernel,
                    Some(intent.canonical_target_identity.clone()),
                    Some(intent.work_item_id),
                    Some(intent.attempt_id),
                    0,
                    0,
                    now_ms,
                    KernelDomainEvent::AttentionRaised {
                        attention: AttentionRequired {
                            key,
                            dedupe_key: format!("merge-reconcile:{}", op_id.0),
                            reason: WaitReason::RecoveryUnknown,
                            blocking: true,
                            work_item_id: Some(intent.work_item_id),
                            attempt_id: Some(intent.attempt_id),
                            request_id: None,
                            summary: format!(
                                "Merge op {} target {} advanced without matching merge-ops marker; human reconciliation required",
                                op_id.0, intent.canonical_target_identity.0
                            ),
                            manifest_digest_hex: None,
                            protected_paths: Vec::new(),
                        },
                    },
                );
                self.emit(env)?;
            }
            ambiguous.push(op_id);
        }

        // F-13: sweep orphan refs/tomo/merge-ops/<op> markers not belonging to any still-open
        // intent (e.g. from prior post-WAL crashes or state resets).
        let still_open: BTreeSet<u64> = self
            .merge_ops
            .open_intents
            .keys()
            .map(|id| id.0)
            .collect();
        if let Ok(listing) = git_stdout(
            &self.authoritative_repo,
            GitOpClass::ReadOnly,
            &["for-each-ref", "--format=%(refname)", MERGE_OP_REF_PREFIX],
        ) {
            for line in listing.lines() {
                let refname = line.trim();
                let Some(id_str) = refname.strip_prefix(MERGE_OP_REF_PREFIX) else {
                    continue;
                };
                let Ok(op_num) = id_str.parse::<u64>() else {
                    continue;
                };
                if !still_open.contains(&op_num) {
                    if let Err(err) =
                        PrivateIntegrationRepo::delete_merge_op_ref(&self.authoritative_repo, op_num)
                    {
                        tracing::warn!(
                            merge_operation_id = op_num,
                            error = %err,
                            "failed to sweep orphan merge-op marker ref"
                        );
                    }
                }
            }
        }

        Ok(ambiguous)
    }

    /// Finds the original `ActorStamp` for a `MergeIntentRecorded` event without synthesizing
    /// any Human authority.
    fn actor_for_merge_receipt(&self, intent: &DurableMergeIntent) -> Option<ActorStamp> {
        match intent.authorization_source {
            MergeAuthorization::AutoMerge(_) | MergeAuthorization::Unattributed => {
                Some(ActorStamp::from(Principal::Kernel))
            }
            MergeAuthorization::Human { command_id } => {
                self.event_log.iter().find_map(|env| match &env.payload {
                    KernelDomainEvent::MergeIntentRecorded { intent: orig }
                        if orig.merge_operation_id == intent.merge_operation_id
                            && matches!(env.principal, Principal::Human(_))
                            && env.command_id == Some(command_id)
                            && env.auth_method.is_some() =>
                    {
                        Some(ActorStamp {
                            principal: env.principal.clone(),
                            command_id: env.command_id,
                            auth_method: env.auth_method,
                        })
                    }
                    _ => None,
                })
            }
        }
    }

    /// Resolves an ambiguous Case 4 merge intent via an authenticated human decision (`B21`).
    pub fn resolve_merge_intent(
        &mut self,
        decision: AuthenticatedHumanDecision<arbiter::ResolveMergeIntent>,
        terms: arbiter::ResolveMergeIntent,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        let human = self.admit_human(&decision, &terms)?;
        let op_id = terms.merge_operation_id;
        let intent = self
            .merge_ops
            .open_intents
            .get(&op_id)
            .cloned()
            .ok_or_else(|| {
                KernelError::NotFound(format!("open merge intent {}", op_id.0))
            })?;

        let mut envs = Vec::new();
        envs.push(self.build_envelope(
            human.clone(),
            Some(intent.canonical_target_identity.clone()),
            Some(intent.work_item_id),
            Some(intent.attempt_id),
            0,
            0,
            now_ms,
            KernelDomainEvent::MergeIntentResolved {
                merge_operation_id: op_id,
                resolution: terms.resolution.clone(),
            },
        ));
        let subject = format!("merge-op:{}", op_id.0);
        if let Some(key) = self.open_attention_key(
            AttentionScope::System,
            AttentionKind::MergeReconcile,
            &subject,
        ) {
            envs.push(self.build_envelope(
                human,
                Some(intent.canonical_target_identity.clone()),
                Some(intent.work_item_id),
                Some(intent.attempt_id),
                0,
                0,
                now_ms,
                KernelDomainEvent::AttentionResolved {
                    key,
                    resolution: terms.resolution,
                },
            ));
        }

        let already_won = self
            .work_items
            .get(&intent.work_item_id)
            .is_some_and(|w| w.winner_attempt_id.is_some());
        let mut closure = None;
        let mut resolved_rev_int = None;
        if terms.mark_committed {
            // Preserve honest original authorization attribution — NEVER fabricate Human auth!
            let receipt_actor = self
                .actor_for_merge_receipt(&intent)
                .unwrap_or_else(|| ActorStamp::from(Principal::Kernel));
            let receipt_auth = match intent.authorization_source {
                MergeAuthorization::Human { .. } if !matches!(receipt_actor.principal, Principal::Human(_)) => {
                    MergeAuthorization::Unattributed
                }
                other => other,
            };
            envs.push(self.build_envelope(
                receipt_actor,
                Some(intent.canonical_target_identity.clone()),
                Some(intent.work_item_id),
                Some(intent.attempt_id),
                0,
                0,
                now_ms,
                KernelDomainEvent::MergeReceiptRecorded {
                    merge_operation_id: op_id,
                    old_oid: intent.old_oid.clone(),
                    new_oid: intent.candidate_oid.clone(),
                    tree_oid: intent.tree_oid.clone(),
                    authorization_source: receipt_auth,
                },
            ));
            if !already_won {
                let prev_work_state = self
                    .work_items
                    .get(&intent.work_item_id)
                    .map(|w| w.state)
                    .unwrap_or(WorkState::Running);
                let (rev_from, prev_attempt_state) = self
                    .attempts
                    .get(&intent.attempt_id)
                    .map(|a| (a.state_revision, a.state))
                    .unwrap_or((0, AttemptState::ReadyToMerge));
                let rev_int = rev_from + 1;
                resolved_rev_int = Some(rev_int);
                envs.push(self.build_envelope(
                    Principal::Kernel,
                    Some(intent.canonical_target_identity.clone()),
                    Some(intent.work_item_id),
                    Some(intent.attempt_id),
                    rev_from,
                    rev_int,
                    now_ms,
                    KernelDomainEvent::MergeCasCommitted {
                        old_oid: intent.old_oid.clone(),
                        new_oid: intent.candidate_oid.clone(),
                        tree_oid: intent.tree_oid.clone(),
                        verification_id: format!("resolved-op-{}", op_id.0),
                    },
                ));
                envs.push(self.build_envelope(
                    Principal::Kernel,
                    Some(intent.canonical_target_identity.clone()),
                    Some(intent.work_item_id),
                    Some(intent.attempt_id),
                    rev_from,
                    rev_int,
                    now_ms,
                    KernelDomainEvent::AttemptStateChanged {
                        from: prev_attempt_state,
                        to: AttemptState::Integrated,
                        epoch: intent.attempt_epoch,
                        reason: None,
                    },
                ));
                envs.push(self.build_envelope(
                    Principal::Kernel,
                    Some(intent.canonical_target_identity.clone()),
                    Some(intent.work_item_id),
                    Some(intent.attempt_id),
                    1,
                    2,
                    now_ms,
                    KernelDomainEvent::WorkStateChanged {
                        from: prev_work_state,
                        to: WorkState::Succeeded,
                        winner_attempt_id: Some(intent.attempt_id),
                    },
                ));
                let c = self.build_post_merge_closure(
                    intent.work_item_id,
                    intent.attempt_id,
                    &intent.canonical_target_identity,
                    rev_int,
                    false,
                    now_ms,
                )?;
                envs.extend(c.envelopes.iter().cloned());
                closure = Some(c);
            }
        }

        let tx_id = envs[0].seq_id;
        for env in &mut envs {
            env.transaction_id = tx_id;
        }
        let clear_ids = closure
            .as_ref()
            .map(|c| c.clear_attention_attempt_ids.as_slice())
            .unwrap_or(&[]);
        self.wal
            .append_events_and_clear_attentions_atomic(&envs, clear_ids)?;
        for env in envs {
            self.record_already_persisted(env);
        }
        if terms.mark_committed && !already_won {
            if let Some(a) = self.attempts.get_mut(&intent.attempt_id) {
                a.state = AttemptState::Integrated;
                a.state_revision = resolved_rev_int.unwrap_or(a.state_revision + 1);
            }
            if let Some(w) = self.work_items.get_mut(&intent.work_item_id) {
                w.state = WorkState::Succeeded;
                w.winner_attempt_id = Some(intent.attempt_id);
                w.completion_kind = Some(CompletionKind::VerifiedMerge);
            }
            if let Some(ref c) = closure {
                self.apply_post_merge_closure_state(
                    &intent.canonical_target_identity,
                    c,
                    false,
                )?;
            }
            let _ = self
                .merge_queue
                .record_adopted_winner(intent.work_item_id, intent.attempt_id);
        }
        let _ = PrivateIntegrationRepo::delete_merge_op_ref(&self.authoritative_repo, op_id.0);
        Ok(())
    }
}
