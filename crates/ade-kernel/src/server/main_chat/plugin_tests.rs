//! Plugins and the review workbench, through the routes that the page uses.

use serde_json::{json, Value};

use super::super::{plugins, reviews};
use super::tests::{fixture, Fixture};
use super::*;

fn write(root: &FsPath, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

async fn ok(f: &Fixture, method: &str, uri: &str, body: Value) -> Value {
    let (status, answer) = f.call(method, uri, body).await;
    assert_eq!(status, StatusCode::OK, "{method} {uri}: {answer}");
    answer
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_of_claude_code_is_installed_used_and_removed() {
    let f = fixture().await;
    let settings = f.pool.settings_path.clone();
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("notes");
    // A server that lets nobody in.
    let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = door.local_addr().unwrap();
    let (heard, knocks) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for guest in door.incoming() {
            let (mut guest, mut words) = (guest.unwrap(), [0u8; 4096]);
            let n = std::io::Read::read(&mut guest, &mut words).unwrap_or(0);
            let _ = heard.send(String::from_utf8_lossy(&words[..n]).to_lowercase());
            let _ = std::io::Write::write_all(&mut guest, b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
        }
    });
    let servers = r#"{"mcpServers":{
        "store":{"command":"node","args":["${CLAUDE_PLUGIN_ROOT}/server.js"],"env":{"MODE":"${NOT_SET_MODE:-fast}"}},
        "cloud":{"command":"npx","args":["cloud"],"env":{"KEY":"${NOT_SET_ANYWHERE}"}},
        "old":{"type":"sse","url":"https://example.com/sse"},
        "web":{"type":"http","url":"http://DOOR/mcp","headers":{"Authorization":"Bearer x"}}}}"#;
    write(tmp.path(), &[("outside/SKILL.md", "---\nname: outside\ndescription: x\n---\n")]);
    write(&source, &[
        (".claude-plugin/plugin.json", r#"{"name":"notes","version":"1.2.0","description":"Takes notes","skills":["./extra/one","../outside"]}"#),
        ("skills/take-notes/SKILL.md", "---\nname: take-notes\ndescription: Take notes in a meeting\n---\nDo it."),
        ("extra/one/SKILL.md", "---\nname: one\ndescription: One more\n---\n"),
        ("commands/sum-up.md", "---\ndescription: Sum up the notes\n---\nSum up."),
        ("hooks/hooks.json", "{}"),
        (".mcp.json", &servers.replace("DOOR", &at.to_string())),
        ("server.js", "// server"),
    ]);
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/hosts", source.join("hosts")).unwrap();

    let wanted = json!({ "source": source });
    let look = ok(&f, "POST", "/api/v1/plugins/look", wanted.clone()).await;
    let plugin = &look["plugin"];
    let names = |v: &Value| -> Vec<String> { v.as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap().to_string()).collect() };
    assert_eq!(names(&plugin["skills"]), ["take-notes", "one", "sum-up"], "{plugin}");
    assert_eq!((names(&plugin["servers"]), &plugin["servers"][0]["needs"]), (vec!["cloud".to_string(), "store".to_string(), "web".to_string()], &json!(["NOT_SET_ANYWHERE"])));
    assert_eq!(plugin["ignored"], json!(["hooks", "MCP: old"]));
    assert_eq!((&plugin["servers"][1]["signs_in"], &plugin["servers"][2]["signs_in"]), (&json!(false), &json!(true)));
    assert!(knocks.recv().unwrap().contains("authorization: bearer x"));
    assert!(!plugins::prompt(&settings, Some("bot-a")).contains("take-notes"), "looking installs nothing");

    ok(&f, "POST", "/api/v1/plugins/install", wanted).await;
    // Windows may shorten a name in the temporary folder.
    let home = settings.parent().unwrap().parent().unwrap().join("plugins").join("notes");
    let home = ade_proto::os::canonicalize(&home).unwrap();
    assert!(home.join("server.js").is_file() && !home.join("hosts").exists());
    // It no longer needs the folder that it came from.
    std::fs::remove_dir_all(&source).unwrap();
    let prompt = plugins::prompt(&settings, Some("bot-a"));
    assert!(prompt.contains("take-notes (notes): Take notes") && prompt.contains(&home.join("commands").display().to_string()), "{prompt}");
    let servers = plugins::servers(&settings, Some("bot-a"));
    assert_eq!(servers.len(), 1, "one lacks its key, one wants a sign-in");
    assert!(servers[0].args[0].ends_with("server.js") && servers[0].args[0].contains("plugins") && servers[0].env["MODE"] == "fast");

    ok(&f, "PUT", "/api/v1/plugins/notes", json!({ "bots": ["bot-b"] })).await;
    assert!(!plugins::prompt(&settings, Some("bot-a")).contains("take-notes"));
    assert!(plugins::prompt(&settings, Some("bot-b")).contains("take-notes"));
    ok(&f, "PUT", "/api/v1/plugins/notes", json!({ "enabled": false })).await;
    assert!(plugins::servers(&settings, Some("bot-b")).is_empty());
    ok(&f, "DELETE", "/api/v1/plugins/notes", json!({})).await;
    assert!(!home.exists());
    let left = ok(&f, "GET", "/api/v1/plugins", json!({})).await;
    assert_eq!(names(&left["plugins"]), ["ui-review"]);
    for bad in ["ui-review", "..", "config"] {
        assert_ne!(f.call("DELETE", &format!("/api/v1/plugins/{bad}"), json!({})).await.0, StatusCode::OK, "{bad}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_market_offers_its_plugins_and_bad_sources_are_refused() {
    let f = fixture().await;
    let tmp = tempfile::tempdir().unwrap();
    let market = tmp.path().join("market");
    write(&market, &[
        (".claude-plugin/marketplace.json", r#"{"name":"m","plugins":[{"name":"a","source":"./plugins/a","description":"A"},{"name":"far","source":{"source":"github","repo":"o/r"}}]}"#),
        ("plugins/a/skills/go/SKILL.md", "---\nname: go\ndescription: Go\n---\n"),
    ]);
    let look = ok(&f, "POST", "/api/v1/plugins/look", json!({ "source": market })).await;
    assert!(look["plugin"].is_null());
    assert_eq!((&look["offers"][0]["path"], &look["offers"][1]["source"]), (&json!("./plugins/a"), &json!("o/r")));
    let one = json!({ "source": market, "path": "./plugins/a" });
    assert_eq!(ok(&f, "POST", "/api/v1/plugins/look", one.clone()).await["plugin"]["skills"][0]["name"], "go");
    assert_eq!(ok(&f, "POST", "/api/v1/plugins/install", one).await["name"], "a", "it takes the name of its folder");

    std::fs::create_dir(tmp.path().join("empty")).unwrap();
    for source in ["", "relative/folder/x", "file:///etc", "ext::sh -c x", "/does/not/exist", tmp.path().join("empty").to_str().unwrap()] {
        let (status, _) = f.call("POST", "/api/v1/plugins/look", json!({ "source": source })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{source}");
    }
    let (status, _) = f.call("POST", "/api/v1/plugins/look", json!({ "source": market, "path": "../empty" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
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

    // Without the plugin there is no tool.
    ok(&f, "PUT", "/api/v1/plugins/ui-review", json!({ "enabled": false })).await;
    assert!(tools.call("submit_review", json!({ "title": "x", "items": [item("x")] })).await.unwrap_err().contains("switched off"));
    assert!(!plugins::prompt(&f.pool.settings_path, Some("bot-a")).contains("ui-review"));
}
