use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AttemptId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AttemptEpoch(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RequestId(pub u64);

/// 独立能力原子幂集格（仅表示已规范化、相互独立的能力原子）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapSet(pub u64);

impl CapSet {
    pub const BOTTOM: Self = Self(0);
    pub const TOP: Self = Self(u64::MAX);

    pub fn le(self, other: Self) -> bool {
        (self.0 & !other.0) == 0
    }

    pub fn meet(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub fn join(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn ratchet(self, limit: Self) -> Self {
        self.meet(limit)
    }

    pub fn effective_child(local: Self, parent_eff: Self, resource_bound: Self) -> Self {
        local.meet(parent_eff).meet(resource_bound)
    }

    /// v2.1（E3 / F07）：专精 Bot 有效权限。4 个操作数全部参与求交；禁止用 TOP 代替 resource_bound。
    pub fn effective_specialist(
        requested: Self,
        settings_floor: Self,
        creator_eff: Self,
        resource_bound: Self,
    ) -> Self {
        requested
            .meet(settings_floor)
            .meet(creator_eff)
            .meet(resource_bound)
    }
}

/// v2.1（E6 / F13）：4 元全序信任级别；派生顺序即信任顺序（`UntrustedExternal` 最低）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TrustLevel {
    UntrustedExternal,
    InternalDerived,
    HumanAuthored,
    TrustedKernel,
}

impl TrustLevel {
    pub const ALL: [TrustLevel; 4] = [
        TrustLevel::UntrustedExternal,
        TrustLevel::InternalDerived,
        TrustLevel::HumanAuthored,
        TrustLevel::TrustedKernel,
    ];

    /// 两个信任级别取较低者。
    pub fn meet(self, other: Self) -> Self {
        if self <= other {
            self
        } else {
            other
        }
    }

    /// 工单 `creation_trust` = 声明信任与全部上游 `creation_trust` 的最小值。
    pub fn fold_creation(declared: Self, upstream: &[Self]) -> Self {
        let mut acc = declared;
        for u in upstream {
            acc = acc.meet(*u);
        }
        acc
    }

    /// `ExecutionTrust = UntrustedExternal` 时 `AutoAllow` 恒为假；其余情况由策略决定。
    pub fn auto_allow(self, policy_allows: bool) -> bool {
        self != TrustLevel::UntrustedExternal && policy_allows
    }
}

/// v2.1（E3 / F08）：沙箱档位；派生顺序即隔离强度顺序（`ContainerOrRemote` 最强）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SandboxTier {
    LocalTrusted,
    NativeLightweight,
    ContainerOrRemote,
}

impl SandboxTier {
    pub const ALL: [SandboxTier; 3] = [
        SandboxTier::LocalTrusted,
        SandboxTier::NativeLightweight,
        SandboxTier::ContainerOrRemote,
    ];

    /// 两个档位取隔离更强者。
    pub fn join(self, other: Self) -> Self {
        if self >= other {
            self
        } else {
            other
        }
    }

    /// 专精 Bot 档位 = 创建者档位、设置默认档位、请求档位三者的最大值。
    pub fn specialist_tier(creator: Self, settings_default: Self, requested: Self) -> Self {
        creator.join(settings_default).join(requested)
    }
}

/// 带域分隔与长度前缀的规范化动作清单（防止字段拼接碰撞）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionManifest {
    pub request_id: RequestId,
    pub attempt_id: AttemptId,
    pub attempt_epoch: AttemptEpoch,
    pub lease_generation: u64,
    pub exe_digest: [u8; 32],
    pub argv: Vec<String>,
    pub cwd_rel: String,
    pub env_hash: [u8; 32],
    pub tree_oid: String,
    pub target_resource: String,
    pub expected_old: Option<String>,
    pub policy_revision: u64,
}

