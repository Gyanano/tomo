use std::path::{Path, PathBuf};

use ade_proto::GitOpClass;

use crate::git_safe::{
    changed_paths_between, diff_between_trees, ensure_dir_exists, git_stdout,
    has_local_filter_or_include_config, run_safe_git, WorkspaceError,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedCandidate {
    pub local_ref: String,
    pub base_oid: String,
    pub head_oid: String,
    pub tree_oid: String,
    pub changed_paths: Vec<String>,
    pub diff_text: String,
}

/// Bot-invisible kernel private integration repository (`docs/ade-spec.md` v2.0 §3 Domain 2).
/// Runs every Git operation with hooks, fsmonitor, sshCommand, and external filters disabled.
pub struct PrivateIntegrationRepo {
    path: PathBuf,
}

impl PrivateIntegrationRepo {
    pub fn init_from(
        authoritative_repo: &Path,
        dest_dir: impl AsRef<Path>,
    ) -> Result<Self, WorkspaceError> {
        let dest = dest_dir.as_ref();
        if let Some(parent) = dest.parent() {
            let _ = ensure_dir_exists(parent)?;
        }
        let auth_str = authoritative_repo.to_string_lossy().to_string();
        let dest_str = dest.to_string_lossy().to_string();
        let cwd = dest.parent().unwrap_or_else(|| Path::new("."));
        run_safe_git(
            cwd,
            GitOpClass::WorktreeLocal,
            &["clone", "--local", "--no-hardlinks", &auth_str, &dest_str],
        )?;
        run_safe_git(
            dest,
            GitOpClass::WorktreeLocal,
            &["config", "user.name", "ADE Kernel"],
        )?;
        run_safe_git(
            dest,
            GitOpClass::WorktreeLocal,
            &["config", "user.email", "ade-kernel@local"],
        )?;
        Ok(Self {
            path: ade_proto::os::canonicalize(dest)?,
        })
    }

    /// Opens an existing bot-invisible private integration repository (preserving all `refs/ade-backup/*`
    /// safe-GC backups across restarts), or initializes a fresh clone if absent.
    pub fn open_or_init(
        authoritative_repo: &Path,
        dest_dir: impl AsRef<Path>,
    ) -> Result<Self, WorkspaceError> {
        let dest = dest_dir.as_ref();
        if dest.join(".git").exists() {
            let _ = git_stdout(dest, GitOpClass::ReadOnly, &["rev-parse", "--git-dir"])?;
            let _ = run_safe_git(
                dest,
                GitOpClass::WorktreeLocal,
                &["config", "user.name", "ADE Kernel"],
            );
            let _ = run_safe_git(
                dest,
                GitOpClass::WorktreeLocal,
                &["config", "user.email", "ade-kernel@local"],
            );
            return Ok(Self {
                path: ade_proto::os::canonicalize(dest)?,
            });
        }
        Self::init_from(authoritative_repo, dest)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns true iff `ancestor_oid` is an ancestor of (or equal to) `descendant_oid`
    /// inside this private integration repository.
    pub fn is_ancestor(&self, ancestor_oid: &str, descendant_oid: &str) -> bool {
        run_safe_git(
            &self.path,
            GitOpClass::ReadOnly,
            &["merge-base", "--is-ancestor", ancestor_oid, descendant_oid],
        )
        .is_ok()
    }

    /// Recomputes changed paths and unified diff text between two commits in the private repo
    /// (used after CAS re-merge so A6 and protected-path checks evaluate the real merged tree).
    pub fn changed_paths_and_diff(
        &self,
        base_oid: &str,
        head_oid: &str,
    ) -> Result<(Vec<String>, String), WorkspaceError> {
        let changed = changed_paths_between(&self.path, base_oid, head_oid)?;
        let diff = diff_between_trees(&self.path, base_oid, head_oid)?;
        Ok((changed, diff))
    }

    pub fn target_head_oid(
        authoritative_repo: &Path,
        target_ref: &str,
    ) -> Result<String, WorkspaceError> {
        git_stdout(
            authoritative_repo,
            GitOpClass::ReadOnly,
            &["rev-parse", target_ref],
        )
    }

    /// Fetch a candidate branch from an isolated Attempt repo with `transfer.fsckObjects=true`
    /// and zero execution of Attempt-planted hooks/fsmonitor/filters.
    pub fn fetch_candidate(
        &self,
        attempt_repo: &Path,
        candidate_branch: &str,
        base_oid: &str,
        candidate_slot_name: &str,
    ) -> Result<FetchedCandidate, WorkspaceError> {
        let local_ref = format!("refs/ade-candidates/{candidate_slot_name}");
        let src_ref = if candidate_branch.starts_with("refs/") {
            candidate_branch.to_string()
        } else {
            format!("refs/heads/{candidate_branch}")
        };
        let refspec = format!("{src_ref}:{local_ref}");
        let attempt_str = attempt_repo.to_string_lossy().to_string();
        run_safe_git(
            &self.path,
            GitOpClass::SharedMeta,
            &["fetch", "--force", &attempt_str, &refspec],
        )?;
        let head_oid = git_stdout(&self.path, GitOpClass::ReadOnly, &["rev-parse", &local_ref])?;
        let tree_oid = git_stdout(
            &self.path,
            GitOpClass::ReadOnly,
            &["rev-parse", &format!("{head_oid}^{{tree}}")],
        )?;
        let changed_paths = changed_paths_between(&self.path, base_oid, &head_oid)?;
        let diff_text = diff_between_trees(&self.path, base_oid, &head_oid)?;
        Ok(FetchedCandidate {
            local_ref,
            base_oid: base_oid.to_string(),
            head_oid,
            tree_oid,
            changed_paths,
            diff_text,
        })
    }

    /// Fetch an arbitrary commit object (used by safe GC private backups).
    pub fn fetch_object_to_ref(
        &self,
        src_repo: &Path,
        commit_oid: &str,
        dest_ref: &str,
    ) -> Result<(), WorkspaceError> {
        let src_str = src_repo.to_string_lossy().to_string();
        let refspec = format!("{commit_oid}:{dest_ref}");
        run_safe_git(
            &self.path,
            GitOpClass::SharedMeta,
            &["fetch", "--force", &src_str, &refspec],
        )?;
        Ok(())
    }

    /// Re-verify a candidate against an updated target head by fetching `new_target_head`
    /// into `refs/ade-target/latest`, checking out a detached HEAD there, and performing
    /// a non-fast-forward merge of `candidate_oid` in the bot-invisible private repo.
    pub fn rebase_or_merge_candidate_onto(
        &self,
        _base_oid: &str,
        candidate_oid: &str,
        new_target_head: &str,
        authoritative_repo: &Path,
    ) -> Result<(String, String), WorkspaceError> {
        let auth_str = authoritative_repo.to_string_lossy().to_string();
        let refspec = format!("{new_target_head}:refs/ade-target/latest");
        run_safe_git(
            &self.path,
            GitOpClass::SharedMeta,
            &["fetch", "--force", &auth_str, &refspec],
        )?;
        run_safe_git(
            &self.path,
            GitOpClass::WorktreeLocal,
            &["checkout", "--detach", "--force", new_target_head],
        )?;
        if let Err(err) = run_safe_git(
            &self.path,
            GitOpClass::WorktreeLocal,
            &["merge", "--no-ff", "--no-edit", candidate_oid],
        ) {
            let _ = run_safe_git(&self.path, GitOpClass::WorktreeLocal, &["merge", "--abort"]);
            return Err(err);
        }
        let merged_head_oid =
            git_stdout(&self.path, GitOpClass::ReadOnly, &["rev-parse", "HEAD"])?;
        let merged_tree_oid = git_stdout(
            &self.path,
            GitOpClass::ReadOnly,
            &["rev-parse", "HEAD^{tree}"],
        )?;
        Ok((merged_head_oid, merged_tree_oid))
    }

    /// Linearization point (T7): fetch verified candidate object into authoritative repo
    /// and atomically advance `target_ref` using real Git CAS (`update-ref target new old`),
    /// WITHOUT synchronizing the checked-out working tree.
    ///
    /// Callers persisting a WAL receipt (`MergeCasCommitted`) should invoke this first,
    /// durably commit the receipt, and then call `sync_checked_out_branch_after_cas` (F-23).
    pub fn cas_advance_target_ref_no_sync(
        &self,
        authoritative_repo: &Path,
        target_ref: &str,
        old_oid: &str,
        new_oid: &str,
    ) -> Result<(), WorkspaceError> {
        self.cas_advance_target_ref_inner(authoritative_repo, target_ref, old_oid, new_oid, None)
    }

    /// Dual-phase merge CAS (v2.2 B21): fetches `new_oid` into `authoritative_repo` and executes
    /// a single atomic `git update-ref --stdin` transaction that BOTH updates `target_ref` from
    /// `old_oid` to `new_oid` AND creates `refs/tomo/merge-ops/<merge_operation_id>` pointing at
    /// `new_oid`. Without this marker ref, a post-crash target advancement is treated as ambiguous
    /// Case 4 requiring human reconciliation.
    pub fn cas_advance_target_ref_with_op_no_sync(
        &self,
        authoritative_repo: &Path,
        target_ref: &str,
        old_oid: &str,
        new_oid: &str,
        merge_operation_id: u64,
    ) -> Result<(), WorkspaceError> {
        self.cas_advance_target_ref_inner(
            authoritative_repo,
            target_ref,
            old_oid,
            new_oid,
            Some(merge_operation_id),
        )
    }

    fn cas_advance_target_ref_inner(
        &self,
        authoritative_repo: &Path,
        target_ref: &str,
        old_oid: &str,
        new_oid: &str,
        merge_operation_id: Option<u64>,
    ) -> Result<(), WorkspaceError> {
        let priv_str = self.path.to_string_lossy().to_string();
        let temp_ref = format!("refs/ade-incoming/{}", &new_oid[..new_oid.len().min(12)]);
        let refspec = format!("{new_oid}:{temp_ref}");

        run_safe_git(
            authoritative_repo,
            GitOpClass::SharedMeta,
            &["fetch", "--force", &priv_str, &refspec],
        )?;

        let full_target = normalize_target_ref(target_ref);

        let cas_res = match merge_operation_id {
            Some(op_id) => {
                let op_ref = merge_op_ref_name(op_id);
                let script = format!(
                    "start\nupdate {full_target} {new_oid} {old_oid}\ncreate {op_ref} {new_oid}\nprepare\ncommit\n"
                );
                run_safe_git_update_ref_stdin(authoritative_repo, &script)
            }
            None => run_safe_git(
                authoritative_repo,
                GitOpClass::SharedMeta,
                &["update-ref", &full_target, new_oid, old_oid],
            )
            .map(|_| ()),
        };
        // Clean up incoming staging ref regardless of CAS outcome.
        let _ = run_safe_git(
            authoritative_repo,
            GitOpClass::SharedMeta,
            &["update-ref", "-d", &temp_ref],
        );
        match cas_res {
            Ok(()) => Ok(()),
            Err(WorkspaceError::GitFailed { stderr, .. }) => Err(WorkspaceError::CasMismatch {
                target_ref: full_target,
                old_oid: old_oid.to_string(),
                detail: stderr,
            }),
            Err(e) => Err(e),
        }
    }

    /// Reads the OID recorded in `refs/tomo/merge-ops/<merge_operation_id>`, if present.
    pub fn read_merge_op_ref(
        authoritative_repo: &Path,
        merge_operation_id: u64,
    ) -> Result<Option<String>, WorkspaceError> {
        let op_ref = merge_op_ref_name(merge_operation_id);
        match git_stdout(
            authoritative_repo,
            GitOpClass::ReadOnly,
            &["rev-parse", "--verify", "-q", &op_ref],
        ) {
            Ok(oid) if !oid.is_empty() => Ok(Some(oid)),
            Ok(_) | Err(WorkspaceError::GitFailed { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Deletes `refs/tomo/merge-ops/<merge_operation_id>` once WAL closure is persisted.
    /// Idempotent if the ref does not exist.
    pub fn delete_merge_op_ref(
        authoritative_repo: &Path,
        merge_operation_id: u64,
    ) -> Result<(), WorkspaceError> {
        let op_ref = merge_op_ref_name(merge_operation_id);
        if Self::read_merge_op_ref(authoritative_repo, merge_operation_id)?.is_none() {
            return Ok(());
        }
        let _ = run_safe_git(
            authoritative_repo,
            GitOpClass::SharedMeta,
            &["update-ref", "-d", &op_ref],
        )?;
        Ok(())
    }

    /// Linearization point (T7): fetch verified candidate object into authoritative repo,
    /// atomically advance `target_ref` using real Git CAS (`update-ref target new old`),
    /// and attempt safe working-tree sync if `target_ref` is currently checked out.
    pub fn cas_advance_target_ref(
        &self,
        authoritative_repo: &Path,
        target_ref: &str,
        old_oid: &str,
        new_oid: &str,
    ) -> Result<(), WorkspaceError> {
        self.cas_advance_target_ref_no_sync(authoritative_repo, target_ref, old_oid, new_oid)?;
        let full_target = normalize_target_ref(target_ref);
        // T7 linearization has already committed; attempt safe working-tree sync if
        // `full_target` is currently checked out, never failing or undoing the CAS.
        if let Err(err) = sync_checked_out_branch_after_cas(
            authoritative_repo,
            &full_target,
            old_oid,
            new_oid,
        ) {
            tracing::warn!(
                repo = %authoritative_repo.display(),
                target_ref = %full_target,
                old_oid,
                new_oid,
                error = %err,
                "CAS update-ref succeeded, but working-tree sync failed"
            );
        }
        Ok(())
    }
}

pub const MERGE_OP_REF_PREFIX: &str = "refs/tomo/merge-ops/";

pub fn merge_op_ref_name(merge_operation_id: u64) -> String {
    format!("{MERGE_OP_REF_PREFIX}{merge_operation_id}")
}

fn run_safe_git_update_ref_stdin(repo_dir: &Path, script: &str) -> Result<(), WorkspaceError> {
    use std::io::Write;
    use std::process::Stdio;

    let mut cmd = ade_proto::os::git();
    cmd.env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .current_dir(repo_dir)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.sshCommand=/usr/bin/false",
            "-c",
            ade_proto::os::git_autocrlf(),
            "-c",
            "core.pager=cat",
            "-c",
            "diff.external=",
            "-c",
            "filter.lfs.smudge=",
            "-c",
            "filter.lfs.clean=",
            "-c",
            "filter.lfs.process=",
            "-c",
            "filter.lfs.required=false",
            "-c",
            "transfer.fsckObjects=true",
            "-c",
            "gc.auto=0",
            "update-ref",
            "--stdin",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(script.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(WorkspaceError::GitFailed {
        cmd: "git update-ref --stdin".to_string(),
        stderr,
    })
}

fn normalize_target_ref(target_ref: &str) -> String {
    if target_ref.starts_with("refs/") {
        target_ref.to_string()
    } else {
        format!("refs/heads/{target_ref}")
    }
}

/// Safely synchronizes the checked-out index and working tree of a non-bare authoritative
/// repository after a committed CAS `update-ref` from `old_oid` to `new_oid`.
///
/// Returns `Ok(true)` if the working tree was updated (or already matched), or `Ok(false)` if
/// the repository is bare, `HEAD` is detached or on a different branch, `HEAD` no longer resolves
/// to `new_oid` (F-23), local filter/include drivers are configured (F-01), or
/// `git read-tree -m -u` declined to overwrite dirty local edits.
pub fn sync_checked_out_branch_after_cas(
    authoritative_repo: &Path,
    full_target: &str,
    old_oid: &str,
    new_oid: &str,
) -> Result<bool, WorkspaceError> {
    let is_bare = git_stdout(
        authoritative_repo,
        GitOpClass::ReadOnly,
        &["rev-parse", "--is-bare-repository"],
    )?;
    if is_bare != "false" {
        return Ok(false);
    }

    let normalized_target = normalize_target_ref(full_target);
    let head_ref = match git_stdout(
        authoritative_repo,
        GitOpClass::ReadOnly,
        &["symbolic-ref", "-q", "HEAD"],
    ) {
        Ok(r) => r,
        Err(WorkspaceError::GitFailed { .. }) => return Ok(false),
        Err(e) => return Err(e),
    };
    if head_ref != normalized_target {
        return Ok(false);
    }

    // F-23: Verify HEAD actually resolves to `new_oid` before syncing the working tree.
    let head_oid = match git_stdout(
        authoritative_repo,
        GitOpClass::ReadOnly,
        &["rev-parse", "-q", "--verify", "HEAD"],
    ) {
        Ok(oid) => oid,
        Err(WorkspaceError::GitFailed { .. }) => return Ok(false),
        Err(e) => return Err(e),
    };
    if head_oid != new_oid {
        tracing::warn!(
            repo = %authoritative_repo.display(),
            target_ref = %normalized_target,
            expected_new_oid = new_oid,
            actual_head_oid = %head_oid,
            "skipping working-tree sync after CAS because HEAD does not match new_oid"
        );
        return Ok(false);
    }

    if has_local_filter_or_include_config(authoritative_repo)? {
        tracing::warn!(
            repo = %authoritative_repo.display(),
            target_ref = %normalized_target,
            "skipping working-tree sync after CAS because local filter/include git config is present"
        );
        return Ok(false);
    }

    if old_oid == new_oid {
        return Ok(true);
    }

    match run_safe_git(
        authoritative_repo,
        GitOpClass::WorktreeLocal,
        &["read-tree", "-m", "-u", old_oid, new_oid],
    ) {
        Ok(_) => Ok(true),
        Err(WorkspaceError::GitFailed { stderr, .. }) => {
            tracing::warn!(
                repo = %authoritative_repo.display(),
                target_ref = %normalized_target,
                old_oid,
                new_oid,
                stderr = %stderr,
                "working-tree sync via `git read-tree -m -u` declined after CAS; preserving local user edits"
            );
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// Ensures `integration_ref` (e.g. `refs/heads/tomo/integration`) exists at `base_ref` HEAD
/// inside `authoritative_repo`, returning its current commit OID. Never modifies `base_ref`.
pub fn ensure_integration_branch(
    authoritative_repo: &Path,
    integration_ref: &str,
    base_ref: &str,
) -> Result<String, WorkspaceError> {
    let norm_integ = if integration_ref.starts_with("refs/") {
        integration_ref.to_string()
    } else {
        format!("refs/heads/{integration_ref}")
    };
    if let Ok(existing) = git_stdout(
        authoritative_repo,
        GitOpClass::ReadOnly,
        &["rev-parse", "--verify", &norm_integ],
    ) {
        return Ok(existing.trim().to_string());
    }
    let norm_base = if base_ref.starts_with("refs/") {
        base_ref.to_string()
    } else {
        format!("refs/heads/{base_ref}")
    };
    let base_oid = git_stdout(
        authoritative_repo,
        GitOpClass::ReadOnly,
        &["rev-parse", "--verify", &norm_base],
    )?;
    run_safe_git(
        authoritative_repo,
        GitOpClass::SharedMeta,
        &["update-ref", &norm_integ, base_oid.trim(), "0000000000000000000000000000000000000000"],
    )?;
    Ok(base_oid.trim().to_string())
}

/// Reports how many commits `integration_ref` is ahead of `base_ref`, plus both OIDs and subjects.
/// If `integration_ref` does not exist yet, returns `(0, base_oid, base_oid, vec![])`.
pub fn branch_ahead_commits(
    authoritative_repo: &Path,
    base_ref: &str,
    integration_ref: &str,
) -> Result<(usize, String, String, Vec<String>), WorkspaceError> {
    let norm_base = if base_ref.starts_with("refs/") {
        base_ref.to_string()
    } else {
        format!("refs/heads/{base_ref}")
    };
    let norm_integ = if integration_ref.starts_with("refs/") {
        integration_ref.to_string()
    } else {
        format!("refs/heads/{integration_ref}")
    };
    let base_oid = git_stdout(
        authoritative_repo,
        GitOpClass::ReadOnly,
        &["rev-parse", "--verify", &norm_base],
    )?
    .trim()
    .to_string();
    let Ok(integ_oid) = git_stdout(
        authoritative_repo,
        GitOpClass::ReadOnly,
        &["rev-parse", "--verify", &norm_integ],
    )
    .map(|s| s.trim().to_string()) else {
        return Ok((0, base_oid.clone(), base_oid, Vec::new()));
    };
    if integ_oid == base_oid {
        return Ok((0, base_oid, integ_oid, Vec::new()));
    }
    let range = format!("{base_oid}..{integ_oid}");
    let log_out = git_stdout(
        authoritative_repo,
        GitOpClass::ReadOnly,
        &["log", "--format=%s", "-n", "20", &range],
    )?;
    let titles: Vec<String> = log_out
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let count_out = git_stdout(
        authoritative_repo,
        GitOpClass::ReadOnly,
        &["rev-list", "--count", &range],
    )?;
    let count = count_out.trim().parse::<usize>().unwrap_or(titles.len());
    Ok((count, base_oid, integ_oid, titles))
}
