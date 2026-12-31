//! Detects verification recipes a human can pick for a repository from its build manifests.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use ade_proto::GitOpClass;
use ade_workspace::git_stdout;
use serde::{Deserialize, Serialize};

use crate::settings::validate_verify_program;

const MAX_MANIFEST_BYTES: usize = 256 * 1024;
const MAX_SCRIPT_PRESETS_PER_PACKAGE: usize = 8;

const ROOT_CARGO: &str = "Cargo.toml";
const KERNEL_CARGO: &str = "crates/ade-kernel/Cargo.toml";
const ROOT_PACKAGE: &str = "package.json";
const WEB_PACKAGE: &str = "web/package.json";
const LOCKFILES: &[(&str, &str)] = &[
    ("pnpm-lock.yaml", "pnpm"),
    ("yarn.lock", "yarn"),
    ("bun.lock", "bun"),
    ("bun.lockb", "bun"),
];

/// Script names that check a candidate, matched exactly or as a `name:` prefix.
const VERIFY_SCRIPT_NAMES: &[&str] =
    &["test", "typecheck", "type-check", "check", "lint", "build"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerifyRecipePreset {
    pub id: String,
    pub label: String,
    pub program: String,
    pub args: Vec<String>,
}

impl VerifyRecipePreset {
    /// Returns `None` when `program` fails the verification program policy (F-01).
    fn new(id: impl Into<String>, program: &str, args: &[&str]) -> Option<Self> {
        validate_verify_program(program).ok()?;
        Some(Self {
            id: id.into(),
            label: std::iter::once(program)
                .chain(args.iter().copied())
                .collect::<Vec<_>>()
                .join(" "),
            program: program.to_string(),
            args: args.iter().map(|a| (*a).to_string()).collect(),
        })
    }
}

/// Where manifests are read from. The target branch is preferred because a candidate is verified
/// against it; uncommitted files in the working tree would not exist in the frozen tree.
enum ManifestSource<'a> {
    TargetRef {
        repo: &'a Path,
        target_ref: &'a str,
        present: BTreeSet<String>,
    },
    WorkingTree(&'a Path),
}

impl<'a> ManifestSource<'a> {
    fn from_target_ref(repo: &'a Path, target_ref: &'a str) -> Option<Self> {
        if target_ref.is_empty() || target_ref.starts_with('-') {
            return None;
        }
        let mut args = vec![
            "ls-tree".to_string(),
            "--name-only".to_string(),
            "--full-tree".to_string(),
            target_ref.to_string(),
            "--".to_string(),
        ];
        args.extend(
            [
                ROOT_CARGO,
                KERNEL_CARGO,
                ROOT_PACKAGE,
                WEB_PACKAGE,
                "web/node_modules",
                "go.mod",
                "pyproject.toml",
                "pytest.ini",
            ]
            .map(str::to_string),
        );
        for (lock, _) in LOCKFILES {
            args.push((*lock).to_string());
            args.push(format!("web/{lock}"));
        }
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let listing = git_stdout(repo, GitOpClass::ReadOnly, &arg_refs).ok()?;
        Some(Self::TargetRef {
            repo,
            target_ref,
            present: listing.lines().map(str::to_string).collect(),
        })
    }

    fn exists(&self, rel: &str) -> bool {
        match self {
            Self::TargetRef { present, .. } => present.contains(rel),
            Self::WorkingTree(root) => root.join(rel).is_file(),
        }
    }

    fn exists_dir(&self, rel: &str) -> bool {
        match self {
            Self::TargetRef { present, .. } => present.contains(rel),
            Self::WorkingTree(root) => root.join(rel).is_dir(),
        }
    }

    fn read_text(&self, rel: &str) -> Option<String> {
        let text = match self {
            Self::TargetRef {
                repo, target_ref, ..
            } => {
                let spec = format!("{target_ref}:{rel}");
                git_stdout(repo, GitOpClass::ReadOnly, &["cat-file", "blob", &spec]).ok()?
            }
            Self::WorkingTree(root) => {
                if !root.join(rel).is_file() {
                    return None;
                }
                let mut buf = String::new();
                std::fs::File::open(root.join(rel))
                    .ok()?
                    .take(MAX_MANIFEST_BYTES as u64 + 1)
                    .read_to_string(&mut buf)
                    .ok()?;
                buf
            }
        };
        if text.len() > MAX_MANIFEST_BYTES {
            return None;
        }
        Some(text)
    }

    fn read_json(&self, rel: &str) -> Option<serde_json::Value> {
        if !self.exists(rel) {
            return None;
        }
        let text = self.read_text(rel)?;
        serde_json::from_str(&text).ok()
    }

    fn package_manager(&self, dir_prefix: &str) -> &'static str {
        LOCKFILES
            .iter()
            .find(|(lock, _)| self.exists(&format!("{dir_prefix}{lock}")))
            .map_or("npm", |(_, pm)| *pm)
    }
}

