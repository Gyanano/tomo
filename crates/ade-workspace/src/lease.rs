use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use ade_proto::{
    AttemptEpoch, GitOpClass, HumanLeaseHolder, InterruptionId, LeaseHolder, Principal, RepoId, WorkspaceId,
    WorkspaceState,
};
use serde::{Deserialize, Serialize};
#[cfg(not(unix))]
use sha2::{Digest, Sha256};

use crate::git_safe::{
    changed_paths_between, compute_working_tree_oid, diff_between_trees, ensure_dir_exists,
    git_stdout, reject_if_submodules_present, run_safe_git, WorkspaceError,
};
use crate::integration::PrivateIntegrationRepo;
use crate::provisioner::CloneStrategy;

/// Physical directory identity protecting against path reuse / TOCTOU during GC (A06).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PhysicalIdentity {
    #[cfg(unix)]
    pub dev: u64,
    #[cfg(unix)]
    pub ino: u64,
    #[cfg(not(unix))]
    pub path_digest: [u8; 32],
}

impl PhysicalIdentity {
    pub fn capture(path: &Path) -> Result<Self, WorkspaceError> {
        let meta = fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(WorkspaceError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("workspace path is not a real directory: {}", path.display()),
            )));
        }
        Self::from_metadata(path, &meta)
    }

    fn from_metadata(path: &Path, meta: &fs::Metadata) -> Result<Self, WorkspaceError> {
        #[cfg(unix)]
        {
            let _ = path;
            use std::os::unix::fs::MetadataExt;
            Ok(Self {
                dev: meta.dev(),
                ino: meta.ino(),
            })
        }
        #[cfg(not(unix))]
        {
            let _ = meta;
            let canon = ade_proto::os::canonicalize(path)?;
            let mut h = Sha256::new();
            h.update(canon.to_string_lossy().as_bytes());
            Ok(Self {
                path_digest: h.finalize().into(),
            })
        }
    }
}

/// Unforgeable exclusive workspace lease: ALL fields private, NO Clone/Copy/Deserialize.
/// Minted exclusively inside `WorkspaceManager::acquire_lease`.
#[must_use = "ExclusiveWorktreeLease must be explicitly released or transitioned"]
pub struct ExclusiveWorktreeLease {
    repo_id: RepoId,
    workspace_id: WorkspaceId,
    physical_identity: PhysicalIdentity,
    holder: LeaseHolder,
    generation: u64,
    epoch: AttemptEpoch,
    path: PathBuf,
    _priv: (),
}

