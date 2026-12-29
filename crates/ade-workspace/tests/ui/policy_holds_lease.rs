use ade_proto::{AttemptEpoch, PolicyDecisionKind, Principal, WorkspaceId};
use ade_workspace::WorkspaceManager;

fn lease(mgr: &mut WorkspaceManager) {
    let holder = Principal::Policy(PolicyDecisionKind::ContinueTurn);
    let _ = mgr.acquire_lease(WorkspaceId(1), holder, AttemptEpoch(1));
}

fn main() {}
