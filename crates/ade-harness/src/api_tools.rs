use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use std::sync::Arc;
use ade_proto::{
    AttemptId, DelegationGen, SandboxTier, SpawnWorkerOutcome, SpecialistSpec,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::process::Command;

use crate::driver::DriverRole;
use crate::mcp_hub::{call_mcp_tool, probe_mcp_server, McpServerSpec};
use crate::sandbox::{select_sandbox_strict, CommandSpec};

pub const MAX_READ_FILE_BYTES: usize = 32 * 1024;
pub const MAX_WRITE_FILE_BYTES: usize = 256 * 1024;
pub const MAX_LIST_FILES_ENTRIES: usize = 200;
pub const MAX_SEARCH_HITS: usize = 50;
pub const MAX_SHELL_OUTPUT_BYTES: usize = 16 * 1024;
pub const SHELL_TIMEOUT_SECS: u64 = 1_800;
pub const MCP_PROBE_TIMEOUT_SECS: u64 = 5;
pub const MCP_CALL_TIMEOUT_SECS: u64 = 600;

const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    ".next",
    ".turbo",
    ".cache",
];

#[derive(Clone, Debug)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub mcp_route: Option<(McpServerSpec, String)>,
}

#[derive(Clone, Debug)]
pub struct ToolCallRequest {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

/// Acyclic bridge allowing `ade-harness` tools to request privileged delegation from `ade-kernel`.
/// Caller identity (`ActorToolCaller`) is bound exclusively by the host bridge, NEVER by LLM JSON (A04/F08).
pub trait KernelToolBridge: Send + Sync + std::fmt::Debug {
    fn spawn_worker(
        &self,
        call_id: &str,
        prompt: String,
        specialist: Option<SpecialistSpec>,
        persist_bot_proposal: bool,
    ) -> Result<SpawnWorkerOutcome, String>;

