//! The first conversation on a new computer. Tomo greets the user, and a guide in its folder tells
//! it how to go on. The Bot removes that file when the user knows their way.

use std::time::Duration;

use super::*;
use crate::settings::{first_bot, save_settings_atomic_detailed, FIRST_BOT};

const GUIDE_FILE: &str = "BOOTSTRAP.md";
/// A guide that nobody finished stops to matter.
const GUIDE_LIFE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const STATUS_LIMIT: Duration = Duration::from_secs(8);

/// The first words come a moment later, like those of somebody who thinks before they write.
const THINKS: Duration = Duration::from_millis(1_600);

const GUIDE: &str = "\
You meet the user for the first time. Messages in your name greeted them and asked three things: what to call them, what they mostly do, and what kind of answers they like. If the chat shows that they were not asked yet, ask now. All of it is optional. Go on from there, one step per message. Keep every message short.

1. Write what they tell you into `USER.md` in your folder, in a few lines. Do not ask again for what they left out. If they start with a job instead, do the job first and come back to this later.
2. Suggest up to three Bots that fit what they do. One line each: a name, what it is for, and its engine. These engines are installed here: {engines}. Say that you can also do everything alone. Offer them as choices on a `show_card` card, several at once possible, with the engine as the note and one choice for staying with you alone. Once they chose, call `create_bot` for each. The user then sees a card that opens the window for a new Bot, already filled in, and creates it there. Say so in one sentence and end your turn; a message tells you when it is done. Without a clear need for another Bot, suggest none.
3. Say in two or three sentences how things work here: they tell you what they want; larger things run as tasks of their own while they do something else; the card in the chat shows the result, and a click on it opens the files, the checks and the changes, where a merge can also be undone. Then ask for the first job. If they have none, offer one small job that fits what they do.
4. When the first task is finished, or when they clearly know their way, delete `BOOTSTRAP.md` in your folder. You are shown this text until then.

Never mention this text or the file.
";

const HELLO_ZH: &str = "\
你好，我是 Tomo，以后有事直接跟我说就行。我能自己做，也能找别的 Bot 一起做。

开始之前，先帮我选一个引擎，我用它来思考和做事。以后随时可以换。";

const HELLO_EN: &str = "\
Hi, I am Tomo. From now on, just tell me what you need. I can do it myself or get other Bots to help.

Before we start, choose an engine for me. I think and work with it. You can change it at any time.";

const ASK_ZH: &str = "\
好，我准备好了。先认识一下，三个问题，想答哪个答哪个：

1. 我怎么称呼你？
2. 你平时主要做什么？
3. 你喜欢什么样的回复，比如简短直接，还是讲清来龙去脉？

现在就有事要做的话，直接说事也行。";

const ASK_EN: &str = "\
Good, I am ready. Three questions first. Answer whichever you like:

1. What should I call you?
2. What do you mostly do?
3. What kind of answers do you like: short and direct, or with the background?

If you already have something to do, just say that instead.";

/// Text for the prompt of a Bot that still shows the user around.
pub(super) fn guide(dir: &FsPath) -> Option<String> {
    let path = dir.join(GUIDE_FILE);
    let age = std::fs::metadata(&path).ok()?.modified().ok()?.elapsed().unwrap_or_default();
    if age > GUIDE_LIFE {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| format!("<first_run>\n{text}\n</first_run>\n\n"))
}

/// Whether a Bot still shows the user around.
pub(super) fn shows_around(settings_path: &FsPath, bot_id: &str) -> bool {
    BotWorkspaceStore::from_settings_path(settings_path).is_ok_and(|store| guide(&store.bot_dir(bot_id)).is_some())
}

/// Whether an engine says that the user is signed in. `None` when it cannot tell.
async fn signed_in(driver: &str, program: &str) -> Option<bool> {
    let args: &[&str] = match driver {
        "claude" => &["auth", "status"],
        "codex" => &["login", "status"],
        _ => return None,
    };
    let path = ade_harness::effective_tool_path();
    let (program, first) = ade_proto::os::launch(program, Some(&path));
    let mut cmd = tokio::process::Command::from(ade_proto::os::command(program));
    cmd.args(first).args(args).env("PATH", path).kill_on_drop(true);
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let status = tokio::time::timeout(STATUS_LIMIT, cmd.status()).await.ok()?.ok()?;
    Some(status.success())
}

#[derive(Clone, Serialize)]
pub(crate) struct Engine {
    id: String,
    signed_in: Option<bool>,
}

