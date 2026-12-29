use std::marker::PhantomData;

use ade_policy::arbiter::{
    AbortAttempt, ArbiterChannelEvidence, PolicyDecisionProof, PolicyTarget, PresenceEvidence,
};
use ade_policy::PresenceBinding;
use ade_proto::{AttemptId, AuthMethod, PolicyDecisionKind, PolicyDeps, UserId};

fn main() {
    let _ = ArbiterChannelEvidence::<AbortAttempt> {
        command_id: 1,
        command_digest: [0; 32],
        user: UserId("evil-bot".into()),
        repo_instance_id: "r".into(),
        mount_generation: 1,
        auth_method: AuthMethod::ChannelSession,
        _command: PhantomData,
    };
    let _ = PresenceEvidence {
        binding: PresenceBinding {
            nonce: 1,
            command_digest: [0; 32],
            user: UserId("evil-bot".into()),
            repo_instance_id: "r".into(),
            mount_generation: 1,
            policy_revision: 1,
        },
    };
    let _ = PolicyDecisionProof {
        kind: PolicyDecisionKind::ContinueTurn,
        subject: AttemptId(1),
        repo_instance_id: "r".into(),
        target: PolicyTarget::Attempt(AttemptId(1)),
        input_digest: [0; 32],
        policy_deps: PolicyDeps { issued_at_rev: 1, deps_digest: [0; 32] },
    };
}
