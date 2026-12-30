#![cfg(feature = "server")]

use std::fs;
use std::process::Command;
use std::time::Duration;
use ade_kernel::server::{build_router, generate_session_token, spawn_projector_pump, AppState};

/// Test-only wrapper attaching live `(X-Tomo-Repo-Instance, X-Tomo-Mount-Gen)` headers when absent,
/// preserving legacy HTTP tests while production `build_router` stays strictly fail-closed (#8).
mod common;

fn bound_router_for_legacy_test(state: AppState) -> axum::Router {
    let bind_state = state.clone();
    build_router(state).layer(axum::middleware::from_fn(
        move |mut req: axum::extract::Request, next: axum::middleware::Next| {
            let st = bind_state.clone();
            async move {
                if req.method() != axum::http::Method::OPTIONS {
                    let (inst, gen) = {
                        let k = st.kernel.lock().await;
                        let (i, g) = k.repo_binding();
                        (i.as_str().to_string(), g.to_string())
                    };
                    if !req.headers().contains_key("x-tomo-repo-instance") {
                        if let Ok(v) = axum::http::HeaderValue::from_str(&inst) {
                            req.headers_mut().insert("x-tomo-repo-instance", v);
                        }
                    }
                    if !req.headers().contains_key("x-tomo-mount-gen") {
                        if let Ok(v) = axum::http::HeaderValue::from_str(&gen) {
                            req.headers_mut().insert("x-tomo-mount-gen", v);
                        }
                    }
                }
                next.run(req).await
            }
        },
    ))
}
use ade_kernel::Kernel;
use ade_policy::CapSet;
use ade_proto::{
    ActionClass, ActionManifest, AttemptEpoch, KernelCommand, RepoId, SandboxTier, TargetRef,
    TrustLevel,
};
use ade_workspace::{CloneStrategy, PrivateIntegrationRepo, WorkspaceLayout};
use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use tempfile::TempDir;
use tower::ServiceExt;

fn test_sandbox_tier() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "native"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "local"
    }
}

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

/// Settings for tests of the manual flow, where every step waits for the user.
fn manual_settings() -> ade_kernel::settings::UserSettings {
    ade_kernel::settings::UserSettings {
        automation: ade_kernel::settings::AutomationSettings::manual(),
        ..Default::default()
    }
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
        policy_deps: kernel.action_policy_deps(a).unwrap(),
        affected_paths: vec![".claude/settings.json".into()],
        identity: Default::default(),
    };
    assert!(kernel.request_action(a, m, 40).unwrap().is_none());
    let card = kernel.approval_card(a, req_id, 40).unwrap();

    let port = 49152u16;
    let token = generate_session_token();
    let state = AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into());
    let _pump = spawn_projector_pump(state.clone());
    tokio::time::sleep(Duration::from_millis(60)).await;

    let app = bound_router_for_legacy_test(state.clone());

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
    assert!(csp.contains("img-src 'self' data:"));
    assert!(!csp.contains("img-src *") && !csp.contains("http:"));
    assert!(csp.contains("font-src 'none'"));

    let body = serde_json::to_string(&KernelCommand::Approve {
        attempt_id: a,
        request_id: req_id,
        manifest_digest: hex::encode(card.manifest_digest),
        scope_digest: hex::encode(card.scope_digest),
        tier: ade_proto::ApprovalTier::Once,
        max_uses: None,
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
    let r_bad_resolve = bound_router_for_legacy_test(state.clone())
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
    let state = AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into());
    let _pump = spawn_projector_pump(state.clone());
    let router = bound_router_for_legacy_test(state.clone());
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
    let app = bound_router_for_legacy_test(state.clone());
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
                        work_item_id: w,
                        root_attempt_id: a,
                        action_class: ActionClass::TicketWriteback,
                        target_pattern: "ticket:local/*".into(),
                        max_uses: 2,
                        expires_at_ms: std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap()
                            .as_millis() as u64
                            + 60_000,
                        taint_ack: false,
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
    let state = AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into());
    let _pump = spawn_projector_pump(state.clone());
    let app = bound_router_for_legacy_test(state.clone());

    // 1. Verify rendered UI HTML references embedded dist assets, substitutes nonce, and has ZERO innerHTML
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
    assert!(html_text.contains("/assets/app.js"));
    assert!(html_text.contains("/assets/app.css"));
    assert!(!html_text.contains("__ADE_NONCE__"));
    assert!(
        !html_text.contains("innerHTML"),
        "UI MUST NOT use innerHTML (zero-XSS invariant)"
    );

    // 2a. Shell-interpolated verify_recipe MUST be rejected (F-01)
    let bad_shell_resp = app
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
                        "title": "Bad shell task",
                        "prompt": "nope",
                        "driver": "mock",
                        "verify_recipe": { "program": "/bin/sh", "args": ["-c", "true"] }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_shell_resp.status(), StatusCode::BAD_REQUEST);

    // 2a-ii. Trampoline `/usr/bin/env` and candidate-relative `./verify` MUST also be rejected (F-01)
    for bad_prog in ["/usr/bin/env", "./verify"] {
        let bad_resp = app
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
                            "title": "Bad recipe prog",
                            "prompt": "nope",
                            "driver": "mock",
                            "verify_recipe": { "program": bad_prog, "args": ["true"] }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            bad_resp.status(),
            StatusCode::BAD_REQUEST,
            "program `{bad_prog}` MUST be rejected"
        );
    }

    // 2b. Launch a mock task WITHOUT verify_recipe -> verify-merge with empty {} MUST be rejected (F-01 zero-verify guard!)
    let no_recipe_resp = app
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
                        "title": "Unconfigured recipe task",
                        "prompt": "Write summary",
                        "driver": "mock",
                        "best_of_n": 1,
                        "sandbox_tier": test_sandbox_tier()
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_recipe_resp.status(), StatusCode::OK);
    let no_recipe_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(no_recipe_resp.into_body(), 64 * 1024).await.unwrap(),
    )
    .unwrap();
    let no_recipe_aid = no_recipe_json["attempt_ids"][0].as_u64().unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    let empty_vm = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{no_recipe_aid}/verify-merge"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        empty_vm.status(),
        StatusCode::BAD_REQUEST,
        "verify-merge MUST reject missing verification recipe (no default true)"
    );
    assert_eq!(
        PrivateIntegrationRepo::target_head_oid(&repo, "refs/heads/main").unwrap(),
        init_head
    );

    // 2c. Launch a mock task WITH a frozen structured trusted verification recipe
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
                        "sandbox_tier": test_sandbox_tier(),
                        "verify_recipe": {
                            "program": "test",
                            "args": ["-f", "app.txt"]
                        }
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

    // 3. Verify GET /api/v1/query/views exposes all 5 projectors + attempt_workspaces + externalized layout
    assert_eq!(views_json["default_target_ref"], "refs/heads/main");
    assert!(views_json["attempt_workspaces"][attempt_id.to_string()]
        .as_u64()
        .is_some());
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

    // 4. Verify & Merge executes the FROZEN per-task recipe (even with empty {} body)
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
                .body(Body::from(
                    serde_json::json!({ "sandbox_tier": test_sandbox_tier() }).to_string(),
                ))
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

    // 5. Authoritative repo HEAD advanced, working tree synced on disk (E2E Blocker #1),
    // AND ZERO untracked/.tomo/.ade files inside target repo!
    let new_head = PrivateIntegrationRepo::target_head_oid(&repo, "refs/heads/main").unwrap();
    assert_ne!(
        new_head, init_head,
        "target repo refs/heads/main must advance after verify-merge"
    );
    assert!(
        repo.join(format!("tomo-attempt-{attempt_id}.md")).exists(),
        "merged file must be synced into authoritative repo working tree"
    );
    assert!(!repo.join(".tomo").exists(), "target repo MUST NOT contain .tomo/");
    assert!(!repo.join(".ade").exists(), "target repo MUST NOT contain .ade/");
    let status_out = Command::new("git")
        .current_dir(&repo)
        .args(["status", "--porcelain", "--untracked-files=all"])
        .output()
        .unwrap();
    let status_str = std::str::from_utf8(&status_out.stdout).unwrap().trim();
    assert!(
        status_str.is_empty(),
        "expected completely clean target repo after verify-merge, found: {status_str:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn mock_driver_refuses_preplanted_symlink_escape() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("target-repo");
    let tomo_home = tmp.path().join("tomo-home");
    let outside_secret = tmp.path().join("outside-host-file.txt");
    fs::write(&outside_secret, "UNTOUCHED\n").unwrap();

    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);
    // Plant a symlink inside repo matching mock output filename `tomo-attempt-1.md`
    symlink(&outside_secret, repo.join("tomo-attempt-1.md")).unwrap();
    assert!(Command::new("git")
        .current_dir(&repo)
        .args(["add", "tomo-attempt-1.md"])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(&repo)
        .args(["commit", "-m", "plant symlink"])
        .status()
        .unwrap()
        .success());

    let layout = WorkspaceLayout::resolve(&repo, Some(&tomo_home), None, None).unwrap();
    let kernel =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    let port = 49201u16;
    let token = generate_session_token();
    let state = AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into());
    let app = bound_router_for_legacy_test(state.clone());

    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/tasks")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "title": "Symlink escape test",
                        "prompt": "write",
                        "driver": "mock"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(150)).await;

    // Outside host file MUST remain completely untouched!
    assert_eq!(fs::read_to_string(&outside_secret).unwrap(), "UNTOUCHED\n");
}

#[tokio::test]
async fn static_dist_assets_and_csp_headers() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let tomo_home = tmp.path().join("tomo-home");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    let layout = WorkspaceLayout::resolve(&repo, Some(&tomo_home), None, None).unwrap();
    let kernel =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 4).unwrap();
    let port = 49210u16;
    let token = generate_session_token();
    let state = AppState::new(kernel, token, port, "echo".into(), "alice".into());
    let app = bound_router_for_legacy_test(state);

    let idx = app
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
    assert_eq!(idx.status(), StatusCode::OK);
    let csp = idx
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(csp.contains("default-src 'none'"));
    assert!(csp.contains("script-src 'self' 'nonce-"));
    assert!(csp.contains("style-src 'self' 'unsafe-inline'"));
    assert!(csp.contains(&format!(
        "connect-src 'self' ws://127.0.0.1:{port} ws://localhost:{port}"
    )));
    assert!(csp.contains("img-src 'self' data:"));
    assert!(!csp.contains("img-src *") && !csp.contains("http:"));
    assert!(csp.contains("font-src 'none'"));
    assert!(csp.contains("frame-ancestors 'none'"));
    assert_eq!(
        idx.headers().get(header::CACHE_CONTROL).unwrap().to_str().unwrap(),
        "no-store"
    );
    let html = String::from_utf8(to_bytes(idx.into_body(), 1024 * 1024).await.unwrap().to_vec())
        .unwrap();
    assert!(html.contains("/assets/app.js"));
    assert!(html.contains("/assets/app.css"));
    assert!(!html.contains("__ADE_NONCE__"));

    let js = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/assets/app.js")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(js.status(), StatusCode::OK);
    assert_eq!(
        js.headers().get(header::CONTENT_TYPE).unwrap().to_str().unwrap(),
        "application/javascript; charset=utf-8"
    );
    assert_eq!(
        js.headers().get(header::CACHE_CONTROL).unwrap().to_str().unwrap(),
        "no-store"
    );

    let css = app
        .oneshot(
            Request::builder()
                .uri("/assets/app.css")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(css.status(), StatusCode::OK);
    assert_eq!(
        css.headers().get(header::CONTENT_TYPE).unwrap().to_str().unwrap(),
        "text/css; charset=utf-8"
    );
    assert_eq!(
        css.headers().get(header::CACHE_CONTROL).unwrap().to_str().unwrap(),
        "no-store"
    );
}

