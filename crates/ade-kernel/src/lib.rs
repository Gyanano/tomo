pub mod budget;
pub mod builtin_skills;
pub mod chat;
pub mod connector_client;
pub mod context_budget;
pub mod contracts;
pub mod credentials;
pub mod error;
pub mod history;
pub mod logging;
pub mod merge_queue;
pub mod memory;
pub mod memory_provenance;
pub mod orchestrator;
pub mod pinned_exec;
pub mod presence;
pub mod recovery;
pub mod schedule_kind;
pub mod search_index;
#[cfg(feature = "server")]
pub mod multi_repo;
#[cfg(feature = "server")]
pub mod scheduler;
#[cfg(feature = "server")]
pub mod server;
pub mod settings;
pub mod trace_emitter;
pub mod verify;
pub mod verify_presets;
pub mod wal;

pub use budget::{AdmittedTurn, BudgetBook, NoProgress, TurnCaps, TurnUsage};
pub use connector_client::JsonRpcTicketClient;
pub use credentials::{
    AttemptMachine, ExecutingState, IntegratedState, MergeReceipt, QueuedState, ReadyToMergeState,
    VerifiedCandidate, WaitingHumanState,
};
pub use error::KernelError;
pub use merge_queue::MergeQueue;
pub use orchestrator::{
    ApprovedProtectedProof, AttemptRecord, FinalizeVerifyStep, InterruptOutcome,
    InterruptionCause, InterruptionTarget, Kernel, ResumeNote, ResumeRequester, ResumedTurn, NewWorkItem, PrepareVerifyResult,
    PreparedVerification, ResumeStrategy, WorkItemRecord,
};
pub use recovery::{recover_from_wal, EffectReconciler, ProbeOutcome, RevalidatedRuntimeState};
pub use chat::{
    attempt_allowed_in_channel, denoise_user_message, detect_compare_options_intent,
    parse_and_validate_llm_plan, plan_dispatch, plan_dispatch_rule, resolve_channel_candidates,
    validate_channel_id, validate_dispatch_plan, ActionProposalKind, ActionProposalRecord,
    ActionProposalStatus, ActiveAttemptSummary, ChatMessage, ChatRole, ChatStateResponse,
    ChatStore, ChatSystemEvent, ComparisonOptionItem, DispatchAction, DispatchMode,
    DispatchPlanRecord, DispatchStepRecord, DispatchStepStatus, LlmPlannerConfig,
    OptionComparisonRecord, PlanOutput, PlanRequest, RepoStatusSummary, RouterEngine,
    MAX_CHAT_MESSAGES_TOTAL, MAX_CHAT_STORE_BYTES, MAX_NOTIFIED_EVENTS, MAX_TRACKED_WORK_ITEMS,
};
pub use contracts::{
    sha256_hex, validate_contract_id, ContractDetail, ContractError, ContractStore,
    ContractSummary, MAX_CONTRACT_BYTES, MAX_CONTRACT_PROMPT_EXCERPT_CHARS,
};
pub use settings::{
    canonical_settings_deny_paths, default_bot_category_map, default_bots, default_chat_categories,
    default_chat_groups, default_settings_path, default_workflows, ensure_settings_config_dir,
    load_settings, redact_proxy_url, save_settings_atomic, save_settings_atomic_detailed,
    settings_path_overlaps_repo, validate_settings, validate_verify_program, BotProfile,
    ChatCategory, ChatGroup, SaveSettingsOutcome, SuperAgentRouterMode, UserSettings,
    WorkflowPreset, ALLOWED_BOT_AVATARS, ALLOWED_BOT_DRIVERS, MAX_BOTS, MAX_CHAT_CATEGORIES,
    MAX_CHAT_GROUPS, MAX_PINNED_CHANNELS, MAX_SETTINGS_BYTES,
};
pub use trace_emitter::export_wal_events_to_jsonl;
pub use verify::{
    inspect_anti_tampering, parse_observed_test_count,
    AntiTamperReport, HeavyPermitLedger, VerificationExecutionResult, VerificationRecipe,
};
pub use wal::{patch_contains_secret_indicator, EffectRecord, HeavyReservationRecord, WalStore};

/// Typed readiness classification for a target Git repository path (F-05).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepoReadiness {
    /// Valid Git working tree with a resolvable `HEAD` commit.
    Ready,
    /// Existing directory that is not inside any Git repository.
    MissingRepository,
    /// Existing Git working tree with an unborn `HEAD` (no commits yet).
    UnbornHead,
}

