use ade_phase0_verify::credentials::{
    restore_from_wal, AttemptMachine, ExclusiveWorktreeLease, HistoricalWalEvent,
    RevalidatedState, VerifiedCandidate, VerifyOutcome, WorkItemId,
};
use ade_phase0_verify::fault_sim::{emit_golden_rust_trace_jsonl, simulate_cutpoint, ALL_CUTPOINTS};
use ade_phase0_verify::policy::{
    arbiter::{mint_token, AuthenticatedHumanDecision},
    ActionClass, ActionManifest, AttemptEpoch, AttemptId, CapSet, LogicalWriteback,
    MockIdempotentRemote, PolicyError, RequestId, ScopedGrant, WritebackOutcome,
};
use ade_phase0_verify::projector::{DeltaBatch, SumProjector};
use proptest::prelude::*;

/// 经通道校验产出 1 份 `Approve` 裁决。
fn approve_decision(
    command_id: u64,
    command_digest: [u8; 32],
) -> AuthenticatedHumanDecision<ade_phase0_verify::evidence::ApproveCommand> {
    use ade_phase0_verify::evidence::*;
    let raw = RawArbiterRequest {
        command_id,
        command_kind: ArbiterCommandKind::Approve,
        command_digest,
        repo_instance_id: RepoInstanceId(1),
        mount_generation: MountGeneration(1),
        expected_revision: 1,
        session_key_digest: [7; 32],
    };
    let state = ArbiterSessionState {
        repo_instance_id: RepoInstanceId(1),
        mount_generation: MountGeneration(1),
        current_revision: 1,
        session_key_digest: [7; 32],
        user: UserId(1),
    };
    AuthenticatedHumanDecision::from_evidence(verify_channel_request(&raw, &state).unwrap())
}

#[test]
fn exhaustive_4_atom_lattice_and_parent_child_671_regression() {
    let mut triples = 0usize;
    let mut pc_pairs = 0usize;
    let mut naive_violations = 0usize;
    let mut meet_violations = 0usize;

    for a_bits in 0u64..16 {
        let a = CapSet(a_bits);
        assert!(a.le(a));
        assert_eq!(a.meet(a), a);
        assert_eq!(a.join(a), a);
        assert_eq!(a.meet(CapSet(15)), a);
        assert_eq!(a.join(CapSet::BOTTOM), a);

        for b_bits in 0u64..16 {
            let b = CapSet(b_bits);
            assert_eq!(a.meet(b), b.meet(a));
            assert_eq!(a.join(b), b.join(a));
            assert_eq!(a.meet(a.join(b)), a);
            assert_eq!(a.join(a.meet(b)), a);
            if a.le(b) && b.le(a) {
                assert_eq!(a, b);
            }

            for c_bits in 0u64..16 {
                let c = CapSet(c_bits);
                triples += 1;
                if a.le(b) && b.le(c) {
                    assert!(a.le(c));
                }
                assert_eq!(a.meet(b).meet(c), a.meet(b.meet(c)));
                assert_eq!(a.join(b).join(c), a.join(b.join(c)));

                // 父子实时求交回归（精确复现 Astra 671 组反例）
                // a = parent, b = child, c = parent restriction
                if b.le(a) {
                    pc_pairs += 1;
                    let next_parent = a.ratchet(c);
                    if !b.le(next_parent) {
                        naive_violations += 1;
                    }
                    let next_child = CapSet::effective_child(b, next_parent, CapSet::TOP);
                    if !next_child.le(next_parent) {
                        meet_violations += 1;
                    }
                }
            }
        }
    }

    assert_eq!(triples, 4096);
    assert_eq!(pc_pairs, 1296);
    assert_eq!(naive_violations, 671);
    assert_eq!(meet_violations, 0);
}

