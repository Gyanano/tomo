use ade_policy::ApprovalToken;
use ade_proto::{AttemptEpoch, AttemptId, PolicyDeps, RequestId, TokenId};

fn main() {
    let _ = ApprovalToken {
        token_id: TokenId(1),
        attempt_id: AttemptId(1),
        attempt_epoch: AttemptEpoch(1),
        request_id: RequestId(1),
        manifest_digest: [0; 32],
        fence: 1,
        policy_deps: PolicyDeps::unknown(),
        expires_at_ms: 9999,
        _private: (),
    };
}
