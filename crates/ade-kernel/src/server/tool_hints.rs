//! MCP behavior annotations (`readOnlyHint`, `destructiveHint`, `idempotentHint`,
//! `openWorldHint`) for Tomo's own tools. Third-party services pass through untouched.

use serde_json::{json, Value};

fn hints(read_only: bool, destructive: bool, idempotent: bool, open_world: bool) -> Value {
    json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        "openWorldHint": open_world,
    })
}

/// Returns explicit MCP tool annotations for a known Tomo tool, or `None` for unknown names
/// so callers never guess hints for third-party tools.
pub(super) fn annotations(name: &str) -> Option<Value> {
    let value = match name {
        // Read-only local tools: query Tomo state or local files without altering user work.
        // `list_tasks` calls `adopt_tasks` only to backfill Tomo's internal task-ID index and
        // may set the turn's taint flag; it does not change any task, plan, or workspace.
        "list_team"
        | "list_projects"
        | "list_tasks"
        | "read_task"
        | "read_contract"
        | "read_attempt_result"
        | "read_interruptions"
        | "why_unavailable" => hints(true, false, true, false),

        // Read-only open-world tools: read external Linear or IMAP services.
        // Mail reads use IMAP `EXAMINE` and `BODY.PEEK`, so messages are never marked read.
        "find_tickets" | "read_ticket" | "search_mail" | "read_mail" | "mail_folders" => {
            hints(true, false, true, true)
        }

        // Non-destructive, idempotent local writes: repeating the same call has no new effect.
        // Turn declarations overwrite the same `(attempt_id, turn_id)` slot; `propose_rule_from_action`
        // deduplicates via `AlreadyCovered`; `resume_interrupted` consumes `interruption_id` and
        // rejects repeats as stale; `set_goal` commits before measuring and cannot be replaced once set.
        "ask_human"
        | "complete_turn"
        | "continue_turn"
        | "propose_rule_from_action"
        | "resume_interrupted"
        | "set_goal" => hints(false, false, true, false),

        // Non-destructive, non-idempotent local writes: append new items or start new work.
        // `ask_teammate` is read-only for the repo but logs a consult and spends turn budget.
        // `create_project` auto-suffixes on collisions instead of overwriting.
        // `show_card` appends a new card when the optional `title` is omitted.
        "spawn_worker"
        | "spawn_workers"
        | "ask_teammate"
        | "propose_contract_update"
        | "request_review"
        | "propose_schedule"
        | "propose_autonomy_grant"
        | "create_bot"
        | "submit_review"
        | "show_card"
        | "start_task"
        | "plan_task"
        | "send_to_task"
        | "create_project"
        | "create_schedule" => hints(false, false, false, false),

        // Non-destructive, non-idempotent open-world writes: fetch from IMAP and store locally.
        // `save_attachments` creates a fresh randomly suffixed folder; `draft_mail` never sends
        // mail, creates a new draft ID, and reads the original mail over IMAP when `reply_to` is set.
        "save_attachments" | "draft_mail" => hints(false, false, false, true),

        // Destructive, idempotent local writes: remove, terminate, or overwrite local state;
        // repeating the same call either leaves the same state or rejects as stale/no-op.
        "abandon_interrupted" | "stop_task" | "update_profile" => hints(false, true, true, false),

        // Destructive, non-idempotent local writes:
        // `measure` resets/cleans the workspace when a try is worse or dropped and logs a new try;
        // `hand_over_files` replaces an older result of the same name and moves untracked files out.
        "measure" | "hand_over_files" => hints(false, true, false, false),

        // Destructive, non-idempotent open-world writes:
        // `request_host_command` runs an approved shell command outside the sandbox;
        // `update_ticket` overwrites Linear ticket state and/or appends a new comment.
        "request_host_command" | "update_ticket" => hints(false, true, false, true),

        _ => return None,
    };
    Some(value)
}

