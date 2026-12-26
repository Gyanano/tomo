use ade_phase0_verify::policy::{
    arbiter::{mint_token, AuthenticatedHumanDecision},
    ActionManifest, AttemptEpoch, AttemptId, RequestId,
};

fn main() {
    let m = ActionManifest {
        request_id: RequestId(1),
        attempt_id: AttemptId(1),
        attempt_epoch: AttemptEpoch(1),
        lease_generation: 1,
        exe_digest: [0u8; 32],
        argv: vec![],
        cwd_rel: ".".into(),
        env_hash: [0u8; 32],
        tree_oid: "t".into(),
        target_resource: "r".into(),
        expected_old: None,
        policy_revision: 1,
    };
    let d = AuthenticatedHumanDecision::from_verified_ipc("user:alice".into());
    let tok = mint_token(&d, 1, &m, 100);
    let _ = tok.consume(&m, 10);
    let _ = tok.consume(&m, 10); // ERROR: use of moved value
}
