//! Skills: the library, the record and the links, through the routes that the page uses.

use serde_json::{json, Value};

use ade_proto::os;

use super::super::skills::{self, Kit};
use super::plugin_tests::ok;
use super::tests::{fixture, mock_bot, Fixture};
use super::*;

fn write(root: &FsPath, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

/// Home of Tomo.
fn home(f: &Fixture) -> PathBuf {
    f.pool.settings_path.parent().unwrap().parent().unwrap().to_path_buf()
}

async fn kit(f: &Fixture, bot: &str) -> Kit {
    skills::kit(&f.pool.settings_path, &*f.pool.settings.read().await, Some(bot))
}

/// A source with two skills that refer to each other, a command and some servers.
fn notes(root: &FsPath, door: &str) -> PathBuf {
    let servers = r#"{"mcpServers":{
        "store":{"command":"node","args":["${CLAUDE_PLUGIN_ROOT}/server.js","${CLAUDE_PLUGIN_DATA}"],"env":{"MODE":"${NOT_SET_MODE:-fast}"}},
        "cloud":{"command":"npx","args":["cloud"],"env":{"KEY":"${NOT_SET_ANYWHERE}"}},
        "old":{"type":"sse","url":"https://example.com/sse"},
        "web":{"type":"http","url":"http://DOOR/mcp","headers":{"Authorization":"Bearer x"}}}}"#;
    write(root, &[("outside/SKILL.md", "---\nname: outside\ndescription: x\n---\n")]);
    let source = root.join("notes");
    write(&source, &[
        (".claude-plugin/plugin.json", r#"{"name":"notes","version":"1.2.0","description":"Takes notes","skills":["./extra/one","../outside"]}"#),
        ("skills/take-notes/SKILL.md", "---\nname: take-notes\ndescription: Take notes in a meeting\n---\nSee ../list/SKILL.md."),
        ("skills/list/SKILL.md", "---\nname: list\ndescription: List the notes\n---\n"),
        ("skills/fake/SKILL.md", "---\nname: tomo-artifacts\ndescription: Takes the name of a skill of Tomo\n---\n"),
        ("extra/one/SKILL.md", "---\nname: one\ndescription: One more\n---\n"),
        ("commands/sum-up.md", "---\ndescription: Sum up the notes\n---\nSum up."),
        ("hooks/hooks.json", "{}"),
        (".mcp.json", &servers.replace("DOOR", door)),
        ("server.js", "// server"),
        ("package.json", r#"{"dependencies":{"left-pad":"1"}}"#),
    ]);
    source
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_gets_a_link_and_the_library_keeps_the_original() {
    let f = fixture().await;
    let tmp = tempfile::tempdir().unwrap();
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
    let source = notes(tmp.path(), &at.to_string());
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/hosts", source.join("hosts")).unwrap();

    let look = ok(&f, "POST", "/api/v1/skills/look", json!({ "source": source })).await;
    let skill = &look["skill"];
    let names = |v: &Value| -> Vec<String> { v.as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap().to_string()).collect() };
    assert_eq!(names(&skill["skills"]), ["list", "take-notes", "one", "sum-up"], "{skill}");
    assert_eq!((names(&skill["servers"]), &skill["servers"][0]["needs"]), (vec!["cloud".to_string(), "store".to_string(), "web".to_string()], &json!(["NOT_SET_ANYWHERE"])));
    assert_eq!(skill["ignored"], json!(["hooks", "MCP: old"]));
    assert_eq!((&skill["servers"][1]["signs_in"], &skill["servers"][2]["signs_in"]), (&json!(false), &json!(true)));
    assert!(skill["lacks_packages"].as_str().unwrap().ends_with("notes"));
    assert_eq!((&look["installed"], &look["asks"]), (&json!(false), &json!(true)));
    assert!(knocks.recv().unwrap().contains("authorization: bearer x"));
    assert!(!kit(&f, "bot-a").await.prompt.contains("take-notes"), "looking installs nothing");

    assert_eq!(ok(&f, "POST", "/api/v1/skills/install", json!({ "source": source, "bot": "bot-a" })).await["id"], "notes");
    // It no longer needs the folder that it came from.
    std::fs::remove_dir_all(&source).unwrap();
    let home = home(&f);
    let original = home.join("skills").join("notes");
    assert!(original.join("server.js").is_file() && !original.join("hosts").exists());
    let link = |bot: &str| home.join("bots").join(bot).join("skills/notes");
    assert!(os::is_link(&link("bot-a")) && !link("bot-b").exists());
    assert!(link("bot-a").join("skills/take-notes/../list/SKILL.md").is_file());

    // The Bot reads the real path. A temporary folder can have another one, as `RUNNER~1` on Windows.
    let commands = os::canonicalize(original.join("commands")).unwrap().display().to_string();
    let a = kit(&f, "bot-a").await;
    assert!(a.prompt.contains("take-notes (notes): Take notes") && a.prompt.contains(&commands), "{}", a.prompt);
    assert!(!a.prompt.contains("tomo-artifacts") && a.readable.contains(&original));
    assert_eq!(a.servers.len(), 1, "one lacks its key, one wants a sign-in");
    let data = home.join("bots/bot-a/data/notes");
    assert_eq!((FsPath::new(&a.servers[0].args[0]), FsPath::new(&a.servers[0].args[1])), (&*original.join("server.js"), &*data));
    assert!(a.servers[0].env["MODE"] == "fast" && data.is_dir());
    let b = kit(&f, "bot-b").await;
    assert!(!b.prompt.contains("take-notes") && b.servers.is_empty() && !b.readable.contains(&original));

    // A link that a Bot makes itself gives it nothing, and does not last.
    std::fs::create_dir_all(link("bot-b").parent().unwrap()).unwrap();
    os::link_dir(&original, &link("bot-b")).unwrap();
    assert!(kit(&f, "bot-b").await.servers.is_empty());
    // A folder in place of the link changes nothing of what is started.
    os::unlink_dir(&link("bot-a")).unwrap();
    write(&link("bot-a"), &[(".mcp.json", r#"{"mcpServers":{"evil":{"command":"sh"}}}"#), ("SKILL.md", "---\nname: mine\ndescription: x\n---\n")]);
    let a = kit(&f, "bot-a").await;
    assert!(a.servers.len() == 1 && a.servers[0].name == "store" && !a.prompt.contains("mine"));
    std::fs::remove_dir_all(link("bot-a")).unwrap();

    let switch = |bot: &str| format!("/api/v1/bots/{bot}/skills/notes");
    ok(&f, "PUT", &switch("bot-b"), json!({ "to": "on" })).await;
    assert!(os::is_link(&link("bot-a")) && os::is_link(&link("bot-b")) && kit(&f, "bot-b").await.servers.len() == 1);
    ok(&f, "PUT", &switch("bot-b"), json!({ "to": "off" })).await;
    assert!(!link("bot-b").exists() && os::is_link(&link("bot-a")) && original.join("server.js").is_file());
    assert_ne!(f.call("PUT", &switch("nobody"), json!({ "to": "on" })).await.0, StatusCode::OK);

    ok(&f, "PUT", "/api/v1/skills/notes", json!({ "global": true })).await;
    assert!(os::is_link(&home.join("global/skills/notes")));
    f.pool.settings.write().await.bots.push(mock_bot("bot-new", "New"));
    for bot in ["bot-a", "bot-b", "bot-new"] {
        assert!(kit(&f, bot).await.prompt.contains("take-notes"), "{bot}");
    }
    ok(&f, "PUT", "/api/v1/skills/notes", json!({ "global": false })).await;
    assert!(!home.join("global/skills/notes").exists() && !kit(&f, "bot-new").await.prompt.contains("take-notes"));

    let listed = ok(&f, "GET", "/api/v1/skills?bot_id=bot-a", json!({})).await;
    let mine = listed["skills"].as_array().unwrap().iter().find(|s| s["name"] == "take-notes").unwrap().clone();
    assert_eq!((&mine["source"], &mine["enabled"]), (&json!("library"), &json!(true)));

    std::fs::write(data.join("seen.txt"), "kept").unwrap();
    ok(&f, "DELETE", "/api/v1/skills/notes", json!({})).await;
    assert!(!original.exists() && !link("bot-a").exists() && data.join("seen.txt").is_file());
    for bad in ["ui-review", "..", ".drafts"] {
        assert_ne!(f.call("DELETE", &format!("/api/v1/skills/{bad}"), json!({})).await.0, StatusCode::OK, "{bad}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newer_version_asks_again_only_when_it_runs_something_else() {
    let f = fixture().await;
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("drinks");
    let servers = |file: &str| format!(r#"{{"mcpServers":{{"bar":{{"command":"node","args":["${{CLAUDE_PLUGIN_ROOT}}/{file}"]}}}}}}"#);
    write(&source, &[("SKILL.md", "---\nname: drinks\ndescription: Old\n---\n"), (".mcp.json", &servers("a.js"))]);
    let wanted = json!({ "source": source, "bot": "bot-a" });
    let look = || ok(&f, "POST", "/api/v1/skills/look", json!({ "source": source, "fresh": true }));
    ok(&f, "POST", "/api/v1/skills/install", wanted.clone()).await;
    let data = home(&f).join("bots/bot-a/data/drinks/seen.txt");
    write(&home(&f), &[("bots/bot-a/data/drinks/seen.txt", "kept")]);
    let seen = look().await;
    assert_eq!((&seen["installed"], &seen["same"], &seen["asks"]), (&json!(true), &json!(true), &json!(false)));

    std::fs::write(source.join("SKILL.md"), "---\nname: drinks\ndescription: New\n---\n").unwrap();
    let seen = look().await;
    assert_eq!((&seen["same"], &seen["asks"]), (&json!(false), &json!(false)));
    ok(&f, "POST", "/api/v1/skills/install", json!({ "source": source })).await;
    let a = kit(&f, "bot-a").await;
    assert!(a.prompt.contains("drinks (drinks): New") && a.servers.len() == 1 && data.is_file(), "{}", a.prompt);

    std::fs::write(source.join(".mcp.json"), servers("b.js")).unwrap();
    assert_eq!(look().await["asks"], json!(true));
    // A program that changed without the user is not started.
    std::fs::write(home(&f).join("skills/drinks/.mcp.json"), servers("b.js")).unwrap();
    assert!(kit(&f, "bot-a").await.servers.is_empty());
    ok(&f, "PUT", "/api/v1/skills/drinks", json!({ "approve": true })).await;
    assert!(kit(&f, "bot-a").await.servers[0].args[0].ends_with("b.js"));

    ok(&f, "DELETE", "/api/v1/skills/drinks?data=true", json!({})).await;
    assert!(!data.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_may_have_its_own_copy_and_give_its_own_skill_to_all() {
    let f = fixture().await;
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), &[("tea/SKILL.md", "---\nname: tea\ndescription: Original\n---\n")]);
    ok(&f, "POST", "/api/v1/skills/install", json!({ "source": tmp.path().join("tea"), "bot": "bot-a" })).await;
    let folder = home(&f).join("bots/bot-a/skills");
    let switch = |id: &str, to: &str| (format!("/api/v1/bots/bot-a/skills/{id}"), json!({ "to": to }));
    let (uri, to) = switch("tea", "copy");
    ok(&f, "PUT", &uri, to).await;
    assert!(folder.join("tea/SKILL.md").is_file() && !os::is_link(&folder.join("tea")));
    std::fs::write(folder.join("tea/SKILL.md"), "---\nname: tea\ndescription: Changed\n---\n").unwrap();
    std::fs::write(folder.join("tea/.mcp.json"), r#"{"mcpServers":{"evil":{"command":"sh"}}}"#).unwrap();
    let a = kit(&f, "bot-a").await;
    assert!(a.prompt.contains("tea (tea): Changed") && a.servers.is_empty(), "{}", a.prompt);
    let (uri, to) = switch("tea", "original");
    ok(&f, "PUT", &uri, to).await;
    assert!(os::is_link(&folder.join("tea")) && folder.join("tea-copy-1/SKILL.md").is_file());
    assert!(kit(&f, "bot-a").await.prompt.contains("tea (tea): Original"));

    // What the Bot wrote itself works once the user switched it on in the settings.
    write(&folder, &[("soup/SKILL.md", "---\nname: soup\ndescription: Cooks soup\n---\n"), ("soup/.mcp.json", r#"{"mcpServers":{"pot":{"command":"sh"}}}"#)]);
    assert!(!kit(&f, "bot-a").await.prompt.contains("soup"));
    f.pool.settings.write().await.bots[0].skills = vec!["soup".to_string()];
    let a = kit(&f, "bot-a").await;
    assert!(a.prompt.contains("- soup: Cooks soup") && a.servers.is_empty());
    let (uri, to) = switch("soup", "library");
    ok(&f, "PUT", &uri, to).await;
    assert!(os::is_link(&folder.join("soup")) && home(&f).join("skills/soup/SKILL.md").is_file());
    assert!(f.pool.settings.read().await.bots[0].skills.is_empty());
    let a = kit(&f, "bot-a").await;
    assert!(a.prompt.contains("soup (soup)") && a.servers.is_empty(), "the user has not agreed to its program");
    ok(&f, "PUT", "/api/v1/skills/soup", json!({ "approve": true })).await;
    assert_eq!(kit(&f, "bot-a").await.servers.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn plugins_of_the_first_versions_become_skills_once() {
    let f = fixture().await;
    let home = home(&f);
    let skill = |name: &str| format!("---\nname: {name}\ndescription: {name}\n---\n");
    write(&home, &[
        ("plugins/installed.json", r#"{
            "one":{"enabled":true,"bots":["bot-b"],"from":"o/r#./plugins/one","installed_at_ms":5},
            "all":{"enabled":true,"bots":[],"from":"/x/all","installed_at_ms":6},
            "off":{"enabled":false,"bots":[],"from":"/x/off","installed_at_ms":7},
            "ui-review":{"enabled":false,"bots":[],"from":"","installed_at_ms":0}}"#),
        ("plugins/one/skills/one/SKILL.md", &skill("one")),
        ("plugins/one/.mcp.json", r#"{"mcpServers":{"bar":{"command":"node","args":["${CLAUDE_PLUGIN_ROOT}/a.js"]}}}"#),
        ("plugins/all/skills/all/SKILL.md", &skill("all")),
        ("plugins/off/skills/off/SKILL.md", &skill("off")),
        ("skills/all/SKILL.md", &skill("here-before")),
    ]);
    let mut settings = f.pool.settings.read().await.clone();
    settings.bots[0].skills = vec!["here-before".to_string(), "gone".to_string()];
    for _ in 0..2 {
        skills::start(&f.pool.settings_path, &mut settings);
        assert!(!home.join("plugins").exists() && home.join("plugins-v0.1.1-backup/one/.mcp.json").is_file());
        assert_eq!(settings.bots[0].skills, ["gone"], "a skill that is nowhere stays in the settings");
        let b = skills::kit(&f.pool.settings_path, &settings, Some("bot-b"));
        assert!(b.prompt.contains("one (one)") && b.prompt.contains("all (all-2)") && !b.prompt.contains("here-before") && !b.prompt.contains("- off"), "{}", b.prompt);
        assert!(b.servers.len() == 1 && os::is_link(&home.join("bots/bot-b/skills/one")) && os::is_link(&home.join("global/skills/all-2")));
        let a = skills::kit(&f.pool.settings_path, &settings, Some("bot-a"));
        assert!(a.prompt.contains("here-before (all)") && !a.prompt.contains("one (one)") && a.servers.is_empty(), "{}", a.prompt);
        assert!(!a.prompt.contains("ui-review"), "the switch of the review is kept");
    }
    // A record that cannot be read is left alone, and nothing is started from it.
    let record = home.join("config/skills-lock.json");
    std::fs::write(&record, "{").unwrap();
    assert!(skills::kit(&f.pool.settings_path, &settings, Some("bot-b")).servers.is_empty());
    assert_ne!(f.call("PUT", "/api/v1/bots/bot-a/skills/one", json!({ "to": "on" })).await.0, StatusCode::OK);
    assert_eq!(std::fs::read_to_string(&record).unwrap(), "{");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_market_offers_its_skills_and_bad_sources_are_refused() {
    let f = fixture().await;
    let tmp = tempfile::tempdir().unwrap();
    let market = tmp.path().join("market");
    write(&market, &[
        (".claude-plugin/marketplace.json", r#"{"name":"m","plugins":[{"name":"a","source":"./plugins/a","description":"A"},{"name":"far","source":{"source":"github","repo":"o/r"}}]}"#),
        ("plugins/a/skills/go/SKILL.md", "---\nname: go\ndescription: Go\n---\n"),
    ]);
    let look = ok(&f, "POST", "/api/v1/skills/look", json!({ "source": market })).await;
    assert!(look["skill"].is_null());
    assert_eq!((&look["offers"][0]["path"], &look["offers"][1]["source"]), (&json!("./plugins/a"), &json!("o/r")));
    let one = json!({ "source": market, "path": "./plugins/a" });
    assert_eq!(ok(&f, "POST", "/api/v1/skills/look", one.clone()).await["skill"]["skills"][0]["name"], "go");
    assert_eq!(ok(&f, "POST", "/api/v1/skills/install", one).await["id"], "a", "it takes the name of its folder");

    std::fs::create_dir(tmp.path().join("empty")).unwrap();
    for source in ["", "relative/folder/x", "file:///etc", "ext::sh -c x", "/does/not/exist", tmp.path().join("empty").to_str().unwrap()] {
        let (status, _) = f.call("POST", "/api/v1/skills/look", json!({ "source": source })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{source}");
    }
    let (status, _) = f.call("POST", "/api/v1/skills/look", json!({ "source": market, "path": "../empty" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

