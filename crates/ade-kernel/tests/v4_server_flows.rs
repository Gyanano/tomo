#![cfg(feature = "server")]

use std::collections::BTreeSet;
use std::fs;
use std::process::Command;

use ade_kernel::server::{build_router, generate_session_token, AppState};
use ade_kernel::Kernel;
use ade_policy::{CapSet, DepObject};
use ade_proto::{
    AttemptEpoch, AttentionKind, DurableMergeIntent, KernelCommand, MergeAuthorization,
    MergeOperationId, RepoId, TargetRef, TrustLevel,
};
use ade_workspace::CloneStrategy;
use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use tempfile::TempDir;
use tower::ServiceExt;

fn init_repo(dir: &std::path::Path) -> (String, String) {
    fs::create_dir_all(dir).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "t@local"]);
    fs::write(dir.join("app.txt"), "base\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "base"]);
    let base_oid = git(&["rev-parse", "HEAD"]);
    let tree_oid = git(&["rev-parse", "HEAD^{tree}"]);
    (base_oid, tree_oid)
}

fn setup_server() -> (TempDir, AppState, String, u16) {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let _ = init_repo(&repo);
    let state_dir = tmp.path().join("state");
    let kernel = Kernel::new(
        RepoId(1),
        repo,
        &state_dir,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let token = generate_session_token();
    let port = 43123u16;
    let settings_path = state_dir.join("config").join("settings.json");
    let state = AppState::new_with_settings(
        kernel,
        token.clone(),
        port,
        String::new(),
        "alice".to_string(),
        ade_kernel::settings::UserSettings::default(),
        settings_path,
    );
    (tmp, state, token, port)
}

async fn post_arbiter_command(
    state: &AppState,
    token: Option<&str>,
    port: u16,
    cmd: &KernelCommand,
) -> (StatusCode, String) {
    let (repo_inst, mount_gen) = {
        let k = state.kernel.lock().await;
        let (i, g) = k.repo_binding();
        (i.as_str().to_string(), g.to_string())
    };
    let mut builder = Request::builder()
        .method("POST")
        .uri("/api/v1/arbiter/command")
        .header(header::HOST, format!("127.0.0.1:{port}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-tomo-repo-instance", repo_inst)
        .header("x-tomo-mount-gen", mount_gen);
    if let Some(tok) = token {
        builder = builder.header("x-ade-arbiter-token", tok);
    }
    let body = serde_json::to_vec(cmd).unwrap();
    let resp = build_router(state.clone())
        .oneshot(builder.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

#[tokio::test]
async fn resolve_merge_intent_requires_auth_validates_and_reconciles_once() {
    let (_tmp, state, token, port) = setup_server();

    let op_id = MergeOperationId(7);
    let (base_oid, tree_oid) = {
        let k = state.kernel.lock().await;
        let out = Command::new("git")
            .current_dir(&k.authoritative_repo)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        let b = String::from_utf8(out.stdout).unwrap().trim().to_string();
        let out_t = Command::new("git")
            .current_dir(&k.authoritative_repo)
            .args(["rev-parse", "HEAD^{tree}"])
            .output()
            .unwrap();
        let t = String::from_utf8(out_t.stdout).unwrap().trim().to_string();
        (b, t)
    };

    // Record a real open merge intent (simulating Case 4 ambiguous crash recovery).
    let (wid, aid) = {
        let mut k = state.kernel.lock().await;
        let target = TargetRef("refs/heads/main".into());
        let wid = k
            .create_work_item("reconcile me", target.clone(), TrustLevel::HumanAuthored, vec![], 2, 10)
            .unwrap();
        let aid = k.spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11).unwrap();
        let deps = k
            .policy()
            .issue_deps(&DepObject::VerifiedCandidate(target.clone()), &BTreeSet::new())
            .unwrap();
        let intent = DurableMergeIntent {
            merge_operation_id: op_id,
            repo_instance_id: k.repo_instance_id.clone(),
            canonical_target_identity: target,
            work_item_id: wid,
            attempt_id: aid,
            attempt_epoch: AttemptEpoch(1),
            old_oid: base_oid.clone(),
            candidate_oid: base_oid,
            tree_oid,
            verification_context_digest: [1; 32],
            review_proof_digest: None,
            authorization_source: MergeAuthorization::Unattributed,
            policy_deps: deps,
        };
        k.record_merge_intent(intent, 12).unwrap();
        (wid, aid)
    };
    let _ = (wid, aid);

    let cmd = KernelCommand::ResolveMergeIntent {
        merge_operation_id: op_id,
        mark_committed: false,
        resolution: "verified target did not advance".into(),
    };

    // 1. Missing token -> 401 UNAUTHORIZED.
    let (status, _) = post_arbiter_command(&state, None, port, &cmd).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 2. Empty resolution -> 400 BAD_REQUEST.
    let bad_cmd = KernelCommand::ResolveMergeIntent {
        merge_operation_id: op_id,
        mark_committed: false,
        resolution: "   ".into(),
    };
    let (status, _) = post_arbiter_command(&state, Some(&token), port, &bad_cmd).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 3. Unknown op_id -> 404 NOT_FOUND.
    let missing_cmd = KernelCommand::ResolveMergeIntent {
        merge_operation_id: MergeOperationId(999),
        mark_committed: false,
        resolution: "not found".into(),
    };
    let (status, _) = post_arbiter_command(&state, Some(&token), port, &missing_cmd).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 4. Valid authenticated resolution -> 200 OK, closes open intent & MergeReconcile attention.
    let (status, body) = post_arbiter_command(&state, Some(&token), port, &cmd).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    {
        let k = state.kernel.lock().await;
        assert!(k.open_merge_intents().next().is_none());
        assert!(!k
            .open_attention_keys()
            .any(|key| key.kind == AttentionKind::MergeReconcile));
    }

    // 5. Re-resolving closed intent -> 404 NOT_FOUND (idempotency / single-close).
    let (status, _) = post_arbiter_command(&state, Some(&token), port, &cmd).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn resolve_merge_intent_rejects_wrong_token_and_never_closes_intent() {
    let (_tmp, state, _token, port) = setup_server();
    let (base_oid, tree_oid) = {
        let k = state.kernel.lock().await;
        let out = Command::new("git")
            .current_dir(&k.authoritative_repo)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        let b = String::from_utf8(out.stdout).unwrap().trim().to_string();
        let out_t = Command::new("git")
            .current_dir(&k.authoritative_repo)
            .args(["rev-parse", "HEAD^{tree}"])
            .output()
            .unwrap();
        let t = String::from_utf8(out_t.stdout).unwrap().trim().to_string();
        (b, t)
    };
    let op_id = MergeOperationId(11);
    {
        let mut k = state.kernel.lock().await;
        let target = TargetRef("refs/heads/main".into());
        let wid = k
            .create_work_item("auth guard", target.clone(), TrustLevel::HumanAuthored, vec![], 2, 10)
            .unwrap();
        let aid = k.spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11).unwrap();
        let deps = k
            .policy()
            .issue_deps(&DepObject::VerifiedCandidate(target.clone()), &BTreeSet::new())
            .unwrap();
        let repo_instance_id = k.repo_instance_id.clone();
        k.record_merge_intent(
            DurableMergeIntent {
                merge_operation_id: op_id,
                repo_instance_id,
                canonical_target_identity: target,
                work_item_id: wid,
                attempt_id: aid,
                attempt_epoch: AttemptEpoch(1),
                old_oid: base_oid.clone(),
                candidate_oid: base_oid,
                tree_oid,
                verification_context_digest: [2; 32],
                review_proof_digest: None,
                authorization_source: MergeAuthorization::Unattributed,
                policy_deps: deps,
            },
            12,
        )
        .unwrap();
    }

    let cmd = KernelCommand::ResolveMergeIntent {
        merge_operation_id: op_id,
        mark_committed: true,
        resolution: "spoofed".into(),
    };
    let (status, _) = post_arbiter_command(&state, Some("wrong-token"), port, &cmd).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(state.kernel.lock().await.open_merge_intents().count(), 1);
}