#[test]
fn scoped_grant_hard_blocks_forbidden_classes() {
    let forbidden = [
        ActionClass::ProtectedBranchPush,
        ActionClass::PolicyRelax,
        ActionClass::ProtectedPathWrite,
        ActionClass::CredentialOrSandboxWeaken,
        ActionClass::DestructiveDelete,
        ActionClass::UnknownExternalWrite,
    ];
    for cls in forbidden {
        let mut g = ScopedGrant {
            grant_id: 42,
            allowed_class: cls,
            remaining_uses: 5,
            expires_at_ms: 10_000,
            policy_revision: 1,
        };
        assert_eq!(
            g.try_deduct(cls, CapSet(u64::MAX), 1, 100),
            Err(PolicyError::ForbiddenForScopedGrant)
        );
    }

    let mut ok = ScopedGrant {
        grant_id: 7,
        allowed_class: ActionClass::NonProtectedBranchPush,
        remaining_uses: 1,
        expires_at_ms: 10_000,
        policy_revision: 2,
    };
    assert_eq!(
        ok.try_deduct(ActionClass::NonProtectedBranchPush, CapSet(0), 2, 100),
        Err(PolicyError::EffectiveCapDenied)
    );
    assert_eq!(
        ok.try_deduct(ActionClass::NonProtectedBranchPush, CapSet(u64::MAX), 2, 100),
        Ok(7)
    );
    assert_eq!(
        ok.try_deduct(ActionClass::NonProtectedBranchPush, CapSet(u64::MAX), 2, 100),
        Err(PolicyError::GrantExhaustedOrExpired)
    );
}

#[test]
fn token_binding_exact_and_four_value_verify() {
    let m = ActionManifest {
        request_id: RequestId(10),
        attempt_id: AttemptId(1),
        attempt_epoch: AttemptEpoch(1),
        lease_generation: 3,
        exe_digest: [1u8; 32],
        argv: vec!["git".into(), "push".into()],
        cwd_rel: ".".into(),
        env_hash: [2u8; 32],
        tree_oid: "t1".into(),
        target_resource: "refs/heads/main".into(),
        expected_old: Some("h0".into()),
        policy_revision: 1,
    };
    let mut tampered = m.clone();
    tampered.tree_oid = "t2".into();
    assert_ne!(m.canonical_digest(), tampered.canonical_digest());

    let digest = m.canonical_digest();
    let tok_bad = mint_token(approve_decision(1, digest), 1, &m, 1000).unwrap();
    assert_eq!(
        tok_bad.consume(&tampered, 500),
        Err(PolicyError::TokenBindingMismatch)
    );

    let tok_exp = mint_token(approve_decision(2, digest), 2, &m, 1000).unwrap();
    assert_eq!(tok_exp.consume(&m, 1000), Err(PolicyError::TokenExpired));

    let tok_ok = mint_token(approve_decision(3, digest), 3, &m, 1000).unwrap();
    assert_eq!(tok_ok.consume(&m, 999).unwrap().token_id, 3);

    // v2.2：为 m 批准的裁决不能给另一个 manifest 铸造令牌
    assert_eq!(
        mint_token(approve_decision(4, digest), 4, &tampered, 1000).err(),
        Some(PolicyError::TokenBindingMismatch)
    );

    // Flaky / InfraError / Failed 严禁构造 VerifiedCandidate
    for outcome in [VerifyOutcome::Failed, VerifyOutcome::Flaky, VerifyOutcome::InfraError] {
        assert!(VerifiedCandidate::from_kernel_verification(
            outcome,
            "h0".into(),
            "c1".into(),
            "t1".into(),
            1,
            "ev".into(),
        )
        .is_err());
    }
}

#[test]
fn wal_recovery_never_forges_credentials() {
    let old = HistoricalWalEvent {
        schema_version: 1,
        claimed_state: "ReadyToMerge".into(),
        has_verification_evidence: false,
    };
    assert_eq!(restore_from_wal(&old), RevalidatedState::UnknownBlocked);

    let missing_ev = HistoricalWalEvent {
        schema_version: 2,
        claimed_state: "ReadyToMerge".into(),
        has_verification_evidence: false,
    };
    assert_eq!(restore_from_wal(&missing_ev), RevalidatedState::NeedsRevalidation);

    let dispatch = HistoricalWalEvent {
        schema_version: 2,
        claimed_state: "Dispatching".into(),
        has_verification_evidence: true,
    };
    assert_eq!(restore_from_wal(&dispatch), RevalidatedState::UnknownBlocked);
}

