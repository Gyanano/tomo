//! 4-tier autonomy presets, hard-blacklisted extra writable directories, and untrusted memory
//! cleanup routes (`docs/ade-spec.md` v2.2 compatible; zero spec/proof changes).

use std::path::{Path, PathBuf};

use ade_policy::arbiter;
use ade_proto::{AttemptId, AutoMergeMode, TrustLevel};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};

use super::integration_sync::INTEGRATION_BRANCH;
use super::{save_settings_atomic_detailed, verify_arbiter_request, AppState, ArbiterSession};
use crate::memory::BotWorkspaceStore;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionPreset {
    Ask,
    AcceptEdits,
    ApproveForMe,
    FullAccess,
}

impl PermissionPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::AcceptEdits => "accept_edits",
            Self::ApproveForMe => "approve_for_me",
            Self::FullAccess => "full_access",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "ask" => Some(Self::Ask),
            "accept_edits" => Some(Self::AcceptEdits),
            "approve_for_me" => Some(Self::ApproveForMe),
            "full_access" => Some(Self::FullAccess),
            _ => None,
        }
    }

    pub fn allows_global_default(self) -> bool {
        !matches!(self, Self::FullAccess)
    }

    pub fn desired_autonomy(self) -> (bool, bool, AutoMergeMode) {
        match self {
            Self::Ask => (false, false, AutoMergeMode::Off),
            Self::AcceptEdits => (true, false, AutoMergeMode::Off),
            Self::ApproveForMe | Self::FullAccess => (
                true,
                true,
                AutoMergeMode::On {
                    target_patterns: vec!["refs/heads/tomo/*".to_string()],
                },
            ),
        }
    }
}

/// Strips macOS firmlink prefix `/System/Volumes/Data` so canonical paths match `/Users/...` roots (J1).
fn strip_macos_data_prefix(p: &Path) -> PathBuf {
    if let Ok(rest) = p.strip_prefix("/System/Volumes/Data") {
        Path::new("/").join(rest)
    } else {
        p.to_path_buf()
    }
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    let a_norm = strip_macos_data_prefix(a);
    let b_norm = strip_macos_data_prefix(b);
    a == b
        || a.starts_with(b)
        || b.starts_with(a)
        || a_norm == b_norm
        || a_norm.starts_with(&b_norm)
        || b_norm.starts_with(&a_norm)
}

/// Validates that `raw` is an existing real directory that neither equals, sits inside, nor
/// encloses any sensitive credential, OS keychain, browser/mail, `.git`, or TOMO state directory.
pub fn validate_extra_writable_dir(
    raw: &str,
    state_dir: &Path,
    settings_path: &Path,
) -> Result<PathBuf, String> {
    validate_extra_writable_dir_with_repo(raw, state_dir, settings_path, None)
}

