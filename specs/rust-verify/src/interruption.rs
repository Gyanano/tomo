//! v2.2 中断续接的归属围栏与退避（`docs/ade-spec.md` 域 8 中断契约第 4、6 条；T5.2 c；T6.3 g）。

use crate::credentials::WorkItemId;
use crate::deps::BotId;
use crate::policy::AttemptId;

/// 请求方的 DAG 事实。没有角色、特权位或「总管」字段：归属判定无法读取这类信息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerFacts {
    pub attempt_id: AttemptId,
    pub executing: bool,
    pub delegation_gen: u64,
    /// 取自 `KernelToolBridge` 的会话绑定，不取自模型参数。
    pub caller_bot: BotId,
    pub is_root: bool,
    pub work_item_id: WorkItemId,
    /// 本回合由 1 条发给该 Bot 的经认证人类消息触发。
    pub turn_from_human_message: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DispatchOriginFacts {
    pub owner_bot_id: BotId,
    pub owner_work_item_id: Option<WorkItemId>,
    /// `PlanOpen`：该计划仍有未完结的成员工单。
    pub plan_open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetFacts {
    pub parent: Option<AttemptId>,
    pub delegation_gen: u64,
    pub work_terminal: bool,
    pub dispatch_origin: Option<DispatchOriginFacts>,
}

/// `Owns(o, t, s)`：父子同代归属，或计划归属。
pub fn owns(owner: &OwnerFacts, target: &TargetFacts) -> bool {
    let by_parent = target.parent == Some(owner.attempt_id)
        && target.delegation_gen == owner.delegation_gen
        && owner.executing;
    let by_plan = match &target.dispatch_origin {
        None => false,
        Some(origin) => {
            let runs_owner_work_item = owner.executing
                && owner.is_root
                && origin.owner_work_item_id.as_ref() == Some(&owner.work_item_id);
            owner.caller_bot == origin.owner_bot_id
                && !target.work_terminal
                && origin.plan_open
                && (runs_owner_work_item || owner.turn_from_human_message)
        }
    };
    by_parent || by_plan
}

pub const BACKOFF_BASE_MS: u64 = 30_000;
pub const BACKOFF_CAP_MS: u64 = 30 * 60 * 1000;
/// 数值待人类维护者确认（规约文末「未定」）。
pub const MAX_RESUMES: u32 = 3;

/// `min(30 秒 × 2^resume_count, 30 分钟)`。移位或乘法溢出时取上限。
pub fn resume_backoff_ms(resume_count: u32) -> u64 {
    1u64.checked_shl(resume_count)
        .and_then(|factor| BACKOFF_BASE_MS.checked_mul(factor))
        .map_or(BACKOFF_CAP_MS, |delay| delay.min(BACKOFF_CAP_MS))
}

/// 最早可续接时刻。`retry_after_ms` 是相对中断时刻的时长，只能推迟该时刻。
/// 时钟相加饱和到 `u64::MAX`，效果是继续等待（失败关闭）。
pub fn resume_not_before(
    interrupted_at_ms: u64,
    resume_count: u32,
    retry_after_ms: Option<u64>,
) -> u64 {
    let delay = resume_backoff_ms(resume_count).max(retry_after_ms.unwrap_or(0));
    interrupted_at_ms.saturating_add(delay)
}

/// T5.2（c）里只约束非人类续接的合取项。
pub fn non_human_resume_due(now_ms: u64, not_before_ms: u64, resume_count: u32) -> bool {
    now_ms >= not_before_ms && resume_count < MAX_RESUMES
}
