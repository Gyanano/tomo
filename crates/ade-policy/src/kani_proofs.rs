#[cfg(kani)]
mod proofs {
    use ade_proto::{ActionClass, ControlClass, TrustLevel};

    use crate::capset::CapSet;
    use crate::grants::{check_grant_limits, trust_permits};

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
        for cls in [
            ActionClass::ProtectedBranchPush,
            ActionClass::PolicyRelax,
            ActionClass::ProtectedPathWrite,
            ActionClass::CredentialOrSandboxWeaken,
            ActionClass::DestructiveDelete,
            ActionClass::UnknownExternalWrite,
        ] {
            assert!(!cls.is_scoped_grant_allowed());
            assert!(!cls.control_class().allowed_when_tainted());
        }
    }

    #[kani::proof]
    fn scoped_grant_limits_hold_without_overflow() {
        let uses: u32 = kani::any();
        let now: u64 = kani::any();
        let expires: u64 = kani::any();
        let taint_ack: bool = kani::any();
        if check_grant_limits(uses, now, expires, taint_ack).is_ok() {
            assert!(uses >= 1 && uses <= 50 && expires > now);
            assert!(expires - now <= 24 * 60 * 60 * 1000);
            assert!(!taint_ack || (uses <= 10 && expires - now <= 60 * 60 * 1000));
        }
    }

    #[kani::proof]
    fn tainted_attempt_needs_ack_low_class_and_isolation() {
        let class = match kani::any::<u8>() % 11 {
            0 => ControlClass::K1a,
            1 => ControlClass::K1b,
            9 => ControlClass::K1c,
            10 => ControlClass::K5,
            2 => ControlClass::K2,
            3 => ControlClass::K3,
            4 => ControlClass::K4,
            5 => ControlClass::K6,
            6 => ControlClass::K7,
            7 => ControlClass::K8,
            _ => ControlClass::K9,
        };
        let taint_ack: bool = kani::any();
        let isolated: bool = kani::any();
        if trust_permits(class, TrustLevel::UntrustedExternal, taint_ack, isolated).is_ok() {
            assert!(taint_ack && isolated && class.allowed_when_tainted());
        }
    }

    #[kani::proof]
    fn policy_amendment_enforces_host_max_and_presence() {
        use crate::amendment::check_cap_change;
        use ade_proto::AuthMethod;
        let old_rev: u64 = kani::any();
        let cur_rev: u64 = kani::any();
        let cap_before = CapSet(kani::any());
        let cap_after = CapSet(kani::any());
        let host_max = CapSet(kani::any());
        let auth = if kani::any() {
            AuthMethod::Presence
        } else {
            AuthMethod::ChannelSession
        };
        let relaxes = !cap_after.le(cap_before);
        match check_cap_change(old_rev, cur_rev, cap_before, cap_after, host_max, auth) {
            Ok(delta) => {
                assert_eq!(old_rev, cur_rev);
                assert!(cap_after.le(host_max));
                assert!(delta.le(cap_after));
                assert_eq!(delta.meet(cap_before), CapSet::BOTTOM);
                assert!(!relaxes || auth == AuthMethod::Presence);
            }
            Err(_) => assert!(
                old_rev != cur_rev
                    || !cap_after.le(host_max)
                    || (relaxes && auth == AuthMethod::ChannelSession)
            ),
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

    #[kani::proof]
    fn resume_backoff_is_bounded_and_never_overflows() {
        use crate::interruption::{resume_backoff_ms, resume_not_before};
        let count: u32 = kani::any();
        let at: u64 = kani::any();
        let retry: Option<u64> = kani::any();
        let delay = resume_backoff_ms(count);
        assert!((30_000..=1_800_000).contains(&delay));
        let due = resume_not_before(at, count, retry);
        assert!(due >= at);
        assert!(due == u64::MAX || due - at >= delay);
    }
}
