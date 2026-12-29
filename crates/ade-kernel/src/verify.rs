use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ade_harness::{CommandSpec, SandboxProvider, SupervisedProcess};
use ade_proto::{
    AttemptId, GitOpClass, HeavyPhase, ProcessState, TerminalVerifyOutcome,
};
use ade_workspace::{git_stdout, materialize_frozen_tree};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::io::AsyncReadExt;

use crate::credentials::{CandidateBinding, VerifiedCandidate};
use crate::error::KernelError;

/// Suspicious test-tampering audit report (neutralizes A6 test skip / recipe edit / test count drop).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AntiTamperReport {
    pub suspicious: bool,
    pub reasons: Vec<String>,
}

/// Fail-closed anti-tamper gate result for `AutoMerge` (`docs/ade-spec.md` v2.2 B20/B23, T7.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutoMergeTamperStatus {
    Clean,
    Manual(Vec<String>),
}

/// Fail-closed anti-tamper audit for `AutoMerge`.
/// Missing `min_test_count` or uncomputable `entry_closure` returns `Manual(reasons)`.
pub fn check_auto_merge_anti_tamper(
    diff_text: &str,
    changed_paths: &[String],
    extra_recipe_paths: &[String],
    min_test_count: Option<u32>,
    observed_test_count: Option<u32>,
    entry_closure: Option<&[String]>,
) -> AutoMergeTamperStatus {
    let mut reasons = Vec::new();
    if min_test_count.is_none() {
        reasons.push("verification recipe lacks min_test_count (fail-closed)".to_string());
    }
    match entry_closure {
        None => {
            reasons.push("verification recipe entry_closure could not be computed (fail-closed)".to_string());
        }
        Some(closure) => {
            let norm_closure: BTreeSet<String> = closure
                .iter()
                .filter_map(|p| ade_policy::normalize_repo_path(p))
                .filter(|p| !p.is_empty())
                .collect();
            for path in changed_paths {
                let Some(norm) = ade_policy::normalize_repo_path(path) else {
                    reasons.push(format!("path traversal outside repo root: `{path}`"));
                    continue;
                };
                if norm_closure
                    .iter()
                    .any(|e| norm == *e || norm.starts_with(&format!("{e}/")))
                {
                    reasons.push(format!(
                        "candidate modified verification entry_closure path `{path}`"
                    ));
                }
            }
        }
    }
    let report = inspect_anti_tampering(
        diff_text,
        changed_paths,
        extra_recipe_paths,
        min_test_count,
        observed_test_count,
    );
    reasons.extend(report.reasons);
    if reasons.is_empty() {
        AutoMergeTamperStatus::Clean
    } else {
        AutoMergeTamperStatus::Manual(reasons)
    }
}

/// Computes the verification recipe's entry closure against `base_oid` inside `repo`.
/// Returns `None` (fail-closed -> `Manual`) whenever the closure cannot be determined reliably.
pub fn compute_recipe_entry_closure(
    repo: &Path,
    base_oid: &str,
    recipe: &VerificationRecipe,
) -> Option<Vec<String>> {
    if base_oid.trim().is_empty() {
        return None;
    }
    let base = Path::new(&recipe.program)
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())?;
    let exists_in_base = |rel: &str| -> bool {
        let spec = format!("{base_oid}:{rel}");
        git_stdout(repo, GitOpClass::ReadOnly, &["cat-file", "-e", &spec]).is_ok()
    };
    let mut closure = BTreeSet::new();
    match base.as_str() {
        "npm" | "pnpm" | "yarn" | "bun" => {
            let subpkg = package_json_dir_for_recipe(recipe).ok()??;
            let pkg_path = match subpkg {
                Some(dir) => format!("{dir}/package.json"),
                None => "package.json".to_string(),
            };
            if !exists_in_base(&pkg_path) {
                return None;
            }
            closure.insert(pkg_path);
        }
        "cargo" => {
            if !exists_in_base("Cargo.toml") {
                return None;
            }
            closure.insert("Cargo.toml".to_string());
        }
        "sh" | "bash" | "node" | "python" | "python3" => {
            let script = recipe
                .args
                .iter()
                .find(|a| !a.starts_with('-') && a.contains('/'))
                .or_else(|| recipe.args.iter().find(|a| !a.starts_with('-')))?;
            if script.contains(' ') || !exists_in_base(script) {
                return None;
            }
            closure.insert(script.clone());
        }
        _ => return None,
    }
    if closure.is_empty() {
        None
    } else {
        Some(closure.into_iter().collect())
    }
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
    ".npmrc",
    "web/.npmrc",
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

/// Default wall-clock limit for one verification run when settings do not override it.
pub const DEFAULT_VERIFY_TIMEOUT: Duration = Duration::from_secs(600);

