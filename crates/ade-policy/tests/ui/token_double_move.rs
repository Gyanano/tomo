use ade_policy::arbiter::{self, AuthMethod, AuthenticatedHumanDecision};
use ade_proto::{ActionClass, ActionManifest, AttemptEpoch, AttemptId, RequestId, TokenId};

fn main() {
    let m = ActionManifest {
        request_id: RequestId(1),
        attempt_id: AttemptId(1),
        attempt_epoch: AttemptEpoch(1),
        lease_generation: 1,
        action_class: ActionClass::TicketWriteback,
        exe_path: "echo".to_string(),
        exe_digest: [0; 32],
        argv: vec![],
        cwd_rel: ".".to_string(),
        env_hash: [0; 32],
        tree_oid: "t".to_string(),
        target_resource: "r".to_string(),
        expected_old: None,
        policy_revision: 1,
        affected_paths: vec![],
    };
    let d = AuthenticatedHumanDecision::from_verified_channel("alice".into(), AuthMethod::IpcSessionSecret).unwrap();
    let tok = arbiter::mint_token(&d, TokenId(1), &m, 100);
    let _ = tok.consume(&m, 10);
    let _ = tok.consume(&m, 11);
}
