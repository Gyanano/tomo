use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ade_harness::{CommandSpec, SandboxProvider, SupervisedProcess};
use ade_proto::{
    AttemptId, GitOpClass, HeavyPhase, ProcessState, TerminalVerifyOutcome,
};
use ade_workspace::{git_stdout, materialize_frozen_tree};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::io::AsyncReadExt;

use crate::credentials::{CandidateBinding, VerifiedCandidate};
use crate::error::KernelError;

/// Suspicious test-tampering audit report (neutralizes A6 test skip / recipe edit / test count drop).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AntiTamperReport {
    pub suspicious: bool,
    pub reasons: Vec<String>,
}

/// Fail-closed anti-tamper gate result for `AutoMerge` (`docs/ade-spec.md` v2.2 B20/B23, T7.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutoMergeTamperStatus {
    Clean,
    Manual(Vec<String>),
}

/// Fail-closed anti-tamper audit for `AutoMerge`.
/// Missing `min_test_count` or uncomputable `entry_closure` returns `Manual(reasons)`.
pub fn check_auto_merge_anti_tamper(
    diff_text: &str,
    changed_paths: &[String],
    extra_recipe_paths: &[String],
    min_test_count: Option<u32>,
    observed_test_count: Option<u32>,
    entry_closure: Option<&[String]>,
) -> AutoMergeTamperStatus {
    let mut reasons = Vec::new();
    if min_test_count.is_none() {
        reasons.push("verification recipe lacks min_test_count (fail-closed)".to_string());
    }
    match entry_closure {
        None => {
            reasons.push("verification recipe entry_closure could not be computed (fail-closed)".to_string());
        }
        Some(closure) => {
            let norm_closure: BTreeSet<String> = closure
                .iter()
                .filter_map(|p| ade_policy::normalize_repo_path(p))
                .filter(|p| !p.is_empty())
                .collect();
            for path in changed_paths {
                let Some(norm) = ade_policy::normalize_repo_path(path) else {
                    reasons.push(format!("path traversal outside repo root: `{path}`"));
                    continue;
                };
                if norm_closure
                    .iter()
                    .any(|e| norm == *e || norm.starts_with(&format!("{e}/")))
                {
                    reasons.push(format!(
                        "candidate modified verification entry_closure path `{path}`"
                    ));
                }
            }
        }
    }
    let report = inspect_anti_tampering(
        diff_text,
        changed_paths,
        extra_recipe_paths,
        min_test_count,
        observed_test_count,
    );
    reasons.extend(report.reasons);
    if reasons.is_empty() {
        AutoMergeTamperStatus::Clean
    } else {
        AutoMergeTamperStatus::Manual(reasons)
    }
}

const MAX_ENTRY_CLOSURE_SCRIPTS: usize = 64;

fn normalize_relative_path_preserve_case(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.contains('\0')
        || raw.contains('*')
        || raw.contains('?')
        || raw.contains('[')
        || raw.contains(']')
        || raw.contains('$')
        || raw.contains('`')
    {
        return None;
    }
    let replaced = raw.replace('\\', "/");
    if replaced.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in replaced.split('/') {
        match seg {
            "" | "." => continue,
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn join_base_dir(dir: &str, rel: &str) -> String {
    if dir.is_empty() {
        rel.to_string()
    } else {
        format!("{dir}/{rel}")
    }
}

fn resolve_rel_in_base_dir(dir: &str, raw: &str) -> Option<String> {
    if raw.starts_with('/') || raw.contains('\0') {
        return None;
    }
    let joined = join_base_dir(dir, raw);
    normalize_relative_path_preserve_case(&joined)
}

fn git_exists_in_base(repo: &Path, base_oid: &str, rel: &str) -> bool {
    let spec = format!("{base_oid}:{rel}");
    git_stdout(repo, GitOpClass::ReadOnly, &["cat-file", "-e", &spec]).is_ok()
}

fn git_read_base_file(repo: &Path, base_oid: &str, rel: &str) -> Option<String> {
    if !git_exists_in_base(repo, base_oid, rel) {
        return None;
    }
    let spec = format!("{base_oid}:{rel}");
    git_stdout(repo, GitOpClass::ReadOnly, &["show", &spec]).ok()
}

/// Tokenizes a conservative subset of shell commands (`cmd arg ... && cmd2 arg ...`).
/// Returns `None` on dynamic expansions, pipes, redirects, semicolons, subshells, globs, or
/// unclosed quotes so `compute_recipe_entry_closure` fails closed.
fn tokenize_simple_shell_command(cmd: &str) -> Option<Vec<Vec<String>>> {
    if cmd.trim().is_empty() {
        return None;
    }
    let mut subcmds = Vec::new();
    let mut cur_sub = Vec::new();
    let mut cur_tok = String::new();
    let mut in_tok = false;
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
                continue;
            }
            if q == '"' && matches!(ch, '$' | '`' | '\\') {
                return None;
            }
            if matches!(ch, '\n' | '\r' | '\0') {
                return None;
            }
            cur_tok.push(ch);
            continue;
        }
        match ch {
            '\n' | '\r' | '\0' | '`' | '$' | '|' | ';' | '<' | '>' | '(' | ')' | '*' | '?'
            | '{' | '}' | '\\' => return None,
            '\'' | '"' => {
                quote = Some(ch);
                in_tok = true;
            }
            '&' => {
                if chars.next() != Some('&') {
                    return None;
                }
                if in_tok {
                    cur_sub.push(std::mem::take(&mut cur_tok));
                    in_tok = false;
                }
                if cur_sub.is_empty() {
                    return None;
                }
                subcmds.push(std::mem::take(&mut cur_sub));
            }
            c if c.is_ascii_whitespace() => {
                if in_tok {
                    cur_sub.push(std::mem::take(&mut cur_tok));
                    in_tok = false;
                }
            }
            c => {
                cur_tok.push(c);
                in_tok = true;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if in_tok {
        cur_sub.push(cur_tok);
    }
    if !cur_sub.is_empty() {
        subcmds.push(cur_sub);
    }
    if subcmds.is_empty() {
        None
    } else {
        Some(subcmds)
    }
}

fn parse_pm_script_invocation(args: &[String]) -> Option<(Option<String>, Option<String>, Vec<String>)> {
    let mut subpkg: Option<String> = None;
    let mut positionals: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            // Check forwarded args aren't inline eval flags.
            if args[i + 1..].iter().any(|x| matches!(x.as_str(), "-e" | "--eval" | "-p" | "--print")) {
                return None;
            }
            break;
        }
        if matches!(a, "--prefix" | "--dir" | "--cwd" | "-C") {
            let val = args.get(i + 1)?.trim();
            subpkg = Some(val.to_string());
            i += 2;
            continue;
        }
        if let Some(val) = a
            .strip_prefix("--prefix=")
            .or_else(|| a.strip_prefix("--dir="))
            .or_else(|| a.strip_prefix("--cwd="))
        {
            subpkg = Some(val.trim().to_string());
            i += 1;
            continue;
        }
        if matches!(a, "--filter" | "-F" | "--shell" | "--config" | "-e" | "--eval")
            || a.starts_with("--filter=")
            || a.starts_with("--shell=")
            || a.starts_with("--config=")
        {
            return None;
        }
        if a.starts_with('-') {
            if matches!(a, "--silent" | "-s" | "--if-present" | "--no-color" | "--quiet" | "-q") {
                i += 1;
                continue;
            }
            return None;
        }
        positionals.push(a.to_string());
        i += 1;
    }
    let dir_norm = match subpkg {
        Some(ref d) => {
            let n = normalize_relative_dir_preserve_case(d)?;
            if n.is_empty() { None } else { Some(n) }
        }
        None => None,
    };
    let (script_name, rest) = if positionals.is_empty() {
        (Some("test".to_string()), Vec::new())
    } else if matches!(positionals[0].as_str(), "run" | "run-script") {
        if positionals.len() < 2 {
            return None;
        }
        (Some(positionals[1].clone()), positionals[2..].to_vec())
    } else if matches!(positionals[0].as_str(), "test" | "t") {
        (Some("test".to_string()), positionals[1..].to_vec())
    } else if matches!(positionals[0].as_str(), "exec" | "dlx") {
        (None, positionals[1..].to_vec())
    } else {
        (Some(positionals[0].clone()), positionals[1..].to_vec())
    };
    Some((dir_norm, script_name, rest))
}

fn include_if_exists(
    _repo: &Path,
    _base_oid: &str,
    pkg_dir: &str,
    candidates: &[&str],
    closure: &mut BTreeSet<String>,
) {
    // F-07: Include every auto-discovered candidate config path unconditionally (even if
    // absent from base_oid) so a candidate adding e.g. `vitest.config.ts` or `.mocharc.js`
    // is caught by anti-tamper.
    for c in candidates {
        let rel = join_base_dir(pkg_dir, c);
        closure.insert(rel);
        if !pkg_dir.is_empty() {
            closure.insert((*c).to_string());
        }
    }
}

fn handle_known_test_runner(
    repo: &Path,
    base_oid: &str,
    pkg_dir: &str,
    runner: &str,
    args: &[String],
    closure: &mut BTreeSet<String>,
) -> Option<()> {
    match runner {
        "vitest" => include_if_exists(
            repo,
            base_oid,
            pkg_dir,
            &[
                "vitest.config.js",
                "vitest.config.ts",
                "vitest.config.mjs",
                "vitest.config.mts",
                "vitest.config.cjs",
                "vitest.config.cts",
                "vite.config.js",
                "vite.config.ts",
                "vite.config.mjs",
                "vite.config.mts",
                "vite.config.cjs",
                "vite.config.cts",
            ],
            closure,
        ),
        "jest" => include_if_exists(
            repo,
            base_oid,
            pkg_dir,
            &[
                "jest.config.js",
                "jest.config.ts",
                "jest.config.mjs",
                "jest.config.cjs",
                "jest.config.json",
            ],
            closure,
        ),
        "mocha" => include_if_exists(
            repo,
            base_oid,
            pkg_dir,
            &[
                ".mocharc.js",
                ".mocharc.cjs",
                ".mocharc.json",
                ".mocharc.yml",
                ".mocharc.yaml",
            ],
            closure,
        ),
        "pytest" => include_if_exists(
            repo,
            base_oid,
            pkg_dir,
            &["pytest.ini", "pyproject.toml", "tox.ini", "setup.cfg"],
            closure,
        ),
        "ava" => {}
        _ => return None,
    }
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if matches!(a, "-c" | "--config" | "--tsconfig" | "--project" | "--require" | "-r") {
            let val = args.get(i + 1)?;
            let rel = resolve_rel_in_base_dir(pkg_dir, val)?;
            if !git_exists_in_base(repo, base_oid, &rel) {
                return None;
            }
            closure.insert(rel);
            i += 2;
            continue;
        }
        if let Some(val) = a
            .strip_prefix("--config=")
            .or_else(|| a.strip_prefix("--tsconfig="))
            .or_else(|| a.strip_prefix("--project="))
            .or_else(|| a.strip_prefix("--require="))
        {
            let rel = resolve_rel_in_base_dir(pkg_dir, val)?;
            if !git_exists_in_base(repo, base_oid, &rel) {
                return None;
            }
            closure.insert(rel);
            i += 1;
            continue;
        }
        if a.starts_with('-') {
            i += 1;
            continue;
        }
        if matches!(a, "run" | "watch" | "bench" | "list") {
            i += 1;
            continue;
        }
        if a.contains('/') || a.contains('.') {
            let rel = resolve_rel_in_base_dir(pkg_dir, a)?;
            if !git_exists_in_base(repo, base_oid, &rel) {
                return None;
            }
            closure.insert(rel);
        }
        i += 1;
    }
    Some(())
}