    /// Runs one of [`BRIDGE_TOOLS`]. Only `spawn_workers` yields the turn on success.
    fn call_bridge_tool(
        &self,
        name: &str,
        _arguments: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        Err(format!("tool '{name}' is not available"))
    }
}

/// Bridge tools offered to API turns next to `spawn_worker`.
pub const BRIDGE_TOOLS: [&str; 15] = [
    "read_interruptions",
    "resume_interrupted",
    "abandon_interrupted",
    "propose_rule_from_action",
    "ask_human",
    "complete_turn",
    "continue_turn",
    "propose_autonomy_grant",
    "ask_teammate",
    "spawn_workers",
    "create_bot",
    "request_host_command",
    "hand_over_files",
    "set_goal",
    "measure",
];

/// Specifications shared by the in-process bridge and the MCP bridge.
pub fn bridge_tool_specs() -> Vec<(&'static str, &'static str, serde_json::Value)> {
    let target = json!({
        "attempt_id": { "type": "integer", "description": "Interrupted attempt" },
        "interruption_id": { "type": "integer", "description": "From read_interruptions" }
    });
    let mut with_note = target.clone();
    with_note["note"] = json!({
        "type": "string",
        "description": "Optional advice for the resumed turn, such as a changed approach"
    });
    vec![
        (
            BRIDGE_TOOLS[0],
            "List interrupted attempts that you dispatched and may resume, with the recorded facts: exit status, reason, retry time, unresolved effects, workspace state, budget, and resume count. Read-only.",
            json!({ "type": "object", "properties": {} }),
        ),
        (
            BRIDGE_TOOLS[1],
            "Give one interrupted attempt another turn in its preserved workspace and session. Refused before not_before_ms, after 3 resumes without progress, while an external effect is unresolved, or without budget. If it is your child worker, you wait for it after your turn ends.",
            json!({ "type": "object", "properties": with_note, "required": ["attempt_id", "interruption_id"] }),
        ),
        (
            BRIDGE_TOOLS[2],
            "Give up one interrupted attempt that you dispatched. It cannot be resumed afterwards.",
            json!({ "type": "object", "properties": target, "required": ["attempt_id", "interruption_id"] }),
        ),
        (
            BRIDGE_TOOLS[3],
            "Ask the human to always allow one action that you requested in this attempt and that a human already approved. You only name the request; the kernel derives the exact rule. Refused after you read external content, for a rule the human rejected before, or while 3 of your proposals wait. The approved action is not repeated.",
            json!({
                "type": "object",
                "properties": {
                    "request_id": { "type": "integer", "description": "Your approved request" }
                },
                "required": ["request_id"]
            }),
        ),
        (
            BRIDGE_TOOLS[4],
            "Ask the user one question that only they can decide, with optional choices and a recommended option. End your turn afterwards; you continue with the answer.",
            json!({
                "type": "object",
                "properties": {
                    "question": { "type": "string" },
                    "options": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "label": { "type": "string" },
                                "effect": { "type": "string" },
                                "future_tradeoff": { "type": "string" }
                            },
                            "required": ["id", "label"]
                        }
                    },
                    "recommended": { "type": "string" }
                },
                "required": ["question"]
            }),
        ),
        (
            BRIDGE_TOOLS[5],
            "Optional. Ending your turn already completes the task.",
            json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["non_code", "code_candidate"] }
                },
                "required": ["kind"]
            }),
        ),
        (
            BRIDGE_TOOLS[6],
            "Optional. Asks for another turn when you must stop before the task is done.",
            json!({
                "type": "object",
                "properties": {}
            }),
        ),
        (
            BRIDGE_TOOLS[7],
            "Propose a natural-language soft autonomy preference for the human to confirm or reject. Refused when tainted or when 3 proposals are already waiting.",
            json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string" }
                },
                "required": ["text"]
            }),
        ),
        (
            BRIDGE_TOOLS[8],
            "Ask a teammate Bot a read-only question. Does not delegate write authority.",
            json!({
                "type": "object",
                "properties": {
                    "bot_id": { "type": "string" },
                    "question": { "type": "string" }
                },
                "required": ["bot_id", "question"]
            }),
        ),
        (
            BRIDGE_TOOLS[9],
            "Assign one or more tasks to teammates. They run in parallel, each in a copy of your current files. Your turn ends immediately and continues when all of them are done; their files are then merged into your workspace. A teammate does not see this conversation, so each prompt must state the goal, the relevant files, the files it may change, and what to report.",
            json!({
                "type": "object",
                "properties": {
                    "workers": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": { "type": "string", "description": "Short task name the user sees" },
                                "prompt": { "type": "string" },
                                "bot_id": { "type": "string", "description": "Teammate from list_team or create_bot" }
                            },
                            "required": ["title", "prompt", "bot_id"]
                        }
                    }
                },
                "required": ["workers"]
            }),
        ),
        (
            BRIDGE_TOOLS[10],
            "Add a permanent teammate when nobody in list_team fits a role the task needs. Returns its bot_id. It never gets more access than you have.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Short display name in the user's language" },
                    "role": { "type": "string", "description": "Job title in the user's language" },
                    "instructions": { "type": "string", "description": "How this teammate works and what it is responsible for" },
                    "driver": { "type": "string", "description": "claude, codex, agy, opencode or pi. Defaults to yours." },
                    "model": { "type": "string", "description": "Optional model ID for that driver" }
                },
                "required": ["name", "role", "instructions"]
            }),
        ),
        (
            BRIDGE_TOOLS[11],
            if cfg!(windows) {
                "Ask the user to approve one command that installs software or changes their computer, for example `winget install ffmpeg`. Windows PowerShell 5.1 runs it, so join commands with `;`, not `&&`. The user sees the exact command and your reason. End your turn afterwards; you continue with its output."
            } else {
                "Ask the user to approve one shell command that must run outside the sandbox on their computer, for example `brew install ffmpeg`. The user sees the exact command and your reason. End your turn afterwards; you continue with its output."
            },
            json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "One line, non-interactive, without sudo" },
                    "reason": { "type": "string", "description": "Why it is needed and what it changes, in the user's language" }
                },
                "required": ["command", "reason"]
            }),
        ),
        (
            BRIDGE_TOOLS[12],
            "Hand over files as the result of this task, such as a video, a picture or a document. They leave your workspace and are not merged into the project, so use it for results that are no code. Whoever gave the task gets them, also on another device. An older file of the same name is replaced.",
            json!({
                "type": "object",
                "properties": {
                    "files": { "type": "array", "items": { "type": "string" }, "description": "Paths in your workspace" }
                },
                "required": ["files"]
            }),
        ),
        (
            BRIDGE_TOOLS[13],
            "For a task that improves something measurable, such as speed, size, a pass rate or a score: fix once what is measured. Tomo runs the command now and after each of your tries. It cannot be changed later. If the command fails, nothing is set, so repair it and call this again.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "What is measured, a few plain words in the user's language, such as: time of a search" },
                    "command": { "type": "string", "description": "Shell command, run in your workspace. Its last line ends with the number. It includes a build if one is needed" },
                    "better": { "type": "string", "enum": ["lower", "higher"] },
                    "unit": { "type": "string", "description": "Such as ms, KB or %" },
                    "target": { "type": "number", "description": "The value that was agreed with the user, if any" },
                    "least": { "type": "number", "description": "Smallest change that counts. Default: how much the first runs differ" },
                    "runs": { "type": "integer", "description": "How often the command runs each time, 1 to 9; the middle value counts. Use 3 or more for times" },
                    "locked": { "type": "array", "items": { "type": "string" }, "description": "Files and folders that measure: the script, its data, tests. They stay as they are now" }
                },
                "required": ["name", "command", "better"]
            }),
        ),
        (
            BRIDGE_TOOLS[14],
            "Measure what you changed since the best state. Better: it stays and becomes the best state. Not better: your files go back to the best state, so never undo a try yourself. Put one idea into each try. Without arguments, it waits for a measurement that is still running.",
            json!({
                "type": "object",
                "properties": {
                    "note": { "type": "string", "description": "One sentence for the user, in their language: what you changed and why it should help" },
                    "drop": { "type": "boolean", "description": "Give this try up without measuring, for example because it cannot work" }
                }
            }),
        ),
    ]
}

/// LLM-facing tool arguments for `spawn_worker` (any `caller` field supplied by a model is ignored).
#[derive(Debug, Deserialize)]
struct SpawnWorkerToolArgs {
    prompt: String,
    #[serde(default)]
    specialist: Option<SpecialistSpec>,
    #[serde(default)]
    persist_bot_proposal: bool,
}

/// Distinguishes a normal completed turn from one yielded immediately upon worker spawn (v2.1 E2/F05).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnOutcome {
    Completed,
    Yielded {
        child_attempt_id: AttemptId,
        delegation_gen: DelegationGen,
    },
}

#[derive(Clone, Debug)]
pub struct ToolExecutionContext {
    pub work_dir: PathBuf,
    pub role: DriverRole,
    pub sandbox_tier: SandboxTier,
    pub kernel_port: Option<u16>,
    pub denied_read_paths: Vec<PathBuf>,
    /// Folders outside of `work_dir` that may be read, as those of skills.
    pub readable_paths: Vec<PathBuf>,
    pub auto_system_proxy: bool,
    pub proxy_env_overrides: BTreeMap<String, String>,
    pub kernel_bridge: Option<Arc<dyn KernelToolBridge>>,
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = s[..end].to_string();
    out.push_str("\n...[truncated]");
    out
}

