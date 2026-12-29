//! v2.2 私有证明类型（`docs/ade-spec.md` 域 5 B34、B35，§6.3 B54；T4.7）。
//!
//! 3 个证明类型的字段全部私有，没有 `Clone`、`Copy`、`Deserialize`，按值消费。
//! 命令种类放在类型参数里，因此跨命令使用是编译错误。

use std::marker::PhantomData;

use crate::deps::{
    dep_keys, deps_valid, issue_deps, BotId, DepObject, PolicyDeps, PolicyEnvelope, RuleId,
    TargetRef,
};
use crate::interruption::{owns, OwnerFacts, TargetFacts};
use crate::policy::{AttemptId, TrustLevel};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UserId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RepoInstanceId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MountGeneration(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InterruptionId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AuthMethod {
    ChannelSession,
    Presence,
}

// ==================== 命令种类 ====================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArbiterCommandKind {
    Approve,
    AmendPolicy,
    ResumeInterrupted,
}

mod sealed {
    pub trait Sealed {}
}

/// 封闭：模块外不能新增命令种类。
pub trait ArbiterCommand: sealed::Sealed {
    const KIND: ArbiterCommandKind;
}

#[derive(Debug)]
pub enum ApproveCommand {}
#[derive(Debug)]
pub enum AmendPolicyCommand {}
#[derive(Debug)]
pub enum ResumeCommand {}

impl sealed::Sealed for ApproveCommand {}
impl sealed::Sealed for AmendPolicyCommand {}
impl sealed::Sealed for ResumeCommand {}
impl ArbiterCommand for ApproveCommand {
    const KIND: ArbiterCommandKind = ArbiterCommandKind::Approve;
}
impl ArbiterCommand for AmendPolicyCommand {
    const KIND: ArbiterCommandKind = ArbiterCommandKind::AmendPolicy;
}
impl ArbiterCommand for ResumeCommand {
    const KIND: ArbiterCommandKind = ArbiterCommandKind::ResumeInterrupted;
}

// ==================== 通道证据 ====================

/// 内核提供的原始校验输入。它本身不是证据。
#[derive(Clone, Copy, Debug)]
pub struct RawArbiterRequest {
    pub command_id: u64,
    pub command_kind: ArbiterCommandKind,
    pub command_digest: [u8; 32],
    pub repo_instance_id: RepoInstanceId,
    pub mount_generation: MountGeneration,
    pub expected_revision: u64,
    pub session_key_digest: [u8; 32],
}