/// Probes a target directory using hardened `run_safe_git` (`core.fsmonitor=false`,
/// `core.hooksPath=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_TERMINAL_PROMPT=0`), distinguishing
/// `MissingRepository`, `UnbornHead`, and `Ready` from real execution/permission/corruption errors
/// (F-04 / F-05).
pub fn check_git_repo_readiness(repo: &std::path::Path) -> Result<RepoReadiness, String> {
    if !repo.exists() {
        return Err(format!(
            "Repository directory does not exist: {}",
            repo.display()
        ));
    }
    if !repo.is_dir() {
        return Err(format!(
            "Repository path is not a directory: {}",
            repo.display()
        ));
    }

    match ade_workspace::run_safe_git(
        repo,
        ade_proto::GitOpClass::ReadOnly,
        &["rev-parse", "--is-inside-work-tree"],
    ) {
        Ok(out) => {
            let inside = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if inside != "true" {
                return Err(format!(
                    "Path '{}' is not a Git working tree (rev-parse --is-inside-work-tree returned '{inside}')",
                    repo.display()
                ));
            }
        }
        Err(ade_workspace::WorkspaceError::Io(e)) => {
            return Err(format!("failed to execute git: {e}"));
        }
        Err(ade_workspace::WorkspaceError::GitFailed { stderr, .. }) => {
            if stderr.to_ascii_lowercase().contains("not a git repository") {
                if std::fs::symlink_metadata(repo.join(".git")).is_ok() {
                    return Err(format!(
                        "directory '{}' contains a corrupt or invalid .git entry: {stderr}",
                        repo.display()
                    ));
                }
                return Ok(RepoReadiness::MissingRepository);
            }
            return Err(format!(
                "git repository probe failed for '{}': {stderr}",
                repo.display()
            ));
        }
        Err(e) => {
            return Err(format!(
                "git repository probe failed for '{}': {e}",
                repo.display()
            ));
        }
    }

    match ade_workspace::run_safe_git(
        repo,
        ade_proto::GitOpClass::ReadOnly,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
    ) {
        Ok(_) => Ok(RepoReadiness::Ready),
        Err(ade_workspace::WorkspaceError::Io(e)) => Err(format!("failed to execute git: {e}")),
        Err(ade_workspace::WorkspaceError::GitFailed { stderr, .. }) => {
            // Confirm this is genuinely an unborn branch (valid symbolic HEAD, empty stderr)
            // rather than a corrupt repository or broken object.
            if stderr.is_empty()
                && ade_workspace::run_safe_git(
                    repo,
                    ade_proto::GitOpClass::ReadOnly,
                    &["symbolic-ref", "--quiet", "HEAD"],
                )
                .is_ok()
            {
                Ok(RepoReadiness::UnbornHead)
            } else {
                Err(format!(
                    "git HEAD verification failed for '{}': {}",
                    repo.display(),
                    if stderr.is_empty() {
                        "invalid or corrupt HEAD"
                    } else {
                        stderr.as_str()
                    }
                ))
            }
        }
        Err(e) => Err(format!(
            "git HEAD verification failed for '{}': {e}",
            repo.display()
        )),
    }
}

