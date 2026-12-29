use ade_kernel::VerifiedCandidate;

fn main() {
    let _ = VerifiedCandidate {
        binding: unreachable!(),
        env_id: "fake".into(),
        evidence_ref: "fake".into(),
        _priv: (),
    };
}