/// Rejects placeholder scripts that always succeed or never check anything.
fn is_noop_script(body: &str) -> bool {
    let lower = body.trim().to_ascii_lowercase();
    lower.is_empty()
        || lower.contains("no test specified")
        || matches!(lower.as_str(), "true" | ":" | "exit 0")
        || (lower.starts_with("echo ") && !lower.contains("&&") && !lower.contains(';'))
}

fn is_verify_script(name: &str) -> bool {
    let known = VERIFY_SCRIPT_NAMES
        .iter()
        .any(|k| name == *k || name.strip_prefix(k).is_some_and(|rest| rest.starts_with(':')));
    known
        && !name.contains("watch")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.'))
}

/// Verification scripts of one `package.json`, ordered by [`VERIFY_SCRIPT_NAMES`].
fn verify_scripts(pkg: &serde_json::Value) -> Vec<String> {
    let Some(scripts) = pkg.get("scripts").and_then(|s| s.as_object()) else {
        return Vec::new();
    };
    let rank = |name: &str| {
        VERIFY_SCRIPT_NAMES
            .iter()
            .position(|k| name.starts_with(k))
            .unwrap_or(usize::MAX)
    };
    let mut names: Vec<String> = scripts
        .iter()
        .filter(|(name, body)| {
            is_verify_script(name) && body.as_str().is_some_and(|b| !is_noop_script(b))
        })
        .map(|(name, _)| name.clone())
        .collect();
    names.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
    names.truncate(MAX_SCRIPT_PRESETS_PER_PACKAGE);
    names
}

fn root_script_preset(
    pm: &str,
    script: &str,
    pkg: &serde_json::Value,
) -> Option<VerifyRecipePreset> {
    let id = format!("root-{script}");
    let body = pkg
        .pointer("/scripts")
        .and_then(|s| s.get(script))
        .and_then(|b| b.as_str())
        .map(str::trim);
    match script {
        "test" if body == Some("node --test") => VerifyRecipePreset::new(id, "node", &["--test"]),
        "test" => VerifyRecipePreset::new(id, pm, &["test"]),
        _ => VerifyRecipePreset::new(id, pm, &["run", script]),
    }
}

fn web_script_preset(pm: &str, script: &str) -> Option<VerifyRecipePreset> {
    let id = format!("web-{script}");
    match pm {
        "pnpm" => VerifyRecipePreset::new(id, pm, &["--dir", "web", "run", script]),
        "yarn" => VerifyRecipePreset::new(id, pm, &["--cwd", "web", "run", script]),
        "bun" => VerifyRecipePreset::new(id, pm, &["run", "--cwd", "web", script]),
        _ => VerifyRecipePreset::new(id, pm, &["--prefix", "web", "run", script]),
    }
}

