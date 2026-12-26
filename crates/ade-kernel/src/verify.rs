use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use ade_harness::{CommandSpec, SandboxProvider, SupervisedProcess};
use ade_proto::{
    AttemptId, HeavyPhase, ProcessState, RepoId, TargetRef, TerminalVerifyOutcome,
};
use ade_workspace::materialize_frozen_tree;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::credentials::VerifiedCandidate;
use crate::error::KernelError;

/// Baseline verification recipe loaded strictly from the target branch or external kernel config.
/// NEVER loaded from candidate changes (neutralizes A6 test tampering).
#[derive(Clone, Debug)]
pub struct VerificationRecipe {
    pub program: String,
    pub args: Vec<String>,
    pub timeout: Duration,
    pub min_test_count: Option<u32>,
    pub recipe_hash: [u8; 32],
}

impl VerificationRecipe {
    pub fn new(program: impl Into<String>, args: Vec<String>, timeout: Duration, min_test_count: Option<u32>) -> Self {
        let program = program.into();
        let mut h = Sha256::new();
        h.update(b"ADE-VERIFY-RECIPE-V2\0");
        h.update((program.len() as u64).to_be_bytes());
        h.update(program.as_bytes());
        h.update((args.len() as u64).to_be_bytes());
        for a in &args {
            h.update((a.len() as u64).to_be_bytes());
            h.update(a.as_bytes());
        }
        Self {
            program,
            args,
            timeout,
            min_test_count,
            recipe_hash: h.finalize().into(),
        }
    }
}

/// Supervisor-held heavy permit ledger (T6).
/// Reserves >= 1 dedicated slot for merge-queue verification and releases ONLY on `ConfirmedStopped`.
pub struct HeavyPermitLedger {
    max_permits: usize,
    merge_reserved: usize,
    next_id: u64,
    active: BTreeMap<u64, (AttemptId, HeavyPhase, bool /* is_merge */)>,
    unknown_held: BTreeSet<u64>,
}

impl HeavyPermitLedger {
    pub fn new(max_permits: usize, merge_reserved: usize) -> Self {
        let max_permits = max_permits.max(1);
        let merge_reserved = merge_reserved.min(max_permits);
        Self {
            max_permits,
            merge_reserved,
            next_id: 1,
            active: BTreeMap::new(),
            unknown_held: BTreeSet::new(),
        }
    }

    pub fn in_use(&self) -> usize {
        self.active.len() + self.unknown_held.len()
    }

    pub fn acquire(&mut self, attempt_id: AttemptId, is_merge: bool) -> Result<u64, KernelError> {
        let used = self.in_use();
        let limit = if is_merge {
            self.max_permits
        } else {
            self.max_permits.saturating_sub(self.merge_reserved)
        };
        if used >= limit {
            return Err(KernelError::HeavyPermitExhausted);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.active.insert(id, (attempt_id, HeavyPhase::Running, is_merge));
        Ok(id)
    }

    /// Releases permit ONLY if OS process exit is confirmed stopped; otherwise holds conservatively as `Unknown`.
    pub fn finalize(&mut self, permit_id: u64, confirmed_stopped: bool) {
        if confirmed_stopped {
            self.active.remove(&permit_id);
            self.unknown_held.remove(&permit_id);
        } else if self.active.remove(&permit_id).is_some() {
            self.unknown_held.insert(permit_id);
        }
    }
}

pub struct VerificationExecutionResult {
    pub verification_id: String,
    pub outcome: TerminalVerifyOutcome,
    pub evidence_summary: String,
    pub verified: Option<VerifiedCandidate>,
}

/// Executes verification inside a clean, credential-free, offline sandbox over the frozen `tree_oid`.
/// Zero Bot-writable caches are mounted. Mints `VerifiedCandidate` ONLY on `Passed`.
#[allow(clippy::too_many_arguments)]
pub async fn run_sandboxed_verification(
    repo_id: RepoId,
    target_ref: &TargetRef,
    private_integration_repo: &Path,
    base_oid: &str,
    head_oid: &str,
    tree_oid: &str,
    policy_revision: u64,
    recipe: &VerificationRecipe,
    sandbox: &dyn SandboxProvider,
    permits: &mut HeavyPermitLedger,
    attempt_id: AttemptId,
    verification_id: String,
) -> Result<VerificationExecutionResult, KernelError> {
    let permit_id = permits.acquire(attempt_id, true)?;

    let clean_dir = TempDir::new()?;
    let mat_dir = clean_dir.path().join("tree");
    if let Err(e) = materialize_frozen_tree(private_integration_repo, tree_oid, &mat_dir) {
        permits.finalize(permit_id, true);
        return Ok(VerificationExecutionResult {
            verification_id,
            outcome: TerminalVerifyOutcome::InfraError,
            evidence_summary: format!("materialization failed: {e}"),
            verified: None,
        });
    }

    let spec = CommandSpec {
        program: recipe.program.clone(),
        args: recipe.args.clone(),
        cwd: mat_dir,
        env_allowlist: BTreeMap::new(), // Zero credentials, zero Bot caches
        network_allowed: false,
        writable_paths: vec![],
        denied_read_paths: vec![],
        kernel_port: None,
    };
    let prepared = match sandbox.prepare(&spec) {
        Ok(p) => p,
        Err(e) => {
            permits.finalize(permit_id, true);
            return Ok(VerificationExecutionResult {
                verification_id,
                outcome: TerminalVerifyOutcome::InfraError,
                evidence_summary: format!("sandbox prepare failed: {e}"),
                verified: None,
            });
        }
    };

    let mut proc = match SupervisedProcess::spawn(&prepared) {
        Ok(p) => p,
        Err(e) => {
            permits.finalize(permit_id, true);
            return Ok(VerificationExecutionResult {
                verification_id,
                outcome: TerminalVerifyOutcome::InfraError,
                evidence_summary: format!("spawn failed: {e}"),
                verified: None,
            });
        }
    };

    let status_opt = proc.wait_with_timeout(recipe.timeout).await?;
    let outcome = match status_opt {
        Some(status) => {
            permits.finalize(permit_id, true);
            if status.success() {
                TerminalVerifyOutcome::Passed
            } else {
                TerminalVerifyOutcome::Failed
            }
        }
        None => {
            let st = proc.terminate_and_confirm(Duration::from_millis(500)).await;
            permits.finalize(permit_id, st == ProcessState::Stopped);
            TerminalVerifyOutcome::InfraError
        }
    };

    let env_id = format!("{:?}:{}", sandbox.tier(), sandbox.capabilities().provider_name);
    let verified = if outcome == TerminalVerifyOutcome::Passed {
        VerifiedCandidate::mint_from_kernel_verification(
            outcome,
            repo_id,
            target_ref.clone(),
            base_oid.to_string(),
            head_oid.to_string(),
            tree_oid.to_string(),
            recipe.recipe_hash,
            policy_revision,
            env_id.clone(),
            verification_id.clone(),
        )
        .ok()
    } else {
        None
    };

    Ok(VerificationExecutionResult {
        verification_id,
        outcome,
        evidence_summary: format!("outcome={outcome:?}, env={env_id}"),
        verified,
    })
}
