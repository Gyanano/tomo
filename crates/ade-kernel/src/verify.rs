use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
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
    "#[ignore =",
    "#[ignore=",
    "#[ignore(",
    ".skip(",
    "test.skip",
    "it.skip",
    "describe.skip",
    "xit(",
    "xtest(",
    "xdescribe(",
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

fn contains_marker_with_boundary(line: &str, marker: &str) -> bool {
    let needs_ident_boundary = matches!(marker, "xit(" | "xtest(" | "xdescribe(");
    if !needs_ident_boundary {
        return line.contains(marker);
    }
    let bytes = line.as_bytes();
    let mut offset = 0;
    while let Some(rel) = line[offset..].find(marker) {
        let idx = offset + rel;
        let preceded_by_ident = idx > 0
            && (bytes[idx - 1].is_ascii_alphanumeric() || bytes[idx - 1] == b'_');
        if !preceded_by_ident {
            return true;
        }
        offset = idx + marker.len();
    }
    false
}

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
            if contains_marker_with_boundary(added, marker) && matched_markers.insert(*marker) {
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

/// Strict parser extracting passed test counts from structured test runner summary lines
/// (supports Rust `cargo test`, pytest, jest/vitest summary lines, and Go `--- PASS:`).
pub fn parse_observed_test_count(stdout: &str) -> Option<u32> {
    let mut total: u32 = 0;
    let mut found = false;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("--- PASS:") {
            total = total.saturating_add(1);
            found = true;
            continue;
        }
        // Rust cargo test summary: "test result: ok. N passed; M failed; ..."
        if let Some(rest) = trimmed.strip_prefix("test result:") {
            let tokens: Vec<&str> = rest
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|t| !t.is_empty())
                .collect();
            for win in tokens.windows(2) {
                if win[1] == "passed" {
                    if let Ok(n) = win[0].parse::<u32>() {
                        total = total.saturating_add(n);
                        found = true;
                        break;
                    }
                }
            }
            continue;
        }
        // Jest/Vitest/Mocha/Pytest summary lines
        if trimmed.starts_with("Tests:")
            || trimmed.starts_with("===")
            || trimmed.ends_with("passing")
            || trimmed.contains(" passed in ")
        {
            let tokens: Vec<&str> = trimmed
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|t| !t.is_empty())
                .collect();
            for win in tokens.windows(2) {
                if win[1].eq_ignore_ascii_case("passed") || win[1].eq_ignore_ascii_case("passing")
                {
                    if let Ok(n) = win[0].parse::<u32>() {
                        total = total.saturating_add(n);
                        found = true;
                        break;
                    }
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

/// Extracts normalized failure signatures from verification stdout + stderr so baseline reruns
/// only classify a candidate failure as `Flaky` when candidate did not introduce new regressions.
fn extract_failure_signatures(stdout: &str, stderr: &str) -> BTreeSet<String> {
    let mut sigs = BTreeSet::new();
    for line in stdout.lines().chain(stderr.lines()) {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.contains("FAILED")
            || t.starts_with("--- FAIL:")
            || t.starts_with("FAIL ")
            || t.starts_with("AssertionError")
            || t.contains("panicked at")
            || t.starts_with("E       ")
        {
            sigs.insert(t.chars().take(160).collect());
        }
    }
    sigs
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
    pub denied_read_paths: Vec<PathBuf>,
    pub recipe_hash: [u8; 32],
}

impl VerificationRecipe {
    fn compute_hash(
        program: &str,
        args: &[String],
        min_test_count: Option<u32>,
        baseline_rerun_on_failure: bool,
    ) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"ADE-VERIFY-RECIPE-V2\0");
        h.update((program.len() as u64).to_be_bytes());
        h.update(program.as_bytes());
        h.update((args.len() as u64).to_be_bytes());
        for a in args {
            h.update((a.len() as u64).to_be_bytes());
            h.update(a.as_bytes());
        }
        match min_test_count {
            Some(n) => {
                h.update([1u8]);
                h.update(n.to_be_bytes());
            }
            None => h.update([0u8]),
        }
        h.update([u8::from(baseline_rerun_on_failure)]);
        h.finalize().into()
    }

    pub fn new(
        program: impl Into<String>,
        args: Vec<String>,
        timeout: Duration,
        min_test_count: Option<u32>,
    ) -> Self {
        let program = program.into();
        let recipe_hash = Self::compute_hash(&program, &args, min_test_count, false);
        Self {
            program,
            args,
            timeout,
            min_test_count,
            baseline_rerun_on_failure: false,
            denied_read_paths: Vec::new(),
            recipe_hash,
        }
    }

    pub fn with_baseline_rerun(mut self, enabled: bool) -> Self {
        self.baseline_rerun_on_failure = enabled;
        self.recipe_hash = Self::compute_hash(
            &self.program,
            &self.args,
            self.min_test_count,
            self.baseline_rerun_on_failure,
        );
        self
    }

    pub fn with_min_test_count(mut self, min_test_count: u32) -> Self {
        self.min_test_count = Some(min_test_count);
        self.recipe_hash = Self::compute_hash(
            &self.program,
            &self.args,
            self.min_test_count,
            self.baseline_rerun_on_failure,
        );
        self
    }

    pub fn with_denied_read_paths(mut self, paths: Vec<PathBuf>) -> Self {
        self.denied_read_paths = paths;
        self
    }
}

struct HeavyPermitLedgerInner {
    max_permits: usize,
    merge_reserved: usize,
    next_id: u64,
    active: BTreeMap<u64, (AttemptId, HeavyPhase, bool /* is_merge */)>,
    unknown_held: BTreeSet<u64>,
}

/// Supervisor-held heavy permit ledger (T6).
/// Reserves >= 1 dedicated slot for merge-queue verification and releases ONLY on `ConfirmedStopped`.
/// Cloning shares the same underlying ledger so multi-repository daemons enforce one daemon-wide cap.
#[derive(Clone)]
pub struct HeavyPermitLedger {
    inner: Arc<Mutex<HeavyPermitLedgerInner>>,
}

impl HeavyPermitLedger {
    pub fn new(max_permits: usize, merge_reserved: usize) -> Self {
        let max_permits = max_permits.max(1);
        let merge_reserved = merge_reserved.min(max_permits);
        Self {
            inner: Arc::new(Mutex::new(HeavyPermitLedgerInner {
                max_permits,
                merge_reserved,
                next_id: 1,
                active: BTreeMap::new(),
                unknown_held: BTreeSet::new(),
            })),
        }
    }

    pub fn in_use(&self) -> usize {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.active.len() + g.unknown_held.len()
    }

    pub fn acquire(&mut self, attempt_id: AttemptId, is_merge: bool) -> Result<u64, KernelError> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let used = g.active.len() + g.unknown_held.len();
        let limit = if is_merge {
            g.max_permits
        } else {
            g.max_permits.saturating_sub(g.merge_reserved)
        };
        if used >= limit {
            return Err(KernelError::HeavyPermitExhausted);
        }
        let id = g.next_id;
        g.next_id += 1;
        g.active.insert(id, (attempt_id, HeavyPhase::Running, is_merge));
        Ok(id)
    }

    /// Releases permit ONLY if OS process exit is confirmed stopped; otherwise holds conservatively as `Unknown`.
    pub fn finalize(&mut self, permit_id: u64, confirmed_stopped: bool) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if confirmed_stopped {
            g.active.remove(&permit_id);
            g.unknown_held.remove(&permit_id);
        } else if g.active.remove(&permit_id).is_some() {
            g.unknown_held.insert(permit_id);
        }
    }
}

