use ade_kernel::credentials::ReviewProof;
use ade_proto::{AttemptId, PolicyDeps, ReviewVerdict};

fn main() {
    let _ = ReviewProof {
        candidate_oid: "fake".into(),
        tree_oid: "fake".into(),
        base_oid: "fake".into(),
        policy_deps: PolicyDeps::unknown(),
        author_attempt_id: AttemptId(1),
        reviewer_attempt: AttemptId(2),
        reviewer_session_id: "fake".into(),
        reviewer_family: "gemini".into(),
        verdict: ReviewVerdict::Approved,
        family_evidence: None,
        _priv: (),
    };
}