#[test]
fn all_10_fault_cutpoints_converge_safely_and_export_trace() {
    assert_eq!(ALL_CUTPOINTS.len(), 10);
    for cp in ALL_CUTPOINTS {
        let res = simulate_cutpoint(cp);
        assert_eq!(res.blind_retries, 0);
        assert_eq!(res.double_writes, 0);
    }

    // 验证 AttemptMachine 正常路径（不跨越验证）
    let m = AttemptMachine::new_queued(AttemptId(1), WorkItemId(100), AttemptEpoch(1));
    assert_eq!(m.state_revision(), 0);
    let _ = std::any::type_name::<ExclusiveWorktreeLease>();

    // 导出 Rust 生成的真实 JSONL 运行迹供 Trace Validation 使用
    let trace_dir = std::env::var("ADE_RUST_TRACE_OUT").unwrap_or_else(|_| "/tmp/ade-rust-traces".into());
    std::fs::create_dir_all(&trace_dir).unwrap();
    let jsonl = emit_golden_rust_trace_jsonl();
    std::fs::write(format!("{trace_dir}/rust_golden.jsonl"), &jsonl).unwrap();
    assert_eq!(jsonl.lines().count(), 7);
}

#[test]
fn writeback_idempotency_roundtrip_and_conflict() {
    let mut remote = MockIdempotentRemote::default();
    let op1 = LogicalWriteback {
        provider: "github".into(),
        external_id: "#1".into(),
        operation_id: "op-1".into(),
        payload_digest: [1u8; 32],
        expected_remote_revision: 0,
    };
    assert_eq!(remote.push(&op1), WritebackOutcome::Applied { new_revision: 1 });
    assert_eq!(remote.push(&op1), WritebackOutcome::AlreadyApplied { revision: 1 });

    // 同键异参拒绝
    let mut op1_diff = op1.clone();
    op1_diff.payload_digest = [9u8; 32];
    assert_eq!(remote.push(&op1_diff), WritebackOutcome::DigestMismatchRejected);

    // A -> B -> A 往返不吞单
    let op2 = LogicalWriteback {
        operation_id: "op-2".into(),
        payload_digest: [2u8; 32],
        expected_remote_revision: 1,
        ..op1.clone()
    };
    assert_eq!(remote.push(&op2), WritebackOutcome::Applied { new_revision: 2 });

    // 版本漂移返回 Conflict，不覆盖人工修改
    let stale = LogicalWriteback {
        operation_id: "op-3".into(),
        payload_digest: [1u8; 32],
        expected_remote_revision: 1,
        ..op1
    };
    assert_eq!(remote.push(&stale), WritebackOutcome::Conflict { actual_revision: 2 });
}