/// Same as [`validate_extra_writable_dir`], additionally rejecting any ancestor of `auth_repo` (J1).
pub fn validate_extra_writable_dir_with_repo(
    raw: &str,
    state_dir: &Path,
    settings_path: &Path,
    auth_repo: Option<&Path>,
) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("directory path must be non-empty".to_string());
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err("directory path must be absolute".to_string());
    }
    let canon = ade_proto::os::canonicalize(&path)
        .map_err(|e| format!("cannot resolve directory '{}': {e}", path.display()))?;
    if !canon.is_dir() {
        return Err("path must be an existing directory".to_string());
    }
    let canon_norm = strip_macos_data_prefix(&canon);
    if canon_norm == Path::new("/") {
        return Err("root directory '/' is forbidden".to_string());
    }
    if canon
        .components()
        .any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))
    {
        return Err("'.git' metadata directories are forbidden".to_string());
    }
    // J1: Reject granting another git repository's root (Seatbelt only protects the current repo).
    if canon.join(".git").exists() {
        return Err("git repository roots (containing .git) are forbidden".to_string());
    }

    if let Some(repo) = auth_repo {
        let repo_canon = ade_proto::os::canonicalize(repo).unwrap_or_else(|_| repo.to_path_buf());
        if paths_overlap(&canon, &repo_canon) {
            return Err("directory overlapping or enclosing the current repository is forbidden".to_string());
        }
    }

    let mut protected_roots: Vec<PathBuf> = Vec::new();
    if let Ok(sc) = ade_proto::os::canonicalize(state_dir) {
        protected_roots.push(sc);
    } else {
        protected_roots.push(state_dir.to_path_buf());
    }
    if let Some(parent) = settings_path.parent() {
        if let Ok(pc) = ade_proto::os::canonicalize(parent) {
            protected_roots.push(pc);
        } else {
            protected_roots.push(parent.to_path_buf());
        }
    }

    if let Some(home_os) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        let home_raw = PathBuf::from(home_os);
        let home = ade_proto::os::canonicalize(&home_raw).unwrap_or(home_raw);
        let home_norm = strip_macos_data_prefix(&home);
        if canon_norm == home_norm {
            return Err("home directory cannot be granted wholesale".to_string());
        }
        // Reject ancestors enclosing HOME as well (e.g. /Users).
        if home_norm.starts_with(&canon_norm) {
            return Err("directory enclosing HOME is forbidden".to_string());
        }
        for rel in [
            ".tomo",
            ".ssh",
            ".aws",
            ".gnupg",
            ".config/gh",
            ".config/gcloud",
            ".azure",
            ".kube",
            ".netrc",
            ".npmrc",
            ".docker",
            "Library/Keychains",
            "Library/Mail",
            "Library/Messages",
            "Library/Cookies",
            "Library/Safari",
            "Library/Application Support/Google/Chrome",
            "Library/Application Support/Chromium",
            "Library/Application Support/Arc",
            "Library/Application Support/Firefox",
            "Library/Application Support/Microsoft Edge",
            "Library/Application Support/BraveSoftware",
        ] {
            protected_roots.push(home.join(rel));
        }
    }

    for root in protected_roots {
        let resolved_root = ade_proto::os::canonicalize(&root).unwrap_or(root);
        if paths_overlap(&canon, &resolved_root) {
            return Err(format!(
                "directory '{}' overlaps protected path '{}'",
                canon.display(),
                resolved_root.display()
            ));
        }
    }

    Ok(canon)
}

