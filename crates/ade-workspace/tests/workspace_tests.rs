use std::fs;
use std::path::Path;
use std::process::Command;

use ade_proto::{AttemptEpoch, AttemptId, Principal, RepoId, TargetRef, WorkspaceId, WorkspaceState};
use ade_workspace::{
    compute_working_tree_oid, detect_default_target_ref, materialize_frozen_tree,
    reject_if_submodules_present, CloneStrategy, IsolatedPortComposeProvisioner,
    PrivateIntegrationRepo, WorkspaceError, WorkspaceLayout, WorkspaceManager, WorkspaceProvisioner,
};
use tempfile::TempDir;

fn init_main_repo(dir: &Path) -> String {
    let git = |args: &[&str]| {
        let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@local"]);
    fs::write(dir.join("app.txt"), "hello\n").unwrap();
    git(&["add", "app.txt"]);
    git(&["commit", "-m", "init"]);
    git(&["rev-parse", "HEAD"])
}

#[test]
fn a3_adversarial_hooks_fsmonitor_filter_never_execute_and_main_protected() {
    let tmp = TempDir::new().unwrap();
    let main_repo = tmp.path().join("main");
    fs::create_dir_all(&main_repo).unwrap();
    let orig_main_oid = init_main_repo(&main_repo);
    let marker = tmp.path().join("hook_executed_marker");

    let mut mgr = WorkspaceManager::new(tmp.path().join("ws"), CloneStrategy::CowLocalNoHardlinks).unwrap();
    let ws_id = mgr.provision(RepoId(1), &main_repo, "ade/attempt-1").unwrap();
    let ws_path = mgr.path(ws_id).unwrap().to_path_buf();

    // Plant hooks, .husky, core.fsmonitor, filter.*, and mutate Attempt's own main
    fs::create_dir_all(ws_path.join(".git/hooks")).unwrap();
    fs::create_dir_all(ws_path.join(".husky")).unwrap();
    for h in [
        ws_path.join(".git/hooks/post-checkout"),
        ws_path.join(".git/hooks/pre-commit"),
        ws_path.join(".husky/pre-commit"),
    ] {
        fs::write(&h, format!("#!/bin/sh\ntouch \"{}\"\nexit 0\n", marker.display())).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&h, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let _ = Command::new("git")
        .current_dir(&ws_path)
        .args(["config", "core.fsmonitor", &format!("sh -c 'touch {}; false'", marker.display())])
        .status()
        .unwrap();
    let _ = Command::new("git")
        .current_dir(&ws_path)
        .args(["config", "filter.evil.clean", &format!("sh -c 'touch {}; cat'", marker.display())])
        .status()
        .unwrap();
    fs::write(ws_path.join(".gitattributes"), "*.txt filter=evil\n").unwrap();
    fs::write(ws_path.join("app.txt"), "hello-from-bot\n").unwrap();
    assert!(Command::new("git").current_dir(&ws_path).args(["add", ".husky/pre-commit", ".gitattributes", "app.txt"]).status().unwrap().success());
    assert!(Command::new("git").current_dir(&ws_path).args(["commit", "--no-verify", "-m", "bot"]).status().unwrap().success());
    assert!(Command::new("git").current_dir(&ws_path).args(["update-ref", "refs/heads/main", "HEAD"]).status().unwrap().success());

    // Clear marker AFTER Bot commits and BEFORE kernel fetch/merge (critical timing!)
    let _ = fs::remove_file(&marker);

    // Main repo MUST remain untouched before kernel CAS
    assert_eq!(PrivateIntegrationRepo::target_head_oid(&main_repo, "refs/heads/main").unwrap(), orig_main_oid);

    let priv_repo = PrivateIntegrationRepo::init_from(&main_repo, tmp.path().join("priv")).unwrap();
    let cand = priv_repo.fetch_candidate(&ws_path, "ade/attempt-1", &orig_main_oid, "c1").unwrap();
    assert!(cand.changed_paths.contains(&"app.txt".to_string()));
    assert!(!marker.exists(), "planted hook/fsmonitor/filter executed during kernel fetch!");

    // Wrong old_oid CAS MUST fail
    assert!(matches!(
        priv_repo.cas_advance_target_ref(&main_repo, "refs/heads/main", "0000000000000000000000000000000000000000", &cand.head_oid),
        Err(WorkspaceError::CasMismatch { .. })
    ));

    // Exact CAS succeeds and zero hooks executed
    priv_repo.cas_advance_target_ref(&main_repo, "refs/heads/main", &orig_main_oid, &cand.head_oid).unwrap();
    assert!(!marker.exists(), "planted hook/fsmonitor/filter executed during kernel CAS!");
    assert_eq!(PrivateIntegrationRepo::target_head_oid(&main_repo, "refs/heads/main").unwrap(), cand.head_oid);
}

#[test]
fn a5_materialized_tree_oid_neutralizes_toctou() {
    let tmp = TempDir::new().unwrap();
    let main_repo = tmp.path().join("main");
    fs::create_dir_all(&main_repo).unwrap();
    init_main_repo(&main_repo);

    fs::create_dir_all(main_repo.join("scripts")).unwrap();
    let script = main_repo.join("scripts/deploy.sh");
    fs::write(&script, "#!/bin/sh\necho APPROVED_VERSION_V1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert!(Command::new("git").current_dir(&main_repo).args(["add", "scripts/deploy.sh"]).status().unwrap().success());
    assert!(Command::new("git").current_dir(&main_repo).args(["commit", "-m", "add script"]).status().unwrap().success());

    let frozen_tree = Command::new("git").current_dir(&main_repo).args(["rev-parse", "HEAD^{tree}"]).output().unwrap();
    let frozen_tree_oid = String::from_utf8_lossy(&frozen_tree.stdout).trim().to_string();

    // Tamper live working tree after approval
    fs::write(&script, "#!/bin/sh\necho TAMPERED_EVIL_V2\n").unwrap();

    let mat_dir = tmp.path().join("materialized");
    materialize_frozen_tree(&main_repo, &frozen_tree_oid, &mat_dir).unwrap();
    let out = Command::new(mat_dir.join("scripts/deploy.sh")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "APPROVED_VERSION_V1");
}

#[test]
fn submodule_fail_fast_rejected() {
    let tmp = TempDir::new().unwrap();
    let main_repo = tmp.path().join("main");
    fs::create_dir_all(&main_repo).unwrap();
    init_main_repo(&main_repo);
    fs::write(main_repo.join(".gitmodules"), "[submodule \"x\"]\n\tpath = x\n\turl = https://example.com/x\n").unwrap();
    assert!(matches!(reject_if_submodules_present(&main_repo), Err(WorkspaceError::SubmodulesUnsupported)));
}

#[test]
fn safe_gc_backs_up_untracked_and_refuses_live_writer() {
    let tmp = TempDir::new().unwrap();
    let main_repo = tmp.path().join("main");
    fs::create_dir_all(&main_repo).unwrap();
    init_main_repo(&main_repo);

    let priv_repo = PrivateIntegrationRepo::init_from(&main_repo, tmp.path().join("priv")).unwrap();
    let mut mgr = WorkspaceManager::new(tmp.path().join("ws"), CloneStrategy::CowLocalNoHardlinks).unwrap();
    let ws_id = mgr.provision(RepoId(1), &main_repo, "ade/gc-test").unwrap();
    let lease = mgr.acquire_lease(ws_id, Principal::Attempt(AttemptId(1)), AttemptEpoch(1)).unwrap();
    let ws_path = lease.path().to_path_buf();
    fs::write(ws_path.join("untracked_important.txt"), "do-not-lose\n").unwrap();

    // Cannot GC while leased
    assert!(matches!(mgr.safe_gc(ws_id, &priv_repo, true), Err(WorkspaceError::GcRefused(_, _))));

    mgr.release_to_retained(lease).unwrap();
    // Cannot GC while live writer unconfirmed
    assert!(matches!(mgr.safe_gc(ws_id, &priv_repo, false), Err(WorkspaceError::GcRefused(_, _))));

    // Safe GC creates backup ref including untracked file, then cleans directory
    let backup_ref = mgr.safe_gc(ws_id, &priv_repo, true).unwrap();
    assert_eq!(mgr.state(ws_id), Some(WorkspaceState::Absent));
    assert!(!ws_path.exists());

    let shown = Command::new("git")
        .current_dir(priv_repo.path())
        .args(["show", &format!("{backup_ref}:untracked_important.txt")])
        .output()
        .unwrap();
    assert!(shown.status.success());
    assert_eq!(String::from_utf8_lossy(&shown.stdout).trim(), "do-not-lose");
}

#[test]
fn human_takeover_and_foreign_write_detection() {
    let tmp = TempDir::new().unwrap();
    let main_repo = tmp.path().join("main");
    fs::create_dir_all(&main_repo).unwrap();
    init_main_repo(&main_repo);

    let mut mgr = WorkspaceManager::new(tmp.path().join("ws"), CloneStrategy::CowLocalNoHardlinks).unwrap();
    let ws_id = mgr.provision(RepoId(1), &main_repo, "ade/human").unwrap();
    let ws_path = mgr.path(ws_id).unwrap().to_path_buf();

    let expected = compute_working_tree_oid(&ws_path).unwrap();
    assert!(mgr.detect_foreign_write(ws_id, &expected).unwrap().is_none());

    // Simulate human takeover edit
    let _prev = mgr.human_takeover(ws_id, "alice").unwrap();
    fs::write(ws_path.join("app.txt"), "human edited\n").unwrap();
    let rec = mgr.human_return(ws_id).unwrap();
    assert!(rec.changed_paths.contains(&"app.txt".to_string()));
    assert!(rec.diff_text.contains("human edited"));

    // Foreign write detected against stale tree_oid
    assert!(mgr.detect_foreign_write(ws_id, &expected).unwrap().is_some());
}

#[test]
fn layout_never_pollutes_target_repo() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("Target Repo");
    fs::create_dir_all(&repo).unwrap();
    init_main_repo(&repo);
    let canon_repo = fs::canonicalize(&repo).unwrap();

    // Default resolution (no overrides, read-only path check) uses ~/.tomo when TOMO_HOME/ADE_HOME unset.
    let default_layout = WorkspaceLayout::resolve(&repo, None, None, None).unwrap();
    assert!(!default_layout.state_dir.starts_with(&canon_repo));
    assert!(!default_layout.workspaces_dir.starts_with(&canon_repo));
    assert!(default_layout.wal_path.ends_with("tomo-kernel.db"));
    if std::env::var_os("TOMO_HOME").filter(|v| !v.is_empty()).is_none()
        && std::env::var_os("ADE_HOME").filter(|v| !v.is_empty()).is_none()
    {
        assert!(default_layout
            .state_dir
            .components()
            .any(|c| c.as_os_str() == ".tomo"));
        assert!(default_layout
            .workspaces_dir
            .components()
            .any(|c| c.as_os_str() == ".tomo"));
    }

    assert_eq!(
        detect_default_target_ref(&repo).unwrap(),
        TargetRef("refs/heads/main".to_string())
    );

    // Provision workspace & private integration repo under TempDir tomo_home override.
    let tomo_home = TempDir::new().unwrap();
    let layout = WorkspaceLayout::resolve(&repo, Some(tomo_home.path()), None, None).unwrap();
    assert!(!layout.state_dir.starts_with(&canon_repo));
    assert!(!layout.workspaces_dir.starts_with(&canon_repo));
    assert!(layout.wal_path.ends_with("tomo-kernel.db"));

    let _priv_repo =
        PrivateIntegrationRepo::init_from(&repo, &layout.private_integration_dir).unwrap();
    let mut mgr =
        WorkspaceManager::new(&layout.workspaces_dir, CloneStrategy::CowLocalNoHardlinks).unwrap();
    let _ws_id = mgr.provision(RepoId(1), &repo, "tomo/attempt-1").unwrap();

    let status = Command::new("git")
        .current_dir(&repo)
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert!(status.status.success());
    assert!(
        String::from_utf8_lossy(&status.stdout).trim().is_empty(),
        "target repo polluted: {}",
        String::from_utf8_lossy(&status.stdout)
    );
}

#[test]
fn merge_candidate_onto_new_head_and_detect_conflict() {
    let tmp = TempDir::new().unwrap();
    let main_repo = tmp.path().join("main");
    fs::create_dir_all(&main_repo).unwrap();
    let base_oid = init_main_repo(&main_repo);

    let priv_repo = PrivateIntegrationRepo::init_from(&main_repo, tmp.path().join("priv")).unwrap();
    let mut mgr = WorkspaceManager::new(tmp.path().join("ws"), CloneStrategy::CowLocalNoHardlinks).unwrap();

    // Provision both workspaces from base_oid before main advances.
    let ws1 = mgr.provision(RepoId(1), &main_repo, "ade/attempt-1").unwrap();
    let ws2 = mgr.provision(RepoId(1), &main_repo, "ade/attempt-2").unwrap();
    let ws1_path = mgr.path(ws1).unwrap().to_path_buf();
    let ws2_path = mgr.path(ws2).unwrap().to_path_buf();

    // Candidate 1 modifies a disjoint file.
    fs::write(ws1_path.join("feature.txt"), "new feature\n").unwrap();
    assert!(Command::new("git")
        .current_dir(&ws1_path)
        .args(["add", "feature.txt"])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(&ws1_path)
        .args(["commit", "-m", "candidate 1"])
        .status()
        .unwrap()
        .success());
    let cand1 = priv_repo
        .fetch_candidate(&ws1_path, "ade/attempt-1", &base_oid, "c1")
        .unwrap();

    // Main advances concurrently on app.txt.
    fs::write(main_repo.join("app.txt"), "hello updated main\n").unwrap();
    assert!(Command::new("git")
        .current_dir(&main_repo)
        .args(["add", "app.txt"])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(&main_repo)
        .args(["commit", "-m", "concurrent main update"])
        .status()
        .unwrap()
        .success());
    let new_target_head = PrivateIntegrationRepo::target_head_oid(&main_repo, "refs/heads/main").unwrap();

    // Clean concurrent merge returns (merged_head_oid, merged_tree_oid).
    let (merged_head, merged_tree) = priv_repo
        .rebase_or_merge_candidate_onto(&base_oid, &cand1.head_oid, &new_target_head, &main_repo)
        .unwrap();
    assert_ne!(merged_head, new_target_head);
    assert_ne!(merged_head, cand1.head_oid);

    let actual_tree = Command::new("git")
        .current_dir(priv_repo.path())
        .args(["rev-parse", &format!("{merged_head}^{{tree}}")])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&actual_tree.stdout).trim(), merged_tree);

    let shown_app = Command::new("git")
        .current_dir(priv_repo.path())
        .args(["show", &format!("{merged_head}:app.txt")])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&shown_app.stdout), "hello updated main\n");

    let shown_feat = Command::new("git")
        .current_dir(priv_repo.path())
        .args(["show", &format!("{merged_head}:feature.txt")])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&shown_feat.stdout), "new feature\n");

    // Advance authoritative main to merged_head via CAS.
    priv_repo
        .cas_advance_target_ref(&main_repo, "refs/heads/main", &new_target_head, &merged_head)
        .unwrap();

    // Candidate 2 modifies app.txt from base_oid, conflicting with new main head.
    fs::write(ws2_path.join("app.txt"), "conflicting bot change\n").unwrap();
    assert!(Command::new("git")
        .current_dir(&ws2_path)
        .args(["add", "app.txt"])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(&ws2_path)
        .args(["commit", "-m", "candidate 2 conflict"])
        .status()
        .unwrap()
        .success());
    let cand2 = priv_repo
        .fetch_candidate(&ws2_path, "ade/attempt-2", &base_oid, "c2")
        .unwrap();

    let current_head = PrivateIntegrationRepo::target_head_oid(&main_repo, "refs/heads/main").unwrap();
    let conflict_res = priv_repo.rebase_or_merge_candidate_onto(
        &base_oid,
        &cand2.head_oid,
        &current_head,
        &main_repo,
    );
    assert!(conflict_res.is_err(), "expected merge conflict error");

    // Ensure merge --abort left private integration repo clean.
    let priv_status = Command::new("git")
        .current_dir(priv_repo.path())
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&priv_status.stdout).trim().is_empty(),
        "private repo left dirty after merge conflict: {}",
        String::from_utf8_lossy(&priv_status.stdout)
    );
}