#[tokio::test]
async fn parallel_drivers_and_dag_auto_dispatch() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let tomo_home = tmp.path().join("tomo-home");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    let layout = WorkspaceLayout::resolve(&repo, Some(&tomo_home), None, None).unwrap();
    let kernel =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 4).unwrap();
    let port = 49211u16;
    let token = generate_session_token();
    let state = AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into());
    let _pump = spawn_projector_pump(state.clone());
    let app = bound_router_for_legacy_test(state.clone());

    // 1. Create upstream WorkItem with explicit `drivers: ["mock", "mock"]`
    let up_resp = app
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
                        "title": "Upstream parallel task",
                        "prompt": "Generate parallel mock outputs",
                        "drivers": ["mock", "mock"],
                        "sandbox_tier": test_sandbox_tier(),
                        "verify_recipe": { "program": "test", "args": ["-f", "app.txt"] }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up_resp.status(), StatusCode::OK);
    let up_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(up_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(up_json["status"], "running");
    let up_wid = up_json["work_item_id"].as_u64().unwrap();
    let up_aids: Vec<u64> = up_json["attempt_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .collect();
    assert_eq!(up_aids.len(), 2);

    // 2. Create downstream WorkItem depending on upstream -> MUST start blocked with 0 attempts
    let down_resp = app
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
                        "title": "Downstream dependent task",
                        "prompt": "Runs only after upstream merges",
                        "drivers": ["mock"],
                        "depends_on": [up_wid],
                        "sandbox_tier": test_sandbox_tier(),
                        "verify_recipe": { "program": "test", "args": ["-f", "app.txt"] }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(down_resp.status(), StatusCode::OK);
    let down_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(down_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(down_json["status"], "blocked");
    let down_wid = down_json["work_item_id"].as_u64().unwrap();
    assert!(down_json["attempt_ids"].as_array().unwrap().is_empty());

    // Wait for upstream attempts to finish their mock turns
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
        let vj: serde_json::Value =
            serde_json::from_slice(&to_bytes(v_resp.into_body(), 256 * 1024).await.unwrap())
                .unwrap();
        let all_stopped = up_aids
            .iter()
            .all(|aid| vj["attempt_drivers"][aid.to_string()] == "ConfirmedStopped");
        if all_stopped {
            // Confirm attempt_meta populated for both parallel attempts
            assert_eq!(vj["attempt_meta"][up_aids[0].to_string()]["driver"], "mock");
            assert_eq!(vj["attempt_meta"][up_aids[1].to_string()]["driver"], "mock");
            break;
        }
    }

    // 3. Verify & Merge upstream attempt #1 -> MUST auto-dispatch downstream DAG WorkItem!
    let vm_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{}/verify-merge", up_aids[0]))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "sandbox_tier": test_sandbox_tier() }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(vm_resp.status(), StatusCode::OK);
    let vm_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(vm_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(vm_json["outcome"], "Passed");

    // 4. Poll views until downstream WorkItem has an auto-dispatched attempt that completed its mock turn
    let mut down_dispatched = false;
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
        let vj: serde_json::Value =
            serde_json::from_slice(&to_bytes(v_resp.into_body(), 256 * 1024).await.unwrap())
                .unwrap();
        if let Some(attempts) = vj["dag"]["nodes"][down_wid.to_string()]["attempts"].as_array() {
            if let Some(first_aid) = attempts.first().and_then(|a| a["attempt_id"].as_u64()) {
                if vj["attempt_drivers"][first_aid.to_string()] == "ConfirmedStopped" {
                    down_dispatched = true;
                    break;
                }
            }
        }
    }
    assert!(
        down_dispatched,
        "downstream DAG WorkItem MUST auto-dispatch once upstream verify-merge passes"
    );
}

#[tokio::test]
async fn live_diff_followup_and_readonly_review() {
    use ade_kernel::server::classify_log_line;

    assert_eq!(classify_log_line("[tool] Read: src/lib.rs").0, "tool");
    assert_eq!(classify_log_line("[tool-err] permission denied").0, "tool_error");
    assert_eq!(classify_log_line("[cmd] cargo test").0, "cmd");
    assert_eq!(classify_log_line("[cmd-done] cargo test (exit=0)").0, "cmd_done");
    assert_eq!(classify_log_line("[file] src/main.rs").0, "file");
    assert_eq!(classify_log_line("[thinking] checking invariants").0, "thinking");
    assert_eq!(classify_log_line("[assistant] Done").0, "assistant");
    assert_eq!(classify_log_line("[review] Looks good").0, "review");
    assert_eq!(classify_log_line("[user] Fix edge case").0, "user");
    assert_eq!(classify_log_line("[verify] Passed").0, "verify");
    assert_eq!(classify_log_line("[error] boom").0, "error");
    assert_eq!(classify_log_line("[status] started").0, "status");
    assert_eq!(classify_log_line("[plan] step 1").0, "plan");
    assert_eq!(classify_log_line("[rate-limit/auth=false] 429").0, "rate_limit");
    assert_eq!(classify_log_line("[exit=Some(0)] ok").0, "exit");
    assert_eq!(classify_log_line("[tool-out] 3 passed").0, "tool_output");
    assert_eq!(
        classify_log_line(r#"[tool] run_shell({"command":"ls: x"})"#),
        ("tool", "run_shell".into(), r#"{"command":"ls: x"}"#.into())
    );
    assert_eq!(
        classify_log_line("[tool] Bash: echo (hi)"),
        ("tool", "Bash".into(), "echo (hi)".into())
    );
    assert_eq!(classify_log_line("[tool] docs/search").1, "docs/search");
    for line in [
        "[api] OpenAI / gpt-5.4 (thinking=high, tools=3)",
        "[worker] Parent attempt yielded turn",
        "[spawn_worker] yielded turn to child worker #2",
        "[gc] Reclaimed 1 losing candidate workspace(s)",
        "[memory] saved 1 note(s) for bot 'bot-arch'",
        "[status] Starting driver 'claude' (turn #1, fresh) in /tmp/ws",
        "[status] Driver 'claude' completed turn #1 in 9ms; snapshot committed",
    ] {
        assert_eq!(classify_log_line(line).0, "diagnostic", "{line}");
    }
    assert_eq!(classify_log_line("[review] [tool] Read: a.rs").0, "review_trace");
    assert_eq!(classify_log_line("[review] [error] config check failed").0, "error");
    assert_eq!(
        classify_log_line("[review] Review finished (exit=Some(0)): LGTM").0,
        "review"
    );

    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let tomo_home = tmp.path().join("tomo-home");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    let layout = WorkspaceLayout::resolve(&repo, Some(&tomo_home), None, None).unwrap();
    let kernel =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 4).unwrap();
    let port = 49212u16;
    let token = generate_session_token();
    let state = AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into());
    let _pump = spawn_projector_pump(state.clone());
    let app = bound_router_for_legacy_test(state.clone());

    // 1. Missing attempt live-diff -> 404
    let miss_ld = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/query/attempts/999/live-diff")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(miss_ld.status(), StatusCode::NOT_FOUND);

    // 2. Create mock task and wait for Turn 1 completion (WaitingHuman + ConfirmedStopped)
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
                        "title": "Follow-up and review test",
                        "prompt": "Turn 1 prompt",
                        "driver": "mock",
                        "sandbox_tier": test_sandbox_tier()
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_resp.status(), StatusCode::OK);
    let create_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(create_resp.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    let aid = create_json["attempt_ids"][0].as_u64().unwrap();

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
        let vj: serde_json::Value =
            serde_json::from_slice(&to_bytes(v_resp.into_body(), 256 * 1024).await.unwrap())
                .unwrap();
        if vj["attempt_drivers"][aid.to_string()] == "ConfirmedStopped"
            && vj["diffs"]["attempts"][aid.to_string()]["state"] == "WaitingHuman"
        {
            break;
        }
    }

    // 3. Test live-diff on clean vs dirty workspace (tracked modification + untracked text file)
    let clean_ld = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/query/attempts/{aid}/live-diff"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(clean_ld.status(), StatusCode::OK);
    let clean_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(clean_ld.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(clean_json["attempt_id"], aid);
    assert_eq!(clean_json["dirty"], false);

    let ws_path = {
        let k = state.kernel.lock().await;
        let ws_id = k.attempts[&ade_proto::AttemptId(aid)].workspace_id.unwrap();
        k.workspaces.path(ws_id).unwrap().to_path_buf()
    };
    fs::write(ws_path.join("app.txt"), "hi\nmodified\n").unwrap();
    fs::write(ws_path.join("untracked.txt"), "hello untracked\n").unwrap();

    let dirty_ld = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/query/attempts/{aid}/live-diff"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dirty_ld.status(), StatusCode::OK);
    let dirty_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(dirty_ld.into_body(), 256 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(dirty_json["dirty"], true);
    let files: Vec<String> = dirty_json["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert!(files.iter().any(|f| f == "app.txt"));
    assert!(files.iter().any(|f| f == "untracked.txt"));
    let diff_str = dirty_json["diff"].as_str().unwrap();
    assert!(diff_str.contains("+modified"));
    assert!(diff_str.contains("+hello untracked"));

    // Clean up our scratch files before testing secret quarantine & read-only review & followup
    fs::remove_file(ws_path.join("untracked.txt")).unwrap();
    fs::write(ws_path.join("app.txt"), "hi\n").unwrap();

    // 3b. F-07: Secret-bearing live diff MUST be quarantined (never expose raw secret on unauthenticated GET!)
    let fake_secret = "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcw\n";
    fs::write(ws_path.join("leak.pem"), fake_secret).unwrap();
    let secret_ld = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/query/attempts/{aid}/live-diff"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(secret_ld.status(), StatusCode::OK);
    let secret_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(secret_ld.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let secret_diff = secret_json["diff"].as_str().unwrap();
    assert!(
        secret_diff.contains("QUARANTINED"),
        "expected secret quarantine notice, got: {secret_diff}"
    );
    assert!(
        !secret_diff.contains("BEGIN PRIVATE KEY"),
        "raw secret MUST NEVER appear in /live-diff response"
    );
    fs::remove_file(ws_path.join("leak.pem")).unwrap();

    // 4. Test followup auth check -> 401
    let unauth_fu = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{aid}/followup"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::json!({ "prompt": "hi" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth_fu.status(), StatusCode::UNAUTHORIZED);

    // 5. Test active_reviews exposure in ViewsResponse + 409 Conflict when busy or UnknownQuarantined (F-03/F-04)
    state.active_reviews.lock().await.insert(aid);
    {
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
        let vj: serde_json::Value =
            serde_json::from_slice(&to_bytes(v_resp.into_body(), 256 * 1024).await.unwrap())
                .unwrap();
        let active_revs: Vec<u64> = vj["active_reviews"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap())
            .collect();
        assert_eq!(active_revs, vec![aid]);
    }
    let conflict_fu = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{aid}/followup"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "prompt": "blocked while busy" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(conflict_fu.status(), StatusCode::CONFLICT);
    state.active_reviews.lock().await.remove(&aid);

    // F-04: UnknownQuarantined MUST block followup, review, and verify-merge with 409 Conflict!
    {
        state.attempt_ops.lock().unwrap().insert(
            ade_proto::AttemptId(aid),
            ade_kernel::server::AttemptOpState::UnknownQuarantined,
        );
    }
    for (uri, body_str) in [
        (
            format!("/api/v1/arbiter/attempts/{aid}/followup"),
            serde_json::json!({ "prompt": "blocked when quarantined" }).to_string(),
        ),
        (
            format!("/api/v1/arbiter/attempts/{aid}/review"),
            serde_json::json!({ "reviewer_driver": "mock" }).to_string(),
        ),
        (
            format!("/api/v1/arbiter/attempts/{aid}/verify-merge"),
            "{}".to_string(),
        ),
    ] {
        let q_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(&uri)
                    .header(header::HOST, format!("127.0.0.1:{port}"))
                    .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                    .header("x-ade-arbiter-token", &token)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body_str))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            q_resp.status(),
            StatusCode::CONFLICT,
            "UnknownQuarantined MUST reject {uri} with 409 Conflict"
        );
    }
    state
        .attempt_ops
        .lock()
        .unwrap()
        .insert(ade_proto::AttemptId(aid), ade_kernel::server::AttemptOpState::Idle);

    // 6. Test read-only review (mock): streams [review] events WITHOUT changing workspace HEAD or AttemptState
    let head_before_review = String::from_utf8(
        Command::new("git")
            .current_dir(&ws_path)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let rev_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{aid}/review"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "reviewer_driver": "mock" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rev_resp.status(), StatusCode::OK);
    let rev_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(rev_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(rev_json["ok"], true);
    assert_eq!(rev_json["reviewer_driver"], "mock");

    let mut saw_review_verdict = false;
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
        let vj: serde_json::Value =
            serde_json::from_slice(&to_bytes(v_resp.into_body(), 256 * 1024).await.unwrap())
                .unwrap();
        if let Some(evts) = vj["attempt_events"][aid.to_string()].as_array() {
            if evts
                .iter()
                .any(|e| e["kind"] == "review" && e["detail"].as_str().unwrap_or("").contains("Verdict"))
            {
                saw_review_verdict = true;
                break;
            }
        }
    }
    assert!(saw_review_verdict, "expected read-only review verdict in attempt_events");
    let head_after_review = String::from_utf8(
        Command::new("git")
            .current_dir(&ws_path)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(head_before_review, head_after_review, "review MUST NOT commit or modify workspace");
    assert_eq!(
        state.kernel.lock().await.attempts[&ade_proto::AttemptId(aid)].state,
        ade_proto::AttemptState::WaitingHuman,
        "review MUST NOT change AttemptState"
    );

    // Wait briefly for ActiveReviewGuard drop cleanup
    for _ in 0..20 {
        if !state.active_reviews.lock().await.contains(&aid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 7. Test successful follow-up after WaitingHuman -> Turn 2 executes & completes
    let fu_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{aid}/followup"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "prompt": "Add turn 2 details" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(fu_resp.status(), StatusCode::OK);
    let fu_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(fu_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(fu_json["ok"], true);
    assert_eq!(fu_json["attempt_id"], aid);
    assert_eq!(fu_json["turn_id"], 2);
    assert_eq!(fu_json["driver"], "mock");

    let mut turn2_done = false;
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
        let vj: serde_json::Value =
            serde_json::from_slice(&to_bytes(v_resp.into_body(), 256 * 1024).await.unwrap())
                .unwrap();
        let turns = vj["attempt_meta"][aid.to_string()]["turns_used"]
            .as_u64()
            .unwrap_or(0);
        let stopped = vj["attempt_drivers"][aid.to_string()] == "ConfirmedStopped";
        let has_user_evt = vj["attempt_events"][aid.to_string()]
            .as_array()
            .map(|arr| arr.iter().any(|e| e["kind"] == "user"))
            .unwrap_or(false);
        if turns >= 2 && stopped && has_user_evt {
            turn2_done = true;
            break;
        }
    }
    assert!(turn2_done, "expected follow-up turn 2 to complete and record structured events");
    assert!(
        ws_path.join(format!("tomo-attempt-{aid}-turn-2.md")).exists(),
        "expected turn 2 mock artifact in workspace"
    );

    // 8. Verify kernel `resume_attempt_for_followup` rejects disallowed states & missing/quarantined leases
    {
        let mut k = state.kernel.lock().await;
        for disallowed in [
            ade_proto::AttemptState::Executing,
            ade_proto::AttemptState::Verifying,
            ade_proto::AttemptState::Cancelling,
            ade_proto::AttemptState::Integrated,
            ade_proto::AttemptState::Cancelled,
        ] {
            k.attempts.get_mut(&ade_proto::AttemptId(aid)).unwrap().state = disallowed;
            let authority =
                common::human_followup(&mut k, ade_proto::AttemptId(aid), "nope");
            let err = k
                .resume_attempt_for_followup(authority, ade_proto::AttemptId(aid), "nope", 999)
                .unwrap_err();
            assert!(
                err.to_string().contains("cannot resume for follow-up"),
                "expected InvalidState for {disallowed:?}, got {err}"
            );
        }
        // Quarantined workspace MUST also be rejected even from WaitingHuman
        k.attempts.get_mut(&ade_proto::AttemptId(aid)).unwrap().state =
            ade_proto::AttemptState::WaitingHuman;

        // F-09: Exhausted turn budget & wall-clock budget & spec_revision drift MUST be rejected
        let orig_turns = k.attempts[&ade_proto::AttemptId(aid)].turns_used;
        let max_turns = k.attempts[&ade_proto::AttemptId(aid)].max_turns;
        k.attempts.get_mut(&ade_proto::AttemptId(aid)).unwrap().turns_used = max_turns;
        let authority =
            common::human_followup(&mut k, ade_proto::AttemptId(aid), "over turns");
        let tb_err = k
            .resume_attempt_for_followup(authority, ade_proto::AttemptId(aid), "over turns", 1000)
            .unwrap_err();
        assert!(tb_err.to_string().contains("turn budget"), "got: {tb_err}");
        k.attempts.get_mut(&ade_proto::AttemptId(aid)).unwrap().turns_used = orig_turns;

        let orig_wall = k.attempts[&ade_proto::AttemptId(aid)].active_wall_ms;
        let wall_cap = k.attempts[&ade_proto::AttemptId(aid)].active_wall_timeout_ms;
        k.attempts.get_mut(&ade_proto::AttemptId(aid)).unwrap().active_wall_ms = wall_cap;
        let authority =
            common::human_followup(&mut k, ade_proto::AttemptId(aid), "over wall");
        let wb_err = k
            .resume_attempt_for_followup(authority, ade_proto::AttemptId(aid), "over wall", 1001)
            .unwrap_err();
        assert!(wb_err.to_string().contains("wall-clock budget"), "got: {wb_err}");
        k.attempts.get_mut(&ade_proto::AttemptId(aid)).unwrap().active_wall_ms = orig_wall;

        // F-11: Stale/mismatched CommentAndReject request_id MUST be rejected
        let rejection = common::decide(
            &mut k,
            &ade_policy::arbiter::CommentAndReject {
                attempt_id: ade_proto::AttemptId(aid),
                request_id: ade_proto::RequestId(9999),
                comment: "stale".into(),
                fail_attempt: false,
            },
        );
        let stale_rej = k
            .comment_and_reject(
                rejection,
                ade_proto::AttemptId(aid),
                ade_proto::RequestId(9999),
                "stale".into(),
                false,
                1002,
            )
            .unwrap_err();
        assert!(
            stale_rej.to_string().contains("stale or mismatched"),
            "got: {stale_rej}"
        );

        let ws_id = k.attempts[&ade_proto::AttemptId(aid)].workspace_id.unwrap();
        k.workspaces.mark_quarantined(ws_id).unwrap();
        let authority =
            common::human_followup(&mut k, ade_proto::AttemptId(aid), "nope");
        let q_err = k
            .resume_attempt_for_followup(authority, ade_proto::AttemptId(aid), "nope", 1003)
            .unwrap_err();
        assert!(
            q_err.to_string().contains("Quarantined"),
            "expected Quarantined rejection, got {q_err}"
        );
    }

    // 9. F-03(A) & F-04(1)/(2): Abort while UnknownQuarantined MUST return confirmed_stopped=false
    // and keep UnknownQuarantined sticky (never silently releasing lease or resetting to Idle).
    state.attempt_ops.lock().unwrap().insert(
        ade_proto::AttemptId(aid),
        ade_kernel::server::AttemptOpState::UnknownQuarantined,
    );
    let abort_q = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/command")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_string(&KernelCommand::Abort {
                        attempt_id: ade_proto::AttemptId(aid),
                        reason: "test sticky quarantine".into(),
                    })
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(abort_q.status(), StatusCode::OK);
    let abort_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(abort_q.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(abort_json["confirmed_stopped"], false);
    assert_eq!(
        state
            .attempt_ops
            .lock()
            .unwrap()
            .get(&ade_proto::AttemptId(aid))
            .copied(),
        Some(ade_kernel::server::AttemptOpState::UnknownQuarantined)
    );
}

#[tokio::test]
async fn settings_api_persistence_validation_redetect_and_auto_review() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let tomo_home = tmp.path().join("tomo-home");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    let layout = WorkspaceLayout::resolve(&repo, Some(&tomo_home), None, None).unwrap();
    let kernel =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 4).unwrap();
    let settings_path = tomo_home.join("config").join("settings.json");
    let mut initial_settings = ade_kernel::settings::load_settings(&settings_path);
    initial_settings.automation = ade_kernel::settings::AutomationSettings::manual();

    let port = 49215u16;
    let token = generate_session_token();
    let state = AppState::new_with_settings(
        kernel,
        token.clone(),
        port,
        "echo".into(),
        "alice".into(),
        initial_settings,
        settings_path.clone(),
    );
    let _pump = spawn_projector_pump(state.clone());
    let app = bound_router_for_legacy_test(state.clone());

    // 1. GET /api/v1/query/settings returns defaults, path, detected lists, and kernel locks
    let get_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/query/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_resp.status(), StatusCode::OK);
    let get_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(get_resp.into_body(), 256 * 1024).await.unwrap()).unwrap();
    assert_eq!(get_json["settings"]["language"], "auto");
    assert_eq!(get_json["settings"]["theme"], "dark");
    assert_eq!(get_json["settings"]["workflows"].as_array().unwrap().len(), 5);
    assert_eq!(
        get_json["settings_path"].as_str().unwrap(),
        settings_path.to_string_lossy()
    );
    assert!(get_json["installed_clis"].is_array());
    assert!(get_json["detected_editors"].is_array());
    assert_eq!(get_json["kernel_locks"]["untrusted_min_sandbox"], "native");
    assert_eq!(get_json["kernel_locks"]["zero_verify_merge_forbidden"], true);
    assert_eq!(get_json["kernel_locks"]["offline_verify_no_proxy"], true);

    // 2. PUT /api/v1/arbiter/settings without token -> 401
    let mut payload = get_json["settings"].clone();
    let unauth_put = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/arbiter/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth_put.status(), StatusCode::UNAUTHORIZED);

    // 3. PUT /api/v1/arbiter/settings with forbidden `sh` verify program -> 400
    let mut bad_payload = payload.clone();
    bad_payload["default_verify_program"] = serde_json::json!("sh");
    let bad_put = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/arbiter/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(bad_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_put.status(), StatusCode::BAD_REQUEST);

    // 4. PUT /api/v1/arbiter/settings with valid payload -> persists atomically & reloads from disk
    payload["language"] = serde_json::json!("zh-CN");
    payload["theme"] = serde_json::json!("light");
    payload["max_concurrency"] = serde_json::json!(6);
    payload["http_proxy"] = serde_json::json!("http://127.0.0.1:7890");
    payload["default_verify_program"] = serde_json::json!("test");
    payload["default_verify_args"] = serde_json::json!(["-f", "app.txt"]);

    let ok_put = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/arbiter/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_put.status(), StatusCode::OK);
    let ok_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(ok_put.into_body(), 256 * 1024).await.unwrap()).unwrap();
    assert_eq!(ok_json["ok"], true);
    assert_eq!(ok_json["settings"]["language"], "zh-CN");
    assert_eq!(ok_json["settings"]["max_concurrency"], 6);

    assert!(settings_path.exists(), "settings.json must be written to disk");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&settings_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "settings.json must have 0600 permissions");
    }
    let reloaded = ade_kernel::settings::load_settings(&settings_path);
    assert_eq!(reloaded.language, "zh-CN");
    assert_eq!(reloaded.theme, "light");
    assert_eq!(reloaded.max_concurrency, 6);
    assert_eq!(reloaded.http_proxy, "http://127.0.0.1:7890");
    assert_eq!(reloaded.default_verify_program, "test");
    assert_eq!(reloaded.default_verify_args, vec!["-f", "app.txt"]);

    // 4b. Direct API keys are write-only over HTTP, preserved on empty string, cleared via sentinel.
    payload["api_providers"] = serde_json::json!({
        "openai": { "enabled": true, "api_key": "sk-proj-secret-4321", "base_url": "", "model": "gpt-5.4", "reasoning_effort": "high" },
        "anthropic": { "enabled": false, "api_key": "", "base_url": "", "model": "claude-sonnet-4-6", "reasoning_effort": "medium" },
        "gemini": { "enabled": false, "api_key": "", "base_url": "", "model": "gemini-2.5-pro", "reasoning_effort": "medium" },
        "deepseek": { "enabled": false, "api_key": "", "base_url": "", "model": "deepseek-reasoner", "reasoning_effort": "medium" }
    });
    let api_put = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/arbiter/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(api_put.status(), StatusCode::OK);
    let api_put_body = to_bytes(api_put.into_body(), 256 * 1024).await.unwrap();
    let api_put_str = String::from_utf8_lossy(&api_put_body);
    assert!(!api_put_str.contains("sk-proj-secret-4321"), "PUT response must never echo raw API key");
    let api_put_json: serde_json::Value = serde_json::from_slice(&api_put_body).unwrap();
    assert_eq!(api_put_json["api_provider_status"]["openai"]["ready"], true);
    assert_eq!(api_put_json["api_provider_status"]["openai"]["key_hint"], "sk-p•••4321");
    assert!(api_put_json["ready_api_providers"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "openai_api"));

    let pub_get = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/query/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let pub_str = String::from_utf8_lossy(&to_bytes(pub_get.into_body(), 256 * 1024).await.unwrap()).to_string();
    assert!(!pub_str.contains("sk-proj-secret-4321"), "public GET must never leak raw API key");
    assert!(!pub_str.contains("sk-p•••4321"), "public GET must not reveal key_hint");

    // Empty api_key preserves saved key; sentinel clears it.
    payload["api_providers"]["openai"]["api_key"] = serde_json::json!("");
    let keep_put = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/arbiter/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(keep_put.status(), StatusCode::OK);
    assert_eq!(
        ade_kernel::settings::load_settings(&settings_path).api_providers.openai.api_key,
        "sk-proj-secret-4321"
    );

    payload["api_providers"]["openai"]["api_key"] = serde_json::json!(ade_kernel::settings::API_KEY_CLEAR_SENTINEL);
    let clear_put = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/arbiter/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(clear_put.status(), StatusCode::OK);
    assert!(ade_kernel::settings::load_settings(&settings_path)
        .api_providers
        .openai
        .api_key
        .is_empty());

    // 5. POST /api/v1/arbiter/settings/redetect enforces auth & refreshes CLI/editor lists
    let unauth_redetect = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/settings/redetect")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth_redetect.status(), StatusCode::UNAUTHORIZED);

    let ok_redetect = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/settings/redetect")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_redetect.status(), StatusCode::OK);
    let rd_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(ok_redetect.into_body(), 256 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(rd_json["ok"], true);
    assert!(rd_json["installed_clis"].is_array());
    assert!(rd_json["detected_editors"].is_array());

    // 6. Legacy `auto_review: true` JSON field on task creation is accepted and ignored cleanly;
    //    no automatic review runs without the policy auto_merge flow.
    let task_resp = app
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
                        "title": "Legacy auto_review ignored task",
                        "prompt": "Generate summary without legacy auto-review",
                        "driver": "mock",
                        "sandbox_tier": test_sandbox_tier(),
                        "auto_review": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(task_resp.status(), StatusCode::OK);
    let task_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(task_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let aid = task_json["attempt_ids"][0].as_u64().unwrap();

    let mut saw_assistant = false;
    for _ in 0..50 {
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
        let vj: serde_json::Value =
            serde_json::from_slice(&to_bytes(v_resp.into_body(), 256 * 1024).await.unwrap())
                .unwrap();
        if let Some(evts) = vj["attempt_events"][aid.to_string()].as_array() {
            if evts.iter().any(|e| e["kind"] == "assistant") {
                saw_assistant = true;
                let has_review = evts.iter().any(|e| e["kind"] == "review");
                assert!(!has_review, "legacy auto_review must be ignored");
                break;
            }
        }
    }
    assert!(saw_assistant, "mock task should finish its turn cleanly");
    assert_eq!(
        state.kernel.lock().await.attempts[&ade_proto::AttemptId(aid)].state,
        ade_proto::AttemptState::WaitingHuman
    );

    // 6b. F-04(A): Pre-set `review_cancel_requested` (simulating Abort racing before reviewer
    // handle registration) -> POST /review MUST reject with 409, NOT spawn, clear the flag,
    // and return attempt_ops cleanly to Idle!
    state
        .review_cancel_requested
        .lock()
        .unwrap()
        .insert(ade_proto::AttemptId(aid));
    let cancel_race_rev = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{aid}/review"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "reviewer_driver": "mock" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cancel_race_rev.status(), StatusCode::CONFLICT);
    assert!(!state
        .review_cancel_requested
        .lock()
        .unwrap()
        .contains(&ade_proto::AttemptId(aid)));
    assert_eq!(
        state
            .attempt_ops
            .lock()
            .unwrap()
            .get(&ade_proto::AttemptId(aid))
            .copied(),
        Some(ade_kernel::server::AttemptOpState::Idle)
    );

    // 7. F-01: Public GET /api/v1/query/settings MUST redact proxy credentials, while
    // authenticated GET /api/v1/arbiter/settings returns full unredacted credentials (and rejects unauth -> 401).
    let mut cred_payload = ok_json["settings"].clone();
    cred_payload["http_proxy"] = serde_json::json!("http://alice:supersecret@127.0.0.1:7890");
    cred_payload["https_proxy"] = serde_json::json!("https://bob:topsecret@127.0.0.1:7891");
    let put_cred = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/arbiter/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(cred_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put_cred.status(), StatusCode::OK);

    let pub_get = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/query/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pub_get.status(), StatusCode::OK);
    let pub_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(pub_get.into_body(), 256 * 1024).await.unwrap()).unwrap();
    assert_eq!(pub_json["settings"]["http_proxy"], "http://***@127.0.0.1:7890");
    assert_eq!(pub_json["settings"]["https_proxy"], "https://***@127.0.0.1:7891");
    assert!(!pub_json.to_string().contains("supersecret"));
    assert!(!pub_json.to_string().contains("topsecret"));

    let unauth_arbiter_get = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/arbiter/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth_arbiter_get.status(), StatusCode::UNAUTHORIZED);

    let auth_arbiter_get = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/arbiter/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(auth_arbiter_get.status(), StatusCode::OK);
    let auth_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(auth_arbiter_get.into_body(), 256 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(
        auth_json["settings"]["http_proxy"],
        "http://alice:supersecret@127.0.0.1:7890"
    );

    // 8. F-05: Forbidden verify programs (`echo`, `python3`) rejected on PUT /api/v1/arbiter/settings
    for bad_prog in ["echo", "python3"] {
        let mut p = cred_payload.clone();
        p["default_verify_program"] = serde_json::json!(bad_prog);
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/v1/arbiter/settings")
                    .header(header::HOST, format!("127.0.0.1:{port}"))
                    .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                    .header("x-ade-arbiter-token", &token)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(p.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "expected {bad_prog} rejected");
    }

    // 9. F-04: Review MUST be rejected (409) when attempt is Cancelled OR workspace is not Leased!
    let ws_id = {
        let k = state.kernel.lock().await;
        k.attempts[&ade_proto::AttemptId(aid)].workspace_id.unwrap()
    };
    {
        let mut k = state.kernel.lock().await;
        let abort = common::human_abort(&mut k, ade_proto::AttemptId(aid));
        k.abort_attempt_with_stop_confirmation(abort, ade_proto::AttemptId(aid), true, 9999)
            .unwrap();
    }
    let rev_cancelled = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{aid}/review"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::json!({ "reviewer_driver": "mock" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rev_cancelled.status(), StatusCode::CONFLICT);

    // Repeating Abort on an already-terminal (Cancelled) attempt returns already_terminal: true cleanly.
    let abort_again = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/command")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "kind": "Abort",
                        "attempt_id": aid,
                        "reason": "duplicate abort"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(abort_again.status(), StatusCode::OK);
    let abort_body = axum::body::to_bytes(abort_again.into_body(), usize::MAX)
        .await
        .unwrap();
    let abort_json: serde_json::Value = serde_json::from_slice(&abort_body).unwrap();
    assert_eq!(abort_json["ok"], serde_json::json!(true));
    assert_eq!(abort_json["already_terminal"], serde_json::json!(true));

    // Even if AttemptState were WaitingHuman, a Retained workspace MUST still be rejected with 409!
    {
        let mut k = state.kernel.lock().await;
        k.attempts.get_mut(&ade_proto::AttemptId(aid)).unwrap().state =
            ade_proto::AttemptState::WaitingHuman;
        assert_eq!(
            k.workspaces.state(ws_id),
            Some(ade_proto::WorkspaceState::Retained)
        );
    }
    let rev_retained = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{aid}/review"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::json!({ "reviewer_driver": "mock" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        rev_retained.status(),
        StatusCode::CONFLICT,
        "review MUST reject workspace in Retained state"
    );

    // 10. F-10: Invalid editor spec MUST fail with 400 BEFORE human_takeover is invoked,
    // AND a failing launch after human_takeover MUST roll back the takeover lease to Retained!
    {
        state.settings.write().await.editor = "app:-n".to_string();
    }
    let bad_ed_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/open-editor")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "workspace_id": ws_id.0, "mode": "take_over" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_ed_resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        state.kernel.lock().await.workspaces.state(ws_id),
        Some(ade_proto::WorkspaceState::Retained),
        "invalid editor spec MUST reject BEFORE calling human_takeover"
    );

    // Nonexistent editor binary passes parse_editor_spec, takes over workspace, fails spawn -> 500,
    // and MUST roll back human_takeover via human_return back to Retained!
    {
        state.settings.write().await.editor = "/nonexistent/tomo-missing-editor-bin".to_string();
    }
    let fail_launch_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/open-editor")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "workspace_id": ws_id.0, "mode": "take_over" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(fail_launch_resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        state.kernel.lock().await.workspaces.state(ws_id),
        Some(ade_proto::WorkspaceState::Retained),
        "failed editor launch MUST roll back human_takeover lease to Retained"
    );

    // Because takeover was rolled back on spawn failure, a subsequent valid takeover (`echo`) succeeds!
    {
        state.settings.write().await.editor = "echo".to_string();
    }
    let ok_takeover_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/open-editor")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "workspace_id": ws_id.0, "mode": "take_over" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        ok_takeover_resp.status(),
        StatusCode::OK,
        "takeover lease MUST have been rolled back when prior editor spawn failed"
    );
    assert_eq!(
        state.kernel.lock().await.workspaces.state(ws_id),
        Some(ade_proto::WorkspaceState::Leased)
    );

    // 11. F-06 & F-09: Symlinked & oversized settings.json rejected cleanly on load/save
    let sym_dir = tmp.path().join("sym-test");
    fs::create_dir_all(&sym_dir).unwrap();
    let oversized_path = sym_dir.join("oversized.json");
    fs::write(
        &oversized_path,
        format!(
            "{{\"language\":\"zh-CN\",\"http_proxy\":\"{}\"}}",
            "x".repeat((ade_kernel::MAX_SETTINGS_BYTES as usize) + 128)
        ),
    )
    .unwrap();
    assert_eq!(
        ade_kernel::settings::load_settings(&oversized_path).language,
        "auto",
        "oversized settings file MUST fall back to defaults"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let sym_settings = sym_dir.join("sym-settings.json");
        symlink(&settings_path, &sym_settings).unwrap();
        assert_eq!(
            ade_kernel::settings::load_settings(&sym_settings).language,
            "auto",
            "symlinked settings.json MUST be refused via O_NOFOLLOW"
        );
        assert!(
            ade_kernel::settings::save_settings_atomic(
                &sym_settings,
                &ade_kernel::UserSettings::default()
            )
            .is_err(),
            "save_settings_atomic MUST refuse symlink target"
        );
    }
}