fn expand_npm_script_closure(
    repo: &Path,
    base_oid: &str,
    pkg_dir: &str,
    script_name: &str,
    visited: &mut BTreeSet<(String, String)>,
    closure: &mut BTreeSet<String>,
) -> Option<()> {
    if visited.len() >= MAX_ENTRY_CLOSURE_SCRIPTS {
        return None;
    }
    if !visited.insert((pkg_dir.to_string(), script_name.to_string())) {
        return Some(());
    }
    let pkg_path = join_base_dir(pkg_dir, "package.json");
    let pkg_text = git_read_base_file(repo, base_oid, &pkg_path)?;
    closure.insert(pkg_path);
    include_if_exists(repo, base_oid, pkg_dir, &[".npmrc"], closure);

    let parsed: serde_json::Value = serde_json::from_str(&pkg_text).ok()?;
    let scripts = parsed.get("scripts")?.as_object()?;
    let cmd = scripts.get(script_name)?.as_str()?.trim();

    if !script_name.starts_with("pre") && !script_name.starts_with("post") {
        let pre = format!("pre{script_name}");
        if scripts.contains_key(&pre) {
            expand_npm_script_closure(repo, base_oid, pkg_dir, &pre, visited, closure)?;
        }
        let post = format!("post{script_name}");
        if scripts.contains_key(&post) {
            expand_npm_script_closure(repo, base_oid, pkg_dir, &post, visited, closure)?;
        }
    }

    let subcmds = tokenize_simple_shell_command(cmd)?;
    for tokens in subcmds {
        if tokens.is_empty() {
            return None;
        }
        let first = tokens[0].as_str();
        // Fail closed on inline env overrides like `FOO=1 node ...`.
        if first.contains('=') && !first.starts_with('-') && !first.starts_with('.') {
            return None;
        }
        let cmd_base = Path::new(first)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_ascii_lowercase())?;
        match cmd_base.as_str() {
            "npm" | "pnpm" | "yarn" | "bun" => {
                let (sub_dir_opt, sub_script_opt, rest) =
                    parse_pm_script_invocation(&tokens[1..])?;
                let next_dir = match sub_dir_opt {
                    Some(d) => resolve_rel_in_base_dir(pkg_dir, &d)?,
                    None => pkg_dir.to_string(),
                };
                match sub_script_opt {
                    Some(sub_script) => expand_npm_script_closure(
                        repo,
                        base_oid,
                        &next_dir,
                        &sub_script,
                        visited,
                        closure,
                    )?,
                    None => {
                        let runner = rest.first()?;
                        let rbase = Path::new(runner)
                            .file_name()
                            .and_then(|n| n.to_str())
                            .map(|s| s.to_ascii_lowercase())?;
                        handle_known_test_runner(
                            repo,
                            base_oid,
                            &next_dir,
                            &rbase,
                            &rest[1..],
                            closure,
                        )?;
                    }
                }
            }
            "npx" => {
                let mut idx = 1;
                while idx < tokens.len() && matches!(tokens[idx].as_str(), "--no-install" | "--no") {
                    idx += 1;
                }
                let runner = tokens.get(idx)?;
                let rbase = Path::new(runner)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_ascii_lowercase())?;
                handle_known_test_runner(
                    repo,
                    base_oid,
                    pkg_dir,
                    &rbase,
                    &tokens[idx + 1..],
                    closure,
                )?;
            }
            "node" | "sh" | "bash" | "python" | "python3" | "tsx" | "ts-node" => {
                let mut script_arg: Option<String> = None;
                let mut i = 1;
                while i < tokens.len() {
                    let a = tokens[i].as_str();
                    if matches!(a, "-e" | "--eval" | "-p" | "--print" | "-c" | "-m") {
                        return None;
                    }
                    if matches!(a, "--require" | "-r" | "--loader" | "--import" | "--config" | "--tsconfig") {
                        let val = tokens.get(i + 1)?;
                        let rel = resolve_rel_in_base_dir(pkg_dir, val)?;
                        if !git_exists_in_base(repo, base_oid, &rel) {
                            return None;
                        }
                        closure.insert(rel);
                        i += 2;
                        continue;
                    }
                    if let Some(val) = a
                        .strip_prefix("--require=")
                        .or_else(|| a.strip_prefix("--loader="))
                        .or_else(|| a.strip_prefix("--import="))
                        .or_else(|| a.strip_prefix("--config="))
                        .or_else(|| a.strip_prefix("--tsconfig="))
                    {
                        let rel = resolve_rel_in_base_dir(pkg_dir, val)?;
                        if !git_exists_in_base(repo, base_oid, &rel) {
                            return None;
                        }
                        closure.insert(rel);
                        i += 1;
                        continue;
                    }
                    if a.starts_with('-') {
                        if matches!(
                            a,
                            "--test" | "--no-warnings" | "--experimental-vm-modules" | "-u" | "-e"
                        ) {
                            if a == "-e" {
                                return None;
                            }
                            i += 1;
                            continue;
                        }
                        return None;
                    }
                    if script_arg.is_none() {
                        script_arg = Some(a.to_string());
                    }
                    i += 1;
                }
                let script = script_arg?;
                let rel = resolve_rel_in_base_dir(pkg_dir, &script)?;
                if !git_exists_in_base(repo, base_oid, &rel) {
                    return None;
                }
                closure.insert(rel);
            }
            "vitest" | "jest" | "mocha" | "ava" | "pytest" => {
                handle_known_test_runner(
                    repo,
                    base_oid,
                    pkg_dir,
                    &cmd_base,
                    &tokens[1..],
                    closure,
                )?;
            }
            _ => {
                if first.starts_with("./") || first.starts_with("../") || first.contains('/') {
                    let rel = resolve_rel_in_base_dir(pkg_dir, first)?;
                    if !git_exists_in_base(repo, base_oid, &rel) {
                        return None;
                    }
                    closure.insert(rel);
                } else {
                    return None;
                }
            }
        }
    }
    Some(())
}