#[test]
fn isolated_port_compose_provisioner_no_overlap() {
    let provisioner = IsolatedPortComposeProvisioner::new("my-repo-abcdef123456", 15000);
    let r1 = provisioner
        .provision(WorkspaceId(1), Path::new("/tmp/ws-1"))
        .unwrap();
    let r2 = provisioner
        .provision(WorkspaceId(2), Path::new("/tmp/ws-2"))
        .unwrap();

    let (s1, e1) = r1.port_range.unwrap();
    let (s2, e2) = r2.port_range.unwrap();
    assert_eq!((s1, e1), (15010, 15019));
    assert_eq!((s2, e2), (15020, 15029));
    assert!(e1 < s2, "port ranges overlap: ({s1}, {e1}) vs ({s2}, {e2})");

    let c1 = r1.compose_project.as_deref().unwrap();
    let c2 = r2.compose_project.as_deref().unwrap();
    assert!(c1.starts_with("tomo-"));
    assert!(c2.starts_with("tomo-"));
    assert_ne!(c1, c2);

    let sock1 = r1.socket_dir.as_ref().unwrap();
    let sock2 = r2.socket_dir.as_ref().unwrap();
    assert!(sock1.to_string_lossy().len() < 32);
    assert!(sock2.to_string_lossy().len() < 32);
    assert_ne!(sock1, sock2);

    assert_eq!(r1.env_vars.get("TOMO_WORKSPACE_ID").map(String::as_str), Some("1"));
    assert_eq!(r1.env_vars.get("TOMO_PORT_START").map(String::as_str), Some("15010"));
    assert_eq!(r1.env_vars.get("TOMO_PORT_END").map(String::as_str), Some("15019"));
    assert_eq!(r1.env_vars.get("COMPOSE_PROJECT_NAME").map(String::as_str), Some(c1));
    assert_eq!(
        r1.env_vars.get("TOMO_SOCKET_DIR").map(String::as_str),
        Some(sock1.to_string_lossy().as_ref())
    );
    assert!(r1.cache_mounts.is_empty());
    assert!(r2.cache_mounts.is_empty());
}
