use ade_policy::arbiter::{
    AbortAttempt, ArbiterChannelEvidence, PolicyDecisionProof, PresenceEvidence,
};

fn copy(
    a: ArbiterChannelEvidence<AbortAttempt>,
    b: PresenceEvidence,
    c: PolicyDecisionProof,
) {
    let _ = a.clone();
    let _ = b.clone();
    let _ = c.clone();
}

fn main() {}
