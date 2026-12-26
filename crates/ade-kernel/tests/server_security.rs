#![cfg(feature = "server")]

use std::fs;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use ade_kernel::server::{build_router, generate_session_token, spawn_projector_pump, AppState};
use ade_kernel::Kernel;
use ade_policy::CapSet;
use ade_projector::{ArbiterInboxProjector, DiffArtifactProjector};
use ade_proto::{
    ActionClass, ActionManifest, AttemptEpoch, KernelCommand, RepoId, SandboxTier, TargetRef,
    TrustLevel,
};
use ade_workspace::CloneStrategy;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use tempfile::TempDir;
use tokio::sync::{Mutex, RwLock};
use tower::ServiceExt;

fn init_repo(dir: &std::path::Path) {
    for args in [
        vec!["init", "-b", "main"],
        vec!["config", "user.name", "Test"],
        vec!["config", "user.email", "t@local"],
    ] {
        assert!(Command::new("git").current_dir(dir).args(args).status().unwrap().success());
    }
    fs::write(dir.join("app.txt"), "hi\n").unwrap();
    assert!(Command::new("git").current_dir(dir).args(["add", "app.txt"]).status().unwrap().success());
    assert!(Command::new("git").current_dir(dir).args(["commit", "-m", "init"]).status().unwrap().success());
}

#[tokio::test]
async fn arbiter_channel_enforces_host_origin_token_and_csp() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    let mut kernel = Kernel::new(
        RepoId(1),
        repo,
        &tmp.path().join("state"),
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let w = kernel
        .create_work_item("T-sec", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 2, 10)
        .unwrap();
    let a = kernel.spawn_attempt(w, None, CapSet::DEFAULT_LOCAL_SAFE, 20).unwrap();
    let _ = kernel.start_attempt(a, 30).unwrap();
    let req_id = kernel.next_request_id();
    let m = ActionManifest {
        request_id: req_id,
        attempt_id: a,
        attempt_epoch: AttemptEpoch(1),
        lease_generation: 1,
        action_class: ActionClass::ProtectedPathWrite,
        exe_path: "/usr/bin/git".into(),
        exe_digest: [0; 32],
        argv: vec!["commit".into()],
        cwd_rel: ".".into(),
        env_hash: [0; 32],
        tree_oid: "t0".into(),
        target_resource: "ade/attempt-1".into(),
        expected_old: None,
        policy_revision: 1,
        affected_paths: vec![".claude/settings.json".into()],
    };
    assert!(kernel.request_action(a, m, SandboxTier::NativeLightweight, 40).unwrap().is_none());

    let port = 49152u16;
    let token = generate_session_token();
    let state = AppState {
        kernel: Arc::new(Mutex::new(kernel)),
        inbox: Arc::new(RwLock::new(ArbiterInboxProjector::new())),
        diffs: Arc::new(RwLock::new(DiffArtifactProjector::new())),
        session_token: Arc::new(token.clone()),
        bound_port: port,
        editor_bin: "echo".into(),
        human_principal: "alice".into(),
    };
    let _pump = spawn_projector_pump(state.clone());
    tokio::time::sleep(Duration::from_millis(60)).await;

    let app = build_router(state.clone());

    // 1. GET / must enforce strict CSP blocking remote images/scripts/fonts
    let idx_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(idx_resp.status(), StatusCode::OK);
    let csp = idx_resp
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(csp.contains("default-src 'none'"));
    assert!(csp.contains("img-src 'none'"));
    assert!(csp.contains("font-src 'none'"));

    let body = serde_json::to_string(&KernelCommand::ApproveOneShot {
        attempt_id: a,
        request_id: req_id,
        expires_at_ms: u64::MAX / 2,
    })
    .unwrap();

    // 2. Unauthenticated request -> 401
    let r_unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/command")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_unauth.status(), StatusCode::UNAUTHORIZED);

    // 3. Forged Origin -> 403
    let r_origin = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/command")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, "https://evil.example")
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_origin.status(), StatusCode::FORBIDDEN);

    // 4. Forged Host (DNS rebinding) -> 403
    let r_host = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/command")
                .header(header::HOST, "evil.attacker.com")
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_host.status(), StatusCode::FORBIDDEN);

    // 5. Authenticated valid command approves frozen manifest & persists Tx1
    let r_ok = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/command")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ok.status(), StatusCode::OK);
    assert_eq!(
        state.kernel.lock().await.attempts.get(&a).unwrap().state,
        ade_proto::AttemptState::Executing
    );
    assert!(state.kernel.lock().await.wal.is_token_consumed(ade_proto::TokenId(1)).unwrap());

    // 6. Real ResolveUnknownEffect rejects overwriting a non-Unknown (Intent) effect
    let r_bad_resolve = build_router(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/command")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_string(&KernelCommand::ResolveUnknownEffect {
                        effect_id: ade_proto::EffectId(1),
                        mark_committed: true,
                        receipt_id: "forged".into(),
                    })
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_bad_resolve.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn readonly_websocket_streams_monotonic_cursor_deltas() {
    use futures_util::StreamExt;
    use tokio::net::TcpListener;

    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    let mut kernel = Kernel::new(
        RepoId(1),
        repo,
        &tmp.path().join("state"),
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let w = kernel
        .create_work_item("T-ws", TargetRef("refs/heads/main".into()), TrustLevel::HumanAuthored, vec![], 2, 10)
        .unwrap();
    let a = kernel.spawn_attempt(w, None, CapSet::DEFAULT_LOCAL_SAFE, 20).unwrap();
    let _ = kernel.start_attempt(a, 30).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let token = generate_session_token();
    let state = AppState {
        kernel: Arc::new(Mutex::new(kernel)),
        inbox: Arc::new(RwLock::new(ArbiterInboxProjector::new())),
        diffs: Arc::new(RwLock::new(DiffArtifactProjector::new())),
        session_token: Arc::new(token.clone()),
        bound_port: port,
        editor_bin: "echo".into(),
        human_principal: "alice".into(),
    };
    let _pump = spawn_projector_pump(state.clone());
    let router = build_router(state.clone());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws/readonly"))
        .await
        .expect("ws connect failed");

    let first_msg = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await
        .expect("timeout waiting for ws delta")
        .expect("ws stream ended")
        .expect("ws frame error");
    let first_json: serde_json::Value =
        serde_json::from_str(first_msg.to_text().unwrap()).unwrap();
    let c1 = first_json["to_cursor_inclusive"].as_u64().unwrap();
    assert!(c1 > first_json["from_cursor_exclusive"].as_u64().unwrap());

    // Trigger authenticated mutation via HTTP POST and confirm cursor advances over WS
    let app = build_router(state.clone());
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/command")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_string(&KernelCommand::IssueScopedGrant {
                        action_class: ActionClass::TicketWriteback,
                        target_pattern: "ticket:local/*".into(),
                        max_uses: 2,
                        expires_at_ms: u64::MAX / 2,
                    })
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let second_msg = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await
        .expect("timeout waiting for second ws delta")
        .expect("ws stream ended")
        .expect("ws frame error");
    let second_json: serde_json::Value =
        serde_json::from_str(second_msg.to_text().unwrap()).unwrap();
    let c2 = second_json["to_cursor_inclusive"].as_u64().unwrap();
    assert!(c2 > c1, "expected cursor to advance: c1={c1}, c2={c2}");
    assert_eq!(second_json["from_cursor_exclusive"].as_u64().unwrap(), c1);

    server_task.abort();
}
