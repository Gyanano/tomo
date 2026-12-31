use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use ade_proto::{
    AttemptEpoch, AttemptId, AuthMethod, HumanLeaseHolder, LeaseHolder, RepoId, TargetRef, UserId,
    WorkspaceId, WorkspaceState,
};
use ade_workspace::{
    collect_safe_live_diff, collect_safe_live_diff_checked, compute_working_tree_oid,
    detect_default_target_ref, detect_protected_default_branch, git_safe::verify_no_untrusted_local_git_config,
    materialize_frozen_tree, rebuild_git_control_files, reject_if_submodules_present,
    resolve_branch_ref, sync_checked_out_branch_after_cas, CloneStrategy, IsolatedPortComposeProvisioner,
    PrivateIntegrationRepo, WorkspaceError, WorkspaceLayout, WorkspaceManager,
    WorkspaceProvisioner, DEFAULT_LIVE_DIFF_MAX_BYTES, DEFAULT_LIVE_DIFF_MAX_FILES,
    DEFAULT_LIVE_DIFF_TIMEOUT,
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
    let out = Command::new(ade_proto::os::shell()).arg(mat_dir.join("scripts/deploy.sh")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "APPROVED_VERSION_V1");
}

#[cfg(unix)]
#[test]
fn materialize_frozen_tree_allows_safe_relative_symlink_and_rejects_unsafe() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().unwrap();
    let main_repo = tmp.path().join("main");
    fs::create_dir_all(&main_repo).unwrap();
    init_main_repo(&main_repo);

    // Safe intra-repo relative symlink mirroring `.claude/skills/shadcn -> ../../.agents/skills/shadcn`.
    fs::create_dir_all(main_repo.join(".agents/skills/shadcn")).unwrap();
    fs::write(main_repo.join(".agents/skills/shadcn/SKILL.md"), "skill-ok\n").unwrap();
    fs::create_dir_all(main_repo.join(".claude/skills")).unwrap();
    symlink("../../.agents/skills/shadcn", main_repo.join(".claude/skills/shadcn")).unwrap();
    assert!(Command::new("git").current_dir(&main_repo).args(["add", "-A"]).status().unwrap().success());
    assert!(Command::new("git").current_dir(&main_repo).args(["commit", "-m", "safe symlink"]).status().unwrap().success());
    let safe_tree = String::from_utf8_lossy(
        &Command::new("git").current_dir(&main_repo).args(["rev-parse", "HEAD^{tree}"]).output().unwrap().stdout,
    )
    .trim()
    .to_string();

    let safe_dir = tmp.path().join("mat-safe");
    materialize_frozen_tree(&main_repo, &safe_tree, &safe_dir).unwrap();
    assert_eq!(
        fs::read_to_string(safe_dir.join(".claude/skills/shadcn/SKILL.md")).unwrap().trim(),
        "skill-ok"
    );

    // Helper: commit a single malicious symlink in a fresh branch and confirm rejection.
    let cases = [
        ("escape", "sub/esc", "../../outside"),
        ("abs", "abs-link", "/etc/passwd"),
        ("dotgit", "git-link", ".git/config"),
    ];
    for (name, link_path, target) in cases {
        let bad_repo = tmp.path().join(format!("bad-{name}"));
        fs::create_dir_all(&bad_repo).unwrap();
        init_main_repo(&bad_repo);
        let full = bad_repo.join(link_path);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        symlink(target, &full).unwrap();
        assert!(Command::new("git").current_dir(&bad_repo).args(["add", "-A"]).status().unwrap().success());
        assert!(Command::new("git").current_dir(&bad_repo).args(["commit", "-m", name]).status().unwrap().success());
        let tree = String::from_utf8_lossy(
            &Command::new("git").current_dir(&bad_repo).args(["rev-parse", "HEAD^{tree}"]).output().unwrap().stdout,
        )
        .trim()
        .to_string();
        let out_dir = tmp.path().join(format!("mat-{name}"));
        let res = materialize_frozen_tree(&bad_repo, &tree, &out_dir);
        assert!(
            matches!(res, Err(WorkspaceError::UnsafeArchivePath(_))),
            "expected UnsafeArchivePath for {name} ({link_path} -> {target}), got {res:?}"
        );
    }

    // Chained symlink (`a -> b`, `b -> real.txt`) must be rejected.
    let chain_repo = tmp.path().join("bad-chain");
    fs::create_dir_all(&chain_repo).unwrap();
    init_main_repo(&chain_repo);
    fs::write(chain_repo.join("real.txt"), "hi\n").unwrap();
    symlink("real.txt", chain_repo.join("b")).unwrap();
    symlink("b", chain_repo.join("a")).unwrap();
    assert!(Command::new("git").current_dir(&chain_repo).args(["add", "-A"]).status().unwrap().success());
    assert!(Command::new("git").current_dir(&chain_repo).args(["commit", "-m", "chain"]).status().unwrap().success());
    let chain_tree = String::from_utf8_lossy(
        &Command::new("git").current_dir(&chain_repo).args(["rev-parse", "HEAD^{tree}"]).output().unwrap().stdout,
    )
    .trim()
    .to_string();
    let chain_out = tmp.path().join("mat-chain");
    assert!(matches!(
        materialize_frozen_tree(&chain_repo, &chain_tree, &chain_out),
        Err(WorkspaceError::UnsafeArchivePath(_))
    ));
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
    let lease = mgr.acquire_lease(ws_id, LeaseHolder::Attempt(AttemptId(1)), AttemptEpoch(1)).unwrap();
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
    let _prev = mgr
        .human_takeover(
            ws_id,
            HumanLeaseHolder::from_consumed_arbiter_decision(
                UserId("alice".into()),
                1,
                AuthMethod::ChannelSession,
            ),
        )
        .unwrap();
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
    let canon_repo = ade_proto::os::canonicalize(&repo).unwrap();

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

