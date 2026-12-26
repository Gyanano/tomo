use ade_phase0_verify::credentials::{AttemptMachine, Integrated, MergeReceipt, WorkItemId};
use ade_phase0_verify::policy::{AttemptEpoch, AttemptId};

fn main() {
    let _ = AttemptMachine::<Integrated> {
        id: AttemptId(1),
        work_item_id: WorkItemId(1),
        epoch: AttemptEpoch(1),
        state_revision: 99,
        state: Integrated {
            receipt: MergeReceipt {
                merged_oid: "fake".into(),
                _priv: (),
            },
        },
    };
}