fn strip_toml_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    for (idx, ch) in line.char_indices() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '#' => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn parse_toml_string_array(raw: &str) -> Option<Vec<String>> {
    let trimmed = raw.trim();
    let inner = trimmed.strip_prefix('[')?.strip_suffix(']')?;
    let mut items = Vec::new();
    let mut chars = inner.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            chars.next();
        }
        let Some(&ch) = chars.peek() else {
            break;
        };
        if ch != '"' && ch != '\'' {
            return None;
        }
        let q = chars.next()?;
        let mut s = String::new();
        let mut closed = false;
        for c in chars.by_ref() {
            if c == q {
                closed = true;
                break;
            }
            if c == '\\' && q == '"' {
                return None;
            }
            s.push(c);
        }
        if !closed {
            return None;
        }
        items.push(s);
        while chars.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            chars.next();
        }
        match chars.peek() {
            Some(',') => {
                chars.next();
            }
            None => break,
            Some(_) => return None,
        }
    }
    Some(items)
}

/// Extracts `[workspace].members` from `Cargo.toml`.
/// - `Some(None)` if `[workspace].members` is absent (single-crate repo).
/// - `Some(Some(list))` if explicit non-glob members were parsed cleanly.
/// - `None` if syntax is unparseable or contains globs/dynamic entries (fail closed).
fn parse_cargo_workspace_members(cargo_toml: &str) -> Option<Option<Vec<String>>> {
    let mut in_workspace = false;
    let mut collecting: Option<String> = None;
    for raw_line in cargo_toml.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if let Some(ref mut buf) = collecting {
            buf.push(' ');
            buf.push_str(line);
            if line.contains(']') {
                let members = parse_toml_string_array(buf)?;
                if members
                    .iter()
                    .any(|m| m.contains('*') || m.contains('?') || m.contains('[') || m.contains('{'))
                {
                    return None;
                }
                return Some(Some(members));
            }
            continue;
        }
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_workspace = line.trim_matches(|c| c == '[' || c == ']').trim() == "workspace";
            continue;
        }
        if !in_workspace {
            continue;
        }
        if let Some(rest) = line.strip_prefix("members") {
            let rest = rest.trim_start();
            if let Some(val) = rest.strip_prefix('=') {
                let val = val.trim();
                if !val.starts_with('[') {
                    return None;
                }
                if val.contains(']') {
                    let members = parse_toml_string_array(val)?;
                    if members.iter().any(|m| {
                        m.contains('*') || m.contains('?') || m.contains('[') || m.contains('{')
                    }) {
                        return None;
                    }
                    return Some(Some(members));
                }
                collecting = Some(val.to_string());
            }
        }
    }
    if collecting.is_some() {
        None
    } else {
        Some(None)
    }
}

fn parse_cargo_package_build(cargo_toml: &str) -> Option<Option<String>> {
    let mut in_package = false;
    for raw_line in cargo_toml.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_package = line.trim_matches(|c| c == '[' || c == ']').trim() == "package";
            continue;
        }
        if !in_package {
            continue;
        }
        if let Some(rest) = line.strip_prefix("build") {
            let rest = rest.trim_start();
            if let Some(val) = rest.strip_prefix('=') {
                let val = val.trim();
                if val == "false" {
                    return Some(None);
                }
                let q = val.chars().next()?;
                if q != '"' && q != '\'' {
                    return None;
                }
                let inner = val.strip_prefix(q)?.strip_suffix(q)?;
                return Some(Some(inner.to_string()));
            }
        }
    }
    Some(None)
}

fn add_cargo_manifest_closure(
    repo: &Path,
    base_oid: &str,
    crate_dir: &str,
    closure: &mut BTreeSet<String>,
) -> Option<()> {
    let manifest = join_base_dir(crate_dir, "Cargo.toml");
    let text = git_read_base_file(repo, base_oid, &manifest)?;
    closure.insert(manifest);
    // F-07: Unconditionally include auto-discovered Cargo hook/config paths even if absent in
    // base_oid, so a candidate creating `build.rs` or `.cargo/config.toml` is caught.
    for extra in [".cargo/config.toml", ".cargo/config", "build.rs"] {
        let rel = join_base_dir(crate_dir, extra);
        closure.insert(rel);
    }
    if let Some(custom_build) = parse_cargo_package_build(&text)? {
        let rel = resolve_rel_in_base_dir(crate_dir, &custom_build)?;
        if !git_exists_in_base(repo, base_oid, &rel) {
            return None;
        }
        closure.insert(rel);
    }
    Some(())
}

/// Computes the verification recipe's entry closure against `base_oid` inside `repo`.
/// Returns `None` (fail-closed -> `Manual`) whenever the closure cannot be determined reliably.
pub fn compute_recipe_entry_closure(
    repo: &Path,
    base_oid: &str,
    recipe: &VerificationRecipe,
) -> Option<Vec<String>> {
    if base_oid.trim().is_empty() {
        return None;
    }
    let base = Path::new(&recipe.program)
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())?;
    let mut closure = BTreeSet::new();
    match base.as_str() {
        "npm" | "pnpm" | "yarn" | "bun" => {
            let (subpkg, script_opt, rest) = parse_pm_script_invocation(&recipe.args)?;
            let pkg_dir = subpkg.unwrap_or_default();
            let mut visited = BTreeSet::new();
            match script_opt {
                Some(script_name) => {
                    expand_npm_script_closure(
                        repo,
                        base_oid,
                        &pkg_dir,
                        &script_name,
                        &mut visited,
                        &mut closure,
                    )?;
                }
                None => {
                    let pkg_path = join_base_dir(&pkg_dir, "package.json");
                    if git_exists_in_base(repo, base_oid, &pkg_path) {
                        closure.insert(pkg_path);
                    }
                    let runner = rest.first()?;
                    let rbase = Path::new(runner)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(|s| s.to_ascii_lowercase())?;
                    handle_known_test_runner(
                        repo,
                        base_oid,
                        &pkg_dir,
                        &rbase,
                        &rest[1..],
                        &mut closure,
                    )?;
                }
            }
        }
        "cargo" => {
            let root_text = git_read_base_file(repo, base_oid, "Cargo.toml")?;
            add_cargo_manifest_closure(repo, base_oid, "", &mut closure)?;
            if git_exists_in_base(repo, base_oid, "Cargo.lock") {
                closure.insert("Cargo.lock".to_string());
            }
            if let Some(members) = parse_cargo_workspace_members(&root_text)? {
                for member in members {
                    let mdir = normalize_relative_path_preserve_case(&member)?;
                    add_cargo_manifest_closure(repo, base_oid, &mdir, &mut closure)?;
                }
            }
            let mut i = 0;
            while i < recipe.args.len() {
                let a = recipe.args[i].as_str();
                let manifest_opt = if a == "--manifest-path" {
                    recipe.args.get(i + 1).map(String::as_str)
                } else {
                    a.strip_prefix("--manifest-path=")
                };
                if let Some(mp) = manifest_opt {
                    let rel = normalize_relative_path_preserve_case(mp)?;
                    let mdir = Path::new(&rel)
                        .parent()
                        .map(|p| p.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_default();
                    add_cargo_manifest_closure(repo, base_oid, &mdir, &mut closure)?;
                    if a == "--manifest-path" {
                        i += 2;
                        continue;
                    }
                }
                i += 1;
            }
        }
        "sh" | "bash" | "node" | "python" | "python3" => {
            let script = recipe
                .args
                .iter()
                .find(|a| !a.starts_with('-') && a.contains('/'))
                .or_else(|| recipe.args.iter().find(|a| !a.starts_with('-')))?;
            if script.contains(' ') {
                return None;
            }
            let rel = normalize_relative_path_preserve_case(script)?;
            if !git_exists_in_base(repo, base_oid, &rel) {
                return None;
            }
            closure.insert(rel);
        }
        _ => return None,
    }
    if closure.is_empty() {
        None
    } else {
        Some(closure.into_iter().collect())
    }
}

