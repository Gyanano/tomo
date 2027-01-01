//! Finishes a task without the user when `automation.auto_merge` is on: runs the project's own
//! checks in the workspace the Bot used, then merges into the default branch. The user is only
//! asked when the checks fail or the merge conflicts.

use std::path::Path;

use ade_proto::GitOpClass;
use ade_workspace::{git_stdout, run_safe_git};

use super::handoff_gate::update_handoff;
use super::results::Check;
use super::*;
use crate::verify_presets::detect_workspace_check;

/// A first build in a new workspace takes minutes before any test runs.
const MIN_CHECK_LIMIT: Duration = Duration::from_secs(1_800);

/// Whether the attempt changed anything compared with the commit it started from.
pub(super) async fn has_changes(state: &AppState, attempt_id: AttemptId, ws: &Path) -> bool {
    let base = {
        let k = state.kernel.lock().await;
        k.attempts.get(&attempt_id).and_then(|a| a.base_oid.clone())
    };
    let Some(base) = base else {
        return true;
    };
    git_stdout(
        ws,
        GitOpClass::ReadOnly,
        &["diff", "--name-only", &base, "HEAD"],
    )
    .map_or(true, |out| !out.trim().is_empty())
}

struct Candidate {
    work_item_id: WorkItemId,
    ws: PathBuf,
    repo: PathBuf,
    state_dir: PathBuf,
    target: String,
    base: String,
}

async fn candidate(state: &AppState, attempt_id: AttemptId) -> Option<Candidate> {
    let k = state.kernel.lock().await;
    let a = k.attempts.get(&attempt_id)?;
    let w = k.work_items.get(&a.work_item_id)?;
    let ready = a.parent_attempt_id.is_none()
        && a.state == AttemptState::WaitingHuman
        && w.winner_attempt_id.is_none();
    // Text from a public tracker can carry instructions, so the user looks at that result first.
    let trusted = k
        .execution_trust(attempt_id)
        .is_ok_and(|t| t > TrustLevel::UntrustedExternal);
    // With several candidates the user picks one.
    let rivals = k.attempts.values().any(|o| {
        o.work_item_id == a.work_item_id
            && o.id != attempt_id
            && o.parent_attempt_id.is_none()
            && !matches!(o.state, AttemptState::Cancelled)
    });
    if !ready || !trusted || rivals {
        return None;
    }
    Some(Candidate {
        work_item_id: w.id,
        ws: k.workspaces.path(a.workspace_id?)?.to_path_buf(),
        repo: k.authoritative_repo.clone(),
        state_dir: k.state_dir().to_path_buf(),
        target: w.target_ref.0.clone(),
        base: a.base_oid.clone()?,
    })
}

/// The teammate that did not pass the result in the latest round of checks. A round without any
/// verdict, such as one that only fixed things, does not replace an earlier one.
fn failed_check(k: &Kernel, lead: AttemptId) -> Option<AttemptId> {
    // While the lead still works or waits for teammates, another check can follow.
    if k.attempts.get(&lead)?.state != AttemptState::WaitingHuman {
        return None;
    }
    let verdicts: Vec<_> = k
        .attempts
        .values()
        .filter(|c| c.parent_attempt_id == Some(lead))
        .filter_map(|c| {
            let report = k.artifact_text(c.return_evidence_ref.as_ref()?)?;
            let verdict = merge_api::find_check_verdict(&report)?;
            Some((c.child_delegation_gen, c.id, verdict))
        })
        .collect();
    let latest = verdicts.iter().map(|v| v.0).max()?;
    verdicts
        .iter()
        .find(|v| v.0 == latest && v.2 == ade_proto::ReviewVerdict::ChangesRequested)
        .map(|v| v.1)
}

/// Records for the hand-off card whether the last check by a teammate did not pass. This never
/// stops a merge.
pub(super) async fn note_failed_check(state: &AppState, attempt_id: AttemptId) {
    let failed = failed_check(&*state.kernel.lock().await, attempt_id);
    let by = match failed {
        Some(child) => {
            let meta = state.attempt_meta.read().await;
            let name = meta.get(&child.0).and_then(|m| m.bot_name.clone());
            Some(name.unwrap_or_default())
        }
        None => None,
    };
    let known = state.attempt_handoffs.read().await.get(&attempt_id.0).cloned();
    if known.and_then(|h| h.failed_check_by) == by {
        return;
    }
    if by.is_some() {
        let line = "[verify] The last check by a teammate did not pass, and nobody checked again";
        append_attempt_log(state, attempt_id.0, line.to_string()).await;
    }
    update_handoff(state, attempt_id.0, |h| h.failed_check_by = by).await;
}

