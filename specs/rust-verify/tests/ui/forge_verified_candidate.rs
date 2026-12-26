use ade_phase0_verify::credentials::VerifiedCandidate;

fn main() {
    let _ = VerifiedCandidate {
        base_oid: "h0".into(),
        candidate_oid: "c1".into(),
        tree_oid: "t1".into(),
        policy_revision: 1,
        evidence_ref: "fake".into(),
        _priv: (),
    };
}