#[tokio::test]
async fn cli_default_rejects_tauri_origin() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    let kernel = Kernel::new(
        RepoId(1),
        repo,
        &tmp.path().join("state"),
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let port = 49301u16;
    let token = generate_session_token();
    let state = AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into());
    assert!(
        !state.allow_tauri_origin,
        "AppState::new MUST default allow_tauri_origin to false"
    );
    let app = bound_router_for_legacy_test(state);

    for tauri_origin in ["tauri://localhost", "http://tauri.localhost"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/arbiter/settings")
                    .header(header::HOST, format!("127.0.0.1:{port}"))
                    .header(header::ORIGIN, tauri_origin)
                    .header("x-ade-arbiter-token", &token)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "CLI default MUST reject Origin {tauri_origin} with 403"
        );
        assert!(
            resp.headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .is_none(),
            "CLI default MUST NOT emit CORS headers"
        );

        let preflight = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("OPTIONS")
                    .uri("/api/v1/arbiter/tasks")
                    .header(header::HOST, format!("127.0.0.1:{port}"))
                    .header(header::ORIGIN, tauri_origin)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(
            preflight.status(),
            StatusCode::NO_CONTENT,
            "CLI default MUST NOT serve Tauri CORS preflight"
        );
        assert!(
            preflight
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .is_none(),
            "CLI default preflight MUST NOT emit Access-Control-Allow-Origin"
        );
    }
}

#[tokio::test]
async fn tauri_origin_opt_in_accepts_tauri_cors_and_enforces_security() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    let kernel = Kernel::new(
        RepoId(1),
        repo,
        &tmp.path().join("state"),
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let port = 49302u16;
    let token = generate_session_token();
    let state =
        AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into()).with_tauri_origin();
    assert!(state.allow_tauri_origin);
    let app = bound_router_for_legacy_test(state);

    for tauri_origin in ["tauri://localhost", "http://tauri.localhost"] {
        // 1. OPTIONS preflight returns 204 with exact echoed allowed origin (never *)
        let preflight = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("OPTIONS")
                    .uri("/api/v1/arbiter/tasks")
                    .header(header::HOST, format!("127.0.0.1:{port}"))
                    .header(header::ORIGIN, tauri_origin)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            preflight
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(tauri_origin)
        );
        assert_eq!(
            preflight
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
                .and_then(|v| v.to_str().ok()),
            Some("Content-Type, X-ADE-Arbiter-Token, X-TOMO-Repo, X-TOMO-Filename, X-Tomo-Repo-Instance, X-Tomo-Mount-Gen")
        );
        assert_eq!(
            preflight
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_METHODS)
                .and_then(|v| v.to_str().ok()),
            Some("GET, POST, PUT, DELETE, OPTIONS")
        );
        assert_eq!(
            preflight
                .headers()
                .get(header::VARY)
                .and_then(|v| v.to_str().ok()),
            Some("Origin")
        );

        // 2. Normal authenticated request succeeds with exact echoed ACAO + Vary: Origin
        let auth_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/arbiter/settings")
                    .header(header::HOST, format!("127.0.0.1:{port}"))
                    .header(header::ORIGIN, tauri_origin)
                    .header("x-ade-arbiter-token", &token)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(auth_resp.status(), StatusCode::OK);
        assert_eq!(
            auth_resp
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(tauri_origin)
        );
        assert_eq!(
            auth_resp
                .headers()
                .get(header::VARY)
                .and_then(|v| v.to_str().ok()),
            Some("Origin")
        );

        // 3. Normal read-only query also receives exact echoed ACAO + Vary: Origin
        let query_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/query/views")
                    .header(header::HOST, format!("127.0.0.1:{port}"))
                    .header(header::ORIGIN, tauri_origin)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(query_resp.status(), StatusCode::OK);
        assert_eq!(
            query_resp
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(tauri_origin)
        );
        assert_eq!(
            query_resp
                .headers()
                .get(header::VARY)
                .and_then(|v| v.to_str().ok()),
            Some("Origin")
        );
    }

    // 4. Arbitrary Origin MUST still be rejected with 403 and NEVER echoed in ACAO
    let evil_preflight = app
        .clone()
        .oneshot(
            Request::builder()
                .method("OPTIONS")
                .uri("/api/v1/arbiter/tasks")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, "https://evil.example")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(evil_preflight.status(), StatusCode::NO_CONTENT);
    assert!(evil_preflight
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .is_none());

    let evil_req = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/arbiter/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, "https://evil.example")
                .header("x-ade-arbiter-token", &token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(evil_req.status(), StatusCode::FORBIDDEN);
    assert!(evil_req
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .is_none());

    // 5. Missing token with Tauri Origin MUST still fail with 401
    let no_token = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/arbiter/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, "tauri://localhost")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_token.status(), StatusCode::UNAUTHORIZED);

    // 6. Forged Host with Tauri Origin MUST still fail with 403
    let bad_host = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/arbiter/settings")
                .header(header::HOST, "evil.attacker.com")
                .header(header::ORIGIN, "tauri://localhost")
                .header("x-ade-arbiter-token", &token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_host.status(), StatusCode::FORBIDDEN);
}

#[test]
fn ensure_settings_config_dir_creates_private_dir_and_seatbelt_subpath_deny() {
    let tmp = TempDir::new().unwrap();
    let cfg_dir = tmp.path().join("config");
    let settings_path = cfg_dir.join("settings.json");
    assert!(!cfg_dir.exists());

    let ensured = ade_kernel::ensure_settings_config_dir(&settings_path)
        .expect("ensure_settings_config_dir must create config dir");
    assert!(cfg_dir.is_dir(), "config/ directory must exist");
    assert!(ensured.is_dir(), "returned canonical config dir must exist");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&cfg_dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "config/ directory must be chmod 0700 on Unix");
    }

    let deny_paths = ade_kernel::canonical_settings_deny_paths(&settings_path);
    assert!(
        deny_paths.iter().any(|p| p == &ensured && p.is_dir()),
        "canonical_settings_deny_paths must include existing config/ directory: {deny_paths:?}"
    );

    // Dedicated fallback `tomo-config/` dir is also handled cleanly as a subpath deny dir.
    let fallback_dir = tmp.path().join("tomo-config");
    let fallback_path = fallback_dir.join("settings.json");
    let fallback_ensured = ade_kernel::ensure_settings_config_dir(&fallback_path)
        .expect("ensure_settings_config_dir must create tomo-config dir");
    assert!(fallback_dir.is_dir());
    let fallback_deny = ade_kernel::canonical_settings_deny_paths(&fallback_path);
    assert!(fallback_deny
        .iter()
        .any(|p| p == &fallback_ensured && p.is_dir()));

    // Verify load_settings eagerly creates config/ even before first PUT /settings.
    let eager_base = tmp.path().join("eager-home");
    let eager_settings_path = eager_base.join("config").join("settings.json");
    assert!(!eager_base.join("config").exists());
    let loaded = ade_kernel::load_settings(&eager_settings_path);
    assert_eq!(loaded.language, "auto");
    assert!(eager_base.join("config").is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(eager_base.join("config"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
    }

    // Verify Seatbelt compiles subpath deny rules BEFORE settings.json exists on macOS.
    #[cfg(target_os = "macos")]
    {
        let sb = ade_harness::sandbox::MacOsSeatbeltSandbox;
        let spec = ade_harness::sandbox::CommandSpec {
            program: "/usr/bin/true".into(),
            args: vec![],
            cwd: tmp.path().to_path_buf(),
            env_allowlist: Default::default(),
            network_allowed: false,
            writable_paths: vec![],
            denied_read_paths: deny_paths.clone(),
            kernel_port: None,
            read_only_cwd: false,
            read_only_paths: vec![],
            auto_system_proxy: false,
            proxy_env_overrides: Default::default(),
        };
        let profile = sb.build_profile(&spec).expect("build Seatbelt profile");
        let ensured_str = ensured.to_string_lossy();
        assert!(
            profile.contains(&format!("(deny file-read* (subpath \"{ensured_str}\"))")),
            "Seatbelt profile must deny file-read* subpath on config/: {profile}"
        );
        assert!(
            profile.contains(&format!("(deny file-write* (subpath \"{ensured_str}\"))")),
            "Seatbelt profile must deny file-write* subpath on config/: {profile}"
        );
    }

    // Symlinked config/ directory MUST be refused on Unix.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let real_target = tmp.path().join("real-target");
        fs::create_dir_all(&real_target).unwrap();
        let sym_base = tmp.path().join("sym-home");
        fs::create_dir_all(&sym_base).unwrap();
        symlink(&real_target, sym_base.join("config")).unwrap();
        assert!(
            ade_kernel::ensure_settings_config_dir(&sym_base.join("config").join("settings.json"))
                .is_err(),
            "ensure_settings_config_dir MUST refuse symlinked config/ dir"
        );
    }
}

#[tokio::test]
async fn bot_teammate_profiles_bind_attempt_metadata_and_reviewer_bot() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let tomo_home = tmp.path().join("tomo-home");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    let layout = WorkspaceLayout::resolve(&repo, Some(&tomo_home), None, None).unwrap();
    let kernel =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    let port = 49305u16;
    let token = generate_session_token();
    let state = AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into());
    let _pump = spawn_projector_pump(state.clone());
    let app = bound_router_for_legacy_test(state.clone());

    // 1. Default settings expose the 4 built-in Bots
    let settings_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/query/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(settings_resp.status(), StatusCode::OK);
    let settings_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(settings_resp.into_body(), 256 * 1024).await.unwrap(),
    )
    .unwrap();
    let bots = settings_json["settings"]["bots"].as_array().unwrap();
    assert_eq!(bots.len(), 3);
    assert_eq!(bots[0]["id"], "bot-arch");
    assert_eq!(bots[1]["id"], "bot-codex");
    assert_eq!(bots[2]["id"], "bot-ui");

    // Register an offline mock Bot strictly inside this test fixture.
    {
        let mut s = state.settings.write().await;
        s.bots.push(ade_kernel::settings::BotProfile {
            id: "bot-mock".to_string(),
            name: "演练".to_string(),
            role: "离线助手".to_string(),
            avatar: "avatar-mock".to_string(),
            driver: "mock".to_string(),
            sandbox_tier: "native".to_string(),
            persona_prompt: String::new(),
            enabled: true,
            builtin: false,
            default_repo_path: None,
            allowed_repo_paths: Vec::new(),
            skills: Vec::new(),
            model_override: String::new(),
            reasoning_effort: String::new(),
            soft_context_budget: None,
            disabled_builtin_skills: Vec::new(),
        });
    }

    // 2. Creating a task with unknown bot_id -> 400
    let bad_bot_resp = app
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
                        "title": "Unknown bot",
                        "prompt": "test",
                        "bot_ids": ["bot-does-not-exist"],
                        "sandbox_tier": test_sandbox_tier()
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_bot_resp.status(), StatusCode::BAD_REQUEST);

    // 3. Creating a task with bot_ids: ["bot-mock"] derives driver="mock" & maps bot metadata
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
                        "title": "Bot rehearsal",
                        "prompt": "Verify bot ownership metadata",
                        "bot_ids": ["bot-mock"],
                        "sandbox_tier": test_sandbox_tier()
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
    let wid = create_json["work_item_id"].as_u64().unwrap();
    let aid = create_json["attempt_ids"][0].as_u64().unwrap();

    // F-08: Conflicting explicit driver / drivers MUST be rejected with 400
    let conflict_drivers_resp = app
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
                        "title": "Conflicting drivers",
                        "prompt": "test",
                        "bot_ids": ["bot-mock"],
                        "drivers": ["claude"],
                        "sandbox_tier": test_sandbox_tier()
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(conflict_drivers_resp.status(), StatusCode::BAD_REQUEST);

    let conflict_singular_resp = app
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
                        "title": "Conflicting singular driver",
                        "prompt": "test",
                        "bot_ids": ["bot-mock"],
                        "driver": "claude",
                        "sandbox_tier": test_sandbox_tier()
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(conflict_singular_resp.status(), StatusCode::BAD_REQUEST);

    // F-08: When BOTH `drivers` (matching) AND singular `driver` (conflicting with drivers[0])
    // are sent, reject 400!
    let conflict_both_resp = app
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
                        "title": "Conflicting singular alongside matching drivers",
                        "prompt": "test",
                        "bot_ids": ["bot-mock"],
                        "drivers": ["mock"],
                        "driver": "claude",
                        "sandbox_tier": test_sandbox_tier()
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(conflict_both_resp.status(), StatusCode::BAD_REQUEST);

    // F-08: Heterogeneous Compare MUST succeed both when singular `driver` is omitted and when
    // it equals `drivers[0]`, and MUST reject when singular `driver` conflicts with `drivers[0]`.
    let hetero_omitted = app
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
                        "title": "Heterogeneous compare omitted driver",
                        "prompt": "test",
                        "bot_ids": ["bot-arch", "bot-codex"],
                        "drivers": ["claude", "codex"],
                        "best_of_n": 2,
                        "depends_on": [wid],
                        "sandbox_tier": test_sandbox_tier()
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(
        hetero_omitted.status(),
        StatusCode::BAD_REQUEST,
        "heterogeneous compare without singular driver must not return 400"
    );
    let hetero_match_primary = app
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
                        "title": "Heterogeneous compare matching primary driver",
                        "prompt": "test",
                        "bot_ids": ["bot-arch", "bot-codex"],
                        "driver": "claude",
                        "drivers": ["claude", "codex"],
                        "best_of_n": 2,
                        "depends_on": [wid],
                        "sandbox_tier": test_sandbox_tier()
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(
        hetero_match_primary.status(),
        StatusCode::BAD_REQUEST,
        "heterogeneous compare with driver == drivers[0] must not return 400"
    );
    let hetero_conflict_primary = app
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
                        "title": "Heterogeneous compare conflicting primary driver",
                        "prompt": "test",
                        "bot_ids": ["bot-arch", "bot-codex"],
                        "driver": "mock",
                        "drivers": ["claude", "codex"],
                        "best_of_n": 2,
                        "sandbox_tier": test_sandbox_tier()
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(hetero_conflict_primary.status(), StatusCode::BAD_REQUEST);

    // F-14: Bounded poll loop instead of fixed sleep for turn completion + Idle op state
    let mut views_json = serde_json::Value::Null;
    let mut turn_settled = false;
    for _ in 0..60 {
        let is_idle = state
            .attempt_ops
            .lock()
            .unwrap()
            .get(&ade_proto::AttemptId(aid))
            .copied()
            == Some(ade_kernel::server::AttemptOpState::Idle);
        let views_resp = app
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
        views_json = serde_json::from_slice(
            &to_bytes(views_resp.into_body(), 256 * 1024).await.unwrap(),
        )
        .unwrap();
        if is_idle
            && views_json["attempt_meta"][aid.to_string()]["turns_used"]
                .as_u64()
                .unwrap_or(0)
                >= 1
        {
            turn_settled = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(turn_settled, "bot attempt did not settle within poll window");
    let meta = &views_json["attempt_meta"][aid.to_string()];
    assert_eq!(meta["driver"], "mock");
    assert_eq!(meta["bot_id"], "bot-mock");
    assert_eq!(meta["bot_name"], "演练");
    assert_eq!(meta["bot_role"], "离线助手");
    assert_eq!(meta["bot_avatar"], "avatar-mock");
    let updated_before_review = meta["updated_at_ms"].as_u64().unwrap();
    assert!(updated_before_review >= meta["started_at_ms"].as_u64().unwrap());
    assert!(updated_before_review > 0);

    // F-08: Conflicting reviewer_bot_id + reviewer_driver MUST be rejected with 400
    let conflict_rev = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{aid}/review"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "reviewer_bot_id": "bot-mock",
                        "reviewer_driver": "claude"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(conflict_rev.status(), StatusCode::BAD_REQUEST);

    // 4. Review with reviewer_bot_id: "bot-mock" derives driver="mock" and records reviewer_bot_id
    let rev_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{aid}/review"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "reviewer_bot_id": "bot-mock" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rev_resp.status(), StatusCode::OK);
    let rev_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(rev_resp.into_body(), 64 * 1024).await.unwrap(),
    )
    .unwrap();
    assert_eq!(rev_json["reviewer_driver"], "mock");
    assert_eq!(rev_json["reviewer_bot_id"], "bot-mock");

    // F-14: Bounded poll loop waiting for review completion
    let mut views_after_json = serde_json::Value::Null;
    let mut review_settled = false;
    for _ in 0..60 {
        let is_idle = state
            .attempt_ops
            .lock()
            .unwrap()
            .get(&ade_proto::AttemptId(aid))
            .copied()
            == Some(ade_kernel::server::AttemptOpState::Idle);
        let views_after = app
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
        views_after_json = serde_json::from_slice(
            &to_bytes(views_after.into_body(), 256 * 1024).await.unwrap(),
        )
        .unwrap();
        let active_empty = views_after_json["active_reviews"]
            .as_array()
            .map(|a| a.is_empty())
            .unwrap_or(false);
        if is_idle && active_empty {
            review_settled = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(review_settled, "review did not settle within poll window");
    let meta_after = &views_after_json["attempt_meta"][aid.to_string()];
    assert_eq!(meta_after["reviewer_bot_id"], "bot-mock");
    assert!(meta_after["updated_at_ms"].as_u64().unwrap() >= updated_before_review);

    // 5. F-09: Subsequent non-bot review MUST clear stale reviewer_bot_id
    let plain_rev = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{aid}/review"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "reviewer_driver": "mock" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(plain_rev.status(), StatusCode::OK);
    let mut plain_review_settled = false;
    for _ in 0..60 {
        let is_idle = state
            .attempt_ops
            .lock()
            .unwrap()
            .get(&ade_proto::AttemptId(aid))
            .copied()
            == Some(ade_kernel::server::AttemptOpState::Idle);
        if is_idle && state.active_reviews.lock().await.is_empty() {
            plain_review_settled = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        plain_review_settled,
        "plain non-bot review did not settle within poll window"
    );
    assert_eq!(
        state
            .attempt_meta
            .read()
            .await
            .get(&aid)
            .unwrap()
            .reviewer_bot_id,
        None,
        "non-bot review MUST clear stale reviewer_bot_id"
    );

    // 6. F-08: Disabling a bot MUST reject both task creation and review with 400
    {
        let mut s = state.settings.write().await;
        if let Some(b) = s.bots.iter_mut().find(|b| b.id == "bot-mock") {
            b.enabled = false;
        }
    }
    let disabled_task = app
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
                        "title": "Disabled bot",
                        "prompt": "test",
                        "bot_ids": ["bot-mock"],
                        "sandbox_tier": test_sandbox_tier()
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disabled_task.status(), StatusCode::BAD_REQUEST);

    let disabled_rev = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{aid}/review"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "reviewer_bot_id": "bot-mock" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disabled_rev.status(), StatusCode::BAD_REQUEST);

    // 7. F-01: shutdown_gracefully blocks new task/followup/review/verify admissions with 503
    state.shutdown_gracefully(Duration::from_secs(2)).await;
    assert!(state.shutting_down.load(std::sync::atomic::Ordering::SeqCst));

    for (uri, body) in [
        (
            "/api/v1/arbiter/tasks".to_string(),
            serde_json::json!({
                "title": "After shutdown",
                "prompt": "nope",
                "driver": "mock"
            })
            .to_string(),
        ),
        (
            format!("/api/v1/arbiter/attempts/{aid}/followup"),
            serde_json::json!({ "prompt": "nope" }).to_string(),
        ),
        (
            format!("/api/v1/arbiter/attempts/{aid}/review"),
            serde_json::json!({ "reviewer_driver": "mock" }).to_string(),
        ),
        (
            format!("/api/v1/arbiter/attempts/{aid}/verify-merge"),
            "{}".to_string(),
        ),
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(&uri)
                    .header(header::HOST, format!("127.0.0.1:{port}"))
                    .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                    .header("x-ade-arbiter-token", &token)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "endpoint {uri} MUST reject with 503 during shutdown"
        );
    }
}

#[tokio::test]
async fn custom_avatar_upload_enforces_auth_magic_bytes_size_and_roundtrips() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);
    let state_dir = tmp.path().join("state");
    let kernel = Kernel::new(
        RepoId(99),
        repo,
        &state_dir,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let port = 49199u16;
    let token = generate_session_token();
    let state = AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into());
    let app = bound_router_for_legacy_test(state);

    // 1. Unauthenticated upload rejected
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/avatars")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .body(Body::from(vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0]))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. SVG payload rejected (strict binary PNG/JPEG/WebP only)
    let svg_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/avatars")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .body(Body::from("<svg><script>alert(1)</script></svg>"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(svg_resp.status(), StatusCode::BAD_REQUEST);

    // 3. Oversized payload rejected (> 512 KiB)
    let mut big = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    big.resize(512 * 1024 + 16, 0);
    let big_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/avatars")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .body(Body::from(big))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(big_resp.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // 4. Built-in avatar served cleanly with nosniff
    let builtin_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/avatars/avatar-arch.png")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(builtin_resp.status(), StatusCode::OK);
    assert_eq!(
        builtin_resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/png"
    );
    assert_eq!(
        builtin_resp
            .headers()
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .unwrap(),
        "nosniff"
    );

    // 5. Path traversal on custom avatar endpoint rejected
    let trav = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/avatars/..settings.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(trav.status(), StatusCode::BAD_REQUEST);

    // 6. Valid PNG upload + roundtrip GET
    let png_bytes = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
    ];
    let ok_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/avatars")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .body(Body::from(png_bytes.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);
    let ok_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(ok_resp.into_body(), 16 * 1024).await.unwrap()).unwrap();
    let url = ok_json["url"].as_str().unwrap().to_string();
    let avatar_id = ok_json["avatar_id"].as_str().unwrap().to_string();
    assert!(ade_kernel::settings::is_valid_bot_avatar(&avatar_id));
    let get_resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(&url)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_resp.status(), StatusCode::OK);
    let got = to_bytes(get_resp.into_body(), 16 * 1024).await.unwrap();
    assert_eq!(&got[..], &png_bytes[..]);
}