/// Outcome the user has to look at, shown on the hand-off card.
async fn hand_to_user(state: &AppState, attempt_id: AttemptId, why: &str, detail: &str) {
    append_attempt_log(state, attempt_id.0, format!("[verify] {detail}")).await;
    // The Bot does not see this log, so its next turn starts with the reason.
    if let Ok(mut notes) = state.queued_notes.lock() {
        let note = format!("Tomo did not merge your last result. Reason:\n{detail}");
        notes.insert(attempt_id, vec![note]);
    }
    update_handoff(state, attempt_id.0, |h| {
        h.preflight = Some("failed_needs_human".to_string());
        h.blocked_by = Some(why.to_string());
    })
    .await;
    state.log_version.fetch_add(1, Ordering::SeqCst);
}

/// A result that contains text from outside sources is not merged before the user has seen it.
pub(super) async fn wait_for_review(state: &AppState, attempt_id: AttemptId) {
    note_failed_check(state, attempt_id).await;
    if !state.settings.read().await.automation.auto_merge {
        return;
    }
    let detail = "This task read text from an outside source, so it is not merged before you approve it";
    hand_to_user(state, attempt_id, "untrusted", detail).await;
}

/// Brings the newest default branch into the workspace, so the checks run on the merged result.
/// Returns the conflicting files, if any.
fn sync_with_target(c: &Candidate) -> Result<Vec<String>, String> {
    let git = |args: &[&str]| run_safe_git(&c.ws, GitOpClass::WorktreeLocal, args);
    let source = c.repo.to_string_lossy();
    git(&["fetch", "--no-tags", source.as_ref(), &c.target]).map_err(|e| e.to_string())?;
    let read = |args: &[&str]| git_stdout(&c.ws, GitOpClass::ReadOnly, args);
    let theirs = read(&["rev-parse", "FETCH_HEAD"]).map_err(|e| e.to_string())?;
    let theirs = theirs.trim();
    if read(&["merge-base", "--is-ancestor", theirs, "HEAD"]).is_ok() {
        return Ok(Vec::new());
    }
    let merged = git(&[
        "-c",
        "user.name=Tomo Agent",
        "-c",
        "user.email=tomo-agent@local",
        "merge",
        "--no-ff",
        "--no-verify",
        "-m",
        "tomo: update from the default branch",
        theirs,
    ]);
    let Err(e) = merged else {
        return Ok(Vec::new());
    };
    let conflicts: Vec<String> = read(&["diff", "--name-only", "--diff-filter=U"])
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect();
    let _ = git(&["merge", "--abort"]);
    if conflicts.is_empty() {
        return Err(e.to_string());
    }
    Ok(conflicts)
}

/// Notes which commits are the work of this task, without what came from the default branch.
async fn note_range(state: &AppState, c: &Candidate) {
    let read = |name: &str| git_stdout(&c.ws, GitOpClass::ReadOnly, &["rev-parse", name]).ok();
    if let (Some(base), Some(head)) = (read("FETCH_HEAD"), read("HEAD")) {
        results::note_for(state, c.work_item_id, |o| {
            o.range = Some((base, head));
            o.start_anew();
        })
        .await;
    }
}

fn is_clean(ws: &Path) -> bool {
    git_stdout(ws, GitOpClass::ReadOnly, &["status", "--porcelain"]).is_ok_and(|s| s.trim().is_empty())
}

/// Removes files that the checks left in a tree that was clean before, such as `__pycache__`. They
/// would be merged with the work of the Bot otherwise. Ignored files stay.
fn drop_new_files(ws: &Path) {
    if let Err(e) = run_safe_git(ws, GitOpClass::WorktreeLocal, &["clean", "-fdq"]) {
        tracing::warn!(error = %e, "cannot remove what the checks left behind");
    }
}

/// Runs the checks. `Ok(None)` means the project has none that apply to this change.
async fn run_checks(state: &AppState, aid: u64, c: &Candidate) -> Result<Option<Check>, String> {
    let changed = git_stdout(
        &c.ws,
        GitOpClass::ReadOnly,
        &["diff", "--name-only", &c.base, "HEAD"],
    )
    .unwrap_or_default();
    let only_docs = changed.lines().all(|f| {
        let f = f.to_ascii_lowercase();
        f.ends_with(".md") || f.ends_with(".txt") || f.starts_with("docs/")
    });
    if only_docs {
        return Ok(None);
    }
    let Some(check) = detect_workspace_check(&c.ws) else {
        return Ok(None);
    };
    append_attempt_log(state, aid, format!("[verify] Running checks: {}", check.command)).await;
    let limit = Duration::from_secs(state.settings.read().await.verify_timeout_secs)
        .max(MIN_CHECK_LIMIT);
    let mut denied = vec![c.state_dir.clone(), c.repo.clone()];
    denied.extend(canonical_settings_deny_paths(&state.settings_path));
    let run = |cmd: String| {
        let (ws, denied) = (c.ws.clone(), denied.clone());
        async move { ade_harness::run_workspace_command(&ws, &cmd, limit, denied).await }
    };
    if let Some(install) = check.install {
        let (code, out) = run(install.clone()).await?;
        if code != Some(0) {
            let check = Check::new(&install, false, &out);
            results::note_for(state, c.work_item_id, |o| o.check = Some(check)).await;
            return Err(format!("{install}: {out}"));
        }
    }
    let (code, out) = run(check.command.clone()).await?;
    let ran = Check::new(&check.command, code == Some(0), &out);
    results::note_for(state, c.work_item_id, |o| o.check = Some(ran.clone())).await;
    if ran.ok {
        Ok(Some(ran))
    } else {
        Err(format!("{} (exit {code:?})\n{}", ran.command, ran.output))
    }
}

