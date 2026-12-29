pub mod git_safe;
pub mod integration;
pub mod layout;
pub mod lease;
pub mod live_diff;
pub mod provisioner;

pub use git_safe::{
    changed_paths_between, compute_working_tree_oid, diff_between_trees, git_stdout,
    is_ignored_path, materialize_frozen_tree, rebuild_git_control_files, reject_if_submodules_present,
    resolve_branch_ref, run_safe_git,
    verify_no_untrusted_local_git_config, working_blob_oid, WorkspaceError,
};
pub use integration::{
    branch_ahead_commits, ensure_integration_branch, sync_checked_out_branch_after_cas,
    FetchedCandidate, PrivateIntegrationRepo,
};
pub use layout::{detect_default_target_ref, detect_protected_default_branch, WorkspaceLayout};
pub use lease::{
    ExclusiveWorktreeLease, ForeignWriteReport, HumanEditRecord, PhysicalIdentity, WorkspaceManager,
    WorkspaceSnapshot,
};
pub use live_diff::{
    collect_safe_live_diff, collect_safe_live_diff_checked, SafeLiveDiff,
    DEFAULT_LIVE_DIFF_MAX_BYTES, DEFAULT_LIVE_DIFF_MAX_FILES, DEFAULT_LIVE_DIFF_TIMEOUT,
    MAX_UNTRACKED_FILE_BYTES,
};
pub use provisioner::{
    CloneStrategy, DefaultLocalProvisioner, IsolatedPortComposeProvisioner, ProvisionReceipt,
    WorkspaceProvisioner,
};