/// A path to read: inside of `work_dir`, or inside of one of the folders that may be read besides.
fn resolve_readable_path(ctx: &ToolExecutionContext, raw: &str) -> Result<PathBuf, String> {
    let confined = resolve_confined_path(&ctx.work_dir, raw, &ctx.denied_read_paths, false);
    let Err(refused) = confined else { return confined };
    let real = |p: &Path| ade_proto::os::canonicalize(p).ok();
    let found = real(&ctx.work_dir.join(raw.trim())).filter(|path| {
        let within = |dirs: &[PathBuf]| dirs.iter().filter_map(|d| real(d)).any(|d| path.starts_with(d));
        within(&ctx.readable_paths) && !within(&ctx.denied_read_paths)
    });
    found.ok_or(refused)
}

/// Resolves a relative path strictly inside canonical `work_dir`.
/// Rejects `..`, absolute escapes, symlinks escaping `work_dir`, `.git/hooks`, and `denied_read_paths`.
pub fn resolve_confined_path(
    work_dir: &Path,
    rel: &str,
    denied_read_paths: &[PathBuf],
    allow_missing_leaf: bool,
) -> Result<PathBuf, String> {
    let trimmed = rel.trim();
    if trimmed.is_empty() || trimmed == "." {
        return work_dir
            .canonicalize()
            .map_err(|e| format!("failed to canonicalize work_dir: {e}"));
    }
    if trimmed.contains('\0') {
        return Err("path contains null byte".into());
    }
    let rel_path = Path::new(trimmed);
    if rel_path.is_absolute() {
        return Err("absolute paths are not allowed; use a path relative to work_dir".into());
    }
    let mut clean = PathBuf::new();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("path escape rejected: '{trimmed}'"));
            }
        }
    }
    let base = work_dir
        .canonicalize()
        .map_err(|e| format!("failed to canonicalize work_dir: {e}"))?;
    let joined = base.join(&clean);

    // Block .git/hooks and .git internals on write paths (and deny hooks even on read).
    let first_comp = clean
        .components()
        .next()
        .and_then(|c| c.as_os_str().to_str())
        .unwrap_or("");
    // APFS and NTFS ignore letter case, so `.GIT/config` is the same file.
    if first_comp.eq_ignore_ascii_case(".git") {
        if allow_missing_leaf {
            return Err("modifying files inside .git is forbidden".into());
        }
        let second_comp = clean
            .components()
            .nth(1)
            .and_then(|c| c.as_os_str().to_str())
            .unwrap_or("");
        if second_comp.eq_ignore_ascii_case("hooks") || second_comp.eq_ignore_ascii_case("config") {
            return Err("accessing .git/hooks or .git/config is forbidden".into());
        }
    }

    let resolved = if joined.exists() {
        joined
            .canonicalize()
            .map_err(|e| format!("failed to resolve '{trimmed}': {e}"))?
    } else if allow_missing_leaf {
        // Walk up to the deepest existing ancestor and verify it stays inside `base`.
        let mut cursor = joined.as_path();
        let mut tail = Vec::new();
        loop {
            if cursor.exists() {
                let canon_ancestor = cursor
                    .canonicalize()
                    .map_err(|e| format!("failed to resolve ancestor of '{trimmed}': {e}"))?;
                if !canon_ancestor.starts_with(&base) {
                    return Err(format!("path escapes work_dir: '{trimmed}'"));
                }
                let mut rebuilt = canon_ancestor;
                for seg in tail.into_iter().rev() {
                    rebuilt.push(seg);
                }
                break rebuilt;
            }
            let Some(name) = cursor.file_name() else {
                return Err(format!("path escapes work_dir: '{trimmed}'"));
            };
            tail.push(name.to_os_string());
            let Some(parent) = cursor.parent() else {
                return Err(format!("path escapes work_dir: '{trimmed}'"));
            };
            cursor = parent;
        }
    } else {
        return Err(format!("file not found: '{trimmed}'"));
    };

    if !resolved.starts_with(&base) {
        return Err(format!("symlink or path escapes work_dir: '{trimmed}'"));
    }
    if allow_missing_leaf && resolved.starts_with(base.join(".git")) {
        return Err("modifying files inside .git is forbidden".into());
    }
    for denied in denied_read_paths {
        let canon_denied = ade_proto::os::canonicalize(denied).unwrap_or_else(|_| denied.clone());
        if resolved.starts_with(&canon_denied) {
            return Err(format!("access denied to protected path: '{trimmed}'"));
        }
    }
    Ok(resolved)
}

pub fn builtin_tool_definitions(role: DriverRole) -> Vec<ToolDefinition> {
    let mut tools = vec![
        ToolDefinition {
            name: "read_file".into(),
            description: "Read a UTF-8 text file inside the workspace, or in the folder of one of your skills, with optional 1-based line range.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path inside workspace, or the full path of a file of a skill" },
                    "start_line": { "type": "integer", "description": "Optional 1-based start line" },
                    "end_line": { "type": "integer", "description": "Optional 1-based end line (inclusive)" }
                },
                "required": ["path"]
            }),
            mcp_route: None,
        },
        ToolDefinition {
            name: "list_files".into(),
            description: "List files and directories inside the workspace (max depth 4, skips .git and node_modules).".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional relative subdirectory (default '.')" }
                }
            }),
            mcp_route: None,
        },
        ToolDefinition {
            name: "search_text".into(),
            description: "Case-insensitive substring search across text files in the workspace.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Text to search for" },
                    "path": { "type": "string", "description": "Optional relative subdirectory (default '.')" }
                },
                "required": ["query"]
            }),
            mcp_route: None,
        },
    ];

    if role == DriverRole::Coder {
        tools.push(ToolDefinition {
            name: "write_file".into(),
            description: "Write or overwrite a UTF-8 text file inside the workspace (creates parent dirs).".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path inside workspace" },
                    "content": { "type": "string", "description": "Full file content" }
                },
                "required": ["path", "content"]
            }),
            mcp_route: None,
        });
        tools.push(ToolDefinition {
            name: "run_shell".into(),
            description: "Run a command in the workspace with `sh` (30s timeout).".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command executed with sh -c" }
                },
                "required": ["command"]
            }),
            mcp_route: None,
        });
        tools.push(ToolDefinition {
            name: "spawn_worker".into(),
            description: "Delegate a subtask to a child worker attempt (immediately yields this turn until all children terminate).".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "prompt": { "type": "string", "description": "Task instructions for the child worker" },
                    "specialist": { "type": "object", "description": "Optional high-freedom SpecialistSpec override" },
                    "persist_bot_proposal": { "type": "boolean", "description": "Optional proposal for 1-click persistent Bot creation" }
                },
                "required": ["prompt"]
            }),
            mcp_route: None,
        });
        tools.extend(bridge_tool_specs().into_iter().map(
            |(name, description, input_schema)| ToolDefinition {
                name: name.into(),
                description: description.into(),
                input_schema,
                mcp_route: None,
            },
        ));
    }

    tools
}

