use ade_phase0_verify::evidence::{LeaseHolder, PolicyDecisionKind};

fn main() {
    let _ = LeaseHolder::Policy(PolicyDecisionKind::ContinueTurn);
}
