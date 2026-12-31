use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use ade_proto::{GitOpClass, TargetRef};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::git_safe::{git_stdout, WorkspaceError};

/// Externalized per-repository state and workspace directory layout under `~/.tomo`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceLayout {
    pub repo_slug: String,
    pub canonical_repo: PathBuf,
    pub state_dir: PathBuf,
    pub wal_path: PathBuf,
    pub private_integration_dir: PathBuf,
    pub workspaces_dir: PathBuf,
}

impl WorkspaceLayout {
    /// Resolve externalized state, WAL, private-integration, and workspace paths for `repo_path`.
    /// Never writes inside `repo_path`.
    pub fn resolve(
        repo_path: &Path,
        tomo_home_override: Option<&Path>,
        state_dir_override: Option<&Path>,
        workspaces_dir_override: Option<&Path>,
    ) -> Result<Self, WorkspaceError> {
        let tomo_home_env = std::env::var_os("TOMO_HOME");
        let ade_home_env = std::env::var_os("ADE_HOME");
        let home_env = std::env::var_os("HOME");
        Self::resolve_with_env(
            repo_path,
            tomo_home_override,
            state_dir_override,
            workspaces_dir_override,
            tomo_home_env.as_deref(),
            ade_home_env.as_deref(),
            home_env.as_deref(),
        )
    }

    fn resolve_with_env(
        repo_path: &Path,
        tomo_home_override: Option<&Path>,
        state_dir_override: Option<&Path>,
        workspaces_dir_override: Option<&Path>,
        tomo_home_env: Option<&OsStr>,
        ade_home_env: Option<&OsStr>,
        home_env: Option<&OsStr>,
    ) -> Result<Self, WorkspaceError> {
        let canonical_repo = ade_proto::os::canonicalize(repo_path)?;
        let repo_slug = compute_repo_slug(&canonical_repo);

        let resolve_base = || -> Result<PathBuf, WorkspaceError> {
            if let Some(p) = tomo_home_override {
                return Ok(p.to_path_buf());
            }
            if let Some(p) = non_empty_path(tomo_home_env) {
                return Ok(p);
            }
            if let Some(p) = non_empty_path(ade_home_env) {
                return Ok(p);
            }
            if let Some(home) = non_empty_path(home_env) {
                return Ok(home.join(".tomo"));
            }
            Err(WorkspaceError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "HOME environment variable is not set",
            )))
        };

        let state_dir = match state_dir_override {
            Some(p) => p.to_path_buf(),
            None => resolve_base()?.join("state").join(&repo_slug),
        };
        let workspaces_dir = match workspaces_dir_override {
            Some(p) => p.to_path_buf(),
            None => resolve_base()?.join("workspaces").join(&repo_slug),
        };

        let state_dir_real = resolve_canonical_including_nonexistent(&state_dir)?;
        let workspaces_dir_real = resolve_canonical_including_nonexistent(&workspaces_dir)?;

        if paths_overlap(&state_dir_real, &canonical_repo) {
            return Err(WorkspaceError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "state_dir ({}) must not overlap target repository ({})",
                    state_dir_real.display(),
                    canonical_repo.display()
                ),
            )));
        }
        if paths_overlap(&workspaces_dir_real, &canonical_repo) {
            return Err(WorkspaceError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "workspaces_dir ({}) must not overlap target repository ({})",
                    workspaces_dir_real.display(),
                    canonical_repo.display()
                ),
            )));
        }
        if paths_overlap(&state_dir_real, &workspaces_dir_real) {
            return Err(WorkspaceError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "state_dir ({}) and workspaces_dir ({}) must not overlap",
                    state_dir_real.display(),
                    workspaces_dir_real.display()
                ),
            )));
        }

        let has_parent_dir = |p: &Path| {
            p.components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        };
        let final_state_dir = if state_dir.is_absolute() && !has_parent_dir(&state_dir) {
            state_dir
        } else {
            state_dir_real
        };
        let final_workspaces_dir =
            if workspaces_dir.is_absolute() && !has_parent_dir(&workspaces_dir) {
                workspaces_dir
            } else {
                workspaces_dir_real
            };
        let wal_path = final_state_dir.join("tomo-kernel.db");
        let private_integration_dir = final_state_dir.join("private-integration");

        Ok(Self {
            repo_slug,
            canonical_repo,
            state_dir: final_state_dir,
            wal_path,
            private_integration_dir,
            workspaces_dir: final_workspaces_dir,
        })
    }
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Resolves symlinks on existing prefixes while lexically normalizing `.` and `..` across
/// ALL components (including `..` appearing after nonexistent directories — F-05),
/// refusing any `..` that escapes above root.
fn resolve_canonical_including_nonexistent(path: &Path) -> Result<PathBuf, WorkspaceError> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for comp in abs.components() {
        match comp {
            std::path::Component::Prefix(p) => normalized.push(p.as_os_str()),
            std::path::Component::RootDir => normalized.push(comp.as_os_str()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if normalized.exists() {
                    normalized = ade_proto::os::canonicalize(&normalized)?;
                }
                if !normalized.pop() {
                    return Err(WorkspaceError::UnsafeArchivePath(
                        path.to_string_lossy().to_string(),
                    ));
                }
            }
            std::path::Component::Normal(seg) => {
                normalized.push(seg);
                if normalized.exists() {
                    normalized = ade_proto::os::canonicalize(&normalized)?;
                }
            }
        }
    }
    Ok(normalized)
}