impl ExclusiveWorktreeLease {
    pub fn repo_id(&self) -> RepoId {
        self.repo_id
    }
    pub fn workspace_id(&self) -> WorkspaceId {
        self.workspace_id
    }
    pub fn physical_identity(&self) -> &PhysicalIdentity {
        &self.physical_identity
    }
    pub fn holder(&self) -> &LeaseHolder {
        &self.holder
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn epoch(&self) -> AttemptEpoch {
        self.epoch
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanEditRecord {
    pub workspace_id: WorkspaceId,
    pub prev_tree_oid: String,
    pub new_tree_oid: String,
    pub changed_paths: Vec<String>,
    pub diff_text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForeignWriteReport {
    pub workspace_id: WorkspaceId,
    pub expected_tree_oid: String,
    pub actual_tree_oid: String,
}

#[derive(Clone, Debug)]
struct WorkspaceRecord {
    id: WorkspaceId,
    repo_id: RepoId,
    path: PathBuf,
    physical_identity: PhysicalIdentity,
    state: WorkspaceState,
    generation: u64,
    active_holder: Option<Principal>,
    base_oid: String,
    last_tree_oid: String,
    takeover_prev_tree_oid: Option<String>,
    backup_ref: Option<String>,
    /// The scene of this interruption must survive: GC is refused while it is set (B10).
    interruption_hold: Option<InterruptionId>,
}

/// Full copy of a working tree in the kernel's private repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceSnapshot {
    pub tree_oid: String,
    pub snapshot_ref: String,
    /// The tree differs from the last commit of the attempt.
    pub dirty: bool,
}

/// Manages isolated `GIT_DIR` workspaces (abandoning shared-`.git` `git worktree`).
pub struct WorkspaceManager {
    root_dir: PathBuf,
    quarantine_dir: PathBuf,
    strategy: CloneStrategy,
    next_id: u64,
    next_gen: u64,
    records: BTreeMap<WorkspaceId, WorkspaceRecord>,
}

impl WorkspaceManager {
    pub fn new(root_dir: impl AsRef<Path>, strategy: CloneStrategy) -> Result<Self, WorkspaceError> {
        Self::new_with_watermarks(root_dir, strategy, 1, 1)
    }

    /// Initializes `WorkspaceManager` preserving monotonic workspace IDs and lease generations
    /// across restarts by combining WAL watermarks with any pre-existing `ws-<N>` directories on disk.
    pub fn new_with_watermarks(
        root_dir: impl AsRef<Path>,
        strategy: CloneStrategy,
        min_next_id: u64,
        min_next_gen: u64,
    ) -> Result<Self, WorkspaceError> {
        let root_dir = ensure_dir_exists(root_dir.as_ref())?;
        let quarantine_dir = ensure_dir_exists(&root_dir.join(".reclaiming"))?;
        let mut next_id = min_next_id.max(1);
        if let Ok(entries) = fs::read_dir(&root_dir) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if let Some(rest) = name.strip_prefix("ws-") {
                        if let Ok(id) = rest.parse::<u64>() {
                            next_id = next_id.max(id.saturating_add(1));
                        }
                    }
                }
            }
        }
        Ok(Self {
            root_dir,
            quarantine_dir,
            strategy,
            next_id,
            next_gen: min_next_gen.max(1),
            records: BTreeMap::new(),
        })
    }

    pub fn state(&self, ws_id: WorkspaceId) -> Option<WorkspaceState> {
        self.records.get(&ws_id).map(|r| r.state)
    }

    pub fn path(&self, ws_id: WorkspaceId) -> Option<&Path> {
        self.records.get(&ws_id).map(|r| r.path.as_path())
    }

    pub fn generation(&self, ws_id: WorkspaceId) -> Option<u64> {
        self.records.get(&ws_id).map(|r| r.generation)
    }

    pub fn backup_ref(&self, ws_id: WorkspaceId) -> Option<&str> {
        self.records.get(&ws_id).and_then(|r| r.backup_ref.as_deref())
    }

    /// Verifies that the live directory on disk still matches the stored physical identity
    /// (`(dev, ino)` on Unix / canonical path digest on non-Unix), is not a symlink, and
    /// canonicalizes strictly under `root_dir` (F-02). Returns the canonical path if clean.
    pub fn verify_workspace_identity(&self, ws_id: WorkspaceId) -> Result<PathBuf, WorkspaceError> {
        let rec = self
            .records
            .get(&ws_id)
            .ok_or(WorkspaceError::NotFound(ws_id.0))?;
        if matches!(rec.state, WorkspaceState::Deleting | WorkspaceState::Absent) {
            return Err(WorkspaceError::PhysicalIdentityMismatch(ws_id.0));
        }

        let sym_meta = fs::symlink_metadata(&rec.path)?;
        if sym_meta.file_type().is_symlink() || !sym_meta.file_type().is_dir() {
            return Err(WorkspaceError::PhysicalIdentityMismatch(ws_id.0));
        }

        let live_identity = PhysicalIdentity::from_metadata(&rec.path, &sym_meta)?;
        if live_identity != rec.physical_identity {
            return Err(WorkspaceError::PhysicalIdentityMismatch(ws_id.0));
        }

        let canon = ade_proto::os::canonicalize(&rec.path)?;
        if !canon.starts_with(&self.root_dir) {
            return Err(WorkspaceError::PhysicalIdentityMismatch(ws_id.0));
        }
        let canon_identity = PhysicalIdentity::capture(&canon)?;
        if canon_identity != rec.physical_identity {
            return Err(WorkspaceError::PhysicalIdentityMismatch(ws_id.0));
        }

        Ok(canon)
    }

