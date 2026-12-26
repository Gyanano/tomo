use ade_proto::{AttemptEpoch, Principal, RepoId, WorkspaceId};
use ade_workspace::{ExclusiveWorktreeLease, PhysicalIdentity};

fn main() {
    let _ = ExclusiveWorktreeLease {
        repo_id: RepoId(1),
        workspace_id: WorkspaceId(1),
        physical_identity: PhysicalIdentity {
            #[cfg(unix)]
            dev: 0,
            #[cfg(unix)]
            ino: 0,
            #[cfg(not(unix))]
            path_digest: [0; 32],
        },
        holder: Principal::Kernel,
        generation: 1,
        epoch: AttemptEpoch(1),
        path: std::path::PathBuf::from("/tmp"),
        _priv: (),
    };
}
