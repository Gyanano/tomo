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
            path: std::fs::canonicalize(dest)?,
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
                path: std::fs::canonicalize(dest)?,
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
        let priv_str = self.path.to_string_lossy().to_string();
        let temp_ref = format!("refs/ade-incoming/{}", &new_oid[..new_oid.len().min(12)]);
        let refspec = format!("{new_oid}:{temp_ref}");

        run_safe_git(
            authoritative_repo,
            GitOpClass::SharedMeta,
            &["fetch", "--force", &priv_str, &refspec],
        )?;

        let full_target = normalize_target_ref(target_ref);

        let cas_res = run_safe_git(
            authoritative_repo,
            GitOpClass::SharedMeta,
            &["update-ref", &full_target, new_oid, old_oid],
        );
        // Clean up incoming staging ref regardless of CAS outcome.
        let _ = run_safe_git(
            authoritative_repo,
            GitOpClass::SharedMeta,
            &["update-ref", "-d", &temp_ref],
        );
        match cas_res {
            Ok(_) => Ok(()),
            Err(WorkspaceError::GitFailed { stderr, .. }) => Err(WorkspaceError::CasMismatch {
                target_ref: full_target,
                old_oid: old_oid.to_string(),
                detail: stderr,
            }),
            Err(e) => Err(e),
        }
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
