use ade_proto::WorkspaceId;
use ade_workspace::WorkspaceManager;

fn take_over(mgr: &mut WorkspaceManager) {
    let _ = mgr.human_takeover(WorkspaceId(1), "alice");
}

fn main() {}