/// v2.1（T4.4）：4 个信任级别的 4 元组（声明信任 + 3 个上游）共 4^4 = 256 组，逐组核对折叠结果。
#[test]
fn exhaustive_4x4_trust_taint_fold() {
    use ade_phase0_verify::policy::TrustLevel;

    let all = TrustLevel::ALL;
    let mut tuples = 0usize;
    let mut lowered = 0usize;
    for declared in all {
        for u0 in all {
            for u1 in all {
                for u2 in all {
                    tuples += 1;
                    let ups = [u0, u1, u2];
                    let out = TrustLevel::fold_creation(declared, &ups);

                    // 独立计算的参考值：按派生顺序取最小
                    let expected = *[declared, u0, u1, u2].iter().min().unwrap();
                    assert_eq!(out, expected);

                    // 下界，并且等于某个输入
                    assert!(out <= declared);
                    assert!(ups.iter().all(|u| out <= *u));
                    assert!(out == declared || ups.contains(&out));

                    // 与上游顺序无关
                    assert_eq!(out, TrustLevel::fold_creation(declared, &[u2, u1, u0]));
                    assert_eq!(out, TrustLevel::fold_creation(declared, &[u1, u2, u0]));

                    // 幂等：把结果再折叠一次不变
                    assert_eq!(out, TrustLevel::fold_creation(out, &ups));

                    // 任一输入不可信时结果不可信，并且 AutoAllow 被阻断
                    let any_untrusted = declared == TrustLevel::UntrustedExternal
                        || ups.contains(&TrustLevel::UntrustedExternal);
                    assert_eq!(out == TrustLevel::UntrustedExternal, any_untrusted);
                    if any_untrusted {
                        assert!(!out.auto_allow(true));
                        assert!(!out.auto_allow(false));
                    } else {
                        assert!(out.auto_allow(true));
                        assert!(!out.auto_allow(false));
                    }

                    if out < declared {
                        lowered += 1;
                    }
                }
            }
        }
    }
    assert_eq!(tuples, 256);
    // 正向见证：确实存在 creation_trust 严格低于声明信任的组合（定理不是空洞成立）
    assert!(lowered > 0);
    // 没有上游时，creation_trust 等于声明信任
    for declared in all {
        assert_eq!(TrustLevel::fold_creation(declared, &[]), declared);
    }
}

/// v2.1（T4.3）：专精 Bot 权限与档位的穷举核对（4 原子权限格 16^4 组 + 档位 3^3 组）。
#[test]
fn exhaustive_specialist_caps_and_tier_floor() {
    use ade_phase0_verify::policy::SandboxTier;

    let mut quads = 0usize;
    let mut nonempty = 0usize;
    for r in 0u64..16 {
        for f in 0u64..16 {
            for c in 0u64..16 {
                for b in 0u64..16 {
                    quads += 1;
                    let eff = CapSet::effective_specialist(CapSet(r), CapSet(f), CapSet(c), CapSet(b));
                    assert!(eff.le(CapSet(r)));
                    assert!(eff.le(CapSet(f)));
                    assert!(eff.le(CapSet(c)));
                    assert!(eff.le(CapSet(b)));
                    assert_eq!(eff, CapSet(r & f & c & b));
                    if eff != CapSet::BOTTOM {
                        nonempty += 1;
                    }
                }
            }
        }
    }
    assert_eq!(quads, 65_536);
    assert!(nonempty > 0);

    let mut triples = 0usize;
    let mut raised = 0usize;
    for creator in SandboxTier::ALL {
        for settings_default in SandboxTier::ALL {
            for requested in SandboxTier::ALL {
                triples += 1;
                let tier = SandboxTier::specialist_tier(creator, settings_default, requested);
                assert!(tier >= creator && tier >= settings_default && tier >= requested);
                assert!(tier == creator || tier == settings_default || tier == requested);
                if tier > creator {
                    raised += 1;
                }
            }
        }
    }
    assert_eq!(triples, 27);
    assert!(raised > 0);
}

