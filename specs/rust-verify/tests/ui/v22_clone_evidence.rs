use ade_phase0_verify::evidence::{
    ApproveCommand, ArbiterChannelEvidence, PolicyDecisionProof, PresenceEvidence,
};

fn require_clone<T: Clone>() {}

fn main() {
    require_clone::<ArbiterChannelEvidence<ApproveCommand>>();
    require_clone::<PresenceEvidence>();
    require_clone::<PolicyDecisionProof>();
}