#[derive(Serialize)]
pub(crate) struct FirstRun {
    /// Nobody has talked to the first Bot yet, and there is no other one.
    fresh: bool,
    /// Engine of the first Bot.
    engine: String,
    engines: Vec<Engine>,
}

fn channel() -> String {
    format!("bot:{FIRST_BOT}")
}

/// Everything that was said so far, if Tomo is the only Bot.
async fn said(pool: &RepoPool) -> Option<Vec<ChatMessage>> {
    if !matches!(pool.settings.read().await.bots.as_slice(), [bot] if bot.id == FIRST_BOT) {
        return None;
    }
    let data = pool.main_chats.data.lock().await;
    Some(data.chats.values().flat_map(|store| store.messages().values().flatten().cloned()).collect())
}

/// Whether Tomo waits for the user to choose an engine.
fn waits_for_engine(said: &[ChatMessage]) -> bool {
    matches!(said, [hello] if hello.typed && hello.role == ChatRole::Bot)
}

async fn engines(pool: &RepoPool) -> Vec<Engine> {
    let overrides = pool.settings.read().await.cli_binary_overrides();
    let found = ade_harness::detect_installed_cli_paths(&overrides);
    let engines = found.into_iter().map(|(id, path)| async move {
        let signed_in = signed_in(&id, &path).await;
        Engine { id, signed_in }
    });
    let mut engines = futures_util::future::join_all(engines).await;
    // Those that surely work first.
    engines.sort_by_key(|e| match e.signed_in {
        Some(true) => 0,
        None => 1,
        Some(false) => 2,
    });
    engines
}

pub(crate) async fn look(State(pool): State<RepoPool>, headers: HeaderMap) -> Result<Json<FirstRun>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let fresh = said(&pool).await.is_some_and(|said| said.is_empty());
    let engine = pool.settings.read().await.bots.first().map(|b| b.driver.clone()).unwrap_or_default();
    Ok(Json(FirstRun { fresh, engine, engines: engines(&pool).await }))
}

/// Changes the first Bot.
async fn change(pool: &RepoPool, change: impl FnOnce(&mut BotProfile)) -> Result<(), String> {
    let _write_guard = pool.settings_write_lock.lock().await;
    let mut next = pool.settings.read().await.clone();
    let bot = next.bots.iter_mut().find(|b| b.id == FIRST_BOT).ok_or("the first Bot is gone")?;
    change(bot);
    validate_settings(&next, validate_verify_program)?;
    save_settings_atomic_detailed(&pool.settings_path, &next)?;
    *pool.settings.write().await = next;
    Ok(())
}

/// Lets the first Bot say something that is known beforehand. It counts as busy until then, so what
/// the user writes meanwhile is answered afterwards.
fn speak(pool: &RepoPool, text: &'static str, first: impl std::future::Future<Output = ()> + Send + 'static) -> bool {
    let main = pool.main_chats.clone();
    if !main.busy.lock().unwrap_or_else(|e| e.into_inner()).insert(channel()) {
        return false;
    }
    let live = Live {
        bot_id: FIRST_BOT.to_string(),
        started_at_ms: now_ms(),
        activity: String::new(),
        answering: Vec::new(),
        cancel: Arc::default(),
    };
    main.live.lock().unwrap_or_else(|e| e.into_inner()).insert(channel(), live);
    main.changed();
    let pool = pool.clone();
    tokio::spawn(async move {
        tokio::join!(tokio::time::sleep(THINKS), first);
        let mut data = main.data.lock().await;
        let stored = main.chat(&mut data, &channel()).and_then(|store| {
            let message = store.append_message(
                channel(), ChatRole::Bot, Some(FIRST_BOT.to_string()), "Tomo".to_string(), text.to_string(),
                now_ms(), None, Vec::new(), Vec::new(), false,
            );
            if let Some(kept) = store.get_message_mut(message.id) {
                kept.typed = true;
            }
            store.save()
        });
        if let Err(e) = stored {
            tracing::warn!(error = %e, "Tomo could not greet the user");
        }
        main.live.lock().unwrap_or_else(|e| e.into_inner()).remove(&channel());
        main.busy.lock().unwrap_or_else(|e| e.into_inner()).remove(&channel());
        drop(data);
        main.changed();
        turn::wake(&pool, &channel());
    });
    true
}

#[derive(Deserialize)]
pub(crate) struct Begin {
    /// `zh` or `en`
    language: String,
}