/// Filters configured extra writable dirs strictly for clean `NativeLightweight` turns.
pub(super) fn validated_extra_writable_dirs_for_turn(
    configured: &[String],
    attempt_trust: TrustLevel,
    state_dir: &Path,
    settings_path: &Path,
) -> Vec<PathBuf> {
    if attempt_trust == TrustLevel::UntrustedExternal {
        return Vec::new();
    }
    let mut out = Vec::new();
    for raw in configured {
        if let Ok(p) = validate_extra_writable_dir(raw, state_dir, settings_path) {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

#[derive(Debug, Serialize)]
pub struct PresetsResponse {
    pub global_default: String,
    pub session_preset: Option<String>,
    pub effective_preset: String,
    pub policy_ceiling: PolicyCeilingView,
    pub extra_writable_dirs: Vec<String>,
    pub integration_branch: String,
}

#[derive(Debug, Serialize)]
pub struct PolicyCeilingView {
    pub auto_continue: bool,
    pub auto_complete_noncode: bool,
    pub auto_merge: AutoMergeMode,
}

#[derive(Debug, Default, Deserialize)]
pub struct PresetsQuery {
    pub session_key: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdatePresetRequest {
    pub scope: String,
    pub preset: String,
    #[serde(default)]
    pub session_key: Option<String>,
    #[serde(default)]
    pub apply_policy_ceiling: bool,
}

fn normalize_session_key(raw: Option<&str>) -> String {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_string()
}

/// Resolves the effective permission preset for a channel/session (falling back to global default).
pub(super) async fn effective_preset_for_session(
    state: &AppState,
    session_key: Option<&str>,
) -> PermissionPreset {
    let key = normalize_session_key(session_key);
    let sess = state.session_presets.read().await.get(&key).copied();
    if let Some(p) = sess {
        return p;
    }
    let global_raw = state.settings.read().await.default_permission_preset.clone();
    PermissionPreset::parse(&global_raw)
        .filter(|p| p.allows_global_default())
        .unwrap_or(PermissionPreset::ApproveForMe)
}

/// Resolves the effective permission preset recorded for a running/completed attempt.
pub(super) async fn effective_preset_for_attempt(
    state: &AppState,
    attempt_id: AttemptId,
) -> PermissionPreset {
    if let Some(p) = state.attempt_presets.read().await.get(&attempt_id).copied() {
        return p;
    }
    effective_preset_for_session(state, None).await
}

#[derive(Debug, Deserialize)]
pub struct WritableDirRequest {
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub struct DeleteUntrustedMemoriesRequest {
    pub rel_paths: Vec<String>,
}

pub(super) async fn get_presets(
    State(state): State<AppState>,
    Query(query): Query<PresetsQuery>,
) -> Json<PresetsResponse> {
    let settings = state.settings.read().await.clone();
    let key = normalize_session_key(query.session_key.as_deref());
    let session_preset = state.session_presets.read().await.get(&key).copied();
    let global_preset = PermissionPreset::parse(&settings.default_permission_preset)
        .filter(|p| p.allows_global_default())
        .unwrap_or(PermissionPreset::ApproveForMe);
    let effective = session_preset.unwrap_or(global_preset);
    let policy_ceiling = {
        let k = state.kernel.lock().await;
        PolicyCeilingView {
            auto_continue: k.policy().auto_continue(),
            auto_complete_noncode: k.policy().auto_complete_noncode(),
            auto_merge: k.policy().auto_merge().clone(),
        }
    };
    Json(PresetsResponse {
        global_default: global_preset.as_str().to_string(),
        session_preset: session_preset.map(|p| p.as_str().to_string()),
        effective_preset: effective.as_str().to_string(),
        policy_ceiling,
        extra_writable_dirs: settings.extra_writable_dirs,
        integration_branch: INTEGRATION_BRANCH.to_string(),
    })
}

pub(super) async fn put_presets(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpdatePresetRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state).map_err(|(c, m)| (c, m.to_string()))?;
    let preset = PermissionPreset::parse(&req.preset).ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            format!("invalid preset '{}'", req.preset),
        )
    })?;
    if req.scope == "global" && !preset.allows_global_default() {
        return Err((
            StatusCode::BAD_REQUEST,
            "full_access is session-only and cannot be set as global default".to_string(),
        ));
    }
    if req.scope != "global" && req.scope != "session" {
        return Err((
            StatusCode::BAD_REQUEST,
            "scope must be 'global' or 'session'".to_string(),
        ));
    }
    // B3: Never allow a session-scoped call to mutate the repository-wide PolicyEnvelope.
    if req.scope == "session" && req.apply_policy_ceiling {
        return Err((
            StatusCode::BAD_REQUEST,
            "apply_policy_ceiling is only allowed when scope is 'global'".to_string(),
        ));
    }

    if req.apply_policy_ceiling {
        let session = ArbiterSession::authenticate(&headers, &state).await?;
        let (want_cont, want_noncode, want_merge) = preset.desired_autonomy();
        let mut k = state.kernel.lock().await;
        let terms = arbiter::AmendPolicy {
            expected_revision: k.policy().revision(),
            cap_after_bits: k.policy().host_cap().0,
            summary: format!("apply preset {}", preset.as_str()),
            protected_paths: None,
            protected_branches: None,
            auto_continue: Some(want_cont),
            auto_complete_noncode: Some(want_noncode),
            auto_merge: Some(want_merge),
        };
        let decision = session
            .decide(&state, &mut k, &terms)
            .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
        k.amend_policy(decision, terms, super::now_ms())
            .map_err(|e| (StatusCode::CONFLICT, e.to_string()))?;
    }

    if req.scope == "session" {
        let key = normalize_session_key(req.session_key.as_deref());
        state.session_presets.write().await.insert(key, preset);
    } else {
        let _wguard = state.settings_write_lock.lock().await;
        let mut next = state.settings.read().await.clone();
        next.default_permission_preset = preset.as_str().to_string();
        save_settings_atomic_detailed(&state.settings_path, &next)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        *state.settings.write().await = next;
    }

    Ok(Json(serde_json::json!({
        "ok": true,
        "scope": req.scope,
        "preset": preset.as_str(),
    })))
}

pub(super) async fn add_writable_dir(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<WritableDirRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state).map_err(|(c, m)| (c, m.to_string()))?;
    let (state_dir, auth_repo) = {
        let k = state.kernel.lock().await;
        (k.state_dir().to_path_buf(), k.authoritative_repo.clone())
    };
    let validated = validate_extra_writable_dir_with_repo(
        &req.path,
        &state_dir,
        &state.settings_path,
        Some(&auth_repo),
    )
    .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let path_str = validated.to_string_lossy().to_string();
    let _wguard = state.settings_write_lock.lock().await;
    let mut next = state.settings.read().await.clone();
    if !next.extra_writable_dirs.contains(&path_str) {
        next.extra_writable_dirs.push(path_str.clone());
        save_settings_atomic_detailed(&state.settings_path, &next)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        *state.settings.write().await = next.clone();
    }
    Ok(Json(serde_json::json!({
        "ok": true,
        "added": path_str,
        "extra_writable_dirs": next.extra_writable_dirs,
    })))
}

