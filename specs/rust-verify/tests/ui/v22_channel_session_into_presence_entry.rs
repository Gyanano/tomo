use ade_phase0_verify::evidence::{relax_policy, AmendPolicyCommand, AuthenticatedHumanDecision};

// 放宽策略的入口只接受带在场证据的裁决
fn relax_without_presence(decision: AuthenticatedHumanDecision<AmendPolicyCommand>) {
    let _ = relax_policy(decision, &[0; 32]);
}

fn main() {}