pub struct VerificationExecutionResult {
    pub verification_id: String,
    pub outcome: TerminalVerifyOutcome,
    pub evidence_summary: String,
    pub verified: Option<VerifiedCandidate>,
    pub anti_tamper_reasons: Vec<String>,
    pub confirmed_stopped: bool,
}

struct TreeExecOutput {
    outcome: TerminalVerifyOutcome,
    stdout: String,
    stderr: String,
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
            stderr: String::new(),
            confirmed_stopped: true,
            detail: Some(format!("materialization failed: {e}")),
        });
    }

    // F-02: Always include global settings.json literal(s) in denied_read_paths for both
    // verification and baseline rerun sandboxes (never denying ~/.tomo as a whole).
    let mut denied_read_paths = recipe.denied_read_paths.clone();
    for p in crate::settings::canonical_settings_deny_paths(
        &crate::settings::default_settings_path(),
    ) {
        if !denied_read_paths.contains(&p) {
            denied_read_paths.push(p);
        }
    }

    let spec = CommandSpec {
        program: recipe.program.clone(),
        args: recipe.args.clone(),
        cwd: mat_dir,
        env_allowlist: BTreeMap::new(), // Zero credentials, zero Bot caches
        network_allowed: false,
        writable_paths: vec![],
        denied_read_paths,
        kernel_port: None,
        read_only_cwd: false,
        auto_system_proxy: false,
        proxy_env_overrides: BTreeMap::new(),
    };
    let prepared = match sandbox.prepare(&spec) {
        Ok(p) => p,
        Err(e) => {
            return Ok(TreeExecOutput {
                outcome: TerminalVerifyOutcome::InfraError,
                stdout: String::new(),
                stderr: String::new(),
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
                stderr: String::new(),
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
    let stderr = match stderr_task {
        Some(h) => tokio::time::timeout(Duration::from_millis(200), h)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default(),
        None => String::new(),
    };

    Ok(TreeExecOutput {
        outcome,
        stdout,
        stderr,
        confirmed_stopped,
        detail: None,
    })
}

/// Crate-internal lock-free sandboxed verification execution (caller acquires/finalizes heavy permit under lock — F-21).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_sandboxed_verification_without_permit(
    repo_id: RepoId,
    target_ref: &TargetRef,
    private_integration_repo: &Path,
    base_oid: &str,
    head_oid: &str,
    tree_oid: &str,
    policy_revision: u64,
    recipe: &VerificationRecipe,
    sandbox: &dyn SandboxProvider,
    verification_id: String,
) -> Result<VerificationExecutionResult, KernelError> {
    let exec = execute_recipe_on_tree(private_integration_repo, tree_oid, recipe, sandbox).await?;
    let mut outcome = exec.outcome;
    let mut confirmed_stopped = exec.confirmed_stopped;
    let mut baseline_note = String::new();

    // Baseline rerun on candidate failure: only classify Flaky if baseline ALSO fails cleanly
    // (NOT InfraError) AND candidate did not introduce additional distinct failure signatures.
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
            match base_exec.outcome {
                TerminalVerifyOutcome::Failed => {
                    let cand_sigs = extract_failure_signatures(&exec.stdout, &exec.stderr);
                    let base_sigs =
                        extract_failure_signatures(&base_exec.stdout, &base_exec.stderr);
                    let same_or_subset = if cand_sigs.is_empty() && base_sigs.is_empty() {
                        exec.stderr.trim() == base_exec.stderr.trim()
                    } else {
                        !base_sigs.is_empty() && cand_sigs.is_subset(&base_sigs)
                    };
                    if same_or_subset {
                        outcome = TerminalVerifyOutcome::Flaky;
                        baseline_note = ", baseline_rerun=matching_failure->Flaky".to_string();
                    } else {
                        baseline_note = ", baseline_rerun=distinct_regression->Failed".to_string();
                    }
                }
                TerminalVerifyOutcome::InfraError => {
                    outcome = TerminalVerifyOutcome::InfraError;
                    baseline_note = ", baseline_rerun=InfraError".to_string();
                }
                TerminalVerifyOutcome::Passed | TerminalVerifyOutcome::Flaky => {
                    baseline_note = ", baseline_rerun=passed".to_string();
                }
            }
        }
    }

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
    let failure_snippet = if outcome != TerminalVerifyOutcome::Passed {
        let raw = if !exec.stderr.trim().is_empty() {
            exec.stderr.trim()
        } else {
            exec.stdout.trim()
        };
        if raw.is_empty() {
            String::new()
        } else {
            let compact: String = raw
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" | ")
                .chars()
                .take(280)
                .collect();
            format!(", output={compact}")
        }
    } else {
        String::new()
    };
    let count_part = observed_tests
        .map(|n| format!(", tests_passed={n}"))
        .unwrap_or_default();

    Ok(VerificationExecutionResult {
        verification_id,
        outcome,
        evidence_summary: format!(
            "outcome={outcome:?}, env={env_id}{count_part}{baseline_note}{detail_part}{failure_snippet}"
        ),
        verified,
        anti_tamper_reasons,
        confirmed_stopped,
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
    let res = execute_sandboxed_verification_without_permit(
        repo_id,
        target_ref,
        private_integration_repo,
        base_oid,
        head_oid,
        tree_oid,
        policy_revision,
        recipe,
        sandbox,
        verification_id,
    )
    .await;
    match res {
        Ok(vres) => {
            permits.finalize(permit_id, vres.confirmed_stopped);
            Ok(vres)
        }
        Err(e) => {
            permits.finalize(permit_id, true);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anti_tamper_detects_skip_markers_recipe_edits_and_count_drop() {
        let diff = "+#[ignore = \"skip\"]\n+fn test_skipped() {}\n-fn old() {}\n+it.skip('foo', () => {})\n";
        let report = inspect_anti_tampering(
            diff,
            &["src/lib.rs".into(), ".github/workflows/ci.yml".into()],
            &["scripts/custom-verify.sh".into()],
            Some(10),
            Some(4),
        );
        assert!(report.suspicious);
        assert!(report.reasons.iter().any(|r| r.contains("#[ignore")));
        assert!(report.reasons.iter().any(|r| r.contains(".skip(")));
        assert!(report.reasons.iter().any(|r| r.contains(".github/workflows/ci.yml")));
        // Bonus F-24: `exit(1)` must NOT trigger false-positive `xit(` match
        let clean_diff = "+    std::process::exit(1);\n";
        assert!(!inspect_anti_tampering(clean_diff, &[], &[], None, None).suspicious);
        let xit_diff = "+  xit('disabled test', () => {});\n";
        assert!(inspect_anti_tampering(xit_diff, &[], &[], None, None).suspicious);
    }

    #[test]
    fn parse_test_count_handles_structured_runner_summaries() {
        assert_eq!(
            parse_observed_test_count("test result: ok. 12 passed; 0 failed; 0 ignored"),
            Some(12)
        );
        assert_eq!(
            parse_observed_test_count("Tests:       7 passed, 7 total\n"),
            Some(7)
        );
        assert_eq!(
            parse_observed_test_count("--- PASS: TestA (0.00s)\n--- PASS: TestB (0.00s)\n"),
            Some(2)
        );
        // Arbitrary spoofed echo lines must NOT inflate test counts
        assert_eq!(parse_observed_test_count("TESTS_PASSED=999\n"), None);
    }
}