/// Attaches `annotations` to every recognized Tomo tool in a `tools/list` JSON array,
/// leaving unknown tools untouched.
pub(super) fn attach(mut tools: Value) -> Value {
    if let Some(list) = tools.as_array_mut() {
        for tool in list {
            if let Some(ann) = tool.get("name").and_then(Value::as_str).and_then(annotations) {
                if let Some(obj) = tool.as_object_mut() {
                    obj.insert("annotations".to_string(), ann);
                }
            }
        }
    }
    tools
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;
    use crate::multi_repo::RepoPool;
    use crate::settings::UserSettings;

    const KEYS: [&str; 4] = ["readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint"];

    fn check_list(source: &str, tools: &Value) {
        let list = tools.as_array().unwrap_or_else(|| panic!("{source}: tools must be an array"));
        let mut missing = Vec::new();
        for tool in list {
            let name = tool["name"].as_str().unwrap_or("<unnamed>");
            let Some(ann) = tool.get("annotations").and_then(Value::as_object) else {
                missing.push(name.to_string());
                continue;
            };
            assert_eq!(ann.len(), KEYS.len(), "{source}: {name} has unexpected annotation keys: {ann:?}");
            for key in KEYS {
                assert!(
                    ann.get(key).is_some_and(Value::is_boolean),
                    "{source}: {name} annotation '{key}' must be a boolean: {ann:?}"
                );
            }
            let ro = ann["readOnlyHint"].as_bool().unwrap();
            let dest = ann["destructiveHint"].as_bool().unwrap();
            assert!(!(ro && dest), "{source}: {name} cannot be both read-only and destructive");
        }
        assert!(
            missing.is_empty(),
            "{source}: tools missing annotations (add them to tool_hints.rs): {}",
            missing.join(", ")
        );
    }

    fn has_tool(tools: &Value, name: &str) -> bool {
        tools.as_array().is_some_and(|list| list.iter().any(|t| t["name"] == name))
    }

    #[test]
    fn every_tomo_mcp_tool_has_valid_hints() {
        let tmp = tempfile::tempdir().unwrap();
        let state = super::super::tests::test_state(&tmp);
        super::super::plugins::unpack_builtin(&state.settings_path);
        let worker = super::super::worker_bridge_tools(&state);
        assert!(has_tool(&worker, "submit_review"), "worker_bridge_tools should include submit_review");
        check_list("worker_bridge_tools", &worker);

        let pool = RepoPool::new(
            "token".to_string(),
            super::super::tests::TEST_PORT,
            "code".to_string(),
            "alice".to_string(),
            UserSettings::default(),
            tmp.path().join("home/config/settings.json"),
        );
        let main = super::super::main_chat::specs_with_plugins(&pool);
        assert!(has_tool(&main, "show_card"), "specs_with_plugins should include show_card");
        assert!(has_tool(&main, "submit_review"), "specs_with_plugins should include submit_review");
        check_list("specs_with_plugins", &main);

        let mail = super::super::connect::mail_tools();
        check_list("mail_tools", &mail);

        let unavailable = attach(json!([
            { "name": "why_unavailable", "description": "offline", "inputSchema": { "type": "object", "properties": {} } }
        ]));
        check_list("why_unavailable", &unavailable);
    }

    #[test]
    fn spot_checks_and_unknown_tools() {
        assert_eq!(
            annotations("list_tasks"),
            Some(hints(true, false, true, false))
        );
        assert_eq!(
            annotations("request_host_command"),
            Some(hints(false, true, false, true))
        );
        assert_eq!(
            annotations("draft_mail"),
            Some(hints(false, false, false, true))
        );
        assert_eq!(
            annotations("start_task"),
            Some(hints(false, false, false, false))
        );
        assert!(annotations("third_party_tool").is_none());

        let unknown = attach(json!([{ "name": "third_party_tool", "inputSchema": {} }]));
        assert!(unknown[0].get("annotations").is_none());
    }

    #[test]
    fn help_for_ignores_annotations() {
        let raw = json!([
            { "name": "list_tasks", "description": "List tasks.", "inputSchema": { "type": "object", "properties": {} } }
        ]);
        assert_eq!(
            super::super::team::help_for(&raw),
            super::super::team::help_for(&attach(raw.clone()))
        );
    }
}