    /// Verifies live workspace physical identity (`verify_workspace_identity`) and returns
    /// the stored `(dev, ino)` pair on Unix (`None` on non-Unix) for fd-pinned checks such
    /// as `collect_safe_live_diff_checked` (F-02).
    pub fn expected_physical_dev_ino(
        &self,
        ws_id: WorkspaceId,
    ) -> Result<Option<(u64, u64)>, WorkspaceError> {
        let _ = self.verify_workspace_identity(ws_id)?;
        let rec = self
            .records
            .get(&ws_id)
            .ok_or(WorkspaceError::NotFound(ws_id.0))?;
        #[cfg(unix)]
        {
            Ok(Some((rec.physical_identity.dev, rec.physical_identity.ino)))
        }
        #[cfg(not(unix))]
        {
            let _ = rec;
            Ok(None)
        }
    }

    /// Provisions an isolated `GIT_DIR` clone with zero shared writable `.git` state.
    pub fn provision(
        &mut self,
        repo_id: RepoId,
        authoritative_repo: &Path,
        branch_name: &str,
    ) -> Result<WorkspaceId, WorkspaceError> {
        self.provision_from_ref(repo_id, authoritative_repo, branch_name, None)
    }

    /// Provisions an isolated `GIT_DIR` clone starting from `base_ref` when that ref exists on
    /// `authoritative_repo` (so tasks targeting `refs/heads/tomo/integration` see upstream commits
    /// and record the true `base_oid` instead of stale `main` HEAD).
    pub fn provision_from_ref(
        &mut self,
        repo_id: RepoId,
        authoritative_repo: &Path,
        branch_name: &str,
        base_ref: Option<&str>,
    ) -> Result<WorkspaceId, WorkspaceError> {
        reject_if_submodules_present(authoritative_repo)?;

        let ws_id = WorkspaceId(self.next_id);
        self.next_id += 1;
        let ws_path = self.root_dir.join(format!("ws-{}", ws_id.0));
        if ws_path.exists() {
            fs::remove_dir_all(&ws_path)?;
        }

        let auth_str = authoritative_repo.to_string_lossy().to_string();
        let ws_str = ws_path.to_string_lossy().to_string();

        match self.strategy {
            CloneStrategy::CowLocalNoHardlinks => {
                run_safe_git(
                    &self.root_dir,
                    GitOpClass::WorktreeLocal,
                    &["clone", "--local", "--no-hardlinks", &auth_str, &ws_str],
                )?;
            }
            CloneStrategy::ReadOnlyAlternates => {
                // Disable auto-gc on authoritative repo so alternates objects stay valid.
                run_safe_git(
                    authoritative_repo,
                    GitOpClass::SharedMeta,
                    &["config", "gc.auto", "0"],
                )?;
                run_safe_git(
                    &self.root_dir,
                    GitOpClass::WorktreeLocal,
                    &["clone", "--shared", &auth_str, &ws_str],
                )?;
            }
        }

        run_safe_git(
            &ws_path,
            GitOpClass::WorktreeLocal,
            &["config", "user.name", "ADE Bot"],
        )?;
        run_safe_git(
            &ws_path,
            GitOpClass::WorktreeLocal,
            &["config", "user.email", "ade-bot@local"],
        )?;
        let resolved_base = base_ref
            .map(str::trim)
            .filter(|r| !r.is_empty() && !r.starts_with('-'))
            .filter(|target| {
                git_stdout(
                    authoritative_repo,
                    GitOpClass::ReadOnly,
                    &["rev-parse", "--verify", "--quiet", target],
                )
                .is_ok()
            });
        if let Some(target) = resolved_base {
            let fetch_spec = format!("{target}:refs/remotes/ade-base/target");
            run_safe_git(
                &ws_path,
                GitOpClass::SharedMeta,
                &["fetch", "--force", &auth_str, &fetch_spec],
            )?;
            run_safe_git(
                &ws_path,
                GitOpClass::WorktreeLocal,
                &["checkout", "-b", branch_name, "refs/remotes/ade-base/target"],
            )?;
        } else {
            run_safe_git(
                &ws_path,
                GitOpClass::WorktreeLocal,
                &["checkout", "-b", branch_name],
            )?;
        }

        let base_oid = git_stdout(&ws_path, GitOpClass::ReadOnly, &["rev-parse", "HEAD"])?;
        let last_tree_oid = compute_working_tree_oid(&ws_path)?;
        let physical_identity = PhysicalIdentity::capture(&ws_path)?;

        self.records.insert(
            ws_id,
            WorkspaceRecord {
                id: ws_id,
                repo_id,
                path: ws_path,
                physical_identity,
                state: WorkspaceState::Idle,
                generation: 0,
                active_holder: None,
                base_oid,
                last_tree_oid,
                takeover_prev_tree_oid: None,
                backup_ref: None,
                interruption_hold: None,
            },
        );
        Ok(ws_id)
    }

