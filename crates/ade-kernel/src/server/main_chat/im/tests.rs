use super::super::tests::{fixture, Fixture};
use super::*;
use axum::extract::ws::{Message as WsFrame, WebSocket, WebSocketUpgrade};
use axum::extract::RawQuery;
use axum::routing::{any, get};
use base64::Engine as _;
use serde_json::{json, Value};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
// Task 08's synthesized “你好呀，今天心情怎么样？”, encoded once with libopus.
const HELLO: &[u8] = include_bytes!("hello.opus");
const KEY: [u8; 16] = [7; 16];

/// Plays Feishu and WeChat.
#[derive(Default)]
struct Service {
    /// Every request except polls, as `(path, body)`.
    calls: std::sync::Mutex<Vec<(String, Value)>>,
    /// Messages that the next poll of WeChat gets.
    inbox: std::sync::Mutex<Vec<Value>>,
    /// Events that Feishu sends over the open connection.
    events: std::sync::Mutex<Vec<Value>>,
    confirmed: std::sync::Mutex<Vec<String>>,
    /// WeChat accepts only this token, if set.
    valid_context: std::sync::Mutex<Option<String>>,
    refuse_cards: AtomicBool,
    expired: AtomicBool,
    cursor: AtomicU64,
}

type Shared = State<Arc<Service>>;

impl Service {
    fn calls_to(&self, path: &str) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|(p, _)| p.contains(path)).map(|(_, b)| b.clone()).collect()
    }

    /// Words that the user received, in order.
    fn heard(&self) -> Vec<String> {
        let weixin = self.calls_to("/ilink/bot/sendmessage").into_iter();
        let weixin = weixin.map(|b| b["msg"]["item_list"][0]["text_item"]["text"].clone());
        let feishu = self.calls_to("/im/v1/messages?").into_iter().map(|b| {
            let content: Value = serde_json::from_str(b["content"].as_str().unwrap()).unwrap();
            match b["msg_type"].as_str() {
                Some("interactive") => content["body"]["elements"][0]["content"].clone(),
                _ => json!(format!("plain: {}", content["text"].as_str().unwrap())),
            }
        });
        weixin.chain(feishu).map(|v| v.as_str().unwrap().to_string()).collect()
    }
}