/// v2.2（T4.8 b、B52）：K1a~K5 × 信任 4 值 × Tier 3 值 × 4 能力位 × 受保护命中 = 2688 组。
/// 期望值是手写的矩阵，不调用 `row()`。
#[test]
fn exhaustive_v22_tier_matrix() {
    use ade_phase0_verify::policy::{SandboxTier, TrustLevel};
    use ade_phase0_verify::tiers::{
        card_always_requires_presence, offered_tiers, ActionClass as K, ActionClassSet,
        ApprovalTier, IsolationCapabilities, RuleActionClass, RuleCapacity, ShellIdentity,
    };

    // (类, 卡片提供 Always, 污点尝试可用 Session)
    let matrix = [
        (K::K1a, true, true),
        (K::K1b, true, true),
        (K::K1c, true, false),
        (K::K2, true, true),
        (K::K3, true, true),
        (K::K4, false, false),
        (K::K5, false, false),
    ];
    let shell = ShellIdentity {
        has_exe_digest: true,
        entry_closure_nonempty: true,
        is_batch_script: false,
        shim_chain_empty: true,
    };
    let room = RuleCapacity { active_rules: 49 };
    let full = RuleCapacity { active_rules: 50 };

    let (mut cells, mut taint_sessions, mut always_cells) = (0, 0, 0);
    for (class, card_always, taint_session) in matrix {
        let set = ActionClassSet::of(&[class]);
        assert!(RuleActionClass::from_action(class).is_some());
        for trust in TrustLevel::ALL {
            for tier in SandboxTier::ALL {
                for bits in 0u8..16 {
                    for protected in [false, true] {
                        cells += 1;
                        let iso = IsolationCapabilities {
                            tier,
                            network_denied: bits & 1 != 0,
                            workspace_only_write: bits & 2 != 0,
                            git_dir_readonly: bits & 4 != 0,
                            bot_home_readonly: bits & 8 != 0,
                        };
                        let enforced = bits == 15 && tier != SandboxTier::LocalTrusted;
                        assert_eq!(iso.enforced_isolation(), enforced);

                        let tainted = trust == TrustLevel::UntrustedExternal;
                        let session = !protected && (!tainted || (taint_session && enforced));
                        let always = !protected && !tainted && card_always;

                        let out = offered_tiers(set, protected, trust, &iso, Some(&shell), room);
                        assert!(out.contains(ApprovalTier::Once));
                        assert_eq!(out.contains(ApprovalTier::Session), session);
                        assert_eq!(out.contains(ApprovalTier::Always), always);

                        // 规则条数达到 50 时只去掉 Always
                        let capped = offered_tiers(set, protected, trust, &iso, Some(&shell), full);
                        assert_eq!(capped, out.without(ApprovalTier::Always));

                        // 没有强制隔离，或类是 K1c 时，卡片 Always 恒需在场证明
                        if always && (!enforced || class == K::K1c) {
                            assert!(card_always_requires_presence(set, &iso));
                        }
                        taint_sessions += (tainted && session) as usize;
                        always_cells += always as usize;
                    }
                }
            }
        }
    }
    assert_eq!(cells, 7 * 4 * 3 * 16 * 2);
    // 正向见证：4 个类 × 2 个档位；5 个类 × 3 个信任值 × 3 个档位 × 16 个能力组合
    assert_eq!(taint_sessions, 8);
    assert_eq!(always_cells, 5 * 3 * 3 * 16);
}

/// v2.2：K6~K8 只有 `Once`，K9 没有任何档位；4 类都不能表达为规则类。
#[test]
fn v22_hard_prohibited_classes_never_reusable() {
    use ade_phase0_verify::policy::{SandboxTier, TrustLevel};
    use ade_phase0_verify::tiers::*;

    let iso = IsolationCapabilities {
        tier: SandboxTier::ContainerOrRemote,
        network_denied: true,
        workspace_only_write: true,
        git_dir_readonly: true,
        bot_home_readonly: true,
    };
    let room = RuleCapacity { active_rules: 0 };
    let offer = |set| offered_tiers(set, false, TrustLevel::TrustedKernel, &iso, None, room);

    for class in [
        ActionClass::K6,
        ActionClass::K7,
        ActionClass::K8,
        ActionClass::K9,
    ] {
        let expected = if class == ActionClass::K9 {
            TierSet::EMPTY
        } else {
            TierSet::ONCE
        };
        assert_eq!(offer(ActionClassSet::of(&[class])), expected);
        // 与低风险类同时命中时仍取交集
        let mixed = ActionClassSet::of(&[ActionClass::K1a, class]);
        assert_eq!(offer(mixed), expected);
        assert_eq!(RuleActionClass::from_action(class), None);
        assert_eq!(
            SessionGrant::issue(mixed, 1, 1, 0, false),
            Err(SessionError::ClassNotGrantable)
        );
    }
    assert_eq!(offer(ActionClassSet::EMPTY), TierSet::EMPTY);
    assert_eq!(ActionClassSet::from_bits(1 << 11), None);
    // 命令类缺少可执行身份时不提供 Always
    assert_eq!(
        offer(ActionClassSet::of(&[ActionClass::K1b])),
        TierSet::ONCE_SESSION
    );
}