/// 内核侧权威状态。`user` 来自会话记录，请求体不能自报人名。
#[derive(Clone, Copy, Debug)]
pub struct ArbiterSessionState {
    pub repo_instance_id: RepoInstanceId,
    pub mount_generation: MountGeneration,
    pub current_revision: u64,
    pub session_key_digest: [u8; 32],
    pub user: UserId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelError {
    RepoInstanceMismatch,
    StaleMountGeneration,
    StaleRevision,
    Unauthenticated,
    CommandKindMismatch,
}

#[must_use = "通道证据必须按值消费"]
#[derive(Debug)]
pub struct ArbiterChannelEvidence<C: ArbiterCommand> {
    command_id: u64,
    command_digest: [u8; 32],
    user: UserId,
    repo_instance_id: RepoInstanceId,
    mount_generation: MountGeneration,
    _command: PhantomData<C>,
}

/// 唯一构造函数：F14 的 4 层绑定和命令种类全部通过后才产出证据。
/// 持久化 `command_id` 去重由内核事务负责，不在本模型内。
pub fn verify_channel_request<C: ArbiterCommand>(
    raw: &RawArbiterRequest,
    state: &ArbiterSessionState,
) -> Result<ArbiterChannelEvidence<C>, ChannelError> {
    if raw.repo_instance_id != state.repo_instance_id {
        return Err(ChannelError::RepoInstanceMismatch);
    }
    if raw.mount_generation != state.mount_generation {
        return Err(ChannelError::StaleMountGeneration);
    }
    if raw.expected_revision != state.current_revision {
        return Err(ChannelError::StaleRevision);
    }
    if raw.session_key_digest != state.session_key_digest {
        return Err(ChannelError::Unauthenticated);
    }
    if raw.command_kind != C::KIND {
        return Err(ChannelError::CommandKindMismatch);
    }
    Ok(ArbiterChannelEvidence {
        command_id: raw.command_id,
        command_digest: raw.command_digest,
        user: state.user,
        repo_instance_id: state.repo_instance_id,
        mount_generation: state.mount_generation,
        _command: PhantomData,
    })
}

// ==================== 在场证据 ====================

pub const PRESENCE_TTL_MS: u64 = 120_000;

/// 挑战绑定的 6 个字段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresenceBinding {
    pub nonce: u128,
    pub command_digest: [u8; 32],
    pub user: UserId,
    pub repo_instance_id: RepoInstanceId,
    pub mount_generation: MountGeneration,
    pub policy_revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresenceProvider {
    LocalOsPresence,
    /// 预留：本阶段恒被拒。
    PairedDevicePresence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresenceError {
    ClockOverflow,
    Expired,
    AlreadyUsed,
    BindingMismatch,
    CachedResult,
    UnsupportedProvider,
    WrongCommand,
}

/// 只存内存的一次性挑战。
#[derive(Debug)]
pub struct PresenceChallenge {
    binding: PresenceBinding,
    expires_at_ms: u64,
    used: bool,
}

#[must_use = "在场证据必须按值消费"]
#[derive(Debug)]
pub struct PresenceEvidence {
    binding: PresenceBinding,
    _priv: (),
}

impl PresenceChallenge {
    pub fn issue(binding: PresenceBinding, now_ms: u64) -> Result<Self, PresenceError> {
        Ok(Self {
            binding,
            expires_at_ms: now_ms
                .checked_add(PRESENCE_TTL_MS)
                .ok_or(PresenceError::ClockOverflow)?,
            used: false,
        })
    }

    /// `PresenceEvidence` 的唯一构造函数。`current` 取自当前命令和内核状态。
    pub fn verify(
        &mut self,
        current: &PresenceBinding,
        provider: PresenceProvider,
        cached: bool,
        now_ms: u64,
    ) -> Result<PresenceEvidence, PresenceError> {
        if now_ms >= self.expires_at_ms {
            return Err(PresenceError::Expired);
        }
        if self.used {
            return Err(PresenceError::AlreadyUsed);
        }
        if self.binding != *current {
            return Err(PresenceError::BindingMismatch);
        }
        if cached {
            return Err(PresenceError::CachedResult);
        }
        if provider != PresenceProvider::LocalOsPresence {
            return Err(PresenceError::UnsupportedProvider);
        }
        self.used = true;
        Ok(PresenceEvidence {
            binding: self.binding,
            _priv: (),
        })
    }
}

// ==================== 人类裁决 ====================

/// 只能由通道证据构造。没有接收字符串的入口。
#[must_use = "人类裁决必须按值消费"]
#[derive(Debug)]
pub struct AuthenticatedHumanDecision<C: ArbiterCommand> {
    evidence: ArbiterChannelEvidence<C>,
}

impl<C: ArbiterCommand> AuthenticatedHumanDecision<C> {
    pub fn from_evidence(evidence: ArbiterChannelEvidence<C>) -> Self {
        Self { evidence }
    }

    pub fn command_id(&self) -> u64 {
        self.evidence.command_id
    }

    pub fn user(&self) -> UserId {
        self.evidence.user
    }

    pub fn command_digest(&self) -> &[u8; 32] {
        &self.evidence.command_digest
    }

    /// 升级为在场裁决。在场证据必须属于同一命令载荷、用户、仓库和挂载代际。
    pub fn with_presence(
        self,
        presence: PresenceEvidence,
    ) -> Result<PresentHumanDecision<C>, PresenceError> {
        let e = &self.evidence;
        let p = &presence.binding;
        if p.command_digest != e.command_digest
            || p.user != e.user
            || p.repo_instance_id != e.repo_instance_id
            || p.mount_generation != e.mount_generation
        {
            return Err(PresenceError::WrongCommand);
        }
        Ok(PresentHumanDecision { decision: self })
    }
}

/// `auth_method = Presence` 由类型保证。
#[must_use = "在场裁决必须按值消费"]
#[derive(Debug)]
pub struct PresentHumanDecision<C: ArbiterCommand> {
    decision: AuthenticatedHumanDecision<C>,
}

/// 授权事务落盘的审计字段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HumanAudit {
    pub command_id: u64,
    pub user: UserId,
    pub auth_method: AuthMethod,
}

/// 放宽型 `AmendPolicy` 的入口：只接受该命令种类的在场裁决。
pub fn relax_policy(
    decision: PresentHumanDecision<AmendPolicyCommand>,
    amendment_digest: &[u8; 32],
) -> Option<HumanAudit> {
    let d = decision.decision;
    if d.command_digest() != amendment_digest {
        return None;
    }
    Some(HumanAudit {
        command_id: d.command_id(),
        user: d.user(),
        auth_method: AuthMethod::Presence,
    })
}

// ==================== 策略证明 ====================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyDecisionKind {
    ContinueTurn,
    CompleteNonCode,
    EnqueueAutoMerge(TargetRef),
    ExecuteStandingRule(RuleId),
    DispatchApprovedPlan,
    ResumeInterrupted(InterruptionId),
}