    pub fn acquire_lease(
        &mut self,
        ws_id: WorkspaceId,
        holder: LeaseHolder,
        epoch: AttemptEpoch,
    ) -> Result<ExclusiveWorktreeLease, WorkspaceError> {
        let rec = self
            .records
            .get_mut(&ws_id)
            .ok_or(WorkspaceError::NotFound(ws_id.0))?;
        if !rec.state.can_grant_lease() || rec.active_holder.is_some() {
            return Err(WorkspaceError::CannotGrantLease(ws_id.0, rec.state));
        }
        let gen = self.next_gen;
        self.next_gen += 1;
        debug_assert!(gen > rec.generation);
        rec.generation = gen;
        rec.state = WorkspaceState::Leased;
        rec.active_holder = Some(holder.principal());
        Ok(ExclusiveWorktreeLease {
            repo_id: rec.repo_id,
            workspace_id: rec.id,
            physical_identity: rec.physical_identity.clone(),
            holder,
            generation: gen,
            epoch,
            path: rec.path.clone(),
            _priv: (),
        })
    }

    pub fn release_to_retained(
        &mut self,
        lease: ExclusiveWorktreeLease,
    ) -> Result<String, WorkspaceError> {
        let rec = self
            .records
            .get_mut(&lease.workspace_id)
            .ok_or(WorkspaceError::NotFound(lease.workspace_id.0))?;
        if rec.generation != lease.generation {
            return Err(WorkspaceError::LeaseMismatch {
                workspace_id: lease.workspace_id.0,
                expected: rec.generation,
                actual: lease.generation,
            });
        }
        let tree_oid = compute_working_tree_oid(&rec.path)?;
        rec.last_tree_oid = tree_oid.clone();
        rec.active_holder = None;
        rec.state = WorkspaceState::Retained;
        Ok(tree_oid)
    }

    pub fn mark_quarantined(&mut self, ws_id: WorkspaceId) -> Result<(), WorkspaceError> {
        let rec = self
            .records
            .get_mut(&ws_id)
            .ok_or(WorkspaceError::NotFound(ws_id.0))?;
        rec.state = WorkspaceState::Quarantined;
        Ok(())
    }

    /// Transitions a restart-replayed `Quarantined` workspace with no active lease holder back
    /// to `Retained` so `safe_gc()` can capture its full Git backup and reclaim disk space.
    pub fn reconcile_quarantined_for_gc(&mut self, ws_id: WorkspaceId) -> Result<(), WorkspaceError> {
        let rec = self
            .records
            .get_mut(&ws_id)
            .ok_or(WorkspaceError::NotFound(ws_id.0))?;
        if rec.state != WorkspaceState::Quarantined {
            return Err(WorkspaceError::GcRefused(
                ws_id.0,
                "workspace state is not Quarantined",
            ));
        }
        if rec.active_holder.is_some() {
            return Err(WorkspaceError::GcRefused(
                ws_id.0,
                "active lease holder exists",
            ));
        }
        rec.state = WorkspaceState::Retained;
        Ok(())
    }

