use std::collections::{BTreeMap, VecDeque};
use std::path::Path;

use ade_policy::{DepObject, PolicyEnvelope};
use ade_proto::{AttemptId, GitOpClass, MergeOperationId, RepoId, TargetRef, WorkItemId};
use ade_workspace::{git_stdout, resolve_branch_ref, PrivateIntegrationRepo};

use crate::credentials::{MergeReceipt, VerifiedCandidate};
use crate::error::KernelError;

/// Per `(RepoId, TargetRef)` serial merge queue enforcing head-of-line integration rights (anti-starvation)
/// and Best-of-N unique winner linearization (`docs/ade-spec.md` v2.0 §3 Domain 7, T1, T7).
#[derive(Default)]
pub struct MergeQueue {
    queues: BTreeMap<(RepoId, TargetRef), VecDeque<AttemptId>>,
    winners: BTreeMap<WorkItemId, AttemptId>,
}

impl MergeQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a non-code decision winner in the same authoritative `winners` map as Git merges (F10).
    pub fn record_adopted_winner(
        &mut self,
        work_item_id: WorkItemId,
        attempt_id: AttemptId,
    ) -> Result<(), KernelError> {
        if let Some(existing) = self.winners.get(&work_item_id) {
            if *existing != attempt_id {
                return Err(KernelError::WinnerAlreadySelected(work_item_id.0));
            }
        }
        self.winners.insert(work_item_id, attempt_id);
        Ok(())
    }

    pub fn enqueue(&mut self, repo_id: RepoId, target_ref: TargetRef, attempt_id: AttemptId) {
        let q = self.queues.entry((repo_id, target_ref)).or_default();
        if !q.contains(&attempt_id) {
            q.push_back(attempt_id);
        }
    }

    pub fn head(&self, repo_id: &RepoId, target_ref: &TargetRef) -> Option<AttemptId> {
        self.queues
            .get(&(*repo_id, target_ref.clone()))
            .and_then(|q| q.front().copied())
    }

    pub fn winner(&self, work_item_id: WorkItemId) -> Option<AttemptId> {
        self.winners.get(&work_item_id).copied()
    }

    /// Checks queue-head ownership and unique-winner invariant without mutating the queue.
    pub fn check_head_and_no_winner(
        &self,
        repo_id: RepoId,
        target_ref: &TargetRef,
        work_item_id: WorkItemId,
        attempt_id: AttemptId,
    ) -> Result<(), KernelError> {
        let key = (repo_id, target_ref.clone());
        let Some(head_id) = self.queues.get(&key).and_then(|q| q.front().copied()) else {
            return Err(KernelError::InvalidState("merge queue is empty".to_string()));
        };
        if head_id != attempt_id {
            return Err(KernelError::InvalidState(format!(
                "attempt {} is not queue head (head is {})",
                attempt_id.0, head_id.0
            )));
        }
        if let Some(existing_winner) = self.winners.get(&work_item_id) {
            if *existing_winner != attempt_id {
                return Err(KernelError::WinnerAlreadySelected(work_item_id.0));
            }
        }
        Ok(())
    }

    /// Executes CAS linearization for the queue head ONLY.
    /// Rejects non-head attempts (preventing starvation), duplicate winners (Best-of-N T1),
    /// stale policy dependencies, or stale `base_oid` (`HEAD_pre != proof.base_oid`).
    #[allow(clippy::too_many_arguments)]
    pub fn commit_head(
        &mut self,
        work_item_id: WorkItemId,
        attempt_id: AttemptId,
        proof: VerifiedCandidate,
        policy: &PolicyEnvelope,
        private_integration: &PrivateIntegrationRepo,
        authoritative_repo: &Path,
    ) -> Result<MergeReceipt, KernelError> {
        self.commit_head_inner(
            work_item_id,
            attempt_id,
            proof,
            policy,
            private_integration,
            authoritative_repo,
            None,
        )
    }

    /// Dual-phase CAS linearization (v2.2 B21): updates target ref AND creates
    /// `refs/tomo/merge-ops/<merge_operation_id>` in a single atomic `git update-ref --stdin` tx.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_head_with_op(
        &mut self,
        work_item_id: WorkItemId,
        attempt_id: AttemptId,
        proof: VerifiedCandidate,
        policy: &PolicyEnvelope,
        private_integration: &PrivateIntegrationRepo,
        authoritative_repo: &Path,
        merge_operation_id: MergeOperationId,
    ) -> Result<MergeReceipt, KernelError> {
        self.commit_head_inner(
            work_item_id,
            attempt_id,
            proof,
            policy,
            private_integration,
            authoritative_repo,
            Some(merge_operation_id),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_head_inner(
        &mut self,
        work_item_id: WorkItemId,
        attempt_id: AttemptId,
        proof: VerifiedCandidate,
        policy: &PolicyEnvelope,
        private_integration: &PrivateIntegrationRepo,
        authoritative_repo: &Path,
        merge_operation_id: Option<MergeOperationId>,
    ) -> Result<MergeReceipt, KernelError> {
        // R20: the winner recorded below must be the candidate that was verified.
        if proof.attempt_id() != attempt_id || proof.work_item_id() != work_item_id {
            return Err(KernelError::VerificationRejected(format!(
                "proof belongs to attempt {} of work item {}, not to attempt {} of work item {}",
                proof.attempt_id().0,
                proof.work_item_id().0,
                attempt_id.0,
                work_item_id.0
            )));
        }
        let head_tree = git_stdout(
            private_integration.path(),
            GitOpClass::ReadOnly,
            &["rev-parse", &format!("{}^{{tree}}", proof.head_oid())],
        )?;
        if head_tree.trim() != proof.tree_oid() {
            return Err(KernelError::VerificationRejected(
                "verified tree is not the tree of the candidate commit".to_string(),
            ));
        }
        let key = (proof.repo_id(), proof.target_ref().clone());
        let Some(head_id) = self.queues.get(&key).and_then(|q| q.front().copied()) else {
            return Err(KernelError::InvalidState("merge queue is empty".to_string()));
        };
        if head_id != attempt_id {
            return Err(KernelError::InvalidState(format!(
                "attempt {} is not queue head (head is {})",
                attempt_id.0, head_id.0
            )));
        }
        if let Some(existing_winner) = self.winners.get(&work_item_id) {
            if *existing_winner != attempt_id {
                return Err(KernelError::WinnerAlreadySelected(work_item_id.0));
            }
        }
        // Only a change of `Protected` or of this target's recipe ends a verified candidate (B25).
        let object = DepObject::VerifiedCandidate(proof.target_ref().clone());
        if !policy.deps_valid(proof.policy_deps(), &object, &Default::default()) {
            return Err(KernelError::VerificationRejected(
                "protected set or verification recipe changed since verification".to_string(),
            ));
        }

        // The name must still be the branch itself: an alias or a symbolic reference would move
        // another branch than the one that was verified (B20).
        let target = &proof.target_ref().0;
        let resolved = resolve_branch_ref(authoritative_repo, target)?;
        if resolved != *target && resolved.strip_prefix("refs/heads/") != Some(target) {
            return Err(KernelError::VerificationRejected(format!(
                "target {target} now resolves to {resolved}"
            )));
        }

        // Verify candidate commit strictly contains verified base_oid so CAS can never drop
        // concurrent target commits (F-03 / T7).
        if !private_integration.is_ancestor(proof.base_oid(), proof.head_oid()) {
            return Err(KernelError::VerificationRejected(format!(
                "candidate {} is not a descendant of verified base {}",
                proof.head_oid(),
                proof.base_oid()
            )));
        }

        // Authoritative Git CAS (`update-ref target new old`) WITHOUT syncing disk yet (F-23):
        // the caller persists `MergeCasCommitted` to WAL first, then invokes
        // `sync_checked_out_branch_after_cas`.
        match merge_operation_id {
            Some(op_id) => private_integration.cas_advance_target_ref_with_op_no_sync(
                authoritative_repo,
                &proof.target_ref().0,
                proof.base_oid(),
                proof.head_oid(),
                op_id.0,
            )?,
            None => private_integration.cas_advance_target_ref_no_sync(
                authoritative_repo,
                &proof.target_ref().0,
                proof.base_oid(),
                proof.head_oid(),
            )?,
        }

        self.winners.insert(work_item_id, attempt_id);
        if let Some(q) = self.queues.get_mut(&key) {
            q.pop_front();
        }

        Ok(MergeReceipt::mint_after_cas(
            proof.repo_id(),
            proof.target_ref().clone(),
            proof.base_oid().to_string(),
            proof.head_oid().to_string(),
            proof.tree_oid().to_string(),
            proof.evidence_ref().to_string(),
        ))
    }

    pub fn remove(&mut self, repo_id: &RepoId, target_ref: &TargetRef, attempt_id: AttemptId) {
        if let Some(q) = self.queues.get_mut(&(*repo_id, target_ref.clone())) {
            q.retain(|a| *a != attempt_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use ade_proto::TerminalVerifyOutcome;

    use super::*;
    use crate::credentials::CandidateBinding;

    /// R20: every field of the binding is checked at the CAS, not only in the orchestrator.
    #[test]
    fn commit_rejects_a_proof_for_another_attempt_work_item_or_tree() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@local"]);
        for name in ["base", "candidate"] {
            std::fs::write(repo.join(name), name).unwrap();
            git(&["add", "."]);
            git(&["commit", "-m", name]);
        }
        let (base, head) = (git(&["rev-parse", "HEAD~1"]), git(&["rev-parse", "HEAD"]));
        let (base_tree, tree) = (
            git(&["rev-parse", "HEAD~1^{tree}"]),
            git(&["rev-parse", "HEAD^{tree}"]),
        );
        let private = PrivateIntegrationRepo::open_or_init(&repo, dir.path().join("priv")).unwrap();
        git(&["update-ref", "refs/heads/main", &base]);

        let target = TargetRef("refs/heads/main".into());
        let mut policy = PolicyEnvelope::new(ade_policy::CapSet::DEFAULT_LOCAL_SAFE, &target);
        policy.track_target(&target);
        let deps = policy
            .issue_deps(&DepObject::VerifiedCandidate(target.clone()), &Default::default())
            .unwrap();
        let mut q = MergeQueue::new();
        q.enqueue(RepoId(1), target.clone(), AttemptId(1));
        let mut commit = |policy: &PolicyEnvelope, attempt: u64, work_item: u64, tree: &str| {
            let binding = CandidateBinding {
                attempt_id: AttemptId(attempt),
                work_item_id: WorkItemId(work_item),
                repo_id: RepoId(1),
                target_ref: target.clone(),
                base_oid: base.clone(),
                head_oid: head.clone(),
                tree_oid: tree.to_string(),
                recipe_hash: [0; 32],
                policy_deps: deps,
            };
            let proof = VerifiedCandidate::mint_from_kernel_verification(
                TerminalVerifyOutcome::Passed,
                binding,
                "env".into(),
                "ver-1".into(),
            )
            .unwrap();
            q.commit_head(WorkItemId(1), AttemptId(1), proof, policy, &private, &repo)
        };
        for (attempt, work_item, proof_tree) in [(2, 1, &tree), (1, 2, &tree), (1, 1, &base_tree)] {
            assert!(matches!(
                commit(&policy, attempt, work_item, proof_tree),
                Err(KernelError::VerificationRejected(_))
            ));
            assert_eq!(git(&["rev-parse", "refs/heads/main"]), base);
        }
        // B25: a candidate verified under another protected set is stale; one verified before an
        // unrelated section changed is not.
        let tightened = policy
            .amend(ade_policy::PolicyChange {
                protected_paths: Some(vec!["ci/check.sh".into()]),
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            commit(&tightened, 1, 1, &tree),
            Err(KernelError::VerificationRejected(_))
        ));
        assert_eq!(git(&["rev-parse", "refs/heads/main"]), base);
        let unrelated = ade_policy::PolicyChange { auto_continue: Some(true), ..Default::default() };
        policy = policy.amend(unrelated).unwrap();
        assert!(commit(&policy, 1, 1, &tree).is_ok());
        assert_eq!(git(&["rev-parse", "refs/heads/main"]), head);
    }
}
