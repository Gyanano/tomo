use ade_policy::ApprovalToken;

fn main() {
    let _: ApprovalToken = serde_json::from_str("{}").unwrap();
}
