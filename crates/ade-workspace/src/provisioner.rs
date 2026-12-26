use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ade_proto::WorkspaceId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::git_safe::WorkspaceError;

/// Isolated GIT_DIR clone strategy (`docs/ade-spec.md` v2.0 §3 Domain 2, §6.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CloneStrategy {
    /// Preferred on APFS / btrfs / xfs: independent objects with CoW reflink speed.
    CowLocalNoHardlinks,
    /// Fallback on non-CoW / large repos: read-only alternates (disables main repo auto-gc).
    ReadOnlyAlternates,
}

/// Output of externalized `WorkspaceProvisioner` (P1 anchor).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvisionReceipt {
    pub env_vars: BTreeMap<String, String>,
    pub port_range: Option<(u16, u16)>,
    pub compose_project: Option<String>,
    pub socket_dir: Option<PathBuf>,
    pub cache_mounts: Vec<PathBuf>,
}

/// Externalized workspace environment provisioning anchor (no package manager logic in kernel).
pub trait WorkspaceProvisioner: Send + Sync {
    fn provision(
        &self,
        workspace_id: WorkspaceId,
        workspace_path: &Path,
    ) -> Result<ProvisionReceipt, WorkspaceError>;
}

#[derive(Default)]
pub struct DefaultLocalProvisioner;

impl WorkspaceProvisioner for DefaultLocalProvisioner {
    fn provision(
        &self,
        workspace_id: WorkspaceId,
        _workspace_path: &Path,
    ) -> Result<ProvisionReceipt, WorkspaceError> {
        let mut env_vars = BTreeMap::new();
        env_vars.insert("ADE_WORKSPACE_ID".to_string(), workspace_id.0.to_string());
        Ok(ProvisionReceipt {
            env_vars,
            port_range: None,
            compose_project: Some(format!("ade-ws-{}", workspace_id.0)),
            socket_dir: None,
            cache_mounts: Vec::new(),
        })
    }
}

/// Provisioner assigning disjoint port ranges, isolated compose project names,
/// and short Unix socket directories per workspace (never sharing writable Cargo `target/`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsolatedPortComposeProvisioner {
    pub repo_slug: String,
    pub base_port: u16,
}

impl IsolatedPortComposeProvisioner {
    pub fn new(repo_slug: impl Into<String>, base_port: u16) -> Self {
        Self {
            repo_slug: repo_slug.into(),
            base_port,
        }
    }
}

impl WorkspaceProvisioner for IsolatedPortComposeProvisioner {
    fn provision(
        &self,
        workspace_id: WorkspaceId,
        _workspace_path: &Path,
    ) -> Result<ProvisionReceipt, WorkspaceError> {
        let ws_u16 = u16::try_from(workspace_id.0).map_err(|_| {
            WorkspaceError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "workspace_id exceeds u16 port range capacity",
            ))
        })?;
        let start = ws_u16
            .checked_mul(10)
            .and_then(|offset| self.base_port.checked_add(offset))
            .ok_or_else(|| {
                WorkspaceError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "workspace port range overflow",
                ))
            })?;
        let end = start.checked_add(9).ok_or_else(|| {
            WorkspaceError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "workspace port range end overflow",
            ))
        })?;

        let compose_project = format!("tomo-{}-ws-{}", self.repo_slug, workspace_id.0);
        let mut h = Sha256::new();
        h.update(self.repo_slug.as_bytes());
        let repo_hash = hex::encode(h.finalize());
        let socket_dir_str = format!("/tmp/tomo-s-{}-{}", &repo_hash[..6], workspace_id.0);
        let socket_dir = PathBuf::from(&socket_dir_str);

        let mut env_vars = BTreeMap::new();
        env_vars.insert("TOMO_WORKSPACE_ID".to_string(), workspace_id.0.to_string());
        env_vars.insert("TOMO_PORT_START".to_string(), start.to_string());
        env_vars.insert("TOMO_PORT_END".to_string(), end.to_string());
        env_vars.insert("COMPOSE_PROJECT_NAME".to_string(), compose_project.clone());
        env_vars.insert("TOMO_SOCKET_DIR".to_string(), socket_dir_str);

        Ok(ProvisionReceipt {
            env_vars,
            port_range: Some((start, end)),
            compose_project: Some(compose_project),
            socket_dir: Some(socket_dir),
            cache_mounts: Vec::new(),
        })
    }
}