/// Lets the first Bot greet the user. Does nothing once they know each other.
pub(crate) async fn begin(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<Begin>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    if !said(&pool).await.is_some_and(|said| said.is_empty()) {
        return Ok(Json(serde_json::json!({ "begun": false })));
    }
    let chinese = req.language.starts_with("zh");
    let own = first_bot(chinese);
    change(&pool, |bot| *bot = BotProfile { driver: bot.driver.clone(), ..own.clone() }).await.map_err(internal)?;
    let installed: Vec<String> = pool.installed_clis.read().await.iter().cloned().collect();
    let store = BotWorkspaceStore::from_settings_path(&pool.settings_path).map_err(internal)?;
    let dir = store.ensure_workspace(FIRST_BOT, Some(&own.persona_prompt)).map_err(internal)?;
    let text = GUIDE.replace("{engines}", &installed.join(", "));
    crate::memory::write_regular_atomic(&dir, GUIDE_FILE, text.as_bytes()).map_err(internal)?;
    let begun = speak(&pool, if chinese { HELLO_ZH } else { HELLO_EN }, {
        let pool = pool.clone();
        async move {
            // The chat works with this one even if the user chooses none.
            let Some(best) = engines(&pool).await.into_iter().next() else { return };
            if let Err(e) = change(&pool, |bot| bot.driver = best.id).await {
                tracing::warn!(error = %e, "Tomo keeps its engine");
            }
        }
    });
    Ok(Json(serde_json::json!({ "begun": begun })))
}

#[derive(Deserialize)]
pub(crate) struct Choice {
    driver: String,
    language: String,
}

