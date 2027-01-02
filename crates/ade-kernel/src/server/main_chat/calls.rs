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
    if let Some(kept) = store.get_message_mut(message.id) {
        kept.spoken = true;
    }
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

// The call socket has no arbiter token. Details and decisions stay on the authenticated APIs.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(in crate::server) enum Approval {
    Command { run: u64, attempt: u64, ask: u64 },
    Merge { run: u64, attempt: u64, revision: u64, untrusted: bool },
    Mail { draft: u64, version: u64 },
}

#[derive(Default)]
pub(in crate::server) struct Tasks {
    pub(in crate::server) open: Vec<Value>,
    pub(in crate::server) approvals: Vec<Approval>,
    pub(in crate::server) needs_click: bool,
    pub(in crate::server) blocked: Vec<u64>,
}

pub(in crate::server) async fn tasks(pool: &RepoPool, channel: &str) -> Tasks {
    let bot = channel.strip_prefix("bot:").unwrap_or_default();
    let mine: Vec<_> = pool
        .main_chats
        .data
        .lock()
        .await
        .index
        .runs
        .values()
        .filter(|r| !r.is_over() && (r.channel_id == channel || r.lead_bot_id == bot || r.bot_id == bot))
        .cloned()
        .collect();
    let mut tasks = Tasks::default();
    for task in mine {
        let Some(snap) = runs::current(pool, &task).await else {
            continue;
        };
        let (run, attempt) = (task.id, task.attempt_id);
        let reason = snap.reason.as_deref();
        let mut click = snap.question.as_deref().is_some_and(sensitive);
        if reason == Some("question") {
            if let Some(q) = devices::phone::question(pool, run).await {
                if q["host_command"].is_string() {
                    click = true;
                    if let Some(ask) = q["ask_id"].as_u64().filter(|_| q["attempt_id"] == attempt) {
                        tasks.approvals.push(Approval::Command { run, attempt, ask });
                    }
                }
            } else {
                click = true;
            }
        } else if let Some(why @ ("review" | "merge" | "untrusted")) = reason {
            click = true;
            if task.far.is_none() {
                tasks.approvals.push(Approval::Merge {
                    run,
                    attempt,
                    revision: snap.revision,
                    untrusted: snap.tainted || why == "untrusted",
                });
            }
        }
        if click {
            tasks.blocked.push(run);
        }
        tasks
            .open
            .push(json!({"title":task.title,"project":task.project,"status":snap.status,
            "reason":reason,"question":snap.question,"needs_click":click}));
    }
    for (draft, version, state) in super::super::connect::call_mail(&pool.settings_path, bot) {
        if state == "waiting" {
            tasks.approvals.push(Approval::Mail { draft, version });
        }
        tasks.needs_click |= state == "failed";
    }
    tasks.needs_click |= !tasks.blocked.is_empty() || !tasks.approvals.is_empty();
    tasks
}

impl Approval {
    // Read the actual outcome even if another page handled the card. None means still in flight.
    pub(in crate::server) async fn result(self, pool: &RepoPool, channel: &str) -> Option<&'static str> {
        let (id, attempt) = match self {
            Self::Mail { draft, version } => {
                let bot = channel.strip_prefix("bot:")?;
                let mail = super::super::connect::call_mail(&pool.settings_path, bot);
                return match mail.iter().find(|d| d.0 == draft && d.1 == version).map(|d| d.2) {
                    Some("sending") => None,
                    Some("sent") => Some("邮件发出去了。"),
                    Some("dropped") => Some("好，这封邮件不发了。"),
                    Some("failed") => Some("邮件发送没能确认，请到聊天里查看。"),
                    _ => Some(""),
                };
            }
            Self::Command { run, attempt, .. } | Self::Merge { run, attempt, .. } => (run, attempt),
        };
        let run = pool.main_chats.data.lock().await.index.runs.get(&id).cloned();
        let Some(run) = run.filter(|r| r.attempt_id == attempt) else {
            return Some("");
        };
        let Some(entry) = pool.get_mounted(&run.repo_path).await else {
            return Some("");
        };
        let aid = AttemptId(attempt);
        if let Self::Command { ask, .. } = self {
            let k = entry.state.kernel.lock().await;
            let ask = ade_proto::AskId(ask);
            if k.is_clarification_open(aid, ask) {
                return None;
            }
            return Some(match k.answer_to(ask) {
                Some(ade_proto::AnswerChoice::Option(o)) if o.0 == team::APPROVE_OPTION => "命令已批准。",
                Some(_) => "好，这条命令不执行。",
                None => "",
            });
        }
        if entry.state.attempt_ops.lock().ok()?.get(&aid) == Some(&AttemptOpState::Verifying) {
            return None;
        }
        let k = entry.state.kernel.lock().await;
        Some(match k.attempts.get(&aid).map(|a| a.state) {
            Some(ade_proto::AttemptState::Integrated) => "改动已合入。",
            Some(ade_proto::AttemptState::WaitingHuman | ade_proto::AttemptState::Failed) => {
                "改动还没合入，请到任务里查看。"
            }
            _ => "",
        })
    }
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