fn sanitize_tool_segment(raw: &str) -> String {
    let out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        "tool".into()
    } else {
        out
    }
}

/// Discovers enabled MCP tools (Coder role only) and merges them with built-in tools.
pub async fn collect_turn_tools(
    role: DriverRole,
    mcp_servers: &[McpServerSpec],
    auto_system_proxy: bool,
    proxy_overrides: &BTreeMap<String, String>,
) -> Vec<ToolDefinition> {
    let mut defs = builtin_tool_definitions(role);
    if role != DriverRole::Coder || mcp_servers.is_empty() {
        return defs;
    }
    let timeout = Duration::from_secs(MCP_PROBE_TIMEOUT_SECS);
    for server in mcp_servers {
        let probe = probe_mcp_server(server, timeout, auto_system_proxy, proxy_overrides).await;
        if !probe.ok {
            continue;
        }
        let sid = sanitize_tool_segment(&server.id);
        for tool in probe.tools {
            let tname = sanitize_tool_segment(&tool.name);
            let full = format!("mcp__{sid}__{tname}");
            let truncated: String = full.chars().take(64).collect();
            defs.push(ToolDefinition {
                name: truncated,
                description: if tool.description.is_empty() {
                    format!("MCP tool {} from {}", tool.name, server.name)
                } else {
                    format!("[MCP:{}] {}", server.name, tool.description)
                },
                input_schema: tool.input_schema,
                mcp_route: Some((server.clone(), tool.name)),
            });
        }
    }
    defs
}

pub fn build_openai_tools_json(defs: &[ToolDefinition]) -> Value {
    let arr: Vec<Value> = defs
        .iter()
        .map(|d| {
            json!({
                "type": "function",
                "function": {
                    "name": d.name,
                    "description": d.description,
                    "parameters": d.input_schema,
                }
            })
        })
        .collect();
    Value::Array(arr)
}

pub fn build_anthropic_tools_json(defs: &[ToolDefinition]) -> Value {
    let arr: Vec<Value> = defs
        .iter()
        .map(|d| {
            json!({
                "name": d.name,
                "description": d.description,
                "input_schema": d.input_schema,
            })
        })
        .collect();
    Value::Array(arr)
}

pub fn build_gemini_tools_json(defs: &[ToolDefinition]) -> Value {
    let decls: Vec<Value> = defs
        .iter()
        .map(|d| {
            json!({
                "name": d.name,
                "description": d.description,
                "parameters": d.input_schema,
            })
        })
        .collect();
    json!([{ "functionDeclarations": decls }])
}

fn should_skip_dir(name: &str) -> bool {
    SKIP_DIRS.contains(&name)
}

