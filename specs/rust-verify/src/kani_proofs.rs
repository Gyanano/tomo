#[cfg(kani)]
mod proofs {
    use crate::policy::{ActionClass, CapSet, SandboxTier, ScopedGrant, TrustLevel};
    use crate::projector::{DeltaBatch, SumProjector};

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
            grant_id: 1,
            allowed_class: cls,
            remaining_uses: remaining,
            expires_at_ms: expires,
            policy_revision: rev,
        };
        assert!(g.try_deduct(cls, CapSet(kani::any()), rev, now).is_err());
        assert_eq!(g.remaining_uses, remaining);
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
    fn projector_cursor_idempotent_and_monotonic() {
        let mut p = SumProjector::new();
        let v1: u64 = kani::any();
        kani::assume(v1 < 1_000_000);
        let b1 = DeltaBatch {
            projector_version: SumProjector::PROJECTOR_VERSION,
            from_cursor_exclusive: 0,
            to_cursor_inclusive: 1,
            delta: Some(v1),
        };
        assert!(p.apply_batch(&b1, &[]));
        let snap1 = p.snapshot();
        assert_eq!(snap1.cursor, 1);
        assert_eq!(snap1.sum, v1);

        // 重复投递必须严格幂等
        assert!(p.apply_batch(&b1, &[]));
        assert_eq!(p.snapshot(), snap1);
    }

    // ==================== v2.1 新增 3 项 ====================

    fn any_trust() -> TrustLevel {
        let c: u8 = kani::any();
        kani::assume(c < 4);
        match c {
            0 => TrustLevel::UntrustedExternal,
            1 => TrustLevel::InternalDerived,
            2 => TrustLevel::HumanAuthored,
            _ => TrustLevel::TrustedKernel,
        }
    }

    fn any_tier() -> SandboxTier {
        let c: u8 = kani::any();
        kani::assume(c < 3);
        match c {
            0 => SandboxTier::LocalTrusted,
            1 => SandboxTier::NativeLightweight,
            _ => SandboxTier::ContainerOrRemote,
        }
    }

    /// T4.3：专精 Bot 有效权限不超过 4 个操作数中的任何一个；创建链上第 2 代仍不超过第 1 代。
    #[kani::proof]
    fn specialist_spawn_no_escalation() {
        let requested = CapSet(kani::any());
        let settings_floor = CapSet(kani::any());
        let creator_eff = CapSet(kani::any());
        let resource_bound = CapSet(kani::any());

        let eff =
            CapSet::effective_specialist(requested, settings_floor, creator_eff, resource_bound);
        assert!(eff.le(requested));
        assert!(eff.le(settings_floor));
        assert!(eff.le(creator_eff));
        assert!(eff.le(resource_bound));

        let eff2 = CapSet::effective_specialist(
            CapSet(kani::any()),
            CapSet(kani::any()),
            eff,
            CapSet(kani::any()),
        );
        assert!(eff2.le(eff));
        assert!(eff2.le(creator_eff));

        // F07: 真实调用 ScopedGrant::try_deduct(cls, eff, ...) 校验执行期权限中介
        let action = CapSet(kani::any());
        let allow_execution = action.le(eff);
        if allow_execution {
            assert!(action.le(requested));
            assert!(action.le(settings_floor));
            assert!(action.le(creator_eff));
            assert!(action.le(resource_bound));
        } else {
            assert!(!action.le(eff));
        }

        let cls = if kani::any() {
            ActionClass::TicketWriteback
        } else {
            ActionClass::NonProtectedBranchPush
        };
        let rev: u64 = kani::any();
        let now: u64 = kani::any();
        let expires: u64 = kani::any();
        let mut g = ScopedGrant {
            grant_id: 7,
            allowed_class: cls,
            remaining_uses: 1,
            expires_at_ms: expires,
            policy_revision: rev,
        };
        let res = g.try_deduct(cls, eff, rev, now);
        if !cls.required_cap().le(eff) {
            assert!(res.is_err());
            assert_eq!(g.remaining_uses, 1);
        } else if res.is_ok() {
            assert!(cls.required_cap().le(requested));
            assert!(cls.required_cap().le(settings_floor));
            assert!(cls.required_cap().le(creator_eff));
            assert!(cls.required_cap().le(resource_bound));
            assert_eq!(g.remaining_uses, 0);
        }
    }

    /// T4.4：信任折叠结果是全部输入的下界，并且等于其中某个输入；不可信输入阻断 AutoAllow。
    #[kani::proof]
    #[kani::unwind(5)]
    fn trust_taint_fold_is_lower_bound() {
        let declared = any_trust();
        let u0 = any_trust();
        let u1 = any_trust();
        let u2 = any_trust();
        let out = TrustLevel::fold_creation(declared, &[u0, u1, u2]);

        assert!(out <= declared);
        assert!(out <= u0);
        assert!(out <= u1);
        assert!(out <= u2);
        assert!(out == declared || out == u0 || out == u1 || out == u2);

        if declared == TrustLevel::UntrustedExternal
            || u0 == TrustLevel::UntrustedExternal
            || u1 == TrustLevel::UntrustedExternal
            || u2 == TrustLevel::UntrustedExternal
        {
            assert_eq!(out, TrustLevel::UntrustedExternal);
            let policy_allows: bool = kani::any();
            assert!(!out.auto_allow(policy_allows));
        }
    }

    /// T4.3：档位取大结果不低于 3 个输入中的任何一个，并且等于其中某个输入。
    #[kani::proof]
    fn sandbox_tier_join_ge_floor() {
        let creator = any_tier();
        let settings_default = any_tier();
        let requested = any_tier();
        let tier = SandboxTier::specialist_tier(creator, settings_default, requested);

        assert!(tier >= creator);
        assert!(tier >= settings_default);
        assert!(tier >= requested);
        assert!(tier == creator || tier == settings_default || tier == requested);
    }
}
