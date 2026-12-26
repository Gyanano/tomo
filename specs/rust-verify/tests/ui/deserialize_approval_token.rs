use ade_phase0_verify::policy::ApprovalToken;

fn main() {
    let _: ApprovalToken = serde_json::from_str("{}").unwrap();
}