fn presets_from(source: &ManifestSource<'_>) -> Vec<VerifyRecipePreset> {
    let mut out = Vec::new();
    if source.exists(ROOT_CARGO) {
        out.extend(VerifyRecipePreset::new("cargo-test", "cargo", &["test"]));
        out.extend(VerifyRecipePreset::new("cargo-check", "cargo", &["check"]));
        if source.exists(KERNEL_CARGO) {
            out.extend(VerifyRecipePreset::new(
                "cargo-test-ade-kernel",
                "cargo",
                &["test", "-p", "ade-kernel", "--all-features"],
            ));
        }
    }
    if let Some(pkg) = source.read_json(WEB_PACKAGE) {
        let pm = source.package_manager("web/");
        out.extend(
            verify_scripts(&pkg)
                .iter()
                .filter_map(|s| web_script_preset(pm, s)),
        );
    }
    if let Some(pkg) = source.read_json(ROOT_PACKAGE) {
        let pm = source.package_manager("");
        out.extend(
            verify_scripts(&pkg)
                .iter()
                .filter_map(|s| root_script_preset(pm, s, &pkg)),
        );
    }
    if source.exists("go.mod") {
        out.extend(VerifyRecipePreset::new("go-test", "go", &["test", "./..."]));
    }
    if source.exists("pyproject.toml") || source.exists("pytest.ini") {
        out.extend(VerifyRecipePreset::new("pytest", "pytest", &[]));
    }
    out
}

/// The single recipe used when a dispatched WorkItem has no configured default. It only considers
/// test commands of the repository's primary ecosystem.
fn default_from(source: &ManifestSource<'_>) -> Option<VerifyRecipePreset> {
    if source.exists(ROOT_CARGO) {
        return VerifyRecipePreset::new("cargo-test", "cargo", &["test"]);
    }
    if source.exists(ROOT_PACKAGE) {
        let pkg = source.read_json(ROOT_PACKAGE)?;
        let has_test = verify_scripts(&pkg).iter().any(|s| s == "test");
        return has_test
            .then(|| root_script_preset(source.package_manager(""), "test", &pkg))
            .flatten();
    }
    presets_from(source)
        .into_iter()
        .find(|p| matches!(p.id.as_str(), "go-test" | "pytest"))
}

/// Lists selectable verification presets, reading manifests from `target_ref` and falling back to
/// the working tree when that branch has none (e.g. an unborn or freshly created branch).
pub fn detect_verify_presets(repo_root: &Path, target_ref: &str) -> Vec<VerifyRecipePreset> {
    ManifestSource::from_target_ref(repo_root, target_ref)
        .map(|src| presets_from(&src))
        .filter(|presets| !presets.is_empty())
        .unwrap_or_else(|| presets_from(&ManifestSource::WorkingTree(repo_root)))
}

/// Detects the default test recipe with the same source precedence as [`detect_verify_presets`].
pub fn detect_default_verify_preset(
    repo_root: &Path,
    target_ref: &str,
) -> Option<VerifyRecipePreset> {
    ManifestSource::from_target_ref(repo_root, target_ref)
        .and_then(|src| default_from(&src))
        .or_else(|| default_from(&ManifestSource::WorkingTree(repo_root)))
}

/// The project's own check, run in the workspace the Bot worked in.
pub struct WorkspaceCheck {
    /// Installs dependencies first when the workspace has none yet.
    pub install: Option<String>,
    pub command: String,
}

/// Test files that run without a `package.json`.
fn plain_node_tests(ws: &Path) -> bool {
    [".", "test", "tests"].iter().any(|dir| {
        std::fs::read_dir(ws.join(dir)).is_ok_and(|entries| {
            entries.flatten().any(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                [".test.js", ".test.mjs", ".test.cjs"].iter().any(|s| name.ends_with(s))
            })
        })
    })
}

/// Script a repository can provide to define its own check.
const PROJECT_CHECK: &str = "scripts/tomo-check.sh";

