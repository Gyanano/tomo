use ade_policy::arbiter::{AbortAttempt, AuthenticatedHumanDecision};

fn main() {
    let _ = AuthenticatedHumanDecision::<AbortAttempt>::from_evidence("evil-bot".to_string());
}
