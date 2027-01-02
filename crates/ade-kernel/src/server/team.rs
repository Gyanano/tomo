//! Lets a Bot run its own team: create teammates, share files with them, and ask the user to run
//! a command that the sandbox does not allow.

use std::path::Path;

use ade_proto::GitOpClass;
use ade_workspace::{git_stdout, run_safe_git};
use axum::extract::Path as AxumPath;

use super::*;

const MAX_HOST_COMMAND_CHARS: usize = 2_000;
const MAX_HOST_REASON_CHARS: usize = 1_000;
const MAX_HOST_OUTPUT_BYTES: usize = 16 * 1024;
const HOST_COMMAND_LIMIT: Duration = Duration::from_secs(3_600);
const MAX_BOTS: usize = 40;
pub(super) const APPROVE_OPTION: &str = "approve";

/// Serialises Git work that touches a lead's workspace, because several teammates can finish at
/// the same moment.
static WORKSPACE_SYNC: Mutex<()> = Mutex::const_new(());

fn commit_all(k: &Kernel, ws: &Path, message: &str) -> Result<bool, String> {
    k.commit_working_tree_if_dirty(ws, message)
        .map_err(|e| e.to_string())
}

/// Starts a teammate from the lead's current files instead of the default branch.
pub(super) async fn seed_child_workspace(
    state: &AppState,
    lead_ws: &Path,
    child_ws: &Path,
) -> Result<(), String> {
    let _guard = WORKSPACE_SYNC.lock().await;
    let k = state.kernel.lock().await;
    commit_all(&k, lead_ws, "tomo: snapshot before delegation")?;
    drop(k);
    let head = git_stdout(lead_ws, GitOpClass::ReadOnly, &["rev-parse", "HEAD"])
        .map_err(|e| e.to_string())?;
    let source = lead_ws.to_string_lossy();
    for args in [
        vec!["fetch", "--no-tags", source.as_ref(), "HEAD"],
        vec!["reset", "--hard", head.trim()],
    ] {
        run_safe_git(child_ws, GitOpClass::WorktreeLocal, &args).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Brings a finished teammate's files into the lead's workspace and describes the result for the
/// lead. A conflict is committed with its markers, so nothing is lost and the lead can resolve it.
pub(super) async fn merge_child_into_lead(
    state: &AppState,
    child_id: AttemptId,
    child_title: &str,
) -> Result<String, String> {
    let _guard = WORKSPACE_SYNC.lock().await;
    let (lead_id, lead_ws, child_ws) = {
        let k = state.kernel.lock().await;
        let ws_of = |id: AttemptId| {
            let ws = k.attempts.get(&id)?.workspace_id?;
            Some(k.workspaces.path(ws)?.to_path_buf())
        };
        let lead_id = k
            .attempts
            .get(&child_id)
            .and_then(|c| c.parent_attempt_id)
            .ok_or_else(|| "the teammate has no lead".to_string())?;
        (
            lead_id,
            ws_of(lead_id).ok_or_else(|| "the lead has no workspace".to_string())?,
            ws_of(child_id).ok_or_else(|| "the teammate has no workspace".to_string())?,
        )
    };
    // The lead's process ends right after it delegates; it must not write during the merge.
    for _ in 0..200 {
        let running = state
            .attempt_ops
            .lock()
            .is_ok_and(|ops| ops.get(&lead_id) == Some(&AttemptOpState::Running));
        if !running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let k = state.kernel.lock().await;
    commit_all(&k, &child_ws, &format!("tomo: {child_title}"))?;
    commit_all(&k, &lead_ws, "tomo: snapshot before merging a teammate")?;
    drop(k);

    let git = |args: &[&str]| run_safe_git(&lead_ws, GitOpClass::WorktreeLocal, args);
    let read = |args: &[&str]| git_stdout(&lead_ws, GitOpClass::ReadOnly, args);
    let source = child_ws.to_string_lossy();
    git(&["fetch", "--no-tags", source.as_ref(), "HEAD"]).map_err(|e| e.to_string())?;
    let theirs = read(&["rev-parse", "FETCH_HEAD"]).map_err(|e| e.to_string())?;
    let theirs = theirs.trim();
    let range = format!("HEAD...{theirs}");
    let changed = read(&["diff", "--name-only", &range]).map_err(|e| e.to_string())?;
    let files: Vec<&str> = changed.lines().filter(|l| !l.trim().is_empty()).collect();
    if files.is_empty() {
        return Ok("No files were changed.".to_string());
    }
    let shown = files.iter().take(40).copied().collect::<Vec<_>>().join(", ");
    let more = files.len().saturating_sub(40);
    let listed = if more == 0 { shown } else { format!("{shown}, and {more} more") };
    let message = format!("tomo: merge {child_title}");
    let merged = git(&[
        "-c",
        "user.name=Tomo Agent",
        "-c",
        "user.email=tomo-agent@local",
        "merge",
        "--no-ff",
        "--no-verify",
        "-m",
        &message,
        theirs,
    ]);
    if merged.is_ok() {
        return Ok(format!("Files merged into your workspace: {listed}"));
    }
    let conflicts = read(&["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
    let conflicts: Vec<&str> = conflicts.lines().filter(|l| !l.trim().is_empty()).collect();
    if conflicts.is_empty() {
        let _ = git(&["merge", "--abort"]);
        return Err(merged
            .err()
            .map_or_else(|| "merge failed".to_string(), |e| e.to_string()));
    }
    let k = state.kernel.lock().await;
    commit_all(&k, &lead_ws, &format!("{message} (conflicts to resolve)"))?;
    Ok(format!(
        "Files merged into your workspace: {listed}\nCONFLICTS: these files contain Git conflict markers that you must resolve: {}",
        conflicts.join(", ")
    ))
}

#[derive(Debug, Deserialize)]
struct CreateBotArgs {
    name: String,
    role: String,
    instructions: String,
    #[serde(default)]
    driver: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

/// The enabled Bots, for a Bot that looks for a teammate.
pub(super) fn roster(settings_path: &std::path::Path, settings: &UserSettings, you: Option<&str>) -> serde_json::Value {
    let bots: Vec<serde_json::Value> = settings
        .bots
        .iter()
        .filter(|b| b.enabled)
        .map(|b| {
            serde_json::json!({
                "id": b.id,
                "name": b.name,
                "role": b.role,
                "driver": b.driver,
                "model_override": b.model_override,
                "skills": super::skills::names(settings_path, b),
                "you": you == Some(b.id.as_str()),
            })
        })
        .collect();
    serde_json::json!({ "bots": bots })
}

pub(super) async fn create_bot(
    bridge: &ServerKernelToolBridge,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let creator = bridge.parent_bot_id.as_deref();
    let made = create_bot_as(&bridge.state, creator, &bridge.parent_driver_kind, args.clone()).await?;
    if made["status"] == "created" {
        let line = format!("[team] Added teammate {} ({})", args["name"], args["role"]);
        append_attempt_log(&bridge.state, bridge.parent_attempt_id.0, line.replace('"', "")).await;
    }
    Ok(made)
}

/// Adds a permanent teammate. It gets the same sandbox and repositories as its creator, never more.
pub(super) async fn create_bot_as(
    state: &AppState,
    creator_id: Option<&str>,
    default_driver: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let args: CreateBotArgs = parse_tool_args(args)?;
    let name = bounded_tool_text("name", &args.name, 48)?;
    let role = bounded_tool_text("role", &args.role, 64)?;
    let instructions = bounded_tool_text("instructions", &args.instructions, 8_000)?;
    let driver = match args.driver.as_deref().and_then(non_empty_trimmed) {
        Some(raw) => {
            let driver = canonical_driver_id(&raw).to_string();
            validate_driver_name(&driver).map_err(|(_, msg)| msg)?;
            let installed = state.installed_clis.read().await;
            if ApiVendor::from_driver_id(&driver).is_none() && !installed.contains(&driver) {
                return Err(format!(
                    "driver '{driver}' is not installed; available: {}",
                    installed.join(", ")
                ));
            }
            driver
        }
        None => default_driver.to_string(),
    };
    let _write_guard = state.settings_write_lock.lock().await;
    let mut next = state.settings.read().await.clone();
    if let Some(existing) = next.bots.iter().find(|b| b.name == name) {
        return Ok(serde_json::json!({
            "bot_id": existing.id,
            "status": "already_exists",
        }));
    }
    if next.bots.len() >= MAX_BOTS {
        return Err(format!("the team already has {MAX_BOTS} Bots; reuse one of them"));
    }
    let creator = next
        .bots
        .iter()
        .find(|b| Some(b.id.as_str()) == creator_id)
        .cloned();
    const AVATARS: [&str; 4] = ["avatar-arch", "avatar-codex", "avatar-ui", "avatar-ops"];
    let bot = BotProfile {
        id: format!("bot-{}", &generate_session_token()[..10]),
        name,
        role,
        avatar: AVATARS[next.bots.len() % AVATARS.len()].to_string(),
        driver,
        sandbox_tier: creator
            .as_ref()
            .map_or_else(|| next.default_sandbox_tier.clone(), |c| c.sandbox_tier.clone()),
        persona_prompt: instructions,
        enabled: true,
        builtin: false,
        default_repo_path: None,
        allowed_repo_paths: creator.map(|c| c.allowed_repo_paths).unwrap_or_default(),
        skills: Vec::new(),
        model_override: args.model.unwrap_or_default().trim().to_string(),
        reasoning_effort: String::new(),
        soft_context_budget: None,
        disabled_builtin_skills: Vec::new(),
    };
    let id = bot.id.clone();
    // A new installation has no categories.
    if next.chat_categories.iter().any(|c| c.id == "cat-bots") {
        next.bot_category_map.insert(id.clone(), "cat-bots".to_string());
    }
    next.bots.push(bot);
    validate_settings(&next, validate_verify_program)?;
    save_settings_atomic_detailed(&state.settings_path, &next).map_err(|e| e.to_string())?;
    *state.settings.write().await = next;
    let _ = state.chat_events.send(SETTINGS_EVENT.to_string());
    Ok(serde_json::json!({ "bot_id": id, "status": "created" }))
}

#[derive(Debug, Deserialize)]
struct ProfileChange {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    effort: Option<String>,
    #[serde(default)]
    instructions: Option<String>,
}

/// Changes what a Bot is called and how it works. Its engine, projects and permissions stay with
/// the user.
pub(super) async fn update_profile(
    state: &AppState,
    bot_id: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let wanted: ProfileChange = parse_tool_args(args)?;
    let bounded = |field: &str, text: &Option<String>, max| {
        text.as_ref().map(|t| bounded_tool_text(field, t, max)).transpose()
    };
    let name = bounded("name", &wanted.name, 48)?;
    let role = bounded("role", &wanted.role, 64)?;
    let instructions = bounded("instructions", &wanted.instructions, 8_000)?;
    let effort = bounded("effort", &wanted.effort, 10)?;
    if name.is_none() && role.is_none() && effort.is_none() && instructions.is_none() {
        return Err("give a new name, role, effort or instructions".to_string());
    }
    let _write_guard = state.settings_write_lock.lock().await;
    let mut next = state.settings.read().await.clone();
    if let Some(name) = &name {
        let taken = |b: &BotProfile| b.id != bot_id && b.name.to_lowercase() == name.to_lowercase();
        if next.bots.iter().any(taken) {
            return Err(format!("another Bot is called '{name}' already"));
        }
    }
    let bot = next.bots.iter_mut().find(|b| b.id == bot_id);
    let bot = bot.ok_or_else(|| "this Bot does not exist any more".to_string())?;
    let before = bot.clone();
    bot.name = name.unwrap_or_else(|| before.name.clone());
    bot.role = role.unwrap_or_else(|| before.role.clone());
    bot.reasoning_effort = effort.unwrap_or_else(|| before.reasoning_effort.clone());
    bot.persona_prompt = instructions.unwrap_or_else(|| before.persona_prompt.clone());
    let after = bot.clone();
    validate_settings(&next, validate_verify_program)?;
    save_settings_atomic_detailed(&state.settings_path, &next).map_err(|e| e.to_string())?;
    keep_persona_files(&state.settings_path, &[before], &next.bots);
    *state.settings.write().await = next;
    let _ = state.chat_events.send(SETTINGS_EVENT.to_string());
    Ok(serde_json::json!({
        "status": "updated",
        "name": after.name,
        "role": after.role,
        "effort": after.reasoning_effort,
        "note": "It counts from your next message. Tell the user in a line what changed.",
    }))
}

/// Shows instructions in the settings that a Bot wrote into its `SOUL.md` itself.
pub(super) async fn adopt_persona(state: &AppState, bot_id: &str, text: &str) -> Result<(), String> {
    let _write_guard = state.settings_write_lock.lock().await;
    let mut next = state.settings.read().await.clone();
    let Some(bot) = next.bots.iter_mut().find(|b| b.id == bot_id) else { return Ok(()) };
    if bot.persona_prompt.trim() == text.trim() {
        return Ok(());
    }
    bot.persona_prompt = text.trim().to_string();
    validate_settings(&next, validate_verify_program)?;
    save_settings_atomic_detailed(&state.settings_path, &next).map_err(|e| e.to_string())?;
    *state.settings.write().await = next;
    let _ = state.chat_events.send(SETTINGS_EVENT.to_string());
    Ok(())
}

/// A Bot reads its instructions from `SOUL.md`, so a change of the settings has to arrive there.
pub(super) fn keep_persona_files(settings_path: &Path, before: &[BotProfile], after: &[BotProfile]) {
    for bot in after {
        let old = before.iter().find(|b| b.id == bot.id);
        let changed = old.is_some_and(|b| b.persona_prompt.trim() != bot.persona_prompt.trim());
        if !changed {
            continue;
        }
        let text = format!("{}\n", bot.persona_prompt.trim());
        let saved = crate::memory::BotWorkspaceStore::from_settings_path(settings_path)
            .and_then(|store| store.write_text_file(&bot.id, "SOUL.md", &text));
        if let Err(e) = saved {
            tracing::warn!(bot_id = bot.id, error = %e, "the new instructions of a Bot did not reach its folder");
        }
    }
}

/// A command the user has to approve, because it runs outside the sandbox.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct HostCommand {
    pub(super) command: String,
    pub(super) reason: String,
    turn_id: u64,
}

#[derive(Debug, Deserialize)]
struct HostCommandArgs {
    command: String,
    reason: String,
}

fn host_command_path(state_dir: &Path, attempt_id: AttemptId) -> PathBuf {
    state_dir
        .join("host-commands")
        .join(format!("{}.json", attempt_id.0))
}

/// Shows the user the exact command and its reason. The command runs only after approval, and the
/// Bot gets the output in its next turn.
pub(super) async fn request_host_command(
    bridge: &ServerKernelToolBridge,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let args: HostCommandArgs = parse_tool_args(args)?;
    let command = bounded_tool_text("command", &args.command, MAX_HOST_COMMAND_CHARS)?;
    let reason = bounded_tool_text("reason", &args.reason, MAX_HOST_REASON_CHARS)?;
    // What the user reads must be what runs.
    if command.chars().any(|c| c.is_control() || is_invisible(c)) {
        return Err("command must be a single line without control or invisible characters".into());
    }
    let request = HostCommand {
        command,
        reason,
        turn_id: bridge.turn_id.0,
    };
    let path = host_command_path(&bridge.state_dir, bridge.parent_attempt_id);
    let body = serde_json::to_vec_pretty(&request).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(path.parent().expect("has a parent"))
        .and_then(|()| std::fs::write(&path, body))
        .map_err(|e| format!("failed to save the request: {e}"))?;
    let ask = serde_json::json!({
        "question": request.reason,
        "options": [
            { "id": APPROVE_OPTION, "label": "Run it", "effect": format!("Tomo runs the command on this {}{}.", ade_proto::os::COMPUTER, if cfg!(windows) { ", in PowerShell" } else { "" }) },
            { "id": "deny", "label": "Do not run it", "effect": "The Bot looks for another way." }
        ],
    });
    outcome::bridge_declare(bridge, "ask_human", ask).await?;
    Ok(serde_json::json!({
        "status": "waiting_for_approval",
        "note": "End your turn now with a one-line summary. You continue with the command output after the user decides.",
    }))
}

fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// The open request of this attempt, if its question came from the same turn.
pub(super) fn pending_host_command(
    state_dir: &Path,
    attempt_id: AttemptId,
    turns_used: u32,
) -> Option<HostCommand> {
    let raw = std::fs::read(host_command_path(state_dir, attempt_id)).ok()?;
    let request: HostCommand = serde_json::from_slice(&raw).ok()?;
    (request.turn_id == u64::from(turns_used)).then_some(request)
}

pub(super) fn clear_host_command(state_dir: &Path, attempt_id: AttemptId) {
    let _ = std::fs::remove_file(host_command_path(state_dir, attempt_id));
}

/// Runs an approved command in the user's login shell and returns the text for the Bot.
pub(super) async fn run_host_command(state: &AppState, attempt_id: AttemptId, cmd: &str) -> String {
    append_attempt_log(state, attempt_id.0, format!("[cmd] (approved, on this {}) {cmd}", ade_proto::os::COMPUTER)).await;
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".to_string());
    let mut shell = if cfg!(windows) {
        let mut shell = ade_proto::os::command("powershell.exe");
        let utf8 = "[Console]::OutputEncoding=[Text.Encoding]::UTF8;";
        shell.args(["-NoProfile", "-NonInteractive", "-Command", &format!("{utf8} {cmd}")]);
        shell
    } else {
        let mut shell = std::process::Command::new(std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string()));
        shell.args(["-lc", cmd]);
        shell
    };
    shell.current_dir(home);
    let run = tokio::process::Command::from(shell)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let text = match tokio::time::timeout(HOST_COMMAND_LIMIT, run).await {
        Ok(Ok(out)) => {
            let mut all = String::from_utf8_lossy(&out.stdout).into_owned();
            all.push_str(&String::from_utf8_lossy(&out.stderr));
            let tail = crate::verify::tail_excerpt(&all, MAX_HOST_OUTPUT_BYTES);
            format!("exit code {}\n{tail}", out.status.code().unwrap_or(-1))
        }
        Ok(Err(e)) => format!("could not start: {e}"),
        Err(_) => format!("stopped after {} minutes", HOST_COMMAND_LIMIT.as_secs() / 60),
    };
    append_attempt_log(state, attempt_id.0, format!("[cmd-done] {text}")).await;
    text
}

/// What belongs to the user. A Bot that asks about everything costs more attention than it saves.
pub(super) const WHAT_TO_ASK: &str = "what shapes the product or its later features, money, publishing, deleting data, or two sound ways of which the chosen one is expensive to change later. Decide everything else yourself (details, names, libraries, whatever can be undone) and mention it in one sentence of your summary. When you ask, recommend one answer and say what each one leads to later";

/// Explains the team tools and the hand-off to a lead.
pub(super) fn lead_guide(uses_helper: bool) -> String {
    let how = if uses_helper {
        format!("Run these with the shell helper. {HELPER_USE}")
    } else {
        "They are MCP tools of the server `tomo-worker-bridge`.".to_string()
    };
    let (installer, where_it_runs) = if cfg!(windows) {
        ("winget", "that installs software or changes the computer; Windows PowerShell 5.1 runs it, so join commands with `;`, not `&&`")
    } else {
        ("Homebrew", "that must run outside the sandbox")
    };
    format!(
        "<tomo_team>\n\
         You lead this task inside Tomo. Decide yourself how to work: do small work directly, and \
         build a team when the task has separable parts or needs skills you lack.\n\
         {how}\n\
         - list_team: the Bots you can assign.\n\
         - create_bot: add a teammate with a role and instructions when nobody fits.\n\
         - spawn_workers: assign one or more tasks at once, each to a bot_id. They run in parallel \
         from a copy of your current files. Your turn ends there and continues when all of them \
         are done; their files are already merged into your workspace then. Give each task its own \
         files to avoid conflicts.\n\
         - ask_teammate: a quick read-only question to one Bot.\n\
         - request_host_command: ask the user to approve one command {where_it_runs}, such as an \
         install with {installer}. First try an install that needs no approval (npm, \
         pnpm, uv, pip in a virtual environment, cargo).\n\
         - ask_human: only for {WHAT_TO_ASK}.\n\
         - set_goal and measure: when the task is to make something better that a number can show, \
         such as faster, smaller or more accurate. Find or write a command that prints the number, \
         fix it with set_goal, then try one idea after the other and measure each. Tomo keeps what \
         is better and puts your files back otherwise. Learn from the tries that did not help, and \
         never work on the measurement instead of the thing. You decide when to stop: when the \
         target is reached, or when different ideas no longer help. Without a target, go as far as \
         it is worth it.\n\
         - hand_over_files: give back results that are no code of the project, such as a video or \
         a document. They are not merged. They may lie in your workspace or in `artifacts/` of your \
         own folder. The user sees and opens them only when they are handed over, so do not give \
         paths instead. Keep intermediate files out of the project. If you took \
         screenshots to check your work, hand over the ones that show the result before you clean \
         up; a small change needs none.\n\
         Tomo commits, checks and merges your workspace after your last turn. Do not run git \
         commit, push or merge. Finish everything the user asked for before you end your turn. \
         Check the result yourself against the user's own words, one point after the other, if the \
         task has them, and close with a short summary in the user's language. Where the brief and \
         the user's words differ, the user's words count; say so.\n\
         </tomo_team>\n\n"
    )
}

/// Explains the hand-off to a teammate.
pub(super) fn teammate_guide(lead_task: &str) -> String {
    format!(
        "<tomo_team>\n\
         You are a teammate working on one part of a larger task: {lead_task}\n\
         You work in your own copy of the lead's files. Your changes are merged back when you \
         finish, so change only what your part needs and do not run git commit, push or merge. \
         Your last message goes to the lead: state what you did, where the files are, how you \
         checked it, and what is still open.\n\
         Only if your part is to check, test or review the work of others, end that message with \
         one more line, exactly `TOMO_REVIEW_VERDICT: approved` when the result does what was \
         asked, or `TOMO_REVIEW_VERDICT: changes_requested` when a problem is left that must be \
         fixed.\n\
         </tomo_team>\n\n"
    )
}

/// How a Bot calls the helper. PowerShell drops quotes and other scripts than Latin on the way to a
/// program, so the arguments go through a file on Windows.
pub(super) const HELPER_USE: &str = if cfg!(windows) {
    "Write the JSON arguments of a tool to a UTF-8 file in your temporary folder and run, in PowerShell, `& $env:TOMO_TEAM <tool> file:<path of that file>`; in Git Bash it is `\"$TOMO_TEAM\" <tool> file:<path>`. `& $env:TOMO_TEAM help` prints every tool and its arguments."
} else {
    "Like this: `\"$TOMO_TEAM\" <tool> '<json arguments>'` (use `-` to read the JSON from stdin). `\"$TOMO_TEAM\" help` prints every tool and its arguments."
};

const HELPER: &str = r#"#!/bin/sh
# Calls a Tomo team tool: tomo-team <tool> [json | - | file:path]
tool="${1:-help}"
case "$2" in
  "") body='{}' ;;
  -) body="$(cat)" ;;
  file:*) body="$(sed '1s/^\xEF\xBB\xBF//' "${2#file:}")" ;;
  *) body="$2" ;;
esac
# Connected services have an address of their own.
if [ "$tool" = service ] && [ -n "$TOMO_SERVICES_URL" ]; then
  TOMO_TEAM_URL="$TOMO_SERVICES_URL"
fi
printf '%s' "$body" | exec curl -sS --noproxy '*' -H 'content-type: application/json' \
  --data-binary @- "$TOMO_TEAM_URL/$tool?repo=$TOMO_TEAM_REPO"
echo
"#;

/// Writes the shell helper next to the built-in skills, where sandboxed turns can read it.
pub(super) fn materialize_helper() -> Option<PathBuf> {
    let dir = crate::builtin_skills::builtin_skills_dir()?.join("bin");
    let script = write_helper(&dir, "tomo-team", HELPER)?;
    if !cfg!(windows) {
        return Some(script);
    }
    let starter = format!("@\"{}\" \"%~dp0tomo-team\" %*\r\n", ade_proto::os::shell());
    write_helper(&dir, "tomo-team.cmd", &starter)
}

fn write_helper(dir: &FsPath, name: &str, text: &str) -> Option<PathBuf> {
    let path = dir.join(name);
    if std::fs::read(&path).is_ok_and(|b| b == text.as_bytes()) {
        return Some(path);
    }
    std::fs::create_dir_all(dir).ok()?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).ok()?;
    std::io::Write::write_all(&mut tmp, text.as_bytes()).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o555)).ok()?;
    }
    tmp.persist(&path).ok()?;
    Some(path)
}

