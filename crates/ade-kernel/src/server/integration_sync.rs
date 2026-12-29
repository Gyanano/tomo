//! Non-protected ADE integration branch (`refs/heads/tomo/integration`) and one-click verified
//! CAS sync back to the repository's protected default branch (`main`).
//!
//! Preserves every v2.2 formal invariant:
//! - Auto-merge targets ONLY non-protected `refs/heads/tomo/integration` (B20/T7.5).
//! - Syncing to `main` creates a standard sync WorkItem + Attempt, runs the frozen verification
//!   recipe, authenticates the human click via `arbiter::VerifyMerge`, and advances `main` with
//!   `finalize_prepared_verification_with_human` (strictly `Queued -> Executing -> WaitingHuman ->
//!   Verifying -> ReadyToMerge -> Integrated`), recording `previous_main_oid` for 1-command rollback.

use std::time::Duration;

use ade_policy::arbiter;
use ade_policy::CapSet;
use ade_proto::{
    CompleteKind, GitOpClass, SandboxTier, TargetRef, TrustLevel, TurnId, TurnOutcome,
};
use ade_workspace::{branch_ahead_commits, ensure_integration_branch, git_stdout, run_safe_git};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::merge_api::target_eligible_for_auto_merge;
use super::{
    build_validated_recipe, canonical_settings_deny_paths, ensure_settings_config_dir, now_ms,
    reject_if_shutting_down, reserve_attempt_op, select_admitted_sandbox,
    verify_program_is_resolvable, AppState, AttemptOpState, VerifyRecipeInput,
};
use crate::orchestrator::{Kernel, PrepareVerifyResult};
use crate::verify_presets::detect_default_verify_preset;

#[derive(Debug, Default, Deserialize)]
struct SyncMainRequest {
    #[serde(default)]
    expected_integration_oid: Option<String>,
    #[serde(default)]
    expected_main_oid: Option<String>,
}

pub const INTEGRATION_BRANCH: &str = "refs/heads/tomo/integration";

#[derive(Clone, Debug, Serialize)]
pub struct IntegrationSyncStatus {
    pub integration_branch: String,
    pub main_branch: String,
    pub ahead_count: usize,
    pub integration_oid: String,
    pub main_oid: String,
    pub summary_titles: Vec<String>,
    pub auto_merge_active: bool,
}

/// Resolves the target branch for a newly created ADE WorkItem.
/// When `AutoMergeMode::On` matches `refs/heads/tomo/integration` (and it is non-protected),
/// ensures the integration branch exists on `authoritative_repo` and routes the WorkItem there so
/// verified cross-reviewed work closes cleanly without hitting the protected default branch.
pub(super) fn resolve_ade_target_ref(k: &Kernel) -> TargetRef {
    let integ = TargetRef(INTEGRATION_BRANCH.to_string());
    let eligible = target_eligible_for_auto_merge(
        k.policy().auto_merge(),
        k.policy().protected_branches(),
        &integ,
    );
    if !eligible {
        return k.default_target_ref().clone();
    }
    let base = k.default_target_ref().0.clone();
    match ensure_integration_branch(&k.authoritative_repo, INTEGRATION_BRANCH, &base) {
        Ok(_) => integ,
        Err(err) => {
            tracing::warn!(
                error = %err,
                "failed to ensure tomo/integration branch; falling back to default_target_ref"
            );
            k.default_target_ref().clone()
        }
    }
}

pub(super) async fn get_sync_status(
    State(state): State<AppState>,
) -> Result<Json<IntegrationSyncStatus>, (StatusCode, String)> {
    let (repo_path, main_branch, auto_merge_active) = {
        let k = state.kernel.lock().await;
        let integ = TargetRef(INTEGRATION_BRANCH.to_string());
        let active = target_eligible_for_auto_merge(
            k.policy().auto_merge(),
            k.policy().protected_branches(),
            &integ,
        );
        (
            k.authoritative_repo.clone(),
            k.default_target_ref().0.clone(),
            active,
        )
    };
    let (ahead_count, main_oid, integration_oid, summary_titles) =
        branch_ahead_commits(&repo_path, &main_branch, INTEGRATION_BRANCH)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(IntegrationSyncStatus {
        integration_branch: INTEGRATION_BRANCH.to_string(),
        main_branch,
        ahead_count,
        integration_oid,
        main_oid,
        summary_titles,
        auto_merge_active,
    }))
}

