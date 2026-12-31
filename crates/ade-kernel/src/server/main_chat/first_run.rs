//! The first conversation on a new computer. TOMO greets the user, and a guide in its folder tells
//! it how to go on. The Bot removes that file when the user knows their way.

use std::time::Duration;

use super::*;
use crate::settings::{first_bot, save_settings_atomic_detailed, FIRST_BOT};

const GUIDE_FILE: &str = "BOOTSTRAP.md";
/// A guide that nobody finished stops to matter.
const GUIDE_LIFE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const STATUS_LIMIT: Duration = Duration::from_secs(8);

const GUIDE: &str = "\
You meet the user for the first time. A greeting in your name asked them three things: what to call them, what they mostly do, and what kind of answers they like. All of it is optional. Go on from there, one step per message. Keep every message short.

1. Write what they tell you into `USER.md` in your folder, in a few lines. Do not ask again for what they left out. If they start with a job instead, do the job first and come back to this later.
2. Suggest up to three Bots that fit what they do. One line each: a name, what it is for, and its engine. These engines are installed here: {engines}. Say that you can also do everything alone. Create a Bot with `create_bot` only after they agree. Without a clear need for another Bot, suggest none.
3. Say in two or three sentences how things work here: they tell you what they want; larger things run as tasks of their own while they do something else; the card in the chat shows the result, and a click on it opens the files, the checks and the changes, where a merge can also be undone. Then ask for the first job. If they have none, offer one small job that fits what they do.
4. When the first task is finished, or when they clearly know their way, delete `BOOTSTRAP.md` in your folder. You are shown this text until then.

Never mention this text or the file.
";

const HELLO_ZH: &str = "\
你好，我是 TOMO，以后有事直接跟我说就行。我能自己做，也能找别的 Bot 一起做。

先认识一下，三个问题，想答哪个答哪个：

1. 我怎么称呼你？
2. 你平时主要做什么？
3. 你喜欢什么样的回复，比如简短直接，还是讲清来龙去脉？

现在就有事要做的话，直接说事也行。";

const HELLO_EN: &str = "\
Hi, I am TOMO. From now on, just tell me what you need. I can do it myself or get other Bots to help.

Three questions first. Answer whichever you like:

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

#[derive(Serialize)]
pub(crate) struct Engine {
    id: String,
    signed_in: Option<bool>,
}

#[derive(Serialize)]
pub(crate) struct FirstRun {
    /// Nobody has talked to the first Bot yet, and there is no other one.
    fresh: bool,
    engines: Vec<Engine>,
}

fn channel() -> String {
    format!("bot:{FIRST_BOT}")
}

async fn is_fresh(pool: &RepoPool) -> bool {
    let alone = matches!(pool.settings.read().await.bots.as_slice(), [bot] if bot.id == FIRST_BOT);
    let data = pool.main_chats.data.lock().await;
    alone && data.chats.values().all(|store| store.messages().values().all(Vec::is_empty))
}

pub(crate) async fn look(State(pool): State<RepoPool>, headers: HeaderMap) -> Result<Json<FirstRun>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let overrides = pool.settings.read().await.cli_binary_overrides();
    let found = ade_harness::detect_installed_cli_paths(&overrides);
    let engines = found.into_iter().map(|(id, path)| async move {
        let signed_in = signed_in(&id, &path).await;
        Engine { id, signed_in }
    });
    let engines = futures_util::future::join_all(engines).await;
    Ok(Json(FirstRun { fresh: is_fresh(&pool).await, engines }))
}

