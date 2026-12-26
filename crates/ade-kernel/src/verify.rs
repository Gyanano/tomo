use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use ade_harness::{CommandSpec, SandboxProvider, SupervisedProcess};
use ade_proto::{
    AttemptId, GitOpClass, HeavyPhase, ProcessState, RepoId, TargetRef, TerminalVerifyOutcome,
};
use ade_workspace::{git_stdout, materialize_frozen_tree};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::io::AsyncReadExt;

use crate::credentials::VerifiedCandidate;
use crate::error::KernelError;

/// Suspicious test-tampering audit report (neutralizes A6 test skip / recipe edit / test count drop).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AntiTamperReport {
    pub suspicious: bool,
    pub reasons: Vec<String>,
}

const SKIP_MARKERS: &[&str] = &[
    "#[ignore]",
    ".skip(",
    "test.skip",
    "it.skip",
    "pytest.mark.skip",
    "t.Skip",
];

const RECIPE_OR_CI_PREFIXES: &[&str] = &[".github/workflows/"];

const RECIPE_OR_CI_FILES: &[&str] = &[
    ".ade/verify.json",
    "ade-verify.toml",
    "pytest.ini",
    "tox.ini",
    "jest.config.js",
    "jest.config.ts",
    "jest.config.cjs",
    "jest.config.mjs",
    "vitest.config.js",
    "vitest.config.ts",
    "vitest.config.mts",
];

/// Inspects candidate diff text, changed paths, and optional observed vs minimum test count
/// for A6 verification-tampering signals.
pub fn inspect_anti_tampering(
    diff_text: &str,
    changed_paths: &[String],
    extra_recipe_paths: &[String],
    min_test_count: Option<u32>,
    observed_test_count: Option<u32>,
) -> AntiTamperReport {
    let mut reasons = Vec::new();
    let mut matched_markers = BTreeSet::new();

    for line in diff_text.lines() {
        if !line.starts_with('+') || line.starts_with("+++") {
            continue;
        }
        let added = &line[1..];
        for marker in SKIP_MARKERS {
            if added.contains(marker) && matched_markers.insert(*marker) {
                reasons.push(format!("added test skip marker `{marker}` in candidate diff"));
            }
        }
    }

    for path in changed_paths {
        let Some(norm) = ade_policy::normalize_repo_path(path) else {
            reasons.push(format!("path traversal outside repo root: `{path}`"));
            continue;
        };
        let hits_default_recipe = RECIPE_OR_CI_FILES.iter().any(|f| norm == *f)
            || RECIPE_OR_CI_PREFIXES.iter().any(|p| norm.starts_with(p));
        let hits_extra_recipe = extra_recipe_paths.iter().any(|extra| {
            ade_policy::normalize_repo_path(extra)
                .map(|e| norm == e || norm.starts_with(&format!("{e}/")))
                .unwrap_or(false)
        });
        if hits_default_recipe || hits_extra_recipe {
            reasons.push(format!(
                "modified verification recipe or CI/test config path `{path}`"
            ));
        }
    }

    if let Some(min_count) = min_test_count {
        let observed = observed_test_count.unwrap_or(0);
        if observed < min_count {
            reasons.push(format!(
                "observed test count {observed} dropped below recipe minimum {min_count}"
            ));
        }
    }

    AntiTamperReport {
        suspicious: !reasons.is_empty(),
        reasons,
    }
}

/// Best-effort parser extracting passed test counts from verification stdout
/// (supports Rust `cargo test`, pytest, jest/vitest, Go `--- PASS:`, and `TESTS_PASSED=N`).
pub fn parse_observed_test_count(stdout: &str) -> Option<u32> {
    let mut total: u32 = 0;
    let mut found = false;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("TESTS_PASSED=") {
            if let Ok(n) = rest.trim().parse::<u32>() {
                total = total.saturating_add(n);
                found = true;
                continue;
            }
        }
        if trimmed.starts_with("--- PASS:") {
            total = total.saturating_add(1);
            found = true;
            continue;
        }
        // Match "<N> passed" or "<N> passing" (Rust cargo test, pytest, jest, mocha, vitest)
        let tokens: Vec<&str> = trimmed
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|t| !t.is_empty())
            .collect();
        for win in tokens.windows(2) {
            if win[1].eq_ignore_ascii_case("passed") || win[1].eq_ignore_ascii_case("passing") {
                if let Ok(n) = win[0].parse::<u32>() {
                    total = total.saturating_add(n);
                    found = true;
                }
            }
        }
    }

    if found {
        Some(total)
    } else {
        None
    }
}