/// Verifies `repo` is an existing directory backed by an initialized Git repository with at
/// least one commit (`HEAD`). When `auto_init == true`, initializes Git (`main` branch) and
/// creates an initial empty commit if missing — refusing to auto-commit if the unborn index
/// already contains staged files (F-04 / F-05).
pub fn ensure_git_repo_ready(repo: &std::path::Path, auto_init: bool) -> Result<(), String> {
    let readiness = check_git_repo_readiness(repo)?;
    if readiness == RepoReadiness::Ready {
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

    if readiness == RepoReadiness::MissingRepository {
        ade_workspace::run_safe_git(repo, ade_proto::GitOpClass::WorktreeLocal, &["init", "-b", "main"])
            .map_err(|e| format!("git init failed: {e}"))?;
        println!("  Initialized Git repository (branch: main)");
    } else if readiness == RepoReadiness::UnbornHead {
        // F-04: Inspect the ENTIRE repository index from toplevel (not subdir-scoped) so we
        // never accidentally commit already-staged user files anywhere in an unborn repo!
        // Strip ONLY trailing CR/LF from `--show-toplevel` (never `.trim()` spaces in repo names).
        let toplevel_out = ade_workspace::run_safe_git(
            repo,
            ade_proto::GitOpClass::ReadOnly,
            &["rev-parse", "--show-toplevel"],
        )
        .map_err(|e| format!("failed to resolve Git repository toplevel: {e}"))?;
        if !toplevel_out.status.success() {
            let stderr = String::from_utf8_lossy(&toplevel_out.stderr);
            return Err(format!(
                "failed to resolve Git repository toplevel: {}",
                stderr.trim()
            ));
        }
        let toplevel_raw = String::from_utf8_lossy(&toplevel_out.stdout);
        let toplevel = toplevel_raw.trim_end_matches(['\r', '\n']);
        let staged = ade_workspace::git_stdout(
            std::path::Path::new(toplevel),
            ade_proto::GitOpClass::ReadOnly,
            &["ls-files", "--stage"],
        )
        .map_err(|e| format!("failed to inspect Git index before initial commit: {e}"))?;
        if !staged.trim().is_empty() {
            return Err(format!(
                "Repository '{}' has staged files in the Git index; refusing to auto-commit them automatically. Please commit or unstage them first.",
                repo.display()
            ));
        }
    }

    ade_workspace::run_safe_git(
        repo,
        ade_proto::GitOpClass::WorktreeLocal,
        &[
            "-c",
            "user.name=TOMO",
            "-c",
            "user.email=tomo@local",
            "commit",
            "--allow-empty",
            "-m",
            "chore: init repo for TOMO",
        ],
    )
    .map_err(|e| format!("initial git commit failed: {e}"))?;
    println!("  Created initial empty commit for TOMO workspace isolation");
    Ok(())
}

#[cfg(test)]
mod git_repo_ready_tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn ensure_git_repo_ready_checks_and_optionally_initializes() {
        let tmp = TempDir::new().unwrap();
        let missing = tmp.path().join("does-not-exist");
        assert!(check_git_repo_readiness(&missing).is_err());
        assert!(ensure_git_repo_ready(&missing, false).is_err());

        let repo = tmp.path().join("fresh");
        std::fs::create_dir_all(&repo).unwrap();
        assert_eq!(
            check_git_repo_readiness(&repo).unwrap(),
            RepoReadiness::MissingRepository
        );

        let err = ensure_git_repo_ready(&repo, false).unwrap_err();
        assert!(
            err.contains("--init") && err.contains("Git repository"),
            "unexpected error: {err}"
        );

        ensure_git_repo_ready(&repo, true).expect("auto_init should initialize repo");
        assert!(repo.join(".git").exists());
        assert_eq!(
            check_git_repo_readiness(&repo).unwrap(),
            RepoReadiness::Ready
        );

        // Subsequent non-init call succeeds cleanly.
        ensure_git_repo_ready(&repo, false).expect("initialized repo should pass without --init");
    }

    #[test]
    fn unborn_repo_with_staged_files_refuses_auto_commit_and_corrupt_head_errors() {
        let tmp = TempDir::new().unwrap();
        let unborn = tmp.path().join("unborn-staged");
        std::fs::create_dir_all(&unborn).unwrap();
        ade_workspace::run_safe_git(
            &unborn,
            ade_proto::GitOpClass::WorktreeLocal,
            &["init", "-b", "main"],
        )
        .unwrap();
        assert_eq!(
            check_git_repo_readiness(&unborn).unwrap(),
            RepoReadiness::UnbornHead
        );

        std::fs::write(unborn.join("staged.txt"), "user work\n").unwrap();
        ade_workspace::run_safe_git(
            &unborn,
            ade_proto::GitOpClass::WorktreeLocal,
            &["add", "staged.txt"],
        )
        .unwrap();

        let err = ensure_git_repo_ready(&unborn, true).unwrap_err();
        assert!(
            err.contains("staged files"),
            "expected refusal due to staged files, got: {err}"
        );
        // F-04: Even when invoked from a subdirectory, root-level staged files MUST still be detected!
        let subdir = unborn.join("nested").join("pkg");
        std::fs::create_dir_all(&subdir).unwrap();
        let sub_err = ensure_git_repo_ready(&subdir, true).unwrap_err();
        assert!(
            sub_err.contains("staged files"),
            "expected subdir refusal due to root staged files, got: {sub_err}"
        );
        assert_eq!(
            check_git_repo_readiness(&unborn).unwrap(),
            RepoReadiness::UnbornHead
        );

        // F-04: Even when a sibling repo without the trailing space exists and is empty,
        // a repo directory ending with a trailing space MUST preserve its exact toplevel path
        // and refuse auto-commit when staged files exist.
        let sibling_clean = tmp.path().join("trailing-space");
        let spaced = tmp.path().join("trailing-space ");
        std::fs::create_dir_all(&sibling_clean).unwrap();
        std::fs::create_dir_all(&spaced).unwrap();
        ade_workspace::run_safe_git(
            &sibling_clean,
            ade_proto::GitOpClass::WorktreeLocal,
            &["init", "-b", "main"],
        )
        .unwrap();
        ade_workspace::run_safe_git(
            &spaced,
            ade_proto::GitOpClass::WorktreeLocal,
            &["init", "-b", "main"],
        )
        .unwrap();
        std::fs::write(spaced.join("staged-space.txt"), "keep me\n").unwrap();
        ade_workspace::run_safe_git(
            &spaced,
            ade_proto::GitOpClass::WorktreeLocal,
            &["add", "staged-space.txt"],
        )
        .unwrap();
        let spaced_err = ensure_git_repo_ready(&spaced, true).unwrap_err();
        assert!(
            spaced_err.contains("staged files"),
            "expected refusal for trailing-space repo with staged file, got: {spaced_err}"
        );

        // Corrupt HEAD MUST return Err (never misclassified as MissingRepository/UnbornHead)
        let corrupt = tmp.path().join("corrupt");
        std::fs::create_dir_all(&corrupt).unwrap();
        ade_workspace::run_safe_git(
            &corrupt,
            ade_proto::GitOpClass::WorktreeLocal,
            &["init", "-b", "main"],
        )
        .unwrap();
        std::fs::write(corrupt.join(".git").join("HEAD"), "not-a-valid-head\n").unwrap();
        assert!(
            check_git_repo_readiness(&corrupt).is_err(),
            "corrupt .git/HEAD must return Err"
        );
    }
}
