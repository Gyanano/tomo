use ade_phase0_verify::evidence::PresenceEvidence;

fn main() {
    let _: PresenceEvidence = serde_json::from_str("{}").unwrap();
}