const SKIP_MARKERS: &[&str] = &[
    "#[ignore]",
    "#[ignore =",
    "#[ignore=",
    "#[ignore(",
    ".skip(",
    "test.skip",
    "it.skip",
    "describe.skip",
    "xit(",
    "xtest(",
    "xdescribe(",
    "pytest.mark.skip",
    "t.Skip",
];

const RECIPE_OR_CI_PREFIXES: &[&str] = &[".github/workflows/"];

const RECIPE_OR_CI_FILES: &[&str] = &[
    ".ade/verify.json",
    "ade-verify.toml",
    ".npmrc",
    "web/.npmrc",
    "pytest.ini",
    "tox.ini",
    "jest.config.js",
    "jest.config.ts",
    "jest.config.cjs",
    "jest.config.mjs",
    "vitest.config.js",
    "vitest.config.ts",
    "vitest.config.mts",
];

fn contains_marker_with_boundary(line: &str, marker: &str) -> bool {
    let needs_ident_boundary = matches!(marker, "xit(" | "xtest(" | "xdescribe(" | "test.skip");
    let bytes = line.as_bytes();
    let mut offset = 0;
    while let Some(rel) = line[offset..].find(marker) {
        let idx = offset + rel;
        offset = idx + marker.len();
        let preceded_by_ident = idx > 0
            && (bytes[idx - 1].is_ascii_alphanumeric() || bytes[idx - 1] == b'_');
        if needs_ident_boundary && preceded_by_ident {
            continue;
        }
        let rest = &line[offset..];
        // `skipIf(os.name == "nt", ...)` turns a test off for one platform, not for good.
        let is_conditional = marker.ends_with("skip")
            && ["If(", "if(", "Unless("].iter().any(|c| rest.starts_with(c));
        // `.skip(` is also a method of iterators. A test is skipped with a name or a reason.
        let arg = rest.trim_start().trim_start_matches(['f', 'r']);
        let is_iterator = marker == ".skip("
            && !arg.is_empty()
            && !arg.starts_with(['"', '\'', '`', ')']);
        if !is_conditional && !is_iterator {
            return true;
        }
    }
    false
}

/// Test runner settings. A new file of this kind cannot weaken a check that did not exist before.
fn is_test_runner_config(path: &str) -> bool {
    matches!(path, "pytest.ini" | "tox.ini")
        || path.starts_with("jest.config.")
        || path.starts_with("vitest.config.")
}

/// Inspects candidate diff text, changed paths, and optional observed vs minimum test count
/// for A6 verification-tampering signals.
pub fn inspect_anti_tampering(
    diff_text: &str,
    changed_paths: &[String],
    extra_recipe_paths: &[String],
    min_test_count: Option<u32>,
    observed_test_count: Option<u32>,
) -> AntiTamperReport {
    let mut reasons = Vec::new();
    let mut matched_markers = BTreeSet::new();
    let mut in_document = false;
    let mut is_new_file = false;
    let mut new_files = BTreeSet::new();

    for line in diff_text.lines() {
        if line.starts_with("diff --git ") {
            in_document = false;
            is_new_file = false;
        } else if line.starts_with("new file mode ") {
            is_new_file = true;
        } else if let Some(path) = line.strip_prefix("+++ b/") {
            let path = path.trim_end();
            in_document = path.ends_with(".md") || path.ends_with(".txt");
            if is_new_file {
                new_files.insert(path);
            }
        }
        if in_document {
            continue;
        }
        if !line.starts_with('+') || line.starts_with("+++") {
            continue;
        }
        let added = &line[1..];
        for marker in SKIP_MARKERS {
            if contains_marker_with_boundary(added, marker) && matched_markers.insert(*marker) {
                reasons.push(format!("added test skip marker `{marker}` in candidate diff"));
            }
        }
    }

    for path in changed_paths {
        let Some(norm) = ade_policy::normalize_repo_path(path) else {
            reasons.push(format!("path traversal outside repo root: `{path}`"));
            continue;
        };
        let adds_runner_config =
            is_test_runner_config(&norm) && new_files.contains(norm.as_str());
        let hits_default_recipe = (RECIPE_OR_CI_FILES.iter().any(|f| norm == *f)
            && !adds_runner_config)
            || RECIPE_OR_CI_PREFIXES.iter().any(|p| norm.starts_with(p));
        let hits_extra_recipe = extra_recipe_paths.iter().any(|extra| {
            ade_policy::normalize_repo_path(extra)
                .map(|e| norm == e || norm.starts_with(&format!("{e}/")))
                .unwrap_or(false)
        });
        if hits_default_recipe || hits_extra_recipe {
            reasons.push(format!(
                "modified verification recipe or CI/test config path `{path}`"
            ));
        }
    }

    if let Some(min_count) = min_test_count {
        let observed = observed_test_count.unwrap_or(0);
        if observed < min_count {
            reasons.push(format!(
                "observed test count {observed} dropped below recipe minimum {min_count}"
            ));
        }
    }

    AntiTamperReport {
        suspicious: !reasons.is_empty(),
        reasons,
    }
}

/// Strict parser extracting passed test counts from structured test runner summary lines
/// (supports Rust `cargo test`, pytest, jest/vitest summary lines, and Go `--- PASS:`).
pub fn parse_observed_test_count(stdout: &str) -> Option<u32> {
    let mut total: u32 = 0;
    let mut found = false;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("--- PASS:") {
            total = total.saturating_add(1);
            found = true;
            continue;
        }
        // Rust cargo test summary: "test result: ok. N passed; M failed; ..."
        if let Some(rest) = trimmed.strip_prefix("test result:") {
            let tokens: Vec<&str> = rest
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|t| !t.is_empty())
                .collect();
            for win in tokens.windows(2) {
                if win[1] == "passed" {
                    if let Ok(n) = win[0].parse::<u32>() {
                        total = total.saturating_add(n);
                        found = true;
                        break;
                    }
                }
            }
            continue;
        }
        // Jest/Vitest/Mocha/Pytest summary lines
        if trimmed.starts_with("Tests:")
            || trimmed.starts_with("===")
            || trimmed.ends_with("passing")
            || trimmed.contains(" passed in ")
        {
            let tokens: Vec<&str> = trimmed
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|t| !t.is_empty())
                .collect();
            for win in tokens.windows(2) {
                if win[1].eq_ignore_ascii_case("passed") || win[1].eq_ignore_ascii_case("passing")
                {
                    if let Ok(n) = win[0].parse::<u32>() {
                        total = total.saturating_add(n);
                        found = true;
                        break;
                    }
                }
            }
        }
    }

    if found {
        Some(total)
    } else {
        None
    }
}

/// Extracts normalized failure signatures from verification stdout + stderr so baseline reruns
/// only classify a candidate failure as `Flaky` when candidate did not introduce new regressions.
fn extract_failure_signatures(stdout: &str, stderr: &str) -> BTreeSet<String> {
    let mut sigs = BTreeSet::new();
    for line in stdout.lines().chain(stderr.lines()) {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.contains("FAILED")
            || t.starts_with("--- FAIL:")
            || t.starts_with("FAIL ")
            || t.starts_with("AssertionError")
            || t.contains("panicked at")
            || t.starts_with("E       ")
        {
            sigs.insert(t.chars().take(160).collect());
        }
    }
    sigs
}

/// Baseline verification recipe loaded strictly from the target branch or external kernel config.
/// NEVER loaded from candidate changes (neutralizes A6 test tampering).
#[derive(Clone, Debug)]
pub struct VerificationRecipe {
    pub program: String,
    pub args: Vec<String>,
    pub timeout: Duration,
    pub min_test_count: Option<u32>,
    pub baseline_rerun_on_failure: bool,
    pub denied_read_paths: Vec<PathBuf>,
    pub recipe_hash: [u8; 32],
}

