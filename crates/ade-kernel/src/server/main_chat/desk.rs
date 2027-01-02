//! What the computer itself tells the user with a notification. The page cannot do this: once its
//! window is put away, the system lets it sleep after some minutes.

use super::devices::phone;
use super::*;

const MAX_TEXT: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum About {
    /// A task cannot go on without the user.
    Needs,
    /// A task ended.
    Ended,
    /// A Bot wrote something.
    Said,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ring {
    /// Stays the same for the same thing, so that it is told once.
    pub key: String,
    pub about: About,
    /// The Bot it is about.
    pub bot: String,
    pub title: String,
    pub text: String,
}

/// The first paragraph without the signs of Markdown.
fn short(words: &str) -> String {
    let first = words.trim_start().split("\n\n").next().unwrap_or_default();
    let clean: String = first.chars().filter(|c| !matches!(c, '*' | '`' | '#' | '>')).collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    match clean.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => format!("{}…", &clean[..end]),
        None => clean,
    }
}

/// Wakes up when something in the chats changed.
pub fn changes(pool: &RepoPool) -> broadcast::Receiver<String> {
    pool.main_chats.events.subscribe()
}

/// Everything that is worth a notification now. Who shows them remembers which were there before.
pub async fn rings(pool: &RepoPool) -> Vec<Ring> {
    let state = state_of(pool).await;
    let settings = pool.settings.read().await.clone();
    let said = state.chat.messages.values().flatten().filter(|m| m.role == ChatRole::User);
    let sample = said.max_by_key(|m| m.created_at_ms).map(|m| m.content.clone()).unwrap_or_default();
    let english = im::Words::pick(&settings, &sample).is_english();
    let say = |zh: &str, en: &str| if english { en } else { zh }.to_string();
    let name = |id: &str| settings.bots.iter().find(|b| b.id == id).map_or_else(|| "Tomo".to_string(), |b| b.name.clone());
    let mut rings = Vec::new();

    let runs = serde_json::to_value(&state.runs).unwrap_or_default();
    let open = phone::tasks(pool, &runs, &serde_json::Value::Null).await;
    for task in open["open"].as_array().into_iter().flatten().filter(|t| t["status"] == "needs_you") {
        let reason = task["reason"].as_str().unwrap_or_default();
        if reason.starts_with("quota") || task["ordered_by"].is_string() {
            continue;
        }
        let bot_id = task["bot_id"].as_str().unwrap_or_default();
        let bot = name(bot_id);
        let ask = &task["ask"];
        let question = ask["question"].as_str().unwrap_or_default();
        let what = match reason {
            "question" if ask["command"].is_string() => say("想在电脑上运行一条命令", "Wants to run a command"),
            "question" => short(question),
            "interrupted" => say("任务中断了", "A task stopped"),
            "checks" => say("检查没有通过", "The checks failed"),
            "conflict" => say("改动有冲突", "The changes conflict"),
            _ => say("结果等你确认", "A result waits for you"),
        };
        let title = task["title"].as_str().unwrap_or_default();
        rings.push(Ring {
            key: format!("need:{}:{}:{reason}:{question}", task["id"], task["updated_at_ms"]),
            about: About::Needs,
            bot: bot_id.to_string(),
            title: if english { format!("{bot} needs you") } else { format!("{bot}需要你") },
            text: if reason == "question" && !ask["command"].is_string() { what } else { format!("{what}: {title}") },
        });
    }
    for run in state.runs.values().filter(|r| r.ordered_by.is_none()) {
        let title = match run.status {
            RunStatus::Done => say("任务完成", "A task is done"),
            RunStatus::Failed => say("任务失败", "A task failed"),
            _ => continue,
        };
        let key = format!("end:{}:{}", run.id, run.attempt_id);
        rings.push(Ring { key, about: About::Ended, bot: run.bot_id.clone(), title, text: run.title.clone() });
    }
    for (channel, all) in &state.chat.messages {
        let Some(last) = all.last().filter(|m| m.role != ChatRole::User) else { continue };
        let failed = matches!(last.system_event, Some(ChatSystemEvent::TurnFailed { .. }));
        // The task itself was told about already.
        if (last.system_event.is_some() && !failed) || !last.runs.is_empty() || last.spoken {
            continue;
        }
        let bot_id = last.bot_id.as_deref().or(channel.strip_prefix("bot:"));
        let bot = bot_id.map_or_else(|| last.author_name.clone(), name);
        let text = if failed { say("这次回答出错了", "The answer failed") } else { short(&last.words()) };
        rings.push(Ring { key: format!("said:{channel}:{}", last.id), about: About::Said, bot: bot_id.unwrap_or_default().to_string(), title: bot, text });
    }
    rings
}