#[test]
fn cas_advance_syncs_checked_out_working_tree_and_preserves_dirty_edits() {
    let tmp = TempDir::new().unwrap();
    let main_repo = tmp.path().join("main");
    fs::create_dir_all(&main_repo).unwrap();
    let orig_main_oid = init_main_repo(&main_repo);

    let priv_repo = PrivateIntegrationRepo::init_from(&main_repo, tmp.path().join("priv")).unwrap();
    let mut mgr = WorkspaceManager::new(tmp.path().join("ws"), CloneStrategy::CowLocalNoHardlinks).unwrap();

    // Candidate 1: modifies app.txt and adds merged.txt
    let ws1 = mgr.provision(RepoId(1), &main_repo, "ade/sync-1").unwrap();
    let ws1_path = mgr.path(ws1).unwrap().to_path_buf();
    fs::write(ws1_path.join("app.txt"), "hello-merged-v1\n").unwrap();
    fs::write(ws1_path.join("merged.txt"), "brand new file on disk\n").unwrap();
    assert!(Command::new("git")
        .current_dir(&ws1_path)
        .args(["add", "app.txt", "merged.txt"])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(&ws1_path)
        .args(["commit", "-m", "candidate sync 1"])
        .status()
        .unwrap()
        .success());
    let cand1 = priv_repo
        .fetch_candidate(&ws1_path, "ade/sync-1", &orig_main_oid, "sync1")
        .unwrap();

    priv_repo
        .cas_advance_target_ref(&main_repo, "refs/heads/main", &orig_main_oid, &cand1.head_oid)
        .unwrap();

    // Merged files MUST exist on disk inside authoritative_repo and git status MUST be clean.
    assert_eq!(
        fs::read_to_string(main_repo.join("app.txt")).unwrap().replace('\r', ""),
        "hello-merged-v1\n"
    );
    assert_eq!(
        fs::read_to_string(main_repo.join("merged.txt")).unwrap().replace('\r', ""),
        "brand new file on disk\n"
    );
    let status = Command::new("git")
        .current_dir(&main_repo)
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert!(status.status.success());
    assert!(
        String::from_utf8_lossy(&status.stdout).trim().is_empty(),
        "expected clean working tree after CAS sync, got: {}",
        String::from_utf8_lossy(&status.stdout)
    );

    // Candidate 2 modifies app.txt again from cand1.head_oid.
    let ws2 = mgr.provision(RepoId(1), &main_repo, "ade/sync-2").unwrap();
    let ws2_path = mgr.path(ws2).unwrap().to_path_buf();
    fs::write(ws2_path.join("app.txt"), "hello-merged-v2\n").unwrap();
    assert!(Command::new("git")
        .current_dir(&ws2_path)
        .args(["add", "app.txt"])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(&ws2_path)
        .args(["commit", "-m", "candidate sync 2"])
        .status()
        .unwrap()
        .success());
    let cand2 = priv_repo
        .fetch_candidate(&ws2_path, "ade/sync-2", &cand1.head_oid, "sync2")
        .unwrap();

    // Simulate dirty local human edit on the SAME file in main_repo BEFORE CAS.
    fs::write(main_repo.join("app.txt"), "human local wip DO NOT CLOBBER\n").unwrap();

    // CAS MUST still succeed (T7 linearization), while preserving the human's dirty edit on disk!
    priv_repo
        .cas_advance_target_ref(&main_repo, "refs/heads/main", &cand1.head_oid, &cand2.head_oid)
        .unwrap();
    assert_eq!(
        PrivateIntegrationRepo::target_head_oid(&main_repo, "refs/heads/main").unwrap(),
        cand2.head_oid
    );
    assert_eq!(
        fs::read_to_string(main_repo.join("app.txt")).unwrap().replace('\r', ""),
        "human local wip DO NOT CLOBBER\n"
    );

    // Different checked-out branch / detached HEAD / bare repo must return Ok(false) untouched.
    assert!(Command::new("git")
        .current_dir(&main_repo)
        .args(["checkout", "-b", "other-branch"])
        .status()
        .unwrap()
        .success());
    assert!(
        !sync_checked_out_branch_after_cas(
            &main_repo,
            "refs/heads/main",
            &cand1.head_oid,
            &cand2.head_oid
        )
        .unwrap()
    );

    let bare_repo = tmp.path().join("bare.git");
    assert!(Command::new("git")
        .args(["clone", "--bare"])
        .arg(&main_repo)
        .arg(&bare_repo)
        .status()
        .unwrap()
        .success());
    assert!(
        !sync_checked_out_branch_after_cas(
            &bare_repo,
            "refs/heads/main",
            &cand1.head_oid,
            &cand2.head_oid
        )
        .unwrap()
    );

    // Local filter.*.smudge in authoritative_repo/.git/config MUST skip sync without executing.
    let filter_repo = tmp.path().join("filter_repo");
    fs::create_dir_all(&filter_repo).unwrap();
    let f_base = init_main_repo(&filter_repo);
    let filter_marker = tmp.path().join("smudge_filter_marker");
    assert!(Command::new("git")
        .current_dir(&filter_repo)
        .args([
            "config",
            "filter.evil.smudge",
            &format!("sh -c 'touch {}; cat'", filter_marker.display()),
        ])
        .status()
        .unwrap()
        .success());
    let f_priv = PrivateIntegrationRepo::init_from(&filter_repo, tmp.path().join("f_priv")).unwrap();
    let f_ws = mgr.provision(RepoId(2), &filter_repo, "ade/filter-test").unwrap();
    let f_ws_path = mgr.path(f_ws).unwrap().to_path_buf();
    fs::write(f_ws_path.join(".gitattributes"), "*.txt filter=evil\n").unwrap();
    fs::write(f_ws_path.join("app.txt"), "changed\n").unwrap();
    assert!(Command::new("git")
        .current_dir(&f_ws_path)
        .args(["add", ".gitattributes", "app.txt"])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(&f_ws_path)
        .args(["commit", "-m", "add gitattributes"])
        .status()
        .unwrap()
        .success());
    let f_cand = f_priv
        .fetch_candidate(&f_ws_path, "ade/filter-test", &f_base, "fc1")
        .unwrap();
    f_priv
        .cas_advance_target_ref(&filter_repo, "refs/heads/main", &f_base, &f_cand.head_oid)
        .unwrap();
    assert!(
        !filter_marker.exists(),
        "local filter.evil.smudge must NEVER execute during CAS sync!"
    );

    // F-23: `cas_advance_target_ref_no_sync` advances ref WITHOUT touching disk;
    // `sync_checked_out_branch_after_cas` verifies HEAD == new_oid before running read-tree.
    let split_repo = tmp.path().join("split_repo");
    fs::create_dir_all(&split_repo).unwrap();
    let split_base = init_main_repo(&split_repo);
    let split_priv = PrivateIntegrationRepo::init_from(&split_repo, tmp.path().join("split_priv")).unwrap();
    let split_ws = mgr.provision(RepoId(3), &split_repo, "ade/split-cas").unwrap();
    let split_ws_path = mgr.path(split_ws).unwrap().to_path_buf();
    fs::write(split_ws_path.join("app.txt"), "after split cas\n").unwrap();
    fs::write(split_ws_path.join("split_new.txt"), "created by split cas\n").unwrap();
    assert!(Command::new("git")
        .current_dir(&split_ws_path)
        .args(["add", "app.txt", "split_new.txt"])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(&split_ws_path)
        .args(["commit", "-m", "split cas commit"])
        .status()
        .unwrap()
        .success());
    let split_cand = split_priv
        .fetch_candidate(&split_ws_path, "ade/split-cas", &split_base, "sc1")
        .unwrap();

    split_priv
        .cas_advance_target_ref_no_sync(
            &split_repo,
            "refs/heads/main",
            &split_base,
            &split_cand.head_oid,
        )
        .unwrap();
    // Ref advanced, disk NOT yet touched before WAL persistence + explicit sync.
    assert_eq!(
        PrivateIntegrationRepo::target_head_oid(&split_repo, "refs/heads/main").unwrap(),
        split_cand.head_oid
    );
    assert_eq!(fs::read_to_string(split_repo.join("app.txt")).unwrap().replace('\r', ""), "hello\n");
    assert!(!split_repo.join("split_new.txt").exists());

    // Wrong new_oid (HEAD != new_oid) MUST decline sync cleanly.
    assert!(
        !sync_checked_out_branch_after_cas(
            &split_repo,
            "refs/heads/main",
            &split_base,
            &split_base,
        )
        .unwrap()
    );
    assert!(!split_repo.join("split_new.txt").exists());

    // Matching HEAD == new_oid syncs working tree cleanly.
    assert!(
        sync_checked_out_branch_after_cas(
            &split_repo,
            "refs/heads/main",
            &split_base,
            &split_cand.head_oid,
        )
        .unwrap()
    );
    assert_eq!(
        fs::read_to_string(split_repo.join("app.txt")).unwrap().replace('\r', ""),
        "after split cas\n"
    );
    assert_eq!(
        fs::read_to_string(split_repo.join("split_new.txt")).unwrap().replace('\r', ""),
        "created by split cas\n"
    );
    let split_status = Command::new("git")
        .current_dir(&split_repo)
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&split_status.stdout).trim().is_empty());
}

