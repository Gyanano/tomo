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
                if parts.pop().is_none() {
                    return None;
                }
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

pub fn find_protected_paths(paths: &[String], extra_recipe_paths: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for p in paths {
        if is_protected_path(p, extra_recipe_paths) {
            out.push(p.clone());
        }
    }
    out
}

pub fn normalize_branch_name(branch: &str) -> String {
    let trimmed = branch.trim();
    trimmed
        .strip_prefix("refs/heads/")
        .unwrap_or(trimmed)
        .to_string()
}

pub const DEFAULT_PROTECTED_BRANCHES: &[&str] = &["main", "master", "release/*", "prod/*"];

pub fn is_protected_branch(branch: &str, patterns: &[String]) -> bool {
    let name = normalize_branch_name(branch);
    let check = |pat: &str| {
        let p = normalize_branch_name(pat);
        if let Some(prefix) = p.strip_suffix('*') {
            name.starts_with(prefix)
        } else {
            name == p
        }
    };
    if patterns.is_empty() {
        DEFAULT_PROTECTED_BRANCHES.iter().any(|p| check(p))
    } else {
        patterns.iter().any(|p| check(p))
    }
}

/// Simple prefix-glob matcher for ScopedGrant target patterns (e.g. `ade/*`, `ticket:local/*`).
pub fn matches_target_pattern(pattern: &str, target: &str) -> bool {
    let pat = pattern.trim();
    if pat.is_empty() {
        return false;
    }
    let norm_target = normalize_branch_name(target);
    let norm_pat = normalize_branch_name(pat);
    if let Some(prefix) = norm_pat.strip_suffix('*') {
        norm_target.starts_with(prefix)
    } else {
        norm_target == norm_pat
    }
}
