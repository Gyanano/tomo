pub mod git_safe;
pub mod integration;
pub mod layout;
pub mod lease;
pub mod provisioner;

pub use git_safe::{
    changed_paths_between, compute_working_tree_oid, diff_between_trees, git_stdout,
    materialize_frozen_tree, reject_if_submodules_present, run_safe_git, WorkspaceError,
};
pub use integration::{FetchedCandidate, PrivateIntegrationRepo};
pub use layout::{detect_default_target_ref, WorkspaceLayout};
pub use lease::{
    ExclusiveWorktreeLease, ForeignWriteReport, HumanEditRecord, PhysicalIdentity, WorkspaceManager,
};
pub use provisioner::{
    CloneStrategy, DefaultLocalProvisioner, IsolatedPortComposeProvisioner, ProvisionReceipt,
    WorkspaceProvisioner,
};
