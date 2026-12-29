use ade_phase0_verify::evidence::{ApproveCommand, AuthenticatedHumanDecision};
use ade_phase0_verify::policy::{arbiter::mint_token, ActionManifest};

fn mint_twice(decision: AuthenticatedHumanDecision<ApproveCommand>, m: &ActionManifest) {
    let _ = mint_token(decision, 1, m, 100);
    let _ = mint_token(decision, 2, m, 100); // ERROR: use of moved value
}

fn main() {}