/// Describes tools as plain text for the shell helper.
pub(super) fn help_for(specs: &serde_json::Value) -> String {
    let mut out = String::new();
    for tool in specs.as_array().into_iter().flatten() {
        out.push_str(&format!(
            "{}\n  {}\n  arguments: {}\n\n",
            tool["name"].as_str().unwrap_or_default(),
            tool["description"].as_str().unwrap_or_default(),
            tool["inputSchema"]["properties"]
        ));
    }
    out
}

/// Plain-text twin of the MCP route for harnesses that take no MCP server per run.
pub(super) async fn team_tool_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath((token, tool)): AxumPath<(String, String)>,
    body: Bytes,
) -> Response {
    let args: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, format!("error: invalid JSON arguments: {e}\n"))
                .into_response()
        }
    };
    if tool == "help" {
        return help_for(&worker_bridge_tools(&state)).into_response();
    }
    let rpc = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": args },
    });
    let resp =
        mcp_worker_bridge_route(State(state), headers, AxumPath(token), Json(rpc)).await;
    if !resp.status().is_success() {
        return resp;
    }
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap_or_default();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let text = value
        .pointer("/result/content/0/text")
        .and_then(|t| t.as_str())
        .map(str::to_string)
        .or_else(|| {
            let msg = value.pointer("/error/message")?.as_str()?;
            Some(format!("error: {msg}"))
        })
        .unwrap_or_else(|| value.to_string());
    format!("{text}\n").into_response()
}