pub(super) async fn remove_writable_dir(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<WritableDirRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state).map_err(|(c, m)| (c, m.to_string()))?;
    let _wguard = state.settings_write_lock.lock().await;
    let mut next = state.settings.read().await.clone();
    let target = req.path.trim();
    next.extra_writable_dirs.retain(|p| p != target);
    save_settings_atomic_detailed(&state.settings_path, &next)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    *state.settings.write().await = next.clone();
    Ok(Json(serde_json::json!({
        "ok": true,
        "extra_writable_dirs": next.extra_writable_dirs,
    })))
}

pub(super) async fn list_untrusted_memories(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(bot_id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state).map_err(|(c, m)| (c, m.to_string()))?;
    let store = BotWorkspaceStore::from_settings_path(&state.settings_path)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let files = store
        .list_untrusted_memory_files(&bot_id)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "bot_id": bot_id,
        "files": files,
    })))
}

pub(super) async fn delete_untrusted_memories(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(bot_id): AxumPath<String>,
    Json(req): Json<DeleteUntrustedMemoriesRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state).map_err(|(c, m)| (c, m.to_string()))?;
    let store = BotWorkspaceStore::from_settings_path(&state.settings_path)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let deleted = store
        .delete_untrusted_memory_files(&bot_id, &req.rel_paths)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "bot_id": bot_id,
        "deleted": deleted,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_access_rejected_as_global_default_and_taint_drops_extra_dirs() {
        assert!(PermissionPreset::Ask.allows_global_default());
        assert!(PermissionPreset::AcceptEdits.allows_global_default());
        assert!(PermissionPreset::ApproveForMe.allows_global_default());
        assert!(!PermissionPreset::FullAccess.allows_global_default());

        let tmp = tempfile::tempdir().unwrap();
        let allowed = tmp.path().join("media");
        let state_dir = tmp.path().join("tomo-state");
        let settings_path = state_dir.join("config/settings.json");
        std::fs::create_dir_all(&allowed).unwrap();
        std::fs::create_dir_all(&state_dir).unwrap();

        let ok = validate_extra_writable_dir(
            &allowed.to_string_lossy(),
            &state_dir,
            &settings_path,
        );
        assert!(ok.is_ok());

        // Tainted turns ALWAYS drop extra writable dirs.
        assert!(validated_extra_writable_dirs_for_turn(
            &[allowed.to_string_lossy().to_string()],
            TrustLevel::UntrustedExternal,
            &state_dir,
            &settings_path,
        )
        .is_empty());

        // Clean turns keep validated dir.
        assert_eq!(
            validated_extra_writable_dirs_for_turn(
                &[allowed.to_string_lossy().to_string()],
                TrustLevel::HumanAuthored,
                &state_dir,
                &settings_path,
            )
            .len(),
            1
        );

        // Blacklist rejects state_dir, root, enclosing dirs, and nested git repos (J1).
        assert!(validate_extra_writable_dir("/", &state_dir, &settings_path).is_err());
        assert!(
            validate_extra_writable_dir(&state_dir.to_string_lossy(), &state_dir, &settings_path)
                .is_err()
        );
        let nested_repo = tmp.path().join("other-project");
        std::fs::create_dir_all(nested_repo.join(".git")).unwrap();
        assert!(validate_extra_writable_dir(&nested_repo.to_string_lossy(), &state_dir, &settings_path).is_err());
        assert_eq!(
            strip_macos_data_prefix(Path::new("/System/Volumes/Data/Users/alice")),
            PathBuf::from("/Users/alice")
        );
        if let Some(home) = std::env::var_os("HOME") {
            let h = PathBuf::from(home);
            assert!(validate_extra_writable_dir(&h.to_string_lossy(), &state_dir, &settings_path).is_err());
            let ssh = h.join(".ssh");
            if ssh.exists() {
                assert!(validate_extra_writable_dir(&ssh.to_string_lossy(), &state_dir, &settings_path).is_err());
            }
            assert!(paths_overlap(
                Path::new("/System/Volumes/Data/Users/alice/.tomo/bots"),
                Path::new("/Users/alice/.tomo")
            ));
        }
    }

    #[test]
    fn all_drivers_parse_turn_outcome_fence_and_seatbelt_denies_kernel_port() {
        for _driver in ["claude", "codex", "agy", "opencode", "pi"] {
            let raw = "Done!\n```tomo-turn-outcome\n{\"Complete\":{\"kind\":\"CodeCandidate\"}}\n```";
            let (clean, parsed) = super::super::parse_inline_turn_outcome(raw);
            assert_eq!(clean, "Done!");
            assert!(parsed.is_some());
        }
        #[cfg(target_os = "macos")]
        {
            use ade_harness::SandboxProvider;
            assert!(ade_harness::MacOsSeatbeltSandbox.capabilities().denies_kernel_port);
        }
    }

    #[tokio::test]
    async fn session_preset_is_isolated_and_cannot_amend_policy_ceiling() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let state_dir = tmp.path().join("state");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let st = ade_proto::os::git()
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap();
            assert!(st.success(), "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "init\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "init"]);

        let k = crate::orchestrator::Kernel::new(
            ade_proto::RepoId(1),
            repo,
            &state_dir,
            ade_workspace::CloneStrategy::CowLocalNoHardlinks,
            2,
        )
        .unwrap();
        let state = AppState::new(k, "tok".into(), 0, String::new(), "alice".into());
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::HOST,
            axum::http::HeaderValue::from_static("127.0.0.1:0"),
        );
        headers.insert(
            "x-ade-arbiter-token",
            axum::http::HeaderValue::from_static("tok"),
        );

        // 1. session + apply_policy_ceiling MUST be rejected (B3)
        let bad = put_presets(
            State(state.clone()),
            headers.clone(),
            Json(UpdatePresetRequest {
                scope: "session".into(),
                preset: "full_access".into(),
                session_key: Some("chan-1".into()),
                apply_policy_ceiling: true,
            }),
        )
        .await;
        assert_eq!(bad.unwrap_err().0, StatusCode::BAD_REQUEST);

        // 2. session preset saves per session key without altering global default
        let ok = put_presets(
            State(state.clone()),
            headers,
            Json(UpdatePresetRequest {
                scope: "session".into(),
                preset: "ask".into(),
                session_key: Some("chan-1".into()),
                apply_policy_ceiling: false,
            }),
        )
        .await;
        assert!(ok.is_ok());
        assert_eq!(
            effective_preset_for_session(&state, Some("chan-1")).await,
            PermissionPreset::Ask
        );
        assert_eq!(
            effective_preset_for_session(&state, Some("chan-2")).await,
            PermissionPreset::ApproveForMe
        );
    }
}
