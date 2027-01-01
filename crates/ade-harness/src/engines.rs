//! Engines that speak the Agent Client Protocol. They all share one driver, so a new one is a line
//! in `engines.json`, which the web app reads too.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct AcpEngine {
    pub id: String,
    pub name: String,
    /// Names of its program. The first one found is used.
    pub bins: Vec<String>,
    /// What makes it speak the protocol.
    pub args: Vec<String>,
    /// Names of its folders in the home folder. It keeps its sign-in and its sessions there.
    pub folders: Vec<String>,
    /// Command with which the user signs in.
    pub login: String,
    /// Ways to sign in that need no browser, best first.
    #[serde(default)]
    pub auth: Vec<String>,
}

pub fn acp_engines() -> &'static [AcpEngine] {
    static ALL: OnceLock<Vec<AcpEngine>> = OnceLock::new();
    ALL.get_or_init(|| serde_json::from_str(include_str!("../engines.json")).expect("engines.json is checked by a test"))
}

pub fn acp_engine(driver: &str) -> Option<&'static AcpEngine> {
    acp_engines().iter().find(|e| e.id == driver)
}

/// Whether TOMO can hand MCP servers, such as its own tools, to an engine in its main chat.
pub fn takes_mcp_servers(driver: &str) -> bool {
    matches!(driver, "claude" | "codex" | "dsh") || acp_engine(driver).is_some()
}

impl AcpEngine {
    /// Places where it may keep things. Most of them do not exist.
    pub(crate) fn homes(&self, home: &Path) -> Vec<PathBuf> {
        let places = |name: &String| {
            let mut all = vec![format!(".{name}"), format!(".config/{name}"), format!(".cache/{name}")];
            all.extend([format!(".local/share/{name}"), format!(".local/state/{name}")]);
            if cfg!(target_os = "macos") {
                all.extend([format!("Library/Application Support/{name}"), format!("Library/Caches/{name}")]);
            }
            all
        };
        self.folders.iter().flat_map(places).map(|p| home.join(p)).collect()
    }

    /// Name of its main folder, as the other engines give theirs.
    pub(crate) fn dot_folder(&self) -> String {
        format!(".{}", self.folders[0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_line_is_complete_and_names_are_used_once() {
        let mut ids: BTreeSet<&str> = ["claude", "codex", "agy", "opencode", "pi", "dsh", "gemini", "cursor", "mock", "compare", "auto"].into();
        let mut folders = BTreeSet::new();
        for e in acp_engines() {
            assert!(ids.insert(&e.id), "{}", e.id);
            assert!(e.id.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{}", e.id);
            assert!(!e.bins.is_empty() && !e.name.is_empty() && !e.login.is_empty(), "{}", e.id);
            for f in &e.folders {
                assert!(!f.is_empty() && !f.contains(['/', '\\', '.']), "{f}");
                assert!(folders.insert(f), "{f}");
            }
        }
        assert!(acp_engine("claude").is_none() && takes_mcp_servers("omp") && !takes_mcp_servers("agy"));
    }
}
