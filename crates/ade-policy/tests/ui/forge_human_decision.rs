use ade_policy::arbiter::{AbortAttempt, ArbiterChannelEvidence, AuthenticatedHumanDecision};

fn forge(evidence: ArbiterChannelEvidence<AbortAttempt>) {
    let _ = AuthenticatedHumanDecision { evidence };
}

fn main() {}
