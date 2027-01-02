//! Decides when the phone rings. Only two things are worth it: a Bot said something, or a task needs
//! the user. There is one notification for each chat, and a newer one takes its place.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What one computer shows right now.
pub struct Scene<'a> {
    pub computer: &'a str,
    pub name: &'a str,
    pub online: bool,
    /// Somebody sits at it and sees everything there.
    pub at_desk: bool,
    pub bots: &'a Value,
    pub tasks: &'a Value,
    pub chats: BTreeMap<&'a str, &'a Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Ring {
    /// Shows a notification. `open` leads to what it is about.
    Show { key: String, needs: bool, title: String, text: String, open: String },
    /// What it was about is settled.
    Clear { key: String },
}

/// What the user was told already.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Told {
    /// Last message, by computer and chat.
    messages: BTreeMap<String, u64>,
    /// What a task needed, by computer and task.
    needs: BTreeMap<String, String>,
}

pub struct Rings {
    path: PathBuf,
    told: Told,
    chinese: bool,
}

fn text<'a>(of: &'a Value, key: &str) -> &'a str {
    of[key].as_str().unwrap_or_default()
}

/// The first paragraph of a message, without the signs of Markdown.
fn short(words: &str) -> String {
    let first = words.trim_start().split("\n\n").next().unwrap_or_default();
    let clean: String = first.chars().filter(|c| !matches!(c, '*' | '`' | '#' | '>')).collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    match clean.char_indices().nth(120) {
        Some((end, _)) => format!("{}…", &clean[..end]),
        None => clean,
    }
}

impl Rings {
    pub fn open(dir: &Path, chinese: bool) -> Self {
        let path = dir.join("rings.json");
        let told = std::fs::read(&path).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        Self { path, told, chinese }
    }

    fn say(&self, english: &str, chinese: &str) -> String {
        if self.chinese { chinese } else { english }.to_string()
    }

    fn need(&self, task: &Value) -> String {
        let title = text(task, "title");
        let ask = &task["ask"];
        let what = match text(task, "reason") {
            "question" if ask["command"].is_string() => self.say("Wants to run a command", "想在电脑上运行一条命令"),
            "question" => return short(text(ask, "question")),
            "interrupted" => self.say("A task stopped", "任务中断了"),
            "checks" => self.say("The checks failed", "检查没有通过"),
            "conflict" => self.say("The changes conflict", "改动有冲突"),
            _ => self.say("A result waits for you", "结果等你确认"),
        };
        format!("{what}: {title}")
    }