/// v2.2：`deps_digest` 用真实 SHA-256 核对失效与不失效的情形（变异 S01、S02、S03）。
#[test]
fn v22_policy_deps_invalidate_exactly_dependents() {
    use ade_phase0_verify::deps::*;

    let (bot, other, target, rule) = (BotId(1), BotId(2), TargetRef(1), RuleId(1));
    let mut policy = PolicyEnvelope::new(AutonomySwitches::default());
    policy.set_section(SectionKey::CapHost, b"host").unwrap();
    policy.set_section(SectionKey::CapBot(bot), b"bot").unwrap();
    policy.set_section(SectionKey::Protected, b"main").unwrap();
    policy
        .set_section(SectionKey::Recipe(target), b"recipe")
        .unwrap();
    policy.create_rule(rule, b"predicate").unwrap();

    let grant = dep_keys(DepObject::ScopedGrant, &[bot]).unwrap();
    let candidate = dep_keys(DepObject::VerifiedCandidate(target), &[]).unwrap();
    let by_rule = dep_keys(DepObject::ExecuteStandingRule(rule), &[bot]).unwrap();
    let turn = dep_keys(DepObject::ContinueTurn, &[]).unwrap();
    let all = [grant, candidate, by_rule, turn];
    let deps = all.map(|k| issue_deps(&policy, &k).unwrap());
    let valid = |p: &PolicyEnvelope| -> Vec<bool> {
        all.iter()
            .zip(&deps)
            .map(|(k, d)| deps_valid(d, p, k))
            .collect()
    };
    assert_eq!(valid(&policy), [true; 4]);

    // 新建无关规则、修改无关 Bot：revision 变化，全部对象仍有效
    let mut p = policy.clone();
    p.create_rule(RuleId(2), b"new").unwrap();
    p.set_section(SectionKey::CapBot(other), b"other").unwrap();
    assert_ne!(p.revision(), policy.revision());
    assert_eq!(valid(&p), [true; 4]);

    let mut p = policy.clone();
    p.revoke_rule(rule).unwrap();
    assert_eq!(valid(&p), [true, true, false, true]);
    assert_eq!(p.create_rule(rule, b"predicate"), None);

    let mut p = policy.clone();
    p.set_section(SectionKey::Protected, b"main+dev").unwrap();
    assert_eq!(valid(&p), [false, false, false, true]);

    let mut p = policy.clone();
    p.set_section(SectionKey::CapBot(bot), b"less").unwrap();
    assert_eq!(valid(&p), [false, true, false, true]);

    let mut p = policy.clone();
    p.set_autonomy(AutonomySwitches {
        auto_continue: true,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(valid(&p), [true, true, true, false]);

    // 权限链是集合：顺序和重复不影响键；空链、超长链、缺节失败关闭
    let ab = dep_keys(DepObject::ScopedGrant, &[bot, other]);
    assert_eq!(ab, dep_keys(DepObject::ScopedGrant, &[other, bot, other]));
    assert_eq!(dep_keys(DepObject::ScopedGrant, &[]), None);
    assert_eq!(
        dep_keys(DepObject::ScopedGrant, &[bot; MAX_CAP_CHAIN + 1]),
        None
    );
    assert_eq!(deps_digest(&policy, &ab.unwrap()), None);
}

/// v2.2（T4.7、B35）：策略证明绑定用途、对象、仓库、输入摘要与当前策略。
#[test]
fn v22_policy_proof_bound_and_revalidated() {
    use ade_phase0_verify::deps::*;
    use ade_phase0_verify::evidence::*;
    use ade_phase0_verify::interruption::{OwnerFacts, TargetFacts};
    use ade_phase0_verify::policy::TrustLevel;

    let on = AutonomySwitches {
        auto_continue: true,
        auto_complete_noncode: true,
        auto_merge: false,
    };
    let mut policy = PolicyEnvelope::new(on);
    let binding = PolicyProofBinding {
        kind: PolicyDecisionKind::CompleteNonCode,
        subject: AttemptId(1),
        repo_instance_id: RepoInstanceId(1),
        input_digest: [1; 32],
    };
    let prove = |b: PolicyProofBinding, trust, p: &PolicyEnvelope| {
        PolicyDecisionProof::compute(b, trust, None, &[BotId(1)], p)
    };
    let trusted = TrustLevel::InternalDerived;

    let proof = prove(binding, trusted, &policy).unwrap();
    assert_eq!(proof.consume(&binding, &[], &policy), Ok(()));

    for wrong in [
        PolicyProofBinding {
            kind: PolicyDecisionKind::ContinueTurn,
            ..binding
        },
        PolicyProofBinding {
            subject: AttemptId(2),
            ..binding
        },
        PolicyProofBinding {
            repo_instance_id: RepoInstanceId(2),
            ..binding
        },
        PolicyProofBinding {
            input_digest: [2; 32],
            ..binding
        },
    ] {
        let proof = prove(binding, trusted, &policy).unwrap();
        assert_eq!(
            proof.consume(&wrong, &[], &policy),
            Err(PolicyProofError::BindingMismatch)
        );
    }

    // 污点、开关关闭、依赖键未定时都不签发
    let kind = |kind| PolicyProofBinding { kind, ..binding };
    for (b, trust, err) in [
        (
            binding,
            TrustLevel::UntrustedExternal,
            PolicyProofError::NotAuthorized,
        ),
        (
            kind(PolicyDecisionKind::EnqueueAutoMerge(TargetRef(1))),
            trusted,
            PolicyProofError::NotAuthorized,
        ),
        (
            kind(PolicyDecisionKind::ExecuteStandingRule(RuleId(1))),
            trusted,
            PolicyProofError::NotAuthorized,
        ),
        (
            kind(PolicyDecisionKind::DispatchApprovedPlan),
            trusted,
            PolicyProofError::DepsUnavailable,
        ),
    ] {
        assert_eq!(prove(b, trust, &policy).err(), Some(err));
    }

    // 归属者续接不依赖 auto_continue；非归属者被拒
    let off = PolicyEnvelope::new(AutonomySwitches::default());
    let resume = kind(PolicyDecisionKind::ResumeInterrupted(InterruptionId(1)));
    let mut owner = OwnerFacts {
        attempt_id: AttemptId(9),
        executing: true,
        delegation_gen: 1,
        caller_bot: BotId(1),
        is_root: true,
        work_item_id: WorkItemId(1),
        turn_from_human_message: false,
    };
    let target = TargetFacts {
        parent: Some(AttemptId(9)),
        delegation_gen: 1,
        work_terminal: false,
        dispatch_origin: None,
    };
    let try_resume = |o: &OwnerFacts| {
        PolicyDecisionProof::compute(resume, trusted, Some((o, &target)), &[], &off).is_ok()
    };
    assert!(try_resume(&owner));
    owner.delegation_gen = 2;
    assert!(!try_resume(&owner));

    // 签发后策略变化：消费失败
    let proof = prove(binding, trusted, &policy).unwrap();
    policy.set_autonomy(AutonomySwitches::default()).unwrap();
    assert_eq!(
        proof.consume(&binding, &[], &policy),
        Err(PolicyProofError::StaleDeps)
    );
}

/// v2.2（B54）：在场证据只能升级同一命令的裁决；放宽策略的入口核对载荷摘要。
#[test]
fn v22_presence_upgrade_requires_same_command() {
    use ade_phase0_verify::evidence::*;

    let digest = [3u8; 32];
    let decision = || {
        let raw = RawArbiterRequest {
            command_id: 5,
            command_kind: ArbiterCommandKind::AmendPolicy,
            command_digest: digest,
            repo_instance_id: RepoInstanceId(1),
            mount_generation: MountGeneration(1),
            expected_revision: 1,
            session_key_digest: [7; 32],
        };
        let state = ArbiterSessionState {
            repo_instance_id: RepoInstanceId(1),
            mount_generation: MountGeneration(1),
            current_revision: 1,
            session_key_digest: [7; 32],
            user: UserId(1),
        };
        AuthenticatedHumanDecision::<AmendPolicyCommand>::from_evidence(
            verify_channel_request(&raw, &state).unwrap(),
        )
    };
    let good = PresenceBinding {
        nonce: 1,
        command_digest: digest,
        user: UserId(1),
        repo_instance_id: RepoInstanceId(1),
        mount_generation: MountGeneration(1),
        policy_revision: 1,
    };
    let presence = |b: PresenceBinding| {
        PresenceChallenge::issue(b, 0)
            .unwrap()
            .verify(&b, PresenceProvider::LocalOsPresence, false, 1)
            .unwrap()
    };

    let present = decision().with_presence(presence(good)).unwrap();
    let audit = relax_policy(present, &digest).unwrap();
    assert_eq!((audit.command_id, audit.user), (5, UserId(1)));
    assert_eq!(audit.auth_method, AuthMethod::Presence);

    let present = decision().with_presence(presence(good)).unwrap();
    assert_eq!(relax_policy(present, &[4; 32]), None);

    for bad in [
        PresenceBinding {
            command_digest: [4; 32],
            ..good
        },
        PresenceBinding {
            user: UserId(2),
            ..good
        },
        PresenceBinding {
            repo_instance_id: RepoInstanceId(2),
            ..good
        },
        PresenceBinding {
            mount_generation: MountGeneration(2),
            ..good
        },
    ] {
        assert_eq!(
            decision().with_presence(presence(bad)).err(),
            Some(PresenceError::WrongCommand)
        );
    }
}

proptest! {
    #[test]
    fn prop_action_manifest_no_concat_ambiguity(
        a in "[a-z0-9]{0,8}",
        b in "[a-z0-9]{0,8}",
        c in "[a-z0-9]{0,8}",
    ) {
        prop_assume!(!a.is_empty() && !b.is_empty());
        let mk = |argv: Vec<String>| ActionManifest {
            request_id: RequestId(1),
            attempt_id: AttemptId(1),
            attempt_epoch: AttemptEpoch(1),
            lease_generation: 1,
            exe_digest: [0u8; 32],
            argv,
            cwd_rel: c.clone(),
            env_hash: [0u8; 32],
            tree_oid: "t".into(),
            target_resource: "r".into(),
            expected_old: None,
            policy_revision: 1,
        };
        let d1 = mk(vec![format!("{a}{b}")]).canonical_digest();
        let d2 = mk(vec![a, b]).canonical_digest();
        prop_assert_ne!(d1, d2);
    }

    #[test]
    fn prop_projector_prefix_and_dedup_equivalence(vals in prop::collection::vec(prop::option::of(0u64..1000), 1..25)) {
        let log: Vec<(u64, Option<u64>)> = vals
            .into_iter()
            .enumerate()
            .map(|(i, v)| ((i + 1) as u64, v))
            .collect();
        let full = SumProjector::fold_prefix(&log).snapshot();

        let mut inc = SumProjector::new();
        for (seq, val) in &log {
            let b = DeltaBatch {
                projector_version: SumProjector::PROJECTOR_VERSION,
                from_cursor_exclusive: seq - 1,
                to_cursor_inclusive: *seq,
                delta: *val,
            };
            assert!(inc.apply_batch(&b, &log));
            // 重复投递同一批次必须幂等
            assert!(inc.apply_batch(&b, &log));
        }
        prop_assert_eq!(inc.snapshot(), full.clone());

        // 模拟缺口：直接投递末条触发快照回补
        let mut gap = SumProjector::new();
        let last = log.last().unwrap();
        let b_last = DeltaBatch {
            projector_version: SumProjector::PROJECTOR_VERSION,
            from_cursor_exclusive: last.0 - 1,
            to_cursor_inclusive: last.0,
            delta: last.1,
        };
        let _ = gap.apply_batch(&b_last, &log);
        prop_assert_eq!(gap.snapshot(), full);
    }
}
