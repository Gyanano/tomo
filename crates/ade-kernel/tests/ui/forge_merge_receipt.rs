use ade_kernel::MergeReceipt;
use ade_proto::{RepoId, TargetRef};

fn main() {
    let _ = MergeReceipt {
        repo_id: RepoId(1),
        target_ref: TargetRef("main".into()),
        old_oid: "a".into(),
        new_oid: "b".into(),
        tree_oid: "c".into(),
        verification_id: "fake".into(),
        _priv: (),
    };
}
