use std::path::PathBuf;
use std::time::Duration;

use ade_harness::{detect_installed_clis, parse_editor_spec};
use ade_kernel::ensure_git_repo_ready;
use ade_kernel::multi_repo::{build_pool_router, serve_team_bridge, RepoPool};
use ade_kernel::scheduler::spawn_scheduler_loop;
use ade_kernel::server::{generate_session_token, CliOverrides};
use ade_kernel::settings::{default_settings_path, load_settings, settings_path_overlaps_repo};
use ade_workspace::WorkspaceLayout;
use tokio::net::TcpListener;

const SERVER_SHUTDOWN_BUDGET: Duration = Duration::from_secs(6);
const HTTP_GRACEFUL_SHUTDOWN_BUDGET: Duration = Duration::from_secs(2);

fn print_usage() {
    println!(
        "Tomo Arbiter Console Server (ade-server)\n\
         \n\
         USAGE:\n\
           ade-server [OPTIONS]\n\
         \n\
         OPTIONS:\n\
           --repo <PATH>             Target Git repository path (repeatable; default: .)\n\
           --init                    Initialize Git repo with an initial commit if needed\n\
           --port <PORT>             TCP port to bind on 127.0.0.1 (default: 0 = random)\n\
           --max-concurrency <N>     Max heavy verification/execution permits (default: 4)\n\
           --state-dir <DIR>         Override externalized kernel state directory (single --repo only)\n\
           --workspaces-dir <DIR>    Override externalized isolated workspaces directory (single --repo only)\n\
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

fn parse_repeatable_repo_flags(args: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut repos = Vec::new();
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--repo" {
            let val = iter
                .next()
                .ok_or_else(|| "missing value for --repo".to_string())?;
            if val.is_empty() || val.starts_with("--") {
                return Err("missing value for --repo".to_string());
            }
            repos.push(PathBuf::from(val));
        }
    }
    if repos.is_empty() {
        repos.push(PathBuf::from("."));
    }
    Ok(repos)
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

#[tokio::main]
async fn main() {
    ade_proto::os::set_home();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().skip(1).any(|a| a == "--help" || a == "-h") {
        print_usage();
        std::process::exit(0);
    }

    let repos = match parse_repeatable_repo_flags(&args) {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("Error: {msg}");
            std::process::exit(2);
        }
    };
    let auto_init = args.iter().any(|a| a == "--init");
    let explicit_state_dir = match parse_cli_flag_value(&args, "--state-dir") {
        Ok(v) => v.map(PathBuf::from),
        Err(msg) => {
            eprintln!("Error: {msg}");
            std::process::exit(2);
        }
    };
    let explicit_workspaces_dir = match parse_cli_flag_value(&args, "--workspaces-dir") {
        Ok(v) => v.map(PathBuf::from),
        Err(msg) => {
            eprintln!("Error: {msg}");
            std::process::exit(2);
        }
    };
    if repos.len() > 1 && (explicit_state_dir.is_some() || explicit_workspaces_dir.is_some()) {
        eprintln!(
            "Error: --state-dir and --workspaces-dir cannot be combined with multiple --repo flags"
        );
        std::process::exit(2);
    }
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

    // Validate all requested repos up-front and canonicalize for cross-repo overlap checks (F-05).
    let mut canonical_repos = Vec::with_capacity(repos.len());
    for repo in &repos {
        if let Err(msg) = ensure_git_repo_ready(repo, auto_init) {
            eprintln!("Error: {msg}");
            std::process::exit(2);
        }
        match ade_proto::os::canonicalize(repo) {
            Ok(c) => canonical_repos.push(c),
            Err(e) => {
                eprintln!("Error: failed to canonicalize '{}': {e}", repo.display());
                std::process::exit(2);
            }
        }
    }
    let primary_layout = match WorkspaceLayout::resolve(
        &repos[0],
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

    // F-05: Check settings_path overlap against ALL initial repositories, not only repos[0]!
    let mut settings_path = default_settings_path();
    if canonical_repos
        .iter()
        .any(|r| settings_path_overlaps_repo(&settings_path, r))
    {
        settings_path = primary_layout.state_dir.join("config").join("settings.json");
        if canonical_repos
            .iter()
            .any(|r| settings_path_overlaps_repo(&settings_path, r))
        {
            eprintln!(
                "Error: settings path '{}' overlaps one of the requested repositories",
                settings_path.display()
            );
            std::process::exit(2);
        }
    }
    let settings = load_settings(&settings_path);
    let logs_dir = ade_kernel::logging::default_logs_dir_from_settings(&settings_path);
    ade_kernel::logging::init_tomo_logging(&logs_dir);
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

    let listener = match TcpListener::bind(("127.0.0.1", requested_port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Error: failed to bind 127.0.0.1:{requested_port}: {e}");
            std::process::exit(2);
        }
    };
    let port = listener.local_addr().unwrap().port();
    let token = generate_session_token();

    let pool = RepoPool::new(
        token.clone(),
        port,
        editor_bin,
        "local-human".to_string(),
        settings,
        settings_path.clone(),
    )
    .with_cli_overrides(cli_overrides);

    let mut mounted_summaries = Vec::with_capacity(repos.len());
    for (idx, repo) in repos.iter().enumerate() {
        let set_active = idx == 0;
        let state_ov = if idx == 0 {
            explicit_state_dir.clone()
        } else {
            None
        };
        let ws_ov = if idx == 0 {
            explicit_workspaces_dir.clone()
        } else {
            None
        };
        match pool
            .open_or_mount_with_overrides(repo.clone(), auto_init, set_active, state_ov, ws_ov)
            .await
        {
            Ok(summary) => mounted_summaries.push(summary),
            Err((_, msg)) => {
                eprintln!(
                    "Error: failed to mount repository '{}': {msg}",
                    repo.display()
                );
                pool.shutdown_all(Duration::from_secs(2)).await;
                std::process::exit(2);
            }
        }
    }

    ade_kernel::builtin_skills::materialize_builtin_skills_or_warn();
    let scheduler_task = spawn_scheduler_loop(pool.clone());
    let clis = detect_installed_clis();
    let cli_display = if clis.is_empty() {
        "(none detected — mock driver available)".to_string()
    } else {
        clis.join(", ")
    };

    println!("============================================================");
    println!("  Tomo Arbiter Console (Multi-Repo Resident Daemon)");
    println!("============================================================");
    for summary in &mounted_summaries {
        let marker = if summary.active { "*" } else { " " };
        println!(
            "  [{marker}] Repo #{:<2}     : {} (branch: {})",
            summary.repo_id, summary.repo_path, summary.default_branch
        );
    }
    println!("  State Dir       : {}", primary_layout.state_dir.display());
    println!(
        "  Workspaces Dir  : {}",
        primary_layout.workspaces_dir.display()
    );
    println!("  Settings File   : {}", settings_path.display());
    println!("  Schedules File  : {}", pool.schedules_path.display());
    println!("  Installed CLIs  : {cli_display}");
    println!("  Console URL     : http://127.0.0.1:{port}/#token={token}");
    println!("============================================================");

    // F-04: On shutdown signal, immediately halt admission and abort the scheduler BEFORE waiting
    // for HTTP graceful shutdown, and bound the HTTP drain so kernel shutdown always runs promptly.
    let (http_shutdown_tx, http_shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    if let Err(e) = serve_team_bridge(pool.clone()).await {
        tracing::error!(error = %e, "team tools are not available to sandboxed turns");
    }
    let router = build_pool_router(pool.clone());
    let mut serve_task = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                let _ = http_shutdown_rx.await;
            })
            .await
    });

    let serve_res = tokio::select! {
        res = &mut serve_task => Some(res),
        _ = shutdown_signal() => {
            pool.signal_shutdown_immediate();
            scheduler_task.abort();
            let _ = http_shutdown_tx.send(());
            match tokio::time::timeout(HTTP_GRACEFUL_SHUTDOWN_BUDGET, &mut serve_task).await {
                Ok(res) => Some(res),
                Err(_) => {
                    serve_task.abort();
                    let _ = serve_task.await;
                    None
                }
            }
        }
    };

    scheduler_task.abort();
    let _ = tokio::time::timeout(Duration::from_millis(250), scheduler_task).await;
    pool.shutdown_all(SERVER_SHUTDOWN_BUDGET).await;

    if let Some(Ok(Err(e))) = serve_res {
        eprintln!("Error: server stopped unexpectedly: {e}");
        std::process::exit(1);
    }
}
