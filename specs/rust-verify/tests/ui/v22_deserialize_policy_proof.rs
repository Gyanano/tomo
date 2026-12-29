use ade_phase0_verify::evidence::PolicyDecisionProof;

fn main() {
    let _: PolicyDecisionProof = serde_json::from_str("{}").unwrap();
}