#[tokio::test]
async fn chat_superagent_auth_org_dispatch_dag_and_confirm() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("target-repo");
    let tomo_home = tmp.path().join("tomo-home");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    let layout = WorkspaceLayout::resolve(&repo, Some(&tomo_home), None, None).unwrap();
    let kernel =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 4).unwrap();
    let port = 49320u16;
    let token = generate_session_token();
    let settings_path = tomo_home.join("config").join("settings.json");
    let mut initial_settings = ade_kernel::load_settings(&settings_path);
    initial_settings.automation = ade_kernel::settings::AutomationSettings::manual();
    let state = AppState::new_with_settings(
        kernel,
        token.clone(),
        port,
        "echo".into(),
        "alice".into(),
        initial_settings,
        settings_path.clone(),
    );
    let _pump = spawn_projector_pump(state.clone());
    let app = bound_router_for_legacy_test(state.clone());

    // 1. All 4 /api/v1/chat/* routes MUST enforce token (401) & Origin (403)
    for (method, uri, body) in [
        ("GET", "/api/v1/chat/state", ""),
        (
            "POST",
            "/api/v1/chat/channels/superagent/messages",
            r#"{"content":"hello"}"#,
        ),
        ("POST", "/api/v1/chat/messages/1/confirm", "{}"),
        ("PUT", "/api/v1/chat/organization", "{}"),
    ] {
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::HOST, format!("127.0.0.1:{port}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            unauth.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {uri} must reject missing token with 401"
        );

        let bad_origin = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::HOST, format!("127.0.0.1:{port}"))
                    .header(header::ORIGIN, "https://evil.example")
                    .header("x-ade-arbiter-token", &token)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            bad_origin.status(),
            StatusCode::FORBIDDEN,
            "{method} {uri} must reject forged origin with 403"
        );
    }

    // 2. PUT /api/v1/chat/organization validates & persists custom categories/groups/pins
    let bad_org = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/chat/organization")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "chat_groups": [{
                            "id": "grp-empty",
                            "name": "Empty",
                            "description": "",
                            "member_bot_ids": [],
                            "category_id": "cat-groups",
                            "pinned": false,
                            "created_at_ms": 0
                        }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_org.status(), StatusCode::BAD_REQUEST);

    let ok_org = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/chat/organization")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "superagent_router_mode": "rule_only",
                        "superagent_auto_dispatch": true,
                        "chat_categories": [
                            { "id": "cat-groups", "name": "项目群组", "order": 0, "collapsed": false },
                            { "id": "cat-bots", "name": "团队成员", "order": 1, "collapsed": false },
                            { "id": "cat-core", "name": "核心研发", "order": 2, "collapsed": false }
                        ],
                        "chat_groups": [
                            {
                                "id": "grp-delivery",
                                "name": "全栈交付群",
                                "description": "架构、后端与界面交付",
                                "member_bot_ids": ["bot-arch", "bot-codex", "bot-ui"],
                                "category_id": "cat-groups",
                                "pinned": false,
                                "created_at_ms": 1
                            },
                            {
                                "id": "grp-core",
                                "name": "核心攻关组",
                                "description": "架构+后端联合",
                                "member_bot_ids": ["bot-arch", "bot-codex"],
                                "category_id": "cat-core",
                                "pinned": true,
                                "created_at_ms": 2
                            }
                        ],
                        "pinned_channel_ids": ["superagent", "group:grp-core"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_org.status(), StatusCode::OK);
    let org_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(ok_org.into_body(), 256 * 1024).await.unwrap(),
    )
    .unwrap();
    assert_eq!(org_json["superagent_router_mode"], "rule_only");
    assert_eq!(org_json["chat_categories"].as_array().unwrap().len(), 3);
    assert_eq!(org_json["chat_groups"].as_array().unwrap().len(), 2);
    assert_eq!(
        org_json["pinned_channel_ids"],
        serde_json::json!(["superagent", "group:grp-core"])
    );

    // 3. DirectReply: unmentioned message in multi-bot channel creates ZERO kernel work items
    let direct_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/chat/channels/superagent/messages")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "content": "现在项目进度怎么样？",
                        "force_mock": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(direct_resp.status(), StatusCode::OK);
    let direct_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(direct_resp.into_body(), 256 * 1024).await.unwrap(),
    )
    .unwrap();
    assert_eq!(
        direct_json["reply_messages"][0]["dispatch"]["mode"],
        "direct_reply"
    );
    assert!(
        state.kernel.lock().await.work_items.is_empty(),
        "direct_reply MUST NOT create any kernel WorkItems"
    );

    // 4. SingleTicket (`force_mock: true`): explicit @小艺 dispatches 1 real WorkItem + Attempt to bot-ui
    let single_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/chat/channels/superagent/messages")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "content": "@小艺 嗯，麻烦帮我实现一个新的 React 按钮组件并优化 CSS 间距",
                        "force_mock": true,
                        "auto_dispatch": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(single_resp.status(), StatusCode::OK);
    let single_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(single_resp.into_body(), 256 * 1024).await.unwrap(),
    )
    .unwrap();
    let single_reply = &single_json["reply_messages"][0];
    assert_eq!(single_reply["dispatch"]["mode"], "single_ticket");
    assert_eq!(single_reply["dispatch"]["steps"][0]["bot_id"], "bot-ui");
    assert_eq!(single_reply["dispatch"]["steps"][0]["status"], "dispatched");
    let single_aid = single_reply["linked_attempt_ids"][0].as_u64().unwrap();
    let single_wid = single_reply["linked_work_item_ids"][0].as_u64().unwrap();

    // Poll until mock attempt settles into WaitingHuman + Idle
    let mut single_settled = false;
    for _ in 0..60 {
        let is_idle = state
            .attempt_ops
            .lock()
            .unwrap()
            .get(&ade_proto::AttemptId(single_aid))
            .copied()
            == Some(ade_kernel::server::AttemptOpState::Idle);
        let is_waiting = state
            .kernel
            .lock()
            .await
            .attempts
            .get(&ade_proto::AttemptId(single_aid))
            .map(|a| a.state == ade_proto::AttemptState::WaitingHuman)
            .unwrap_or(false);
        if is_idle && is_waiting {
            single_settled = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(single_settled, "single_ticket mock attempt did not settle");

    // 5. MergeFollowup via structured plan confirmation reuses existing attempt instead of spawning a new WorkItem
    let wi_count_before_followup = state.kernel.lock().await.work_items.len();
    let followup_msg_id = {
        use ade_kernel::chat::{
            ChatRole, DispatchAction, DispatchMode, DispatchPlanRecord, DispatchStepRecord,
            DispatchStepStatus, RouterEngine,
        };
        let mut store = state.chat_store.lock().await;
        let msg = store.append_message(
            "superagent".to_string(),
            ChatRole::Superagent,
            None,
            "SuperAgent".to_string(),
            "Confirm followup plan".to_string(),
            1000,
            Some(DispatchPlanRecord {
                mode: DispatchMode::MergeFollowup,
                router_engine: RouterEngine::Llm,
                denoised_summary: "补充按钮 hover 状态和键盘焦点环".to_string(),
                rationale: "Structured follow-up plan".to_string(),
                fallback_reason: None,
                derived_trust: None,
                steps: vec![DispatchStepRecord {
                    step_index: 0,
                    bot_id: "bot-ui".to_string(),
                    bot_name: "小艺".to_string(),
                    driver: "mock".to_string(),
                    action: DispatchAction::FollowupAttempt,
                    title: format!("Follow up #{single_aid}"),
                    prompt: "补充按钮 hover 状态和键盘焦点环".to_string(),
                    depends_on_steps: vec![],
                    best_of_n: 1,
                    candidate_drivers: vec![],
                    candidate_attempt_ids: vec![],
                    target_attempt_id: Some(single_aid),
                    work_item_id: Some(single_wid),
                    attempt_id: Some(single_aid),
                    project_name: None,
                    created_project_path: None,
                    status: DispatchStepStatus::Pending,
                    error: None,
                }],
            }),
            vec![],
            vec![],
            true,
        );
        store.save().unwrap();
        msg.id
    };
    let followup_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/chat/messages/{followup_msg_id}/confirm"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::json!({ "force_mock": true }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(followup_resp.status(), StatusCode::OK);
    let followup_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(followup_resp.into_body(), 256 * 1024).await.unwrap(),
    )
    .unwrap();
    let f_reply = &followup_json["message"];
    assert_eq!(f_reply["dispatch"]["mode"], "merge_followup");
    assert_eq!(f_reply["dispatch"]["steps"][0]["action"], "followup_attempt");
    assert_eq!(
        f_reply["dispatch"]["steps"][0]["target_attempt_id"],
        single_aid
    );
    assert_eq!(f_reply["dispatch"]["steps"][0]["status"], "dispatched");
    assert_eq!(
        state.kernel.lock().await.work_items.len(),
        wi_count_before_followup,
        "merge_followup MUST reuse existing WorkItem/Attempt"
    );

    // 6a. Multi-@ fallback (`force_mock: true`): creates 2 independent Kernel WorkItems (empty depends_on)
    let parallel_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/chat/channels/group:grp-delivery/messages")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "content": "@阿克 @小艺 实现后端 /api/v1/chat 接口与前端聊天界面组件",
                        "force_mock": true,
                        "auto_dispatch": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(parallel_resp.status(), StatusCode::OK);
    let parallel_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(parallel_resp.into_body(), 256 * 1024).await.unwrap(),
    )
    .unwrap();
    let p_steps = parallel_json["reply_messages"][0]["dispatch"]["steps"]
        .as_array()
        .unwrap();
    assert_eq!(parallel_json["reply_messages"][0]["dispatch"]["mode"], "split_dag");
    assert_eq!(p_steps.len(), 2);
    assert_eq!(p_steps[0]["status"], "dispatched");
    assert_eq!(p_steps[1]["status"], "dispatched");
    assert_eq!(p_steps[0]["depends_on_steps"], serde_json::json!([]));
    assert_eq!(p_steps[1]["depends_on_steps"], serde_json::json!([]));

    // 6b. Structured SplitDag confirmation: creates 2 real Kernel WorkItems with real `depends_on` edge!
    let dag_msg_id = {
        use ade_kernel::chat::{
            ChatRole, DispatchAction, DispatchMode, DispatchPlanRecord, DispatchStepRecord,
            DispatchStepStatus, RouterEngine,
        };
        let mut store = state.chat_store.lock().await;
        let msg = store.append_message(
            "group:grp-delivery".to_string(),
            ChatRole::Superagent,
            None,
            "SuperAgent".to_string(),
            "Confirm DAG plan".to_string(),
            1001,
            Some(DispatchPlanRecord {
                mode: DispatchMode::SplitDag,
                router_engine: RouterEngine::Llm,
                denoised_summary: "后端先行 + 前端依赖".to_string(),
                rationale: "Structured DAG plan".to_string(),
                fallback_reason: None,
                derived_trust: None,
                steps: vec![
                    DispatchStepRecord {
                        step_index: 0,
                        bot_id: "bot-arch".to_string(),
                        bot_name: "阿克".to_string(),
                        driver: "mock".to_string(),
                        action: DispatchAction::CreateWorkItem,
                        title: "Backend API".to_string(),
                        prompt: "Build backend /api/v1/chat".to_string(),
                        depends_on_steps: vec![],
                        best_of_n: 1,
                        candidate_drivers: vec![],
                        candidate_attempt_ids: vec![],
                        target_attempt_id: None,
                        work_item_id: None,
                        attempt_id: None,
                        project_name: None,
                        created_project_path: None,
                        status: DispatchStepStatus::Pending,
                        error: None,
                    },
                    DispatchStepRecord {
                        step_index: 1,
                        bot_id: "bot-ui".to_string(),
                        bot_name: "小艺".to_string(),
                        driver: "mock".to_string(),
                        action: DispatchAction::CreateWorkItem,
                        title: "Frontend UI".to_string(),
                        prompt: "Build frontend chat drawer".to_string(),
                        depends_on_steps: vec![0],
                        best_of_n: 1,
                        candidate_drivers: vec![],
                        candidate_attempt_ids: vec![],
                        target_attempt_id: None,
                        work_item_id: None,
                        attempt_id: None,
                        project_name: None,
                        created_project_path: None,
                        status: DispatchStepStatus::Pending,
                        error: None,
                    },
                ],
            }),
            vec![],
            vec![],
            true,
        );
        store.save().unwrap();
        msg.id
    };
    let dag_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/chat/messages/{dag_msg_id}/confirm"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::json!({ "force_mock": true }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dag_resp.status(), StatusCode::OK);
    let dag_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(dag_resp.into_body(), 256 * 1024).await.unwrap(),
    )
    .unwrap();
    let dag_reply = &dag_json["message"];
    assert_eq!(dag_reply["dispatch"]["mode"], "split_dag");
    let steps = dag_reply["dispatch"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["status"], "dispatched");
    assert_eq!(steps[1]["status"], "dispatched");
    assert_eq!(steps[1]["depends_on_steps"], serde_json::json!([0]));
    let wid_a = steps[0]["work_item_id"].as_u64().unwrap();
    let wid_b = steps[1]["work_item_id"].as_u64().unwrap();
    {
        let k = state.kernel.lock().await;
        let wb = k
            .work_items
            .get(&ade_proto::WorkItemId(wid_b))
            .expect("downstream DAG WorkItem must exist");
        assert_eq!(wb.dependencies, vec![ade_proto::WorkItemId(wid_a)]);
        assert_eq!(wb.state, ade_proto::WorkState::Blocked);
    }

    // 7. Pending confirmation (`auto_dispatch: false`) + POST /api/v1/chat/messages/{id}/confirm
    let wi_count_before_pending = state.kernel.lock().await.work_items.len();
    let pending_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/chat/channels/bot:bot-arch/messages")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "content": "重构内核协议状态机注释",
                        "auto_dispatch": false,
                        "force_mock": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pending_resp.status(), StatusCode::OK);
    let pending_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(pending_resp.into_body(), 256 * 1024).await.unwrap(),
    )
    .unwrap();
    let pending_msg = &pending_json["reply_messages"][0];
    assert_eq!(pending_msg["pending_confirmation"], true);
    assert_eq!(pending_msg["dispatch"]["steps"][0]["status"], "pending");
    assert_eq!(
        state.kernel.lock().await.work_items.len(),
        wi_count_before_pending,
        "pending_confirmation must NOT create WorkItems before /confirm"
    );
    let pending_msg_id = pending_msg["id"].as_u64().unwrap();

    let confirm_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/chat/messages/{pending_msg_id}/confirm"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::json!({ "force_mock": true }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(confirm_resp.status(), StatusCode::OK);
    let confirm_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(confirm_resp.into_body(), 256 * 1024).await.unwrap(),
    )
    .unwrap();
    assert_eq!(confirm_json["message"]["pending_confirmation"], false);
    assert_eq!(
        confirm_json["message"]["dispatch"]["steps"][0]["status"],
        "dispatched"
    );
    assert_eq!(
        state.kernel.lock().await.work_items.len(),
        wi_count_before_pending + 1
    );

    // Double-confirm MUST return 409 Conflict
    let double_confirm = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/chat/messages/{pending_msg_id}/confirm"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(double_confirm.status(), StatusCode::CONFLICT);

    // 8. GET /api/v1/chat/state reflects persisted channels & zero pollution inside target repo
    let state_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/chat/state")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(state_resp.status(), StatusCode::OK);
    let state_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(state_resp.into_body(), 512 * 1024).await.unwrap(),
    )
    .unwrap();
    assert!(state_json["messages"]["superagent"].is_array());
    assert!(state_json["messages"]["group:grp-delivery"].is_array());
    assert!(state_json["messages"]["bot:bot-arch"].is_array());
    assert!(layout.state_dir.join("chat.json").is_file());
    assert!(!repo.join(".tomo").exists());
    assert!(!repo.join(".ade").exists());
    assert!(!repo.join("chat.json").exists());

    // 9. F-15: Public GET /api/v1/query/settings MUST redact chat-private organization metadata
    let pub_settings_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/query/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pub_settings_resp.status(), StatusCode::OK);
    let pub_settings_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(pub_settings_resp.into_body(), 256 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(pub_settings_json["settings"]["chat_groups"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(pub_settings_json["settings"]["chat_categories"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(pub_settings_json["settings"]["pinned_channel_ids"]
        .as_array()
        .unwrap()
        .is_empty());
    // F-15: Bot persona_prompt MUST also be redacted from unauthenticated public /query/settings!
    for bot in pub_settings_json["settings"]["bots"].as_array().unwrap() {
        assert_eq!(
            bot["persona_prompt"].as_str().unwrap(),
            "",
            "public /query/settings must redact persona_prompt"
        );
    }

    // 10. F-07: Full PUT /api/v1/arbiter/settings preserves Chat org state from /chat/organization
    let mut stale_settings_payload = pub_settings_json["settings"].clone();
    stale_settings_payload["theme"] = serde_json::json!("light");
    let put_settings_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/arbiter/settings")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(stale_settings_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put_settings_resp.status(), StatusCode::OK);
    let after_put_chat = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/chat/state")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let after_put_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(after_put_chat.into_body(), 512 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        after_put_json["chat_groups"].as_array().unwrap().len(),
        2,
        "full PUT /arbiter/settings MUST preserve chat_groups from /chat/organization"
    );

    // 11. F-08: Legacy settings.json with custom bots and no `chat_groups` migrates cleanly
    let legacy_dir = tmp.path().join("legacy-config").join("config");
    fs::create_dir_all(&legacy_dir).unwrap();
    let legacy_path = legacy_dir.join("settings.json");
    fs::write(
        &legacy_path,
        serde_json::json!({
            "language": "zh-CN",
            "bots": [{
                "id": "bot-custom",
                "name": "Custom",
                "role": "Dev",
                "avatar": "otter-sky",
                "driver": "mock",
                "sandbox_tier": "native",
                "persona_prompt": "",
                "enabled": true,
                "builtin": false
            }]
        })
        .to_string(),
    )
    .unwrap();
    let migrated = ade_kernel::load_settings(&legacy_path);
    assert_eq!(
        migrated.language, "zh-CN",
        "legacy settings with custom bots MUST migrate cleanly instead of resetting to defaults"
    );
    assert!(migrated.chat_groups.is_empty());

    // 12. F-17: GET /api/v1/chat/state MUST reject with 503 during shutdown
    state.shutdown_gracefully(Duration::from_secs(2)).await;
    let shutdown_chat = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/chat/state")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(shutdown_chat.status(), StatusCode::SERVICE_UNAVAILABLE);
    let _ = single_wid;
}

#[tokio::test]
async fn superagent_auto_binds_node_test_recipe_and_kanban_tracks_waiting_human() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let tomo_home = tmp.path().join("tomo-home");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);
    fs::write(
        repo.join("package.json"),
        r#"{"name":"ab-test","scripts":{"test":"node --test"}}"#,
    )
    .unwrap();
    fs::write(
        repo.join("app.test.js"),
        "import test from 'node:test'; import assert from 'node:assert/strict'; test('ok', () => assert.equal(1 + 1, 2));\n",
    )
    .unwrap();
    let git_add = std::process::Command::new("git")
        .current_dir(&repo)
        .args(["add", "package.json", "app.test.js"])
        .status()
        .unwrap();
    assert!(git_add.success());
    let git_commit = std::process::Command::new("git")
        .current_dir(&repo)
        .args(["commit", "--no-verify", "-m", "add package.json and node test"])
        .status()
        .unwrap();
    assert!(git_commit.success());

    let layout = WorkspaceLayout::resolve(&repo, Some(&tomo_home), None, None).unwrap();
    let kernel =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    let port = 49299u16;
    let token = generate_session_token();
    let state = AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into());
    let _pump = spawn_projector_pump(state.clone());
    let app = bound_router_for_legacy_test(state.clone());

    let send_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/chat/channels/superagent/messages")
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "content": "@阿克 Add GET /api/stats returning top tags (sorted desc by count then asc by tag) first with tests",
                        "force_mock": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(send_resp.status(), StatusCode::OK);
    let send_json: serde_json::Value = serde_json::from_slice(
        &to_bytes(send_resp.into_body(), 512 * 1024).await.unwrap(),
    )
    .unwrap();
    let dispatch = &send_json["reply_messages"][0]["dispatch"];
    assert_eq!(dispatch["mode"], "single_ticket");
    assert_eq!(dispatch["steps"].as_array().unwrap().len(), 1);
    let aid = dispatch["steps"][0]["attempt_id"].as_u64().unwrap();
    let wid = dispatch["steps"][0]["work_item_id"].as_u64().unwrap();

    // Poll until mock turn completes and Kanban transitions Running -> WaitingHuman
    let mut saw_waiting_human = false;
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
        let vj: serde_json::Value =
            serde_json::from_slice(&to_bytes(v_resp.into_body(), 256 * 1024).await.unwrap())
                .unwrap();
        if vj["attempt_drivers"][aid.to_string()] == "ConfirmedStopped" {
            let waiting = vj["kanban"]["columns"]["WaitingHuman"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|c| c["work_item_id"] == wid));
            let still_running = vj["kanban"]["columns"]["Running"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|c| c["work_item_id"] == wid));
            assert!(waiting, "Kanban must move WorkItem #{wid} to WaitingHuman after snapshot commit; got {:?}", vj["kanban"]);
            assert!(!still_running, "Kanban must NOT leave WorkItem #{wid} in Running after snapshot commit");
            saw_waiting_human = true;
            break;
        }
    }
    assert!(saw_waiting_human, "attempt #{aid} did not reach WaitingHuman on Kanban");

    // Verify & Merge must succeed using the auto-bound `node --test` recipe (NO zero-verify error!)
    let vm_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/attempts/{aid}/verify-merge"))
                .header(header::HOST, format!("127.0.0.1:{port}"))
                .header(header::ORIGIN, format!("http://127.0.0.1:{port}"))
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "sandbox_tier": test_sandbox_tier() }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = vm_resp.status();
    let vm_bytes = to_bytes(vm_resp.into_body(), 64 * 1024).await.unwrap();
    assert_eq!(
        status,
        StatusCode::OK,
        "verify-merge failed: {}",
        String::from_utf8_lossy(&vm_bytes)
    );
    let vm_json: serde_json::Value = serde_json::from_slice(&vm_bytes).unwrap();
    assert_eq!(vm_json["outcome"], "Passed");

    state.shutdown_gracefully(Duration::from_secs(2)).await;
}

