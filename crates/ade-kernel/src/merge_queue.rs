use std::collections::{BTreeMap, VecDeque};
use std::path::Path;

use ade_proto::{AttemptId, RepoId, TargetRef, WorkItemId};
use ade_workspace::PrivateIntegrationRepo;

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

    /// Executes CAS linearization for the queue head ONLY.
    /// Rejects non-head attempts (preventing starvation), duplicate winners (Best-of-N T1),
    /// stale policy revision, or stale `base_oid` (`HEAD_pre != proof.base_oid`).
    #[allow(clippy::too_many_arguments)]
    pub fn commit_head(
        &mut self,
        work_item_id: WorkItemId,
        attempt_id: AttemptId,
        proof: VerifiedCandidate,
        current_policy_revision: u64,
        private_integration: &PrivateIntegrationRepo,
        authoritative_repo: &Path,
    ) -> Result<MergeReceipt, KernelError> {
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
        if proof.policy_revision() != current_policy_revision {
            return Err(KernelError::VerificationRejected(format!(
                "stale policy revision: proof={}, current={current_policy_revision}",
                proof.policy_revision()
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
        private_integration.cas_advance_target_ref_no_sync(
            authoritative_repo,
            &proof.target_ref().0,
            proof.base_oid(),
            proof.head_oid(),
        )?;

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