/// Command for Python tests of a project without a manifest. A test script that lists its own
/// dependencies (PEP 723) runs through `uv`, the others through the standard library.
fn plain_python_tests(ws: &Path) -> Option<String> {
    let mut scripts = Vec::new();
    let mut stdlib = Vec::new();
    for dir in ["tests", "test", "."] {
        let Ok(entries) = std::fs::read_dir(ws.join(dir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let plain = name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
            if !(plain && name.starts_with("test_") && name.ends_with(".py")) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            if text.lines().any(|l| l.trim_end() == "# /// script") {
                scripts.push(format!("uv run {dir}/{name}"));
            } else if text.contains("import unittest") {
                stdlib.push((dir, name));
            }
        }
    }
    scripts.sort();
    stdlib.sort();
    if scripts.is_empty() {
        let (dir, _) = stdlib.first()?;
        return Some(format!("{} -m unittest discover -s {dir}", ade_proto::os::python()));
    }
    // Discovery would also import the scripts, whose dependencies are missing here.
    scripts.extend(stdlib.iter().map(|(dir, name)| format!("{} -m unittest {dir}/{name}", ade_proto::os::python())));
    Some(scripts.join(" && "))
}

/// Picks the project's own check script, its test command, or a build when it has no tests.
pub fn detect_workspace_check(ws: &Path) -> Option<WorkspaceCheck> {
    if ws.join(PROJECT_CHECK).is_file() {
        return Some(WorkspaceCheck {
            install: None,
            // Git for Windows writes scripts with line ends that `bash` does not take.
            command: if cfg!(windows) {
                format!("sed -i 's/\\r$//' {PROJECT_CHECK} && bash {PROJECT_CHECK}")
            } else {
                format!("bash {PROJECT_CHECK}")
            },
        });
    }
    let source = ManifestSource::WorkingTree(ws);
    let all = presets_from(&source);
    let preset = default_from(&source).or_else(|| {
        ["root-build", "web-test", "web-build"]
            .iter()
            .find_map(|id| all.iter().find(|p| p.id == *id).cloned())
    });
    let Some(preset) = preset else {
        let command = plain_node_tests(ws)
            .then(|| "node --test".to_string())
            .or_else(|| plain_python_tests(ws))?;
        return Some(WorkspaceCheck {
            install: None,
            command,
        });
    };
    let in_web = preset.id.starts_with("web-");
    let is_node = in_web || preset.id.starts_with("root-");
    let (dir, prefix, manifest) = if in_web {
        ("web", "web/", WEB_PACKAGE)
    } else {
        ("", "", ROOT_PACKAGE)
    };
    let has_deps = source.read_json(manifest).is_some_and(|pkg| {
        ["dependencies", "devDependencies"]
            .iter()
            .any(|k| pkg[*k].as_object().is_some_and(|d| !d.is_empty()))
    });
    let install = (is_node && has_deps && !ws.join(dir).join("node_modules").is_dir()).then(|| {
        let pm = source.package_manager(prefix);
        if in_web {
            format!("cd web && {pm} install")
        } else {
            format!("{pm} install")
        }
    });
    Some(WorkspaceCheck {
        install,
        command: preset.label,
    })
}

/// Extracts `[package] name = "..."` from a Cargo.toml string without pulling a TOML crate.
fn parse_cargo_package_name(toml_text: &str) -> Option<String> {
    let mut in_package = false;
    for raw in toml_text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_package = line[1..line.len() - 1].trim() == "package";
            continue;
        }
        if !in_package {
            continue;
        }
        if let Some((key, val)) = line.split_once('=') {
            if key.trim() == "name" {
                let trimmed = val.trim();
                let unquoted = trimmed
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .or_else(|| {
                        trimmed
                            .strip_prefix('\'')
                            .and_then(|s| s.strip_suffix('\''))
                    })?;
                if !unquoted.is_empty()
                    && unquoted
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                {
                    return Some(unquoted.to_string());
                }
                return None;
            }
        }
    }
    None
}