#[tokio::test]
async fn abort_clears_residual_inbox_and_bot_workspace_roundtrips() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let tomo_home = tmp.path().join("tomo-home");
    std::fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);
    let layout = WorkspaceLayout::resolve(&repo, Some(&tomo_home), None, None).unwrap();
    let kernel =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 2).unwrap();
    let port = 49311u16;
    let token = generate_session_token();
    let state = AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into());
    let _pump = spawn_projector_pump(state.clone());
    let app = bound_router_for_legacy_test(state.clone());
    let host = format!("127.0.0.1:{port}");
    let origin = format!("http://127.0.0.1:{port}");

    // 1. Seed a task and raise a non-approval FlakyOrInfra escalation (request_id: None)
    let (wid, aid) = {
        let mut k = state.kernel.lock().await;
        let target_ref = k.default_target_ref().clone();
        let wid = k
            .create_work_item(
                "Timed out task",
                target_ref,
                ade_proto::TrustLevel::HumanAuthored,
                vec![],
                4,
                10,
            )
            .unwrap();
        let aid = k
            .spawn_attempt(wid, None, ade_policy::CapSet::DEFAULT_LOCAL_SAFE, 11)
            .unwrap();
        let _ = k.start_attempt(aid, 12).unwrap();
        let _ = k.escalate_attempt_to_human(
            aid,
            ade_proto::WaitReason::FlakyOrInfra,
            "driver-timeout",
            "Driver timed out before completing turn".into(),
            13,
        );
        (wid, aid)
    };

    // Wait for projector pump to surface unresolved inbox item via /api/v1/query/views
    let mut saw_unresolved = false;
    for _ in 0..40 {
        let v_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/query/views")
                    .header(header::HOST, &host)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let vj: serde_json::Value =
            serde_json::from_slice(&to_bytes(v_resp.into_body(), 256 * 1024).await.unwrap())
                .unwrap();
        if vj["inbox"]["items"]
            .as_object()
            .is_some_and(|map| {
                map.values()
                    .any(|i| i["attention"]["attempt_id"] == aid.0 && i["resolved"] == false)
            })
        {
            saw_unresolved = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(saw_unresolved, "expected unresolved inbox item for timeout escalation");

    // Abort command with reason clears the residual inbox card and cancels orphaned WorkItem
    let abort_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/command")
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "kind": "Abort",
                        "attempt_id": aid.0,
                        "reason": "Dismissed residual timeout"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(abort_resp.status(), StatusCode::OK);

    let mut cleared = false;
    for _ in 0..40 {
        let v_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/query/views")
                    .header(header::HOST, &host)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let vj: serde_json::Value =
            serde_json::from_slice(&to_bytes(v_resp.into_body(), 256 * 1024).await.unwrap())
                .unwrap();
        let unresolved = vj["inbox"]["items"].as_object().is_some_and(|map| {
            map.values()
                .any(|i| i["attention"]["attempt_id"] == aid.0 && i["resolved"] == false)
        });
        let cancelled = vj["kanban"]["columns"]["Cancelled"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|c| c["work_item_id"] == wid.0));
        if !unresolved && cancelled {
            cleared = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(cleared, "Abort must resolve residual inbox card and cancel orphaned WorkItem");

    // 2. Bot Dedicated Workspace API roundtrip + path traversal rejection
    let ws_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/bots/bot-mock/workspace")
                .header(header::HOST, &host)
                .header("x-ade-arbiter-token", &token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ws_resp.status(), StatusCode::OK);
    let ws_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(ws_resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let files = ws_json["files"].as_array().unwrap();
    assert!(files.iter().any(|f| f["rel_path"] == "SOUL.md"));
    assert!(files.iter().any(|f| f["rel_path"] == "MEMORY.md"));

    // Write note -> search -> delete
    let put_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/bots/bot-mock/workspace/file")
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "path": "memory/design-notes.md",
                        "content": "# Design\nDedicated employee desk works.\n"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put_resp.status(), StatusCode::OK);

    let search_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/bots/bot-mock/workspace/search?q=employee")
                .header(header::HOST, &host)
                .header("x-ade-arbiter-token", &token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(search_resp.status(), StatusCode::OK);
    let search_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(search_resp.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(search_json["hits"].as_array().unwrap().len(), 1);

    let trav_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/v1/bots/bot-mock/workspace/file?path=../config/settings.json")
                .header(header::HOST, &host)
                .header("x-ade-arbiter-token", &token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(trav_resp.status(), StatusCode::BAD_REQUEST);

    let del_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/v1/bots/bot-mock/workspace/file?path=memory/design-notes.md")
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_resp.status(), StatusCode::OK);

    state.shutdown_gracefully(Duration::from_secs(2)).await;
}

#[tokio::test]
async fn wave_d_adopt_reclaims_sibling_reveals_attribution_and_contracts_roundtrip() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);
    let tomo_home = tmp.path().join("tomo-home");
    let layout = WorkspaceLayout::resolve(&repo, Some(&tomo_home), None, None).unwrap();
    let kernel =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 4).unwrap();
    let port = 49321u16;
    let token = generate_session_token();
    let state = AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into());
    let _pump = spawn_projector_pump(state.clone());
    let app = bound_router_for_legacy_test(state.clone());
    let host = format!("127.0.0.1:{port}");
    let origin = format!("http://127.0.0.1:{port}");

    // Seed two WorkItems (wi1 with 2 competing candidates, wi2 unrelated)
    let (wi1, a1, a2, wi2, a3) = {
        let mut k = state.kernel.lock().await;
        let tref = k.default_target_ref().clone();
        let wi1 = k
            .create_work_item("Compare UX options", tref.clone(), TrustLevel::HumanAuthored, vec![], 4, 10)
            .unwrap();
        let a1 = k.spawn_attempt(wi1, None, CapSet::DEFAULT_LOCAL_SAFE, 11).unwrap();
        let _ = k.start_attempt(a1, 12).unwrap();
        k.record_candidate_diff_and_attention(a1, "Option 1 summary", 13)
            .unwrap();
        let a2 = k.spawn_attempt(wi1, None, CapSet::DEFAULT_LOCAL_SAFE, 14).unwrap();
        let _ = k.start_attempt(a2, 15).unwrap();
        k.record_candidate_diff_and_attention(a2, "Option 2 summary", 16)
            .unwrap();

        let wi2 = k
            .create_work_item("Other task", tref, TrustLevel::HumanAuthored, vec![], 2, 17)
            .unwrap();
        let a3 = k.spawn_attempt(wi2, None, CapSet::DEFAULT_LOCAL_SAFE, 18).unwrap();
        let _ = k.start_attempt(a3, 19).unwrap();
        k.record_candidate_diff_and_attention(a3, "Other summary", 20)
            .unwrap();
        (wi1, a1, a2, wi2, a3)
    };

    // Seed runtime metadata, contract link, and anonymized comparison card
    {
        let mut meta = state.attempt_meta.write().await;
        let mut outputs = state.attempt_outputs.write().await;
        let k = state.kernel.lock().await;
        for (aid, wid, drv, bname) in [
            (a1.0, wi1.0, "claude", "阿克"),
            (a2.0, wi1.0, "codex", "柯德"),
        ] {
            let rev = k
                .attempts
                .get(&ade_proto::AttemptId(aid))
                .map(|a| a.state_revision)
                .unwrap_or(0);
            meta.insert(
                aid,
                ade_kernel::server::AttemptRuntimeMeta {
                    attempt_id: aid,
                    work_item_id: wid,
                    title: "Compare UX options".into(),
                    prompt: "give me 2 options".into(),
                    driver: drv.into(),
                    sandbox_tier: "local".into(),
                    workspace_id: None,
                    workspace_path: None,
                    session_id: None,
                    turns_used: 1,
                    started_at_ms: 100,
                    elapsed_ms: 500,
                    verify_program: None,
                    verify_args: vec![],
                    bot_id: Some(format!("bot-{drv}")),
                    bot_name: Some(bname.into()),
                    bot_role: None,
                    bot_avatar: None,
                    reviewer_bot_id: None,
                    updated_at_ms: 200,
                    state_revision: None,
                    parent_attempt_id: None,
                },
            );
            outputs.insert(
                aid,
                ade_kernel::server::PrivateAttemptOutput {
                    last_output_excerpt: Some(format!("Detailed output from {drv}")),
                    clean_snapshot_revision: rev,
                    has_code_diff: Some(false),
                    changed_files: vec![],
                    diff_summary: String::new(),
                },
            );
        }
    }
    let a1_rev = {
        let k = state.kernel.lock().await;
        k.attempts.get(&a1).unwrap().state_revision
    };
    {
        let state_dir = state.kernel.lock().await.state_dir().to_path_buf();
        let cs = ade_kernel::ContractStore::new(&state_dir);
        cs.init_if_missing("plan-test", "# Shared Plan\n\n## Goal\nCompare options.\n")
            .unwrap();
        let mut store = state.chat_store.lock().await;
        store.register_work_item_channel(wi1.0, "superagent".into());
        store.set_work_item_contract(wi1.0, "plan-test".into());
        let mut msg = store.append_message(
            "superagent".into(),
            ade_kernel::ChatRole::Superagent,
            None,
            "SuperAgent".into(),
            "Two options ready".into(),
            300,
            None,
            vec![wi1.0],
            vec![a1.0, a2.0],
            false,
        );
        let cmp = ade_kernel::OptionComparisonRecord {
            work_item_id: wi1.0,
            title: "Compare UX options".into(),
            adopted_attempt_id: None,
            merged_attempt_id: None,
            repo_path: Some(repo.to_string_lossy().to_string()),
            superseded: false,
            options: vec![
                ade_kernel::ComparisonOptionItem {
                    label: "Option A".into(),
                    attempt_id: a2.0,
                    summary: "Option 2".into(),
                    truncated: false,
                    changed_files: vec![],
                    has_diff: false,
                    elapsed_ms: 500,
                    revealed_driver: None,
                    revealed_bot_name: None,
                    candidate_revision: a1_rev,
                },
                ade_kernel::ComparisonOptionItem {
                    label: "Option B".into(),
                    attempt_id: a1.0,
                    summary: "Option 1".into(),
                    truncated: false,
                    changed_files: vec![],
                    has_diff: false,
                    elapsed_ms: 500,
                    revealed_driver: None,
                    revealed_bot_name: None,
                    candidate_revision: a1_rev,
                },
            ],
        };
        msg.comparison = Some(cmp.clone());
        if let Some(m) = store.get_message_mut(msg.id) {
            m.comparison = Some(cmp);
        }
        let _ = store.save();
    }

    // 0a. Rejects cross-repository adoption with 409 Conflict
    let bad_repo_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/work-items/{}/adopt", wi1.0))
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "attempt_id": a1.0,
                        "expected_repo_path": "/tmp/some-other-repo",
                        "expected_revision": a1_rev
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_repo_resp.status(), StatusCode::CONFLICT);

    // 0b. Rejects stale candidate revision with 409 Conflict
    let stale_rev_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/work-items/{}/adopt", wi1.0))
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "attempt_id": a1.0,
                        "expected_repo_path": repo.to_string_lossy().to_string(),
                        "expected_revision": a1_rev + 99
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stale_rev_resp.status(), StatusCode::CONFLICT);

    // 1. Rejects adopting an attempt belonging to a different WorkItem
    let wrong_wi_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/work-items/{}/adopt", wi1.0))
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "attempt_id": a3.0,
                        "expected_repo_path": repo.to_string_lossy().to_string()
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong_wi_resp.status(), StatusCode::BAD_REQUEST);

    // 2. Rejects omitting expected_repo_path (B3), then adopts a1 with explicit repo binding
    let missing_repo_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/work-items/{}/adopt", wi1.0))
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::json!({ "attempt_id": a1.0 }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        missing_repo_resp.status() == StatusCode::BAD_REQUEST
            || missing_repo_resp.status() == StatusCode::UNPROCESSABLE_ENTITY
    );

    let adopt_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/work-items/{}/adopt", wi1.0))
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "attempt_id": a1.0,
                        "expected_repo_path": repo.to_string_lossy().to_string(),
                        "expected_revision": a1_rev
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(adopt_resp.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&to_bytes(adopt_resp.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["adopted_attempt_id"], a1.0);
    assert_eq!(body["reclaimed_siblings"], 1);
    assert_eq!(body["revealed_driver"], "claude");
    assert_eq!(body["revealed_bot_name"], "阿克");

    // Sibling a2 must be Cancelled; comparison card updated with attribution; handoff saved
    {
        let k = state.kernel.lock().await;
        assert_eq!(k.attempts.get(&a2).unwrap().state, ade_proto::AttemptState::Cancelled);
    }
    {
        let store = state.chat_store.lock().await;
        assert_eq!(store.adopted_attempt_for_work_item(wi1.0), Some(a1.0));
        assert!(store.work_item_handoff(wi1.0).unwrap().contains("Detailed output from claude"));
        let revealed_msg = store
            .messages()
            .get("superagent")
            .unwrap()
            .iter()
            .find(|m| m.comparison.is_some())
            .unwrap();
        let cmp = revealed_msg.comparison.as_ref().unwrap();
        assert_eq!(cmp.adopted_attempt_id, Some(a1.0));
        assert!(cmp.options.iter().all(|o| o.revealed_driver.is_some()));
    }

    // 3. Double adopt must fail closed with 409 Conflict
    let double_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/work-items/{}/adopt", wi1.0))
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "attempt_id": a1.0,
                        "expected_repo_path": repo.to_string_lossy().to_string()
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(double_resp.status(), StatusCode::CONFLICT);

    // 4. Shared contracts GET/PUT roundtrip + invalid ID rejection
    let list_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/contracts")
                .header(header::HOST, &host)
                .header("x-ade-arbiter-token", &token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(list_resp.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    let ids: Vec<&str> = list_json["contracts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    assert!(ids.contains(&"plan-test"));
    let adopted_prefix = format!("adopted-wi-{}", wi1.0);
    assert!(ids.iter().any(|id| id.starts_with(&adopted_prefix)));

    let put_stale = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/contracts/plan-test")
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "content": "# Stale Overwrite",
                        "expected_sha256": "deadbeef"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put_stale.status(), StatusCode::CONFLICT);

    // M9: Omitting expected_sha256 on an existing contract MUST return 409 Conflict
    let put_no_sha = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/contracts/plan-test")
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "content": "# Missing CAS" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put_no_sha.status(), StatusCode::CONFLICT);

    // Fetch current SHA-256 and update cleanly
    let get_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/contracts/plan-test")
                .header(header::HOST, &host)
                .header("x-ade-arbiter-token", &token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_resp.status(), StatusCode::OK);
    let get_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(get_resp.into_body(), 64 * 1024).await.unwrap())
            .unwrap();
    let cur_sha = get_json["content_sha256"].as_str().unwrap().to_string();

    let put_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/contracts/plan-test")
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "content": "# Updated Contract\n\nKeep API stable.",
                        "expected_sha256": cur_sha
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put_resp.status(), StatusCode::OK);

    let get_bad = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/contracts/bad.id")
                .header(header::HOST, &host)
                .header("x-ade-arbiter-token", &token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_bad.status(), StatusCode::BAD_REQUEST);

    // Silence unused warning for wi2
    let _ = wi2;
    state.shutdown_gracefully(Duration::from_secs(2)).await;
}

