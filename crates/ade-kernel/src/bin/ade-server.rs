use std::path::PathBuf;
use std::sync::Arc;

use ade_kernel::server::{build_router, generate_session_token, spawn_projector_pump, AppState};
use ade_kernel::Kernel;
use ade_projector::{ArbiterInboxProjector, DiffArtifactProjector};
use ade_proto::RepoId;
use ade_workspace::CloneStrategy;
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
    let state_dir = args
        .windows(2)
        .find(|w| w[0] == "--state-dir")
        .map(|w| PathBuf::from(&w[1]))
        .unwrap_or_else(|| repo.join(".ade"));
    let editor_bin = args
        .windows(2)
        .find(|w| w[0] == "--editor")
        .map(|w| w[1].clone())
        .unwrap_or_else(|| "code".to_string());

    let kernel = Kernel::new(
        RepoId(1),
        repo,
        &state_dir,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    )
    .expect("failed to initialize ADE kernel");

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("failed to bind loopback port");
    let port = listener.local_addr().unwrap().port();
    let token = generate_session_token();

    let state = AppState {
        kernel: Arc::new(Mutex::new(kernel)),
        inbox: Arc::new(RwLock::new(ArbiterInboxProjector::new())),
        diffs: Arc::new(RwLock::new(DiffArtifactProjector::new())),
        session_token: Arc::new(token.clone()),
        bound_port: port,
        editor_bin,
        human_principal: "local-human".to_string(),
    };

    let _pump = spawn_projector_pump(state.clone());
    println!("ADE Arbiter Console listening on http://127.0.0.1:{port}/#token={token}");
    axum::serve(listener, build_router(state))
        .await
        .expect("server failed");
}