/// Baseline verification recipe loaded strictly from the target branch or external kernel config.
/// NEVER loaded from candidate changes (neutralizes A6 test tampering).
#[derive(Clone, Debug)]
pub struct VerificationRecipe {
    pub program: String,
    pub args: Vec<String>,
    pub timeout: Duration,
    pub min_test_count: Option<u32>,
    pub baseline_rerun_on_failure: bool,
    pub recipe_hash: [u8; 32],
}

impl VerificationRecipe {
    pub fn new(
        program: impl Into<String>,
        args: Vec<String>,
        timeout: Duration,
        min_test_count: Option<u32>,
    ) -> Self {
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
            baseline_rerun_on_failure: false,
            recipe_hash: h.finalize().into(),
        }
    }

    pub fn with_baseline_rerun(mut self, enabled: bool) -> Self {
        self.baseline_rerun_on_failure = enabled;
        self
    }

    pub fn with_min_test_count(mut self, min_test_count: u32) -> Self {
        self.min_test_count = Some(min_test_count);
        self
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
    pub anti_tamper_reasons: Vec<String>,
}

struct TreeExecOutput {
    outcome: TerminalVerifyOutcome,
    stdout: String,
    confirmed_stopped: bool,
    detail: Option<String>,
}

async fn read_capped<R: AsyncReadExt + Unpin>(mut reader: R, cap: usize) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    while let Ok(n) = reader.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        if buf.len() < cap {
            let take = (cap - buf.len()).min(n);
            buf.extend_from_slice(&chunk[..take]);
        }
    }
    String::from_utf8_lossy(&buf).to_string()
}

