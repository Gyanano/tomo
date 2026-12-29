//! v2.2 授权档位纯判定模型（`docs/ade-spec.md` 域 5 B26、B31；T4.8 a、b、e；§6.2 B53）。

use crate::policy::{SandboxTier, TrustLevel};

/// 受控操作类。K9 没有任何可批准档位；K6~K9 在 `RuleActionClass` 里没有对应变体。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ActionClass {
    K1a,
    K1b,
    K1c,
    K2,
    K3,
    K4,
    K5,
    K6,
    K7,
    K8,
    K9,
}

impl ActionClass {
    pub const ALL: [ActionClass; 11] = [
        ActionClass::K1a,
        ActionClass::K1b,
        ActionClass::K1c,
        ActionClass::K2,
        ActionClass::K3,
        ActionClass::K4,
        ActionClass::K5,
        ActionClass::K6,
        ActionClass::K7,
        ActionClass::K8,
        ActionClass::K9,
    ];

    const fn bit(self) -> u16 {
        1 << (self as u16)
    }

    /// 档位矩阵 `Row(K)`，取卡片视角：K4、K5 的 `Always` 仅规则页提供，所以这里不含它。
    pub fn row(self) -> TierSet {
        match self {
            ActionClass::K1a
            | ActionClass::K1b
            | ActionClass::K1c
            | ActionClass::K2
            | ActionClass::K3 => TierSet::ALL,
            ActionClass::K4 | ActionClass::K5 => TierSet::ONCE_SESSION,
            ActionClass::K6 | ActionClass::K7 | ActionClass::K8 => TierSet::ONCE,
            ActionClass::K9 => TierSet::EMPTY,
        }
    }
}

/// 规则可表达的类。封闭枚举；K6~K9 不可构造。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RuleActionClass {
    K1a,
    K1b,
    K1c,
    K2,
    K3,
    K4,
    K5,
}

impl RuleActionClass {
    /// `HardProhibited`（K6~K9）返回 `None`。
    pub fn from_action(class: ActionClass) -> Option<Self> {
        match class {
            ActionClass::K1a => Some(Self::K1a),
            ActionClass::K1b => Some(Self::K1b),
            ActionClass::K1c => Some(Self::K1c),
            ActionClass::K2 => Some(Self::K2),
            ActionClass::K3 => Some(Self::K3),
            ActionClass::K4 => Some(Self::K4),
            ActionClass::K5 => Some(Self::K5),
            ActionClass::K6 | ActionClass::K7 | ActionClass::K8 | ActionClass::K9 => None,
        }
    }
}

/// `Classes(m)`：1 个动作可以同时属于多个类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActionClassSet(u16);

impl ActionClassSet {
    pub const EMPTY: Self = Self(0);
    const UNIVERSE: u16 = (1 << 11) - 1;

    /// 含未知位时返回 `None`。
    pub fn from_bits(bits: u16) -> Option<Self> {
        if bits & !Self::UNIVERSE == 0 {
            Some(Self(bits))
        } else {
            None
        }
    }

    pub fn of(classes: &[ActionClass]) -> Self {
        let mut bits = 0;
        for c in classes {
            bits |= c.bit();
        }
        Self(bits)
    }