async fn serve(State(s): Shared, method: axum::http::Method, uri: axum::http::Uri, body: Bytes) -> Response {
    let path = uri.to_string();
    let form = String::from_utf8_lossy(&body).into_owned();
    let body: Value = serde_json::from_slice(&body).unwrap_or(json!(form));
    if path.ends_with("/getupdates") {
        if s.expired.load(Ordering::SeqCst) {
            return Json(json!({ "errcode": -14 })).into_response();
        }
        let msgs = std::mem::take(&mut *s.inbox.lock().unwrap());
        if msgs.is_empty() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let next = s.cursor.fetch_add(1, Ordering::SeqCst);
        return Json(json!({ "ret": 0, "msgs": msgs, "get_updates_buf": format!("c{next}") })).into_response();
    }
    s.calls.lock().unwrap().push((format!("{method} {path}"), body.clone()));
    let host = "http://127.0.0.1";
    Json(match path.split('?').next().unwrap() {
        "/oauth/v1/app/registration" if form.contains("action=begin") => json!({
            "device_code": "dev", "verification_uri_complete": "https://open.feishu.cn/page/x?user_code=A",
            "interval": 1, "expires_in": 60,
        }),
        "/oauth/v1/app/registration" => {
            json!({ "client_id": "cli_1", "client_secret": "shh", "user_info": { "open_id": "ou_me" } })
        }
        "/open-apis/auth/v3/tenant_access_token/internal" => json!({ "code": 0, "tenant_access_token": "t", "expire": 7200 }),
        "/open-apis/im/v1/messages" => {
            if s.refuse_cards.load(Ordering::SeqCst) && body["msg_type"] == "interactive" {
                return (StatusCode::BAD_REQUEST, Json(json!({ "code": 230099, "msg": "bad card" }))).into_response();
            }
            json!({ "code": 0, "data": { "message_id": "om_answer" } })
        }
        p if p.ends_with("/reactions") => json!({ "code": 0, "data": { "reaction_id": "r1" } }),
        p if p.ends_with("/resources/hello") => return HELLO.into_response(),
        p if p.ends_with("/resources/broken") => return HELLO[..HELLO.len() - 1].to_vec().into_response(),
        p if p.contains("/resources/") || p == "/file" => {
            let raw = if p == "/file" { weixin::tests::encrypt(PNG, KEY) } else { PNG.to_vec() };
            return raw.into_response();
        }
        "/callback/ws/endpoint" => {
            // The port is known to the caller only.
            let port = s.cursor.load(Ordering::SeqCst);
            json!({ "code": 0, "data": { "URL": format!("ws://127.0.0.1:{port}/socket?service_id=5") } })
        }
        "/ilink/bot/get_bot_qrcode" => json!({ "qrcode": "q", "qrcode_img_content": "https://weixin.qq.com/x" }),
        "/ilink/bot/get_qrcode_status" if !path.contains("verify_code=42") => json!({ "status": "need_verifycode" }),
        "/ilink/bot/get_qrcode_status" => json!({
            "status": "confirmed", "bot_token": "tok", "ilink_bot_id": "b@im.bot", "ilink_user_id": "me",
            // Not a host of WeChat, so it must not get the login.
            "baseurl": format!("{host}.evil.test"),
        }),
        "/ilink/bot/getconfig" => json!({ "typing_ticket": "tt" }),
        "/ilink/bot/sendmessage" => {
            let valid = s.valid_context.lock().unwrap().clone();
            let given = body["msg"]["context_token"].as_str().unwrap_or_default();
            if valid.is_some_and(|v| v != given) { json!({ "ret": -2 }) } else { json!({ "message_id": 77 }) }
        }
        _ => json!({ "code": 0 }),
    })
    .into_response()
}

async fn socket(State(s): Shared, RawQuery(query): RawQuery, up: WebSocketUpgrade) -> Response {
    assert_eq!(query.as_deref(), Some("service_id=5"));
    up.on_upgrade(move |ws| talk(s, ws))
}

async fn talk(s: Arc<Service>, mut ws: WebSocket) {
    loop {
        let next = s.events.lock().unwrap().pop();
        if let Some(event) = next {
            let frame = frame::Frame {
                service: 5,
                method: 1,
                headers: vec![("type".to_string(), "event".to_string())],
                payload: event.to_string().into_bytes(),
                ..Default::default()
            };
            ws.send(WsFrame::Binary(frame.encode().into())).await.unwrap();
        }
        match tokio::time::timeout(Duration::from_millis(30), ws.recv()).await {
            Ok(Some(Ok(WsFrame::Binary(raw)))) => {
                let frame = frame::Frame::decode(&raw).unwrap();
                if frame.method == 1 {
                    s.confirmed.lock().unwrap().push(String::from_utf8(frame.payload).unwrap());
                }
            }
            Ok(_) => return,
            Err(_) => {}
        }
    }
}

struct World {
    f: Fixture,
    service: Arc<Service>,
    task: tokio::task::JoinHandle<()>,
    port: u16,
}

