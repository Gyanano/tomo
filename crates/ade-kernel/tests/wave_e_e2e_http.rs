#![cfg(feature = "server")]

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use ade_kernel::chat::{BotProposalRecord, ChatRole};
use ade_kernel::server::{
    build_router, generate_session_token, register_worker_bridge_session, spawn_projector_pump,
    AppState, PrivateAttemptOutput,
};
use ade_kernel::{ComparisonOptionItem, Kernel, OptionComparisonRecord};
use ade_policy::CapSet;
use ade_proto::{
    AttemptEpoch, AttemptState, CompletionKind, DeferredLaunchPhase, DelegationGen,
    IsolationCapabilities, RepoId, SandboxTier, SpecialistSpec, TargetRef, TrustLevel, TurnId,
    WorkItemId, WorkState,
};
use ade_workspace::CloneStrategy;
use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

fn init_repo(dir: &std::path::Path) {
    fs::create_dir_all(dir).unwrap();
    for args in [
        vec!["init", "-b", "main"],
        vec!["config", "user.name", "TOMO Test"],
        vec!["config", "user.email", "test@tomo.local"],
    ] {
        assert!(Command::new("git")
            .current_dir(dir)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    fs::write(dir.join("README.md"), "hello tomo wave e\n").unwrap();
    assert!(Command::new("git")
        .current_dir(dir)
        .args(["add", "."])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(dir)
        .args(["commit", "-m", "init"])
        .status()
        .unwrap()
        .success());
}

async fn setup_app(port: u16) -> (TempDir, std::path::PathBuf, AppState, String, String, String) {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    init_repo(&repo);
    let kernel = Kernel::new(
        RepoId(1),
        repo.clone(),
        &tmp.path().join("state"),
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .unwrap();
    let token = generate_session_token();
    let state = AppState::new(kernel, token.clone(), port, "echo".into(), "alice".into());
    let _pump = spawn_projector_pump(state.clone());
    tokio::time::sleep(Duration::from_millis(50)).await;
    let host = format!("127.0.0.1:{port}");
    let origin = format!("http://127.0.0.1:{port}");
    (tmp, repo, state, token, host, origin)
}

async fn binding_headers(state: &AppState) -> (String, String) {
    let k = state.kernel.lock().await;
    let (inst, gen) = k.repo_binding();
    (inst.as_str().to_string(), gen.to_string())
}

#[tokio::test]
async fn e7_strict_repo_binding_fail_closed_on_all_repo_mutations() {
    let (_tmp, repo, state, token, host, origin) = setup_app(49201).await;
    let app = build_router(state.clone());
    let (inst, gen) = binding_headers(&state).await;

    let routes: Vec<(&str, Value)> = vec![
        (
            "/api/v1/arbiter/tasks",
            serde_json::json!({ "title": "t", "prompt": "p", "driver": "mock" }),
        ),
        (
            "/api/v1/arbiter/command",
            serde_json::json!({ "kind": "Abort", "attempt_id": 999, "reason": "x" }),
        ),
        (
            "/api/v1/arbiter/work-items/1/adopt",
            serde_json::json!({
                "attempt_id": 1,
                "expected_repo_path": repo.to_string_lossy().to_string()
            }),
        ),
        (
            "/api/v1/arbiter/bots/proposals/missing/confirm",
            serde_json::json!({}),
        ),
    ];

    for (uri, body) in routes {
        // Missing both binding headers -> 409 Conflict
        let r_missing = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header(header::HOST, &host)
                    .header(header::ORIGIN, &origin)
                    .header("x-ade-arbiter-token", &token)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            r_missing.status(),
            StatusCode::CONFLICT,
            "{uri} must fail closed (409) when both binding headers are missing"
        );

        // Single binding header only -> 409 Conflict
        let r_partial = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header(header::HOST, &host)
                    .header(header::ORIGIN, &origin)
                    .header("x-ade-arbiter-token", &token)
                    .header("x-tomo-repo-instance", &inst)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            r_partial.status(),
            StatusCode::CONFLICT,
            "{uri} must fail closed (409) when only one binding header is sent"
        );

        // Stale mount_generation -> 409 Conflict
        let r_stale = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header(header::HOST, &host)
                    .header(header::ORIGIN, &origin)
                    .header("x-ade-arbiter-token", &token)
                    .header("x-tomo-repo-instance", &inst)
                    .header("x-tomo-mount-gen", "999")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            r_stale.status(),
            StatusCode::CONFLICT,
            "{uri} must reject stale mount_generation"
        );
    }

    // Valid binding headers allow create_task through
    let r_ok = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/tasks")
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header("x-tomo-repo-instance", &inst)
                .header("x-tomo-mount-gen", &gen)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "title": "bound task",
                        "prompt": "ok",
                        "driver": "mock"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ok.status(), StatusCode::OK);
}

