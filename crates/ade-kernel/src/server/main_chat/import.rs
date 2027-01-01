//! Brings the chats of earlier versions, which were kept per project, into the main chats.

use super::*;

/// Files in the state folder of a project: the live one, and the copy made before the import.
const OLD_FILE: &str = "chat.json";
const BACKUP_FILE: &str = "chat.before-main-chat.json";

/// Labels of the projects Tomo knows, by the name of their state folder.
async fn known_projects(pool: &RepoPool) -> BTreeMap<String, String> {
    let recent = pool.settings_path.with_file_name("recent-repos.json");
    let mut paths: Vec<String> = std::fs::read(recent)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    paths.extend(pool.repo_paths().await);
    paths
        .iter()
        .filter_map(|p| {
            let layout =
                ade_workspace::WorkspaceLayout::resolve(FsPath::new(p), None, None, None).ok()?;
            Some((layout.repo_slug, runs::project_label(p, &paths)))
        })
        .collect()
}

/// Name of a project from its state folder, `<name>-<hash>`.
fn project_of(state_dir: &FsPath, known: &BTreeMap<String, String>) -> String {
    let name = state_dir.file_name().unwrap_or_default().to_string_lossy();
    if let Some(label) = known.get(name.as_ref()) {
        return label.clone();
    }
    match name.rsplit_once('-') {
        Some((project, _)) => project.to_string(),
        None => name.into_owned(),
    }
}

/// Runs once. The old files stay where they are, next to a copy of their state before the import.
pub(super) async fn import_old_chats(pool: &RepoPool) {
    let main = &pool.main_chats;
    if main.data.lock().await.index.imported {
        return;
    }
    let settings = pool.settings.read().await.clone();
    let home = pool.settings_path.parent().and_then(FsPath::parent);
    let known = known_projects(pool).await;
    let mut found: BTreeMap<String, Vec<ChatMessage>> = BTreeMap::new();
    let dirs = home.map(|h| h.join("state")).and_then(|d| std::fs::read_dir(d).ok());
    for dir in dirs.into_iter().flatten().flatten().map(|e| e.path()) {
        let old = dir.join(OLD_FILE);
        if !old.is_file() {
            continue;
        }
        if let Err(e) = std::fs::copy(&old, dir.join(BACKUP_FILE)) {
            tracing::error!(path = %old.display(), error = %e, "old chat is not imported: no backup");
            continue;
        }
        copy_attachments(&dir, &main.files);
        let project = project_of(&dir, &known);
        for (channel, messages) in ChatStore::load(old).messages() {
            for (channel, message) in assign(channel, messages, &settings, &project) {
                found.entry(channel).or_default().push(message);
            }
        }
    }
    let mut data = main.data.lock().await;
    for (channel, mut messages) in found {
        messages.sort_by_key(|m| m.created_at_ms);
        let stored = main
            .chat(&mut data, &channel)
            .and_then(|store| {
                store.import_messages(&channel, messages);
                store.save()
            });
        if let Err(e) = stored {
            tracing::error!(channel, error = %e, "failed to import an old chat");
            return;
        }
    }
    data.index.imported = true;
    if let Err(e) = main.save_index(&mut data) {
        tracing::error!(error = %e, "failed to save the main chat index");
    }
    drop(data);
    main.changed();
}

/// Finds the main chat each message belongs to. What the user told the former main Bot goes to the
/// Bot that took it over.
fn assign(
    channel: &str,
    messages: &[ChatMessage],
    settings: &UserSettings,
    project: &str,
) -> Vec<(String, ChatMessage)> {
    let known = |id: &str| settings.bots.iter().any(|b| b.id == id);
    let fallback = settings.bots.iter().find(|b| b.enabled).map(|b| b.id.clone());
    let mut out = Vec::new();
    for (n, message) in messages.iter().enumerate() {
        if message.system_event.is_some() {
            continue;
        }
        let target = if channel == crate::chat::FORMER_MAIN_CHANNEL {
            let taken_by = |m: &ChatMessage| {
                let step = m.dispatch.as_ref().and_then(|d| d.steps.first());
                m.bot_id.clone().or_else(|| step.map(|s| s.bot_id.clone()))
            };
            let answer = messages[n..]
                .iter()
                .take_while(|m| m.id == message.id || m.role != ChatRole::User)
                .find_map(taken_by);
            let Some(bot) = answer.filter(|id| known(id)).or_else(|| fallback.clone()) else {
                continue;
            };
            format!("bot:{bot}")
        } else if channel.strip_prefix("bot:").is_some_and(|id| !known(id)) {
            continue;
        } else {
            channel.to_string()
        };
        let mut message = message.clone();
        message.channel_id.clone_from(&target);
        // Links point into one project, so they mean nothing in a chat for all of them.
        message.dispatch = None;
        message.comparison = None;
        message.linked_work_item_ids.clear();
        message.linked_attempt_ids.clear();
        message.pending_confirmation = false;
        message.source_message_id = None;
        message.project = Some(project.to_string());
        if message.role == ChatRole::Superagent {
            message.role = ChatRole::Bot;
            message.bot_id = target.strip_prefix("bot:").map(str::to_string);
            if let Some(bot) = settings.bots.iter().find(|b| Some(&b.id) == message.bot_id.as_ref()) {
                message.author_name.clone_from(&bot.name);
            }
        }
        out.push((target, message));
    }
    out
}

fn copy_attachments(state_dir: &FsPath, files: &FsPath) {
    let Ok(from) = std::fs::read_dir(state_dir.join("attachments")) else {
        return;
    };
    let Ok(to) = chat_attachments_dir(files) else {
        return;
    };
    for entry in from.flatten() {
        let name = entry.file_name();
        let plain = entry.file_type().is_ok_and(|t| t.is_file());
        if plain && is_valid_attachment_file(&name.to_string_lossy()) && !to.join(&name).exists() {
            let _ = std::fs::copy(entry.path(), to.join(&name));
        }
    }
}