#[test]
fn verify_workspace_identity_detects_dir_swap_and_symlink_replacement() {
    let tmp = TempDir::new().unwrap();
    let main_repo = tmp.path().join("main");
    fs::create_dir_all(&main_repo).unwrap();
    init_main_repo(&main_repo);

    let mut mgr = WorkspaceManager::new(tmp.path().join("ws"), CloneStrategy::CowLocalNoHardlinks).unwrap();
    let ws_id = mgr.provision(RepoId(1), &main_repo, "ade/id-check").unwrap();
    let ws_path = mgr.path(ws_id).unwrap().to_path_buf();

    // Clean workspace returns canonical path.
    let verified = mgr.verify_workspace_identity(ws_id).unwrap();
    assert_eq!(verified, ade_proto::os::canonicalize(&ws_path).unwrap());

    // Move original workspace aside and replace with a brand new directory (different inode).
    let moved_path = tmp.path().join("ws-moved-aside");
    fs::rename(&ws_path, &moved_path).unwrap();
    fs::create_dir_all(&ws_path).unwrap();
    assert!(matches!(
        mgr.verify_workspace_identity(ws_id),
        Err(WorkspaceError::PhysicalIdentityMismatch(id)) if id == ws_id.0
    ));

    // Even a symlink pointing back to the original directory (same inode!) MUST be rejected.
    #[cfg(unix)]
    {
        fs::remove_dir_all(&ws_path).unwrap();
        std::os::unix::fs::symlink(&moved_path, &ws_path).unwrap();
        assert!(matches!(
            mgr.verify_workspace_identity(ws_id),
            Err(WorkspaceError::PhysicalIdentityMismatch(id)) if id == ws_id.0
        ));
        fs::remove_file(&ws_path).unwrap();
    }
    #[cfg(not(unix))]
    {
        fs::remove_dir_all(&ws_path).unwrap();
    }

    // Restoring the exact original directory succeeds again.
    fs::rename(&moved_path, &ws_path).unwrap();
    assert_eq!(
        mgr.verify_workspace_identity(ws_id).unwrap(),
        ade_proto::os::canonicalize(&ws_path).unwrap()
    );

    // F-02: expected_physical_dev_ino + collect_safe_live_diff_checked fd pinning.
    let expected_dev_ino = mgr.expected_physical_dev_ino(ws_id).unwrap();
    #[cfg(unix)]
    {
        let (dev, ino) = expected_dev_ino.expect("unix returns Some((dev, ino))");
        let ok = collect_safe_live_diff_checked(
            &ws_path,
            Some((dev, ino)),
            DEFAULT_LIVE_DIFF_MAX_BYTES,
            DEFAULT_LIVE_DIFF_MAX_FILES,
            DEFAULT_LIVE_DIFF_TIMEOUT,
        )
        .unwrap();
        assert!(!ok.dirty);

        // Wrong (dev, ino) MUST fail with PhysicalIdentityMismatch.
        assert!(matches!(
            collect_safe_live_diff_checked(
                &ws_path,
                Some((dev, ino.wrapping_add(1))),
                DEFAULT_LIVE_DIFF_MAX_BYTES,
                DEFAULT_LIVE_DIFF_MAX_FILES,
                DEFAULT_LIVE_DIFF_TIMEOUT,
            ),
            Err(WorkspaceError::PhysicalIdentityMismatch(_))
        ));

        // Symlink root path MUST fail with PhysicalIdentityMismatch (O_NOFOLLOW).
        let link_root = tmp.path().join("ws_symlink_root");
        std::os::unix::fs::symlink(&ws_path, &link_root).unwrap();
        assert!(matches!(
            collect_safe_live_diff_checked(
                &link_root,
                Some((dev, ino)),
                DEFAULT_LIVE_DIFF_MAX_BYTES,
                DEFAULT_LIVE_DIFF_MAX_FILES,
                DEFAULT_LIVE_DIFF_TIMEOUT,
            ),
            Err(WorkspaceError::PhysicalIdentityMismatch(_))
        ));
    }
}