    /// Looks at a computer after news. `seen` tells that the user has the app open.
    pub fn look(&mut self, scene: &Scene<'_>, seen: bool) -> Vec<Ring> {
        if !scene.online {
            return Vec::new();
        }
        let mut rings: BTreeMap<String, Ring> = BTreeMap::new();
        let mut changed = false;
        let name_of = |bot: &str| {
            let bots = scene.bots.as_array().into_iter().flatten();
            bots.clone().find(|b| text(b, "id") == bot).map(|b| text(b, "name").to_string())
        };
        // A Bot also says in its chat what a task needs. That is one thing, not two.
        let waiting: Vec<u64> = scene.tasks["open"].as_array().into_iter().flatten()
            .filter(|t| text(t, "status") == "needs_you").filter_map(|t| t["id"].as_u64()).collect();
        for (chat, shown) in &scene.chats {
            let key = format!("{}/{chat}", scene.computer);
            let messages = shown["messages"].as_array();
            let newest = messages.and_then(|all| all.last()).filter(|m| {
                let event = &m["system_event"];
                text(m, "role") != "user" && (event.is_null() || event["kind"] == "turn_failed")
            });
            let id = messages.and_then(|all| all.last()).and_then(|m| m["id"].as_u64()).unwrap_or_default();
            let before = self.told.messages.get(&key).copied();
            if before == Some(id) {
                continue;
            }
            self.told.messages.insert(key.clone(), id);
            changed = true;
            // A chat that is seen for the first time has nothing new, and one with the user's own
            // words last was read.
            let (Some(before), Some(newest)) = (before, newest) else { continue };
            let of_task = newest["runs"].as_array().into_iter().flatten().filter_map(Value::as_u64).any(|r| waiting.contains(&r));
            let heard = newest["spoken"] == true;
            if id > before && !seen && !scene.at_desk && !of_task && !heard {
                // A failed answer names no Bot.
                let title = name_of(text(newest, "bot_id")).or_else(|| name_of(chat.trim_start_matches("bot:")))
                    .unwrap_or_else(|| scene.name.to_string());
                let words = match newest["system_event"].is_null() {
                    true => short(text(newest, "content")),
                    false => self.say("The answer failed", "这次回答出错了"),
                };
                rings.insert(key.clone(), Ring::Show {
                    open: key.clone(), key, needs: false, title, text: words,
                });
            }
        }
        let open = scene.tasks["open"].as_array().into_iter().flatten();
        let mut needs: BTreeMap<String, (String, &Value)> = BTreeMap::new();
        for task in open.filter(|t| text(t, "status") == "needs_you" && !text(t, "reason").starts_with("quota")) {
            // Its question comes a moment after its state.
            if text(task, "reason") == "question" && task["ask"].is_null() {
                continue;
            }
            let what = format!("{}|{}", text(task, "reason"), text(&task["ask"], "question"));
            needs.insert(format!("{}/{}", scene.computer, task["id"]), (what, task));
        }
        let of_here = format!("{}/", scene.computer);
        let settled: Vec<String> = self.told.needs.keys().filter(|k| k.starts_with(&of_here) && !needs.contains_key(*k)).cloned().collect();
        for key in settled {
            self.told.needs.remove(&key);
            changed = true;
            rings.insert(format!("need:{key}"), Ring::Clear { key: format!("need:{key}") });
        }
        for (key, (what, task)) in needs {
            // At the desk it waits: the user may leave without having seen to it.
            if self.told.needs.get(&key) == Some(&what) || (scene.at_desk && !seen) {
                continue;
            }
            self.told.needs.insert(key.clone(), what);
            changed = true;
            if seen {
                continue;
            }
            let chat = format!("{}/{}", scene.computer, text(task, "channel_id"));
            // The Bot says it in the chat as well.
            rings.remove(&chat);
            let title = name_of(text(task, "bot_id")).unwrap_or_else(|| scene.name.to_string());
            let title = match self.chinese {
                true => format!("{title}需要你"),
                false => format!("{title} needs you"),
            };
            rings.insert(format!("need:{key}"), Ring::Show {
                open: format!("{chat}#{}", task["id"]), key: format!("need:{key}"), needs: true, title, text: self.need(task),
            });
        }
        if changed {
            let _ = serde_json::to_vec(&self.told).map(|raw| std::fs::write(&self.path, raw));
        }
        rings.into_values().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct World {
        bots: Value,
        tasks: Value,
        chat: Value,
        at_desk: bool,
    }

    impl World {
        fn new() -> Self {
            Self { bots: json!([{ "id": "a", "name": "阿克" }]), tasks: json!({ "open": [] }), chat: json!({ "messages": [] }), at_desk: false }
        }

        fn says(&mut self, id: u64, role: &str, words: &str) {
            self.chat["messages"].as_array_mut().unwrap().push(json!({ "id": id, "role": role, "bot_id": "a", "content": words }));
        }

        fn look(&self, rings: &mut Rings, seen: bool) -> Vec<Ring> {
            let chats = BTreeMap::from([("bot:a", &self.chat)]);
            let scene = Scene { computer: "c", name: "Mac", online: true, at_desk: self.at_desk, bots: &self.bots, tasks: &self.tasks, chats };
            rings.look(&scene, seen)
        }
    }

    fn words(rings: &[Ring]) -> Vec<String> {
        rings.iter().map(|r| match r {
            Ring::Show { title, text, .. } => format!("{title}: {text}"),
            Ring::Clear { key } => format!("clear {key}"),
        }).collect()
    }

    #[test]
    fn a_question_rings_once_although_the_bot_says_it_too() {
        let dir = tempfile::tempdir().unwrap();
        let mut rings = Rings::open(dir.path(), true);
        let mut world = World::new();
        world.look(&mut rings, false);
        let task = |ask: Value| json!({ "open": [{ "id": 7, "title": "改标题", "status": "needs_you", "reason": "question", "bot_id": "a", "channel_id": "bot:a", "updated_at_ms": 1, "ask": ask }] });
        world.tasks = task(Value::Null);
        assert!(world.look(&mut rings, false).is_empty(), "the question is not there yet");
        world.tasks = task(json!({ "question": "用红色吗？" }));
        assert_eq!(words(&world.look(&mut rings, false)), ["阿克需要你: 用红色吗？"]);
        world.tasks["open"][0]["updated_at_ms"] = json!(2);
        world.chat["messages"].as_array_mut().unwrap().push(json!({ "id": 9, "role": "bot", "bot_id": "a", "content": "有个问题等你", "runs": [7] }));
        assert!(world.look(&mut rings, false).is_empty());
    }

    #[test]
    fn what_was_heard_in_a_call_rings_no_more() {
        let dir = tempfile::tempdir().unwrap();
        let mut rings = Rings::open(dir.path(), true);
        let mut world = World::new();
        world.says(1, "user", "在吗");
        world.look(&mut rings, false);
        world.says(2, "bot", "听得见。");
        world.chat["messages"][1]["spoken"] = json!(true);
        assert!(world.look(&mut rings, false).is_empty());
        world.says(3, "bot", "做好了");
        assert_eq!(world.look(&mut rings, false).len(), 1);
    }

    #[test]
    fn it_rings_once_for_what_a_bot_says() {
        let dir = tempfile::tempdir().unwrap();
        let mut rings = Rings::open(dir.path(), true);
        let mut world = World::new();
        world.says(1, "bot", "早就说过的话");
        assert!(world.look(&mut rings, false).is_empty(), "the first look");
        world.says(2, "user", "做吧");
        assert!(world.look(&mut rings, false).is_empty(), "own words");
        world.says(3, "bot", "**做完了**\n\n看看 `a.txt`");
        assert_eq!(words(&world.look(&mut rings, false)), ["阿克: 做完了"]);
        assert!(world.look(&mut rings, false).is_empty());
        // The service was ended and started again.
        let mut rings = Rings::open(dir.path(), true);
        assert!(world.look(&mut rings, false).is_empty());
        for (seen, at_desk) in [(true, false), (false, true)] {
            let id = world.chat["messages"].as_array().unwrap().len() as u64 + 1;
            world.says(id, "bot", "又一句");
            world.at_desk = at_desk;
            assert!(world.look(&mut rings, seen).is_empty(), "the user sees it anyway");
            world.at_desk = false;
            assert!(world.look(&mut rings, false).is_empty(), "and it stays seen");
        }
    }

    #[test]
    fn a_need_waits_until_the_user_leaves_the_desk_and_goes_when_it_is_settled() {
        let dir = tempfile::tempdir().unwrap();
        let mut rings = Rings::open(dir.path(), true);
        let mut world = World::new();
        world.look(&mut rings, false);
        world.at_desk = true;
        world.tasks = json!({ "open": [{ "id": 7, "status": "needs_you", "reason": "question", "channel_id": "bot:a", "bot_id": "a",
            "title": "登录", "updated_at_ms": 5, "ask": { "question": "用哪种？", "command": null } }] });
        assert!(world.look(&mut rings, false).is_empty());
        world.at_desk = false;
        world.says(1, "user", "x");
        world.look(&mut rings, false);
        let mut fresh = Rings::open(&dir.path().join("none"), true);
        world.look(&mut fresh, true);
        world.says(2, "bot", "我有个问题");
        world.tasks["open"][0]["ask"] = json!({ "question": "跑吗？", "command": "rm x" });
        assert_eq!(words(&world.look(&mut fresh, false)), ["阿克需要你: 想在电脑上运行一条命令: 登录"], "one notification for both");
        assert!(world.look(&mut fresh, false).is_empty());
        world.tasks = json!({ "open": [] });
        assert_eq!(words(&world.look(&mut fresh, false)), ["clear need:c/7"]);
    }
}