/// Picks a fast, scoped recipe for pre-handoff self-checks ONLY (never replacing the frozen recipe
/// used by authoritative final `Verifying`).
pub fn select_preflight_recipe(
    repo_root: &Path,
    target_ref: &str,
    changed_paths: &[String],
    frozen_recipe: &crate::verify::VerificationRecipe,
) -> crate::verify::VerificationRecipe {
    let normalized: Vec<String> = changed_paths
        .iter()
        .map(|p| p.trim().replace('\\', "/").trim_start_matches("./").to_string())
        .filter(|p| !p.is_empty())
        .collect();
    if normalized.is_empty() {
        return frozen_recipe.clone();
    }

    if normalized.iter().all(|p| p.starts_with("web/")) {
        // J9: Preflight executes inside a frozen `git archive` tree containing ONLY git-tracked
        // files; skip web scripts unless `web/node_modules` itself is tracked in `target_ref`.
        let source = ManifestSource::from_target_ref(repo_root, target_ref)
            .unwrap_or(ManifestSource::WorkingTree(repo_root));
        if source.exists_dir("web/node_modules") {
            let web_pkg = source
                .read_json(WEB_PACKAGE)
                .or_else(|| ManifestSource::WorkingTree(repo_root).read_json(WEB_PACKAGE));
            if let Some(pkg) = web_pkg {
                let scripts = verify_scripts(&pkg);
                let chosen = scripts
                    .iter()
                    .find(|s| s.as_str() == "test")
                    .or_else(|| scripts.iter().find(|s| s.as_str() == "typecheck"));
                if let Some(script) = chosen {
                    let pm = if source.exists(&format!("web/{}", LOCKFILES[0].0))
                        || ManifestSource::WorkingTree(repo_root)
                            .exists(&format!("web/{}", LOCKFILES[0].0))
                    {
                        "pnpm"
                    } else {
                        source.package_manager("web/")
                    };
                    if let Some(preset) = web_script_preset(pm, script) {
                        return crate::verify::VerificationRecipe::new(
                            preset.program,
                            preset.args,
                            frozen_recipe.timeout,
                            None,
                        )
                        .with_denied_read_paths(frozen_recipe.denied_read_paths.clone());
                    }
                }
            }
        }
        return frozen_recipe.clone();
    }

    let single_crate_dir = normalized
        .iter()
        .try_fold(None::<&str>, |acc, p| {
            let rest = p.strip_prefix("crates/")?;
            let (name, _tail) = rest.split_once('/')?;
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return None;
            }
            match acc {
                None => Some(Some(name)),
                Some(prev) if prev == name => Some(Some(name)),
                Some(_) => None,
            }
        })
        .flatten();

    if let Some(crate_dir) = single_crate_dir {
        let cargo_rel = format!("crates/{crate_dir}/Cargo.toml");
        let source = ManifestSource::from_target_ref(repo_root, target_ref)
            .unwrap_or(ManifestSource::WorkingTree(repo_root));
        let pkg_name = source
            .read_text(&cargo_rel)
            .or_else(|| ManifestSource::WorkingTree(repo_root).read_text(&cargo_rel))
            .and_then(|txt| parse_cargo_package_name(&txt));
        if let Some(crate_name) = pkg_name {
            return crate::verify::VerificationRecipe::new(
                "cargo",
                vec!["test".to_string(), "-p".to_string(), crate_name],
                frozen_recipe.timeout,
                None,
            )
            .with_denied_read_paths(frozen_recipe.denied_read_paths.clone());
        }
    }

    frozen_recipe.clone()
}