impl ActionManifest {
    pub fn canonical_digest(&self) -> [u8; 32] {
        fn put_bytes(h: &mut Sha256, b: &[u8]) {
            h.update((b.len() as u64).to_be_bytes());
            h.update(b);
        }
        fn put_str(h: &mut Sha256, s: &str) {
            put_bytes(h, s.as_bytes());
        }

        let mut h = Sha256::new();
        h.update(b"ADE-ACTION-MANIFEST-V2\0");
        h.update(self.request_id.0.to_be_bytes());
        h.update(self.attempt_id.0.to_be_bytes());
        h.update(self.attempt_epoch.0.to_be_bytes());
        h.update(self.lease_generation.to_be_bytes());
        h.update(self.exe_digest);
        h.update((self.argv.len() as u64).to_be_bytes());
        for arg in &self.argv {
            put_str(&mut h, arg);
        }
        put_str(&mut h, &self.cwd_rel);
        h.update(self.env_hash);
        put_str(&mut h, &self.tree_oid);
        put_str(&mut h, &self.target_resource);
        match &self.expected_old {
            Some(old) => {
                h.update([1u8]);
                put_str(&mut h, old);
            }
            None => h.update([0u8]),
        }
        h.update(self.policy_revision.to_be_bytes());
        h.finalize().into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionClass {
    TicketWriteback,
    NonProtectedBranchPush,
    ProtectedBranchPush,
    PolicyRelax,
    ProtectedPathWrite,
    CredentialOrSandboxWeaken,
    DestructiveDelete,
    UnknownExternalWrite,
}

impl ActionClass {
    pub fn is_scoped_grant_allowed(self) -> bool {
        matches!(
            self,
            ActionClass::TicketWriteback | ActionClass::NonProtectedBranchPush
        )
    }

    pub fn required_cap(self) -> CapSet {
        match self {
            ActionClass::TicketWriteback => CapSet(1 << 0),
            ActionClass::NonProtectedBranchPush => CapSet(1 << 1),
            _ => CapSet(1 << 2),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PolicyError {
    ForbiddenForScopedGrant,
    EffectiveCapDenied,
    GrantExhaustedOrExpired,
    PolicyRevisionMismatch,
    TokenBindingMismatch,
    TokenExpired,
}

/// Phase 1 原生限域授权（硬编码禁止覆盖高危类别，且扣减时强制校验实时有效权限）
pub struct ScopedGrant {
    pub grant_id: u64,
    pub allowed_class: ActionClass,
    pub remaining_uses: u32,
    pub expires_at_ms: u64,
    pub policy_revision: u64,
}

impl ScopedGrant {
    pub fn try_deduct(
        &mut self,
        requested_class: ActionClass,
        effective_cap: CapSet,
        policy_revision: u64,
        now_ms: u64,
    ) -> Result<u64, PolicyError> {
        if !requested_class.is_scoped_grant_allowed() || requested_class != self.allowed_class {
            return Err(PolicyError::ForbiddenForScopedGrant);
        }
        if !requested_class.required_cap().le(effective_cap) {
            return Err(PolicyError::EffectiveCapDenied);
        }
        if policy_revision != self.policy_revision {
            return Err(PolicyError::PolicyRevisionMismatch);
        }
        if self.remaining_uses == 0 || now_ms >= self.expires_at_ms {
            return Err(PolicyError::GrantExhaustedOrExpired);
        }
        self.remaining_uses -= 1;
        Ok(self.grant_id)
    }
}

/// 私有字段 + 无 Clone / Copy / Deserialize；仅 arbiter 模块可签发
#[must_use = "ApprovalToken 必须按值消费以建立 EffectIntent"]
pub struct ApprovalToken {
    token_id: u64,
    attempt_id: AttemptId,
    attempt_epoch: AttemptEpoch,
    request_id: RequestId,
    manifest_digest: [u8; 32],
    fence: u64,
    policy_revision: u64,
    expires_at_ms: u64,
    _private: (),
}

pub mod arbiter {
    use super::*;
    use crate::evidence::ApproveCommand;
    pub use crate::evidence::AuthenticatedHumanDecision;

    /// 令牌的唯一签发入口（v2.2 B34）。裁决按值消费，因此 1 份裁决至多铸造 1 枚令牌。
    /// `Approve` 命令的载荷摘要必须等于该 manifest 的规范化摘要。
    pub fn mint_token(
        decision: AuthenticatedHumanDecision<ApproveCommand>,
        token_id: u64,
        manifest: &ActionManifest,
        expires_at_ms: u64,
    ) -> Result<ApprovalToken, PolicyError> {
        let manifest_digest = manifest.canonical_digest();
        if *decision.command_digest() != manifest_digest {
            return Err(PolicyError::TokenBindingMismatch);
        }
        Ok(ApprovalToken {
            token_id,
            attempt_id: manifest.attempt_id,
            attempt_epoch: manifest.attempt_epoch,
            request_id: manifest.request_id,
            manifest_digest,
            fence: manifest.lease_generation,
            policy_revision: manifest.policy_revision,
            expires_at_ms,
            _private: (),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ConsumedTokenReceipt {
    pub token_id: u64,
    pub request_id: RequestId,
    pub manifest_digest: [u8; 32],
}

impl ApprovalToken {
    /// 按值 Move 消费；必须对照实际待执行 ActionManifest 与可信时间
    pub fn consume(
        self,
        actual_manifest: &ActionManifest,
        now_ms: u64,
    ) -> Result<ConsumedTokenReceipt, PolicyError> {
        let actual_digest = actual_manifest.canonical_digest();
        if self.attempt_id != actual_manifest.attempt_id
            || self.attempt_epoch != actual_manifest.attempt_epoch
            || self.request_id != actual_manifest.request_id
            || self.manifest_digest != actual_digest
            || self.fence != actual_manifest.lease_generation
            || self.policy_revision != actual_manifest.policy_revision
        {
            return Err(PolicyError::TokenBindingMismatch);
        }
        if now_ms >= self.expires_at_ms {
            return Err(PolicyError::TokenExpired);
        }
        Ok(ConsumedTokenReceipt {
            token_id: self.token_id,
            request_id: self.request_id,
            manifest_digest: actual_digest,
        })
    }
}

/// 外部工单回写四态幂等语义
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogicalWriteback {
    pub provider: String,
    pub external_id: String,
    pub operation_id: String,
    pub payload_digest: [u8; 32],
    pub expected_remote_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WritebackOutcome {
    Applied { new_revision: u64 },
    AlreadyApplied { revision: u64 },
    Conflict { actual_revision: u64 },
    Unknown,
    DigestMismatchRejected,
}

#[derive(Default)]
pub struct MockIdempotentRemote {
    pub revision: u64,
    pub seen_ops: std::collections::BTreeMap<String, ([u8; 32], u64)>,
}

impl MockIdempotentRemote {
    pub fn push(&mut self, op: &LogicalWriteback) -> WritebackOutcome {
        if let Some((prev_digest, prev_rev)) = self.seen_ops.get(&op.operation_id) {
            if prev_digest == &op.payload_digest {
                return WritebackOutcome::AlreadyApplied { revision: *prev_rev };
            } else {
                return WritebackOutcome::DigestMismatchRejected;
            }
        }
        if self.revision != op.expected_remote_revision {
            return WritebackOutcome::Conflict {
                actual_revision: self.revision,
            };
        }
        self.revision += 1;
        self.seen_ops
            .insert(op.operation_id.clone(), (op.payload_digest, self.revision));
        WritebackOutcome::Applied {
            new_revision: self.revision,
        }
    }
}
