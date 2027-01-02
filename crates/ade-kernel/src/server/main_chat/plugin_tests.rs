//! The plugins of Tomo and the review workbench, through the routes that the page uses.

use serde_json::{json, Value};

use super::super::{plugins, reviews, skills};
use super::tests::{fixture, Fixture};
use super::*;

pub(super) async fn ok(f: &Fixture, method: &str, uri: &str, body: Value) -> Value {
    let (status, answer) = f.call(method, uri, body).await;
    assert_eq!(status, StatusCode::OK, "{method} {uri}: {answer}");
    answer
}

#[tokio::test(flavor = "multi_thread")]
async fn suggestions_are_judged_and_what_is_accepted_becomes_one_task() {
    let f = fixture().await;
    let tools = f.tools(TrustLevel::HumanAuthored);
    let store = BotWorkspaceStore::from_settings_path(&f.pool.settings_path).unwrap();
    let own = store.ensure_workspace("bot-a", None).unwrap();
    let png = [&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a][..], b"picture"].concat();
    std::fs::write(own.join("artifacts/now.png"), &png).unwrap();
    std::fs::write(own.join("artifacts/page.html"), "<p>").unwrap();
    let item = |title: &str| json!({ "title": title, "reason": "Too small", "where": "Home", "after": "Larger", "before_image": "artifacts/now.png" });
    let wanted = json!({ "title": "Home page", "project": "shop/app", "items": [item("One"), item("Two"), item("Three")] });
    let bad = json!({ "title": "x", "items": [{ "title": "x", "reason": "x", "before_image": "artifacts/page.html" }] });
    assert!(tools.call("submit_review", bad).await.unwrap_err().contains("not a PNG"));
    assert!(tools.call("submit_review", json!({ "title": "x", "items": [] })).await.is_err());
    assert_eq!(tools.call("submit_review", wanted).await.unwrap()["handed_in"], 3);

    let state = ok(&f, "GET", "/api/v1/chat/state", json!({})).await;
    assert_eq!((&state["reviews"][0]["pending"], &state["reviews"][0]["channel_id"]), (&json!(3), &json!("bot:bot-a")));
    let id = state["reviews"][0]["id"].as_u64().unwrap();
    let uri = format!("/api/v1/reviews/{id}");
    assert_eq!(f.call("GET", &format!("{uri}/picture?item=0&side=before"), json!({})).await.0, StatusCode::OK);
    assert_eq!(f.call("GET", &format!("{uri}/picture?item=0&side=after"), json!({})).await.0, StatusCode::NOT_FOUND);
    let send = json!({ "start": false, "title": "Improve the home page" });
    assert_eq!(f.call("POST", &format!("{uri}/send"), send.clone()).await.0, StatusCode::CONFLICT);

    for (n, verdict) in [(0, "accepted"), (1, "ignored"), (2, "accepted")] {
        ok(&f, "PUT", &uri, json!({ "item": n, "verdict": verdict })).await;
    }
    let sent = ok(&f, "POST", &format!("{uri}/send"), send).await;
    let plan = f.pool.main_chats.data.lock().await.index.plans[&sent["task"].as_u64().unwrap()].clone();
    assert!(plan.note.contains("One") && plan.note.contains("Three") && !plan.note.contains("Two") && plan.note.contains("0-before.png"));
    assert_eq!((plan.bot_id.as_str(), plan.project.as_deref()), ("bot-a", Some("shop/app")));
    let all = ok(&f, "GET", "/api/v1/reviews", json!({})).await;
    assert_eq!(all["reviews"][0]["items"][0]["verdict"], "sent");
    assert_eq!(f.call("PUT", &uri, json!({ "item": 0, "verdict": "ignored" })).await.0, StatusCode::CONFLICT);
    assert!(reviews::open(&f.pool.settings_path).is_empty(), "nothing is left to decide");

    // Without the plugin there is no tool and no skill.
    let settings = f.pool.settings.read().await.clone();
    let told = || skills::kit(&f.pool.settings_path, &settings, Some("bot-a")).prompt;
    assert!(told().contains("ui-review (ui-review)"));
    ok(&f, "PUT", "/api/v1/plugins/ui-review", json!({ "enabled": false })).await;
    assert!(tools.call("submit_review", json!({ "title": "x", "items": [item("x")] })).await.unwrap_err().contains("switched off"));
    assert!(!told().contains("ui-review"));
    let plugins = ok(&f, "GET", "/api/v1/plugins", json!({})).await;
    let about = &plugins["plugins"][0];
    assert_eq!((&about["id"], &about["enabled"], &about["builtin"]), (&json!("ui-review"), &json!(false), &json!(true)));
    assert_eq!((&about["panels"][0]["native"], &about["tools"]), (&json!("review"), &json!(["submit_review"])));
    assert_ne!(f.call("PUT", "/api/v1/plugins/notes", json!({ "enabled": true })).await.0, StatusCode::OK);
}