const MAX_EVIDENCE_EXCERPT_BYTES: usize = 4 * 1024;

/// Reads the whole stream, keeping the first and last `cap` bytes. Test runners print failures and
/// summaries last, so dropping the tail would hide both the error and the passed-test counts.
async fn read_head_and_tail<R: AsyncReadExt + Unpin>(mut reader: R, cap: usize) -> String {
    let mut head = Vec::new();
    let mut tail: VecDeque<u8> = VecDeque::new();
    let mut omitted = false;
    let mut chunk = [0u8; 8192];
    while let Ok(n) = reader.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        let to_head = (cap - head.len()).min(n);
        head.extend_from_slice(&chunk[..to_head]);
        tail.extend(&chunk[to_head..n]);
        if tail.len() > cap {
            tail.drain(..tail.len() - cap);
            omitted = true;
        }
    }
    if omitted {
        head.extend_from_slice(b"\n... [output omitted] ...\n");
    }
    head.extend(tail);
    String::from_utf8_lossy(&head).to_string()
}

/// Returns the last `max_bytes` of `text`, starting at a line boundary when one is available.
fn tail_excerpt(text: &str, max_bytes: usize) -> &str {
    let trimmed = text.trim();
    if trimmed.len() <= max_bytes {
        return trimmed;
    }
    let mut start = trimmed.len() - max_bytes;
    while !trimmed.is_char_boundary(start) {
        start += 1;
    }
    let tail = &trimmed[start..];
    match tail.find('\n') {
        Some(nl) if nl + 1 < tail.len() => &tail[nl + 1..],
        _ => tail,
    }
}

/// Builds the failure excerpt from both streams: compilers report on stderr while test failures
/// usually land on stdout. Each stream may use the half the other one leaves unused.
fn failure_excerpt(stdout: &str, stderr: &str) -> String {
    let half = MAX_EVIDENCE_EXCERPT_BYTES / 2;
    let out_len = stdout.trim().len();
    let err_len = stderr.trim().len();
    let out = tail_excerpt(stdout, MAX_EVIDENCE_EXCERPT_BYTES - err_len.min(half));
    let err = tail_excerpt(stderr, MAX_EVIDENCE_EXCERPT_BYTES - out_len.min(half));
    match (out.is_empty(), err.is_empty()) {
        (true, _) => err.to_string(),
        (false, true) => out.to_string(),
        (false, false) => format!("{out}\n{err}"),
    }
}

/// `sandbox-exec` exits with 71 (`EX_OSERR`) when it cannot apply the profile or exec the program.
/// The recipe never ran, so this is an infrastructure problem rather than a failing candidate.
fn is_sandbox_launch_failure(exit_code: Option<i32>, stderr: &str) -> bool {
    exit_code == Some(71)
        && stderr
            .lines()
            .any(|l| l.trim_start().starts_with("sandbox-exec:"))
}

