//! Who may resume an interrupted attempt, and when (`docs/ade-spec.md` v2.2 §3 Domain 8 B39,
//! T5.2 c, T6.3 g).
//!
//! Everything here is a pure function of DAG facts. The facts have no field for a role, a
//! privilege or an interruption reason, so no Bot is special and no error kind is.

use std::collections::BTreeSet;

use ade_proto::{
    AttemptId, BotId, DelegationGen, InterruptionId, PolicyDecisionKind, ResumeRejection,
    TrustLevel, WorkItemId,
};

use crate::envelope::{DepObject, PolicyEnvelope};
use crate::evidence::{PolicyDecisionProof, PolicyTarget};

/// The attempt that asks, as the kernel sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallerAttempt {
    pub attempt_id: AttemptId,
    pub executing: bool,
    pub delegation_gen: DelegationGen,
    pub is_root: bool,
    pub work_item_id: WorkItemId,
}

/// `o` in `Owns(o, t, s)`. The identity comes from the bridge session or from the channel a human
/// message was sent to, never from tool arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerFacts {
    /// `None` when the Bot acts in the chat turn that answers a human message.
    pub attempt: Option<CallerAttempt>,
    pub caller_bot: Option<BotId>,
    /// The turn was triggered by an authenticated human message to `caller_bot`.
    pub turn_from_human_message: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DispatchOriginFacts {
    pub owner_bot_id: BotId,
    pub owner_work_item_id: Option<WorkItemId>,
    /// The plan still has an unfinished member work item.
    pub plan_open: bool,
}

/// `t` in `Owns(o, t, s)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetFacts {
    pub parent: Option<AttemptId>,
    pub delegation_gen: Option<DelegationGen>,
    pub work_terminal: bool,
    pub dispatch_origin: Option<DispatchOriginFacts>,
}

/// `Owns(o, t, s)`: the executing parent of the same generation, or the Bot that dispatched the
/// work item.
pub fn owns(owner: &OwnerFacts, target: &TargetFacts) -> bool {
    let by_parent = owner.attempt.as_ref().is_some_and(|o| {
        o.executing
            && target.parent == Some(o.attempt_id)
            && target.delegation_gen == Some(o.delegation_gen)
    });
    let by_dispatch = target.dispatch_origin.as_ref().is_some_and(|d| {
        let runs_owner_work_item = owner.attempt.as_ref().is_some_and(|o| {
            o.executing && o.is_root && d.owner_work_item_id == Some(o.work_item_id)
        });
        owner.caller_bot.as_ref() == Some(&d.owner_bot_id)
            && !target.work_terminal
            && d.plan_open
            && (runs_owner_work_item || owner.turn_from_human_message)
    });
    by_parent || by_dispatch
}

pub const RESUME_BACKOFF_BASE_MS: u64 = 30_000;
pub const RESUME_BACKOFF_CAP_MS: u64 = 30 * 60 * 1000;
/// Resumes without progress after which only a human can resume.
pub const MAX_RESUMES: u32 = 3;

/// `min(30 s * 2^resume_count, 30 min)`; an overflow yields the cap.
pub fn resume_backoff_ms(resume_count: u32) -> u64 {
    1u64.checked_shl(resume_count)
        .and_then(|factor| RESUME_BACKOFF_BASE_MS.checked_mul(factor))
        .map_or(RESUME_BACKOFF_CAP_MS, |d| d.min(RESUME_BACKOFF_CAP_MS))
}

/// Earliest resume no human asked for. `retry_after_ms` counts from the interruption and can only
/// postpone it.
pub fn resume_not_before(
    interrupted_at_ms: u64,
    resume_count: u32,
    retry_after_ms: Option<u64>,
) -> u64 {
    let delay = resume_backoff_ms(resume_count).max(retry_after_ms.unwrap_or(0));
    interrupted_at_ms.saturating_add(delay)
}

/// Limits of T5.2 (c) that do not apply to a human.
pub fn check_resume_pace(
    now_ms: u64,
    not_before_ms: u64,
    resume_count: u32,
) -> Result<(), ResumeRejection> {
    if resume_count >= MAX_RESUMES {
        Err(ResumeRejection::MaxResumesReached)
    } else if now_ms < not_before_ms {
        Err(ResumeRejection::BackoffNotElapsed)
    } else {
        Ok(())
    }
}

/// What a decision about one interruption is bound to.
#[derive(Clone, Copy)]
pub struct InterruptionBinding<'a> {
    pub policy: &'a PolicyEnvelope,
    pub interruption_id: InterruptionId,
    pub attempt_id: AttemptId,
    pub repo_instance_id: &'a str,
    pub input_digest: [u8; 32],
}

impl InterruptionBinding<'_> {
    fn prove(&self, denied: ResumeRejection) -> Result<PolicyDecisionProof, ResumeRejection> {
        // A digest that cannot be computed fails closed.
        let policy_deps = self
            .policy
            .issue_deps(&DepObject::ResumeInterrupted, &BTreeSet::new())
            .ok_or(denied)?;
        Ok(PolicyDecisionProof::issue(
            PolicyDecisionKind::ResumeInterrupted(self.interruption_id),
            self.attempt_id,
            self.repo_instance_id.to_string(),
            PolicyTarget::Attempt(self.attempt_id),
            self.input_digest,
            policy_deps,
        ))
    }
}