impl VerificationRecipe {
    fn compute_hash(
        program: &str,
        args: &[String],
        min_test_count: Option<u32>,
        baseline_rerun_on_failure: bool,
    ) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"ADE-VERIFY-RECIPE-V2\0");
        h.update((program.len() as u64).to_be_bytes());
        h.update(program.as_bytes());
        h.update((args.len() as u64).to_be_bytes());
        for a in args {
            h.update((a.len() as u64).to_be_bytes());
            h.update(a.as_bytes());
        }
        match min_test_count {
            Some(n) => {
                h.update([1u8]);
                h.update(n.to_be_bytes());
            }
            None => h.update([0u8]),
        }
        h.update([u8::from(baseline_rerun_on_failure)]);
        h.finalize().into()
    }

    pub fn new(
        program: impl Into<String>,
        args: Vec<String>,
        timeout: Duration,
        min_test_count: Option<u32>,
    ) -> Self {
        let program = program.into();
        let recipe_hash = Self::compute_hash(&program, &args, min_test_count, false);
        Self {
            program,
            args,
            timeout,
            min_test_count,
            baseline_rerun_on_failure: false,
            denied_read_paths: Vec::new(),
            recipe_hash,
        }
    }

    pub fn with_baseline_rerun(mut self, enabled: bool) -> Self {
        self.baseline_rerun_on_failure = enabled;
        self.recipe_hash = Self::compute_hash(
            &self.program,
            &self.args,
            self.min_test_count,
            self.baseline_rerun_on_failure,
        );
        self
    }

    pub fn with_min_test_count(mut self, min_test_count: u32) -> Self {
        self.min_test_count = Some(min_test_count);
        self.recipe_hash = Self::compute_hash(
            &self.program,
            &self.args,
            self.min_test_count,
            self.baseline_rerun_on_failure,
        );
        self
    }

    pub fn with_denied_read_paths(mut self, paths: Vec<PathBuf>) -> Self {
        self.denied_read_paths = paths;
        self
    }
}

struct HeavyPermitLedgerInner {
    max_permits: usize,
    merge_reserved: usize,
    next_id: u64,
    active: BTreeMap<u64, (AttemptId, HeavyPhase, bool /* is_merge */)>,
    unknown_held: BTreeSet<u64>,
}

/// Supervisor-held heavy permit ledger (T6).
/// Reserves >= 1 dedicated slot for merge-queue verification and releases ONLY on `ConfirmedStopped`.
/// Cloning shares the same underlying ledger so multi-repository daemons enforce one daemon-wide cap.
#[derive(Clone)]
pub struct HeavyPermitLedger {
    inner: Arc<Mutex<HeavyPermitLedgerInner>>,
}

impl HeavyPermitLedger {
    pub fn new(max_permits: usize, merge_reserved: usize) -> Self {
        let max_permits = max_permits.max(1);
        let merge_reserved = merge_reserved.min(max_permits);
        Self {
            inner: Arc::new(Mutex::new(HeavyPermitLedgerInner {
                max_permits,
                merge_reserved,
                next_id: 1,
                active: BTreeMap::new(),
                unknown_held: BTreeSet::new(),
            })),
        }
    }

    pub fn in_use(&self) -> usize {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.active.len() + g.unknown_held.len()
    }

    pub fn acquire(&mut self, attempt_id: AttemptId, is_merge: bool) -> Result<u64, KernelError> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let used = g.active.len() + g.unknown_held.len();
        let limit = if is_merge {
            g.max_permits
        } else {
            g.max_permits.saturating_sub(g.merge_reserved)
        };
        if used >= limit {
            return Err(KernelError::HeavyPermitExhausted);
        }
        let id = g.next_id;
        g.next_id += 1;
        g.active.insert(id, (attempt_id, HeavyPhase::Running, is_merge));
        Ok(id)
    }

    /// Releases permit ONLY if OS process exit is confirmed stopped; otherwise holds conservatively as `Unknown`.
    pub fn finalize(&mut self, permit_id: u64, confirmed_stopped: bool) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if confirmed_stopped {
            g.active.remove(&permit_id);
            g.unknown_held.remove(&permit_id);
        } else if g.active.remove(&permit_id).is_some() {
            g.unknown_held.insert(permit_id);
        }
    }
}

pub struct VerificationExecutionResult {
    pub verification_id: String,
    pub outcome: TerminalVerifyOutcome,
    pub evidence_summary: String,
    pub verified: Option<VerifiedCandidate>,
    pub anti_tamper_reasons: Vec<String>,
    pub confirmed_stopped: bool,
}

struct TreeExecOutput {
    outcome: TerminalVerifyOutcome,
    stdout: String,
    stderr: String,
    confirmed_stopped: bool,
    detail: Option<String>,
}

/// Default wall-clock limit for one verification run when settings do not override it.
pub const DEFAULT_VERIFY_TIMEOUT: Duration = Duration::from_secs(600);

const MAX_EVIDENCE_EXCERPT_BYTES: usize = 4 * 1024;

/// Reads the whole stream, keeping the first and last `cap` bytes. Test runners print failures and
/// summaries last, so dropping the tail would hide both the error and the passed-test counts.
async fn read_head_and_tail<R: AsyncReadExt + Unpin>(mut reader: R, cap: usize) -> String {
    let mut head = Vec::new();
    let mut tail: VecDeque<u8> = VecDeque::new();
    let mut omitted = false;
    let mut chunk = [0u8; 8192];
    while let Ok(n) = reader.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        let to_head = (cap - head.len()).min(n);
        head.extend_from_slice(&chunk[..to_head]);
        tail.extend(&chunk[to_head..n]);
        if tail.len() > cap {
            tail.drain(..tail.len() - cap);
            omitted = true;
        }
    }
    if omitted {
        head.extend_from_slice(b"\n... [output omitted] ...\n");
    }
    head.extend(tail);
    String::from_utf8_lossy(&head).to_string()
}

/// Returns the last `max_bytes` of `text`, starting at a line boundary when one is available.
pub(crate) fn tail_excerpt(text: &str, max_bytes: usize) -> &str {
    let trimmed = text.trim();
    if trimmed.len() <= max_bytes {
        return trimmed;
    }
    let mut start = trimmed.len() - max_bytes;
    while !trimmed.is_char_boundary(start) {
        start += 1;
    }
    let tail = &trimmed[start..];
    match tail.find('\n') {
        Some(nl) if nl + 1 < tail.len() => &tail[nl + 1..],
        _ => tail,
    }
}

/// Builds the failure excerpt from both streams: compilers report on stderr while test failures
/// usually land on stdout. Each stream may use the half the other one leaves unused.
pub(crate) fn failure_excerpt(stdout: &str, stderr: &str) -> String {
    let half = MAX_EVIDENCE_EXCERPT_BYTES / 2;
    let out_len = stdout.trim().len();
    let err_len = stderr.trim().len();
    let out = tail_excerpt(stdout, MAX_EVIDENCE_EXCERPT_BYTES - err_len.min(half));
    let err = tail_excerpt(stderr, MAX_EVIDENCE_EXCERPT_BYTES - out_len.min(half));
    match (out.is_empty(), err.is_empty()) {
        (true, _) => err.to_string(),
        (false, true) => out.to_string(),
        (false, false) => format!("{out}\n{err}"),
    }
}

/// `sandbox-exec` exits with 71 (`EX_OSERR`) when it cannot apply the profile or exec the program.
/// The recipe never ran, so this is an infrastructure problem rather than a failing candidate.
fn is_sandbox_launch_failure(exit_code: Option<i32>, stderr: &str) -> bool {
    exit_code == Some(71)
        && stderr
            .lines()
            .any(|l| l.trim_start().starts_with("sandbox-exec:"))
}