    pub fn contains(self, class: ActionClass) -> bool {
        self.0 & class.bit() != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn is_subset(self, other: Self) -> bool {
        self.0 & !other.0 == 0
    }

    /// {K1a, K1b, K2, K3}：污点尝试可用 `Session` 的类。
    pub const TAINT_SESSION: Self = Self(
        ActionClass::K1a.bit()
            | ActionClass::K1b.bit()
            | ActionClass::K2.bit()
            | ActionClass::K3.bit(),
    );

    /// {K1a, K1b, K1c, K2, K3, K4, K5}：`ScopedGrant` 与规则可覆盖的类。
    pub const GRANTABLE: Self = Self(
        Self::TAINT_SESSION.0
            | ActionClass::K1c.bit()
            | ActionClass::K4.bit()
            | ActionClass::K5.bit(),
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ApprovalTier {
    Once,
    Session,
    Always,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TierSet(u8);

impl TierSet {
    pub const EMPTY: Self = Self(0);
    pub const ONCE: Self = Self(1);
    pub const ONCE_SESSION: Self = Self(1 | 2);
    pub const ALL: Self = Self(1 | 2 | 4);

    const fn bit(tier: ApprovalTier) -> u8 {
        1 << (tier as u8)
    }

    pub fn contains(self, tier: ApprovalTier) -> bool {
        self.0 & Self::bit(tier) != 0
    }

    pub fn intersect(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub fn without(self, tier: ApprovalTier) -> Self {
        Self(self.0 & !Self::bit(tier))
    }

    pub fn is_subset(self, other: Self) -> bool {
        self.0 & !other.0 == 0
    }
}

/// 驱动上报的档位标签和 4 个强制能力位。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IsolationCapabilities {
    pub tier: SandboxTier,
    pub network_denied: bool,
    pub workspace_only_write: bool,
    pub git_dir_readonly: bool,
    pub bot_home_readonly: bool,
}

impl IsolationCapabilities {
    /// Tier ≥ 1 且 4 个强制能力位全为真。
    pub fn enforced_isolation(&self) -> bool {
        self.tier >= SandboxTier::NativeLightweight
            && self.network_denied
            && self.workspace_only_write
            && self.git_dir_readonly
            && self.bot_home_readonly
    }

    /// 按能力位降级后的档位。4 个能力位不全为真时按 Tier 0 处理
    /// （规约文末「未定：档位的最小能力集合」补齐之前的规则）。
    pub fn effective_tier(&self) -> SandboxTier {
        if self.enforced_isolation() {
            self.tier
        } else {
            SandboxTier::LocalTrusted
        }
    }
}

/// Shell 类动作的可执行身份事实。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShellIdentity {
    pub has_exe_digest: bool,
    pub entry_closure_nonempty: bool,
    pub is_batch_script: bool,
    pub shim_chain_empty: bool,
}

impl ShellIdentity {
    pub fn supports_always(&self) -> bool {
        self.has_exe_digest
            && self.entry_closure_nonempty
            && !self.is_batch_script
            && self.shim_chain_empty
    }
}

pub const MAX_ACTIVE_RULES: u32 = 50;

/// 该仓库当前未撤销的规则条数。卡片规则固定 `bots = One`，所以不看 `AllBots` 上限。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuleCapacity {
    pub active_rules: u32,
}

impl RuleCapacity {
    pub fn has_room(self) -> bool {
        self.active_rules < MAX_ACTIVE_RULES
    }
}

/// `OfferedTiers(s, m)`。空类集合表示分类失败，返回空档位集合（失败关闭）。
pub fn offered_tiers(
    classes: ActionClassSet,
    protected_hit: bool,
    trust: TrustLevel,
    isolation: &IsolationCapabilities,
    shell_identity: Option<&ShellIdentity>,
    capacity: RuleCapacity,
) -> TierSet {
    if classes.is_empty() {
        return TierSet::EMPTY;
    }
    let mut tiers = TierSet::ALL;
    for class in ActionClass::ALL {
        if classes.contains(class) {
            tiers = tiers.intersect(class.row());
        }
    }
    if protected_hit {
        tiers = tiers.intersect(TierSet::ONCE);
    }
    if trust == TrustLevel::UntrustedExternal {
        tiers = tiers.without(ApprovalTier::Always);
        if !(classes.is_subset(ActionClassSet::TAINT_SESSION) && isolation.enforced_isolation()) {
            tiers = tiers.without(ApprovalTier::Session);
        }
    }
    // K1b、K2 按定义是命令；缺少身份时不提供 Always。
    let shell_ok = match shell_identity {
        Some(identity) => identity.supports_always(),
        None => !classes.contains(ActionClass::K1b) && !classes.contains(ActionClass::K2),
    };
    if !shell_ok || !capacity.has_room() {
        tiers = tiers.without(ApprovalTier::Always);
    }
    tiers
}

/// 卡片 `Always` 是否因类或隔离条件必须有在场证明（矩阵 K1c 行、规则 5、`PresenceFree` 的隔离项）。
/// 返回 `false` 不等于免在场：`PresenceFree` 还有快照可恢复、无更宽同谓词规则等条件，不在本模型内。
pub fn card_always_requires_presence(
    classes: ActionClassSet,
    isolation: &IsolationCapabilities,
) -> bool {
    !classes.is_subset(ActionClassSet::TAINT_SESSION)
        || isolation.effective_tier() == SandboxTier::LocalTrusted
}

pub const SESSION_MAX_USES: u32 = 50;
pub const TAINT_SESSION_MAX_USES: u32 = 10;
pub const SESSION_MAX_TTL_MS: u64 = 24 * 60 * 60 * 1000;
pub const TAINT_SESSION_MAX_TTL_MS: u64 = 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionError {
    ClassNotGrantable,
    UsesOutOfRange,
    TtlOutOfRange,
    ClockOverflow,
    ClassMismatch,
    ProtectedHit,
    TaintNotCovered,
    Expired,
    Exhausted,
}

/// 扣减时的实时事实。隔离能力在扣减时求值，不在签发时求值。
#[derive(Clone, Copy, Debug)]
pub struct DeductContext {
    pub classes: ActionClassSet,
    pub protected_hit: bool,
    pub trust: TrustLevel,
    pub isolation: IsolationCapabilities,
    pub now_ms: u64,
}

/// `Session` 档的次数、期限、污点模型。工单作用域、挂载代际、`policy_deps` 由其他模型检验。
#[derive(Debug, PartialEq, Eq)]
pub struct SessionGrant {
    classes: ActionClassSet,
    remaining_uses: u32,
    expires_at_ms: u64,
    taint_ack: bool,
}

impl SessionGrant {
    pub fn issue(
        classes: ActionClassSet,
        uses: u32,
        ttl_ms: u64,
        now_ms: u64,
        taint_ack: bool,
    ) -> Result<Self, SessionError> {
        let (allowed, max_uses, max_ttl) = if taint_ack {
            (
                ActionClassSet::TAINT_SESSION,
                TAINT_SESSION_MAX_USES,
                TAINT_SESSION_MAX_TTL_MS,
            )
        } else {
            (
                ActionClassSet::GRANTABLE,
                SESSION_MAX_USES,
                SESSION_MAX_TTL_MS,
            )
        };
        if classes.is_empty() || !classes.is_subset(allowed) {
            return Err(SessionError::ClassNotGrantable);
        }
        if uses == 0 || uses > max_uses {
            return Err(SessionError::UsesOutOfRange);
        }
        if ttl_ms > max_ttl {
            return Err(SessionError::TtlOutOfRange);
        }
        let expires_at_ms = now_ms
            .checked_add(ttl_ms)
            .ok_or(SessionError::ClockOverflow)?;
        Ok(Self {
            classes,
            remaining_uses: uses,
            expires_at_ms,
            taint_ack,
        })
    }

    pub fn remaining_uses(&self) -> u32 {
        self.remaining_uses
    }

    pub fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }

    /// 任一守卫失败时，剩余次数不变。
    pub fn try_deduct(&mut self, ctx: &DeductContext) -> Result<(), SessionError> {
        if ctx.classes != self.classes {
            return Err(SessionError::ClassMismatch);
        }
        if ctx.protected_hit {
            return Err(SessionError::ProtectedHit);
        }
        let taint_covered = self.taint_ack
            && ctx.classes.is_subset(ActionClassSet::TAINT_SESSION)
            && ctx.isolation.enforced_isolation();
        if ctx.trust < TrustLevel::InternalDerived && !taint_covered {
            return Err(SessionError::TaintNotCovered);
        }
        if ctx.now_ms >= self.expires_at_ms {
            return Err(SessionError::Expired);
        }
        self.remaining_uses = self
            .remaining_uses
            .checked_sub(1)
            .ok_or(SessionError::Exhausted)?;
        Ok(())
    }
}