fn walk_list_files(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > 4 || out.len() >= MAX_LIST_FILES_ENTRIES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<_> = entries.flatten().collect();
    items.sort_by_key(|e| e.file_name());
    for entry in items {
        if out.len() >= MAX_LIST_FILES_ENTRIES {
            break;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let rel = ade_proto::os::with_slashes(path.strip_prefix(root).unwrap_or(&path));
        if ft.is_dir() {
            if should_skip_dir(&name) {
                continue;
            }
            out.push(format!("{rel}/"));
            walk_list_files(root, &path, depth + 1, out);
        } else if ft.is_file() {
            out.push(rel);
        }
    }
}

fn walk_search_text(root: &Path, dir: &Path, depth: usize, needle_lower: &str, out: &mut Vec<String>) {
    if depth > 5 || out.len() >= MAX_SEARCH_HITS {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<_> = entries.flatten().collect();
    items.sort_by_key(|e| e.file_name());
    for entry in items {
        if out.len() >= MAX_SEARCH_HITS {
            break;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if should_skip_dir(&name) {
                continue;
            }
            walk_search_text(root, &path, depth + 1, needle_lower, out);
        } else if ft.is_file() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.len() > 512 * 1024 {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if bytes.contains(&0) {
                continue;
            }
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            let rel = ade_proto::os::with_slashes(path.strip_prefix(root).unwrap_or(&path));
            for (idx, line) in text.lines().enumerate() {
                if out.len() >= MAX_SEARCH_HITS {
                    break;
                }
                if line.to_ascii_lowercase().contains(needle_lower)
                    || line.to_lowercase().contains(needle_lower)
                {
                    let snippet: String = line.chars().take(180).collect();
                    out.push(format!("{rel}:{}: {snippet}", idx + 1));
                }
            }
        }
    }
}

pub async fn execute_tool_call(
    ctx: &ToolExecutionContext,
    defs: &[ToolDefinition],
    call: &ToolCallRequest,
) -> String {
    execute_tool_call_with_outcome(ctx, defs, call).await.0
}

/// Executes a tool call and reports optional `spawn_worker` yield metadata so the driver stops immediately (F05).
pub async fn execute_tool_call_with_outcome(
    ctx: &ToolExecutionContext,
    defs: &[ToolDefinition],
    call: &ToolCallRequest,
) -> (String, Option<(AttemptId, DelegationGen)>) {
    let Some(def) = defs.iter().find(|d| d.name == call.name) else {
        return (
            format!("error: unknown or disallowed tool '{}'", call.name),
            None,
        );
    };

    if let Some((ref server, ref remote_name)) = def.mcp_route {
        if ctx.role != DriverRole::Coder {
            return (
                "error: MCP tools are disabled in read-only review mode".into(),
                None,
            );
        }
        let out = match call_mcp_tool(
            server,
            remote_name,
            call.arguments.clone(),
            Duration::from_secs(MCP_CALL_TIMEOUT_SECS),
            ctx.auto_system_proxy,
            &ctx.proxy_env_overrides,
        )
        .await
        {
            Ok(out) => out,
            Err(e) => format!("error: {e}"),
        };
        return (out, None);
    }

    if call.name == "spawn_worker" {
        let Some(ref bridge) = ctx.kernel_bridge else {
            return (
                "error: spawn_worker requires an active kernel bridge".into(),
                None,
            );
        };
        let args: SpawnWorkerToolArgs = match serde_json::from_value(call.arguments.clone()) {
            Ok(a) => a,
            Err(e) => return (format!("error: invalid spawn_worker arguments: {e}"), None),
        };
        if args.prompt.trim().is_empty() {
            return ("error: spawn_worker prompt must not be empty".into(), None);
        }
        return match bridge.spawn_worker(
            &call.id,
            args.prompt,
            args.specialist,
            args.persist_bot_proposal,
        ) {
            Ok(outcome) => {
                let yielded = outcome
                    .yielded
                    .then_some((outcome.child_attempt_id, outcome.delegation_gen));
                let encoded = serde_json::to_string(&outcome)
                    .unwrap_or_else(|e| format!("error: failed to encode outcome: {e}"));
                (encoded, yielded)
            }
            Err(e) => (format!("error: spawn_worker rejected: {e}"), None),
        };
    }

    if BRIDGE_TOOLS.contains(&call.name.as_str()) {
        return match &ctx.kernel_bridge {
            Some(bridge) => match bridge.call_bridge_tool(&call.name, call.arguments.clone()) {
                Ok(val) => {
                    let yielded = if call.name == "spawn_workers" {
                        serde_json::from_value::<ade_proto::SpawnWorkersOutcome>(val.clone())
                            .ok()
                            .and_then(|o| {
                                o.child_attempt_ids
                                    .first()
                                    .copied()
                                    .map(|first| (first, o.delegation_gen))
                            })
                    } else {
                        None
                    };
                    (val.to_string(), yielded)
                }
                Err(e) => (format!("error: {e}"), None),
            },
            None => (
                format!("error: {} requires an active kernel bridge", call.name),
                None,
            ),
        };
    }

    let out = execute_builtin_non_worker(ctx, call).await;
    (out, None)
}

async fn execute_builtin_non_worker(
    ctx: &ToolExecutionContext,
    call: &ToolCallRequest,
) -> String {
    match call.name.as_str() {
        "read_file" => {
            let rel = call
                .arguments
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let start = call
                .arguments
                .get("start_line")
                .and_then(|v| v.as_u64())
                .unwrap_or(1)
                .max(1) as usize;
            let end = call
                .arguments
                .get("end_line")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            match resolve_readable_path(ctx, rel) {
                Ok(p) => match std::fs::read_to_string(&p) {
                    Ok(content) => {
                        let lines: Vec<&str> = content.lines().collect();
                        let s_idx = (start - 1).min(lines.len());
                        let e_idx = end.map(|e| e.min(lines.len())).unwrap_or(lines.len());
                        if s_idx >= e_idx {
                            return String::new();
                        }
                        let numbered: Vec<String> = lines[s_idx..e_idx]
                            .iter()
                            .enumerate()
                            .map(|(i, line)| format!("{}: {line}", s_idx + i + 1))
                            .collect();
                        truncate_utf8_bytes(&numbered.join("\n"), MAX_READ_FILE_BYTES)
                    }
                    Err(e) => format!("error: failed to read '{rel}': {e}"),
                },
                Err(e) => format!("error: {e}"),
            }
        }
        "list_files" => {
            let rel = call
                .arguments
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or(".");
            match resolve_readable_path(ctx, rel) {
                Ok(target) => {
                    let base = ctx
                        .work_dir
                        .canonicalize()
                        .unwrap_or_else(|_| ctx.work_dir.clone());
                    let mut out = Vec::new();
                    walk_list_files(&base, &target, 0, &mut out);
                    if out.is_empty() {
                        "(empty)".into()
                    } else {
                        out.join("\n")
                    }
                }
                Err(e) => format!("error: {e}"),
            }
        }
        "search_text" => {
            let query = call
                .arguments
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if query.is_empty() {
                return "error: query must not be empty".into();
            }
            let rel = call
                .arguments
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or(".");
            match resolve_readable_path(ctx, rel) {
                Ok(target) => {
                    let base = ctx
                        .work_dir
                        .canonicalize()
                        .unwrap_or_else(|_| ctx.work_dir.clone());
                    let mut out = Vec::new();
                    walk_search_text(&base, &target, 0, &query.to_lowercase(), &mut out);
                    if out.is_empty() {
                        "(no matches)".into()
                    } else {
                        truncate_utf8_bytes(&out.join("\n"), MAX_READ_FILE_BYTES)
                    }
                }
                Err(e) => format!("error: {e}"),
            }
        }
        "write_file" => {
            if ctx.role != DriverRole::Coder {
                return "error: write_file is disabled in read-only review mode".into();
            }
            let rel = call
                .arguments
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let content = call
                .arguments
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if content.len() > MAX_WRITE_FILE_BYTES {
                return format!("error: content exceeds {MAX_WRITE_FILE_BYTES} bytes limit");
            }
            match resolve_confined_path(&ctx.work_dir, rel, &ctx.denied_read_paths, true) {
                Ok(target) => {
                    if let Some(parent) = target.parent() {
                        if let Err(e) = std::fs::create_dir_all(parent) {
                            return format!("error: failed to create parent dirs: {e}");
                        }
                    }
                    match std::fs::write(&target, content) {
                        Ok(()) => format!("ok: wrote {} bytes to {rel}", content.len()),
                        Err(e) => format!("error: failed to write '{rel}': {e}"),
                    }
                }
                Err(e) => format!("error: {e}"),
            }
        }
        "run_shell" => {
            if ctx.role != DriverRole::Coder {
                return "error: run_shell is disabled in read-only review mode".into();
            }
            let cmd_str = call
                .arguments
                .get("command")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if cmd_str.is_empty() {
                return "error: command must not be empty".into();
            }
            run_sandboxed_shell(ctx, cmd_str).await
        }
        _ => format!("error: unsupported tool '{}'", call.name),
    }
}

async fn run_sandboxed_shell(ctx: &ToolExecutionContext, cmd_str: &str) -> String {
    let run = run_in_sandbox(
        ctx.sandbox_tier,
        CommandSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), cmd_str.to_string()],
            cwd: ctx.work_dir.clone(),
            env_allowlist: shell_env(),
            network_allowed: true,
            writable_paths: crate::driver::writable_package_caches(),
            denied_read_paths: ctx.denied_read_paths.clone(),
            kernel_port: ctx.kernel_port,
            read_only_cwd: false,
            read_only_paths: vec![],
            auto_system_proxy: ctx.auto_system_proxy,
            proxy_env_overrides: ctx.proxy_env_overrides.clone(),
        },
        Duration::from_secs(SHELL_TIMEOUT_SECS),
    )
    .await;
    match run {
        Ok(output) => {
            let code = output.status.code().unwrap_or(-1);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let mut combined = format!("exit_code: {code}\n");
            if !stdout.trim().is_empty() {
                combined.push_str("--- stdout ---\n");
                combined.push_str(&stdout);
                if !stdout.ends_with('\n') {
                    combined.push('\n');
                }
            }
            if !stderr.trim().is_empty() {
                combined.push_str("--- stderr ---\n");
                combined.push_str(&stderr);
            }
            truncate_utf8_bytes(&combined, MAX_SHELL_OUTPUT_BYTES)
        }
        Err(e) => format!("error: {e}"),
    }
}