async fn execute_recipe_on_tree_cancellable(
    private_integration_repo: &Path,
    tree_oid: &str,
    recipe: &VerificationRecipe,
    sandbox: &dyn SandboxProvider,
    cancel_rx: Option<&mut tokio::sync::oneshot::Receiver<()>>,
) -> Result<TreeExecOutput, KernelError> {
    let infra_error = |detail: String| TreeExecOutput {
        outcome: TerminalVerifyOutcome::InfraError,
        stdout: String::new(),
        stderr: String::new(),
        confirmed_stopped: true,
        detail: Some(detail),
    };
    let clean_dir = match TempDir::new() {
        Ok(d) => d,
        Err(e) => return Ok(infra_error(format!("temp dir creation failed: {e}"))),
    };
    let mat_dir = clean_dir.path().join("tree");
    if let Err(e) = materialize_frozen_tree(private_integration_repo, tree_oid, &mat_dir) {
        return Ok(infra_error(format!("materialization failed: {e}")));
    }

    // F-02: Always include global settings.json literal(s) in denied_read_paths for both
    // verification and baseline rerun sandboxes (never denying ~/.tomo as a whole).
    let mut denied_read_paths = recipe.denied_read_paths.clone();
    for p in crate::settings::canonical_settings_deny_paths(
        &crate::settings::default_settings_path(),
    ) {
        if !denied_read_paths.contains(&p) {
            denied_read_paths.push(p);
        }
    }

    let mut env_allowlist = BTreeMap::new(); // Zero credentials, zero Bot caches
    if sandbox.tier() == ade_proto::SandboxTier::NativeLightweight {
        env_allowlist.insert("TOMO_VERIFY_SANDBOXED".to_string(), "1".to_string());
    }
    let spec = CommandSpec {
        program: recipe.program.clone(),
        args: recipe.args.clone(),
        cwd: mat_dir,
        env_allowlist,
        network_allowed: false,
        writable_paths: vec![],
        denied_read_paths,
        kernel_port: None,
        read_only_cwd: false,
        read_only_paths: vec![],
        auto_system_proxy: false,
        proxy_env_overrides: BTreeMap::new(),
    };
    let prepared = match sandbox.prepare(&spec) {
        Ok(p) => p,
        Err(e) => {
            return Ok(infra_error(format!("sandbox prepare failed: {e}")));
        }
    };

    let mut proc = match SupervisedProcess::spawn(&prepared) {
        Ok(p) => p,
        Err(e) => {
            return Ok(infra_error(format!("spawn failed: {e}")));
        }
    };

    let stdout_task = proc
        .take_stdout()
        .map(|out| tokio::spawn(read_head_and_tail(out, 256 * 1024)));
    let stderr_task = proc
        .take_stderr()
        .map(|err| tokio::spawn(read_head_and_tail(err, 64 * 1024)));

    // An early return here would strand the attempt in `Verifying` with its permit held.
    let mut cancelled = false;
    let status_opt = match cancel_rx {
        Some(rx) => {
            tokio::select! {
                _ = rx => {
                    cancelled = true;
                    None
                }
                res = proc.wait_with_timeout(recipe.timeout) => match res {
                    Ok(st) => st,
                    Err(e) => {
                        let st = proc.terminate_and_confirm(Duration::from_millis(500)).await;
                        return Ok(TreeExecOutput {
                            confirmed_stopped: st == ProcessState::Stopped,
                            ..infra_error(format!("waiting for the verify process failed: {e}"))
                        });
                    }
                }
            }
        }
        None => match proc.wait_with_timeout(recipe.timeout).await {
            Ok(st) => st,
            Err(e) => {
                let st = proc.terminate_and_confirm(Duration::from_millis(500)).await;
                return Ok(TreeExecOutput {
                    confirmed_stopped: st == ProcessState::Stopped,
                    ..infra_error(format!("waiting for the verify process failed: {e}"))
                });
            }
        },
    };
    let exit_code = status_opt.as_ref().and_then(|s| s.code());
    let mut detail = None;
    let (mut outcome, confirmed_stopped) = match status_opt {
        Some(status) => {
            if status.success() {
                (TerminalVerifyOutcome::Passed, true)
            } else {
                (TerminalVerifyOutcome::Failed, true)
            }
        }
        None if cancelled => {
            let st = proc.terminate_and_confirm(Duration::from_millis(500)).await;
            detail = Some("cancelled".to_string());
            (TerminalVerifyOutcome::InfraError, st == ProcessState::Stopped)
        }
        None => {
            let st = proc.terminate_and_confirm(Duration::from_millis(500)).await;
            detail = Some(format!("timed out after {}s", recipe.timeout.as_secs()));
            (TerminalVerifyOutcome::InfraError, st == ProcessState::Stopped)
        }
    };

    let stdout = match stdout_task {
        Some(h) => tokio::time::timeout(Duration::from_millis(250), h)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default(),
        None => String::new(),
    };
    let stderr = match stderr_task {
        Some(h) => tokio::time::timeout(Duration::from_millis(200), h)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default(),
        None => String::new(),
    };

    if outcome == TerminalVerifyOutcome::Failed && is_sandbox_launch_failure(exit_code, &stderr) {
        outcome = TerminalVerifyOutcome::InfraError;
        detail = Some(format!("sandbox could not start '{}'", recipe.program));
    }

    Ok(TreeExecOutput {
        outcome,
        stdout,
        stderr,
        confirmed_stopped,
        detail,
    })
}