/// Called when an attempt has ended with a result.
pub(super) async fn finish_attempt(state: &AppState, attempt_id: AttemptId) {
    note_failed_check(state, attempt_id).await;
    let preset = presets::effective_preset_for_attempt(state, attempt_id).await;
    let wanted = state.settings.read().await.automation.auto_merge;
    if !wanted
        || matches!(
            preset,
            presets::PermissionPreset::Ask | presets::PermissionPreset::AcceptEdits
        )
    {
        return;
    }
    let Some(c) = candidate(state, attempt_id).await else {
        return;
    };
    let session = ArbiterSession::by_setting(state, "setting:auto-merge").await;
    let aid = attempt_id.0;
    if !has_changes(state, attempt_id, &c.ws).await {
        let req = AdoptOptionRequest {
            attempt_id: aid,
            reclaim_winner_workspace: true,
            expected_revision: None,
            expected_repo_path: c.repo.to_string_lossy().to_string(),
            comparison_message_id: None,
        };
        if let Err((_, e)) = run_adopt(state.clone(), session, c.work_item_id.0, req).await {
            append_attempt_log(state, aid, format!("[error] Could not close the task: {e}")).await;
        }
        return;
    }

    let checked = {
        let Ok(mut guard) = reserve_attempt_op(state, attempt_id, AttemptOpState::Verifying) else {
            return;
        };
        update_handoff(state, aid, |h| {
            h.preflight = Some("running".to_string());
            h.blocked_by = None;
        })
        .await;
        improve::settle(state, attempt_id, &c.ws, &c.base).await;
        let result = match sync_with_target(&c) {
            Err(e) => Err(("conflict", format!("Could not update from {}: {e}", c.target))),
            Ok(files) if !files.is_empty() => Err((
                "conflict",
                format!("Conflicts with {}: {}", c.target, files.join(", ")),
            )),
            Ok(_) => {
                note_range(state, &c).await;
                let clean = is_clean(&c.ws);
                let checked = run_checks(state, aid, &c).await.map_err(|e| ("checks", e));
                if clean {
                    drop_new_files(&c.ws);
                }
                checked
            }
        };
        guard.complete_idle();
        result
    };
    let result = match checked {
        Err((why, detail)) => return hand_to_user(state, attempt_id, why, &detail).await,
        Ok(Some(check)) => {
            append_attempt_log(state, aid, format!("[verify] Checks passed: {}", check.command)).await;
            "passed"
        }
        Ok(None) => {
            results::note_for(state, c.work_item_id, |o| o.check = None).await;
            let line = "[verify] No checks apply to this change; merging without tests";
            append_attempt_log(state, aid, line.to_string()).await;
            "none"
        }
    };
    update_handoff(state, aid, |h| h.preflight = Some(result.to_string())).await;

    // The checks above ran on this exact tree, so the kernel only has to prove a clean merge.
    let (program, args) = ade_proto::os::nothing();
    let recipe = VerificationRecipe::new(
        program,
        args,
        Duration::from_secs(60),
        None,
    );
    let merged = run_verify_merge(
        state.clone(),
        session,
        aid,
        VerifyMergeRequest::default(),
        Some(recipe),
    )
    .await;
    let problem = match merged {
        Ok(Json(v)) if v["ok"] == true => None,
        Ok(Json(v)) => Some(v["detail"].as_str().unwrap_or("not merged").to_string()),
        Err((_, e)) => Some(e),
    };
    match problem {
        None => {
            let _ = take_queued_notes(state, attempt_id);
            update_handoff(state, aid, |h| h.merged = true).await;
        }
        Some(detail) => hand_to_user(state, attempt_id, "merge", &detail).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_checks_leave_behind_is_not_merged() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        let git = |args: &[&str]| run_safe_git(ws, GitOpClass::WorktreeLocal, args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(ws.join("a.py"), "x = 1\n").unwrap();
        std::fs::write(ws.join(".gitignore"), "node_modules/\n").unwrap();
        assert!(!is_clean(ws));
        git(&["add", "-A"]);
        git(&["-c", "user.name=T", "-c", "user.email=t@local", "commit", "-qm", "init"]);
        assert!(is_clean(ws));
        for made in ["__pycache__", "node_modules"] {
            std::fs::create_dir(ws.join(made)).unwrap();
            std::fs::write(ws.join(made).join("f"), "x").unwrap();
        }
        drop_new_files(ws);
        assert!(!ws.join("__pycache__").exists());
        assert!(ws.join("node_modules/f").exists() && ws.join("a.py").exists());
    }
}