pub(super) async fn sync_integration_to_main(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    super::require_repo_binding_headers(&headers, &state).await?;
    let session = super::ArbiterSession::authenticate(&headers, &state).await?;
    let req: SyncMainRequest = if body.is_empty() {
        SyncMainRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid sync JSON: {e}")))?
    };
    let (repo_path, main_branch, ahead_count, previous_main_oid, integration_oid) = {
        let k = state.kernel.lock().await;
        reject_if_shutting_down(&state)?;
        let repo = k.authoritative_repo.clone();
        let main = k.default_target_ref().0.clone();
        let (count, main_oid, integ_oid, _) =
            branch_ahead_commits(&repo, &main, INTEGRATION_BRANCH)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        (repo, main, count, main_oid, integ_oid)
    };

    // J6: Bind human approval to the exact OIDs the user saw when clicking Sync.
    if let Some(exp_int) = req.expected_integration_oid.as_deref().filter(|s| !s.is_empty()) {
        if exp_int != integration_oid {
            return Err((
                StatusCode::CONFLICT,
                "integration branch moved since you viewed it; please review and retry".to_string(),
            ));
        }
    }
    if let Some(exp_main) = req.expected_main_oid.as_deref().filter(|s| !s.is_empty()) {
        if exp_main != previous_main_oid {
            return Err((
                StatusCode::CONFLICT,
                "main branch moved since you viewed it; please refresh and retry".to_string(),
            ));
        }
    }

    if ahead_count == 0 || previous_main_oid == integration_oid {
        return Ok(Json(serde_json::json!({
            "ok": true,
            "already_synced": true,
            "previous_main_oid": previous_main_oid,
            "new_main_oid": integration_oid,
            "ahead_count": 0,
        })));
    }

    // J6: Fail cleanly before creating a WorkItem when main and integration diverged.
    let is_ancestor = git_stdout(
        &repo_path,
        GitOpClass::ReadOnly,
        &["merge-base", "--is-ancestor", &previous_main_oid, &integration_oid],
    )
    .is_ok();
    if !is_ancestor {
        return Err((
            StatusCode::CONFLICT,
            "main branch has diverged from tomo/integration; merge or rebase main into tomo/integration before syncing".to_string(),
        ));
    }

    let timeout = Duration::from_secs(state.settings.read().await.verify_timeout_secs);
    let preset = detect_default_verify_preset(&repo_path, &main_branch).ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            "no verification recipe detected for this repository (zero-verify sync to main forbidden)"
                .to_string(),
        )
    })?;
    let mut recipe = build_validated_recipe(
        &VerifyRecipeInput {
            program: preset.program,
            args: preset.args,
            min_test_count: None,
            baseline_rerun_on_failure: false,
        },
        timeout,
    )?;
    if !verify_program_is_resolvable(&recipe.program) {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("verify program '{}' not found on PATH", recipe.program),
        ));
    }
    ensure_settings_config_dir(&state.settings_path)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    for p in canonical_settings_deny_paths(&state.settings_path) {
        if !recipe.denied_read_paths.contains(&p) {
            recipe.denied_read_paths.push(p);
        }
    }

    // J6: Fail cleanly BEFORE creating any WorkItem when the diff touches protected paths.
    {
        let diff_paths: Vec<String> = git_stdout(
            &repo_path,
            GitOpClass::ReadOnly,
            &["diff", "--name-only", &previous_main_oid, &integration_oid],
        )
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
        let protected_patterns = state.kernel.lock().await.policy().protected_paths().to_vec();
        let hits = ade_policy::protected_paths::find_protected_paths(&diff_paths, &protected_patterns);
        if !hits.is_empty() {
            return Err((
                StatusCode::CONFLICT,
                format!(
                    "changes touch protected paths ({}) and must be reviewed individually",
                    hits.join(", ")
                ),
            ));
        }
    }

    // J6: Fold trust across every work item/attempt targeting `INTEGRATION_BRANCH` (T4.4).
    let folded_trust = {
        let k = state.kernel.lock().await;
        let mut t = TrustLevel::HumanAuthored;
        for w in k.work_items.values() {
            if w.target_ref.0 == INTEGRATION_BRANCH {
                t = TrustLevel::min_trust(t, w.trust);
            }
        }
        for a in k.attempts.values() {
            if let Some(w) = k.work_items.get(&a.work_item_id) {
                if w.target_ref.0 == INTEGRATION_BRANCH {
                    t = TrustLevel::min_trust(t, a.execution_trust);
                }
            }
        }
        t
    };

    let (wid, aid) = {
        let ts = now_ms();
        let mut k = state.kernel.lock().await;
        reject_if_shutting_down(&state)?;
        let budget = k.direct_budget(1);
        let wid = k
            .create_root_work_item(
                crate::orchestrator::NewWorkItem {
                    title: format!("Sync {} to {}", INTEGRATION_BRANCH, main_branch),
                    target_ref: TargetRef(main_branch.clone()),
                    declared_trust: folded_trust,
                    dependencies: vec![],
                    budget,
                    plan_id: None,
                    dispatch_origin: None,
                    deferred_launch: None,
                },
                ts,
            )
            .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        k.set_work_item_recipe(wid, recipe.clone())
            .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        let aid = k
            .spawn_attempt(wid, None, CapSet::DEFAULT_LOCAL_SAFE, ts)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        (wid, aid)
    };

    // J6: Run verification + CAS finalization inside a detached task tracked in `verify_waiters`
    // and guarded by `AttemptOpState::Verifying` so client disconnects never leak permits.
    let (verify_done_tx, verify_done_rx) = watch::channel(false);
    struct VerifyDoneGuard(Option<watch::Sender<bool>>);
    impl Drop for VerifyDoneGuard {
        fn drop(&mut self) {
            if let Some(tx) = self.0.take() {
                let _ = tx.send(true);
            }
        }
    }
    state.verify_waiters.lock().await.insert(aid, verify_done_rx);

    let join = tokio::spawn(async move {
        let _done_guard = VerifyDoneGuard(Some(verify_done_tx));
        let op_guard = reserve_attempt_op(&state, aid, AttemptOpState::Verifying)?;
        let ts = now_ms();
        let (prepared, sandbox) = {
            let mut k = state.kernel.lock().await;
            let (_ws_id, ws_path) = k
                .start_attempt(aid, ts)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            let repo_str = repo_path.to_string_lossy().to_string();
            run_safe_git(
                &ws_path,
                GitOpClass::SharedMeta,
                &[
                    "fetch",
                    "--force",
                    &repo_str,
                    &format!("{INTEGRATION_BRANCH}:refs/remotes/sync/integration"),
                ],
            )
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            let fetched_oid = git_stdout(
                &ws_path,
                GitOpClass::ReadOnly,
                &["rev-parse", "refs/remotes/sync/integration"],
            )
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            if fetched_oid.trim() != integration_oid {
                return Err((
                    StatusCode::CONFLICT,
                    "integration branch moved during sync; please retry".to_string(),
                ));
            }
            run_safe_git(
                &ws_path,
                GitOpClass::WorktreeLocal,
                &["reset", "--hard", "refs/remotes/sync/integration"],
            )
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

            let code_done = serde_json::to_value(TurnOutcome::Complete {
                kind: CompleteKind::CodeCandidate,
            })
            .ok();
            let (out, downgrade) = k
                .resolve_turn_outcome(aid, TurnId(1), code_done, ts)
                .map_err(|e| (StatusCode::CONFLICT, e.to_string()))?;
            if !matches!(
                out,
                TurnOutcome::Complete {
                    kind: CompleteKind::CodeCandidate
                }
            ) || downgrade.is_some()
            {
                return Err((
                    StatusCode::CONFLICT,
                    format!(
                        "sync candidate requires manual attention (outcome={out:?}, downgrade={downgrade:?})"
                    ),
                ));
            }
            let prepared = match k
                .prepare_candidate_verification(aid, &recipe, ts)
                .map_err(|e| (StatusCode::CONFLICT, e.to_string()))?
            {
                PrepareVerifyResult::Ready(p) => *p,
                PrepareVerifyResult::Blocked(out) => {
                    return Err((
                        StatusCode::CONFLICT,
                        format!("sync verification blocked: {out:?}"),
                    ));
                }
            };
            let sandbox = select_admitted_sandbox(SandboxTier::NativeLightweight, folded_trust)?;
            (prepared, sandbox)
        };

        let mut cur_prepared = prepared;
        let (ok, new_main_oid, outcome, evidence) = loop {
            let (prepared_back, vres) =
                Kernel::execute_prepared_verification(cur_prepared, sandbox.as_ref())
                    .await
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            let outcome = vres.outcome;
            let evidence = vres.evidence_summary.clone();

            let step = {
                let mut k = state.kernel.lock().await;
                let expected_rev = k
                    .attempts
                    .get(&aid)
                    .map(|a| a.state_revision)
                    .unwrap_or(0);
                let terms = arbiter::VerifyMerge {
                    attempt_id: aid,
                    expected_revision: expected_rev,
                };
                let decision = session
                    .decide(&state, &mut k, &terms)
                    .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
                k.finalize_prepared_verification_with_human(
                    prepared_back,
                    vres,
                    sandbox.tier(),
                    now_ms(),
                    Some(&state.shutting_down),
                    &decision,
                )
                .map_err(|e| (StatusCode::CONFLICT, e.to_string()))?
            };

            match step {
                crate::orchestrator::FinalizeVerifyStep::NeedsReverify(next_prep) => {
                    cur_prepared = *next_prep;
                }
                crate::orchestrator::FinalizeVerifyStep::Completed(done_outcome) => {
                    let updated_main =
                        branch_ahead_commits(&repo_path, &main_branch, INTEGRATION_BRANCH)
                            .map(|(_, m, _, _)| m)
                            .unwrap_or_else(|_| previous_main_oid.clone());
                    let ok = matches!(done_outcome, ade_proto::VerifyOutcome::Passed);
                    break (ok, updated_main, outcome, evidence);
                }
            }
        };
        drop(op_guard);

        Ok::<_, (StatusCode, String)>(Json(serde_json::json!({
            "ok": ok,
            "work_item_id": wid.0,
            "attempt_id": aid.0,
            "outcome": format!("{outcome:?}"),
            "previous_main_oid": previous_main_oid,
            "new_main_oid": new_main_oid,
            "ahead_count_before": ahead_count,
            "detail": if ok { "" } else { evidence.as_str() },
        })))
    });

    join.await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("sync task panicked: {e}"),
        )
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_repo(dir: &std::path::Path) -> String {
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("README.md"), "base\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "init"]);
        git(&["rev-parse", "HEAD"])
    }

    #[test]
    fn ensure_integration_branch_and_ahead_count_work() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let base_oid = init_repo(&repo);

        // Before creation: ahead_count == 0
        let (cnt0, m0, i0, titles0) =
            branch_ahead_commits(&repo, "refs/heads/main", INTEGRATION_BRANCH).unwrap();
        assert_eq!(cnt0, 0);
        assert_eq!(m0, base_oid);
        assert_eq!(i0, base_oid);
        assert!(titles0.is_empty());

        // Create integration branch cleanly at main HEAD
        let created_oid =
            ensure_integration_branch(&repo, INTEGRATION_BRANCH, "refs/heads/main").unwrap();
        assert_eq!(created_oid, base_oid);

        // Add one commit on tomo/integration branch (not detached HEAD!)
        let st = std::process::Command::new("git")
            .args(["checkout", "-q", "tomo/integration"])
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(st.success());
        std::fs::write(repo.join("feat.txt"), "hello\n").unwrap();
        let st2 = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "add", "-A"])
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(st2.success());
        let st3 = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", "feat: add greeting"])
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(st3.success());

        let (cnt1, m1, i1, titles1) =
            branch_ahead_commits(&repo, "refs/heads/main", INTEGRATION_BRANCH).unwrap();
        assert_eq!(cnt1, 1);
        assert_eq!(m1, base_oid);
        assert_ne!(i1, base_oid);
        assert_eq!(titles1, vec!["feat: add greeting"]);

        // Switch repo HEAD back to main so main != tomo/integration, then verify B2:
        // WorkspaceManager::provision_from_ref checks out tomo/integration OID (NOT stale main!).
        let st4 = std::process::Command::new("git")
            .args(["checkout", "-q", "main"])
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(st4.success());
        let ws_root = tmp.path().join("ws");
        std::fs::create_dir_all(&ws_root).unwrap();
        let mut mgr = ade_workspace::WorkspaceManager::new(
            ws_root,
            ade_workspace::CloneStrategy::CowLocalNoHardlinks,
        )
        .unwrap();
        let ws_id = mgr
            .provision_from_ref(
                ade_proto::RepoId(1),
                &repo,
                "ade/attempt-99",
                Some(INTEGRATION_BRANCH),
            )
            .unwrap();
        assert_eq!(mgr.base_oid(ws_id), Some(i1.as_str()));
        let ws_path = mgr.path(ws_id).unwrap();
        assert!(ws_path.join("feat.txt").is_file());
    }
}
