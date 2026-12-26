use ade_kernel::{AttemptMachine, QueuedState};
use ade_proto::{AttemptEpoch, AttemptId, WorkItemId};

fn main() {
    let _ = AttemptMachine::<QueuedState> {
        id: AttemptId(1),
        work_item_id: WorkItemId(1),
        epoch: AttemptEpoch(1),
        state_revision: 0,
        state: QueuedState,
    };
}
