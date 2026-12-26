use ade_kernel::VerifiedCandidate;

fn main() {
    let _: VerifiedCandidate = serde_json::from_str("{}").unwrap();
}