fn shell_env() -> BTreeMap<String, String> {
    // PATH is intentionally absent: an allowlist entry would overwrite the augmented sandbox PATH.
    ["HOME", "LANG", "LC_ALL", "TERM", "TMPDIR"]
        .into_iter()
        .filter_map(|key| Some((key.to_string(), std::env::var(key).ok()?)))
        .collect()
}

/// Everything a command started. It ends when the command is given up.
struct Tree {
    #[cfg(unix)]
    group: Option<nix::unistd::Pid>,
    #[cfg(windows)]
    _job: Option<crate::supervisor::job::Job>,
}

impl Tree {
    #[cfg(unix)]
    fn of(child: &tokio::process::Child) -> std::io::Result<Self> {
        let pid = child.id().and_then(|pid| i32::try_from(pid).ok());
        Ok(Self { group: pid.map(nix::unistd::Pid::from_raw) })
    }

    #[cfg(windows)]
    fn of(child: &tokio::process::Child) -> std::io::Result<Self> {
        let job = child.raw_handle().map(crate::supervisor::job::Job::holding).transpose()?;
        Ok(Self { _job: job })
    }

    /// The command ended by itself. What it left in the background on purpose may go on, except on
    /// Windows, where it would keep the files of the workspace busy.
    fn finished(&mut self) {
        #[cfg(unix)]
        {
            self.group = None;
        }
    }
}

#[cfg(unix)]
impl Drop for Tree {
    fn drop(&mut self) {
        if let Some(group) = self.group {
            let _ = nix::sys::signal::killpg(group, nix::sys::signal::Signal::SIGKILL);
        }
    }
}

