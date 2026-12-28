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

    let decision = AuthenticatedHumanDecision::from_verified_ipc("user:alice".into());
    let tok_bad = mint_token(&decision, 1, &m, 1000);
    assert_eq!(
        tok_bad.consume(&tampered, 500),
        Err(PolicyError::TokenBindingMismatch)
    );

    let tok_exp = mint_token(&decision, 2, &m, 1000);
    assert_eq!(tok_exp.consume(&m, 1000), Err(PolicyError::TokenExpired));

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