    /// Re-registers a pre-existing workspace discovered during WAL restart replay in
    /// conservative `Quarantined` state (`can_grant_lease() == false`, GC refused until reconciled — F-06).
    pub fn register_replayed_quarantined(
        &mut self,
        ws_id: WorkspaceId,
        repo_id: RepoId,
        generation: u64,
        base_oid: Option<String>,
    ) {
        let ws_path = self.root_dir.join(format!("ws-{}", ws_id.0));
        if !ws_path.exists() {
            return;
        }
        let Ok(physical_identity) = PhysicalIdentity::capture(&ws_path) else {
            return;
        };
        self.next_id = self.next_id.max(ws_id.0.saturating_add(1));
        self.next_gen = self.next_gen.max(generation.saturating_add(1));
        self.records.insert(
            ws_id,
            WorkspaceRecord {
                id: ws_id,
                repo_id,
                path: ws_path,
                physical_identity,
                state: WorkspaceState::Quarantined,
                generation,
                active_holder: None,
                base_oid: base_oid.unwrap_or_default(),
                last_tree_oid: String::new(),
                takeover_prev_tree_oid: None,
                backup_ref: None,
                interruption_hold: None,
            },
        );
    }

    /// Turn-boundary check for unowned external edits (spec v2.0 §3 Domain 2).
    pub fn detect_foreign_write(
        &self,
        ws_id: WorkspaceId,
        expected_tree_oid: &str,
    ) -> Result<Option<ForeignWriteReport>, WorkspaceError> {
        let rec = self
            .records
            .get(&ws_id)
            .ok_or(WorkspaceError::NotFound(ws_id.0))?;
        let actual = compute_working_tree_oid(&rec.path)?;
        if actual != expected_tree_oid {
            Ok(Some(ForeignWriteReport {
                workspace_id: ws_id,
                expected_tree_oid: expected_tree_oid.to_string(),
                actual_tree_oid: actual,
            }))
        } else {
            Ok(None)
        }
    }

    /// Explicit human takeover at a turn boundary (distinct from read-only editor open).
    /// Consumes a holder derived from an accepted arbiter command; a caller-supplied name is not
    /// accepted (v2.2 B09).
    pub fn human_takeover(
        &mut self,
        ws_id: WorkspaceId,
        human: HumanLeaseHolder,
    ) -> Result<String, WorkspaceError> {
        let rec = self
            .records
            .get_mut(&ws_id)
            .ok_or(WorkspaceError::NotFound(ws_id.0))?;
        if !matches!(rec.state, WorkspaceState::Idle | WorkspaceState::Retained) {
            return Err(WorkspaceError::HumanTakeoverError(
                "workspace must be Idle or Retained for human takeover",
            ));
        }
        let tree_oid = compute_working_tree_oid(&rec.path)?;
        rec.takeover_prev_tree_oid = Some(tree_oid.clone());
        rec.active_holder = Some(LeaseHolder::Human(human).principal());
        rec.state = WorkspaceState::Leased;
        rec.generation = self.next_gen;
        self.next_gen += 1;
        Ok(tree_oid)
    }

    /// Return workspace after human edits, producing a `HumanEditRecord` artifact payload.
    pub fn human_return(&mut self, ws_id: WorkspaceId) -> Result<HumanEditRecord, WorkspaceError> {
        let rec = self
            .records
            .get_mut(&ws_id)
            .ok_or(WorkspaceError::NotFound(ws_id.0))?;
        let Some(prev_tree_oid) = rec.takeover_prev_tree_oid.take() else {
            return Err(WorkspaceError::HumanTakeoverError(
                "workspace is not in human takeover mode",
            ));
        };
        let new_tree_oid = compute_working_tree_oid(&rec.path)?;
        let changed_paths = changed_paths_between(&rec.path, &prev_tree_oid, &new_tree_oid)?;
        let diff_text = diff_between_trees(&rec.path, &prev_tree_oid, &new_tree_oid)?;
        rec.last_tree_oid = new_tree_oid.clone();
        rec.active_holder = None;
        rec.state = WorkspaceState::Retained;
        Ok(HumanEditRecord {
            workspace_id: ws_id,
            prev_tree_oid,
            new_tree_oid,
            changed_paths,
            diff_text,
        })
    }

