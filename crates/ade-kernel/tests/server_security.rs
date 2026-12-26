#![cfg(feature = "server")]

use std::fs;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use ade_kernel::server::{build_router, generate_session_token, spawn_projector_pump, AppState};
use ade_kernel::Kernel;
use ade_policy::CapSet;
use ade_projector::{
    ArbiterInboxProjector, DagTopologyProjector, DiffArtifactProjector, KanbanBoardProjector,
    TimelineSwimlaneProjector,
};
use ade_proto::{
    ActionClass, ActionManifest, AttemptEpoch, KernelCommand, RepoId, SandboxTier, TargetRef,
    TrustLevel,
};
use ade_workspace::{CloneStrategy, PrivateIntegrationRepo, WorkspaceLayout};
use axum::body::{to_bytes, Body};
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
        kanban: Arc::new(RwLock::new(KanbanBoardProjector::new())),
        dag: Arc::new(RwLock::new(DagTopologyProjector::new())),
        timeline: Arc::new(RwLock::new(TimelineSwimlaneProjector::new())),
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
        kanban: Arc::new(RwLock::new(KanbanBoardProjector::new())),
        dag: Arc::new(RwLock::new(DagTopologyProjector::new())),
        timeline: Arc::new(RwLock::new(TimelineSwimlaneProjector::new())),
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

#[tokio::test]
async fn arbiter_tasks_views_and_verify_merge_keep_target_repo_clean() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("target-repo");
    let tomo_home = tmp.path().join("tomo-home");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);
    let init_head = PrivateIntegrationRepo::target_head_oid(&repo, "refs/heads/main").unwrap();

    let layout = WorkspaceLayout::resolve(&repo, Some(&tomo_home), None, None).unwrap();
    let kernel =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();

    let port = 49200u16;
    let token = generate_session_token();
    let state = AppState {
        kernel: Arc::new(Mutex::new(kernel)),
        inbox: Arc::new(RwLock::new(ArbiterInboxProjector::new())),
        diffs: Arc::new(RwLock::new(DiffArtifactProjector::new())),
        kanban: Arc::new(RwLock::new(KanbanBoardProjector::new())),
        dag: Arc::new(RwLock::new(DagTopologyProjector::new())),
        timeline: Arc::new(RwLock::new(TimelineSwimlaneProjector::new())),
        session_token: Arc::new(token.clone()),
        bound_port: port,
        editor_bin: "echo".into(),
        human_principal: "alice".into(),
    };
    let _pump = spawn_projector_pump(state.clone());
    let app = build_router(state.clone());

    // 1. Verify rendered UI HTML uses TOMO branding and ZERO innerHTML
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
    let html_bytes = to_bytes(idx_resp.into_body(), 1024 * 1024).await.unwrap();
    let html_text = String::from_utf8(html_bytes.to_vec()).unwrap();
    assert!(html_text.contains("TOMO Arbiter Console"));
    assert!(
        !html_text.contains("innerHTML"),
        "UI MUST NOT use innerHTML (zero-XSS invariant)"
    );

    // 2. Launch a mock task via authenticated POST /api/v1/arbiter/tasks
    let create_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/tasks")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "title": "Add mock summary doc",
                        "prompt": "Write a concise summary file",
                        "driver": "mock",
                        "best_of_n": 1,
                        "sandbox_tier": "native"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_resp.status(), StatusCode::OK);
    let create_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(create_resp.into_body(), 64 * 1024).await.unwrap(),
    )
    .unwrap();
    let attempt_id = create_json["attempt_ids"][0].as_u64().unwrap();

    // Wait for background mock task + projector pump to record DiffUpdated & AttentionRaised
    let mut views_json = serde_json::Value::Null;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let v_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/query/views")
                    .header(header::HOST, format!("127.0.0.1:{port}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(v_resp.status(), StatusCode::OK);
        views_json = serde_json::from_slice(
            &to_bytes(v_resp.into_body(), 256 * 1024).await.unwrap(),
        )
        .unwrap();
        let has_diff = views_json["diffs"]["attempts"][attempt_id.to_string()]["diff_summary"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false);
        let has_inbox = !views_json["inbox"]["items"]
            .as_object()
            .map(|m| m.is_empty())
            .unwrap_or(true);
        if has_diff && has_inbox {
            break;
        }
    }

    // 3. Verify GET /api/v1/query/views exposes all 5 projectors + externalized layout
    assert_eq!(views_json["default_target_ref"], "refs/heads/main");
    let state_dir_str = views_json["state_dir"].as_str().unwrap();
    let workspaces_dir_str = views_json["workspaces_dir"].as_str().unwrap();
    assert!(
        !state_dir_str.starts_with(repo.to_str().unwrap()),
        "state_dir must be externalized outside target repo"
    );
    assert!(
        !workspaces_dir_str.starts_with(repo.to_str().unwrap()),
        "workspaces_dir must be externalized outside target repo"
    );
    assert!(!views_json["inbox"]["items"].as_object().unwrap().is_empty());
    assert!(!views_json["diffs"]["attempts"].as_object().unwrap().is_empty());
    assert!(!views_json["kanban"]["columns"].as_object().unwrap().is_empty());
    assert!(!views_json["dag"]["nodes"].as_object().unwrap().is_empty());
    assert!(!views_json["timeline"]["lanes"].as_object().unwrap().is_empty());

    // 4. Verify & Merge via authenticated POST /api/v1/arbiter/attempts/{id}/verify-merge
    let vm_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{attempt_id}/verify-merge"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(vm_resp.status(), StatusCode::OK);
    let vm_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(vm_resp.into_body(), 64 * 1024).await.unwrap(),
    )
    .unwrap();
    assert_eq!(vm_json["outcome"], "Passed");
    assert!(vm_json["backup_ref"].as_str().is_some());

    // 5. Authoritative repo HEAD advanced AND ZERO untracked/.tomo/.ade files inside target repo!
    let new_head = PrivateIntegrationRepo::target_head_oid(&repo, "refs/heads/main").unwrap();
    assert_ne!(new_head, init_head, "target repo refs/heads/main must advance after verify-merge");
    assert!(!repo.join(".tomo").exists(), "target repo MUST NOT contain .tomo/");
    assert!(!repo.join(".ade").exists(), "target repo MUST NOT contain .ade/");
    let status_out = Command::new("git")
        .current_dir(&repo)
        .args(["status", "--porcelain", "--untracked-files=all"])
        .output()
        .unwrap();
    let untracked: Vec<&str> = std::str::from_utf8(&status_out.stdout)
        .unwrap()
        .lines()
        .filter(|l| l.starts_with("??"))
        .collect();
    assert!(
        untracked.is_empty(),
        "expected ZERO untracked files inside target repo, found: {untracked:?}"
    );
}