/// `Authorized(Owner(o), t, s)`.
pub fn authorize_owner(
    owner: &OwnerFacts,
    target: &TargetFacts,
    binding: InterruptionBinding<'_>,
) -> Result<PolicyDecisionProof, ResumeRejection> {
    let denied = ResumeRejection::NotOwnerOfTarget;
    if !owns(owner, target) {
        return Err(denied);
    }
    binding.prove(denied)
}

/// `Authorized(SelfTriage, t, s)`.
pub fn authorize_self_triage(
    execution_trust: TrustLevel,
    binding: InterruptionBinding<'_>,
) -> Result<PolicyDecisionProof, ResumeRejection> {
    let denied = ResumeRejection::SelfResumeNotPermitted;
    if !binding.policy.auto_continue() || execution_trust < TrustLevel::InternalDerived {
        return Err(denied);
    }
    binding.prove(denied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bot(id: &str) -> BotId {
        BotId(id.into())
    }

    /// Evaluates `Owns` for every combination of the boolean facts and compares it with the
    /// formula of the specification.
    #[test]
    fn owns_matches_the_specified_formula_exhaustively() {
        for bits in 0u32..1 << 11 {
            let b = |i: u32| bits >> i & 1 == 1;
            let (has_attempt, executing, is_parent, same_gen) = (b(0), b(1), b(2), b(3));
            let (is_root, owner_work, human_msg) = (b(4), b(5), b(6));
            let (has_origin, same_bot, work_terminal, plan_open) = (b(7), b(8), b(9), b(10));
            let owner = OwnerFacts {
                attempt: has_attempt.then_some(CallerAttempt {
                    attempt_id: AttemptId(1),
                    executing,
                    delegation_gen: DelegationGen(2),
                    is_root,
                    work_item_id: WorkItemId(1),
                }),
                caller_bot: Some(bot(if same_bot { "owner" } else { "other" })),
                turn_from_human_message: human_msg,
            };
            let target = TargetFacts {
                parent: Some(AttemptId(if is_parent { 1 } else { 9 })),
                delegation_gen: Some(DelegationGen(if same_gen { 2 } else { 1 })),
                work_terminal,
                dispatch_origin: has_origin.then_some(DispatchOriginFacts {
                    owner_bot_id: bot("owner"),
                    owner_work_item_id: Some(WorkItemId(if owner_work { 1 } else { 9 })),
                    plan_open,
                }),
            };
            let by_parent = has_attempt && executing && is_parent && same_gen;
            let by_dispatch = has_origin
                && same_bot
                && !work_terminal
                && plan_open
                && (has_attempt && executing && is_root && owner_work || human_msg);
            assert_eq!(owns(&owner, &target), by_parent || by_dispatch, "{bits:#b}");
        }
    }

    #[test]
    fn missing_identity_owns_nothing() {
        let owner = OwnerFacts {
            attempt: None,
            caller_bot: None,
            turn_from_human_message: true,
        };
        let target = TargetFacts {
            parent: None,
            delegation_gen: None,
            work_terminal: false,
            dispatch_origin: None,
        };
        assert!(!owns(&owner, &target));
    }

    #[test]
    fn backoff_doubles_up_to_the_cap_and_never_overflows() {
        assert_eq!(resume_backoff_ms(0), 30_000);
        assert_eq!(resume_backoff_ms(1), 60_000);
        assert_eq!(resume_backoff_ms(5), 960_000);
        for n in [6, 63, 64, u32::MAX] {
            assert_eq!(resume_backoff_ms(n), RESUME_BACKOFF_CAP_MS);
        }
        assert_eq!(resume_not_before(100, 0, None), 30_100);
        assert_eq!(resume_not_before(100, 0, Some(5)), 30_100);
        assert_eq!(resume_not_before(100, 0, Some(90_000)), 90_100);
        assert_eq!(resume_not_before(u64::MAX, 3, Some(u64::MAX)), u64::MAX);
    }

    #[test]
    fn pace_limits_count_and_time() {
        assert_eq!(check_resume_pace(10, 10, 2), Ok(()));
        assert_eq!(check_resume_pace(9, 10, 2), Err(ResumeRejection::BackoffNotElapsed));
        assert_eq!(check_resume_pace(99, 10, 3), Err(ResumeRejection::MaxResumesReached));
    }

    #[test]
    fn self_triage_needs_the_switch_and_clean_trust() {
        let mut policy = PolicyEnvelope::new(
            crate::CapSet::DEFAULT_LOCAL_SAFE,
            &ade_proto::TargetRef("refs/heads/main".into()),
        );
        let ask = |policy: &PolicyEnvelope, trust| {
            let binding = InterruptionBinding {
                policy,
                interruption_id: InterruptionId(1),
                attempt_id: AttemptId(1),
                repo_instance_id: "r",
                input_digest: [0; 32],
            };
            authorize_self_triage(trust, binding).is_ok()
        };
        assert!(!ask(&policy, TrustLevel::HumanAuthored));
        policy = policy
            .amend(crate::PolicyChange { auto_continue: Some(true), ..Default::default() })
            .unwrap();
        assert!(ask(&policy, TrustLevel::InternalDerived));
        assert!(!ask(&policy, TrustLevel::UntrustedExternal));
    }
}