/// Detect the repository's default symbolic `HEAD` target ref, falling back to `refs/heads/main`.
pub fn detect_default_target_ref(repo_path: &Path) -> Result<TargetRef, WorkspaceError> {
    match git_stdout(repo_path, GitOpClass::ReadOnly, &["symbolic-ref", "HEAD"]) {
        Ok(sym) if !sym.is_empty() => Ok(TargetRef(sym)),
        Ok(_) | Err(WorkspaceError::GitFailed { .. }) => {
            Ok(TargetRef("refs/heads/main".to_string()))
        }
        Err(e) => Err(e),
    }
}

/// Default branch used for branch protection: what the remote declares, else the checked-out
/// branch. Checking out a feature branch in a cloned repository does not change it.
pub fn detect_protected_default_branch(repo_path: &Path) -> Result<TargetRef, WorkspaceError> {
    let origin = ["symbolic-ref", "-q", "refs/remotes/origin/HEAD"];
    match git_stdout(repo_path, GitOpClass::ReadOnly, &origin) {
        Ok(sym) => match sym.strip_prefix("refs/remotes/origin/") {
            Some(branch) => Ok(TargetRef(format!("refs/heads/{branch}"))),
            None => detect_default_target_ref(repo_path),
        },
        Err(WorkspaceError::GitFailed { .. }) => detect_default_target_ref(repo_path),
        Err(e) => Err(e),
    }
}

fn non_empty_path(val: Option<&OsStr>) -> Option<PathBuf> {
    val.filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn compute_repo_slug(canonical_repo: &Path) -> String {
    let raw_name = canonical_repo
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("repo");
    let sanitized = sanitize_basename(raw_name);
    let mut hasher = Sha256::new();
    hasher.update(canonical_repo.to_string_lossy().as_bytes());
    let digest_hex = hex::encode(hasher.finalize());
    format!("{sanitized}-{}", &digest_hex[..12])
}

fn sanitize_basename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches(|c| c == '-' || c == '_');
    if trimmed.is_empty() {
        "repo".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    // The paths of this test are absolute on Unix only.
    #[cfg(unix)]
    #[test]
    fn slug_sanitization_and_env_precedence() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("My.App Repo!");
        std::fs::create_dir_all(&repo).unwrap();

        let l1 = WorkspaceLayout::resolve_with_env(
            &repo,
            Some(Path::new("/override/tomo")),
            None,
            None,
            Some(OsStr::new("/env/tomo")),
            Some(OsStr::new("/env/ade")),
            Some(OsStr::new("/home/u")),
        )
        .unwrap();
        assert!(l1.repo_slug.starts_with("my-app-repo-"));
        assert_eq!(l1.repo_slug.len(), "my-app-repo-".len() + 12);
        assert!(l1.state_dir.starts_with("/override/tomo/state"));

        let l2 = WorkspaceLayout::resolve_with_env(
            &repo,
            None,
            None,
            None,
            Some(OsStr::new("/env/tomo")),
            Some(OsStr::new("/env/ade")),
            Some(OsStr::new("/home/u")),
        )
        .unwrap();
        assert!(l2.state_dir.starts_with("/env/tomo/state"));

        let l3 = WorkspaceLayout::resolve_with_env(
            &repo,
            None,
            None,
            None,
            Some(OsStr::new("")),
            Some(OsStr::new("/env/ade")),
            Some(OsStr::new("/home/u")),
        )
        .unwrap();
        assert!(l3.state_dir.starts_with("/env/ade/state"));

        let l4 = WorkspaceLayout::resolve_with_env(
            &repo,
            None,
            None,
            None,
            None,
            Some(OsStr::new("")),
            Some(OsStr::new("/home/u")),
        )
        .unwrap();
        assert!(l4.state_dir.starts_with("/home/u/.tomo/state"));
        assert_eq!(sanitize_basename("..."), "repo");
    }
}