    /// Copies the full working tree (untracked files included) to `dest_ref` of the private
    /// repository. The workspace itself is not changed.
    fn snapshot_to_ref(
        &self,
        ws_id: WorkspaceId,
        private_integration: &PrivateIntegrationRepo,
        dest_ref: &str,
        message: &str,
    ) -> Result<WorkspaceSnapshot, WorkspaceError> {
        let path = self.verify_workspace_identity(ws_id)?;
        let tree_oid = compute_working_tree_oid(&path)?;
        let head = git_stdout(&path, GitOpClass::ReadOnly, &["rev-parse", "HEAD"])?;
        let head_tree = git_stdout(&path, GitOpClass::ReadOnly, &["rev-parse", "HEAD^{tree}"])?;
        let commit = git_stdout(
            &path,
            GitOpClass::WorktreeLocal,
            &["commit-tree", &tree_oid, "-p", &head, "-m", message],
        )?;
        private_integration.fetch_object_to_ref(&path, &commit, dest_ref)?;
        Ok(WorkspaceSnapshot {
            dirty: tree_oid != head_tree,
            tree_oid,
            snapshot_ref: dest_ref.to_string(),
        })
    }

    /// Saves the scene of an interrupted attempt. The writer must be confirmed stopped.
    pub fn snapshot_interrupted(
        &self,
        ws_id: WorkspaceId,
        interruption: InterruptionId,
        private_integration: &PrivateIntegrationRepo,
    ) -> Result<WorkspaceSnapshot, WorkspaceError> {
        let gen = self.generation(ws_id).ok_or(WorkspaceError::NotFound(ws_id.0))?;
        let dest_ref = format!(
            "refs/ade-interrupted/ws-{}-gen-{gen}-int-{}",
            ws_id.0, interruption.0
        );
        let message = format!("ade interruption {} of ws-{}", interruption.0, ws_id.0);
        self.snapshot_to_ref(ws_id, private_integration, &dest_ref, &message)
    }

    /// `Leased -> Retained` for an interrupted attempt. GC is refused until
    /// [`Self::release_interruption_hold`] or a new lease.
    pub fn retain_interrupted(
        &mut self,
        lease: ExclusiveWorktreeLease,
        interruption: InterruptionId,
        snapshot: &WorkspaceSnapshot,
    ) -> Result<(), WorkspaceError> {
        let rec = self
            .records
            .get_mut(&lease.workspace_id)
            .ok_or(WorkspaceError::NotFound(lease.workspace_id.0))?;
        if rec.generation != lease.generation {
            return Err(WorkspaceError::LeaseMismatch {
                workspace_id: lease.workspace_id.0,
                expected: rec.generation,
                actual: lease.generation,
            });
        }
        rec.last_tree_oid = snapshot.tree_oid.clone();
        rec.active_holder = None;
        rec.state = WorkspaceState::Retained;
        rec.interruption_hold = Some(interruption);
        Ok(())
    }

    /// Same as [`Self::retain_interrupted`] after a restart, when no lease value survives. Only a
    /// workspace replayed as `Quarantined` qualifies, and only once its writer is known to be gone.
    pub fn retain_replayed(
        &mut self,
        ws_id: WorkspaceId,
        interruption: Option<InterruptionId>,
    ) -> Result<(), WorkspaceError> {
        self.verify_workspace_identity(ws_id)?;
        let rec = self
            .records
            .get_mut(&ws_id)
            .ok_or(WorkspaceError::NotFound(ws_id.0))?;
        if rec.state != WorkspaceState::Quarantined || rec.active_holder.is_some() {
            return Err(WorkspaceError::CannotGrantLease(ws_id.0, rec.state));
        }
        rec.state = WorkspaceState::Retained;
        rec.interruption_hold = interruption;
        Ok(())
    }

