use std::path::{Path, PathBuf};
use std::process::Command;

use ade_harness::detect_installed_clis;
use ade_kernel::server::{build_router, generate_session_token, spawn_projector_pump, AppState};
use ade_kernel::Kernel;
use ade_proto::RepoId;
use ade_workspace::{CloneStrategy, WorkspaceLayout};
use tokio::net::TcpListener;

fn has_git_head(repo: &Path) -> bool {
    Command::new("git")
        .current_dir(repo)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn ensure_repo_ready(repo: &Path, auto_init: bool) -> Result<(), String> {
    if !repo.exists() {
        return Err(format!("Repository directory does not exist: {}", repo.display()));
    }
    if has_git_head(repo) {
        return Ok(());
    }
    if !auto_init {
        return Err(format!(
            "Directory '{}' is not an initialized Git repository with at least one commit.\n\
             Run with --init to initialize it automatically, or run:\n\
               git init -b main && git commit --allow-empty -m \"chore: init repo\"",
            repo.display()
        ));
    }

    if !repo.join(".git").exists() {
        let out = Command::new("git")
            .current_dir(repo)
            .args(["init", "-b", "main"])
            .output()
            .map_err(|e| format!("failed to run git init: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "git init failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        println!("  Initialized Git repository (branch: main)");
    }

    let out = Command::new("git")
        .current_dir(repo)
        .args([
            "-c",
            "user.name=TOMO",
            "-c",
            "user.email=tomo@local",
            "commit",
            "--allow-empty",
            "-m",
            "chore: init repo for TOMO",
        ])
        .output()
        .map_err(|e| format!("failed to create initial commit: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "initial git commit failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    println!("  Created initial empty commit for TOMO workspace isolation");
    Ok(())
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let repo = args
        .windows(2)
        .find(|w| w[0] == "--repo")
        .map(|w| PathBuf::from(&w[1]))
        .unwrap_or_else(|| PathBuf::from("."));
    let auto_init = args.iter().any(|a| a == "--init");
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

    if let Err(msg) = ensure_repo_ready(&repo, auto_init) {
        eprintln!("Error: {msg}");
        std::process::exit(2);
    }

    let layout = match WorkspaceLayout::resolve(
        &repo,
        None,
        explicit_state_dir.as_deref(),
        explicit_workspaces_dir.as_deref(),
    ) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Error: failed to resolve ~/.tomo workspace layout: {e}");
            std::process::exit(2);
        }
    };

    let kernel = match Kernel::new_with_layout(
        RepoId(1),
        &layout,
        CloneStrategy::CowLocalNoHardlinks,
        2,
    ) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("Error: failed to initialize TOMO kernel: {e}");
            std::process::exit(2);
        }
    };

    let default_target_ref = kernel.default_target_ref().0.clone();
    let clis = detect_installed_clis();

    let listener = match TcpListener::bind(("127.0.0.1", requested_port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Error: failed to bind 127.0.0.1:{requested_port}: {e}");
            std::process::exit(2);
        }
    };
    let port = listener.local_addr().unwrap().port();
    let token = generate_session_token();

    let state = AppState::new(
        kernel,
        token.clone(),
        port,
        editor_bin,
        "local-human".to_string(),
    );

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

    if let Err(e) = axum::serve(listener, build_router(state)).await {
        eprintln!("Error: server stopped unexpectedly: {e}");
        std::process::exit(1);
    }
}