/// Windows allows no `>` in a file name.
const ARROW: &str = if cfg!(windows) { "old - file.txt" } else { "old -> file.txt" };

#[test]
fn collect_safe_live_diff_handles_renames_spaces_untracked_and_bounds() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_main_repo(&repo);

    // Add a filename literally containing spaces and " -> " to test porcelain v1 -z parsing.
    fs::write(repo.join(ARROW), "original arrow content\n").unwrap();
    assert!(Command::new("git")
        .current_dir(&repo)
        .args(["add", ARROW])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(&repo)
        .args(["commit", "-m", "add arrow file"])
        .status()
        .unwrap()
        .success());

    // Clean repo baseline.
    let clean = collect_safe_live_diff(
        &repo,
        DEFAULT_LIVE_DIFF_MAX_BYTES,
        DEFAULT_LIVE_DIFF_MAX_FILES,
        DEFAULT_LIVE_DIFF_TIMEOUT,
    )
    .unwrap();
    assert!(!clean.dirty);
    assert!(clean.files.is_empty());
    assert!(clean.diff.is_empty());
    assert!(!clean.truncated);

    // 1. Modify tracked file, 2. Rename "old -> file.txt" to "new name.txt",
    // 3. Add nested untracked text file, 4. Binary untracked file, 5. >64 KiB untracked file,
    // 6. Symlink escaping outside repo, 7. FIFO named pipe (Unix).
    fs::write(repo.join("app.txt"), "hello modified\n").unwrap();
    assert!(Command::new("git")
        .current_dir(&repo)
        .args(["mv", ARROW, "new name.txt"])
        .status()
        .unwrap()
        .success());
    fs::create_dir_all(repo.join("nested/sub dir")).unwrap();
    fs::write(
        repo.join("nested/sub dir/note.txt"),
        "nested untracked line 1\nline 2\n",
    )
    .unwrap();
    fs::write(repo.join("binary.bin"), b"\x00\x01\x02SECRET_BINARY").unwrap();
    fs::write(repo.join("huge.txt"), "x".repeat(70 * 1024)).unwrap();

    let outside_secret = tmp.path().join("outside_secret.txt");
    fs::write(&outside_secret, "TOP_SECRET_OUTSIDE_REPO\n").unwrap();
    let outside_dir = tmp.path().join("outside_dir");
    fs::create_dir_all(&outside_dir).unwrap();
    fs::write(outside_dir.join("dir_secret.txt"), "DIR_SYMLINK_SECRET\n").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside_secret, repo.join("escape_link.txt")).unwrap();
        std::os::unix::fs::symlink(&outside_dir, repo.join("escape_dir")).unwrap();
        let fifo_status = Command::new("mkfifo")
            .arg(repo.join("blocking.fifo"))
            .status()
            .unwrap();
        assert!(fifo_status.success());
    }

    let live = collect_safe_live_diff(
        &repo,
        DEFAULT_LIVE_DIFF_MAX_BYTES,
        DEFAULT_LIVE_DIFF_MAX_FILES,
        DEFAULT_LIVE_DIFF_TIMEOUT,
    )
    .unwrap();
    assert!(live.dirty);
    assert!(!live.truncated);
    assert!(live.files.contains(&"app.txt".to_string()));
    assert!(live.files.contains(&"new name.txt".to_string()));
    assert!(
        !live.files.iter().any(|f| f.contains(ARROW)),
        "rename source path must not leak as separate entry: {:?}",
        live.files
    );
    assert!(
        live.files.contains(&"nested/sub dir/note.txt".to_string()),
        "expected -uall un-folded untracked file, got: {:?}",
        live.files
    );
    assert!(live.diff.contains("hello modified"));
    assert!(live.diff.contains("nested untracked line 1"));
    assert!(!live.diff.contains("TOP_SECRET_OUTSIDE_REPO"));
    assert!(!live.diff.contains("DIR_SYMLINK_SECRET"));
    assert!(!live.diff.contains("SECRET_BINARY"));
    assert!(!live.diff.contains(&"x".repeat(1024)));

    // Bounded max_bytes truncation.
    let small_bytes = collect_safe_live_diff(&repo, 64, DEFAULT_LIVE_DIFF_MAX_FILES, Duration::from_secs(5)).unwrap();
    assert!(small_bytes.dirty);
    assert!(small_bytes.truncated);
    assert!(small_bytes.diff.len() <= 64);

    // Bounded max_files truncation.
    let small_files = collect_safe_live_diff(&repo, DEFAULT_LIVE_DIFF_MAX_BYTES, 1, Duration::from_secs(5)).unwrap();
    assert!(small_files.dirty);
    assert!(small_files.truncated);
    assert_eq!(small_files.files.len(), 1);

    // Adversarial local git config MUST be rejected without executing anything (F-08).
    let marker = tmp.path().join("live_diff_evil_marker");
    assert!(Command::new("git")
        .current_dir(&repo)
        .args([
            "config",
            "diff.external",
            &format!("sh -c 'touch {}; true'", marker.display()),
        ])
        .status()
        .unwrap()
        .success());
    assert!(matches!(
        collect_safe_live_diff(
            &repo,
            DEFAULT_LIVE_DIFF_MAX_BYTES,
            DEFAULT_LIVE_DIFF_MAX_FILES,
            DEFAULT_LIVE_DIFF_TIMEOUT,
        ),
        Err(WorkspaceError::GitFailed { .. })
    ));
    assert!(!marker.exists(), "diff.external executed during collect_safe_live_diff!");
}

