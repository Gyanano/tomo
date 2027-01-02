//! The plugins of Tomo and the review workbench, through the routes that the page uses.

use serde_json::{json, Value};

use super::super::{reviews, skills};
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
    assert_eq!(plugins["plugins"], json!([{ "name": "ui-review", "view": "review", "enabled": false, "bots": [] }]));
    assert_ne!(f.call("PUT", "/api/v1/plugins/notes", json!({ "enabled": true })).await.0, StatusCode::OK);
}
