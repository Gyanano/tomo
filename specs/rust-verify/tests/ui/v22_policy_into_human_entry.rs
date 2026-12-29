use ade_phase0_verify::evidence::{ApproveCommand, DecisionAuthority, PolicyDecisionProof};
use ade_phase0_verify::policy::{arbiter::mint_token, ActionManifest};

// 铸造令牌只接受 Human
fn policy_mints(proof: PolicyDecisionProof, m: &ActionManifest) {
    let authority = DecisionAuthority::<ApproveCommand>::Policy(proof);
    let _ = mint_token(authority, 1, m, 100);
}

fn main() {}
