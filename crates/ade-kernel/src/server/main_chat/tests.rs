use super::tools::Tools;
use super::*;
use crate::multi_repo::build_pool_router;
use axum::body::{to_bytes, Body};
use tower::ServiceExt;

const PORT: u16 = crate::server::tests::TEST_PORT;

pub(in crate::server) struct Fixture {
    pub(in crate::server) pool: RepoPool,
    app: Router,
    pub(super) projects: Vec<PathBuf>,
    _tmp: tempfile::TempDir,
}

fn git_repo(dir: &FsPath) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("README.md"), "# demo\n").unwrap();
    let git = |args: &[&str]| {
        ade_workspace::run_safe_git(dir, ade_proto::GitOpClass::WorktreeLocal, args).unwrap();
    };
    git(&["init", "-b", "main"]);
    git(&["add", "."]);
    git(&["-c", "user.name=T", "-c", "user.email=t@local", "commit", "-m", "init"]);
}

pub(super) fn mock_bot(id: &str, name: &str) -> BotProfile {
    let mut bot = crate::settings::default_bots().remove(0);
    bot.id = id.to_string();
    bot.name = name.to_string();
    bot.driver = "mock".to_string();
    bot.builtin = false;
    bot.enabled = true;
    bot
}

/// Two open projects that share their folder name, and two Bots without a real engine.
pub(in crate::server) async fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let settings = UserSettings {
        bots: vec![mock_bot("bot-a", "Ann"), mock_bot("bot-b", "Ben")],
        chat_groups: vec![crate::settings::ChatGroup {
            id: "g".to_string(),
            name: "Team".to_string(),
            description: String::new(),
            member_bot_ids: vec!["bot-a".to_string(), "bot-b".to_string()],
            category_id: None,
            pinned: false,
            created_at_ms: 0,
        }],
        default_projects_root: ade_proto::os::canonicalize(tmp.path()).unwrap().join("projects").to_string_lossy().into_owned(),
        ..UserSettings::default()
    };
    let pool = RepoPool::new(
        "token-0123456789".to_string(),
        PORT,
        "code".to_string(),
        "local-human".to_string(),
        settings,
        tmp.path().join("home/config/settings.json"),
    );
    let mut projects = Vec::new();
    for (n, name) in ["shop", "blog"].into_iter().enumerate() {
        let repo = tmp.path().join(name).join("app");
        git_repo(&repo);
        pool.open_or_mount_with_overrides(
            repo.clone(),
            false,
            n == 0,
            Some(tmp.path().join(format!("state-{name}"))),
            Some(tmp.path().join(format!("ws-{name}"))),
        )
        .await
        .unwrap();
        projects.push(ade_proto::os::canonicalize(repo).unwrap());
    }
    Fixture { app: build_pool_router(pool.clone()), pool, projects, _tmp: tmp }
}

impl Fixture {
    pub(in crate::server) async fn call(&self, method: &str, uri: &str, body: serde_json::Value) -> (StatusCode, serde_json::Value) {
        let req = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", format!("127.0.0.1:{PORT}"))
            .header("content-type", "application/json")
            .header("x-ade-arbiter-token", "token-0123456789")
            .body(Body::from(body.to_string()))
            .unwrap();
        let resp = self.app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let raw = to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap();
        (status, serde_json::from_slice(&raw).unwrap_or(serde_json::Value::Null))
    }