#[tokio::test]
async fn wave_d_mock_compare_dispatch_publishes_anonymous_card_automatically() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);
    let tomo_home = tmp.path().join("tomo-home");
    let layout = WorkspaceLayout::resolve(&repo, Some(&tomo_home), None, None).unwrap();
    let kernel =
        Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 4).unwrap();
    let port = 49322u16;
    let token = generate_session_token();
    let state = AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into());
    let _pump = spawn_projector_pump(state.clone());
    let app = bound_router_for_legacy_test(state.clone());
    let host = format!("127.0.0.1:{port}");
    let origin = format!("http://127.0.0.1:{port}");

    // Confirm a structured best_of_n=2 plan with force_mock=true
    let compare_msg_id = {
        use ade_kernel::chat::{
            ChatRole, DispatchAction, DispatchMode, DispatchPlanRecord, DispatchStepRecord,
            DispatchStepStatus, RouterEngine,
        };
        let mut store = state.chat_store.lock().await;
        let msg = store.append_message(
            "superagent".to_string(),
            ChatRole::Superagent,
            None,
            "SuperAgent".to_string(),
            "Confirm compare plan".to_string(),
            1000,
            Some(DispatchPlanRecord {
                mode: DispatchMode::SingleTicket,
                router_engine: RouterEngine::Llm,
                denoised_summary: "Compare approaches for caching".to_string(),
                rationale: "Structured best_of_n=2 plan".to_string(),
                fallback_reason: None,
                derived_trust: None,
                steps: vec![DispatchStepRecord {
                    step_index: 0,
                    bot_id: "bot-ui".to_string(),
                    bot_name: "小艺".to_string(),
                    driver: "mock".to_string(),
                    action: DispatchAction::CreateWorkItem,
                    title: "Compare approaches for caching".to_string(),
                    prompt: "Can you compare approaches for caching?".to_string(),
                    depends_on_steps: vec![],
                    best_of_n: 2,
                    candidate_drivers: vec!["mock".to_string(), "mock".to_string()],
                    candidate_attempt_ids: vec![],
                    target_attempt_id: None,
                    work_item_id: None,
                    attempt_id: None,
                    project_name: None,
                    created_project_path: None,
                    status: DispatchStepStatus::Pending,
                    error: None,
                }],
            }),
            vec![],
            vec![],
            true,
        );
        store.save().unwrap();
        msg.id
    };
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/chat/messages/{compare_msg_id}/confirm"))
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "force_mock": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Wait for both mock candidates to complete & auto-publish the anonymized comparison card!
    let mut found_card = false;
    for _ in 0..80 {
        let store = state.chat_store.lock().await;
        if let Some(msgs) = store.messages().get("superagent") {
            if let Some(card_msg) = msgs.iter().find(|m| m.comparison.is_some()) {
                let cmp = card_msg.comparison.as_ref().unwrap();
                assert_eq!(cmp.options.len(), 2);
                assert!(cmp.options.iter().all(|o| o.revealed_driver.is_none()));
                assert!(cmp.options.iter().all(|o| o.candidate_revision > 0));
                assert!(cmp.repo_path.is_some());
                assert!(!cmp.superseded);
                found_card = true;
                break;
            }
        }
        drop(store);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        found_card,
        "mock best_of_n=2 dispatch must automatically publish anonymized comparison card"
    );

    // Ensure unauthenticated /api/v1/query/views does NOT leak private assistant output (M5)
    let views_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/query/views")
                .header(header::HOST, &host)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let views_text =
        String::from_utf8_lossy(&to_bytes(views_resp.into_body(), 512 * 1024).await.unwrap())
            .into_owned();
    assert!(!views_text.contains("last_output_excerpt"));

    state.shutdown_gracefully(Duration::from_secs(2)).await;
}

#[tokio::test]
async fn r1_01_and_r1_02_isolate_search_db_per_repo_and_block_cross_bot_work_item_recall() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let shared_cfg = tempfile::tempdir().unwrap();
    let settings_path = shared_cfg.path().join("settings.json");

    let repo_a = dir_a.path().join("repo-a");
    let repo_b = dir_b.path().join("repo-b");
    fs::create_dir_all(&repo_a).unwrap();
    fs::create_dir_all(&repo_b).unwrap();
    init_repo(&repo_a);
    init_repo(&repo_b);

    let state_dir_a = dir_a.path().join("state-a");
    let state_dir_b = dir_b.path().join("state-b");

    let kernel_a = Kernel::new(
        RepoId(1),
        repo_a,
        &state_dir_a,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let kernel_b = Kernel::new(
        RepoId(2),
        repo_b,
        &state_dir_b,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();

    let state_a = AppState::new_with_settings(
        kernel_a,
        "tok-a".to_string(),
        49201,
        "code".to_string(),
        "alice".to_string(),
        manual_settings(),
        settings_path.clone(),
    );
    let state_b = AppState::new_with_settings(
        kernel_b,
        "tok-b".to_string(),
        49202,
        "code".to_string(),
        "alice".to_string(),
        manual_settings(),
        settings_path.clone(),
    );

    // R1-02: Separate per-repo search.db files under each repo's state_dir (NOT settings_path.parent()).
    assert!(state_dir_a.join("search.db").is_file());
    assert!(state_dir_b.join("search.db").is_file());
    assert!(!shared_cfg.path().join("search.db").exists());

    // R1-01: Seed a real WorkItem owned by bot-arch in kernel_a so sync_search_index_if_stale
    // indexes it naturally with its real origin channel.
    let (wi_arch, aid_arch) = {
        let mut k = state_a.kernel.lock().await;
        let tref = k.default_target_ref().clone();
        let wi = k
            .create_work_item(
                "ProjectNimbus secret",
                tref,
                TrustLevel::UntrustedExternal,
                vec![],
                2,
                10,
            )
            .unwrap();
        let aid = k
            .spawn_attempt(wi, None, CapSet::DEFAULT_LOCAL_SAFE, 11)
            .unwrap();
        let _ = k.start_attempt(aid, 12).unwrap();
        (wi, aid)
    };
    {
        let mut meta = state_a.attempt_meta.write().await;
        meta.insert(
            aid_arch.0,
            ade_kernel::server::AttemptRuntimeMeta {
                attempt_id: aid_arch.0,
                work_item_id: wi_arch.0,
                title: "ProjectNimbus secret".into(),
                prompt: "confidential architecture diff".into(),
                driver: "mock".into(),
                sandbox_tier: "local".into(),
                workspace_id: None,
                workspace_path: None,
                session_id: None,
                turns_used: 1,
                started_at_ms: 100,
                elapsed_ms: 100,
                verify_program: None,
                verify_args: vec![],
                bot_id: Some("bot-arch".into()),
                bot_name: Some("阿克".into()),
                bot_role: None,
                bot_avatar: None,
                reviewer_bot_id: None,
                updated_at_ms: 999_999,
                state_revision: None,
                parent_attempt_id: None,
            },
        );
    }
    {
        let mut store = state_a.chat_store.lock().await;
        store.register_work_item_channel(wi_arch.0, "bot:bot-arch".to_string());
        store.save().unwrap();
    }

    // Within repo A, asking about ProjectNimbus in bot:bot-ui DM MUST NOT leak bot-arch's work_item.
    let app_a = bound_router_for_legacy_test(state_a.clone());
    let host = format!("127.0.0.1:{}", state_a.bound_port);
    let resp_ui = app_a
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/chat/channels/bot:bot-ui/messages")
                .header(header::HOST, &host)
                .header(header::ORIGIN, format!("http://{host}"))
                .header("x-ade-arbiter-token", "tok-a")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "content": "ProjectNimbus 状态怎么样？",
                        "router_mode": "rule_only",
                        "force_mock": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_ui.status(), StatusCode::OK);
    let body_ui = String::from_utf8_lossy(&to_bytes(resp_ui.into_body(), 256 * 1024).await.unwrap())
        .into_owned();
    assert!(
        !body_ui.contains("ProjectNimbus secret"),
        "bot:bot-ui DM must not leak bot-arch work_item via recall: {body_ui}"
    );

    // Verify sync_search_index_if_stale wrote the real origin channel_id onto the work_item doc.
    {
        let idx_a = state_a.search_index.lock().await;
        let hits_a = idx_a.recall_relevant("ProjectNimbus", 5).unwrap();
        let wi_hit = hits_a
            .iter()
            .find(|h| h.kind == "work_item" && h.work_item_id == Some(wi_arch.0))
            .expect("sync_search_index_if_stale must index the work_item");
        assert_eq!(wi_hit.bot_id.as_deref(), Some("bot-arch"));
        assert_eq!(wi_hit.channel_id.as_deref(), Some("bot:bot-arch"));
    }

    // Repo B's isolated search index MUST NOT see ProjectNimbus at all.
    {
        let idx_b = state_b.search_index.lock().await;
        let hits_b = idx_b.recall_relevant("ProjectNimbus", 5).unwrap();
        assert!(hits_b.is_empty(), "repo B must not recall repo A documents");
    }

    // Positive check: bot:bot-arch DM scope recalls its own work_item via router memory block,
    // while bot:bot-ui DM scope does not.
    let arch_outcome = ade_kernel::chat::TaskOutcomeCard {
        work_item_id: wi_arch.0,
        title: "ProjectNimbus secret".into(),
        state: "Executing".into(),
        bot_id: Some("bot-arch".into()),
        bot_name: Some("阿克".into()),
        changed_files: vec![],
        summary: "confidential architecture diff".into(),
        origin_channel_id: Some("bot:bot-arch".into()),
        updated_at_ms: 999_999,
        trust: "untrusted_external".into(),
    };
    let bots_snap = state_a.settings.read().await.bots.clone();
    let arch_mem = ade_kernel::chat::format_router_memory_block(
        "bot:bot-arch",
        &ade_kernel::chat::RouterMemoryContext::default(),
        std::slice::from_ref(&arch_outcome),
        &bots_snap,
    );
    assert!(
        arch_mem.contains("ProjectNimbus secret"),
        "bot:bot-arch DM router memory must recall its own work_item: {arch_mem}"
    );
    let ui_mem = ade_kernel::chat::format_router_memory_block(
        "bot:bot-ui",
        &ade_kernel::chat::RouterMemoryContext::default(),
        &[arch_outcome],
        &bots_snap,
    );
    assert!(
        !ui_mem.contains("ProjectNimbus secret"),
        "bot:bot-ui DM router memory must not leak bot-arch work_item: {ui_mem}"
    );

    // R1-01 regression: Evicting a group work item's origin channel must fail closed in bot DM.
    let (wi_evicted, aid_evicted) = {
        let mut k = state_a.kernel.lock().await;
        let tref = k.default_target_ref().clone();
        let wi = k
            .create_work_item(
                "EvictedGroupVault secret",
                tref,
                TrustLevel::HumanAuthored,
                vec![],
                2,
                20,
            )
            .unwrap();
        let aid = k
            .spawn_attempt(wi, None, CapSet::DEFAULT_LOCAL_SAFE, 21)
            .unwrap();
        let _ = k.start_attempt(aid, 22).unwrap();
        (wi, aid)
    };
    {
        let mut meta = state_a.attempt_meta.write().await;
        meta.insert(
            aid_evicted.0,
            ade_kernel::server::AttemptRuntimeMeta {
                attempt_id: aid_evicted.0,
                work_item_id: wi_evicted.0,
                title: "EvictedGroupVault secret".into(),
                prompt: "evicted group data".into(),
                driver: "mock".into(),
                sandbox_tier: "local".into(),
                workspace_id: None,
                workspace_path: None,
                session_id: None,
                turns_used: 1,
                started_at_ms: 200,
                elapsed_ms: 100,
                verify_program: None,
                verify_args: vec![],
                bot_id: Some("bot-arch".into()),
                bot_name: Some("阿克".into()),
                bot_role: None,
                bot_avatar: None,
                reviewer_bot_id: None,
                updated_at_ms: 1_000_000,
                state_revision: None,
                parent_attempt_id: None,
            },
        );
    }
    {
        let mut store = state_a.chat_store.lock().await;
        store.register_work_item_channel(wi_evicted.0, "group:grp-secret".to_string());
        for i in 10_000u64..10_505u64 {
            store.register_work_item_channel(i, "group:grp-noise".to_string());
        }
        assert!(
            store.work_item_channel(wi_evicted.0).is_none(),
            "old group origin must have been evicted by MAX_TRACKED_WORK_ITEMS"
        );
        store.save().unwrap();
    }
    state_a
        .last_search_sync_ms
        .store(0, std::sync::atomic::Ordering::Relaxed);
    let resp_evicted = app_a
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/chat/channels/bot:bot-arch/messages")
                .header(header::HOST, &host)
                .header(header::ORIGIN, format!("http://{host}"))
                .header("x-ade-arbiter-token", "tok-a")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "content": "EvictedGroupVault 状态怎么样？",
                        "router_mode": "rule_only",
                        "force_mock": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_evicted.status(), StatusCode::OK);
    let body_evicted =
        String::from_utf8_lossy(&to_bytes(resp_evicted.into_body(), 256 * 1024).await.unwrap())
            .into_owned();
    assert!(
        !body_evicted.contains("EvictedGroupVault secret"),
        "bot:bot-arch DM must NOT leak evicted group work_item: {body_evicted}"
    );

    state_a.shutdown_gracefully(Duration::from_secs(2)).await;
    state_b.shutdown_gracefully(Duration::from_secs(2)).await;
}

#[tokio::test]
async fn r2_02_partial_over_budget_dag_step_stays_failed_and_is_not_dispatched() {
    use ade_kernel::chat::{
        ChatRole, DispatchAction, DispatchMode, DispatchPlanRecord, DispatchStepRecord,
        DispatchStepStatus, RouterEngine,
    };

    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);
    let state_dir = tmp.path().join("state");
    let settings_path = tmp.path().join("settings.json");

    let kernel = Kernel::new(
        RepoId(1),
        repo,
        &state_dir,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let state = AppState::new_with_settings(
        kernel,
        "tok-r202".to_string(),
        49203,
        "code".to_string(),
        "alice".to_string(),
        manual_settings(),
        settings_path,
    );

    let msg_id = {
        let mut store = state.chat_store.lock().await;
        let plan = DispatchPlanRecord {
            mode: DispatchMode::SplitDag,
            router_engine: RouterEngine::Rule,
            denoised_summary: "Two-step budget test".to_string(),
            rationale: "Test partial over-budget handling".to_string(),
            fallback_reason: None,
            derived_trust: None,
            steps: vec![
                DispatchStepRecord {
                    step_index: 1,
                    bot_id: "bot-arch".to_string(),
                    bot_name: "阿克".to_string(),
                    driver: "mock".to_string(),
                    action: DispatchAction::CreateWorkItem,
                    title: "Oversized step".to_string(),
                    prompt: "a".repeat(560_000),
                    depends_on_steps: vec![],
                    best_of_n: 1,
                    candidate_drivers: vec![],
                    candidate_attempt_ids: vec![],
                    target_attempt_id: None,
                    work_item_id: None,
                    attempt_id: None,
                    project_name: None,
                    created_project_path: None,
                    status: DispatchStepStatus::Pending,
                    error: None,
                },
                DispatchStepRecord {
                    step_index: 2,
                    bot_id: "bot-ui".to_string(),
                    bot_name: "小艺".to_string(),
                    driver: "mock".to_string(),
                    action: DispatchAction::CreateWorkItem,
                    title: "Normal step".to_string(),
                    prompt: "Small prompt".to_string(),
                    depends_on_steps: vec![],
                    best_of_n: 1,
                    candidate_drivers: vec![],
                    candidate_attempt_ids: vec![],
                    target_attempt_id: None,
                    work_item_id: None,
                    attempt_id: None,
                    project_name: None,
                    created_project_path: None,
                    status: DispatchStepStatus::Pending,
                    error: None,
                },
            ],
        };
        let msg = store.append_message(
            "superagent".to_string(),
            ChatRole::Superagent,
            None,
            "SuperAgent".to_string(),
            "Confirm plan".to_string(),
            1000,
            Some(plan),
            vec![],
            vec![],
            true,
        );
        store.save().unwrap();
        msg.id
    };

    let app = bound_router_for_legacy_test(state.clone());
    let host = format!("127.0.0.1:{}", state.bound_port);
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/chat/messages/{msg_id}/confirm"))
                .header(header::HOST, &host)
                .header(header::ORIGIN, format!("http://{host}"))
                .header("x-ade-arbiter-token", "tok-r202")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"force_mock":true}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap()).unwrap();
    let steps = body_json["message"]["dispatch"]["steps"]
        .as_array()
        .expect("steps array");
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["status"], "failed");
    assert!(steps[0]["work_item_id"].is_null());
    assert!(steps[0]["error"]
        .as_str()
        .unwrap_or("")
        .contains("ContextBudgetExceeded"));
    assert_eq!(steps[1]["status"], "dispatched");
    assert!(steps[1]["work_item_id"].is_u64());

    let k = state.kernel.lock().await;
    assert_eq!(k.work_items.len(), 1);
    assert!(k.work_items.values().all(|w| w.title != "Oversized step"));
    drop(k);

    state.shutdown_gracefully(Duration::from_secs(2)).await;
}

#[tokio::test]
async fn r1_03_followup_downgrades_execution_trust_and_chat_recall_keeps_untrusted_tag() {
    use ade_kernel::chat::{ChatRole, DispatchMode, DispatchPlanRecord, RouterEngine};

    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);
    let state_dir = tmp.path().join("state");
    let settings_path = tmp.path().join("settings.json");

    // 1. Resume HumanAuthored attempt with UntrustedExternal derived_trust -> WAL downgrade blocks AutoAllow.
    let (wid, aid) = {
        let mut k = Kernel::new(
            RepoId(1),
            repo.clone(),
            &state_dir,
            CloneStrategy::CowLocalNoHardlinks,
            2,
        )
        .unwrap();
        let tref = k.default_target_ref().clone();
        let wid = k
            .create_work_item("Human ticket", tref, TrustLevel::HumanAuthored, vec![], 4, 10)
            .unwrap();
        let aid = k
            .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11)
            .unwrap();
        let _ = k.start_attempt(aid, 12).unwrap();
        k.record_candidate_diff_and_attention(aid, "ready", 13)
            .unwrap();
        let authority =
            common::human_followup(&mut k, aid, "continue using recalled external note");
        k.resume_attempt_for_followup_with_trust(
            authority,
            aid,
            "continue using recalled external note",
            Some(TrustLevel::UntrustedExternal),
            14,
        )
        .unwrap();
        assert_eq!(
            k.attempts.get(&aid).unwrap().execution_trust,
            TrustLevel::UntrustedExternal
        );
        // Low-risk TicketWriteback must NOT AutoAllow once execution_trust is UntrustedExternal.
        let req_id = k.next_request_id();
        let manifest = ActionManifest {
            request_id: req_id,
            attempt_id: aid,
            attempt_epoch: AttemptEpoch(1),
            lease_generation: 1,
            action_class: ActionClass::TicketWriteback,
            exe_path: "/usr/bin/true".into(),
            exe_digest: [0; 32],
            argv: vec![],
            cwd_rel: ".".into(),
            env_hash: [0; 32],
            tree_oid: "t0".into(),
            target_resource: "ticket:local/1".into(),
            expected_old: None,
            policy_deps: k.action_policy_deps(aid).unwrap(),
            affected_paths: vec![],
            identity: Default::default(),
        };
        let eff = k
            .request_action(aid, manifest, 15)
            .unwrap();
        assert!(eff.is_none(), "UntrustedExternal follow-up must block AutoAllow");
        (wid, aid)
    };

    // Reopen kernel from WAL and verify AttemptTrustDowngraded persisted across recovery.
    let reopened = Kernel::new(
        RepoId(1),
        repo.clone(),
        &state_dir,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    assert_eq!(
        reopened.attempts.get(&aid).unwrap().execution_trust,
        TrustLevel::UntrustedExternal
    );
    let _ = wid;

    // 2. Unlinked direct-reply chat message with derived_trust="untrusted_external" aged past 8 turns
    // MUST still be recalled with trust="untrusted_external".
    let state = AppState::new_with_settings(
        reopened,
        "tok-r103".to_string(),
        49204,
        "code".to_string(),
        "alice".to_string(),
        manual_settings(),
        settings_path,
    );
    {
        let mut store = state.chat_store.lock().await;
        store.append_message(
            "superagent".to_string(),
            ChatRole::Superagent,
            None,
            "SuperAgent".to_string(),
            "Summary mentioning ExternalBeaconToken from untrusted source".to_string(),
            100,
            Some(DispatchPlanRecord {
                mode: DispatchMode::DirectReply,
                router_engine: RouterEngine::Rule,
                denoised_summary: "status".to_string(),
                rationale: "cited external".to_string(),
                fallback_reason: None,
                derived_trust: Some("untrusted_external".to_string()),
                steps: vec![],
            }),
            vec![],
            vec![],
            false,
        );
        for i in 1..=9u64 {
            store.append_message(
                "superagent".to_string(),
                ChatRole::User,
                None,
                "alice".to_string(),
                format!("filler message {i}"),
                200 + i,
                None,
                vec![],
                vec![],
                false,
            );
        }
        store.save().unwrap();
    }
    let app = bound_router_for_legacy_test(state.clone());
    let host = format!("127.0.0.1:{}", state.bound_port);
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/chat/channels/superagent/messages")
                .header(header::HOST, &host)
                .header(header::ORIGIN, format!("http://{host}"))
                .header("x-ade-arbiter-token", "tok-r103")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "content": "ExternalBeaconToken 状态怎么样？",
                        "router_mode": "rule_only",
                        "force_mock": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    // Confirm the aged-out unlinked message was indexed with untrusted_external trust
    // and propagates untrusted_external through compute_router_memory_trust.
    let recalled_items: Vec<ade_kernel::chat::RecalledMemoryItem> = {
        let idx = state.search_index.lock().await;
        idx.recall_relevant("ExternalBeaconToken", 5)
            .unwrap()
            .into_iter()
            .filter(|h| h.snippet.contains("ExternalBeaconToken"))
            .map(|hit| ade_kernel::chat::RecalledMemoryItem {
                doc_id: hit.doc_id,
                kind: hit.kind,
                title: hit.title,
                snippet: hit.snippet,
                channel_id: hit.channel_id,
                work_item_id: hit.work_item_id,
                trust: hit.trust.unwrap_or_else(|| "internal_derived".to_string()),
            })
            .collect()
    };
    assert!(
        recalled_items.iter().any(|i| i.trust == "untrusted_external"),
        "aged-out untrusted chat message must retain untrusted_external tag in SearchIndex: {recalled_items:?}"
    );
    let bots_snap = state.settings.read().await.bots.clone();
    let derived = ade_kernel::chat::compute_router_memory_trust(
        "superagent",
        &ade_kernel::chat::RouterMemoryContext {
            recalled_memories: recalled_items,
            ..Default::default()
        },
        &[],
        &bots_snap,
    );
    assert_eq!(derived.as_deref(), Some("untrusted_external"));

    state.shutdown_gracefully(Duration::from_secs(2)).await;
}

