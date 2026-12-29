#![allow(dead_code)]

use ade_kernel::orchestrator::Kernel;
use ade_policy::arbiter::{
    verify_arbiter_channel, AbortAttempt, ArbiterChannelRequest, ArbiterCommand,
    AuthenticatedHumanDecision, DecisionAuthority, FollowUpAttempt, IssueScopedGrant,
};
use ade_kernel::KernelError;
use ade_proto::{ActionClass, AttemptId, GrantId, UserId};

/// Goes through the production verifier with a matching session, like a real arbiter request.
pub fn decide<C: ArbiterCommand>(k: &mut Kernel, payload: &C) -> AuthenticatedHumanDecision<C> {
    let command_id = k.allocate_command_id();
    decide_as(k, payload, command_id)
}

pub fn decide_as<C: ArbiterCommand>(
    k: &Kernel,
    payload: &C,
    command_id: u64,
) -> AuthenticatedHumanDecision<C> {
    let evidence = verify_arbiter_channel(
        ArbiterChannelRequest {
            presented_session_token: "test-session",
            expected_session_token: "test-session",
            presented_repo_instance: k.repo_instance_id.as_str(),
            presented_mount_generation: k.mount_generation,
            live_repo_instance: k.repo_instance_id.as_str(),
            live_mount_generation: k.mount_generation,
            user: UserId("alice".into()),
            command_id,
        },
        payload,
    )
    .unwrap();
    AuthenticatedHumanDecision::from_evidence(evidence)
}

pub fn human_abort(k: &mut Kernel, attempt_id: AttemptId) -> DecisionAuthority<AbortAttempt> {
    DecisionAuthority::Human(decide(k, &AbortAttempt { attempt_id }))
}

pub fn human_followup(
    k: &mut Kernel,
    attempt_id: AttemptId,
    instruction: &str,
) -> DecisionAuthority<FollowUpAttempt> {
    DecisionAuthority::Human(decide(
        k,
        &FollowUpAttempt {
            attempt_id,
            instruction: instruction.into(),
        },
    ))
}

/// Five uses for one minute, scoped to the tree of `root`.
pub fn grant(
    k: &mut Kernel,
    root: AttemptId,
    action_class: ActionClass,
    pattern: &str,
    now_ms: u64,
) -> Result<GrantId, KernelError> {
    let terms = IssueScopedGrant {
        work_item_id: k.attempts[&root].work_item_id,
        root_attempt_id: root,
        action_class,
        target_pattern: pattern.into(),
        max_uses: 5,
        expires_at_ms: now_ms + 60_000,
        taint_ack: false,
    };
    let decision = decide(k, &terms);
    k.issue_scoped_grant(decision, terms, now_ms)
}