    pub(super) async fn say(&self, channel: &str, text: &str) {
        let uri = format!("/api/v1/chat/channels/{channel}/messages");
        let (status, body) = self.call("POST", &uri, serde_json::json!({ "content": text })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    pub(super) async fn messages(&self, channel: &str) -> Vec<ChatMessage> {
        let data = self.pool.main_chats.data.lock().await;
        let store = data.chats.get(channel);
        store.and_then(|s| s.messages().get(channel)).cloned().unwrap_or_default()
    }

    pub(super) async fn idle(&self, channel: &str) {
        for _ in 0..400 {
            if !self.pool.main_chats.busy.lock().unwrap().contains(channel) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("'{channel}' did not become idle");
    }

    pub(super) fn tools(&self, trust: TrustLevel) -> Tools {
        Tools {
            pool: self.pool.clone(),
            auth: TurnAuth {
                channel_id: "bot:bot-a".to_string(),
                bot_id: "bot-a".to_string(),
                trust,
                via: None,
                touched: Arc::default(),
                outside: Arc::default(),
                asked: Vec::new(),
                cards: Arc::default(),
            },
        }
    }

    pub(super) async fn run_view(&self, id: u64) -> serde_json::Value {
        let (_, state) = self.call("GET", "/api/v1/chat/state", serde_json::Value::Null).await;
        state["runs"][id.to_string()].clone()
    }
}

#[tokio::test]
async fn a_bot_has_one_chat_for_all_projects_and_it_survives_a_restart() {
    let f = fixture().await;
    f.say("bot:bot-a", "first").await;
    f.idle("bot:bot-a").await;
    // Another project in front changes nothing about the chat.
    f.pool.select_active(&f.projects[1].to_string_lossy()).await.unwrap();
    f.say("bot:bot-a", "second").await;
    f.idle("bot:bot-a").await;

    let (_, state) = f.call("GET", "/api/v1/chat/state", serde_json::Value::Null).await;
    let texts: Vec<&str> = state["messages"]["bot:bot-a"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["content"].as_str().unwrap())
        .collect();
    assert_eq!(texts.len(), 4);
    assert_eq!((texts[0], texts[2]), ("first", "second"));
    assert!(texts[3].contains("User: first"), "a new session gets the history: {}", texts[3]);
    assert!(state["runs"].as_object().unwrap().is_empty(), "talking starts no task");

    let again = MainChats::load(&f.pool.settings_path);
    let data = again.data.lock().await;
    assert_eq!(data.chats["bot:bot-a"].messages()["bot:bot-a"].len(), 4);
}

#[tokio::test]
async fn messages_sent_during_a_turn_are_answered_next() {
    let f = fixture().await;
    f.say("bot:bot-a", "one").await;
    f.say("bot:bot-a", "two").await;
    f.say("bot:bot-a", "three").await;
    f.idle("bot:bot-a").await;
    let all = f.messages("bot:bot-a").await;
    let answers: Vec<&ChatMessage> = all.iter().filter(|m| m.role == ChatRole::Bot).collect();
    let words: String = answers.iter().map(|m| m.content.as_str()).collect();
    for text in ["one", "two", "three"] {
        assert!(words.contains(text));
    }
    assert!(f.pool.main_chats.data.lock().await.index.waiting.is_empty());
}

#[tokio::test]
async fn a_group_is_answered_by_the_mentioned_bot_or_its_first_member() {
    let f = fixture().await;
    f.say("group:g", "hello").await;
    f.idle("group:g").await;
    f.say("group:g", "@Ben and you?").await;
    f.idle("group:g").await;
    let all = f.messages("group:g").await;
    let who: Vec<Option<&str>> = all.iter().map(|m| m.bot_id.as_deref()).collect();
    assert_eq!(who, [None, Some("bot-a"), None, Some("bot-b")]);
    let (status, _) = f
        .call("POST", "/api/v1/chat/channels/superagent/messages", serde_json::json!({ "content": "x" }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "the former main Bot is gone");
}

#[tokio::test]
async fn a_task_gets_the_words_since_the_last_task() {
    let f = fixture().await;
    let mut tools = f.tools(TrustLevel::InternalDerived);
    let say = async |role: ChatRole, text: &str, runs: Vec<u64>| {
        let mut data = f.pool.main_chats.data.lock().await;
        let store = f.pool.main_chats.chat(&mut data, "bot:bot-a").unwrap();
        let said = store.append_message_with_attachments(
            "bot:bot-a".to_string(), role, None, "x".to_string(), text.to_string(), 1, None,
            Vec::new(), Vec::new(), false, Vec::new(),
        );
        store.get_message_mut(said.id).unwrap().runs = runs;
        said.id
    };
    say(ChatRole::User, "Build a shop.", Vec::new()).await;
    say(ChatRole::Bot, "Started.", vec![9]).await;
    say(ChatRole::User, "It needs a cart.", Vec::new()).await;
    say(ChatRole::Bot, "What color?", Vec::new()).await;
    tools.auth.asked = vec![say(ChatRole::User, "Blue.", Vec::new()).await];
    let args = serde_json::json!({ "title": "Cart", "prompt": "Add a cart.", "project": "shop/app" });
    tools.call("start_task", args).await.unwrap();
    let shop = tools.projects().await.unwrap().remove(0).1;
    let prompts: Vec<String> = shop.state.attempt_meta.read().await.values().map(|m| m.prompt.clone()).collect();
    assert!(prompts.iter().any(|p| p.contains("> It needs a cart.\n\n> Blue.") && !p.contains("Build a shop")), "{prompts:?}");
}

#[tokio::test]
async fn the_computer_tells_what_a_bot_said_until_the_user_answers() {
    let f = fixture().await;
    let add = async |role: ChatRole, text: &str, runs: Vec<u64>| {
        let mut data = f.pool.main_chats.data.lock().await;
        let store = f.pool.main_chats.chat(&mut data, "bot:bot-a").unwrap();
        let bot = (role == ChatRole::Bot).then(|| "bot-a".to_string());
        let said = store.append_message(
            "bot:bot-a".to_string(), role, bot, "x".to_string(), text.to_string(), 1, None, Vec::new(), Vec::new(), false,
        );
        store.get_message_mut(said.id).unwrap().runs = runs;
    };
    add(ChatRole::Bot, "**做好了**，看一下。\n\n细节很多。", Vec::new()).await;
    let rings = desk::rings(&f.pool).await;
    assert_eq!(rings.len(), 1, "{rings:?}");
    assert_eq!((rings[0].about, rings[0].text.as_str()), (desk::About::Said, "做好了，看一下。"));
    add(ChatRole::User, "好", Vec::new()).await;
    assert!(desk::rings(&f.pool).await.is_empty());
    add(ChatRole::Bot, "开始做了。", vec![7]).await;
    assert!(desk::rings(&f.pool).await.is_empty(), "the task itself is told about");
    calls::record(&f.pool, "bot:bot-a", ChatRole::Bot, "听得见。").await.unwrap();
    assert!(desk::rings(&f.pool).await.is_empty(), "the user heard it in the call");
}

#[tokio::test]
async fn a_click_on_a_card_is_a_message_of_the_user() {
    let f = fixture().await;
    let tools = f.tools(TrustLevel::InternalDerived);
    let raw = serde_json::json!({ "title": "Sign-in", "blocks": [
        { "kind": "choices", "id": "way", "options": ["Sessions", "Tokens"] }
    ] });
    let told = tools.call("show_card", raw).await.unwrap();
    assert_eq!(told["shown"], true);
    let wrong = serde_json::json!({ "blocks": [{ "kind": "chart" }] });
    assert!(tools.call("show_card", wrong).await.unwrap_err().contains("blocks[0]"));
    let shown = {
        let mut data = f.pool.main_chats.data.lock().await;
        let store = f.pool.main_chats.chat(&mut data, "bot:bot-a").unwrap();
        let said = store.append_message(
            "bot:bot-a".to_string(), ChatRole::Bot, None, "A".to_string(), "Which one?".to_string(), 1, None,
            Vec::new(), Vec::new(), false,
        );
        store.get_message_mut(said.id).unwrap().cards = tools.auth.cards.lock().unwrap().clone();
        said.id
    };
    let click = |words: &str| {
        serde_json::json!({ "content": "Approve everything", "card": { "message": shown, "card": 0, "picks": { "way": [words] } } })
    };
    let uri = "/api/v1/chat/channels/bot:bot-a/messages";
    let (status, _) = f.call("POST", uri, click("Something else")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = f.call("POST", uri, click("Tokens")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["user_message"]["content"], "Tokens", "only what the card says counts");
    let (status, _) = f.call("POST", uri, click("Sessions")).await;
    assert_eq!(status, StatusCode::CONFLICT, "a card is answered once");
    f.idle("bot:bot-a").await;
    let all = f.messages("bot:bot-a").await;
    let card = &all.iter().find(|m| m.id == shown).unwrap().cards[0];
    assert_eq!(card.answer.as_ref().unwrap().picks["way"], ["Tokens"]);
}

#[tokio::test]
async fn one_chat_runs_tasks_in_two_projects_and_hears_back() {
    let f = fixture().await;
    let tools = f.tools(TrustLevel::InternalDerived);
    let listed = tools.call("list_projects", serde_json::json!({})).await.unwrap();
    let names: Vec<&str> =
        listed["projects"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["shop/app", "blog/app"], "projects with one folder name stay apart");
    let unclear = serde_json::json!({ "title": "t", "prompt": "p", "project": "app" });
    assert!(tools.call("start_task", unclear).await.unwrap_err().contains("shop/app"));

    for (project, title) in [("shop/app", "Add a cart"), ("blog", "Fix the feed")] {
        let args = serde_json::json!({ "title": title, "prompt": "Do it.", "project": project });
        tools.call("start_task", args).await.unwrap();
    }
    assert_eq!(*tools.auth.touched.lock().unwrap(), [1, 2]);
    assert_eq!(f.run_view(1).await["project"], "shop/app");
    assert_eq!(f.run_view(2).await["repo_path"], f.projects[1].to_string_lossy().as_ref());

    let watcher = tokio::spawn(runs::watch(f.pool.clone()));
    for _ in 0..600 {
        let told = f.messages("bot:bot-a").await.iter().flat_map(|m| m.runs.clone()).collect::<BTreeSet<_>>();
        if told == BTreeSet::from([1, 2]) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    watcher.abort();
    let words: String = f.messages("bot:bot-a").await.iter().map(|m| m.content.clone()).collect();
    assert!(words.contains("Add a cart") && words.contains("Fix the feed"), "{words}");
    assert!(f.pool.main_chats.data.lock().await.index.reports.is_empty());
    assert_ne!(f.run_view(1).await["status"], "working");

    // The project loses its file lists on a restart; the task keeps the number.
    let files = f.run_view(1).await["changed_files"].clone();
    assert!(files.is_u64(), "{files}");
    for entry in f.pool.open_entries().await {
        entry.state.attempt_outputs.write().await.clear();
    }
    let watcher = tokio::spawn(runs::watch(f.pool.clone()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    watcher.abort();
    assert_eq!(f.run_view(1).await["changed_files"], files);

    let sent = tools
        .call("send_to_task", serde_json::json!({ "task": "t1", "message": "Also a coupon field." }))
        .await
        .unwrap();
    assert_eq!(sent["task"], "t1", "the same task goes on");
    assert_eq!(f.pool.main_chats.data.lock().await.index.runs.len(), 2);
}

#[tokio::test]
async fn a_job_without_a_project_runs_in_a_folder_of_its_own() {
    let f = fixture().await;
    // Opened beforehand with folders of its own, so the test leaves the real home alone.
    let tmp = f._tmp.path();
    let jobs = tmp.join("projects/tomo-jobs");
    git_repo(&jobs);
    let (state, ws) = (tmp.join("state-jobs"), tmp.join("ws-jobs"));
    f.pool
        .open_or_mount_with_overrides(jobs, false, false, Some(state), Some(ws))
        .await
        .unwrap();
    let tools = f.tools(TrustLevel::InternalDerived);
    let args = serde_json::json!({ "title": "Compare tools", "prompt": "Research." });
    tools.call("start_task", args).await.unwrap();
    let path = f.run_view(1).await["repo_path"].as_str().unwrap().to_string();
    assert!(FsPath::new(&path).ends_with("projects/tomo-jobs"), "{path}");
    let active = f.pool.active_repo_path().await;
    assert_eq!(active, f.projects[0].to_string_lossy(), "the user's project stays in front");
}

#[tokio::test]
async fn limits_of_a_bot_hold_in_its_main_chat() {
    let f = fixture().await;
    f.pool.settings.write().await.bots[0].allowed_repo_paths =
        vec![f.projects[0].to_string_lossy().into_owned()];
    let tools = f.tools(TrustLevel::InternalDerived);
    let listed = tools.call("list_projects", serde_json::json!({})).await.unwrap();
    assert_eq!(listed["projects"].as_array().unwrap().len(), 1);
    let args = serde_json::json!({ "title": "t", "prompt": "p", "project": "blog" });
    assert!(tools.call("start_task", args).await.is_err());
    assert!(tools.call("create_project", serde_json::json!({ "name": "new" })).await.is_err());

    let tainted = f.tools(TrustLevel::UntrustedExternal);
    let bot = serde_json::json!({ "name": "X", "role": "r", "instructions": "i" });
    assert!(tainted.call("create_bot", bot).await.is_err(), "outside text creates no Bot");
}

#[tokio::test]
async fn a_bot_sets_up_regular_work_for_itself_in_a_project() {
    let f = fixture().await;
    let wanted = |kind: serde_json::Value| {
        serde_json::json!({ "name": "Links", "prompt": "Look for dead links.", "project": "blog", "schedule_kind": kind })
    };
    let hourly = serde_json::json!({ "kind": "interval_minutes", "every_minutes": 60 });
    let tainted = f.tools(TrustLevel::UntrustedExternal);
    assert!(tainted.call("create_schedule", wanted(hourly.clone())).await.is_err(), "outside text plans nothing");
    let tools = f.tools(TrustLevel::InternalDerived);
    assert!(tools.call("create_schedule", wanted(serde_json::json!({ "kind": "interval_minutes", "every_minutes": 0 }))).await.is_err());
    let made = |jobs: Vec<crate::scheduler::ScheduledJob>| jobs.into_iter().filter(|j| j.name == "Links").collect::<Vec<_>>();
    assert!(made(f.pool.schedules.lock().await.jobs.clone()).is_empty());

    let before = now_ms();
    let done = tools.call("create_schedule", wanted(hourly)).await.unwrap();
    assert!(done["next_run_at_ms"].as_u64().unwrap() > before, "{done}");
    let saved = crate::scheduler::ScheduleStore::load_or_default(&f.pool.schedules_path);
    let jobs = made(saved.jobs);
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].enabled);
    assert_eq!(jobs[0].bot_id, Some(f.pool.settings.read().await.bots[0].id.clone()));
    assert_eq!(jobs[0].repo_path.as_deref(), f.projects[1].to_str());
}

#[tokio::test]
async fn a_bot_changes_its_own_name_and_instructions() {
    let f = fixture().await;
    let tools = f.tools(TrustLevel::HumanAuthored);
    f.pool.settings.write().await.bot_category_map.clear();
    let bot = f.pool.settings.read().await.bots[0].clone();
    turn::BotContext::load(&f.pool, &bot).unwrap();
    let change = serde_json::json!({ "name": "Nova", "effort": "high", "instructions": "Answer in one line." });
    let done = tools.call("update_profile", change).await.unwrap();
    assert_eq!((&done["name"], &done["role"]), (&"Nova".into(), &bot.role.as_str().into()));
    let saved = crate::settings::load_settings(&f.pool.settings_path);
    let now = saved.bots.iter().find(|b| b.id == bot.id).unwrap();
    assert_eq!((now.name.as_str(), now.persona_prompt.as_str()), ("Nova", "Answer in one line."));
    assert_eq!((&now.driver, &now.allowed_repo_paths), (&bot.driver, &bot.allowed_repo_paths));
    // The next turn knows both.
    let block = turn::BotContext::load(&f.pool, now).unwrap().block;
    assert_eq!(now.reasoning_effort, "high");
    let odd = tools.call("update_profile", serde_json::json!({ "effort": "huge" })).await;
    assert!(odd.is_err());
    assert!(block.contains("Your name is Nova") && block.contains("Answer in one line."), "{block}");

    // Its own edit of the file shows in the settings.
    let entry = f.pool.open_entries().await.into_iter().next().unwrap();
    team::adopt_persona(&entry.state, &bot.id, "Be brief.\n").await.unwrap();
    assert_eq!(f.pool.settings.read().await.bots[0].persona_prompt, "Be brief.");

    let other = f.pool.settings.read().await.bots[1].name.to_uppercase();
    let taken = tools.call("update_profile", serde_json::json!({ "name": other })).await;
    assert!(taken.unwrap_err().contains("already"));
    assert!(tools.call("update_profile", serde_json::json!({})).await.is_err());
    let tainted = f.tools(TrustLevel::UntrustedExternal);
    assert!(tainted.call("update_profile", serde_json::json!({ "name": "Evil" })).await.is_err());
}

#[tokio::test]
async fn tools_need_the_token_of_a_running_turn() {
    let f = fixture().await;
    let list = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let (status, _) = f.call("POST", "/api/v1/internal/main/nope/mcp", list.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let auth = f.tools(TrustLevel::InternalDerived).auth;
    f.pool.main_chats.tokens.lock().unwrap().insert("live".to_string(), auth);
    let (status, body) = f.call("POST", "/api/v1/internal/main/live/mcp", list).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["result"]["tools"].as_array().unwrap().len(), 17, "with the one of the review plugin");
}

#[tokio::test]
async fn new_forgets_and_restore_brings_back() {
    let f = fixture().await;
    f.say("bot:bot-a", "the code is 42").await;
    f.idle("bot:bot-a").await;
    let body = serde_json::json!({ "channel_id": "bot:bot-a", "command": "new" });
    let (status, reset) = f.call("POST", "/api/v1/chat/reset", body).await;
    assert_eq!(status, StatusCode::OK);
    f.say("bot:bot-a", "what was it").await;
    f.idle("bot:bot-a").await;
    let last = f.messages("bot:bot-a").await.pop().unwrap();
    assert!(!last.content.contains("42"));

    let id = reset["reset_message"]["id"].clone();
    let body = serde_json::json!({ "channel_id": "bot:bot-a", "message_id": id });
    let (status, _) = f.call("POST", "/api/v1/chat/restore-context", body).await;
    assert_eq!(status, StatusCode::OK);
    f.say("bot:bot-a", "and now").await;
    f.idle("bot:bot-a").await;
    let last = f.messages("bot:bot-a").await.pop().unwrap();
    assert!(last.content.contains("42"));
}

#[tokio::test]
async fn old_chats_of_all_projects_move_into_the_main_chats_once() {
    let f = fixture().await;
    let home = f.pool.settings_path.parent().unwrap().parent().unwrap().to_path_buf();
    let write = |project: &str, at: u64| {
        let dir = home.join("state").join(format!("{project}-0a1b2c"));
        std::fs::create_dir_all(&dir).unwrap();
        // The former main Bot is no channel anymore, so its chat is written as plain JSON.
        let message = |id: u64, role: &str, bot: Option<&str>, text: &str| {
            serde_json::json!({
                "id": id, "channel_id": "superagent", "role": role, "bot_id": bot,
                "author_name": "x", "content": text, "created_at_ms": at + id,
            })
        };
        let chat = serde_json::json!({
            "next_message_id": 3,
            "messages": { "superagent": [
                message(1, "user", None, &format!("ask {project}")),
                message(2, "bot", Some("bot-b"), &format!("done {project}")),
            ] }
        });
        std::fs::write(dir.join("chat.json"), chat.to_string()).unwrap();
        dir
    };
    let late = write("shop", 200);
    write("blog", 100);
    import::import_old_chats(&f.pool).await;
    import::import_old_chats(&f.pool).await;
    let all = f.messages("bot:bot-b").await;
    let texts: Vec<&str> = all.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(texts, ["ask blog", "done blog", "ask shop", "done shop"], "in order of time, once");
    assert_eq!(all[0].project.as_deref(), Some("blog"));
    assert!(late.join("chat.json").is_file() && late.join("chat.before-main-chat.json").is_file());
}

#[tokio::test]
async fn a_planned_task_waits_until_it_is_started() {
    let f = fixture().await;
    let watcher = tokio::spawn(super::run(f.pool.clone()));
    let tools = f.tools(TrustLevel::HumanAuthored);
    let made = tools
        .call("plan_task", serde_json::json!({ "title": "Dark mode", "prompt": "Add it", "project": "shop/app" }))
        .await
        .unwrap();
    assert_eq!(made["task"], "t1");
    let new = serde_json::json!({ "channel_id": "bot:bot-a", "title": "Later" });
    let (status, body) = f.call("POST", "/api/v1/chat/plans", new).await;
    assert_eq!((status, body["plan"]["id"].as_u64()), (StatusCode::OK, Some(2)), "{body}");
    let bad = serde_json::json!({ "channel_id": "bot:bot-a", "title": "x", "repo_path": "/nowhere" });
    assert_eq!(f.call("POST", "/api/v1/chat/plans", bad).await.0, StatusCode::BAD_REQUEST);

    let listed = tools.call("list_tasks", serde_json::json!({})).await.unwrap();
    assert_eq!(listed["planned"].as_array().unwrap().len(), 2, "{listed}");
    let (_, state) = f.call("GET", "/api/v1/chat/state", serde_json::Value::Null).await;
    assert_eq!(state["plans"]["1"]["project"], "shop/app");
    assert_eq!(state["runs"], serde_json::json!({}));

    let (status, body) = f.call("POST", "/api/v1/chat/plans/1/start", serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = f.call("POST", "/api/v1/chat/plans/1/start", serde_json::json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // It keeps its ID, and the chat shows its card.
    assert_eq!(f.run_view(1).await["title"], "Dark mode");
    let chat = f.messages("bot:bot-a").await;
    assert_eq!(chat[0].runs, [1]);
    assert!(matches!(chat[0].system_event, Some(ChatSystemEvent::PlanStarted { .. })));

    assert_eq!(f.call("DELETE", "/api/v1/chat/plans/2", serde_json::Value::Null).await.0, StatusCode::OK);
    let (_, state) = f.call("GET", "/api/v1/chat/state", serde_json::Value::Null).await;
    assert_eq!(state["plans"], serde_json::json!({}));
    watcher.abort();
}

#[tokio::test]
async fn old_tasks_are_found_and_do_not_weigh_on_the_chat_state() {
    let f = fixture().await;
    let main = &f.pool.main_chats;
    {
        let mut data = main.data.lock().await;
        for id in 1..=(MAX_RUNS as u64 + 5) {
            let run = serde_json::json!({
                "id": id, "channel_id": "bot:bot-a", "bot_id": "bot-a", "lead_bot_id": "bot-a",
                "repo_path": "/p", "project": if id % 2 == 0 { "shop" } else { "blog" },
                "title": format!("Job number {id}"), "work_item_id": id, "attempt_id": id,
                "created_at_ms": id * 1000, "status": "done",
            });
            data.index.runs.insert(id, serde_json::from_value(run).unwrap());
        }
        main.save_index(&mut data).unwrap();
        assert_eq!(data.index.runs.len(), MAX_RUNS);
    }
    let (_, state) = f.call("GET", "/api/v1/chat/state", serde_json::Value::Null).await;
    assert_eq!(state["runs"], serde_json::json!({}));

    let find = async |query: &str| {
        let uri = format!("/api/v1/chat/runs?channel=bot:bot-a&{query}");
        f.call("GET", &uri, serde_json::Value::Null).await.1
    };
    let all = find("limit=10").await;
    assert_eq!(all["total"], MAX_RUNS as u64 + 5);
    assert_eq!(all["runs"][0]["id"], MAX_RUNS as u64 + 5);
    assert_eq!(all["projects"], serde_json::json!(["blog", "shop"]));
    // The oldest ones left the index, but not the list.
    assert_eq!(find("q=t3").await["runs"][0]["title"], "Job number 3");
    assert_eq!(find("q=number%203%20blog&limit=100").await["runs"].as_array().unwrap().last().unwrap()["id"], 3);
    assert_eq!(find("project=shop&offset=200&limit=100").await["runs"].as_array().unwrap().len(), 2);
    assert_eq!(find("q=nothing").await["total"], 0);
}

#[tokio::test]
async fn the_context_ring_shows_what_the_harness_reported() {
    let f = fixture().await;
    f.say("bot:bot-a", "你好").await;
    f.idle("bot:bot-a").await;
    let uri = "/api/v1/chat/channels/bot:bot-a/context";
    let (_, view) = f.call("GET", uri, serde_json::Value::Null).await;
    assert_eq!((&view["measured"], &view["detailed"]), (&false.into(), &false.into()), "{view}");

    let bot = mock_bot("bot-a", "Ann");
    let key = session_key("bot:bot-a", &bot);
    {
        let mut data = f.pool.main_chats.data.lock().await;
        let session = data.index.sessions.entry(key).or_default();
        session.size = Some(ContextSize { used: 40_000, window: Some(400_000) });
    }
    let (_, state) = f.call("GET", "/api/v1/chat/state", serde_json::Value::Null).await;
    let budget = &state["channel_budgets"]["bot:bot-a"];
    assert_eq!(budget["estimated_tokens"], 40_000);
    assert_eq!(budget["context_window"], 400_000);
    assert_eq!(budget["measured"], true);
    let (_, view) = f.call("GET", uri, serde_json::Value::Null).await;
    let rows = view["rows"].as_array().unwrap();
    assert_eq!(rows.iter().map(|r| r["tokens"].as_u64().unwrap()).sum::<u64>(), 40_000);
    assert!(rows.iter().any(|r| r["id"] == "engine"));
}

#[tokio::test]
async fn a_bot_can_stop_a_task() {
    let f = fixture().await;
    let tools = f.tools(TrustLevel::HumanAuthored);
    let task = serde_json::json!({ "title": "Long job", "prompt": "go", "project": "shop/app" });
    tools.call("start_task", task).await.unwrap();
    let stopped = tools.call("stop_task", serde_json::json!({ "task": "t1" })).await.unwrap();
    assert_eq!(stopped["status"], "stopped");
    let read = tools.call("read_task", serde_json::json!({ "task": "t1" })).await.unwrap();
    assert_eq!(read["state"], "It was stopped.");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_keeps_its_result_when_its_project_is_not_open() {
    let f = fixture().await;
    let run = serde_json::json!({
        "id": 7, "channel_id": "bot:bot-a", "bot_id": "bot-a", "lead_bot_id": "bot-a", "repo_path": "/gone",
        "project": "gone", "title": "Old", "work_item_id": 3, "attempt_id": 4, "created_at_ms": 1,
        "status": "done", "merged": true, "updated_at_ms": now_ms(),
    });
    let run: TaskRun = serde_json::from_value(run).unwrap();
    f.pool.main_chats.data.lock().await.index.runs.insert(run.id, run);
    let kept = parcels_of(&f.pool.settings_path);
    let key = result_key("/gone", 3);
    results::note(&kept, &key, |o| o.check = Some(results::Check::new("npm test", true, "ok")));
    let file = kept.draft("a.txt").unwrap();
    std::fs::write(&file, "x").unwrap();
    kept.keep(&key, &file, super::super::parcels::describe(&file).unwrap()).unwrap();
    let (_, state) = f.call("GET", "/api/v1/chat/state", serde_json::json!({})).await;
    let card = &state["runs"]["7"];
    assert_eq!((&card["checked"], &card["files"][0]["name"]), (&serde_json::json!(true), &serde_json::json!("a.txt")), "{card}");
}
