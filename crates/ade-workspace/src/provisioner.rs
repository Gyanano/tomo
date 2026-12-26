use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ade_proto::WorkspaceId;
use serde::{Deserialize, Serialize};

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