/// Cache key material for [`detect_verify_presets`]: detection spawns several git processes, so
/// callers that poll should reuse a recent result.
#[derive(Clone, Debug)]
pub struct CachedVerifyPresets {
    pub repo_root: PathBuf,
    pub target_ref: String,
    pub detected_at: std::time::Instant,
    pub presets: Vec<VerifyRecipePreset>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_check_prefers_the_project_script_then_tests_then_build() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        let write = |rel: &str, text: &str| {
            let path = ws.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        assert!(detect_workspace_check(ws).is_none());
        write("tests/a.test.js", "");
        assert_eq!(detect_workspace_check(ws).unwrap().command, "node --test");
        std::fs::remove_dir_all(ws.join("tests")).unwrap();
        write("tests/test_a.py", "import unittest\n");
        let python = format!("{} -m unittest discover -s tests", ade_proto::os::python());
        assert_eq!(detect_workspace_check(ws).unwrap().command, python);
        write("tests/test_b.py", "# /// script\n# dependencies = []\n# ///\nimport unittest\n");
        let both = format!("uv run tests/test_b.py && {} -m unittest tests/test_a.py", ade_proto::os::python());
        assert_eq!(detect_workspace_check(ws).unwrap().command, both);
        write(
            "package.json",
            r#"{"scripts":{"build":"vite build"},"devDependencies":{"vite":"1"}}"#,
        );
        let build = detect_workspace_check(ws).unwrap();
        assert_eq!(build.command, "npm run build");
        assert_eq!(build.install.as_deref(), Some("npm install"));
        write(PROJECT_CHECK, "true");
        let own = detect_workspace_check(ws).unwrap();
        assert!(own.command.ends_with("bash scripts/tomo-check.sh") && own.install.is_none());
    }

    fn commands(presets: &[VerifyRecipePreset]) -> Vec<&str> {
        presets.iter().map(|p| p.label.as_str()).collect()
    }

