use std::path::PathBuf;
use std::sync::Arc;

use ade_harness::detect_installed_clis;
use ade_kernel::server::{build_router, generate_session_token, spawn_projector_pump, AppState};
use ade_kernel::Kernel;
use ade_projector::{
    ArbiterInboxProjector, DagTopologyProjector, DiffArtifactProjector, KanbanBoardProjector,
    TimelineSwimlaneProjector,
};
use ade_proto::RepoId;
use ade_workspace::{CloneStrategy, WorkspaceLayout};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, RwLock};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let repo = args
        .windows(2)
        .find(|w| w[0] == "--repo")
        .map(|w| PathBuf::from(&w[1]))
        .unwrap_or_else(|| PathBuf::from("."));
    let explicit_state_dir = args
        .windows(2)
        .find(|w| w[0] == "--state-dir")
        .map(|w| PathBuf::from(&w[1]));
    let explicit_workspaces_dir = args
        .windows(2)
        .find(|w| w[0] == "--workspaces-dir")
        .map(|w| PathBuf::from(&w[1]));
    let requested_port: u16 = args
        .windows(2)
        .find(|w| w[0] == "--port")
        .and_then(|w| w[1].parse::<u16>().ok())
        .unwrap_or(0);
    let editor_bin = args
        .windows(2)
        .find(|w| w[0] == "--editor")
        .map(|w| w[1].clone())
        .unwrap_or_else(|| "code".to_string());

    let layout = WorkspaceLayout::resolve(
        &repo,
        None,
        explicit_state_dir.as_deref(),
        explicit_workspaces_dir.as_deref(),
    )
    .expect("failed to resolve externalized ~/.tomo WorkspaceLayout");

    let kernel = Kernel::new_with_layout(
        RepoId(1),
        &layout,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .expect("failed to initialize TOMO kernel");

    let default_target_ref = kernel.default_target_ref().0.clone();
    let clis = detect_installed_clis();

    let listener = TcpListener::bind(("127.0.0.1", requested_port))
        .await
        .expect("failed to bind loopback port");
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
        editor_bin,
        human_principal: "local-human".to_string(),
    };

    let _pump = spawn_projector_pump(state.clone());

    let cli_display = if clis.is_empty() {
        "(none detected — mock driver available)".to_string()
    } else {
        clis.join(", ")
    };

    println!("============================================================");
    println!("  TOMO Arbiter Console");
    println!("============================================================");
    println!("  Repo            : {}", layout.canonical_repo.display());
    println!("  Default Branch  : {default_target_ref}");
    println!("  State Dir       : {}", layout.state_dir.display());
    println!("  Workspaces Dir  : {}", layout.workspaces_dir.display());
    println!("  Installed CLIs  : {cli_display}");
    println!("  Console URL     : http://127.0.0.1:{port}/#token={token}");
    println!("============================================================");

    axum::serve(listener, build_router(state))
        .await
        .expect("server failed");
}