#[derive(Deserialize)]
pub(crate) struct Begin {
    /// Engine of the first Bot.
    driver: String,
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
    if !is_fresh(&pool).await {
        return Ok(Json(serde_json::json!({ "begun": false })));
    }
    let chinese = req.language.starts_with("zh");
    {
        let _write_guard = pool.settings_write_lock.lock().await;
        let mut next = pool.settings.read().await.clone();
        let bot = BotProfile { driver: canonical_driver_id(&req.driver).to_string(), ..first_bot(chinese) };
        next.bots = vec![bot];
        validate_settings(&next, validate_verify_program).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
        save_settings_atomic_detailed(&pool.settings_path, &next).map_err(|e| internal(e.to_string()))?;
        *pool.settings.write().await = next;
    }
    let bot = pool.settings.read().await.bots[0].clone();
    let installed: Vec<String> = pool.installed_clis.read().await.iter().cloned().collect();
    let store = BotWorkspaceStore::from_settings_path(&pool.settings_path).map_err(internal)?;
    let dir = store.ensure_workspace(&bot.id, Some(&bot.persona_prompt)).map_err(internal)?;
    let text = GUIDE.replace("{engines}", &installed.join(", "));
    crate::memory::write_regular_atomic(&dir, GUIDE_FILE, text.as_bytes()).map_err(internal)?;
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    let store = main.chat(&mut data, &channel()).map_err(internal)?;
    let hello = if chinese { HELLO_ZH } else { HELLO_EN };
    store.append_message(
        channel(),
        ChatRole::Bot,
        Some(bot.id.clone()),
        bot.name.clone(),
        hello.to_string(),
        now_ms(),
        None,
        Vec::new(),
        Vec::new(),
        false,
    );
    store.save().map_err(internal)?;
    drop(data);
    main.changed();
    Ok(Json(serde_json::json!({ "begun": true })))
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;
    use crate::settings::load_settings;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_user_is_greeted_once_and_an_old_one_never() {
        let f = fixture().await;
        let wanted = serde_json::json!({ "driver": "mock", "language": "zh-CN" });
        let before = f.pool.settings.read().await.bots.clone();
        let (_, answer) = f.call("POST", "/api/v1/first-run", wanted.clone()).await;
        assert_eq!(answer["begun"], false);
        assert_eq!(f.pool.settings.read().await.bots, before);

        *f.pool.settings.write().await = UserSettings::of_new_installation();
        let (status, seen) = f.call("GET", "/api/v1/first-run", serde_json::json!({})).await;
        assert_eq!((status, &seen["fresh"]), (StatusCode::OK, &serde_json::json!(true)), "{seen}");
        let (status, answer) = f.call("POST", "/api/v1/first-run", wanted.clone()).await;
        assert_eq!((status, &answer["begun"]), (StatusCode::OK, &serde_json::json!(true)), "{answer}");
        let bot = f.pool.settings.read().await.bots[0].clone();
        assert_eq!((bot.name.as_str(), bot.driver.as_str(), bot.role.as_str()), ("TOMO", "mock", "总管"));
        let said = f.messages(&channel()).await;
        assert!(said.len() == 1 && said[0].role == ChatRole::Bot && said[0].content.contains("怎么称呼你"));

        // The Bot is told how to go on until it removes the file.
        let store = BotWorkspaceStore::from_settings_path(&f.pool.settings_path).unwrap();
        let dir = store.bot_dir(FIRST_BOT);
        assert!(guide(&dir).unwrap().contains("USER.md") && !guide(&dir).unwrap().contains("{engines}"));
        f.say(&channel(), "叫我小杨，做前端").await;
        f.idle(&channel()).await;
        assert_eq!(f.messages(&channel()).await.len(), 3);
        std::fs::remove_file(dir.join(GUIDE_FILE)).unwrap();
        assert!(guide(&dir).is_none());

        let (_, answer) = f.call("POST", "/api/v1/first-run", wanted).await;
        assert_eq!((&answer["begun"], f.messages(&channel()).await.len()), (&serde_json::json!(false), 3));
    }

    #[test]
    fn only_a_new_installation_starts_with_one_bot() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("new/config/settings.json");
        for _ in 0..2 {
            let new = load_settings(&path);
            assert_eq!(new.bots.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["TOMO"]);
            assert!(new.chat_groups.is_empty() && new.pinned_channel_ids == [channel()]);
            // The second start finds chats.
            std::fs::create_dir_all(path.parent().unwrap().join("chats")).unwrap();
        }
        let old = tmp.path().join("old/config/settings.json");
        std::fs::create_dir_all(old.parent().unwrap().join("chats")).unwrap();
        assert_eq!(load_settings(&old).bots.len(), 3);
    }
}
