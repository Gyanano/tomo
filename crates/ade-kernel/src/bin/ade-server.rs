use std::path::{Path, PathBuf};
use std::process::Command;

use ade_harness::{detect_installed_clis, parse_editor_spec};
use ade_kernel::server::{
    build_router, generate_session_token, spawn_projector_pump, AppState, CliOverrides,
};
use ade_kernel::settings::{
    default_settings_path, load_settings, settings_path_overlaps_repo,
};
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

fn print_usage() {
    println!(
        "TOMO Arbiter Console Server (ade-server)\n\
         \n\
         USAGE:\n\
           ade-server [OPTIONS]\n\
         \n\
         OPTIONS:\n\
           --repo <PATH>             Target Git repository path (default: .)\n\
           --init                    Initialize Git repo with an initial commit if needed\n\
           --port <PORT>             TCP port to bind on 127.0.0.1 (default: 0 = random)\n\
           --max-concurrency <N>     Max heavy verification/execution permits (default: 4)\n\
           --state-dir <DIR>         Override externalized kernel state directory\n\
           --workspaces-dir <DIR>    Override externalized isolated workspaces directory\n\
           --editor <BIN>            External editor binary for open-editor (default: code)\n\
           -h, --help                Print this help message and exit"
    );
}

fn parse_cli_flag_value(args: &[String], flag: &str) -> Result<Option<String>, String> {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == flag {
            let val = iter
                .next()
                .ok_or_else(|| format!("missing value for {flag}"))?;
            if val.is_empty() || val.starts_with("--") {
                return Err(format!("missing value for {flag}"));
            }
            return Ok(Some(val.clone()));
        }
    }
    Ok(None)
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().skip(1).any(|a| a == "--help" || a == "-h") {
        print_usage();
        std::process::exit(0);
    }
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

    // F-11: Validate explicit CLI overrides strictly; never silently clamp or fall back!
    let explicit_editor = match parse_cli_flag_value(&args, "--editor") {
        Ok(Some(raw)) => {
            if let Err(e) = parse_editor_spec(&raw) {
                eprintln!("Error: invalid --editor '{raw}': {e}");
                std::process::exit(2);
            }
            Some(raw)
        }
        Ok(None) => None,
        Err(msg) => {
            eprintln!("Error: {msg}");
            std::process::exit(2);
        }
    };
    let explicit_max_concurrency: Option<usize> =
        match parse_cli_flag_value(&args, "--max-concurrency") {
            Ok(Some(raw)) => match raw.parse::<usize>() {
                Ok(n) if (1..=8).contains(&n) => Some(n),
                _ => {
                    eprintln!(
                        "Error: invalid --max-concurrency '{raw}' (must be an integer in 1..=8)"
                    );
                    std::process::exit(2);
                }
            },
            Ok(None) => None,
            Err(msg) => {
                eprintln!("Error: {msg}");
                std::process::exit(2);
            }
        };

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

    let mut settings_path = default_settings_path();
    if settings_path_overlaps_repo(&settings_path, &layout.canonical_repo) {
        settings_path = layout.state_dir.join("config").join("settings.json");
    }
    let settings = load_settings(&settings_path);
    let max_concurrency = explicit_max_concurrency.unwrap_or(settings.max_concurrency);
    let editor_bin = explicit_editor.clone().unwrap_or_else(|| {
        if !settings.editor.trim().is_empty() {
            settings.editor.clone()
        } else {
            "code".to_string()
        }
    });
    let cli_overrides = CliOverrides {
        editor: explicit_editor,
        max_concurrency: explicit_max_concurrency,
    };

    let kernel = match Kernel::new_with_layout(
        RepoId(1),
        &layout,
        CloneStrategy::CowLocalNoHardlinks,
        max_concurrency,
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

    let state = AppState::new_with_settings(
        kernel,
        token.clone(),
        port,
        editor_bin,
        "local-human".to_string(),
        settings,
        settings_path.clone(),
    )
    .with_cli_overrides(cli_overrides);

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
    println!("  Settings File   : {}", settings_path.display());
    println!("  Installed CLIs  : {cli_display}");
    println!("  Console URL     : http://127.0.0.1:{port}/#token={token}");
    println!("============================================================");

    if let Err(e) = axum::serve(listener, build_router(state)).await {
        eprintln!("Error: server stopped unexpectedly: {e}");
        std::process::exit(1);
    }
}