async fn execute_recipe_on_tree(
    private_integration_repo: &Path,
    tree_oid: &str,
    recipe: &VerificationRecipe,
    sandbox: &dyn SandboxProvider,
) -> Result<TreeExecOutput, KernelError> {
    let clean_dir = TempDir::new()?;
    let mat_dir = clean_dir.path().join("tree");
    if let Err(e) = materialize_frozen_tree(private_integration_repo, tree_oid, &mat_dir) {
        return Ok(TreeExecOutput {
            outcome: TerminalVerifyOutcome::InfraError,
            stdout: String::new(),
            confirmed_stopped: true,
            detail: Some(format!("materialization failed: {e}")),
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
            return Ok(TreeExecOutput {
                outcome: TerminalVerifyOutcome::InfraError,
                stdout: String::new(),
                confirmed_stopped: true,
                detail: Some(format!("sandbox prepare failed: {e}")),
            });
        }
    };

    let mut proc = match SupervisedProcess::spawn(&prepared) {
        Ok(p) => p,
        Err(e) => {
            return Ok(TreeExecOutput {
                outcome: TerminalVerifyOutcome::InfraError,
                stdout: String::new(),
                confirmed_stopped: true,
                detail: Some(format!("spawn failed: {e}")),
            });
        }
    };

    let stdout_task = proc
        .take_stdout()
        .map(|out| tokio::spawn(read_capped(out, 64 * 1024)));
    let stderr_task = proc
        .take_stderr()
        .map(|err| tokio::spawn(read_capped(err, 16 * 1024)));

    let status_opt = proc.wait_with_timeout(recipe.timeout).await?;
    let (outcome, confirmed_stopped) = match status_opt {
        Some(status) => {
            if status.success() {
                (TerminalVerifyOutcome::Passed, true)
            } else {
                (TerminalVerifyOutcome::Failed, true)
            }
        }
        None => {
            let st = proc.terminate_and_confirm(Duration::from_millis(500)).await;
            (TerminalVerifyOutcome::InfraError, st == ProcessState::Stopped)
        }
    };

    let stdout = match stdout_task {
        Some(h) => tokio::time::timeout(Duration::from_millis(250), h)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default(),
        None => String::new(),
    };
    if let Some(h) = stderr_task {
        let _ = tokio::time::timeout(Duration::from_millis(100), h).await;
    }

    Ok(TreeExecOutput {
        outcome,
        stdout,
        confirmed_stopped,
        detail: None,
    })
}

/// Executes verification inside a clean, credential-free, offline sandbox over the frozen `tree_oid`.
/// Zero Bot-writable caches are mounted. Mints `VerifiedCandidate` ONLY on `Passed` with zero anti-tamper hits.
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

    let exec = execute_recipe_on_tree(private_integration_repo, tree_oid, recipe, sandbox).await?;
    let mut outcome = exec.outcome;
    let mut confirmed_stopped = exec.confirmed_stopped;
    let mut baseline_note = String::new();

    // Baseline rerun on candidate failure to classify pre-existing/flaky baseline failures.
    if outcome == TerminalVerifyOutcome::Failed && recipe.baseline_rerun_on_failure {
        if let Ok(base_tree_oid) = git_stdout(
            private_integration_repo,
            GitOpClass::ReadOnly,
            &["rev-parse", &format!("{base_oid}^{{tree}}")],
        ) {
            let base_exec =
                execute_recipe_on_tree(private_integration_repo, &base_tree_oid, recipe, sandbox)
                    .await?;
            confirmed_stopped = confirmed_stopped && base_exec.confirmed_stopped;
            if base_exec.outcome != TerminalVerifyOutcome::Passed {
                outcome = TerminalVerifyOutcome::Flaky;
                baseline_note = ", baseline_rerun=failed->Flaky".to_string();
            } else {
                baseline_note = ", baseline_rerun=passed".to_string();
            }
        }
    }

    permits.finalize(permit_id, confirmed_stopped);

    let observed_tests = parse_observed_test_count(&exec.stdout);
    let mut anti_tamper_reasons = Vec::new();
    if outcome == TerminalVerifyOutcome::Passed {
        let count_report =
            inspect_anti_tampering("", &[], &[], recipe.min_test_count, observed_tests);
        anti_tamper_reasons.extend(count_report.reasons);
    }

    let env_id = format!("{:?}:{}", sandbox.tier(), sandbox.capabilities().provider_name);
    let verified = if outcome == TerminalVerifyOutcome::Passed && anti_tamper_reasons.is_empty() {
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

    let detail_part = exec
        .detail
        .map(|d| format!(", detail={d}"))
        .unwrap_or_default();
    let count_part = observed_tests
        .map(|n| format!(", tests_passed={n}"))
        .unwrap_or_default();

    Ok(VerificationExecutionResult {
        verification_id,
        outcome,
        evidence_summary: format!("outcome={outcome:?}, env={env_id}{count_part}{baseline_note}{detail_part}"),
        verified,
        anti_tamper_reasons,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anti_tamper_detects_skip_markers_recipe_edits_and_count_drop() {
        let diff = "+#[ignore]\n+fn test_skipped() {}\n-fn old() {}\n+it.skip('foo', () => {})\n";
        let report = inspect_anti_tampering(
            diff,
            &["src/lib.rs".into(), ".github/workflows/ci.yml".into()],
            &["scripts/custom-verify.sh".into()],
            Some(10),
            Some(4),
        );
        assert!(report.suspicious);
        assert!(report.reasons.iter().any(|r| r.contains("#[ignore]")));
        assert!(report.reasons.iter().any(|r| r.contains(".skip(")));
        assert!(report.reasons.iter().any(|r| r.contains(".github/workflows/ci.yml")));
        assert!(report.reasons.iter().any(|r| r.contains("dropped below recipe minimum 10")));
    }

    #[test]
    fn parse_test_count_handles_common_runners() {
        assert_eq!(
            parse_observed_test_count("test result: ok. 12 passed; 0 failed; 0 ignored"),
            Some(12)
        );
        assert_eq!(
            parse_observed_test_count("TESTS_PASSED=7\n"),
            Some(7)
        );
        assert_eq!(
            parse_observed_test_count("--- PASS: TestA (0.00s)\n--- PASS: TestB (0.00s)\n"),
            Some(2)
        );
    }
}
