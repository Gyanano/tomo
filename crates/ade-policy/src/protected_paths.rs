/// Normalize a repo-relative path for case-insensitive protected-path matching
/// (neutralizes APFS/NTFS case bypasses, backslashes, duplicate slashes, `.` and `..`).
/// Returns `None` if the path attempts to escape above the repository root.
pub fn normalize_repo_path(path: &str) -> Option<String> {
    let replaced = path.replace('\\', "/");
    let mut parts: Vec<String> = Vec::new();
    for seg in replaced.split('/') {
        match seg {
            "" | "." => continue,
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s.to_ascii_lowercase()),
        }
    }
    Some(parts.join("/"))
}

const DEFAULT_PROTECTED_PREFIXES: &[&str] = &[
    ".claude/",
    ".vscode/",
    ".github/workflows/",
    ".husky/",
    ".git/",
];

const DEFAULT_PROTECTED_FILES: &[&str] = &[
    ".git",
    ".claude",
    ".mcp.json",
    ".vscode",
    ".husky",
    ".gitattributes",
    ".gitmodules",
    ".ade/verify.json",
    "ade-verify.toml",
];

/// Returns `true` if `path` hits any protected path or attempts path traversal outside repo root.
pub fn is_protected_path(path: &str, extra_recipe_paths: &[String]) -> bool {
    let Some(norm) = normalize_repo_path(path) else {
        // Traversal above repo root is always treated as protected/suspicious.
        return true;
    };
    if DEFAULT_PROTECTED_FILES.iter().any(|f| norm == *f) {
        return true;
    }
    if DEFAULT_PROTECTED_PREFIXES.iter().any(|p| norm.starts_with(p)) {
        return true;
    }
    extra_recipe_paths.iter().any(|extra| {
        normalize_repo_path(extra)
            .map(|e| norm == e || norm.starts_with(&format!("{e}/")))
            .unwrap_or(false)
    })
}

/// `true` if a `path_scope` pattern covers a protected path. `dir/**` also covers what is below.
pub fn path_pattern_overlaps_protected(pattern: &str, extra_recipe_paths: &[String]) -> bool {
    let base = pattern.strip_suffix("/**");
    if is_protected_path(base.unwrap_or(pattern), extra_recipe_paths) {
        return true;
    }
    let Some(dir) = base.and_then(normalize_repo_path) else {
        return false;
    };
    let below = format!("{dir}/");
    DEFAULT_PROTECTED_FILES
        .iter()
        .chain(DEFAULT_PROTECTED_PREFIXES)
        .any(|p| p.starts_with(&below))
        || extra_recipe_paths
            .iter()
            .any(|p| normalize_repo_path(p).is_none_or(|p| p.starts_with(&below)))
}

pub fn find_protected_paths(paths: &[String], extra_recipe_paths: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for p in paths {
        if is_protected_path(p, extra_recipe_paths) {
            out.push(p.clone());
        }
    }
    out
}

/// `true` if the path is not a plain path inside the repository.
pub(crate) fn leaves_workspace(path: &str) -> bool {
    let p = path.trim();
    p.is_empty()
        || p.starts_with(['/', '\\', '~'])
        || p.contains(':')
        || normalize_repo_path(p).is_none()
}

pub fn normalize_branch_name(branch: &str) -> String {
    let trimmed = branch.trim();
    trimmed
        .strip_prefix("refs/heads/")
        .unwrap_or(trimmed)
        .to_string()
}

/// Short name of a branch reference, or `None` if the text does not name exactly one branch:
/// symbolic names, other ref namespaces, revision syntax, or names Git would refuse (B20).
pub fn canonical_branch(reference: &str) -> Option<String> {
    let name = normalize_branch_name(reference);
    let lower = name.to_ascii_lowercase();
    let forbidden = |c: char| {
        c.is_whitespace() || c.is_control() || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
    };
    if name.is_empty()
        || lower == "head"
        || name == "@"
        || lower.starts_with("refs/")
        || lower.starts_with("heads/")
        || name.starts_with(['-', '/'])
        || name.ends_with(['/', '.'])
        || name.contains("..")
        || name.contains("//")
        || name.contains("@{")
        || name.contains(forbidden)
        || name
            .split('/')
            .any(|part| part.starts_with('.') || part.to_ascii_lowercase().ends_with(".lock"))
    {
        return None;
    }
    Some(name)
}

pub const DEFAULT_PROTECTED_BRANCHES: &[&str] = &["main", "master", "release/*", "prod/*"];

/// Always protected, whatever set is configured. The repository's default branch joins this floor
/// in `PolicyEnvelope`.
pub const PROTECTED_BRANCH_FLOOR: &[&str] = &["main", "master"];

/// Configured patterns plus the floor. An empty configuration means the defaults.
fn branch_patterns(patterns: &[String]) -> impl Iterator<Item = String> + '_ {
    let defaults = if patterns.is_empty() {
        DEFAULT_PROTECTED_BRANCHES
    } else {
        PROTECTED_BRANCH_FLOOR
    };
    patterns
        .iter()
        .map(|p| normalize_branch_name(p))
        .chain(defaults.iter().map(|p| p.to_string()))
}

fn pattern_matches(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => name == pattern,
    }
}

/// Compares without letter case, because `refs/heads/Main` and `refs/heads/main` are one file on
/// APFS and NTFS. A reference that does not name one branch counts as protected.
pub fn is_protected_branch(branch: &str, patterns: &[String]) -> bool {
    let Some(name) = canonical_branch(branch) else {
        return true;
    };
    let name = name.to_ascii_lowercase();
    branch_patterns(patterns).any(|p| pattern_matches(&p.to_ascii_lowercase(), &name))
}

/// `true` if the branch hits the protected set only because letter case was ignored.
pub fn is_protected_branch_alias(branch: &str, patterns: &[String]) -> bool {
    canonical_branch(branch).is_some_and(|name| {
        is_protected_branch(&name, patterns)
            && !branch_patterns(patterns).any(|p| pattern_matches(&p, &name))
    })
}

/// `true` if a grant target pattern could match a protected branch, or cannot be analyzed.
pub fn pattern_may_hit_protected_branch(pattern: &str, patterns: &[String]) -> bool {
    let pattern = normalize_branch_name(pattern);
    let Some(prefix) = pattern.strip_suffix('*') else {
        return is_protected_branch(&pattern, patterns);
    };
    // `x` completes a prefix such as `ade/` to a checkable branch name.
    if canonical_branch(&format!("{prefix}x")).is_none() {
        return true;
    }
    let prefix = prefix.to_ascii_lowercase();
    branch_patterns(patterns).any(|p| {
        let p = p.to_ascii_lowercase();
        match p.strip_suffix('*') {
            Some(protected) => protected.starts_with(&prefix) || prefix.starts_with(protected),
            None => p.starts_with(&prefix),
        }
    })
}

/// Simple prefix-glob matcher for ScopedGrant target patterns (e.g. `ade/*`, `ticket:local/*`).
pub fn matches_target_pattern(pattern: &str, target: &str) -> bool {
    let pat = pattern.trim();
    !pat.is_empty() && pattern_matches(&normalize_branch_name(pat), &normalize_branch_name(target))
}