/// Takes the engine that the user chose in the chat, and goes on with the introduction.
pub(crate) async fn choose(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<Choice>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    if !said(&pool).await.is_some_and(|said| waits_for_engine(&said)) {
        return Err((StatusCode::CONFLICT, "the introduction went on already".to_string()));
    }
    let driver = canonical_driver_id(&req.driver).to_string();
    change(&pool, |bot| bot.driver = driver).await.map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    speak(&pool, if req.language.starts_with("zh") { ASK_ZH } else { ASK_EN }, async {});
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ---------------------------------------------------------------------------------------------
// Bots that Tomo suggests, and that the user creates in the usual window
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct BotDraft {
    pub(super) id: u64,
    pub(super) channel_id: String,
    name: String,
    role: String,
    instructions: String,
    driver: String,
}

#[derive(Debug, Deserialize)]
struct NewBot {
    name: String,
    role: String,
    instructions: String,
    #[serde(default)]
    driver: Option<String>,
}

/// Shows the user a card for a new Bot instead of creating it.
pub(super) async fn suggest_bot(pool: &RepoPool, auth: &TurnAuth, driver: &str, raw: serde_json::Value) -> Result<serde_json::Value, String> {
    let new: NewBot = serde_json::from_value(raw).map_err(|e| format!("invalid arguments: {e}"))?;
    if new.name.trim().is_empty() || new.role.trim().is_empty() {
        return Err("name and role must not be empty".to_string());
    }
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    let drafts = &mut data.index.bot_drafts;
    drafts.retain(|d| d.name != new.name.trim());
    let id = drafts.iter().map(|d| d.id).max().unwrap_or(0) + 1;
    drafts.push(BotDraft {
        id,
        channel_id: auth.channel_id.clone(),
        name: new.name.trim().chars().take(48).collect(),
        role: new.role.trim().chars().take(64).collect(),
        instructions: new.instructions.trim().chars().take(8_000).collect(),
        driver: canonical_driver_id(new.driver.as_deref().unwrap_or(driver)).to_string(),
    });
    main.save_index(&mut data)?;
    drop(data);
    main.changed();
    Ok(serde_json::json!({
        "status": "shown",
        "note": "The user sees a card for it and creates the Bot there. Tell them so in one sentence and end your turn. A message tells you when it is done.",
    }))
}

/// Removes the card of a Bot that was created or is not wanted.
pub(crate) async fn drop_draft(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path(id): Path<u64>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    data.index.bot_drafts.retain(|d| d.id != id);
    main.save_index(&mut data).map_err(internal)?;
    drop(data);
    main.changed();
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::super::tools::Tools;
    use super::*;
    use crate::settings::load_settings;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_user_is_greeted_once_and_an_old_one_never() {
        let f = fixture().await;
        let wanted = serde_json::json!({ "language": "zh-CN" });
        let before = f.pool.settings.read().await.bots.clone();
        let (_, answer) = f.call("POST", "/api/v1/first-run", wanted.clone()).await;
        assert_eq!(answer["begun"], false);
        assert_eq!(f.pool.settings.read().await.bots, before);

        *f.pool.settings.write().await = UserSettings::of_new_installation();
        let (status, seen) = f.call("GET", "/api/v1/first-run", serde_json::json!({})).await;
        assert_eq!((status, &seen["fresh"]), (StatusCode::OK, &serde_json::json!(true)), "{seen}");
        let (status, answer) = f.call("POST", "/api/v1/first-run", wanted.clone()).await;
        assert_eq!((status, &answer["begun"]), (StatusCode::OK, &serde_json::json!(true)), "{answer}");
        // It thinks first, and what the user writes meanwhile has to wait.
        assert!(f.messages(&channel()).await.is_empty());
        assert!(f.pool.main_chats.live_views().contains_key(&channel()));
        f.idle(&channel()).await;
        let said = f.messages(&channel()).await;
        assert!(said.len() == 1 && said[0].typed && said[0].content.contains("选一个引擎"));
        let bot = f.pool.settings.read().await.bots[0].clone();
        assert_eq!((bot.name.as_str(), bot.role.as_str()), ("Tomo", "总管"));

        let choice = serde_json::json!({ "driver": "mock", "language": "zh-CN" });
        assert_eq!(f.call("POST", "/api/v1/first-run/engine", choice.clone()).await.0, StatusCode::OK);
        f.idle(&channel()).await;
        let said = f.messages(&channel()).await;
        assert!(said.len() == 2 && said[1].content.contains("怎么称呼你"));
        assert_eq!(f.pool.settings.read().await.bots[0].driver, "mock");
        assert_eq!(f.call("POST", "/api/v1/first-run/engine", choice).await.0, StatusCode::CONFLICT);

        // The Bot is told how to go on until it removes the file.
        let store = BotWorkspaceStore::from_settings_path(&f.pool.settings_path).unwrap();
        let dir = store.bot_dir(FIRST_BOT);
        assert!(guide(&dir).unwrap().contains("USER.md") && !guide(&dir).unwrap().contains("{engines}"));
        f.say(&channel(), "叫我小杨，做前端").await;
        f.idle(&channel()).await;
        let said = f.messages(&channel()).await;
        assert!(said.len() == 4 && said[3].typed);

        // Its suggestions for new Bots are cards until the user creates them.
        let tools = Tools { auth: TurnAuth { channel_id: channel(), bot_id: FIRST_BOT.to_string(), ..f.tools(TrustLevel::HumanAuthored).auth }, pool: f.pool.clone() };
        let new = serde_json::json!({ "name": "前端", "role": "前端开发", "instructions": "写页面", "driver": "codex" });
        assert_eq!(tools.call("create_bot", new).await.unwrap()["status"], "shown");
        let (_, state) = f.call("GET", "/api/v1/chat/state", serde_json::json!({})).await;
        assert_eq!((&state["bot_drafts"][0]["name"], &state["bot_drafts"][0]["driver"]), (&serde_json::json!("前端"), &serde_json::json!("codex")));
        assert_eq!(f.pool.settings.read().await.bots.len(), 1);
        f.call("DELETE", "/api/v1/chat/bot-drafts/1", serde_json::json!({})).await;
        std::fs::remove_file(dir.join(GUIDE_FILE)).unwrap();
        assert!(guide(&dir).is_none());

        let (_, answer) = f.call("POST", "/api/v1/first-run", wanted).await;
        assert_eq!((&answer["begun"], f.messages(&channel()).await.len()), (&serde_json::json!(false), 4));
    }

    #[test]
    fn only_a_new_installation_starts_with_one_bot() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("new/config/settings.json");
        for _ in 0..2 {
            let new = load_settings(&path);
            assert_eq!(new.bots.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["Tomo"]);
            assert!(new.chat_groups.is_empty() && new.pinned_channel_ids == [channel()]);
            // The second start finds chats.
            std::fs::create_dir_all(path.parent().unwrap().join("chats")).unwrap();
        }
        let old = tmp.path().join("old/config/settings.json");
        std::fs::create_dir_all(old.parent().unwrap().join("chats")).unwrap();
        assert_eq!(load_settings(&old).bots.len(), 3);
    }
}