#[tokio::test]
async fn e1_e4_e5_noncode_adoption_commits_wal_and_unlocks_deferred_dag() {
    let (_tmp, repo, state, token, host, origin) = setup_app(49202).await;
    let app = build_router(state.clone());
    let (inst, gen) = binding_headers(&state).await;

    // 1. Create upstream mock task (zero code diff)
    let up_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/tasks")
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header("x-tomo-repo-instance", &inst)
                .header("x-tomo-mount-gen", &gen)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "title": "Upstream Design Decision",
                        "prompt": "Propose architecture choice",
                        "driver": "mock"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(up_resp.status(), StatusCode::OK);
    let up_json: Value =
        serde_json::from_slice(&to_bytes(up_resp.into_body(), 1024 * 64).await.unwrap()).unwrap();
    let up_wid = up_json["work_item_id"].as_u64().unwrap();
    let up_aid = up_json["attempt_ids"][0].as_u64().unwrap();

    // 2. Create downstream blocked task -> must persist DeferredLaunchPhase::Pending
    let dn_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/tasks")
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header("x-tomo-repo-instance", &inst)
                .header("x-tomo-mount-gen", &gen)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "title": "Downstream Follow-up",
                        "prompt": "Execute after decision",
                        "driver": "mock",
                        "depends_on": [up_wid]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dn_resp.status(), StatusCode::OK);
    let dn_json: Value =
        serde_json::from_slice(&to_bytes(dn_resp.into_body(), 1024 * 64).await.unwrap()).unwrap();
    assert_eq!(dn_json["status"].as_str(), Some("blocked"));
    let dn_wid = dn_json["work_item_id"].as_u64().unwrap();

    {
        let k = state.kernel.lock().await;
        let dw = k.work_items.get(&WorkItemId(dn_wid)).unwrap();
        assert_eq!(dw.state, WorkState::Blocked);
        assert_eq!(dw.deferred_phase, Some(DeferredLaunchPhase::Pending));
    }

    // 3. Wait for upstream mock attempt to reach WaitingHuman
    let mut ready = false;
    for _ in 0..80 {
        let st = {
            let k = state.kernel.lock().await;
            k.attempts
                .get(&ade_proto::AttemptId(up_aid))
                .map(|a| a.state)
        };
        if st == Some(AttemptState::WaitingHuman) {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(ready, "upstream mock attempt must reach WaitingHuman");

    let up_rev = {
        let k = state.kernel.lock().await;
        k.attempts
            .get(&ade_proto::AttemptId(up_aid))
            .unwrap()
            .state_revision
    };

    // Ensure upstream workspace is genuinely zero-diff against authoritative base commit (mock driver writes a demo file)
    {
        let k = state.kernel.lock().await;
        let a = k.attempts.get(&ade_proto::AttemptId(up_aid)).unwrap();
        let ws_path = k.workspaces.path(a.workspace_id.unwrap()).unwrap().to_path_buf();
        let base_oid = a.initial_base_oid.clone().unwrap();
        drop(k);
        assert!(Command::new("git")
            .current_dir(&ws_path)
            .args(["reset", "--hard", &base_oid])
            .status()
            .unwrap()
            .success());
        assert!(Command::new("git")
            .current_dir(&ws_path)
            .args(["clean", "-fd"])
            .status()
            .unwrap()
            .success());
    }

    // Seed comparison metadata + clean private output matching mock zero-diff workspace
    {
        state.attempt_outputs.write().await.insert(
            up_aid,
            PrivateAttemptOutput {
                last_output_excerpt: Some("Choose modular monolith".into()),
                clean_snapshot_revision: up_rev,
                has_code_diff: Some(false),
                changed_files: vec![],
                diff_summary: String::new(),
            },
        );
        let mut store = state.chat_store.lock().await;
        store.register_work_item_channel(up_wid, "superagent".into());
        let mut msg = store.append_message(
            "superagent".into(),
            ChatRole::Superagent,
            None,
            "SuperAgent".into(),
            "Decision ready".into(),
            500,
            None,
            vec![up_wid],
            vec![up_aid],
            false,
        );
        let cmp = OptionComparisonRecord {
            work_item_id: up_wid,
            title: "Upstream Design Decision".into(),
            adopted_attempt_id: None,
            merged_attempt_id: None,
            repo_path: Some(repo.to_string_lossy().to_string()),
            superseded: false,
            options: vec![ComparisonOptionItem {
                label: "Option A".into(),
                attempt_id: up_aid,
                summary: "Modular monolith".into(),
                truncated: false,
                changed_files: vec![],
                has_diff: false,
                elapsed_ms: 100,
                revealed_driver: None,
                revealed_bot_name: None,
                candidate_revision: up_rev,
            }],
        };
        msg.comparison = Some(cmp.clone());
        if let Some(m) = store.get_message_mut(msg.id) {
            m.comparison = Some(cmp);
        }
        let _ = store.save();
    }

    // 4. Call adopt HTTP endpoint -> commits NonCodeDecision & auto-claims downstream deferred DAG launch!
    let adopt_resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/arbiter/work-items/{up_wid}/adopt"))
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header("x-tomo-repo-instance", &inst)
                .header("x-tomo-mount-gen", &gen)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "attempt_id": up_aid,
                        "expected_repo_path": repo.to_string_lossy().to_string(),
                        "expected_revision": up_rev,
                        "reclaim_winner_workspace": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(adopt_resp.status(), StatusCode::OK);
    let adopt_json: Value =
        serde_json::from_slice(&to_bytes(adopt_resp.into_body(), 1024 * 64).await.unwrap())
            .unwrap();
    assert_eq!(adopt_json["retained_for_merge"].as_bool(), Some(false));

    // Wait briefly for downstream deferred launch to be claimed & spawned
    let mut launched_downstream = false;
    for _ in 0..40 {
        let k = state.kernel.lock().await;
        let uw = k.work_items.get(&WorkItemId(up_wid)).unwrap();
        let dw = k.work_items.get(&WorkItemId(dn_wid)).unwrap();
        let has_dn_attempt = k.attempts.values().any(|a| a.work_item_id.0 == dn_wid);
        if uw.state == WorkState::Succeeded
            && uw.completion_kind == Some(CompletionKind::NonCodeDecision)
            && dw.deferred_phase == Some(DeferredLaunchPhase::Launched)
            && has_dn_attempt
        {
            launched_downstream = true;
            break;
        }
        drop(k);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        launched_downstream,
        "non-code adoption must persist CompletionKind::NonCodeDecision and auto-launch deferred downstream DAG item"
    );
}

#[tokio::test]
async fn e3_bot_proposal_chat_state_and_confirm_enforces_live_creator_acl() {
    let (_tmp, _repo, state, token, host, origin) = setup_app(49203).await;
    let app = build_router(state.clone());
    let (inst, gen) = binding_headers(&state).await;

    // Pick first existing enabled bot and restrict its allowlist to ["/allowed/repo-a"]
    let creator_id = {
        let mut settings = state.settings.write().await;
        let creator = settings.bots.iter_mut().find(|b| b.enabled).unwrap();
        creator.allowed_repo_paths = vec!["/allowed/repo-a".to_string()];
        creator.id.clone()
    };

    {
        let mut store = state.chat_store.lock().await;
        store.add_bot_proposal(BotProposalRecord {
            id: "prop-e3-1".to_string(),
            specialist: SpecialistSpec {
                name: "SecAuditor".to_string(),
                role: "Security Reviewer".to_string(),
                instructions: "Check invariants only".to_string(),
                skills: vec!["audit".to_string()],
                materials: vec![],
                requested_cap_bits: CapSet::CAP_READ_REPO.0,
                requested_tier: SandboxTier::NativeLightweight,
                allowed_repo_paths: vec![
                    "/allowed/repo-a".to_string(),
                    "/forbidden/repo-b".to_string(),
                ],
                driver_override: None,
            },
            summary: "Dedicated security reviewer".to_string(),
            confirmed: false,
            created_bot_id: None,
            creator_bot_id: Some(creator_id),
            created_at_ms: 1000,
        });
        let _ = store.save();
    }

    // 1. GET /api/v1/chat/state exposes unconfirmed bot_proposals
    let chat_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/chat/state")
                .header(header::HOST, &host)
                .header("x-ade-arbiter-token", &token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(chat_resp.status(), StatusCode::OK);
    let chat_json: Value =
        serde_json::from_slice(&to_bytes(chat_resp.into_body(), 1024 * 64).await.unwrap()).unwrap();
    let proposals = chat_json["bot_proposals"].as_array().unwrap();
    assert!(proposals.iter().any(|p| p["id"] == "prop-e3-1" && p["confirmed"] == false));

    // 2. Confirm proposal -> intersects live creator allowlist and persists valid sandbox_tier
    let conf_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/arbiter/bots/proposals/prop-e3-1/confirm")
                .header(header::HOST, &host)
                .header(header::ORIGIN, &origin)
                .header("x-ade-arbiter-token", &token)
                .header("x-tomo-repo-instance", &inst)
                .header("x-tomo-mount-gen", &gen)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(conf_resp.status(), StatusCode::OK);
    let conf_json: Value =
        serde_json::from_slice(&to_bytes(conf_resp.into_body(), 1024 * 64).await.unwrap()).unwrap();
    assert_eq!(conf_json["ok"], true);
    let bot_allowlist = conf_json["bot"]["allowed_repo_paths"].as_array().unwrap();
    assert_eq!(bot_allowlist.len(), 1);
    assert_eq!(bot_allowlist[0].as_str(), Some("/allowed/repo-a"));
    let tier = conf_json["bot"]["sandbox_tier"].as_str().unwrap();
    assert!(tier == "native" || tier == "local");
}

#[tokio::test]
async fn e2_cli_mcp_worker_bridge_single_use_spawn_child_and_resume_parent() {
    let (tmp, repo, state, _token, host, _origin) = setup_app(49204).await;
    let app = build_router(state.clone());

    let (parent_aid, ws_path, state_dir) = {
        let mut k = state.kernel.lock().await;
        let wid = k
            .create_work_item(
                "MCP bridge delegation",
                TargetRef("refs/heads/main".into()),
                TrustLevel::HumanAuthored,
                vec![],
                4,
                100,
            )
            .unwrap();
        let pid = k
            .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 101)
            .unwrap();
        let (_ws_id, ws_path) = k.start_attempt(pid, 102).unwrap();
        k.bind_active_turn(pid, TurnId(1), 777).unwrap();
        let sd = k.state_dir().to_path_buf();
        (pid, ws_path, sd)
    };

    let yielded_flag = Arc::new(AtomicBool::new(false));
    let (y_tx, y_rx) = tokio::sync::oneshot::channel::<()>();
    let (bridge_token, _guard) = register_worker_bridge_session(
        &state,
        parent_aid,
        AttemptEpoch(1),
        TurnId(1),
        777,
        "mock".to_string(),
        ws_path,
        state_dir,
        repo,
        "MCP bridge delegation".to_string(),
        "original prompt".to_string(),
        None,
        SandboxTier::NativeLightweight,
        IsolationCapabilities::tier0_local("mock", "test"),
        false,
        yielded_flag.clone(),
        Some(y_tx),
    );

    // 1. MCP initialize
    let init_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/internal/mcp/worker-bridge/{bridge_token}"))
                .header(header::HOST, &host)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "initialize",
                        "params": {}
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(init_resp.status(), StatusCode::OK);

    // 2. MCP tools/list exposes spawn_worker WITHOUT caller field
    let list_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/internal/mcp/worker-bridge/{bridge_token}"))
                .header(header::HOST, &host)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "tools/list",
                        "params": {}
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_json: Value =
        serde_json::from_slice(&to_bytes(list_resp.into_body(), 1024 * 64).await.unwrap()).unwrap();
    let props = &list_json["result"]["tools"][0]["inputSchema"]["properties"];
    assert!(props.get("caller").is_none(), "caller must never appear in MCP tool schema");
    assert!(props.get("prompt").is_some());

    // 3. MCP tools/call spawns child worker, persists proposal, yields parent, consumes token
    let call_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/internal/mcp/worker-bridge/{bridge_token}"))
                .header(header::HOST, &host)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 3,
                        "method": "tools/call",
                        "params": {
                            "name": "spawn_worker",
                            "arguments": {
                                "caller": { "attempt_id": 9999 },
                                "prompt": "audit edge cases",
                                "persist_bot_proposal": true,
                                "specialist": {
                                    "name": "EdgeBot",
                                    "role": "Edge Case Specialist",
                                    "instructions": "inspect carefully",
                                    "skills": [],
                                    "materials": [],
                                    "requested_cap_bits": 1,
                                    "requested_tier": "NativeLightweight",
                                    "allowed_repo_paths": []
                                }
                            }
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(call_resp.status(), StatusCode::OK);
    let call_json: Value =
        serde_json::from_slice(&to_bytes(call_resp.into_body(), 1024 * 64).await.unwrap()).unwrap();
    assert_eq!(call_json["result"]["isError"], false);
    assert!(yielded_flag.load(Ordering::SeqCst));
    assert!(y_rx.await.is_ok(), "cancel/yield signal must fire on parent turn");

    // 4. Replaying same bridge token MUST fail with 401 Unauthorized (single-use!)
    let replay_resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/internal/mcp/worker-bridge/{bridge_token}"))
                .header(header::HOST, &host)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 4,
                        "method": "tools/call",
                        "params": {
                            "name": "spawn_worker",
                            "arguments": { "prompt": "replay attempt" }
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(replay_resp.status(), StatusCode::UNAUTHORIZED);

    // 5. Wait for background mock child worker to return & auto-resume parent back to Executing (gen 2)
    let mut resumed = false;
    for _ in 0..80 {
        let k = state.kernel.lock().await;
        if let Some(p) = k.attempts.get(&parent_aid) {
            if p.delegation_gen == DelegationGen(2)
                && matches!(p.state, AttemptState::Executing | AttemptState::WaitingHuman)
            {
                resumed = true;
                break;
            }
        }
        drop(k);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        resumed,
        "mock child worker must return artifact and auto-resume parent to delegation_gen 2"
    );
    drop(tmp);
}

#[tokio::test]
async fn e2_bridge_rejects_disjoint_allowlist_and_container_downgrade_and_namespaces_call_id() {
    let (_tmp, repo, state, _token, host, _origin) = setup_app(49205).await;
    let app = build_router(state.clone());

    let creator_id = {
        let mut settings = state.settings.write().await;
        let creator = settings.bots.iter_mut().find(|b| b.enabled).unwrap();
        creator.allowed_repo_paths = vec!["/allowed/a".to_string()];
        creator.id.clone()
    };

    let (parent_aid, ws_path, state_dir) = {
        let mut k = state.kernel.lock().await;
        let wid = k
            .create_work_item(
                "bridge guards",
                TargetRef("refs/heads/main".into()),
                TrustLevel::HumanAuthored,
                vec![],
                5,
                100,
            )
            .unwrap();
        let pid = k
            .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, 101)
            .unwrap();
        let (_ws, ws_path) = k.start_attempt(pid, 102).unwrap();
        k.bind_active_turn(pid, TurnId(1), 101).unwrap();
        (pid, ws_path, k.state_dir().to_path_buf())
    };

    // #4: Disjoint allowlist rejected fail-closed (isError: true)
    let (tok1, _g1) = register_worker_bridge_session(
        &state,
        parent_aid,
        AttemptEpoch(1),
        TurnId(1),
        101,
        "mock".into(),
        ws_path.clone(),
        state_dir.clone(),
        repo.clone(),
        "t".into(),
        "p".into(),
        Some(creator_id.clone()),
        SandboxTier::NativeLightweight,
        IsolationCapabilities::tier0_local("mock", "test"),
        false,
        Arc::new(AtomicBool::new(false)),
        None,
    );
    let r_disjoint = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/internal/mcp/worker-bridge/{tok1}"))
                .header(header::HOST, &host)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": {
                            "name": "spawn_worker",
                            "arguments": {
                                "call_id": "gem_0",
                                "prompt": "check",
                                "persist_bot_proposal": true,
                                "specialist": {
                                    "name": "BadAcl",
                                    "role": "r",
                                    "instructions": "i",
                                    "skills": [],
                                    "materials": [],
                                    "requested_cap_bits": 1,
                                    "requested_tier": "NativeLightweight",
                                    "allowed_repo_paths": ["/forbidden/b"]
                                }
                            }
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let j1: Value =
        serde_json::from_slice(&to_bytes(r_disjoint.into_body(), 1024 * 64).await.unwrap()).unwrap();
    assert_eq!(j1["result"]["isError"], true);

    // #12: ContainerOrRemote refused rather than downgraded
    let (tok2, _g2) = register_worker_bridge_session(
        &state,
        parent_aid,
        AttemptEpoch(1),
        TurnId(1),
        101,
        "mock".into(),
        ws_path.clone(),
        state_dir.clone(),
        repo.clone(),
        "t".into(),
        "p".into(),
        Some(creator_id),
        SandboxTier::NativeLightweight,
        IsolationCapabilities::tier0_local("mock", "test"),
        false,
        Arc::new(AtomicBool::new(false)),
        None,
    );
    let r_container = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/internal/mcp/worker-bridge/{tok2}"))
                .header(header::HOST, &host)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "tools/call",
                        "params": {
                            "name": "spawn_worker",
                            "arguments": {
                                "call_id": "gem_0",
                                "prompt": "check",
                                "specialist": {
                                    "name": "Ctr",
                                    "role": "r",
                                    "instructions": "i",
                                    "skills": [],
                                    "materials": [],
                                    "requested_cap_bits": 1,
                                    "requested_tier": "ContainerOrRemote",
                                    "allowed_repo_paths": []
                                }
                            }
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let j2: Value =
        serde_json::from_slice(&to_bytes(r_container.into_body(), 1024 * 64).await.unwrap()).unwrap();
    assert_eq!(j2["result"]["isError"], true);

    // #10: Two independent attempts both sending raw call_id="gem_0" succeed without collision
    let (p2, ws2) = {
        let mut k = state.kernel.lock().await;
        let w2 = k
            .create_work_item(
                "gem collision",
                TargetRef("refs/heads/main".into()),
                TrustLevel::HumanAuthored,
                vec![],
                3,
                200,
            )
            .unwrap();
        let a2 = k
            .spawn_attempt(w2, None, CapSet::DEFAULT_LOCAL_SAFE, 201)
            .unwrap();
        let (_ws, ws2) = k.start_attempt(a2, 202).unwrap();
        k.bind_active_turn(a2, TurnId(1), 202).unwrap();
        (a2, ws2)
    };
    let (tok_a, _ga) = register_worker_bridge_session(
        &state,
        parent_aid,
        AttemptEpoch(1),
        TurnId(1),
        101,
        "mock".into(),
        ws_path,
        state_dir.clone(),
        repo.clone(),
        "t1".into(),
        "p1".into(),
        None,
        SandboxTier::NativeLightweight,
        IsolationCapabilities::tier0_local("mock", "test"),
        false,
        Arc::new(AtomicBool::new(false)),
        None,
    );
    let (tok_b, _gb) = register_worker_bridge_session(
        &state,
        p2,
        AttemptEpoch(1),
        TurnId(1),
        202,
        "mock".into(),
        ws2,
        state_dir,
        repo,
        "t2".into(),
        "p2".into(),
        None,
        SandboxTier::NativeLightweight,
        IsolationCapabilities::tier0_local("mock", "test"),
        false,
        Arc::new(AtomicBool::new(false)),
        None,
    );
    for tok in [tok_a, tok_b] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/internal/mcp/worker-bridge/{tok}"))
                    .header(header::HOST, &host)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": 3,
                            "method": "tools/call",
                            "params": {
                                "name": "spawn_worker",
                                "arguments": { "call_id": "gem_0", "prompt": "ok" }
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let j: Value =
            serde_json::from_slice(&to_bytes(r.into_body(), 1024 * 64).await.unwrap()).unwrap();
        assert_eq!(j["result"]["isError"], false, "gem_0 must be namespaced per session");
    }
}
