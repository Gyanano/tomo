use ade_kernel::VerifiedCandidate;
use ade_proto::{RepoId, TargetRef};

fn main() {
    let _ = VerifiedCandidate {
        repo_id: RepoId(1),
        target_ref: TargetRef("main".into()),
        base_oid: "a".into(),
        head_oid: "b".into(),
        tree_oid: "c".into(),
        recipe_hash: [0; 32],
        policy_revision: 1,
        env_id: "fake".into(),
        evidence_ref: "fake".into(),
        _priv: (),
    };
}
