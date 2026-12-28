#[cfg(kani)]
mod proofs {
    use ade_proto::{ActionClass, GrantId, Principal};

    use crate::capset::CapSet;
    use crate::grants::{PolicyAmendmentProof, ScopedGrant};

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct TokenBinding {
        attempt: u8,
        epoch: u8,
        request: u8,
        manifest_id: u8,
        fence: u8,
        policy_revision: u8,
    }

    struct SymbolicToken {
        binding: TokenBinding,
        expires_at: u16,
        spent: bool,
        revoked: bool,
    }

    fn try_consume(tok: &mut SymbolicToken, actual: TokenBinding, trusted_now: u16) -> bool {
        if tok.spent || tok.revoked || tok.binding != actual || trusted_now >= tok.expires_at {
            return false;
        }
        tok.spent = true;
        true
    }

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
        assert!(a.meet(b).le(a));
        assert!(a.meet(b).le(b));
        assert!(a.le(a.join(b)));
        assert!(b.le(a.join(b)));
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
    fn token_exact_binding_and_single_use() {
        let binding = TokenBinding {
            attempt: kani::any(),
            epoch: kani::any(),
            request: kani::any(),
            manifest_id: kani::any(),
            fence: kani::any(),
            policy_revision: kani::any(),
        };
        let actual = TokenBinding {
            attempt: kani::any(),
            epoch: kani::any(),
            request: kani::any(),
            manifest_id: kani::any(),
            fence: kani::any(),
            policy_revision: kani::any(),
        };
        let now: u16 = kani::any();
        let expiry: u16 = kani::any();
        let spent: bool = kani::any();
        let revoked: bool = kani::any();

        let mut tok = SymbolicToken {
            binding,
            expires_at: expiry,
            spent,
            revoked,
        };
        let first = try_consume(&mut tok, actual, now);
        assert_eq!(
            first,
            binding == actual && now < expiry && !spent && !revoked
        );
        if first {
            let second = try_consume(&mut tok, actual, now);
            assert!(!second);
        }
    }

    #[kani::proof]
    fn scoped_grant_blocks_all_forbidden_classes() {
        let remaining: u32 = kani::any();
        let expires: u64 = kani::any();
        let rev: u64 = kani::any();
        let now: u64 = kani::any();
        let choice: u8 = kani::any();
        kani::assume(choice < 6);
        let cls = match choice {
            0 => ActionClass::ProtectedBranchPush,
            1 => ActionClass::PolicyRelax,
            2 => ActionClass::ProtectedPathWrite,
            3 => ActionClass::CredentialOrSandboxWeaken,
            4 => ActionClass::DestructiveDelete,
            _ => ActionClass::UnknownExternalWrite,
        };
        let mut g = ScopedGrant {
            grant_id: GrantId(1),
            action_class: cls,
            target_pattern: "ade/*".to_string(),
            remaining_uses: remaining,
            expires_at_ms: expires,
            policy_revision: rev,
            issued_by: Principal::Human("alice".to_string()),
        };
        assert!(g
            .try_deduct(cls, CapSet(kani::any()), "ade/task-1", rev, now, &[])
            .is_err());
        assert_eq!(g.remaining_uses, remaining);
    }

    #[kani::proof]
    fn policy_amendment_enforces_host_max_and_presence() {
        let old_rev: u64 = kani::any();
        let cur_rev: u64 = kani::any();
        let cap_before = CapSet(kani::any());
        let cap_after = CapSet(kani::any());
        let host_max = CapSet(kani::any());
        let scope_covered: bool = kani::any();
        let respects_host_isolation: bool = kani::any();
        let os_presence_verified: bool = kani::any();

        let proof = PolicyAmendmentProof {
            old_revision: old_rev,
            cap_before,
            cap_after,
            host_max,
            scope_covered,
            respects_host_isolation,
            os_presence_verified,
        };
        let res = proof.validate(cur_rev);
        if let Ok(delta) = res {
            assert_eq!(old_rev, cur_rev);
            assert!(scope_covered);
            assert!(cap_after.le(host_max));
            assert!(respects_host_isolation);
            assert!(os_presence_verified);
            assert!(delta.le(cap_after));
            assert_eq!(delta.meet(cap_before), CapSet::BOTTOM);
        } else {
            assert!(
                old_rev != cur_rev
                    || !scope_covered
                    || !cap_after.le(host_max)
                    || !respects_host_isolation
                    || !os_presence_verified
            );
        }
    }

    #[kani::proof]
    fn budget_monotonic_no_underflow() {
        let initial: u32 = kani::any();
        let cost: u32 = kani::any();
        let next = initial.checked_sub(cost);
        match next {
            Some(rem) => {
                assert!(rem <= initial);
                assert_eq!(rem + cost, initial);
            }
            None => assert!(cost > initial),
        }
    }
}