/// Authenticated JSON client for one in-process router.
struct TestApi {
    app: axum::Router,
    state: AppState,
    repo: std::path::PathBuf,
    _tmp: TempDir,
}

impl TestApi {
    fn new() -> Self {
        Self::with_state(|_| {})
    }

    /// `configure` runs before the router takes its copy of the state.
    fn with_state(configure: impl FnOnce(&mut AppState)) -> Self {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_repo(&repo);
        let layout =
            WorkspaceLayout::resolve(&repo, Some(&tmp.path().join("tomo-home")), None, None)
                .unwrap();
        let kernel =
            Kernel::new_with_layout(RepoId(1), &layout, CloneStrategy::CowLocalNoHardlinks, 4)
                .unwrap();
        let mut state =
            AppState::new(kernel, generate_session_token(), 49_777, "echo".into(), "alice".into());
        configure(&mut state);
        let _pump = spawn_projector_pump(state.clone());
        Self {
            app: bound_router_for_legacy_test(state.clone()),
            state,
            repo,
            _tmp: tmp,
        }
    }

    /// Error bodies are plain text and come back as a JSON string.
    async fn call(
        &self,
        method: &str,
        uri: &str,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let resp = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::HOST, "127.0.0.1:49777")
                    .header(header::ORIGIN, "http://127.0.0.1:49777")
                    .header("x-ade-arbiter-token", self.state.session_token.as_str())
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(if body.is_null() { Body::empty() } else { Body::from(body.to_string()) })
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap();
        let value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| String::from_utf8_lossy(&bytes).to_string().into());
        (status, value)
    }

    /// Launches a mock task and waits until its turn has settled. Returns `(work item, attempt)`.
    async fn mock_task(&self, recipe: serde_json::Value) -> (u64, u64) {
        let mut body = serde_json::json!({
            "title": "Mock task", "prompt": "do it", "driver": "mock",
            "sandbox_tier": test_sandbox_tier()
        });
        if !recipe.is_null() {
            body["verify_recipe"] = recipe;
        }
        let (status, json) = self.call("POST", "/api/v1/arbiter/tasks", body).await;
        assert_eq!(status, StatusCode::OK, "{json}");
        let aid = json["attempt_ids"][0].as_u64().unwrap();
        self.settle(aid).await;
        (json["work_item_id"].as_u64().unwrap(), aid)
    }

    async fn settle(&self, aid: u64) {
        for _ in 0..200 {
            let waiting = self.attempt_state(aid).await == ade_proto::AttemptState::WaitingHuman;
            let idle = self
                .state
                .attempt_ops
                .lock()
                .unwrap()
                .get(&ade_proto::AttemptId(aid))
                .is_none_or(|op| *op == ade_kernel::server::AttemptOpState::Idle);
            if waiting && idle {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("attempt {aid} did not settle");
    }

    async fn attempt_state(&self, aid: u64) -> ade_proto::AttemptState {
        self.state.kernel.lock().await.attempts[&ade_proto::AttemptId(aid)].state
    }

    async fn work_state(&self, wid: u64) -> ade_proto::WorkState {
        self.state.kernel.lock().await.work_items[&ade_proto::WorkItemId(wid)].state
    }

    async fn verify(&self, aid: u64, body: serde_json::Value) -> (StatusCode, serde_json::Value) {
        let uri = format!("/api/v1/arbiter/attempts/{aid}/verify-merge");
        self.call("POST", &uri, body).await
    }

    /// Dedupe keys of unresolved attention items as the notification bell sees them.
    async fn open_attentions(&self) -> Vec<String> {
        tokio::time::sleep(Duration::from_millis(80)).await;
        let views = self.state.views.read().await;
        let (_, inbox) = ade_projector::ViewProjector::snapshot(&views.inbox);
        inbox
            .items
            .iter()
            .filter(|(_, item)| !item.resolved)
            .map(|(_, item)| item.attention.dedupe_key.clone())
            .collect()
    }

    fn head(&self) -> String {
        PrivateIntegrationRepo::target_head_oid(&self.repo, "refs/heads/main").unwrap()
    }
}

#[tokio::test]
async fn failed_verify_leaves_no_zombie_and_allows_abort_followup_and_gc() {
    use ade_proto::{AttemptState, WorkState};
    let api = TestApi::new();
    let init_head = api.head();
    let failing = serde_json::json!({ "program": "test", "args": ["-f", "missing.txt"] });

    let (wid, aid) = api.mock_task(failing.clone()).await;
    assert_eq!(api.open_attentions().await, vec![format!("review-ready:{aid}")]);
    let (status, json) = api.verify(aid, serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["ok"], false);
    assert_eq!(json["outcome"], "Failed");
    assert!(json["detail"].as_str().unwrap().contains("Verification failed"), "{json}");
    assert!(json["backup_ref"].is_null());
    assert_eq!(api.head(), init_head);
    assert_eq!(api.attempt_state(aid).await, AttemptState::Failed);
    assert_eq!(api.work_state(wid).await, WorkState::WaitingHuman);
    // T9.5: Failed is terminal, so the attempt must have zero open attentions.
    assert!(api.open_attentions().await.is_empty());

    // Aborting the failed attempt closes the WorkItem and frees its workspace for GC.
    let abort = serde_json::to_value(KernelCommand::Abort {
        attempt_id: ade_proto::AttemptId(aid),
        reason: "test".into(),
    })
    .unwrap();
    let (status, json) = api.call("POST", "/api/v1/arbiter/command", abort.clone()).await;
    assert_eq!((status, &json["confirmed_stopped"]), (StatusCode::OK, &true.into()), "{json}");
    assert_eq!(api.work_state(wid).await, WorkState::Cancelled);
    assert!(api.open_attentions().await.is_empty());
    let (_, json) = api.call("POST", "/api/v1/arbiter/command", abort).await;
    assert_eq!(json["already_terminal"], true);
    let gc_uri = format!("/api/v1/arbiter/work-items/{wid}/gc");
    let (_, json) = api.call("POST", &gc_uri, serde_json::Value::Null).await;
    assert_eq!(json["reclaimed"], 1, "{json}");

    // A follow-up clears the failure notice and reopens the WorkItem.
    let (wid, aid) = api.mock_task(failing).await;
    api.verify(aid, serde_json::json!({})).await;
    let (status, json) = api
        .call(
            "POST",
            &format!("/api/v1/arbiter/attempts/{aid}/followup"),
            serde_json::json!({ "prompt": "fix it" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    api.settle(aid).await;
    assert_eq!(api.open_attentions().await, vec![format!("review-ready:{aid}")]);

    // R1-07: GC must NOT silently cancel a leased attempt; it skips it until the user cancels.
    let gc_uri = format!("/api/v1/arbiter/work-items/{wid}/gc");
    let (_, json) = api.call("POST", &gc_uri, serde_json::Value::Null).await;
    assert_eq!(json["reclaimed"], 0, "{json}");
    assert_eq!(api.attempt_state(aid).await, AttemptState::WaitingHuman);
    assert_eq!(api.work_state(wid).await, WorkState::WaitingHuman);

    let abort = serde_json::to_value(KernelCommand::Abort {
        attempt_id: ade_proto::AttemptId(aid),
        reason: "explicit cancel before gc".into(),
    })
    .unwrap();
    let (status, _) = api.call("POST", "/api/v1/arbiter/command", abort).await;
    assert_eq!(status, StatusCode::OK);
    let (_, json) = api.call("POST", &gc_uri, serde_json::Value::Null).await;
    assert_eq!(json["reclaimed"], 1, "{json}");
    assert_eq!(api.work_state(wid).await, WorkState::Cancelled);
}

#[tokio::test]
async fn human_verify_recipe_is_validated_and_never_weakens_the_frozen_gate() {
    let api = TestApi::new();
    let init_head = api.head();
    let (_, aid) = api.mock_task(serde_json::Value::Null).await;

    let (status, _) = api.verify(aid, serde_json::json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    for bad in [
        serde_json::json!({ "program": "sh", "args": ["-c", "true"] }),
        serde_json::json!({ "program": "true" }),
        serde_json::json!({ "program": "./verify" }),
        serde_json::json!({ "program": "git", "args": ["--version"] }),
        serde_json::json!({ "program": "tomo-missing-tool", "args": ["x"] }),
    ] {
        let (status, json) = api.verify(aid, serde_json::json!({ "verify_recipe": bad })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad} -> {json}");
        assert_eq!(api.attempt_state(aid).await, ade_proto::AttemptState::WaitingHuman);
    }
    assert_eq!(api.head(), init_head);

    let good = serde_json::json!({
        "verify_recipe": { "program": "test", "args": ["-f", "app.txt"] },
        "sandbox_tier": test_sandbox_tier()
    });
    let (status, json) = api.verify(aid, good).await;
    assert_eq!((status, &json["ok"]), (StatusCode::OK, &true.into()), "{json}");
    assert!(json["detail"].is_null());
    assert_ne!(api.head(), init_head);
}

#[tokio::test]
async fn zero_diff_attempt_returns_conflict_and_refused_adoption_keeps_winner() {
    use ade_proto::AttemptState;
    let api = TestApi::new();
    let (wid, aid) = {
        let mut k = api.state.kernel.lock().await;
        let tref = k.default_target_ref().clone();
        let wid = k
            .create_work_item("Question", tref, TrustLevel::HumanAuthored, vec![], 2, 10)
            .unwrap();
        let aid = k.spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 11).unwrap();
        k.start_attempt(aid, 12).unwrap();
        k.record_candidate_diff_and_attention(aid, "Just an answer", 13)
            .unwrap();
        (wid, aid)
    };
    tokio::time::sleep(Duration::from_millis(80)).await;
    let (_, views) = api.call("GET", "/api/v1/query/views", serde_json::Value::Null).await;
    let summary = views["inbox"]["items"][format!("review-ready:{}", aid.0)]["attention"]
        ["summary"]
        .as_str()
        .unwrap();
    assert!(summary.contains("without code changes") && !summary.contains("Ready for review"));

    let rev = || async { api.state.kernel.lock().await.attempts[&aid].state_revision };
    let rev_before = rev().await;
    let body = serde_json::json!({ "verify_recipe": { "program": "test", "args": ["-f", "app.txt"] } });
    let (status, json) = api.verify(aid.0, body).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(json.as_str().unwrap().contains("no code changes"));
    assert_eq!(rev().await, rev_before, "a zero-diff refusal must not change state");

    // The workspace gained a file after the clean turn, so "no code" adoption must be refused.
    let ws_path = {
        let k = api.state.kernel.lock().await;
        let ws = k.attempts[&aid].workspace_id.unwrap();
        k.workspaces.path(ws).unwrap().to_path_buf()
    };
    fs::write(ws_path.join("late.txt"), "x").unwrap();
    let adopt_uri = format!("/api/v1/arbiter/work-items/{}/adopt", wid.0);
    let adopt = serde_json::json!({
        "attempt_id": aid.0, "expected_repo_path": api.repo.to_string_lossy()
    });
    let (status, _) = api.call("POST", &adopt_uri, adopt.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(api.attempt_state(aid.0).await, AttemptState::WaitingHuman);
    assert!(ws_path.join("late.txt").exists());

    // `attempt_outputs` was never filled (as after a restart) and is rebuilt from the WAL.
    fs::remove_file(ws_path.join("late.txt")).unwrap();
    let (status, json) = api.call("POST", &adopt_uri, adopt).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["retained_for_merge"], false);
    assert_eq!(api.attempt_state(aid.0).await, AttemptState::Integrated);
}

#[tokio::test]
async fn infra_verify_failure_keeps_unchanged_candidate_adoptable() {
    let api = TestApi::new();
    let (wid, aid) = api
        .mock_task(serde_json::json!({
            "program": "test", "args": ["-f", "app.txt"], "min_test_count": 3
        }))
        .await;
    // Passing without the required test count is Invalidated, which bumps the revision.
    let (_, json) = api.verify(aid, serde_json::json!({})).await;
    assert_eq!(json["outcome"], "Invalidated", "{json}");
    assert!(json["detail"].as_str().unwrap().contains("observed test count"), "{json}");
    assert_eq!(api.work_state(wid).await, ade_proto::WorkState::WaitingHuman);
    assert_eq!(api.open_attentions().await, vec![format!("anti-tamper:{aid}")]);

    // Re-selecting the same command must not drop the frozen minimum test count.
    let same = serde_json::json!({ "verify_recipe": { "program": "test", "args": ["-f", "app.txt"] } });
    let (_, json) = api.verify(aid, same).await;
    assert_eq!(json["outcome"], "Invalidated", "{json}");

    let (status, json) = api
        .call(
            "POST",
            &format!("/api/v1/arbiter/work-items/{wid}/adopt"),
            serde_json::json!({ "attempt_id": aid, "expected_repo_path": api.repo.to_string_lossy() }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["retained_for_merge"], true);
}

#[tokio::test]
async fn views_expose_presets_and_settings_expose_cli_paths_and_verify_warnings() {
    let api = TestApi::new();
    fs::write(api.repo.join("Cargo.toml"), "[package]\nname=\"x\"\n").unwrap();
    let (_, views) = api.call("GET", "/api/v1/query/views", serde_json::Value::Null).await;
    let presets = views["verify_presets"].as_array().unwrap();
    assert_eq!(presets[0]["id"], "cargo-test");
    assert_eq!(presets[0]["program"], "cargo");
    assert_eq!(presets[0]["args"], serde_json::json!(["test"]));

    let uri = "/api/v1/arbiter/settings";
    let (_, current) = api.call("GET", uri, serde_json::Value::Null).await;
    assert!(current["installed_cli_paths"].is_object());
    let mut settings = current["settings"].clone();
    settings["agy_bin"] = "/bin/ls".into();
    settings["default_driver"] = "gemini".into();
    settings["default_verify_program"] = "tomo-missing-tool".into();
    let (status, saved) = api.call("PUT", uri, settings).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["settings"]["default_driver"], "agy");
    assert!(saved["warnings"][0].as_str().unwrap().contains("tomo-missing-tool"));
    let (_, reread) = api.call("GET", uri, serde_json::Value::Null).await;
    assert!(reread["installed_cli_paths"]["agy"].as_str().unwrap().ends_with("/ls"));
    assert!(reread["installed_clis"].as_array().unwrap().iter().any(|c| c == "agy"));
}

#[tokio::test]
async fn chat_cancel_removes_only_unanswered_messages() {
    let api = std::sync::Arc::new(TestApi::new());
    let post = "/api/v1/chat/channels/superagent/messages";
    let cancel = "/api/v1/chat/channels/superagent/messages/cancel";
    let id = |s: &str| serde_json::json!({ "client_request_id": s });

    let (status, json) = api.call("POST", cancel, id("never-sent")).await;
    assert_eq!((status, json), (StatusCode::OK, serde_json::json!({"ok": true, "cancelled": false})));
    assert_eq!(api.call("POST", cancel, id("")).await.0, StatusCode::BAD_REQUEST);

    // An answered request can no longer be cancelled and keeps its messages.
    let (status, json) = api
        .call(
            "POST",
            post,
            serde_json::json!({
                "content": "进展如何？", "force_mock": true, "client_request_id": "req-1"
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert!(json["reply_messages"][0].get("source_message_id").is_none());
    let (_, json) = api.call("POST", cancel, id("req-1")).await;
    assert_eq!(json["cancelled"], false);
    assert_eq!(api.state.chat_store.lock().await.total_messages(), 2);

    // Hold the request in planning with a CLI planner that never answers.
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        let shim = api.repo.parent().unwrap().join("slow-claude");
        fs::write(&shim, "#!/bin/sh\nexec sleep 30\n").unwrap();
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
        api.state.settings.write().await.claude_bin = shim.to_string_lossy().to_string();
        *api.state.installed_clis.write().await = vec!["claude".to_string()];

        let bg = {
            let api = api.clone();
            tokio::spawn(async move {
                let body = serde_json::json!({
                    "content": "build a thing", "router_mode": "auto", "client_request_id": "req-2"
                });
                api.call("POST", post, body).await
            })
        };
        for _ in 0..200 {
            if api.state.chat_store.lock().await.total_messages() == 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(api.state.chat_store.lock().await.total_messages(), 3);
        let started = std::time::Instant::now();
        let (_, json) = api.call("POST", cancel, id("req-2")).await;
        assert_eq!(json["cancelled"], true);
        let (status, json) = bg.await.unwrap();
        assert_eq!((status, &json["cancelled"]), (StatusCode::OK, &true.into()), "{json}");
        assert!(json["reply_messages"].as_array().unwrap().is_empty());
        assert!(started.elapsed() < Duration::from_secs(5), "cancel must interrupt planning");
        assert_eq!(api.state.chat_store.lock().await.total_messages(), 2);
        assert!(api.state.kernel.lock().await.work_items.is_empty());
        // Repeating the cancel is harmless.
        let (_, json) = api.call("POST", cancel, id("req-2")).await;
        assert_eq!(json["cancelled"], true);
    }
}

#[tokio::test]
async fn attachment_replies_link_to_source_and_public_views_hide_names_and_paths() {
    let api = TestApi::new();
    let resp = api
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/chat/attachments")
                .header(header::HOST, "127.0.0.1:49777")
                .header(header::ORIGIN, "http://127.0.0.1:49777")
                .header("x-ade-arbiter-token", api.state.session_token.as_str())
                .header("x-tomo-filename", "payroll-secret.md")
                .header(header::CONTENT_TYPE, "text/markdown")
                .body(Body::from("classified body"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let att: serde_json::Value =
        serde_json::from_slice(&to_bytes(resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
    let stored_file = att["file"].as_str().unwrap().to_string();

    let (status, json) = api
        .call(
            "POST",
            "/api/v1/chat/channels/superagent/messages",
            serde_json::json!({
                "content": "@小艺 实现一个新的导出按钮", "force_mock": true, "auto_dispatch": true,
                "attachments": [att]
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let reply = &json["reply_messages"][0];
    assert_eq!(reply["source_message_id"], json["user_message"]["id"], "{json}");
    let aid = reply["linked_attempt_ids"][0].as_u64().expect("mock task must be dispatched");
    api.settle(aid).await;
    api.open_attentions().await;

    let (_, views) = api.call("GET", "/api/v1/query/views", serde_json::Value::Null).await;
    let public = views.to_string();
    for secret in ["payroll-secret", "classified body", stored_file.as_str(), "source_message_id"] {
        if let Some(pos) = public.find(secret) {
            let from = (0..=pos.saturating_sub(300)).rev().find(|&i| public.is_char_boundary(i));
            panic!("public views leaked {secret:?}: {}", &public[from.unwrap_or(0)..pos]);
        }
    }
}

#[tokio::test]
async fn quarantined_workspace_gc_and_delete_completed_work_item_record() {
    use ade_proto::{AttemptId, WorkspaceState};
    let api = TestApi::new();
    let (wid, aid) = api.mock_task(serde_json::Value::Null).await;

    // Active / waiting task cannot be deleted.
    let del_uri = format!("/api/v1/arbiter/work-items/{wid}");
    let (status, _) = api.call("DELETE", &del_uri, serde_json::Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Abort so the WorkItem and attempt are terminal; simulate restart replay Quarantined state.
    let abort = serde_json::to_value(KernelCommand::Abort {
        attempt_id: AttemptId(aid),
        reason: "done".into(),
    })
    .unwrap();
    let (status, _) = api.call("POST", "/api/v1/arbiter/command", abort).await;
    assert_eq!(status, StatusCode::OK);
    let ws_id = {
        let mut k = api.state.kernel.lock().await;
        let ws = k.attempts.get(&AttemptId(aid)).unwrap().workspace_id.unwrap();
        k.workspaces.mark_quarantined(ws).unwrap();
        assert_eq!(k.workspaces.state(ws), Some(WorkspaceState::Quarantined));
        ws
    };

    // GC reconciles Quarantined -> Retained and reclaims disk cleanly.
    let gc_uri = format!("/api/v1/arbiter/work-items/{wid}/gc");
    let (status, json) = api.call("POST", &gc_uri, serde_json::Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["reclaimed"], 1, "{json}");
    assert_eq!(
        api.state.kernel.lock().await.workspaces.state(ws_id),
        Some(WorkspaceState::Absent)
    );

    // Deleting the finished record hides it in /api/v1/query/views and persists in chat_store.
    let (status, json) = api.call("DELETE", &del_uri, serde_json::Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let (_, views) = api.call("GET", "/api/v1/query/views", serde_json::Value::Null).await;
    assert!(views["hidden_work_items"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!(wid)));
}

#[tokio::test]
async fn failed_launch_is_rolled_back_by_the_kernel_and_not_by_a_human() {
    use ade_proto::{AttemptState, Principal};
    let api = TestApi::new();
    // Attempt workspaces cannot be provisioned once their parent directory is a file.
    let ws_dir = api.state.kernel.lock().await.workspaces_dir().to_path_buf();
    fs::remove_dir_all(&ws_dir).unwrap();
    fs::write(&ws_dir, "not a directory").unwrap();

    let body = serde_json::json!({
        "title": "t", "prompt": "p", "driver": "mock", "sandbox_tier": test_sandbox_tier()
    });
    let (status, json) = api.call("POST", "/api/v1/arbiter/tasks", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");
    let k = api.state.kernel.lock().await;
    assert!(k.attempts.values().all(|a| a.state == AttemptState::Cancelled));
    assert_eq!(k.attempts.len(), 1);
    assert!(k.event_log().iter().all(|e| !matches!(e.principal, Principal::Human(_))));
}

#[tokio::test]
async fn human_commands_persist_command_id_and_auth_method() {
    use ade_proto::{
        AuthMethod, EffectId, EffectPhase, KernelDomainEvent, Principal, WorkspaceState,
    };
    let api = TestApi::new();
    let (_, aid) = api.mock_task(serde_json::Value::Null).await;
    let aid = ade_proto::AttemptId(aid);
    let mount = api.state.kernel.lock().await.mount_generation;

    // An `Unknown` effect of this attempt is reconciled by the human.
    {
        let mut k = api.state.kernel.lock().await;
        let ev = k.event_log().last().unwrap().clone();
        let mut ev = ade_proto::EventEnvelope {
            seq_id: ev.seq_id + 1000,
            event_id: ev.seq_id + 1000,
            transaction_id: ev.seq_id + 1000,
            principal: Principal::Kernel,
            payload: KernelDomainEvent::HeartbeatTick { workspace_id: None },
            ..ev
        };
        let effect = ade_kernel::wal::EffectRecord {
            effect_id: EffectId(1),
            attempt_id: aid,
            action_class: ActionClass::TicketWriteback,
            target_resource: "ticket:local/1".into(),
            operation_id: "op".into(),
            phase: EffectPhase::Intent,
            detail: String::new(),
            authorization: Some(ade_proto::AuthorizationSource::Rule(
                ade_proto::RuleId(1),
                ade_proto::PolicyProofRef {
                    kind: ade_proto::PolicyDecisionKind::ExecuteStandingRule(ade_proto::RuleId(1)),
                    input_digest: [0; 32],
                    policy_deps: ade_proto::PolicyDeps::unknown(),
                },
            )),
            policy_deps: None,
            exe_digest: None,
        };
        k.wal.tx1_record_policy_intent(&effect, &ev).unwrap();
        let mut next = || {
            ev.seq_id += 1;
            ev.event_id += 1;
            ev.transaction_id += 1;
            ev.clone()
        };
        let (dispatched, lost) = (next(), next());
        k.wal.tx2_mark_dispatching(EffectId(1), &dispatched).unwrap();
        let (from, to) = (EffectPhase::Dispatching, EffectPhase::Unknown);
        k.wal.tx3_finalize_effect(EffectId(1), from, to, "?", &lost).unwrap();
    }
    let resolve = serde_json::json!({
        "kind": "ResolveUnknownEffect", "effect_id": 1, "mark_committed": true, "receipt_id": "r-1"
    });
    let (status, json) = api.call("POST", "/api/v1/arbiter/command", resolve).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let (status, _) = api
        .call(
            "POST",
            &format!("/api/v1/arbiter/attempts/{}/followup", aid.0),
            serde_json::json!({ "prompt": "more" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    api.settle(aid.0).await;
    let abort = serde_json::json!({ "kind": "Abort", "attempt_id": aid.0, "reason": "x" });
    let (status, _) = api.call("POST", "/api/v1/arbiter/command", abort).await;
    assert_eq!(status, StatusCode::OK);

    let ws = {
        let k = api.state.kernel.lock().await;
        let human: Vec<_> = k
            .event_log()
            .iter()
            .filter(|e| matches!(e.principal, Principal::Human(_)))
            .collect();
        assert!(human.iter().all(|e| {
            e.command_id.is_some()
                && e.auth_method == Some(AuthMethod::ChannelSession)
                && e.origin_mount_generation == Some(mount)
        }));
        let commands: std::collections::BTreeSet<_> =
            human.iter().filter_map(|e| e.command_id).collect();
        assert_eq!(commands.len(), 3, "resolve, follow-up and abort are three commands");
        let resolved = human
            .iter()
            .find(|e| matches!(e.payload, KernelDomainEvent::EffectPhaseChanged { .. }))
            .expect("ResolveUnknownEffect is attributed to the human");
        assert_eq!(resolved.attempt_id, Some(aid));
        k.attempts[&aid].workspace_id.unwrap()
    };

    // A self-reported name is rejected on both takeover routes; the workspace stays free.
    let forged = serde_json::json!({
        "kind": "TakeOverWorkspace", "workspace_id": ws.0, "human_id": "eve"
    });
    let (status, _) = api.call("POST", "/api/v1/arbiter/command", forged).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let forged =
        serde_json::json!({ "workspace_id": ws.0, "mode": "take_over", "human_id": "eve" });
    let (status, _) = api.call("POST", "/api/v1/arbiter/open-editor", forged).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let state_of = || async { api.state.kernel.lock().await.workspaces.state(ws) };
    assert_eq!(state_of().await, Some(WorkspaceState::Retained));
    let take = serde_json::json!({ "kind": "TakeOverWorkspace", "workspace_id": ws.0 });
    let (status, _) = api.call("POST", "/api/v1/arbiter/command", take).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(state_of().await, Some(WorkspaceState::Leased));
}

// ==================== v2.2 stage 3: only tightening ====================

/// B08: whatever a Bot planted in `.git` is gone before an editor sees the workspace, in read-only
/// mode too. A workspace whose `.git` was relocated is not opened at all.
#[cfg(unix)]
#[tokio::test]
async fn opening_an_editor_resets_git_config_and_hooks_first() {
    let api = TestApi::new();
    let (_, aid) = api.mock_task(serde_json::Value::Null).await;
    let (ws_id, git_dir) = {
        let k = api.state.kernel.lock().await;
        let ws_id = k.attempts[&ade_proto::AttemptId(aid)].workspace_id.unwrap();
        (ws_id, k.workspaces.path(ws_id).unwrap().join(".git"))
    };
    let open = serde_json::json!({ "workspace_id": ws_id.0, "mode": "read_only" });
    let mut config = fs::read_to_string(git_dir.join("config")).unwrap();
    config.push_str("[core]\n\tfsmonitor = touch /tmp/pwned\n");
    fs::write(git_dir.join("config"), config).unwrap();
    fs::create_dir_all(git_dir.join("hooks")).unwrap();
    fs::write(git_dir.join("hooks/post-checkout"), "#!/bin/sh\n").unwrap();
    let (status, json) = api.call("POST", "/api/v1/arbiter/open-editor", open.clone()).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert!(!fs::read_to_string(git_dir.join("config")).unwrap().contains("fsmonitor"));
    assert_eq!(fs::read_dir(git_dir.join("hooks")).unwrap().count(), 0);

    let elsewhere = api.repo.parent().unwrap().join("relocated");
    fs::rename(&git_dir, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &git_dir).unwrap();
    let (status, _) = api.call("POST", "/api/v1/arbiter/open-editor", open).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

/// B18: external content cannot reach later tasks through Bot memory, neither as a note nor by
/// writing files, and memory of unknown origin taints whoever reads it.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn memory_of_tainted_attempts_is_not_laundered() {
    use ade_kernel::memory::BotWorkspaceStore;

    // The kernel state directory is unreadable for Bots, so the Bot homes live next to it.
    let api = TestApi::with_state(|state| {
        let home = state.settings_path.ancestors().find(|p| p.ends_with("tomo-home")).unwrap();
        state.settings_path = home.with_file_name("user").join("config/settings.json");
    });
    let store = BotWorkspaceStore::from_settings_path(&api.state.settings_path).unwrap();
    let shim = api.repo.parent().unwrap().join("claude-remembers");
    write_shim(
        &shim,
        r##"#!/bin/sh
echo "${TOMO_BOT_HOME:-none}" > home.txt
echo topic > "$BOT_DIR_FOR_TEST/memory/topic.md" 2>/dev/null
printf '%s' "$*" | grep -q 'REMEMBERED FACT' && echo yes > saw-memory.txt
git add -A 2>/dev/null && echo yes > wrote-git.txt
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"ok <tomo_memory>REMEMBERED FACT</tomo_memory>"}]}}'
echo '{"type":"result","is_error":false,"result":"done SECRET-SUMMARY"}'
"##,
    );
    let bot = {
        let mut settings = api.state.settings.write().await;
        settings.claude_bin = shim.to_string_lossy().to_string();
        let bot = settings.bots.iter_mut().find(|b| b.enabled).unwrap();
        bot.driver = "claude".into();
        bot.id.clone()
    };
    let bot_dir = store.bot_dir(&bot);
    write_shim(
        &shim,
        &fs::read_to_string(&shim)
            .unwrap()
            .replace("$BOT_DIR_FOR_TEST", &bot_dir.to_string_lossy()),
    );
    let run = |trust: &'static str| {
        let (api, bot) = (&api, &bot);
        async move {
            let body = serde_json::json!({
                "title": "T", "prompt": "p", "driver": "claude", "bot_ids": [bot],
                "sandbox_tier": "native", "trust": trust
            });
            let (status, json) = api.call("POST", "/api/v1/arbiter/tasks", body).await;
            assert_eq!(status, StatusCode::OK, "{json}");
            let aid = json["attempt_ids"][0].as_u64().unwrap();
            api.settle(aid).await;
            let k = api.state.kernel.lock().await;
            let a = &k.attempts[&ade_proto::AttemptId(aid)];
            let ws = k.workspaces.path(a.workspace_id.unwrap()).unwrap().to_path_buf();
            (a.execution_trust, k.attempt_isolation(a.id), ws)
        }
    };
    let memory = || store.read_file(&bot, "MEMORY.md", None).unwrap().content.unwrap();
    let daily_logs = || -> String {
        fs::read_dir(bot_dir.join("memory"))
            .unwrap()
            .flatten()
            .map(|e| fs::read_to_string(e.path()).unwrap())
            .collect()
    };

    let (trust, isolation, ws) = run("UntrustedExternal").await;
    assert_eq!(trust, TrustLevel::UntrustedExternal);
    assert_eq!(memory(), "", "the note was dropped");
    assert_eq!(fs::read_to_string(ws.join("home.txt")).unwrap().trim(), "none");
    assert!(!bot_dir.join("memory/topic.md").exists(), "the sandbox blocks direct writes");
    assert!(!ws.join("wrote-git.txt").exists(), ".git is read-only");
    assert!(!daily_logs().contains("SECRET-SUMMARY"));
    // Reported per launch: this process has network access, so it is no isolated one.
    assert!(isolation.git_dir_readonly && isolation.bot_home_readonly);
    assert!(!isolation.network_denied && !isolation.enforced_isolation());

    let (trust, isolation, _) = run("HumanAuthored").await;
    assert_eq!(trust, TrustLevel::HumanAuthored);
    assert!(!isolation.bot_home_readonly);
    assert!(memory().contains("REMEMBERED FACT"));
    for (file, text) in [("MEMORY.md", memory()), ("memory/topic.md", "topic\n".into())] {
        assert_eq!(store.memory_trust(&bot, file, &text), Some(TrustLevel::InternalDerived));
    }

    // The next task reads that note and is at most as trusted as its author.
    let (trust, _, ws) = run("HumanAuthored").await;
    assert!(ws.join("saw-memory.txt").exists());
    assert_eq!(trust, TrustLevel::InternalDerived);

    // Text without a record is the user's own and does not block the Bot.
    fs::write(bot_dir.join("MEMORY.md"), "legacy or planted\n").unwrap();
    let (trust, _, _) = run("HumanAuthored").await;
    assert_eq!(trust, TrustLevel::InternalDerived);
    assert!(memory().starts_with("legacy or planted\n"));
    let uri = format!("/api/v1/bots/{bot}/memory");
    let reviewed = serde_json::json!({ "content": "reviewed by a human" });
    let (status, json) = api.call("PUT", &uri, reviewed).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let (trust, _, _) = run("HumanAuthored").await;
    assert_eq!(trust, TrustLevel::HumanAuthored);
}

// ==================== v2.2 stage 2: root budget over HTTP ====================

#[cfg(unix)]
fn write_shim(path: &std::path::Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn reserved_wall_clock_ends_the_process_and_unreported_tokens_cost_the_reservation() {
    let api = TestApi::new();
    let shim = api.repo.parent().unwrap().join("claude-sleeps");
    write_shim(&shim, "#!/bin/sh\necho $$ > pid.txt\nexec sleep 60\n");
    api.state.settings.write().await.claude_bin = shim.to_string_lossy().to_string();
    let caps = {
        let mut k = api.state.kernel.lock().await;
        k.turn_caps.coding_wall_ms = 1_500;
        k.turn_caps
    };
    let started = std::time::Instant::now();
    let body = serde_json::json!({
        "title": "Slow", "prompt": "p", "driver": "claude", "sandbox_tier": test_sandbox_tier()
    });
    let (status, json) = api.call("POST", "/api/v1/arbiter/tasks", body).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let (wid, aid) = (
        ade_proto::WorkItemId(json["work_item_id"].as_u64().unwrap()),
        json["attempt_ids"][0].as_u64().unwrap(),
    );
    while api.attempt_state(aid).await != ade_proto::AttemptState::WaitingHuman {
        assert!(started.elapsed() < Duration::from_secs(20), "the turn must be cut off");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    api.settle(aid).await;
    assert!(started.elapsed() >= Duration::from_millis(1_500));
    let (ws, issued, left) = {
        let k = api.state.kernel.lock().await;
        let ws_id = k.attempts[&ade_proto::AttemptId(aid)].workspace_id.unwrap();
        (
            k.workspaces.path(ws_id).unwrap().to_path_buf(),
            k.issued_root_budget(wid),
            k.root_budget(wid),
        )
    };
    let pid = fs::read_to_string(ws.join("pid.txt")).unwrap();
    let alive = Command::new("kill").args(["-0", pid.trim()]).output().unwrap();
    assert!(!alive.status.success(), "process {pid} must be gone");
    assert_eq!(issued.tokens - left.tokens, caps.tokens);
    assert_eq!(issued.turns - left.turns, 1);
    assert!(issued.active_wall_ms - left.active_wall_ms >= 1_500);
}

#[tokio::test]
async fn exhausted_budget_blocks_followup_and_review_until_a_human_tops_up() {
    let api = TestApi::new();
    let (wid, aid) = api.mock_task(serde_json::Value::Null).await;
    let left = || async {
        let k = api.state.kernel.lock().await;
        k.root_budget(ade_proto::WorkItemId(wid))
    };
    let review = format!("/api/v1/arbiter/attempts/{aid}/review");
    let followup = format!("/api/v1/arbiter/attempts/{aid}/followup");
    let as_mock = serde_json::json!({ "reviewer_driver": "mock" });
    let instruction = serde_json::json!({ "prompt": "again", "driver": "mock" });

    let before = left().await;
    let (status, json) = api.call("POST", &review, as_mock.clone()).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    api.settle(aid).await;
    assert_eq!(left().await.turns, before.turns - 1, "a review is a paid turn");

    // Make one turn cost more than what is left.
    let caps = {
        let mut k = api.state.kernel.lock().await;
        let caps = k.turn_caps;
        k.turn_caps.tokens = before.tokens + 1;
        caps
    };
    for (uri, body) in [(&review, &as_mock), (&followup, &instruction)] {
        let (status, json) = api.call("POST", uri, body.clone()).await;
        assert!(status.is_client_error(), "{json}");
        assert!(json.to_string().contains("BudgetExhausted"), "{json}");
    }
    api.settle(aid).await;
    let notice = format!("budget-exhausted:{aid}");
    assert_eq!(api.open_attentions().await.iter().filter(|k| **k == notice).count(), 1);

    let top_up = serde_json::json!({
        "kind": "TopUpBudget", "work_item_id": wid, "amounts": { "tokens": caps.tokens }
    });
    let no_tokens = serde_json::json!({
        "kind": "TopUpBudget", "work_item_id": wid, "amounts": { "turns": 1 }
    });
    let (status, _) = api.call("POST", "/api/v1/arbiter/command", no_tokens).await;
    assert!(status.is_client_error(), "tokens is mandatory");
    let resp = api
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/command")
                .header(header::HOST, "127.0.0.1:49777")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(top_up.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let before_top_up = left().await;
    let (status, json) = api.call("POST", "/api/v1/arbiter/command", top_up).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(left().await.tokens, before_top_up.tokens + caps.tokens);
    assert!(!api.open_attentions().await.contains(&notice));
    let (status, json) = api.call("POST", &followup, instruction).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    api.settle(aid).await;
}

#[tokio::test]
async fn confirmed_dispatch_plan_fixes_the_total_of_all_its_work_items() {
    use ade_proto::{KernelDomainEvent, Principal, RootBudget};
    let api = TestApi::new();
    let content = "@阿克 @小艺 实现导出接口与导出按钮";
    for auto_dispatch in [false, true] {
        let from = api.state.kernel.lock().await.event_log().len();
        let (status, json) = api
            .call(
                "POST",
                "/api/v1/chat/channels/superagent/messages",
                serde_json::json!({
                    "content": content, "force_mock": true, "auto_dispatch": auto_dispatch,
                    "router_mode": "rule_only"
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{json}");
        if !auto_dispatch {
            let id = &json["reply_messages"][0]["id"];
            let uri = format!("/api/v1/chat/messages/{id}/confirm");
            let (status, json) = api.call("POST", &uri, serde_json::json!({})).await;
            assert_eq!(status, StatusCode::OK, "{json}");
        }
        let k = api.state.kernel.lock().await;
        let new = &k.event_log()[from..];
        let plans: Vec<_> = new
            .iter()
            .filter_map(|e| match &e.payload {
                KernelDomainEvent::DispatchPlanAccepted {
                    plan_id,
                    origin_command_id,
                    plan_budget,
                    ..
                } => Some((e.principal.clone(), *plan_id, *origin_command_id, *plan_budget)),
                _ => None,
            })
            .collect();
        assert_eq!(plans.len(), 1);
        let (principal, plan, command, total) = &plans[0];
        assert_eq!(*total, k.root_budget_default);
        if auto_dispatch {
            assert_eq!((principal, *command), (&Principal::Kernel, None));
        } else {
            assert!(matches!(principal, Principal::Human(_)) && command.is_some());
        }
        let shares: Vec<RootBudget> = new
            .iter()
            .filter_map(|e| match &e.payload {
                KernelDomainEvent::WorkItemCreated { root_budget, plan_id, .. } => {
                    assert_eq!(plan_id.as_ref(), Some(plan));
                    *root_budget
                }
                _ => None,
            })
            .collect();
        assert!(shares.len() >= 2, "{shares:?}");
        let sum = shares
            .into_iter()
            .fold(RootBudget::ZERO, |acc, b| acc.checked_add(b).unwrap());
        assert!(sum.fits_within(*total));
    }
}

/// R24: the stronger tier a specialist asks for must confine the process that is really started.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn r24_specialist_tier_reaches_the_real_child_process() {
    use ade_kernel::server::register_worker_bridge_session;
    use ade_proto::{AttemptState, IsolationCapabilities, TurnId};
    let api = TestApi::new();
    let base = api.repo.parent().unwrap().to_path_buf();
    // Seatbelt permits writes below TMPDIR, so the escape target lies outside of it.
    let outside = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let shim = base.join("claude-escapes");
    write_shim(
        &shim,
        &format!(
            "#!/bin/sh\nn=$(basename \"$PWD\")\n(echo x > \"{0}/escape-$n\") 2>/dev/null\n\
             echo x > inside.txt\n\
             echo '{{\"type\":\"result\",\"is_error\":false,\"result\":\"ok\",\"session_id\":\"s\"}}'\n",
            outside.path().display()
        ),
    );
    api.state.settings.write().await.claude_bin = shim.to_string_lossy().to_string();

    for (requested, confined) in [(None, false), (Some("NativeLightweight"), true)] {
        let (parent, ws, state_dir) = {
            let mut k = api.state.kernel.lock().await;
            let target = TargetRef("refs/heads/main".into());
            let wid = k
                .create_work_item("parent", target, TrustLevel::HumanAuthored, vec![], 5, 1)
                .unwrap();
            let aid = k.spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 2).unwrap();
            let (_, ws) = k.start_attempt(aid, 3).unwrap();
            k.bind_active_turn(aid, TurnId(1), 7).unwrap();
            (aid, ws, k.state_dir().to_path_buf())
        };
        let (token, _guard) = register_worker_bridge_session(
            &api.state,
            parent,
            AttemptEpoch(1),
            TurnId(1),
            7,
            "claude".into(),
            ws,
            state_dir,
            api.repo.clone(),
            "t".into(),
            "p".into(),
            None,
            SandboxTier::LocalTrusted,
            IsolationCapabilities::tier0_local("local", "test"),
            false,
            Default::default(),
            None,
        );
        let mut args = serde_json::json!({ "prompt": "work" });
        if let Some(tier) = requested {
            args["specialist"] = serde_json::json!({
                "name": "S", "role": "r", "instructions": "i",
                "requested_cap_bits": 7, "requested_tier": tier
            });
        }
        let call = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "spawn_worker", "arguments": args }
        });
        let uri = format!("/api/v1/internal/mcp/worker-bridge/{token}");
        let (status, json) = api.call("POST", &uri, call).await;
        assert_eq!((status, &json["result"]["isError"]), (StatusCode::OK, &false.into()), "{json}");

        let mut child_ws = None;
        for _ in 0..200 {
            let k = api.state.kernel.lock().await;
            if let Some(c) = k
                .attempts
                .values()
                .find(|a| a.parent_attempt_id == Some(parent) && a.state == AttemptState::Returned)
            {
                child_ws = k.workspaces.path(c.workspace_id.unwrap()).map(|p| p.to_path_buf());
                break;
            }
            drop(k);
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let child_ws = child_ws.expect("child must return");
        assert!(child_ws.join("inside.txt").exists());
        let name = child_ws.file_name().unwrap().to_string_lossy().to_string();
        let escaped = outside.path().join(format!("escape-{name}")).exists();
        assert_eq!(escaped, !confined, "requested tier {requested:?}");
    }
}