impl PolicyDecisionKind {
    fn dep_object(self) -> DepObject {
        match self {
            Self::ContinueTurn => DepObject::ContinueTurn,
            Self::CompleteNonCode => DepObject::CompleteNonCode,
            Self::EnqueueAutoMerge(target) => DepObject::EnqueueAutoMerge(target),
            Self::ExecuteStandingRule(rule) => DepObject::ExecuteStandingRule(rule),
            Self::DispatchApprovedPlan => DepObject::DispatchApprovedPlan,
            Self::ResumeInterrupted(_) => DepObject::ResumeInterrupted,
        }
    }
}

/// 证明绑定的用途、对象和输入摘要。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PolicyProofBinding {
    pub kind: PolicyDecisionKind,
    pub subject: AttemptId,
    pub repo_instance_id: RepoInstanceId,
    pub input_digest: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyProofError {
    /// 策略、信任或归属不允许该自主动作。
    NotAuthorized,
    /// 依赖键未定义，或依赖节缺失。
    DepsUnavailable,
    BindingMismatch,
    StaleDeps,
}

#[must_use = "策略证明必须按值消费"]
#[derive(Debug)]
pub struct PolicyDecisionProof {
    binding: PolicyProofBinding,
    policy_deps: PolicyDeps,
    _priv: (),
}

impl PolicyDecisionProof {
    /// 唯一构造函数。授权结论由当前策略和 DAG 事实算出，调用方不能自报。
    /// 只建模策略开关、规则状态、信任和归属；谓词匹配、预算与退避由各自的守卫检验。
    pub fn compute(
        binding: PolicyProofBinding,
        trust: TrustLevel,
        ownership: Option<(&OwnerFacts, &TargetFacts)>,
        cap_chain: &[BotId],
        policy: &PolicyEnvelope,
    ) -> Result<Self, PolicyProofError> {
        let trusted = trust >= TrustLevel::InternalDerived;
        let switches = policy.autonomy();
        let authorized = match binding.kind {
            PolicyDecisionKind::ContinueTurn => trusted && switches.auto_continue,
            PolicyDecisionKind::CompleteNonCode => trusted && switches.auto_complete_noncode,
            PolicyDecisionKind::EnqueueAutoMerge(_) => trusted && switches.auto_merge,
            PolicyDecisionKind::ExecuteStandingRule(rule) => trusted && policy.rule_active(rule),
            // 依赖键未定，不能签发可存续的证明。
            PolicyDecisionKind::DispatchApprovedPlan => {
                return Err(PolicyProofError::DepsUnavailable)
            }
            PolicyDecisionKind::ResumeInterrupted(_) => {
                ownership.is_some_and(|(owner, target)| owns(owner, target))
                    || (trusted && switches.auto_continue)
            }
        };
        if !authorized {
            return Err(PolicyProofError::NotAuthorized);
        }
        let keys = dep_keys(binding.kind.dep_object(), cap_chain)
            .ok_or(PolicyProofError::DepsUnavailable)?;
        let policy_deps = issue_deps(policy, &keys).ok_or(PolicyProofError::DepsUnavailable)?;
        Ok(Self {
            binding,
            policy_deps,
            _priv: (),
        })
    }

    /// 按值消费。消费点重新核对绑定，并按当前策略重算依赖摘要。
    pub fn consume(
        self,
        expected: &PolicyProofBinding,
        cap_chain: &[BotId],
        policy: &PolicyEnvelope,
    ) -> Result<(), PolicyProofError> {
        if self.binding != *expected {
            return Err(PolicyProofError::BindingMismatch);
        }
        let keys = dep_keys(expected.kind.dep_object(), cap_chain)
            .ok_or(PolicyProofError::DepsUnavailable)?;
        if !deps_valid(&self.policy_deps, policy, &keys) {
            return Err(PolicyProofError::StaleDeps);
        }
        Ok(())
    }
}

// ==================== 裁决权威与租约持有者 ====================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelCleanupReason {
    Cleanup,
    Rollback,
    RecoveryReconcile,
    CircuitBreak,
}

/// 封闭枚举。只接受人类的入口直接以 `AuthenticatedHumanDecision` 作参数类型。
#[derive(Debug)]
pub enum DecisionAuthority<C: ArbiterCommand> {
    Human(AuthenticatedHumanDecision<C>),
    Policy(PolicyDecisionProof),
    Kernel(KernelCleanupReason),
}

/// `Lease.holder` 的合法取值。没有 `Policy` 变体（域 2 B07）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseHolder {
    Human(UserId),
    Attempt(AttemptId),
    Kernel,
    Connector,
}
