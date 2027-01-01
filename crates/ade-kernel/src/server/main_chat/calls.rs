//! A transcript is already answered. Only a handoff puts its original message on the turn queue.

use super::*;
use serde_json::{json, Value};

pub(in crate::server) async fn bot(pool: &RepoPool, channel: &str) -> Result<BotProfile, HttpError> {
    channel_bots(&*pool.settings.read().await, channel)?.pop().ok_or((StatusCode::NOT_FOUND, "bot".into()))
}

pub(in crate::server) async fn record(
    pool: &RepoPool,
    channel: &str,
    role: ChatRole,
    text: &str,
) -> Result<u64, HttpError> {
    let bot = bot(pool, channel).await?;
    if text.trim().is_empty() || text.len() > MAX_CHAT_MESSAGE_BYTES || text.contains('\0') {
        return Err((StatusCode::BAD_REQUEST, "invalid transcript".into()));
    }
    let (id, name) =
        if role == ChatRole::User { (None, pool.human_principal.clone()) } else { (Some(bot.id), bot.name) };
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    let store = main.chat(&mut data, channel).map_err(internal)?;
    let message =
        store.append_message(channel.into(), role, id, name, text.into(), now_ms(), None, vec![], vec![], false);
    store.save().map_err(internal)?;
    main.changed();
    Ok(message.id)
}

pub(in crate::server) async fn hand(pool: &RepoPool, channel: &str, id: u64) -> Result<(), HttpError> {
    bot(pool, channel).await?;
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    if pool.shutting_down.load(Ordering::SeqCst) || data.chats.get(channel).and_then(|s| s.get_message(id)).is_none() {
        return Err((StatusCode::CONFLICT, "chat unavailable".into()));
    }
    queue(main, &mut data, channel, id)?;
    drop(data);
    main.changed();
    turn::wake(pool, channel);
    Ok(())
}

pub(in crate::server) async fn history(pool: &RepoPool, channel: &str, before: u64) -> Vec<Value> {
    let data = pool.main_chats.data.lock().await;
    let Some(store) = data.chats.get(channel) else { return vec![] };
    let floor = store.context_floor(channel);
    let mut recent: Vec<_> = store
        .messages()
        .get(channel)
        .into_iter()
        .flatten()
        .rev()
        .filter(|m| m.id > floor && m.id < before && m.system_event.is_none())
        .take(16)
        .map(|m| {
            json!({"role": if m.role == ChatRole::User { "user" } else { "assistant" },
            "content": m.words().chars().take(4000).collect::<String>()})
        })
        .collect();
    recent.reverse();
    recent
}

#[derive(Default)]
pub(in crate::server) struct Tasks {
    pub(in crate::server) open: Vec<Value>,
    pub(in crate::server) approval: Option<Value>,
}

pub(in crate::server) async fn tasks(pool: &RepoPool, channel: &str) -> Tasks {
    let mine: Vec<_> = pool
        .main_chats
        .data
        .lock()
        .await
        .index
        .runs
        .values()
        .filter(|r| r.channel_id == channel && !r.is_over())
        .cloned()
        .collect();
    let mut tasks = Tasks::default();
    for run in mine {
        let Some(snap) = runs::current(pool, &run).await else { continue };
        let reason = snap.reason.as_deref();
        let command = reason == Some("question")
            && devices::phone::question(pool, run.id).await.is_none_or(|q| q["host_command"].is_string());
        let kind = if command {
            Some("command")
        } else if matches!(reason, Some("review" | "merge" | "untrusted")) {
            Some("merge")
        } else if snap.question.as_deref().is_some_and(sensitive) {
            Some("question")
        } else {
            None
        };
        if let Some(kind) = kind {
            tasks.approval.get_or_insert(json!({"run":run.id,"kind":kind}));
        }
        tasks.open.push(json!({"title":run.title,"project":run.project,"status":snap.status,
            "reason":reason,"question":snap.question,"needs_click":kind.is_some()}));
    }
    if tasks.approval.is_none() {
        for draft in super::super::connect::open_drafts(&pool.settings_path) {
            let d = serde_json::to_value(draft).unwrap_or_default();
            if d["bot_id"].as_str() == channel.strip_prefix("bot:") && d["state"] != "sending" {
                tasks.approval = Some(json!({"kind":"mail","draft":d["id"]}));
                break;
            }
        }
    }
    tasks
}

// A Bot can also ask about a destructive action in an ordinary text question.
pub(in crate::server) fn sensitive(text: &str) -> bool {
    let text = text.to_lowercase();
    [
        "删除",
        "删掉",
        "合入",
        "合并代码",
        "批准命令",
        "运行命令",
        "执行命令",
        "发送邮件",
        "发邮件",
        "delete ",
        "merge ",
        "approve command",
        "run the command",
        "send mail",
        "send the email",
    ]
    .iter()
    .any(|word| text.contains(word))
}