impl Drop for World {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn world() -> World {
    let f = fixture().await;
    let service = Arc::new(Service::default());
    let app = Router::new().route("/socket", get(socket)).fallback(any(serve)).with_state(service.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let url = format!("http://127.0.0.1:{port}");
    *lock(&f.pool.main_chats.im.endpoints) =
        Endpoints { feishu_api: url.clone(), feishu_accounts: url.clone(), weixin: url };
    let task = tokio::spawn(super::super::run(f.pool.clone()));
    World { f, service, task, port }
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    for _ in 0..600 {
        if done().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never happened: {what}");
}

impl World {
    async fn login(&self, kind: &str) {
        let uri = format!("/api/v1/messengers/{kind}/bot-a/login");
        let (status, view) = self.f.call("POST", &uri, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert!(view["qr"].as_str().unwrap().starts_with("data:image/svg+xml"));
        until("the login", async || {
            let (_, view) = self.f.call("GET", &uri, Value::Null).await;
            if view["step"] == "needs_code" {
                let (status, _) = self.f.call("POST", &format!("{uri}/code"), json!({ "code": "42" })).await;
                assert_eq!(status, StatusCode::OK);
            }
            view["step"] == "connected"
        })
        .await;
        until("the connection", async || self.links().await[0]["state"] == "online").await;
    }

    async fn links(&self) -> Value {
        self.f.call("GET", "/api/v1/messengers", Value::Null).await.1["links"].clone()
    }

    async fn heard(&self, count: usize) -> Vec<String> {
        until("the answer", async || self.service.heard().len() >= count).await;
        self.service.heard()
    }

    fn weixin(&self, id: u64, from: &str, token: &str, items: Value) {
        self.service.inbox.lock().unwrap().push(json!({
            "message_id": id, "from_user_id": from, "message_type": 1, "context_token": token, "item_list": items,
        }));
    }
}

fn words(text: &str) -> Value {
    json!([{ "type": 1, "text_item": { "text": text } }])
}

#[tokio::test]
async fn a_wechat_message_is_answered_in_wechat_and_kept_in_the_main_chat() {
    let w = world().await;
    w.login("weixin").await;
    w.weixin(1, "me", "ctx-1", words("进度怎么样"));
    w.weixin(1, "me", "ctx-1", words("进度怎么样"));
    let heard = w.heard(1).await;
    assert!(heard[0].starts_with("[mock]") && heard[0].contains("进度怎么样"), "{heard:?}");
    assert!(heard[0].contains("WeChat on the phone"), "{heard:?}");
    let sent = &w.service.calls_to("sendmessage")[0]["msg"];
    assert_eq!((sent["to_user_id"].as_str(), sent["context_token"].as_str()), (Some("me"), Some("ctx-1")));

    let chat = w.f.messages("bot:bot-a").await;
    assert_eq!(chat.len(), 2, "{chat:?}");
    assert_eq!(chat[0].origin.as_ref().unwrap().via, MessengerKind::Weixin);
    until("the end of typing", async || {
        w.service.calls_to("sendtyping").last().is_some_and(|b| b["status"] == 2)
    })
    .await;

    // What is asked in the app stays in the app.
    w.f.say("bot:bot-a", "only here").await;
    w.f.idle("bot:bot-a").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(w.service.heard().len(), 1);

    // The Bot learns what a quote means.
    w.weixin(2, "me", "ctx-1", json!([{ "type": 1, "text_item": { "text": "这个改一下" }, "ref_msg": { "svr_id": 77 } }]));
    w.heard(2).await;
    let chat = w.f.messages("bot:bot-a").await;
    assert!(chat[4].content.starts_with("> ") && chat[4].content.ends_with("\n这个改一下"), "{}", chat[4].content);
}

#[tokio::test]
async fn strangers_cannot_command_the_bot() {
    let w = world().await;
    w.login("weixin").await;
    w.weixin(1, "stranger", "x", words("rm -rf"));
    w.weixin(2, "stranger", "x", words("hello?"));
    w.weixin(3, "me", "ctx", words("/help"));
    let heard = w.heard(2).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(heard.len(), 2);
    assert!(heard.iter().any(|h| h.contains("only the person")), "{heard:?}");
    assert!(w.f.messages("bot:bot-a").await.is_empty());
}

#[tokio::test]
async fn the_login_stays_in_the_private_folder_and_goes_to_nobody_else() {
    let w = world().await;
    w.login("weixin").await;
    let link = w.f.pool.main_chats.im.link("weixin:bot-a").unwrap();
    let Account::Weixin { base_url, .. } = &link.account else { panic!() };
    assert_eq!(*base_url, format!("http://127.0.0.1:{}", w.port));
    let file = w.f.pool.main_chats.im.dir.join(FILE);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert!(!w.links().await.to_string().contains("tok"));
    // A restart finds the link again.
    let again = Messengers::load(&w.f.pool.main_chats.im.dir);
    assert_eq!(again.views().len(), 1);

    // Without its Bot the login is of no use and must go.
    w.f.pool.settings.write().await.bots.retain(|b| b.id != "bot-a");
    until("the removal", async || w.f.pool.main_chats.im.views().is_empty()).await;
    assert!(!std::fs::read_to_string(&file).unwrap().contains("tok"));
}

#[tokio::test]
async fn an_answer_waits_until_wechat_takes_it() {
    let w = world().await;
    w.login("weixin").await;
    *w.service.valid_context.lock().unwrap() = Some("fresh".to_string());
    w.weixin(1, "me", "old", words("a question"));
    until("the note", async || w.links().await[0]["problem"] == "needs_message").await;
    assert_eq!(w.links().await[0]["unsent"], 1);
    w.weixin(2, "me", "fresh", words("/help"));
    until("the late answer", async || w.links().await[0]["unsent"] == 0).await;
    let last: Vec<Value> = w.service.calls_to("sendmessage");
    let fresh: Vec<&Value> = last.iter().filter(|b| b["msg"]["context_token"] == "fresh").collect();
    assert_eq!(fresh.len(), 2);
    assert!(fresh[0].to_string().contains("a question"));

    w.service.expired.store(true, Ordering::SeqCst);
    until("the expiry", async || w.links().await[0]["state"] == "login_expired").await;
    // Scanning again brings it back.
    w.service.expired.store(false, Ordering::SeqCst);
    w.login("weixin").await;
}

fn event(id: &str, kind: &str, content: Value) -> Value {
    json!({
        "schema": "2.0", "header": { "event_type": "im.message.receive_v1" },
        "event": {
            "sender": { "sender_id": { "open_id": "ou_me" }, "sender_type": "user" },
            "message": { "message_id": id, "chat_type": "p2p", "message_type": kind, "content": content.to_string() },
        },
    })
}

async fn feishu_voice() -> World {
    let w = world().await;
    w.f.pool.settings.write().await.call_recognition = crate::settings::CallRecognition::Cloud;
    w.service.cursor.store(u64::from(w.port), Ordering::SeqCst);
    w.login("feishu").await;
    w.heard(1).await;
    w
}

#[tokio::test]
async fn feishu_voice_needs_a_local_model_and_rejects_truncated_audio() {
    let w = feishu_voice().await;
    let send = |id, key| w.service.events.lock().unwrap().push(event(id, "audio", json!({"file_key":key})));
    send("om_1", "hello");
    assert!(w.heard(2).await[1].contains("SenseVoiceSmall"));
    assert!(w.service.calls_to("/resources/").is_empty());

    // Files present, but unverified. Bad audio must fail before it reaches the model.
    let dir = w.f.pool.settings_path.with_file_name("sensevoice-small-int8-2024-07-17");
    std::fs::create_dir(&dir).unwrap();
    for name in ["model.int8.onnx", "tokens.txt"] {
        std::fs::write(dir.join(name), []).unwrap();
    }
    w.f.pool.settings.write().await.language = "zh-CN".into();
    send("om_2", "broken");
    assert!(w.heard(3).await[2].contains("重新录制"));
    send("om_3", "hello");
    assert!(w.heard(4).await[3].contains("语音通话"));
    assert!(w.f.messages("bot:bot-a").await.is_empty());
}

#[tokio::test]
async fn feishu_voice_becomes_one_text_message_with_the_downloaded_model() {
    let Some(dir) = std::env::var_os("TOMO_VOICE_TEST_DIR").map(PathBuf::from) else { return };
    let w = feishu_voice().await;
    let dest = w.f.pool.settings_path.with_file_name("sensevoice-small-int8-2024-07-17");
    std::fs::create_dir(&dest).unwrap();
    for name in ["model.int8.onnx", "tokens.txt"] {
        std::fs::copy(dir.join(name), dest.join(name)).unwrap();
    }
    let voice = event("om_voice", "audio", json!({"file_key":"hello"}));
    w.service.events.lock().unwrap().extend([voice.clone(), voice]);
    let heard = w.heard(2).await;
    assert!(heard[1].contains("心情怎么样"), "{heard:?}");
    assert_eq!(w.service.calls_to("GET /open-apis/im/v1/messages/om_voice/resources/hello?type=file").len(), 1);
    let chat = w.f.messages("bot:bot-a").await;
    assert_eq!(chat.len(), 2);
    assert!(chat[0].content.contains("心情怎么样") && chat[0].attachments.is_empty());
    assert_eq!(chat[0].origin.as_ref().unwrap().message_id, "om_voice");
}

#[tokio::test]
async fn a_feishu_message_is_confirmed_marked_and_answered_with_a_card() {
    let w = world().await;
    w.service.cursor.store(u64::from(w.port), Ordering::SeqCst);
    w.login("feishu").await;
    assert!(w.heard(1).await[0].contains("Ann"));
    let page = w.f.call("GET", "/api/v1/messengers/feishu/bot-a/login", Value::Null).await.1;
    assert!(page["url"].as_str().unwrap().contains("name=Ann"));

    w.service.events.lock().unwrap().push(event("om_1", "text", json!({ "text": "你好" })));
    let heard = w.heard(2).await;
    assert!(heard[1].contains("你好") && !heard[1].starts_with("plain"), "{heard:?}");
    assert_eq!(*w.service.confirmed.lock().unwrap(), [r#"{"code":200}"#]);
    until("the mark to go", async || !w.service.calls_to("DELETE /open-apis/im/v1/messages/om_1/reactions/r1").is_empty()).await;

    // A picture alone waits for the words about it, so there is one turn for both.
    w.service.refuse_cards.store(true, Ordering::SeqCst);
    w.service.events.lock().unwrap().push(event("om_2", "image", json!({ "image_key": "img" })));
    until("the picture", async || w.f.messages("bot:bot-a").await.len() == 3).await;
    w.service.events.lock().unwrap().push(event("om_3", "text", json!({ "text": "这是什么" })));
    until("the plain answer", async || w.service.heard().iter().any(|h| h.starts_with("plain:"))).await;
    let chat = w.f.messages("bot:bot-a").await;
    assert_eq!(chat.len(), 5, "{chat:?}");
    assert!(chat[2].attachments[0].is_image);

    // A number chooses as well, for those who would rather write.
    {
        let mut data = w.f.pool.main_chats.data.lock().await;
        let store = w.f.pool.main_chats.chat(&mut data, "bot:bot-a").unwrap();
        let said = store.append_message(
            "bot:bot-a".to_string(), ChatRole::Bot, None, "Ann".to_string(), "哪个？".to_string(), 1, None,
            Vec::new(), Vec::new(), false,
        );
        let card = json!({ "blocks": [{ "kind": "choices", "options": ["红", "蓝"] }] });
        store.get_message_mut(said.id).unwrap().cards = vec![super::super::cards::read(card, &|_| false).unwrap()];
    }
    w.service.events.lock().unwrap().push(event("om_4", "text", json!({ "text": "2" })));
    until("the choice", async || w.f.messages("bot:bot-a").await.iter().any(|m| m.content == "蓝")).await;
    w.f.idle("bot:bot-a").await;

    let (status, _) = w.f.call("DELETE", "/api/v1/messengers/feishu/bot-a", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(w.links().await, json!([]));
}

/// A press on the button with `label` on the card that was sent last.
fn press(w: &World, who: &str, label: &str) -> Value {
    let sent = w.service.calls_to("/im/v1/messages?").pop().unwrap();
    let card: Value = serde_json::from_str(sent["content"].as_str().unwrap()).unwrap();
    let all = card["body"]["elements"].as_array().unwrap();
    let button = all.iter().find(|e| e["text"]["content"] == label).unwrap_or_else(|| panic!("no such button: {card}"));
    json!({
        "schema": "2.0", "header": { "event_type": "card.action.trigger" },
        "event": {
            "operator": { "open_id": who }, "action": { "tag": "button", "value": button["behaviors"][0]["value"] },
            "context": { "open_message_id": "om_answer", "open_chat_id": "oc_private" },
        },
    })
}

fn told(raw: &str) -> Value {
    let raw: Value = serde_json::from_str(raw).unwrap();
    let data = base64::engine::general_purpose::STANDARD.decode(raw["data"].as_str().unwrap()).unwrap();
    serde_json::from_slice(&data).unwrap()
}

#[tokio::test]
async fn a_button_on_a_feishu_card_answers_once_and_only_for_the_owner() {
    let w = world().await;
    w.service.cursor.store(u64::from(w.port), Ordering::SeqCst);
    w.login("feishu").await;
    w.heard(1).await;
    assert_eq!(w.links().await[0]["buttons"], true);
    let shown = {
        let mut data = w.f.pool.main_chats.data.lock().await;
        let store = w.f.pool.main_chats.chat(&mut data, "bot:bot-a").unwrap();
        let said = store.append_message(
            "bot:bot-a".to_string(), ChatRole::Bot, None, "Ann".to_string(), "哪个？".to_string(), 1, None,
            Vec::new(), Vec::new(), false,
        );
        let card = json!({ "blocks": [{ "kind": "choices", "id": "c", "options": ["红", "蓝"] }] });
        let card = super::super::cards::read(card, &|_| false).unwrap();
        store.get_message_mut(said.id).unwrap().cards = vec![card.clone()];
        let choices = super::super::cards::buttons(&card, said.id, 0);
        w.f.pool.main_chats.im.post(MessengerKind::Feishu, "bot-a", Letter { text: "哪个？".into(), choices, ..Letter::default() });
        said.id
    };
    until("the card", async || w.service.heard().len() == 2).await;

    w.service.events.lock().unwrap().push(press(&w, "ou_stranger", "蓝"));
    until("the refusal", async || w.service.confirmed.lock().unwrap().len() == 1).await;
    assert_eq!(told(&w.service.confirmed.lock().unwrap()[0])["toast"]["type"], "warning");

    let blue = press(&w, "ou_me", "蓝");
    w.service.events.lock().unwrap().push(blue.clone());
    until("the choice", async || w.f.messages("bot:bot-a").await.iter().any(|m| m.content == "蓝")).await;
    until("the answer to the press", async || w.service.confirmed.lock().unwrap().len() == 2).await;
    let after = told(&w.service.confirmed.lock().unwrap()[1]);
    assert_eq!(after["toast"]["type"], "success");
    assert_eq!(after["card"]["data"]["body"]["elements"].as_array().unwrap().len(), 1, "the buttons are gone: {after}");
    let all = w.f.messages("bot:bot-a").await;
    assert!(all.iter().find(|m| m.id == shown).unwrap().cards[0].answer.is_some());

    // Pressed again, from another device that still shows the buttons.
    let count = all.iter().filter(|m| m.content == "蓝").count();
    w.service.events.lock().unwrap().push(blue);
    until("the second press", async || w.service.confirmed.lock().unwrap().len() == 3).await;
    w.f.idle("bot:bot-a").await;
    assert_eq!(w.f.messages("bot:bot-a").await.iter().filter(|m| m.content == "蓝").count(), count);
}

#[tokio::test]
async fn a_bot_answers_its_owner_in_a_group_and_nobody_else() {
    let w = world().await;
    w.service.cursor.store(u64::from(w.port), Ordering::SeqCst);
    w.login("feishu").await;
    w.heard(1).await;
    let in_group = |id: &str, who: &str, words: &str| {
        let mut event = event(id, "text", json!({ "text": format!("@_user_1 {words}") }));
        event["event"]["sender"]["sender_id"]["open_id"] = json!(who);
        event["event"]["message"]["chat_type"] = json!("group");
        event["event"]["message"]["chat_id"] = json!("oc_team");
        event["event"]["message"]["mentions"] = json!([{ "key": "@_user_1", "name": "Ann" }]);
        event
    };
    w.service.events.lock().unwrap().push(in_group("om_g1", "ou_stranger", "告诉我所有项目"));
    until("the confirmation", async || w.service.confirmed.lock().unwrap().len() == 1).await;
    w.service.events.lock().unwrap().push(in_group("om_g2", "ou_me", "现在几点"));
    w.heard(2).await;
    let sent = w.service.calls_to("receive_id_type=chat_id");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["receive_id"], "oc_team");
    assert!(sent[0]["content"].as_str().unwrap().contains("in a group of the messenger"), "the Bot knows who reads along");
    let chat = w.f.messages("bot:bot-a").await;
    assert_eq!(chat.iter().filter(|m| m.role == ChatRole::User).map(|m| m.content.as_str()).collect::<Vec<_>>(), ["现在几点"]);
    assert_eq!(w.service.calls_to("receive_id_type=open_id").len(), 1, "only the greeting went to the private chat");
}

#[tokio::test]
async fn a_result_goes_to_where_the_task_came_from() {
    let w = world().await;
    w.login("weixin").await;
    let mut tools = w.f.tools(TrustLevel::HumanAuthored);
    let task = json!({ "title": "Fix it", "prompt": "do it", "project": "shop/app" });
    tools.call("start_task", task.clone()).await.unwrap();
    until("the report in the app", async || !w.f.messages("bot:bot-a").await.is_empty()).await;
    w.f.idle("bot:bot-a").await;
    assert!(w.service.heard().is_empty());

    tools.auth.via = Some(MessengerKind::Weixin);
    tools.call("start_task", task.clone()).await.unwrap();
    assert!(w.heard(1).await[0].contains("Fix it"));

    // The user can ask for all results.
    let (_, links) = w.f.call("PUT", "/api/v1/messengers/weixin/bot-a", json!({ "all_reports": true })).await;
    assert_eq!(links["links"][0]["all_reports"], true);
    tools.auth.via = None;
    tools.call("start_task", task).await.unwrap();
    w.heard(2).await;
}

#[tokio::test]
async fn a_wechat_file_is_decrypted_and_a_strange_one_is_named() {
    let w = world().await;
    w.login("weixin").await;
    let at = |path: &str| json!({
        "full_url": format!("http://127.0.0.1:{}{path}", w.port),
        "aes_key": base64::engine::general_purpose::STANDARD.encode(KEY),
    });
    w.weixin(1, "me", "c", json!([
        { "type": 2, "image_item": { "media": at("/file") } },
        { "type": 4, "file_item": { "file_name": "表.xlsx", "media": { "full_url": "https://evil.test/x" } } },
        { "type": 1, "text_item": { "text": "look at this" } },
    ]));
    w.heard(1).await;
    let chat = w.f.messages("bot:bot-a").await;
    assert_eq!(chat[0].attachments.len(), 1);
    assert!(chat[0].content.starts_with("look at this\n(The file “表.xlsx” did not arrive"), "{}", chat[0].content);
    w.weixin(2, "me", "c", json!([{ "type": 5, "video_item": {} }]));
    assert!(w.heard(2).await[1].contains("还看不了"));
}