#[cfg(unix)]
#[test]
fn git_control_files_are_rebuilt_from_the_kernel_template() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("main");
    fs::create_dir_all(&repo).unwrap();
    init_main_repo(&repo);
    let mut mgr =
        WorkspaceManager::new(tmp.path().join("ws"), CloneStrategy::CowLocalNoHardlinks).unwrap();
    let ws_id = mgr.provision(RepoId(1), &repo, "ade/attempt-1").unwrap();
    let ws = mgr.path(ws_id).unwrap().to_path_buf();
    let git = |args: &[&str]| {
        let out = Command::new("git").current_dir(&ws).args(args).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let marker = tmp.path().join("pwned");
    let evil = format!("touch '{}'", marker.display());
    for (key, value) in [
        ("core.fsmonitor", evil.as_str()),
        ("core.hooksPath", "../evil"),
        ("core.sshCommand", &evil),
        ("filter.x.clean", &evil),
        ("include.path", "../evil.cfg"),
        ("alias.status", "!true"),
    ] {
        assert!(git(&["config", key, value]).0);
    }
    fs::create_dir_all(ws.join(".git/info")).unwrap();
    fs::write(ws.join(".git/info/attributes"), "* filter=x\n").unwrap();
    fs::create_dir_all(ws.join(".git/hooks")).unwrap();
    fs::write(ws.join(".git/hooks/post-index-change"), "#!/bin/sh\n").unwrap();
    let _ = fs::remove_file(&marker);

    rebuild_git_control_files(&ws).unwrap();
    verify_no_untrusted_local_git_config(&ws).unwrap();
    assert_eq!(fs::read_dir(ws.join(".git/hooks")).unwrap().count(), 0);
    assert!(!ws.join(".git/info/attributes").exists());
    assert_eq!(git(&["status", "--porcelain"]), (true, String::new()));
    assert_eq!(git(&["branch", "--show-current"]).1, "ade/attempt-1");
    assert!(!marker.exists());

    // A planted link is replaced, never written through; a relocated .git is refused.
    let outside = tmp.path().join("outside.cfg");
    fs::write(&outside, "keep").unwrap();
    fs::remove_file(ws.join(".git/config")).unwrap();
    std::os::unix::fs::symlink(&outside, ws.join(".git/config")).unwrap();
    rebuild_git_control_files(&ws).unwrap();
    assert_eq!(fs::read_to_string(&outside).unwrap(), "keep");
    assert!(git(&["status"]).0);
    fs::rename(ws.join(".git"), tmp.path().join("moved")).unwrap();
    std::os::unix::fs::symlink(tmp.path().join("moved"), ws.join(".git")).unwrap();
    assert!(rebuild_git_control_files(&ws).is_err());
}

#[test]
fn branch_references_resolve_symbolic_names_and_refuse_case_aliases() {
    let tmp = TempDir::new().unwrap();
    init_main_repo(tmp.path());
    let git = |args: &[&str]| {
        assert!(Command::new("git").current_dir(tmp.path()).args(args).status().unwrap().success());
    };
    git(&["symbolic-ref", "refs/heads/ade/innocent", "refs/heads/main"]);
    let resolve = |r: &str| resolve_branch_ref(tmp.path(), r);
    assert_eq!(resolve("ade/innocent").unwrap(), "refs/heads/main");
    assert_eq!(resolve("refs/heads/main").unwrap(), "refs/heads/main");
    assert_eq!(resolve("ade/new").unwrap(), "refs/heads/ade/new");
    for alias in ["refs/heads/Main", "MAIN"] {
        assert!(resolve(alias).is_err(), "{alias}");
    }

    let default = || detect_protected_default_branch(tmp.path()).unwrap().0;
    git(&["checkout", "-q", "-b", "feature"]);
    assert_eq!(default(), "refs/heads/feature");
    git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/trunk"]);
    assert_eq!(default(), "refs/heads/trunk");
}
