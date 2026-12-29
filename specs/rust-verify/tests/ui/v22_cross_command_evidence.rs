use ade_phase0_verify::evidence::{
    ArbiterChannelEvidence, AuthenticatedHumanDecision, ResumeCommand,
};
use ade_phase0_verify::policy::{arbiter::mint_token, ActionManifest};

// 为续接命令产出的证据不能用来批准动作
fn cross_use(evidence: ArbiterChannelEvidence<ResumeCommand>, m: &ActionManifest) {
    let decision = AuthenticatedHumanDecision::from_evidence(evidence);
    let _ = mint_token(decision, 1, m, 100);
}

fn main() {}