/// Validates a repo-relative subpackage directory preserving original case (git objects are
/// case-sensitive, R1-02). Rejects absolute paths and `..` traversal.
fn normalize_relative_dir_preserve_case(raw: &str) -> Option<String> {
    let replaced = raw.replace('\\', "/");
    if replaced.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in replaced.split('/') {
        match seg {
            "" | "." => continue,
            ".." => return None,
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

/// Extracts the package directory containing the `package.json` whose scripts a package-manager
/// verification command invokes:
/// - `Ok(None)` when the command is not a package-manager recipe (skip script audit).
/// - `Ok(Some(None))` / `Ok(Some(Some(dir)))` for a valid package-manager recipe.
/// - `Err(reason)` when the package directory is unsafe (e.g. contains `..` or is absolute),
///   causing verification to fail closed instead of bypassing the audit (R1-02).
fn package_json_dir_for_recipe(
    recipe: &VerificationRecipe,
) -> Result<Option<Option<String>>, String> {
    let base = Path::new(&recipe.program)
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase());
    let Some(base) = base else {
        return Ok(None);
    };
    if !matches!(base.as_str(), "npm" | "pnpm" | "yarn" | "bun") {
        return Ok(None);
    }
    let mut subpkg: Option<String> = None;
    let mut i = 0;
    while i < recipe.args.len() {
        let arg = recipe.args[i].as_str();
        if matches!(arg, "--prefix" | "--dir" | "--cwd" | "-C") {
            if let Some(val) = recipe.args.get(i + 1) {
                subpkg = Some(val.trim().to_string());
                i += 2;
                continue;
            }
        } else if let Some(val) = arg
            .strip_prefix("--prefix=")
            .or_else(|| arg.strip_prefix("--dir="))
            .or_else(|| arg.strip_prefix("--cwd="))
        {
            subpkg = Some(val.trim().to_string());
        }
        i += 1;
    }
    if let Some(ref d) = subpkg {
        let norm = normalize_relative_dir_preserve_case(d)
            .ok_or_else(|| format!("unsafe package directory `{d}` in verification recipe"))?;
        return Ok(Some(if norm.is_empty() { None } else { Some(norm) }));
    }
    Ok(Some(None))
}

/// Rejects candidate trees that modify, add, or delete `package.json` `"scripts"` for a
/// package-manager verification recipe (R1-02 / T7). Dependencies remain editable.
fn check_package_scripts_unchanged(
    private_integration_repo: &Path,
    base_oid: &str,
    tree_oid: &str,
    recipe: &VerificationRecipe,
) -> Option<String> {
    let subpkg_opt = match package_json_dir_for_recipe(recipe) {
        Ok(Some(dir)) => dir,
        Ok(None) => return None,
        Err(reason) => return Some(reason),
    };
    let mut rel_paths = BTreeSet::new();
    rel_paths.insert("package.json".to_string());
    if let Some(sub) = subpkg_opt {
        rel_paths.insert(format!("{sub}/package.json"));
    }
    // Also inspect any package.json changed between base_oid and tree_oid (catches case variants
    // and workspace subpackages).
    if let Ok(changed) = git_stdout(
        private_integration_repo,
        GitOpClass::ReadOnly,
        &["diff", "--name-only", base_oid, tree_oid],
    ) {
        for line in changed.lines() {
            let trimmed = line.trim();
            if trimmed.eq_ignore_ascii_case("package.json")
                || trimmed.to_ascii_lowercase().ends_with("/package.json")
            {
                rel_paths.insert(trimmed.to_string());
            }
        }
    }
    let read_scripts = |oid: &str, rel: &str| -> Result<Option<serde_json::Value>, String> {
        let spec = format!("{oid}:{rel}");
        // Distinguish missing file (`cat-file -e` fails) from malformed content.
        if git_stdout(
            private_integration_repo,
            GitOpClass::ReadOnly,
            &["cat-file", "-e", &spec],
        )
        .is_err()
        {
            return Ok(None);
        }
        let text = git_stdout(
            private_integration_repo,
            GitOpClass::ReadOnly,
            &["cat-file", "blob", &spec],
        )
        .map_err(|e| format!("failed to read {rel}: {e}"))?;
        let parsed: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| format!("invalid JSON in {rel}: {e}"))?;
        Ok(parsed.get("scripts").cloned())
    };
    for rel in rel_paths {
        let base_scripts = match read_scripts(base_oid, &rel) {
            Ok(v) => v,
            Err(e) => return Some(e),
        };
        let cand_scripts = match read_scripts(tree_oid, &rel) {
            Ok(v) => v,
            Err(e) => return Some(e),
        };
        if base_scripts != cand_scripts {
            return Some(format!(
                "candidate modified verification scripts in `{rel}`"
            ));
        }
    }
    None
}

/// Crate-internal lock-free sandboxed verification execution (caller acquires/finalizes heavy permit under lock — F-21).
#[allow(dead_code)]
pub(crate) async fn execute_sandboxed_verification_without_permit(
    binding: CandidateBinding,
    private_integration_repo: &Path,
    recipe: &VerificationRecipe,
    sandbox: &dyn SandboxProvider,
    verification_id: String,
) -> Result<VerificationExecutionResult, KernelError> {
    execute_sandboxed_verification_without_permit_cancellable(
        binding,
        private_integration_repo,
        recipe,
        sandbox,
        verification_id,
        None,
    )
    .await
}

/// Cancellable variant of [`execute_sandboxed_verification_without_permit`].
/// Terminates and confirms the subprocess stopped before returning when `cancel_rx` fires.
pub(crate) async fn execute_sandboxed_verification_without_permit_cancellable(
    binding: CandidateBinding,
    private_integration_repo: &Path,
    recipe: &VerificationRecipe,
    sandbox: &dyn SandboxProvider,
    verification_id: String,
    cancel_rx: Option<&mut tokio::sync::oneshot::Receiver<()>>,
) -> Result<VerificationExecutionResult, KernelError> {
    let base_oid = binding.base_oid.as_str();
    let tree_oid = binding.tree_oid.as_str();
    // The recipe runs on `tree_oid` while the merge advances to `head_oid`: they must be the same
    // content, whatever the caller recorded.
    let head_tree = git_stdout(
        private_integration_repo,
        GitOpClass::ReadOnly,
        &["rev-parse", &format!("{}^{{tree}}", binding.head_oid)],
    )?;
    if head_tree.trim() != tree_oid || recipe.recipe_hash != binding.recipe_hash {
        return Err(KernelError::VerificationRejected(
            "candidate commit, tree and recipe do not belong together".to_string(),
        ));
    }
    if let Some(reason) = check_package_scripts_unchanged(
        private_integration_repo,
        base_oid,
        tree_oid,
        recipe,
    ) {
        return Ok(VerificationExecutionResult {
            verification_id,
            outcome: TerminalVerifyOutcome::Failed,
            verified: None,
            evidence_summary: format!("anti-tamper: {reason}"),
            anti_tamper_reasons: vec![reason],
            confirmed_stopped: true,
        });
    }
    let mut cancel_rx = cancel_rx;
    let exec = execute_recipe_on_tree_cancellable(
        private_integration_repo,
        tree_oid,
        recipe,
        sandbox,
        cancel_rx.as_deref_mut(),
    )
    .await?;
    let mut outcome = exec.outcome;
    let mut confirmed_stopped = exec.confirmed_stopped;
    let mut baseline_note = String::new();

    // N4: Skip baseline rerun when candidate verification was cancelled by the human.
    let was_cancelled = exec.detail.as_deref() == Some("cancelled");

    // Baseline rerun on candidate failure: only classify Flaky if baseline ALSO fails cleanly
    // (NOT InfraError) AND candidate did not introduce additional distinct failure signatures.
    if !was_cancelled && outcome == TerminalVerifyOutcome::Failed && recipe.baseline_rerun_on_failure {
        if let Ok(base_tree_oid) = git_stdout(
            private_integration_repo,
            GitOpClass::ReadOnly,
            &["rev-parse", &format!("{base_oid}^{{tree}}")],
        ) {
            let base_exec = execute_recipe_on_tree_cancellable(
                private_integration_repo,
                &base_tree_oid,
                recipe,
                sandbox,
                cancel_rx,
            )
            .await?;
            confirmed_stopped = confirmed_stopped && base_exec.confirmed_stopped;
            match base_exec.outcome {
                TerminalVerifyOutcome::Failed => {
                    let cand_sigs = extract_failure_signatures(&exec.stdout, &exec.stderr);
                    let base_sigs =
                        extract_failure_signatures(&base_exec.stdout, &base_exec.stderr);
                    let same_or_subset = if cand_sigs.is_empty() && base_sigs.is_empty() {
                        exec.stderr.trim() == base_exec.stderr.trim()
                    } else {
                        !base_sigs.is_empty() && cand_sigs.is_subset(&base_sigs)
                    };
                    if same_or_subset {
                        outcome = TerminalVerifyOutcome::Flaky;
                        baseline_note = ", baseline_rerun=matching_failure->Flaky".to_string();
                    } else {
                        baseline_note = ", baseline_rerun=distinct_regression->Failed".to_string();
                    }
                }
                TerminalVerifyOutcome::InfraError => {
                    outcome = TerminalVerifyOutcome::InfraError;
                    baseline_note = ", baseline_rerun=InfraError".to_string();
                }
                TerminalVerifyOutcome::Passed | TerminalVerifyOutcome::Flaky => {
                    baseline_note = ", baseline_rerun=passed".to_string();
                }
            }
        }
    }

    let observed_tests = parse_observed_test_count(&exec.stdout);
    let mut anti_tamper_reasons = Vec::new();
    if outcome == TerminalVerifyOutcome::Passed {
        let count_report =
            inspect_anti_tampering("", &[], &[], recipe.min_test_count, observed_tests);
        anti_tamper_reasons.extend(count_report.reasons);
    }

    let env_id = format!("{:?}:{}", sandbox.tier(), sandbox.capabilities().provider_name);
    let verified = if outcome == TerminalVerifyOutcome::Passed && anti_tamper_reasons.is_empty() {
        VerifiedCandidate::mint_from_kernel_verification(
            outcome,
            binding.clone(),
            env_id.clone(),
            verification_id.clone(),
        )
        .ok()
    } else {
        None
    };

    let detail_part = exec
        .detail
        .map(|d| format!(", detail={d}"))
        .unwrap_or_default();
    let failure_snippet = if outcome != TerminalVerifyOutcome::Passed {
        let excerpt = failure_excerpt(&exec.stdout, &exec.stderr);
        if excerpt.is_empty() {
            String::new()
        } else {
            format!(", output=\n{excerpt}")
        }
    } else {
        String::new()
    };
    let count_part = observed_tests
        .map(|n| format!(", tests_passed={n}"))
        .unwrap_or_default();

    Ok(VerificationExecutionResult {
        verification_id,
        outcome,
        evidence_summary: format!(
            "outcome={outcome:?}, env={env_id}{count_part}{baseline_note}{detail_part}{failure_snippet}"
        ),
        verified,
        anti_tamper_reasons,
        confirmed_stopped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anti_tamper_detects_skip_markers_recipe_edits_and_count_drop() {
        let diff = "+#[ignore = \"skip\"]\n+fn test_skipped() {}\n-fn old() {}\n+it.skip('foo', () => {})\n";
        let report = inspect_anti_tampering(
            diff,
            &["src/lib.rs".into(), ".github/workflows/ci.yml".into()],
            &["scripts/custom-verify.sh".into()],
            Some(10),
            Some(4),
        );
        assert!(report.suspicious);
        assert!(report.reasons.iter().any(|r| r.contains("#[ignore")));
        assert!(report.reasons.iter().any(|r| r.contains(".skip(")));
        assert!(report.reasons.iter().any(|r| r.contains(".github/workflows/ci.yml")));
        // Bonus F-24: `exit(1)` must NOT trigger false-positive `xit(` match
        let clean_diff = "+    std::process::exit(1);\n";
        assert!(!inspect_anti_tampering(clean_diff, &[], &[], None, None).suspicious);
        let xit_diff = "+  xit('disabled test', () => {});\n";
        assert!(inspect_anti_tampering(xit_diff, &[], &[], None, None).suspicious);
    }

    #[test]
    fn anti_tamper_ignores_platform_conditions_iterators_docs_and_new_runner_configs() {
        let suspicious = |line: &str| {
            inspect_anti_tampering(&format!("+{line}\n"), &[], &[], None, None).suspicious
        };
        for harmless in [
            "@unittest.skipIf(os.name == \"nt\", \"no such permissions\")",
            "@unittest.skipUnless(HAS_CHROME, \"needs Chrome\")",
            "@pytest.mark.skipif(sys.platform == \"win32\", reason=\"posix\")",
            "let rest = items.iter().skip(1);",
            "rows.skip(count)",
            "rows.skip(first)",
        ] {
            assert!(!suspicious(harmless), "{harmless}");
        }
        for disabled in [
            "@unittest.skip(\"later\")",
            "@pytest.mark.skip",
            "pytest.skip(f\"later {x}\")",
            "test.skip('adds', () => {})",
            "describe.skip(`all`, () => {})",
            "t.Skip()",
        ] {
            assert!(suspicious(disabled), "{disabled}");
        }
        let doc = "diff --git a/README.md b/README.md\n+++ b/README.md\n+Do not use test.skip here\n";
        assert!(!inspect_anti_tampering(doc, &["README.md".into()], &[], None, None).suspicious);

        let config = |mode: &str| {
            let diff = format!(
                "diff --git a/vitest.config.ts b/vitest.config.ts\n{mode}+++ b/vitest.config.ts\n+x\n"
            );
            inspect_anti_tampering(&diff, &["vitest.config.ts".into()], &[], None, None).suspicious
        };
        assert!(!config("new file mode 100644\n--- /dev/null\n"));
        assert!(config("--- a/vitest.config.ts\n"));
    }

    #[test]
    fn parse_test_count_handles_structured_runner_summaries() {
        assert_eq!(
            parse_observed_test_count("test result: ok. 12 passed; 0 failed; 0 ignored"),
            Some(12)
        );
        assert_eq!(
            parse_observed_test_count("Tests:       7 passed, 7 total\n"),
            Some(7)
        );
        assert_eq!(
            parse_observed_test_count("--- PASS: TestA (0.00s)\n--- PASS: TestB (0.00s)\n"),
            Some(2)
        );
        // Arbitrary spoofed echo lines must NOT inflate test counts
        assert_eq!(parse_observed_test_count("TESTS_PASSED=999\n"), None);
    }

    #[tokio::test]
    async fn head_and_tail_reader_keeps_final_summary_lines() {
        let mut big = "noise line\n".repeat(5_000);
        big.push_str("test result: ok. 7 passed; 0 failed\n");
        let out = read_head_and_tail(big.as_bytes(), 1024).await;
        assert!(out.len() < 2 * 1024 + 64);
        assert!(out.contains("[output omitted]"));
        assert_eq!(parse_observed_test_count(&out), Some(7));
        assert_eq!(read_head_and_tail("short".as_bytes(), 1024).await, "short");
    }

    #[test]
    fn failure_excerpt_keeps_newlines_and_both_streams() {
        let stdout = format!("{}---- my_test stdout ----\nassertion failed", "x\n".repeat(9_000));
        let excerpt = failure_excerpt(&stdout, "error: test failed\nto rerun pass `--lib`");
        assert!(excerpt.len() <= MAX_EVIDENCE_EXCERPT_BYTES + 1);
        assert!(excerpt.contains("---- my_test stdout ----\nassertion failed\nerror: test failed"));
    }

    #[test]
    fn sandbox_launch_failure_requires_exit_71_and_sandbox_exec_message() {
        let msg = "sandbox-exec: execvp() of 'cargo' failed: No such file or directory";
        assert!(is_sandbox_launch_failure(Some(71), msg));
        assert!(!is_sandbox_launch_failure(Some(1), msg));
        assert!(!is_sandbox_launch_failure(Some(71), "test failed"));
        assert!(!is_sandbox_launch_failure(None, msg));
    }

    fn git_cmd(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    #[test]
    fn entry_closure_tracks_npm_scripts_configs_and_fails_closed_on_opaque_cmds() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        git_cmd(repo, &["init", "-b", "main"]);
        git_cmd(repo, &["config", "user.name", "Test"]);
        git_cmd(repo, &["config", "user.email", "t@local"]);
        std::fs::create_dir_all(repo.join("scripts")).unwrap();
        std::fs::write(repo.join("scripts/test.js"), "console.log('ok');\n").unwrap();
        std::fs::write(repo.join("scripts/helper.sh"), "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::write(repo.join("vitest.config.ts"), "export default {};\n").unwrap();
        std::fs::write(
            repo.join("package.json"),
            r#"{
  "name": "demo",
  "scripts": {
    "test": "npm run inner && node scripts/test.js",
    "inner": "sh ./scripts/helper.sh",
    "vt": "vitest run",
    "opaque": "node -e \"console.log(1)\"",
    "piped": "node scripts/test.js | cat",
    "envexp": "node $TARGET",
    "missing": "node scripts/nope.js",
    "envpfx": "FOO=1 node scripts/test.js"
  }
}"#,
        )
        .unwrap();
        git_cmd(repo, &["add", "."]);
        git_cmd(repo, &["commit", "-m", "init"]);
        let base_oid = git_cmd(repo, &["rev-parse", "HEAD"]);

        let test_recipe =
            VerificationRecipe::new("npm", vec!["test".into()], Duration::from_secs(10), Some(1));
        let closure = compute_recipe_entry_closure(repo, &base_oid, &test_recipe)
            .expect("chained npm script closure should resolve");
        assert_eq!(
            closure,
            vec![
                ".npmrc".to_string(),
                "package.json".to_string(),
                "scripts/helper.sh".to_string(),
                "scripts/test.js".to_string(),
            ]
        );
        // Candidate tampering with scripts/test.js must be caught.
        assert!(matches!(
            check_auto_merge_anti_tamper(
                "",
                &["scripts/test.js".into()],
                &[],
                Some(1),
                Some(1),
                Some(&closure),
            ),
            AutoMergeTamperStatus::Manual(_)
        ));

        let vt_recipe = VerificationRecipe::new(
            "npm",
            vec!["run".into(), "vt".into()],
            Duration::from_secs(10),
            Some(1),
        );
        let vt_closure = compute_recipe_entry_closure(repo, &base_oid, &vt_recipe)
            .expect("vitest script closure should resolve");
        assert!(vt_closure.contains(&"package.json".to_string()));
        assert!(vt_closure.contains(&"vitest.config.ts".to_string()));
        assert!(vt_closure.contains(&"vitest.config.js".to_string()));
        // F-07: Newly created auto-discovered vitest config must be caught.
        assert!(matches!(
            check_auto_merge_anti_tamper(
                "",
                &["vitest.config.js".into()],
                &[],
                Some(1),
                Some(1),
                Some(&vt_closure),
            ),
            AutoMergeTamperStatus::Manual(_)
        ));

        for bad in ["opaque", "piped", "envexp", "missing", "envpfx"] {
            let r = VerificationRecipe::new(
                "npm",
                vec!["run".into(), bad.into()],
                Duration::from_secs(10),
                Some(1),
            );
            assert_eq!(
                compute_recipe_entry_closure(repo, &base_oid, &r),
                None,
                "script `{bad}` must fail closed"
            );
        }
    }

    #[test]
    fn entry_closure_tracks_cargo_workspace_and_fails_closed_on_globs() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        git_cmd(repo, &["init", "-b", "main"]);
        git_cmd(repo, &["config", "user.name", "Test"]);
        git_cmd(repo, &["config", "user.email", "t@local"]);
        std::fs::create_dir_all(repo.join(".cargo")).unwrap();
        std::fs::create_dir_all(repo.join("crates/a")).unwrap();
        std::fs::write(repo.join(".cargo/config.toml"), "[build]\n").unwrap();
        std::fs::write(repo.join("Cargo.lock"), "version = 3\n").unwrap();
        std::fs::write(repo.join("build.rs"), "fn main() {}\n").unwrap();
        std::fs::write(
            repo.join("Cargo.toml"),
            "[workspace]\nmembers = [\n  \"crates/a\",\n]\n",
        )
        .unwrap();
        std::fs::write(
            repo.join("crates/a/Cargo.toml"),
            "[package]\nname = \"a\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(repo.join("crates/a/build.rs"), "fn main() {}\n").unwrap();
        git_cmd(repo, &["add", "."]);
        git_cmd(repo, &["commit", "-m", "init"]);
        let base_oid = git_cmd(repo, &["rev-parse", "HEAD"]);

        let recipe =
            VerificationRecipe::new("cargo", vec!["test".into()], Duration::from_secs(10), Some(1));
        let cargo_closure = compute_recipe_entry_closure(repo, &base_oid, &recipe)
            .expect("cargo workspace closure should resolve");
        for expected in [
            ".cargo/config.toml",
            ".cargo/config",
            "Cargo.lock",
            "Cargo.toml",
            "build.rs",
            "crates/a/.cargo/config.toml",
            "crates/a/.cargo/config",
            "crates/a/Cargo.toml",
            "crates/a/build.rs",
        ] {
            assert!(
                cargo_closure.contains(&expected.to_string()),
                "missing `{expected}` in {cargo_closure:?}"
            );
        }

        // Glob workspace members must fail closed (None).
        std::fs::write(
            repo.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\n",
        )
        .unwrap();
        git_cmd(repo, &["add", "Cargo.toml"]);
        git_cmd(repo, &["commit", "-m", "glob"]);
        let glob_oid = git_cmd(repo, &["rev-parse", "HEAD"]);
        assert_eq!(compute_recipe_entry_closure(repo, &glob_oid, &recipe), None);
    }
}
