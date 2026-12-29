use ade_policy::arbiter::{self, AbortAttempt, AuthenticatedHumanDecision};
use ade_proto::{ActionManifest, TokenId};

fn reuse(abort: AuthenticatedHumanDecision<AbortAttempt>, m: &ActionManifest) {
    let _ = arbiter::mint_token(abort, TokenId(1), m, 100);
}

fn main() {}