    /// True if the workspace still preserves the scene of exactly this interruption.
    pub fn holds_interruption(&self, ws_id: WorkspaceId, interruption: InterruptionId) -> bool {
        self.records.get(&ws_id).is_some_and(|r| {
            r.state == WorkspaceState::Retained
                && r.active_holder.is_none()
                && r.interruption_hold == Some(interruption)
        })
    }

    /// Lets GC reclaim the workspace again. The caller must know that the attempt is terminal.
    pub fn release_interruption_hold(&mut self, ws_id: WorkspaceId) {
        if let Some(rec) = self.records.get_mut(&ws_id) {
            rec.interruption_hold = None;
        }
    }

    /// Leases a retained workspace again under a higher generation (T2) and ends the hold.
    pub fn regrant_retained(
        &mut self,
        ws_id: WorkspaceId,
        holder: LeaseHolder,
        epoch: AttemptEpoch,
    ) -> Result<ExclusiveWorktreeLease, WorkspaceError> {
        self.verify_workspace_identity(ws_id)?;
        let rec = self
            .records
            .get_mut(&ws_id)
            .ok_or(WorkspaceError::NotFound(ws_id.0))?;
        if rec.state != WorkspaceState::Retained || rec.active_holder.is_some() {
            return Err(WorkspaceError::CannotGrantLease(ws_id.0, rec.state));
        }
        rec.state = WorkspaceState::Idle;
        rec.interruption_hold = None;
        self.acquire_lease(ws_id, holder, epoch)
    }

    /// Safe GC enforcing T2:
    /// 1. State MUST be `Retained`, no active holder, and `live_writer_confirmed_stopped == true`.
    /// 2. Full backup commit (including untracked files) MUST be fetched into the kernel private repo;
    ///    failure aborts deletion immediately.
    /// 3. Physical directory identity MUST match before deletion (anti-TOCTOU).
    pub fn safe_gc(
        &mut self,
        ws_id: WorkspaceId,
        private_integration: &PrivateIntegrationRepo,
        live_writer_confirmed_stopped: bool,
    ) -> Result<String, WorkspaceError> {
        let rec = self
            .records
            .get(&ws_id)
            .ok_or(WorkspaceError::NotFound(ws_id.0))?;
        if rec.state != WorkspaceState::Retained {
            return Err(WorkspaceError::GcRefused(ws_id.0, "workspace state is not Retained"));
        }
        if rec.active_holder.is_some() {
            return Err(WorkspaceError::GcRefused(ws_id.0, "active lease holder exists"));
        }
        if rec.interruption_hold.is_some() {
            return Err(WorkspaceError::GcRefused(
                ws_id.0,
                "workspace of an interrupted attempt must be kept",
            ));
        }
        if !live_writer_confirmed_stopped {
            return Err(WorkspaceError::GcRefused(
                ws_id.0,
                "live physical writer not confirmed stopped",
            ));
        }

        let backup_ref = format!("refs/ade-backup/ws-{}-gen-{}", ws_id.0, rec.generation);
        let message = format!("ade safe-gc backup ws-{} gen-{}", ws_id.0, rec.generation);
        self.snapshot_to_ref(ws_id, private_integration, &backup_ref, &message)?;

        // Backup succeeded; freeze generation and transition Deleting -> Absent.
        let rec_mut = self.records.get_mut(&ws_id).unwrap();
        rec_mut.backup_ref = Some(backup_ref.clone());
        rec_mut.state = WorkspaceState::Deleting;

        let target_path = rec_mut.path.clone();
        let quarantine_target = self
            .quarantine_dir
            .join(format!("ws-{}-gen-{}", ws_id.0, rec_mut.generation));

        // Attempt atomic rename into reclaiming quarantine area, then remove.
        if fs::rename(&target_path, &quarantine_target).is_ok() {
            let _ = fs::remove_dir_all(&quarantine_target);
        } else {
            fs::remove_dir_all(&target_path)?;
        }

        rec_mut.state = WorkspaceState::Absent;
        Ok(backup_ref)
    }

    pub fn base_oid(&self, ws_id: WorkspaceId) -> Option<&str> {
        self.records.get(&ws_id).map(|r| r.base_oid.as_str())
    }
}
