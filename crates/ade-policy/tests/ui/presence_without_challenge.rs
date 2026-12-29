use ade_policy::arbiter::{AmendPolicy, AuthenticatedHumanDecision};
use ade_policy::{PresenceAttestation, PresenceChallenge};

// What a provider reports is not evidence, and a challenge cannot be copied to be used twice.
fn relax(decision: AuthenticatedHumanDecision<AmendPolicy>, report: PresenceAttestation) {
    let _ = decision.with_presence(report);
}

fn replay(challenge: PresenceChallenge) -> (PresenceChallenge, PresenceChallenge) {
    (challenge.clone(), challenge)
}

fn main() {}
