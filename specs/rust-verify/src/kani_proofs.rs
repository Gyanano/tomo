#[cfg(kani)]
mod proofs {
    use crate::policy::{ActionClass, CapSet, ScopedGrant};

    #[kani::proof]
    fn lattice_laws() {
        let a = CapSet(kani::any());
        let b = CapSet(kani::any());
        let c = CapSet(kani::any());

        assert!(a.le(a));
        if a.le(b) && b.le(a) {
            assert_eq!(a, b);
        }
        if a.le(b) && b.le(c) {
            assert!(a.le(c));
        }
        assert_eq!(a.meet(a), a);
        assert_eq!(a.join(a), a);
        assert_eq!(a.meet(b), b.meet(a));
        assert_eq!(a.join(b), b.join(a));
        assert_eq!(a.meet(b).meet(c), a.meet(b.meet(c)));
        assert_eq!(a.join(b).join(c), a.join(b.join(c)));
        assert_eq!(a.meet(a.join(b)), a);
        assert_eq!(a.join(a.meet(b)), a);
        assert_eq!(a.meet(CapSet::TOP), a);
        assert_eq!(a.join(CapSet::BOTTOM), a);
    }

    #[kani::proof]
    fn ratchet_preserves_parent_child_order() {
        let parent = CapSet(kani::any());
        let child = CapSet(kani::any());
        let p_limit = CapSet(kani::any());
        let c_limit = CapSet(kani::any());
        let res = CapSet(kani::any());

        let next_parent = parent.ratchet(p_limit);
        let next_child = CapSet::effective_child(child.ratchet(c_limit), next_parent, res);
        assert!(next_parent.le(parent));
        assert!(next_child.le(next_parent));
    }

    #[kani::proof]
    fn scoped_grant_blocks_all_forbidden_classes() {
        let mut g = ScopedGrant {
            grant_id: 1,
            allowed_class: ActionClass::ProtectedBranchPush,
            remaining_uses: 10,
            expires_at_ms: 1000,
            policy_revision: 1,
        };
        assert!(g.try_deduct(ActionClass::ProtectedBranchPush, 1, 0).is_err());
        assert!(g.try_deduct(ActionClass::PolicyRelax, 1, 0).is_err());
        assert!(g.try_deduct(ActionClass::ProtectedPathWrite, 1, 0).is_err());
        assert!(g.try_deduct(ActionClass::CredentialOrSandboxWeaken, 1, 0).is_err());
    }
}