async fn execute_recipe_on_tree(
    private_integration_repo: &Path,
    tree_oid: &str,
    recipe: &VerificationRecipe,
    sandbox: &dyn SandboxProvider,
) -> Result<TreeExecOutput, KernelError> {
    let infra_error = |detail: String| TreeExecOutput {
        outcome: TerminalVerifyOutcome::InfraError,
        stdout: String::new(),
        stderr: String::new(),
        confirmed_stopped: true,
        detail: Some(detail),
    };
    let clean_dir = match TempDir::new() {
        Ok(d) => d,
        Err(e) => return Ok(infra_error(format!("temp dir creation failed: {e}"))),
    };
    let mat_dir = clean_dir.path().join("tree");
    if let Err(e) = materialize_frozen_tree(private_integration_repo, tree_oid, &mat_dir) {
        return Ok(infra_error(format!("materialization failed: {e}")));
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
        read_only_paths: vec![],
        auto_system_proxy: false,
        proxy_env_overrides: BTreeMap::new(),
    };
    let prepared = match sandbox.prepare(&spec) {
        Ok(p) => p,
        Err(e) => {
            return Ok(infra_error(format!("sandbox prepare failed: {e}")));
        }
    };

    let mut proc = match SupervisedProcess::spawn(&prepared) {
        Ok(p) => p,
        Err(e) => {
            return Ok(infra_error(format!("spawn failed: {e}")));
        }
    };

    let stdout_task = proc
        .take_stdout()
        .map(|out| tokio::spawn(read_head_and_tail(out, 256 * 1024)));
    let stderr_task = proc
        .take_stderr()
        .map(|err| tokio::spawn(read_head_and_tail(err, 64 * 1024)));

    // An early return here would strand the attempt in `Verifying` with its permit held.
    let status_opt = match proc.wait_with_timeout(recipe.timeout).await {
        Ok(st) => st,
        Err(e) => {
            let st = proc.terminate_and_confirm(Duration::from_millis(500)).await;
            return Ok(TreeExecOutput {
                confirmed_stopped: st == ProcessState::Stopped,
                ..infra_error(format!("waiting for the verify process failed: {e}"))
            });
        }
    };
    let exit_code = status_opt.as_ref().and_then(|s| s.code());
    let mut detail = None;
    let (mut outcome, confirmed_stopped) = match status_opt {
        Some(status) => {
            if status.success() {
                (TerminalVerifyOutcome::Passed, true)
            } else {
                (TerminalVerifyOutcome::Failed, true)
            }
        }
        None => {
            let st = proc.terminate_and_confirm(Duration::from_millis(500)).await;
            detail = Some(format!("timed out after {}s", recipe.timeout.as_secs()));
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

    if outcome == TerminalVerifyOutcome::Failed && is_sandbox_launch_failure(exit_code, &stderr) {
        outcome = TerminalVerifyOutcome::InfraError;
        detail = Some(format!("sandbox could not start '{}'", recipe.program));
    }

    Ok(TreeExecOutput {
        outcome,
        stdout,
        stderr,
        confirmed_stopped,
        detail,
    })
}

/// Validates a repo-relative subpackage directory preserving original case (git objects are
/// case-sensitive, R1-02). Rejects absolute paths and `..` traversal.
fn normalize_relative_dir_preserve_case(raw: &str) -> Option<String> {
    let replaced = raw.replace('\\', "/");
    if replaced.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in replaced.split('/') {
        match seg {
            "" | "." => continue,
            ".." => return None,
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

/// Extracts the package directory containing the `package.json` whose scripts a package-manager
/// verification command invokes:
/// - `Ok(None)` when the command is not a package-manager recipe (skip script audit).
/// - `Ok(Some(None))` / `Ok(Some(Some(dir)))` for a valid package-manager recipe.
/// - `Err(reason)` when the package directory is unsafe (e.g. contains `..` or is absolute),
///   causing verification to fail closed instead of bypassing the audit (R1-02).
fn package_json_dir_for_recipe(
    recipe: &VerificationRecipe,
) -> Result<Option<Option<String>>, String> {
    let base = Path::new(&recipe.program)
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase());
    let Some(base) = base else {
        return Ok(None);
    };
    if !matches!(base.as_str(), "npm" | "pnpm" | "yarn" | "bun") {
        return Ok(None);
    }
    let mut subpkg: Option<String> = None;
    let mut i = 0;
    while i < recipe.args.len() {
        let arg = recipe.args[i].as_str();
        if matches!(arg, "--prefix" | "--dir" | "--cwd" | "-C") {
            if let Some(val) = recipe.args.get(i + 1) {
                subpkg = Some(val.trim().to_string());
                i += 2;
                continue;
            }
        } else if let Some(val) = arg
            .strip_prefix("--prefix=")
            .or_else(|| arg.strip_prefix("--dir="))
            .or_else(|| arg.strip_prefix("--cwd="))
        {
            subpkg = Some(val.trim().to_string());
        }
        i += 1;
    }
    if let Some(ref d) = subpkg {
        let norm = normalize_relative_dir_preserve_case(d)
            .ok_or_else(|| format!("unsafe package directory `{d}` in verification recipe"))?;
        return Ok(Some(if norm.is_empty() { None } else { Some(norm) }));
    }
    Ok(Some(None))
}

/// Rejects candidate trees that modify, add, or delete `package.json` `"scripts"` for a
/// package-manager verification recipe (R1-02 / T7). Dependencies remain editable.
fn check_package_scripts_unchanged(
    private_integration_repo: &Path,
    base_oid: &str,
    tree_oid: &str,
    recipe: &VerificationRecipe,
) -> Option<String> {
    let subpkg_opt = match package_json_dir_for_recipe(recipe) {
        Ok(Some(dir)) => dir,
        Ok(None) => return None,
        Err(reason) => return Some(reason),
    };
    let mut rel_paths = BTreeSet::new();
    rel_paths.insert("package.json".to_string());
    if let Some(sub) = subpkg_opt {
        rel_paths.insert(format!("{sub}/package.json"));
    }
    // Also inspect any package.json changed between base_oid and tree_oid (catches case variants
    // and workspace subpackages).
    if let Ok(changed) = git_stdout(
        private_integration_repo,
        GitOpClass::ReadOnly,
        &["diff", "--name-only", base_oid, tree_oid],
    ) {
        for line in changed.lines() {
            let trimmed = line.trim();
            if trimmed.eq_ignore_ascii_case("package.json")
                || trimmed.to_ascii_lowercase().ends_with("/package.json")
            {
                rel_paths.insert(trimmed.to_string());
            }
        }
    }
    let read_scripts = |oid: &str, rel: &str| -> Result<Option<serde_json::Value>, String> {
        let spec = format!("{oid}:{rel}");
        // Distinguish missing file (`cat-file -e` fails) from malformed content.
        if git_stdout(
            private_integration_repo,
            GitOpClass::ReadOnly,
            &["cat-file", "-e", &spec],
        )
        .is_err()
        {
            return Ok(None);
        }
        let text = git_stdout(
            private_integration_repo,
            GitOpClass::ReadOnly,
            &["cat-file", "blob", &spec],
        )
        .map_err(|e| format!("failed to read {rel}: {e}"))?;
        let parsed: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| format!("invalid JSON in {rel}: {e}"))?;
        Ok(parsed.get("scripts").cloned())
    };
    for rel in rel_paths {
        let base_scripts = match read_scripts(base_oid, &rel) {
            Ok(v) => v,
            Err(e) => return Some(e),
        };
        let cand_scripts = match read_scripts(tree_oid, &rel) {
            Ok(v) => v,
            Err(e) => return Some(e),
        };
        if base_scripts != cand_scripts {
            return Some(format!(
                "candidate modified verification scripts in `{rel}`"
            ));
        }
    }
    None
}

/// Crate-internal lock-free sandboxed verification execution (caller acquires/finalizes heavy permit under lock — F-21).
pub(crate) async fn execute_sandboxed_verification_without_permit(
    binding: CandidateBinding,
    private_integration_repo: &Path,
    recipe: &VerificationRecipe,
    sandbox: &dyn SandboxProvider,
    verification_id: String,
) -> Result<VerificationExecutionResult, KernelError> {
    let base_oid = binding.base_oid.as_str();
    let tree_oid = binding.tree_oid.as_str();
    // The recipe runs on `tree_oid` while the merge advances to `head_oid`: they must be the same
    // content, whatever the caller recorded.
    let head_tree = git_stdout(
        private_integration_repo,
        GitOpClass::ReadOnly,
        &["rev-parse", &format!("{}^{{tree}}", binding.head_oid)],
    )?;
    if head_tree.trim() != tree_oid || recipe.recipe_hash != binding.recipe_hash {
        return Err(KernelError::VerificationRejected(
            "candidate commit, tree and recipe do not belong together".to_string(),
        ));
    }
    if let Some(reason) = check_package_scripts_unchanged(
        private_integration_repo,
        base_oid,
        tree_oid,
        recipe,
    ) {
        return Ok(VerificationExecutionResult {
            verification_id,
            outcome: TerminalVerifyOutcome::Failed,
            verified: None,
            evidence_summary: format!("anti-tamper: {reason}"),
            anti_tamper_reasons: vec![reason],
            confirmed_stopped: true,
        });
    }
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
            binding.clone(),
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
        let excerpt = failure_excerpt(&exec.stdout, &exec.stderr);
        if excerpt.is_empty() {
            String::new()
        } else {
            format!(", output=\n{excerpt}")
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

    #[tokio::test]
    async fn head_and_tail_reader_keeps_final_summary_lines() {
        let mut big = "noise line\n".repeat(5_000);
        big.push_str("test result: ok. 7 passed; 0 failed\n");
        let out = read_head_and_tail(big.as_bytes(), 1024).await;
        assert!(out.len() < 2 * 1024 + 64);
        assert!(out.contains("[output omitted]"));
        assert_eq!(parse_observed_test_count(&out), Some(7));
        assert_eq!(read_head_and_tail("short".as_bytes(), 1024).await, "short");
    }

    #[test]
    fn failure_excerpt_keeps_newlines_and_both_streams() {
        let stdout = format!("{}---- my_test stdout ----\nassertion failed", "x\n".repeat(9_000));
        let excerpt = failure_excerpt(&stdout, "error: test failed\nto rerun pass `--lib`");
        assert!(excerpt.len() <= MAX_EVIDENCE_EXCERPT_BYTES + 1);
        assert!(excerpt.contains("---- my_test stdout ----\nassertion failed\nerror: test failed"));
    }

    #[test]
    fn sandbox_launch_failure_requires_exit_71_and_sandbox_exec_message() {
        let msg = "sandbox-exec: execvp() of 'cargo' failed: No such file or directory";
        assert!(is_sandbox_launch_failure(Some(71), msg));
        assert!(!is_sandbox_launch_failure(Some(1), msg));
        assert!(!is_sandbox_launch_failure(Some(71), "test failed"));
        assert!(!is_sandbox_launch_failure(None, msg));
    }
}
