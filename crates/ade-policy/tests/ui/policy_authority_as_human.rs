use ade_policy::arbiter::{self, ApproveOneShot, DecisionAuthority, PolicyDecisionProof};
use ade_proto::{ActionManifest, TokenId};

fn mint(proof: PolicyDecisionProof, m: &ActionManifest) {
    let authority: DecisionAuthority<ApproveOneShot> = DecisionAuthority::Policy(proof);
    let _ = arbiter::mint_token(authority, TokenId(1), m, 100);
}

fn main() {}
