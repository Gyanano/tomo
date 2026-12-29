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

    // ==================== v2.2 新增（§5.2 B52 的 6 项，外加证据类型） ====================

    use crate::credentials::WorkItemId;
    use crate::deps::{
        dep_keys, dep_row, resolve_sections, BotId, DepObject, RuleId, SectionKey, TargetRef,
    };
    use crate::evidence::{
        verify_channel_request, ApproveCommand, ArbiterCommandKind, ArbiterSessionState,
        AuthenticatedHumanDecision, MountGeneration, PresenceBinding, PresenceChallenge,
        PresenceProvider, RawArbiterRequest, RepoInstanceId, UserId, PRESENCE_TTL_MS,
    };
    use crate::interruption::{
        non_human_resume_due, owns, resume_backoff_ms, resume_not_before, DispatchOriginFacts,
        OwnerFacts, TargetFacts, BACKOFF_BASE_MS, BACKOFF_CAP_MS, MAX_RESUMES,
    };
    use crate::policy::AttemptId;
    use crate::tiers::{
        offered_tiers, ActionClassSet, ApprovalTier, DeductContext, IsolationCapabilities,
        RuleCapacity, SessionGrant, ShellIdentity, TierSet,
    };

    // 位序与 `tiers::ActionClass` 的声明顺序一致：
    // K1a=0、K1b=1、K1c=2、K2=3、K3=4、K4=5、K5=6、K6~K8=7~9、K9=10。
    const TAINT_OK: u16 = 0b000_0001_1011;
    const CARD_ALWAYS: u16 = 0b000_0001_1111;
    const GRANTABLE: u16 = 0b000_0111_1111;
    const K9: u16 = 1 << 10;
    const SHELL: u16 = 0b000_0000_1010;

    fn any_class_bits() -> u16 {
        let bits: u16 = kani::any();
        kani::assume(bits < 1 << 11);
        bits
    }

    fn any_isolation() -> IsolationCapabilities {
        IsolationCapabilities {
            tier: any_tier(),
            network_denied: kani::any(),
            workspace_only_write: kani::any(),
            git_dir_readonly: kani::any(),
            bot_home_readonly: kani::any(),
        }
    }

    fn any_shell() -> Option<ShellIdentity> {
        if kani::any() {
            Some(ShellIdentity {
                has_exe_digest: kani::any(),
                entry_closure_nonempty: kani::any(),
                is_batch_script: kani::any(),
                shim_chain_empty: kani::any(),
            })
        } else {
            None
        }
    }

    /// T4.8（b）：全部 2^11 个类集合 × 信任 × 隔离 × 受保护命中 × Shell 身份 × 规则容量。
    #[kani::proof]
    #[kani::unwind(13)]
    fn offered_tiers_exact_for_all_class_sets() {
        let bits = any_class_bits();
        let protected: bool = kani::any();
        let trust = any_trust();
        let iso = any_isolation();
        let shell = any_shell();
        let active_rules: u32 = kani::any();

        let out = offered_tiers(
            ActionClassSet::from_bits(bits).unwrap(),
            protected,
            trust,
            &iso,
            shell.as_ref(),
            RuleCapacity { active_rules },
        );

        let within = |mask: u16| bits != 0 && bits & !mask == 0;
        let tainted = trust == TrustLevel::UntrustedExternal;
        let once = bits != 0 && bits & K9 == 0;
        let session = within(GRANTABLE)
            && !protected
            && (!tainted || (within(TAINT_OK) && iso.enforced_isolation()));
        let shell_ok = match shell {
            Some(s) => {
                s.has_exe_digest
                    && s.entry_closure_nonempty
                    && !s.is_batch_script
                    && s.shim_chain_empty
            }
            None => bits & SHELL == 0,
        };
        let always =
            within(CARD_ALWAYS) && !protected && !tainted && shell_ok && active_rules < 50;

        assert_eq!(out.contains(ApprovalTier::Once), once);
        assert_eq!(out.contains(ApprovalTier::Session), session);
        assert_eq!(out.contains(ApprovalTier::Always), always);
        kani::cover!(always, "Always reachable");
        kani::cover!(session && tainted, "tainted Session reachable");
    }

    /// 矩阵规则 1：多分类取交集。增加 1 个类不会增加任何档位（变异 M10）。
    #[kani::proof]
    #[kani::unwind(13)]
    fn offered_tiers_adding_class_never_widens() {
        let a = ActionClassSet::from_bits(any_class_bits()).unwrap();
        let b = ActionClassSet::from_bits(any_class_bits()).unwrap();
        kani::assume(!a.is_empty());
        let protected: bool = kani::any();
        let trust = any_trust();
        let iso = any_isolation();
        let shell = any_shell();
        let cap = RuleCapacity {
            active_rules: kani::any(),
        };
        let narrow = offered_tiers(a.union(b), protected, trust, &iso, shell.as_ref(), cap);
        let wide = offered_tiers(a, protected, trust, &iso, shell.as_ref(), cap);
        assert!(narrow.is_subset(wide));
        if protected {
            assert!(wide.is_subset(TierSet::ONCE));
        }
    }

    fn any_dep_object() -> DepObject {
        let target = TargetRef(kani::any());
        let rule = RuleId(kani::any());
        let c: u8 = kani::any();
        kani::assume(c < 12);
        match c {
            0 => DepObject::ActionManifest,
            1 => DepObject::ApprovalToken,
            2 => DepObject::AuthorizationCard,
            3 => DepObject::ScopedGrant,
            4 => DepObject::VerifiedCandidate(target),
            5 => DepObject::ReviewProof(target),
            6 => DepObject::ExecuteStandingRule(rule),
            7 => DepObject::ContinueTurn,
            8 => DepObject::CompleteNonCode,
            9 => DepObject::ResumeInterrupted,
            10 => DepObject::EnqueueAutoMerge(target),
            _ => DepObject::DispatchApprovedPlan,
        }
    }

    /// `DepKeys` 键表全性：每种对象的键集合恰好等于规约表的 1 行；未定义行与空链失败关闭。
    #[kani::proof]
    #[kani::unwind(9)]
    fn deps_digest_key_table_total() {
        let object = any_dep_object();
        let chain = [BotId(kani::any()), BotId(kani::any())];
        let chain_len: usize = kani::any();
        kani::assume(chain_len <= 2);
        let keys = dep_keys(object, &chain[..chain_len]);

        let caps = matches!(
            object,
            DepObject::ActionManifest
                | DepObject::ApprovalToken
                | DepObject::AuthorizationCard
                | DepObject::ScopedGrant
                | DepObject::ExecuteStandingRule(_)
        );
        if object == DepObject::DispatchApprovedPlan {
            assert!(keys.is_none() && dep_row(object).is_none());
            return;
        }
        if caps && chain_len == 0 {
            assert!(keys.is_none());
            return;
        }
        let keys = keys.unwrap();

        let (mut recipe, mut rule) = (None, None);
        match object {
            DepObject::VerifiedCandidate(t)
            | DepObject::ReviewProof(t)
            | DepObject::EnqueueAutoMerge(t) => recipe = Some(t),
            DepObject::ExecuteStandingRule(r) => rule = Some(r),
            _ => {}
        }
        let autonomy = matches!(
            object,
            DepObject::ContinueTurn
                | DepObject::CompleteNonCode
                | DepObject::ResumeInterrupted
                | DepObject::EnqueueAutoMerge(_)
        );
        let protected = caps || recipe.is_some();
        let bots = if !caps {
            0
        } else if chain_len == 2 && chain[0] != chain[1] {
            2
        } else {
            1
        };

        assert_eq!(keys.contains(SectionKey::CapHost), caps);
        assert_eq!(keys.contains(SectionKey::Protected), protected);
        assert_eq!(keys.contains(SectionKey::Autonomy), autonomy);
        if let Some(t) = recipe {
            assert!(keys.contains(SectionKey::Recipe(t)));
        }
        if let Some(r) = rule {
            assert!(keys.contains(SectionKey::Rule(r)));
        }
        if caps {
            for bot in chain.iter().take(chain_len) {
                assert!(keys.contains(SectionKey::CapBot(*bot)));
            }
        }
        // 数量相等，说明没有多余的键
        let expected = caps as usize
            + bots
            + protected as usize
            + recipe.is_some() as usize
            + autonomy as usize
            + rule.is_some() as usize;
        assert_eq!(keys.len(), expected);
        // 槽位严格递增，说明键序规范且没有重复
        let slots = keys.slots();
        for i in 1..slots.len() {
            if let Some(next) = slots[i] {
                assert!(slots[i - 1].unwrap() < next);
            }
        }
    }

    /// 抽象策略：每类节 1 个可缺失的摘要；Bot、目标、规则各区分「本对象的」与「其他的」。
    #[derive(Clone, Copy)]
    struct AbstractPolicy {
        host: Option<u8>,
        bot: Option<u8>,
        other_bot: Option<u8>,
        protected: Option<u8>,
        recipe: Option<u8>,
        other_recipe: Option<u8>,
        autonomy: Option<u8>,
        rule: Option<u8>,
        other_rule: Option<u8>,
    }

    const BOT: BotId = BotId(1);
    const TARGET: TargetRef = TargetRef(1);
    const RULE: RuleId = RuleId(1);

    impl AbstractPolicy {
        fn symbolic() -> Self {
            Self {
                host: kani::any(),
                bot: kani::any(),
                other_bot: kani::any(),
                protected: kani::any(),
                recipe: kani::any(),
                other_recipe: kani::any(),
                autonomy: kani::any(),
                rule: kani::any(),
                other_rule: kani::any(),
            }
        }

        fn get(&self, key: SectionKey) -> Option<u8> {
            match key {
                SectionKey::CapHost => self.host,
                SectionKey::CapBot(b) if b == BOT => self.bot,
                SectionKey::CapBot(_) => self.other_bot,
                SectionKey::Protected => self.protected,
                SectionKey::Recipe(t) if t == TARGET => self.recipe,
                SectionKey::Recipe(_) => self.other_recipe,
                SectionKey::Autonomy => self.autonomy,
                SectionKey::Rule(r) if r == RULE => self.rule,
                SectionKey::Rule(_) => self.other_rule,
            }
        }
    }

    /// 摘要原像相等，当且仅当依赖行列出的节逐个存在且相等。
    /// 由此得到：无关节变更不影响有效性；依赖节变更或缺失必使对象失效。
    #[kani::proof]
    #[kani::unwind(9)]
    fn deps_digest_preimage_sound_and_framed() {
        let c: u8 = kani::any();
        kani::assume(c < 5);
        let object = match c {
            0 => DepObject::ScopedGrant,
            1 => DepObject::VerifiedCandidate(TARGET),
            2 => DepObject::ExecuteStandingRule(RULE),
            3 => DepObject::ContinueTurn,
            _ => DepObject::EnqueueAutoMerge(TARGET),
        };
        let keys = dep_keys(object, &[BOT]).unwrap();
        let p1 = AbstractPolicy::symbolic();
        let p2 = AbstractPolicy::symbolic();
        let r1 = resolve_sections(&keys, |k| p1.get(k));
        let r2 = resolve_sections(&keys, |k| p2.get(k));

        let same = |a: Option<u8>, b: Option<u8>| a.is_some() && a == b;
        let caps = same(p1.host, p2.host) && same(p1.bot, p2.bot);
        let protected = same(p1.protected, p2.protected);
        let recipe = same(p1.recipe, p2.recipe);
        let autonomy = same(p1.autonomy, p2.autonomy);
        let agree = match c {
            0 => caps && protected,
            1 => protected && recipe,
            2 => caps && protected && same(p1.rule, p2.rule),
            3 => autonomy,
            _ => autonomy && protected && recipe,
        };
        let valid = r1.is_some() && r1 == r2;
        assert_eq!(valid, agree);
        kani::cover!(
            valid && c == 0 && p1.other_rule != p2.other_rule,
            "unrelated rule change keeps grant valid"
        );
    }

    /// `Session` 签发边界：次数 1..=50（污点 1..=10）、期限上界、时钟溢出失败关闭。
    #[kani::proof]
    fn session_grant_bounds_fail_closed() {
        let bits = any_class_bits();
        let classes = ActionClassSet::from_bits(bits).unwrap();
        let uses: u32 = kani::any();
        let ttl: u64 = kani::any();
        let now: u64 = kani::any();
        let taint: bool = kani::any();

        let (mask, max_uses, max_ttl) = if taint {
            (TAINT_OK, 10, 3_600_000)
        } else {
            (GRANTABLE, 50, 86_400_000)
        };
        let expected = bits != 0
            && bits & !mask == 0
            && uses >= 1
            && uses <= max_uses
            && ttl <= max_ttl
            && ttl <= u64::MAX - now;
        let grant = SessionGrant::issue(classes, uses, ttl, now, taint);
        assert_eq!(grant.is_ok(), expected);
        if let Ok(g) = grant {
            assert_eq!(g.remaining_uses(), uses);
            assert!(g.expires_at_ms() >= now);
            assert_eq!(g.expires_at_ms() - now, ttl);
        }
        kani::cover!(expected && taint && uses == 10, "taint bound reachable");
        kani::cover!(expected && !taint && uses == 50, "upper bound reachable");
    }

    /// T4.8（e）：扣减成功当且仅当全部守卫成立；成功恰减 1，失败不变；次数为 0 时不下溢。
    #[kani::proof]
    fn session_grant_deduct_guarded_no_underflow() {
        let classes = ActionClassSet::from_bits(any_class_bits()).unwrap();
        let taint_ack: bool = kani::any();
        let uses: u32 = kani::any();
        let mut grant =
            match SessionGrant::issue(classes, uses, kani::any(), kani::any(), taint_ack) {
                Ok(g) => g,
                Err(_) => return,
            };
        let mut ctx = DeductContext {
            classes: ActionClassSet::from_bits(any_class_bits()).unwrap(),
            protected_hit: kani::any(),
            trust: any_trust(),
            isolation: any_isolation(),
            now_ms: kani::any(),
        };
        let tainted = ctx.trust == TrustLevel::UntrustedExternal;
        let expected = ctx.classes == classes
            && !ctx.protected_hit
            && ctx.now_ms < grant.expires_at_ms()
            && (!tainted || (taint_ack && ctx.isolation.enforced_isolation()));

        let ok = grant.try_deduct(&ctx).is_ok();
        assert_eq!(ok, expected);
        assert_eq!(grant.remaining_uses(), if ok { uses - 1 } else { uses });
        if ok && uses == 1 {
            // 次数用完后，任何时刻的扣减都失败
            ctx.now_ms = kani::any();
            assert!(grant.try_deduct(&ctx).is_err());
            assert_eq!(grant.remaining_uses(), 0);
        }
        kani::cover!(ok && tainted, "tainted deduction reachable");
    }

    /// `Owns` 恰好等于规约公式；没有父子关系或计划归属的调用者恒被拒（零特权）。
    #[kani::proof]
    fn owns_exact_and_zero_privilege() {
        let owner = OwnerFacts {
            attempt_id: AttemptId(kani::any()),
            executing: kani::any(),
            delegation_gen: kani::any(),
            caller_bot: BotId(kani::any()),
            is_root: kani::any(),
            work_item_id: WorkItemId(kani::any()),
            turn_from_human_message: kani::any(),
        };
        let owner_item: Option<u64> = kani::any();
        let origin_bot = BotId(kani::any());
        let plan_open: bool = kani::any();
        let has_origin: bool = kani::any();
        let parent: Option<u64> = kani::any();
        let target = TargetFacts {
            parent: parent.map(AttemptId),
            delegation_gen: kani::any(),
            work_terminal: kani::any(),
            dispatch_origin: if has_origin {
                Some(DispatchOriginFacts {
                    owner_bot_id: origin_bot,
                    owner_work_item_id: owner_item.map(WorkItemId),
                    plan_open,
                })
            } else {
                None
            },
        };
        let out = owns(&owner, &target);

        let is_parent = parent == Some(owner.attempt_id.0);
        let same_gen = owner.delegation_gen == target.delegation_gen;
        let is_origin_bot = has_origin && origin_bot == owner.caller_bot;
        let plan = is_origin_bot
            && plan_open
            && !target.work_terminal
            && (owner.turn_from_human_message
                || (owner.is_root
                    && owner.executing
                    && owner_item == Some(owner.work_item_id.0)));
        assert_eq!(out, (is_parent && same_gen && owner.executing) || plan);

        // 零特权：既不是父尝试，也不是归属 Bot 时，其余字段取任何值都被拒
        if !is_parent && !is_origin_bot {
            assert!(!out);
        }
        // 目标已终态或计划已关闭时，计划归属不成立
        if !is_parent && (target.work_terminal || !plan_open) {
            assert!(!out);
        }
        kani::cover!(out && !is_parent, "plan ownership reachable");
        kani::cover!(out && !has_origin, "parent ownership reachable");
    }

    /// 退避：对任意 u32 次数和任意 u64 时钟无溢出；精确值、单调、有界；次数上限生效。
    #[kani::proof]
    fn resume_backoff_no_overflow() {
        let n: u32 = kani::any();
        let d = resume_backoff_ms(n);
        assert!(d >= BACKOFF_BASE_MS && d <= BACKOFF_CAP_MS);
        let exact = match n {
            0 => 30_000,
            1 => 60_000,
            2 => 120_000,
            3 => 240_000,
            4 => 480_000,
            5 => 960_000,
            _ => 1_800_000,
        };
        assert_eq!(d, exact);
        if n < u32::MAX {
            assert!(resume_backoff_ms(n + 1) >= d);
        }

        let at: u64 = kani::any();
        let retry_after: Option<u64> = kani::any();
        let nb = resume_not_before(at, n, retry_after);
        let delay = match retry_after {
            Some(r) if r > d => r,
            _ => d,
        };
        // 用 u128 独立计算参考值
        let wide = at as u128 + delay as u128;
        assert_eq!(nb as u128, wide.min(u64::MAX as u128));

        let now: u64 = kani::any();
        assert_eq!(
            non_human_resume_due(now, nb, n),
            now >= nb && n < MAX_RESUMES
        );
    }

    /// `EnforcedIsolation`：3 个档位 × 4 个能力位；有效档位不高于标签，缺任一能力位时降为 Tier 0。
    #[kani::proof]
    fn enforced_isolation_exhaustive() {
        let iso = any_isolation();
        let bits = iso.network_denied as u8
            + iso.workspace_only_write as u8
            + iso.git_dir_readonly as u8
            + iso.bot_home_readonly as u8;
        let expected = iso.tier != SandboxTier::LocalTrusted && bits == 4;
        assert_eq!(iso.enforced_isolation(), expected);
        assert!(iso.effective_tier() <= iso.tier);
        assert_eq!(iso.effective_tier() > SandboxTier::LocalTrusted, expected);
        kani::cover!(expected, "enforced isolation reachable");
    }

    /// T4.7（a）：4 层绑定与命令种类全部匹配时才产出通道证据；用户取自会话，不取自请求。
    #[kani::proof]
    #[kani::unwind(34)]
    fn channel_evidence_requires_all_bindings() {
        let kind = match kani::any::<u8>() % 3 {
            0 => ArbiterCommandKind::Approve,
            1 => ArbiterCommandKind::AmendPolicy,
            _ => ArbiterCommandKind::ResumeInterrupted,
        };
        let raw = RawArbiterRequest {
            command_id: kani::any(),
            command_kind: kind,
            command_digest: kani::any(),
            repo_instance_id: RepoInstanceId(kani::any()),
            mount_generation: MountGeneration(kani::any()),
            expected_revision: kani::any(),
            session_key_digest: kani::any(),
        };
        let state = ArbiterSessionState {
            repo_instance_id: RepoInstanceId(kani::any()),
            mount_generation: MountGeneration(kani::any()),
            current_revision: kani::any(),
            session_key_digest: kani::any(),
            user: UserId(kani::any()),
        };
        let expected = raw.repo_instance_id == state.repo_instance_id
            && raw.mount_generation == state.mount_generation
            && raw.expected_revision == state.current_revision
            && raw.session_key_digest == state.session_key_digest
            && kind == ArbiterCommandKind::Approve;
        let evidence = verify_channel_request::<ApproveCommand>(&raw, &state);
        assert_eq!(evidence.is_ok(), expected);
        if let Ok(e) = evidence {
            let d = AuthenticatedHumanDecision::from_evidence(e);
            assert_eq!(d.user(), state.user);
            assert_eq!(d.command_id(), raw.command_id);
            assert!(*d.command_digest() == raw.command_digest);
        }
        kani::cover!(expected, "evidence reachable");
    }

    fn any_presence_binding() -> PresenceBinding {
        PresenceBinding {
            nonce: kani::any(),
            command_digest: kani::any(),
            user: UserId(kani::any()),
            repo_instance_id: RepoInstanceId(kani::any()),
            mount_generation: MountGeneration(kani::any()),
            policy_revision: kani::any(),
        }
    }

    /// 在场挑战：过期、绑定不符、缓存结果、预留提供方全部被拒；成功后重放被拒。
    #[kani::proof]
    #[kani::unwind(34)]
    fn presence_evidence_bound_and_single_use() {
        let issued = any_presence_binding();
        let issued_at: u64 = kani::any();
        let mut challenge = match PresenceChallenge::issue(issued, issued_at) {
            Ok(c) => c,
            Err(_) => {
                assert!(issued_at > u64::MAX - PRESENCE_TTL_MS);
                return;
            }
        };
        let current = any_presence_binding();
        let provider = if kani::any() {
            PresenceProvider::LocalOsPresence
        } else {
            PresenceProvider::PairedDevicePresence
        };
        let cached: bool = kani::any();
        let now: u64 = kani::any();
        let expected = now < issued_at + PRESENCE_TTL_MS
            && issued == current
            && !cached
            && provider == PresenceProvider::LocalOsPresence;
        let ok = challenge.verify(&current, provider, cached, now).is_ok();
        assert_eq!(ok, expected);
        if ok {
            assert!(challenge
                .verify(&current, provider, cached, kani::any())
                .is_err());
        }
        kani::cover!(ok, "presence reachable");
    }
}
