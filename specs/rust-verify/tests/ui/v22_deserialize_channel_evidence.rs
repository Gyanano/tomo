use ade_phase0_verify::evidence::{ApproveCommand, ArbiterChannelEvidence};

fn main() {
    let _: ArbiterChannelEvidence<ApproveCommand> = serde_json::from_str("{}").unwrap();
}