    #[test]
    fn presets_cover_cargo_web_scripts_and_skip_noops() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("crates/ade-kernel")).unwrap();
        std::fs::create_dir_all(root.join("web")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[workspace]").unwrap();
        std::fs::write(root.join("crates/ade-kernel/Cargo.toml"), "[package]").unwrap();
        std::fs::write(root.join("web/pnpm-lock.yaml"), "").unwrap();
        std::fs::write(
            root.join("web/package.json"),
            r#"{"scripts":{"dev":"vite","build":"vite build","typecheck":"tsc --noEmit",
                "lint:i18n":"node lint.mjs","test":"echo \"Error: no test specified\" && exit 1",
                "check":"true","test:watch":"vitest","lint;rm":"x"}}"#,
        )
        .unwrap();
        let presets = detect_verify_presets(root, "refs/heads/main");
        assert_eq!(
            commands(&presets),
            vec![
                "cargo test",
                "cargo check",
                "cargo test -p ade-kernel --all-features",
                "pnpm --dir web run typecheck",
                "pnpm --dir web run lint:i18n",
                "pnpm --dir web run build",
            ]
        );
        let ids: BTreeSet<&str> = presets.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids.len(), presets.len(), "preset ids must be unique");
        for p in &presets {
            validate_verify_program(&p.program).unwrap();
        }
        assert_eq!(
            detect_default_verify_preset(root, "refs/heads/main").unwrap().label,
            "cargo test"
        );
    }

    #[test]
    fn target_branch_manifests_win_over_uncommitted_working_tree_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let git = |args: &[&str]| {
            let ok = ade_proto::os::git()
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .current_dir(root)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(root.join("go.mod"), "module x").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "init"]);
        std::fs::write(root.join("Cargo.toml"), "[package]").unwrap();
        assert_eq!(
            commands(&detect_verify_presets(root, "refs/heads/main")),
            vec!["go test ./..."]
        );
        // An unresolvable ref falls back to the working tree.
        assert_eq!(
            commands(&detect_verify_presets(root, "refs/heads/missing"))[0],
            "cargo test"
        );
    }

    #[test]
    fn root_package_uses_lockfile_manager_and_default_requires_real_test() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test":"vitest run","lint":"eslint ."}}"#,
        )
        .unwrap();
        std::fs::write(root.join("yarn.lock"), "").unwrap();
        assert_eq!(
            commands(&detect_verify_presets(root, "main")),
            vec!["yarn test", "yarn run lint"]
        );
        std::fs::write(root.join("package.json"), r#"{"scripts":{"lint":"eslint ."}}"#).unwrap();
        assert!(detect_default_verify_preset(root, "main").is_none());
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test":"node --test"}}"#,
        )
        .unwrap();
        assert_eq!(
            detect_default_verify_preset(root, "main").unwrap().label,
            "node --test"
        );
    }

    #[test]
    fn select_preflight_recipe_scopes_web_single_crate_and_fallback() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("web/node_modules")).unwrap();
        std::fs::write(root.join("web/pnpm-lock.yaml"), "").unwrap();
        std::fs::write(
            root.join("web/package.json"),
            r#"{"scripts":{"typecheck":"tsc --noEmit","build":"vite build"}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(root.join("crates/kernel-dir")).unwrap();
        std::fs::write(
            root.join("crates/kernel-dir/Cargo.toml"),
            "[package]\nname = \"ade-kernel-real\" # comment\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let frozen = crate::verify::VerificationRecipe::new(
            "cargo",
            vec!["test".to_string()],
            std::time::Duration::from_secs(120),
            Some(5),
        )
        .with_denied_read_paths(vec![root.join("secret")]);

        // 1. web/ only with node_modules and without real test script -> pnpm --dir web run typecheck
        let web_only = select_preflight_recipe(
            root,
            "main",
            &["web/src/App.tsx".to_string(), "web/src/index.css".to_string()],
            &frozen,
        );
        assert_eq!(web_only.program, "pnpm");
        assert_eq!(web_only.args, vec!["--dir", "web", "run", "typecheck"]);
        assert_eq!(web_only.min_test_count, None);
        assert_eq!(web_only.denied_read_paths, frozen.denied_read_paths);

        // 2. web/ only with real test script -> prefers test over typecheck
        std::fs::write(
            root.join("web/package.json"),
            r#"{"scripts":{"test":"vitest run","typecheck":"tsc --noEmit"}}"#,
        )
        .unwrap();
        let web_test = select_preflight_recipe(
            root,
            "main",
            &["web/src/App.tsx".to_string()],
            &frozen,
        );
        assert_eq!(web_test.args, vec!["--dir", "web", "run", "test"]);

        // 2b. web/ only WITHOUT node_modules -> falls back to frozen recipe (J9)
        std::fs::remove_dir_all(root.join("web/node_modules")).unwrap();
        let web_no_nm = select_preflight_recipe(
            root,
            "main",
            &["web/src/App.tsx".to_string()],
            &frozen,
        );
        assert_eq!(web_no_nm.recipe_hash, frozen.recipe_hash);

        // 3. single crate -> parses [package].name instead of directory name (J9)
        let crate_only = select_preflight_recipe(
            root,
            "main",
            &["crates/kernel-dir/src/lib.rs".to_string()],
            &frozen,
        );
        assert_eq!(crate_only.program, "cargo");
        assert_eq!(crate_only.args, vec!["test", "-p", "ade-kernel-real"]);

        // 3b. single crate without Cargo.toml -> falls back to frozen recipe
        let unknown_crate = select_preflight_recipe(
            root,
            "main",
            &["crates/missing-dir/src/lib.rs".to_string()],
            &frozen,
        );
        assert_eq!(unknown_crate.recipe_hash, frozen.recipe_hash);

        // 4. mixed paths or empty -> frozen recipe unchanged
        let mixed = select_preflight_recipe(
            root,
            "main",
            &[
                "crates/ade-kernel/src/lib.rs".to_string(),
                "web/src/App.tsx".to_string(),
            ],
            &frozen,
        );
        assert_eq!(mixed.recipe_hash, frozen.recipe_hash);
        assert_eq!(mixed.program, frozen.program);
        assert_eq!(mixed.args, frozen.args);
        let empty = select_preflight_recipe(root, "main", &[], &frozen);
        assert_eq!(empty.recipe_hash, frozen.recipe_hash);
        assert_eq!(empty.program, frozen.program);
        assert_eq!(empty.args, frozen.args);
    }
}