async fn run_in_sandbox(
    tier: SandboxTier,
    spec: CommandSpec,
    limit: Duration,
) -> Result<std::process::Output, String> {
    let sandbox = select_sandbox_strict(tier).map_err(|e| format!("sandbox unavailable: {e}"))?;
    let prepared = sandbox
        .prepare(&spec)
        .map_err(|e| format!("failed to prepare the sandbox: {e}"))?;
    let (program, first) =
        ade_proto::os::launch(&prepared.program, prepared.env.get("PATH").map(String::as_str));
    let mut cmd = Command::from(ade_proto::os::command(program));
    cmd.args(first)
        .args(&prepared.args)
        .current_dir(&prepared.cwd)
        .env_clear()
        .envs(&prepared.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let failed = |e: std::io::Error| format!("the command could not start: {e}");
    let child = cmd.spawn().map_err(failed)?;
    let mut tree = Tree::of(&child).map_err(failed)?;
    match tokio::time::timeout(limit, child.wait_with_output()).await {
        Ok(out) => {
            tree.finished();
            out.map_err(failed)
        }
        Err(_) => Err(format!("command timed out after {}s", limit.as_secs())),
    }
}

/// Runs one shell command in a Bot's workspace under the same sandbox the Bot had. Returns the
/// exit code and the combined output.
pub async fn run_workspace_command(
    work_dir: &Path,
    command: &str,
    limit: Duration,
    denied_read_paths: Vec<PathBuf>,
) -> Result<(Option<i32>, String), String> {
    let mut env_allowlist = shell_env();
    env_allowlist.insert("CI".to_string(), "1".to_string());
    let mut writable_paths = crate::driver::writable_package_caches();
    writable_paths.extend(std::env::var("TMPDIR").ok().map(PathBuf::from));
    let out = run_in_sandbox(
        SandboxTier::NativeLightweight,
        CommandSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), command.to_string()],
            cwd: work_dir.to_path_buf(),
            env_allowlist,
            network_allowed: true,
            writable_paths,
            denied_read_paths,
            kernel_port: None,
            read_only_cwd: false,
            read_only_paths: vec![],
            auto_system_proxy: true,
            proxy_env_overrides: BTreeMap::new(),
        },
        limit,
    )
    .await?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok((out.status.code(), text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_ctx(dir: &Path, role: DriverRole) -> ToolExecutionContext {
        ToolExecutionContext {
            work_dir: dir.to_path_buf(),
            role,
            sandbox_tier: SandboxTier::LocalTrusted,
            kernel_port: None,
            denied_read_paths: vec![],
            readable_paths: vec![],
            auto_system_proxy: false,
            proxy_env_overrides: BTreeMap::new(),
            kernel_bridge: None,
        }
    }

    #[test]
    fn reviewer_role_excludes_write_and_shell_tools() {
        let reviewer_tools = builtin_tool_definitions(DriverRole::ReviewerReadOnly);
        let names: Vec<_> = reviewer_tools.iter().map(|t| t.name.as_str()).collect();
        assert!(names.contains(&"read_file"));
        assert!(names.contains(&"list_files"));
        assert!(names.contains(&"search_text"));
        assert!(!names.contains(&"write_file"));
        assert!(!names.contains(&"run_shell"));

        let coder_tools = builtin_tool_definitions(DriverRole::Coder);
        let cnames: Vec<_> = coder_tools.iter().map(|t| t.name.as_str()).collect();
        assert!(cnames.contains(&"write_file"));
        assert!(cnames.contains(&"run_shell"));
    }

    #[test]
    fn resolve_confined_path_blocks_traversal_git_hooks_and_symlink_escape() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, "topsecret").unwrap();
        std::fs::write(tmp.path().join("ok.txt"), "hello").unwrap();

        assert!(resolve_confined_path(tmp.path(), "../secret.txt", &[], false).is_err());
        assert!(resolve_confined_path(tmp.path(), "/etc/passwd", &[], false).is_err());
        assert!(resolve_confined_path(tmp.path(), ".git/hooks/pre-commit", &[], true).is_err());
        assert!(resolve_confined_path(tmp.path(), ".git/config", &[], false).is_err());

        #[cfg(unix)]
        {
            let link = tmp.path().join("escape_link");
            std::os::unix::fs::symlink(&secret, &link).unwrap();
            assert!(resolve_confined_path(tmp.path(), "escape_link", &[], false).is_err());
        }

        let ok = resolve_confined_path(tmp.path(), "ok.txt", &[], false).unwrap();
        assert!(ok.ends_with("ok.txt"));
    }

    #[tokio::test]
    async fn skills_are_read_where_they_lie_and_never_written() {
        let tmp = tempfile::tempdir().unwrap();
        let (bot, library) = (tmp.path().join("bot"), tmp.path().join("library"));
        for skill in ["drinks/skills/tea", "drinks/skills/milk", "other"] {
            std::fs::create_dir_all(library.join(skill)).unwrap();
            std::fs::write(library.join(skill).join("SKILL.md"), format!("how to make {skill}")).unwrap();
        }
        std::fs::create_dir_all(&bot).unwrap();
        ade_proto::os::link_dir(&library.join("drinks"), &bot.join("drinks")).unwrap();
        ade_proto::os::link_dir(&library.join("other"), &bot.join("other")).unwrap();
        let mut ctx = mk_ctx(&bot, DriverRole::Coder);
        ctx.readable_paths = vec![library.join("drinks")];
        let defs = builtin_tool_definitions(DriverRole::Coder);
        let call = |name: &str, arguments: serde_json::Value| ToolCallRequest { id: "1".into(), name: name.into(), arguments };
        let tea = library.join("drinks/skills/tea/SKILL.md").to_string_lossy().into_owned();
        for (path, holds) in [(tea.as_str(), "tea"), ("drinks/skills/tea/SKILL.md", "tea"), ("drinks/skills/tea/../milk/SKILL.md", "milk")] {
            let said = execute_tool_call(&ctx, &defs, &call("read_file", serde_json::json!({ "path": path }))).await;
            assert!(said.contains(&format!("how to make drinks/skills/{holds}")), "{path}: {said}");
        }
        let listed = execute_tool_call(&ctx, &defs, &call("list_files", serde_json::json!({ "path": "drinks/skills" }))).await;
        assert!(listed.contains("SKILL.md"), "{listed}");
        let found = execute_tool_call(&ctx, &defs, &call("search_text", serde_json::json!({ "query": "milk", "path": library.join("drinks") }))).await;
        assert!(found.contains("how to make"), "{found}");
        for path in ["other/SKILL.md", "../library/other/SKILL.md", "/etc/hosts"] {
            let said = execute_tool_call(&ctx, &defs, &call("read_file", serde_json::json!({ "path": path }))).await;
            assert!(said.starts_with("error"), "{path}: {said}");
        }
        for path in [tea.as_str(), "drinks/skills/tea/SKILL.md", "drinks/new.md"] {
            let said = execute_tool_call(&ctx, &defs, &call("write_file", serde_json::json!({ "path": path, "content": "x" }))).await;
            assert!(said.starts_with("error"), "{path}: {said}");
        }
        ctx.denied_read_paths = vec![library.clone()];
        assert!(execute_tool_call(&ctx, &defs, &call("read_file", serde_json::json!({ "path": tea }))).await.starts_with("error"));
    }

    #[tokio::test]
    async fn builtin_tools_read_write_list_search_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = mk_ctx(tmp.path(), DriverRole::Coder);
        let defs = builtin_tool_definitions(DriverRole::Coder);

        let w = execute_tool_call(
            &ctx,
            &defs,
            &ToolCallRequest {
                id: "1".into(),
                name: "write_file".into(),
                arguments: json!({ "path": "src/hello.rs", "content": "fn main() {\n    println!(\"hi tomo\");\n}\n" }),
            },
        )
        .await;
        assert!(w.starts_with("ok:"));

        let l = execute_tool_call(
            &ctx,
            &defs,
            &ToolCallRequest {
                id: "2".into(),
                name: "list_files".into(),
                arguments: json!({}),
            },
        )
        .await;
        assert!(l.contains("src/hello.rs"));

        let s = execute_tool_call(
            &ctx,
            &defs,
            &ToolCallRequest {
                id: "3".into(),
                name: "search_text".into(),
                arguments: json!({ "query": "tomo" }),
            },
        )
        .await;
        assert!(s.contains("src/hello.rs:2:"));

        let r = execute_tool_call(
            &ctx,
            &defs,
            &ToolCallRequest {
                id: "4".into(),
                name: "read_file".into(),
                arguments: json!({ "path": "src/hello.rs", "start_line": 2, "end_line": 2 }),
            },
        )
        .await;
        assert!(r.contains("println!(\"hi tomo\")"));

        // Reviewer role must be rejected if trying to invoke write_file.
        let ro_ctx = mk_ctx(tmp.path(), DriverRole::ReviewerReadOnly);
        let ro_defs = builtin_tool_definitions(DriverRole::ReviewerReadOnly);
        let denied = execute_tool_call(
            &ro_ctx,
            &ro_defs,
            &ToolCallRequest {
                id: "5".into(),
                name: "write_file".into(),
                arguments: json!({ "path": "evil.txt", "content": "nope" }),
            },
        )
        .await;
        assert!(denied.starts_with("error:"));
    }

    #[derive(Debug)]
    struct MockBridge {
        seen_call_id: std::sync::Mutex<Option<String>>,
    }

    impl KernelToolBridge for MockBridge {
        fn spawn_worker(
            &self,
            call_id: &str,
            prompt: String,
            _specialist: Option<SpecialistSpec>,
            _persist_bot_proposal: bool,
        ) -> Result<SpawnWorkerOutcome, String> {
            assert_eq!(prompt, "audit module");
            *self.seen_call_id.lock().unwrap() = Some(call_id.to_string());
            Ok(SpawnWorkerOutcome {
                child_attempt_id: AttemptId(99),
                delegation_gen: DelegationGen(3),
                yielded: true,
                proposal_id: None,
            })
        }
    }

    #[tokio::test]
    async fn spawn_worker_ignores_forged_caller_and_signals_yield() {
        let tmp = tempfile::tempdir().unwrap();
        let bridge = Arc::new(MockBridge {
            seen_call_id: std::sync::Mutex::new(None),
        });
        let mut ctx = mk_ctx(tmp.path(), DriverRole::Coder);
        ctx.kernel_bridge = Some(bridge.clone());
        let defs = builtin_tool_definitions(DriverRole::Coder);

        let (out, yielded) = execute_tool_call_with_outcome(
            &ctx,
            &defs,
            &ToolCallRequest {
                id: "host-call-42".into(),
                name: "spawn_worker".into(),
                arguments: json!({
                    "caller": { "attempt_id": 999, "call_id": "forged-call" },
                    "prompt": "audit module"
                }),
            },
        )
        .await;
        assert!(out.contains("\"yielded\":true"));
        assert_eq!(yielded, Some((AttemptId(99), DelegationGen(3))));
        assert_eq!(
            bridge.seen_call_id.lock().unwrap().as_deref(),
            Some("host-call-42")
        );
    }

    #[derive(Debug)]
    struct MockBatchBridge;

    impl KernelToolBridge for MockBatchBridge {
        fn spawn_worker(
            &self,
            _call_id: &str,
            _prompt: String,
            _specialist: Option<SpecialistSpec>,
            _persist_bot_proposal: bool,
        ) -> Result<SpawnWorkerOutcome, String> {
            Err("unused".into())
        }

        fn call_bridge_tool(
            &self,
            name: &str,
            _arguments: serde_json::Value,
        ) -> Result<serde_json::Value, String> {
            assert_eq!(name, "spawn_workers");
            Ok(serde_json::to_value(ade_proto::SpawnWorkersOutcome {
                child_attempt_ids: vec![AttemptId(101), AttemptId(102)],
                delegation_gen: DelegationGen(4),
            })
            .unwrap())
        }
    }

    #[tokio::test]
    async fn spawn_workers_signals_yield_and_new_bridge_tools_are_registered() {
        let names: Vec<_> = bridge_tool_specs().into_iter().map(|(n, _, _)| n).collect();
        for expected in [
            "ask_human",
            "complete_turn",
            "continue_turn",
            "propose_autonomy_grant",
            "ask_teammate",
            "spawn_workers",
        ] {
            assert!(names.contains(&expected), "missing bridge tool {expected}");
        }

        let tmp = tempfile::tempdir().unwrap();
        let mut ctx = mk_ctx(tmp.path(), DriverRole::Coder);
        ctx.kernel_bridge = Some(Arc::new(MockBatchBridge));
        let defs = builtin_tool_definitions(DriverRole::Coder);

        let (out, yielded) = execute_tool_call_with_outcome(
            &ctx,
            &defs,
            &ToolCallRequest {
                id: "batch-1".into(),
                name: "spawn_workers".into(),
                arguments: json!({
                    "workers": [
                        { "prompt": "part a" },
                        { "prompt": "part b" }
                    ]
                }),
            },
        )
        .await;
        assert!(out.contains("101"));
        assert_eq!(yielded, Some((AttemptId(101), DelegationGen(4))));
    }
}