/// Puts a plugin with one page into the folder of the user's plugins.
fn add_plugin(f: &Fixture, id: &str, capabilities: Value) -> std::path::PathBuf {
    let dir = f.pool.settings_path.parent().unwrap().parent().unwrap().join("plugins").join(id);
    std::fs::create_dir_all(dir.join("page")).unwrap();
    std::fs::write(dir.join("page/index.html"), "<script src=\"/__tomo/tomo.js\"></script>").unwrap();
    std::fs::write(dir.join("page/app.js"), "1").unwrap();
    let about = json!({
        "manifestVersion": 1, "id": id, "name": "Notes", "version": "1.0.0", "engines": { "tomo": ">=0.1.0" },
        "contributes": { "panels": [{ "id": "main", "title": "Notes", "entry": "page/index.html", "placement": "page" }] },
        "capabilities": capabilities
    });
    std::fs::write(dir.join("tomo-plugin.json"), about.to_string()).unwrap();
    dir
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_gets_only_what_the_user_agreed_to() {
    let f = fixture().await;
    let dir = add_plugin(&f, "notes", json!([]));
    let one = async |id: &str| {
        let all = ok(&f, "GET", "/api/v1/plugins", json!({})).await;
        all["plugins"].as_array().unwrap().iter().find(|p| p["id"] == id).cloned().unwrap_or_default()
    };
    let call = async |method: &str, params: Value| f.call("POST", "/api/v1/plugins/notes/call", json!({ "method": method, "params": params })).await;

    // It waits until the user switches it on.
    assert_eq!((&one("notes").await["enabled"], &one("notes").await["sidebar"]), (&json!(false), &json!(true)));
    assert_eq!(call("storage.keys", json!({})).await.0, StatusCode::NOT_FOUND);
    assert_eq!(f.call("POST", "/api/v1/plugins/notes/page", json!({ "panel": "main" })).await.0, StatusCode::NOT_FOUND);
    ok(&f, "PUT", "/api/v1/plugins/notes", json!({ "enabled": true })).await;

    // What it keeps is there after a restart, which reads the same file.
    assert_eq!(call("storage.set", json!({ "key": "a", "value": { "n": 1 } })).await.1, json!({ "result": null }));
    assert_eq!(call("storage.get", json!({ "key": "a" })).await.1["result"], json!({ "n": 1 }));
    assert_eq!(call("storage.get", json!({ "key": "b" })).await.1["result"], Value::Null);
    assert_eq!(call("storage.keys", Value::Null).await.1["result"], json!(["a"]));
    let file = plugins::data(&f.pool.settings_path).join("notes/storage.json");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), r#"{"a":{"n":1}}"#);
    assert_eq!(call("storage.set", json!({ "key": "big", "value": "x".repeat(5 * 1024 * 1024) })).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(call("storage.set", json!({ "key": "a", "value": 1, "more": 1 })).await.0, StatusCode::BAD_REQUEST);
    ok(&f, "POST", "/api/v1/plugins/notes/call", json!({ "method": "storage.delete", "params": { "key": "a" } })).await;
    assert_eq!(call("storage.keys", json!({})).await.1["result"], json!([]));

    // Tasks and Bots stay closed, and what does not exist says so.
    for method in ["tasks.list", "tasks.read", "bots.list"] {
        assert_eq!(call(method, json!({})).await.0, StatusCode::FORBIDDEN, "{method}");
    }
    assert_eq!(call("settings.read", json!({})).await.0, StatusCode::NOT_FOUND);
    let page = ok(&f, "POST", "/api/v1/plugins/notes/page", json!({ "panel": "main" })).await;
    assert_eq!(page["methods"], json!(["storage.get", "storage.set", "storage.delete", "storage.keys"]));

    // A new version that wants more is off until the user agreed to exactly that.
    add_plugin(&f, "notes", json!(["tasks:read", "bots:read"]));
    assert_eq!((&one("notes").await["enabled"], &one("notes").await["asks"]), (&json!(false), &json!(true)));
    assert_eq!(call("tasks.list", json!({})).await.0, StatusCode::NOT_FOUND);
    let agree = async |to: Value| f.call("PUT", "/api/v1/plugins/notes", json!({ "enabled": true, "approve": to })).await.0;
    assert_eq!(agree(json!(["bots:read"])).await, StatusCode::CONFLICT);
    assert_eq!(agree(json!(["bots:read", "tasks:read"])).await, StatusCode::OK);
    assert_eq!(call("tasks.list", json!({})).await.1["result"], json!([]));
    assert_eq!(call("bots.list", json!({})).await.1["result"][0]["id"], "bot-a");
    assert_eq!(call("tasks.read", json!({ "id": "t99" })).await.0, StatusCode::NOT_FOUND);

    // Its folder and its data belong to no Bot.
    let closed = crate::memory::library_dirs(&f.pool.settings_path);
    assert!([dir, file].iter().all(|p| closed.iter().any(|c| p.starts_with(c))));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_of_a_plugin_has_its_own_site_and_no_way_out() {
    let f = fixture().await;
    let dir = add_plugin(&f, "notes", json!([]));
    std::fs::write(dir.parent().unwrap().join("secret.txt"), "secret").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.parent().unwrap().join("secret.txt"), dir.join("page/link.txt")).unwrap();
    ok(&f, "PUT", "/api/v1/plugins/notes", json!({ "enabled": true })).await;
    let page = ok(&f, "POST", "/api/v1/plugins/notes/page", json!({ "panel": "main" })).await;
    let url = page["url"].as_str().unwrap();
    let root = url.strip_suffix("/page/index.html").unwrap();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let get = async |path: &str| http.get(format!("{root}{path}")).send().await.map(|a| a.status().as_u16()).unwrap_or(0);
    let answer = http.get(url).send().await.unwrap();
    let policy = answer.headers()["content-security-policy"].to_str().unwrap();
    assert!(policy.starts_with("default-src 'none'") && !policy.contains("https:") && policy.contains("connect-src 'self'; "), "{policy}");
    assert_eq!((get("/__tomo/tomo.js").await, get("/__tomo/tomo.css").await, get("/page/app.js").await), (200, 200, 200));
    assert_eq!((get("/page/link.txt").await, get("/%2e%2e/secret.txt").await, get("/page").await), (404, 404, 404));
    // Its page is gone once the plugin is switched off.
    ok(&f, "PUT", "/api/v1/plugins/notes", json!({ "enabled": false })).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(reqwest::Client::builder().no_proxy().build().unwrap().get(url).send().await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_is_no_plugin_says_why() {
    let f = fixture().await;
    let dir = add_plugin(&f, "notes", json!(["secrets:read"]));
    std::fs::create_dir_all(dir.parent().unwrap().join("leftover")).unwrap();
    let all = ok(&f, "GET", "/api/v1/plugins", json!({})).await;
    assert_eq!(all["plugins"].as_array().unwrap().len(), 2, "a folder without a manifest is none of our business");
    assert_eq!((&all["plugins"][1]["id"], &all["plugins"][1]["problem"]["code"]), (&json!("notes"), &json!("manifest")));
    assert_eq!(f.call("PUT", "/api/v1/plugins/notes", json!({ "enabled": true })).await.0, StatusCode::NOT_FOUND);
}
