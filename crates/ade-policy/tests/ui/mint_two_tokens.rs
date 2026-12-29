use ade_policy::arbiter::{self, ApproveOneShot, AuthenticatedHumanDecision};
use ade_proto::{ActionManifest, TokenId};

fn mint(decision: AuthenticatedHumanDecision<ApproveOneShot>, m: &ActionManifest) {
    let _ = arbiter::mint_token(decision, TokenId(1), m, 100);
    let _ = arbiter::mint_token(decision, TokenId(2), m, 100);
}

fn main() {}
