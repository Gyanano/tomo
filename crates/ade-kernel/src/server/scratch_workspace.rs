//! Date-based managed scratch workspaces (`~/TOMO/workspaces/YYYY-MM-DD/<slug>`) for tasks
//! without an existing Git project. Uses non-protected branch `work` and stays inside v2.2's
//! `WorkspaceKind::Git` contract.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ade_proto::GitOpClass;
use ade_workspace::run_safe_git;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};

use super::{verify_arbiter_request, AppState};

#[derive(Debug, Deserialize)]
pub struct CreateScratchWorkspaceRequest {
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Serialize)]
pub struct ScratchWorkspaceResponse {
    pub ok: bool,
    pub repo_path: String,
    pub branch: String,
    pub date_dir: String,
    pub slug: String,
}

fn utc_date_yyyymmdd() -> String {
    // Howard Hinnant's civil_from_days (zero external chrono dependency).
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
}

fn sanitize_slug(title: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in title.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() && (ch.is_whitespace() || ch == '-' || ch == '_') {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 40 {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "task".to_string()
    } else {
        trimmed
    }
}

pub fn default_scratch_root() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "HOME environment variable is not set".to_string())?;
    Ok(home.join("TOMO").join("workspaces"))
}

/// Creates `base_root/YYYY-MM-DD/<slug>` (with numeric suffix on collision), runs `git init -b work`
/// and an empty initial commit, and returns `(path, "refs/heads/work", date_dir, slug)`.
pub fn create_managed_scratch_workspace(
    title: &str,
    base_root: Option<&Path>,
) -> Result<(PathBuf, String, String, String), String> {
    let root = match base_root {
        Some(p) => p.to_path_buf(),
        None => default_scratch_root()?,
    };
    let date_dir = utc_date_yyyymmdd();
    let base_slug = sanitize_slug(title);
    let day_path = root.join(&date_dir);
    std::fs::create_dir_all(&day_path)
        .map_err(|e| format!("failed to create '{}': {e}", day_path.display()))?;

    let mut slug = base_slug.clone();
    let mut target = day_path.join(&slug);
    let mut suffix = 2u32;
    loop {
        match std::fs::create_dir(&target) {
            Ok(()) => break,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                slug = format!("{base_slug}-{suffix}");
                target = day_path.join(&slug);
                suffix += 1;
                if suffix > 1000 {
                    return Err("too many scratch workspaces with the same name today".to_string());
                }
            }
            Err(e) => {
                return Err(format!("failed to create '{}': {e}", target.display()));
            }
        }
    }
    run_safe_git(&target, GitOpClass::WorktreeLocal, &["init", "-b", "work"])
        .map_err(|e| format!("git init failed: {e}"))?;
    run_safe_git(
        &target,
        GitOpClass::WorktreeLocal,
        &[
            "-c",
            "user.name=TOMO",
            "-c",
            "user.email=tomo@local",
            "commit",
            "--allow-empty",
            "-m",
            "init",
        ],
    )
    .map_err(|e| format!("initial commit failed: {e}"))?;
    let canon = ade_proto::os::canonicalize(&target).unwrap_or(target);
    Ok((canon, "refs/heads/work".to_string(), date_dir, slug))
}

pub(super) async fn create_scratch_workspace_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateScratchWorkspaceRequest>,
) -> Result<Json<ScratchWorkspaceResponse>, (StatusCode, String)> {
    verify_arbiter_request(&headers, &state).map_err(|(c, m)| (c, m.to_string()))?;
    let (path, branch, date_dir, slug) = create_managed_scratch_workspace(&req.title, None)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(ScratchWorkspaceResponse {
        ok: true,
        repo_path: path.to_string_lossy().to_string(),
        branch,
        date_dir,
        slug,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_unique_date_based_work_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let (p1, b1, d1, s1) = create_managed_scratch_workspace("Video Edit Draft", Some(tmp.path())).unwrap();
        assert_eq!(b1, "refs/heads/work");
        assert_eq!(s1, "video-edit-draft");
        assert!(d1.len() == 10 && d1.contains('-'));
        assert!(p1.join(".git").is_dir());

        let (p2, _b2, d2, s2) = create_managed_scratch_workspace("Video Edit Draft", Some(tmp.path())).unwrap();
        assert_eq!(d1, d2);
        assert_eq!(s2, "video-edit-draft-2");
        assert_ne!(p1, p2);
    }
}
