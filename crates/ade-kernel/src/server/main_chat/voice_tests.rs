//! The browser, the kernel, and all three DeepSeek endpoints use real sockets on loopback.
use super::{
    runs,
    tests::{fixture, Fixture},
    *,
};
use axum::{
    body::{Body, Bytes},
    extract::ws::{Message, WebSocketUpgrade},
    http::HeaderMap,
    routing::{get, post},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::Notify,
    time::timeout,
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, Message as Frame},
    MaybeTlsStream, WebSocketStream,
};

const KEY: &str = "sk-voice-never-return";
const CHAT: &str = "bot:bot-a";
const LIMIT: Duration = Duration::from_secs(8);
type Page = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Default)]
struct Service {
    requests: Mutex<Vec<Value>>,
    model_closed: Notify,
    tts_connected: Notify,
    tts_closed: Notify,
    voices: Mutex<Vec<String>>,
}

fn authorized(headers: &HeaderMap) {
    assert!(headers.get("authorization").is_some_and(|v| v == format!("Bearer {KEY}").as_str()));
}

async fn asr(headers: HeaderMap, body: Bytes) -> Response {
    authorized(&headers);
    assert!(headers["content-type"].to_str().unwrap().starts_with("multipart/form-data; boundary="));
    assert!(String::from_utf8_lossy(&body).contains("name=\"file\""));
    let at = body.windows(4).position(|x| x == b"RIFF").unwrap();
    let words = match body[at + 44] {
        1 => "你好",
        2 => "查一下文件",
        3 => "讲故事",
        4 => "可以",
        5 => return (StatusCode::PAYMENT_REQUIRED, KEY).into_response(),
        6 => return (StatusCode::TOO_MANY_REQUESTS, KEY).into_response(),
        7 => KEY,
        8 => "回显",
        10 => "不聊了，拜拜",
        11 => "查完告诉我，我先去忙了",
        9 => "帮我给小林发邮件，说旧文件可以删除了",
        _ => panic!(),
    };
    Json(json!({"text":words})).into_response()
}

struct Closed(Arc<Service>);
impl Drop for Closed {
    fn drop(&mut self) {
        self.0.model_closed.notify_one();
    }
}

async fn model(State(s): State<Arc<Service>>, headers: HeaderMap, Json(req): Json<Value>) -> Response {
    authorized(&headers);
    let last = req["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().to_owned();
    let report = req["tools"].is_null();
    s.requests.lock().await.push(req);
    let parts = match last.as_str() {
        "查一下文件" | "可以" | "帮我给小林发邮件，说旧文件可以删除了" => vec![
            json!({"tool_calls":[{"index":0,"function":{"name":"hand_to_bot","arguments":"{\"text\":"}}]}),
            json!({"tool_calls":[{"index":0,"function":{"arguments":"\"模型改写\"}"}}]}),
        ],
        "查完告诉我，我先去忙了" => vec![
            json!({"tool_calls":[{"index":0,"function":{"name":"hand_to_bot","arguments":"{\"text\":\"x\"}"}}]}),
            json!({"tool_calls":[{"index":1,"function":{"name":"hang_up","arguments":"{}"}}]}),
        ],
        "讲故事" => {
            // A serial dial after the first word would deadlock this turn.
            s.tts_connected.notified().await;
            vec![json!({"content":"从前有座山"})]
        }
        "回显" => vec![json!({"content":&KEY[..6]}), json!({"content":&KEY[6..]})],
        _ if report => vec![json!({"content":"查到了。"})],
        _ => vec![json!({"content":"你"}), json!({"content":"好！"})],
    };
    let stream = async_stream::stream! {
        let _closed = Closed(s);
        for part in parts {
            let data = format!("data: {}\r\n\r\n", json!({"choices":[{"delta":part}]}));
            let mid = data.find('你').map_or(6, |i| i+1);
            yield Ok::<_,std::io::Error>(Bytes::copy_from_slice(&data.as_bytes()[..mid]));
            yield Ok(Bytes::copy_from_slice(&data.as_bytes()[mid..]));
        }
        if last == "讲故事" { std::future::pending::<()>().await; }
        yield Ok(Bytes::from_static(b"data: [DONE]\n\n"));
    };
    Body::from_stream(stream).into_response()
}

async fn synth(
    State(s): State<Arc<Service>>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    ws: WebSocketUpgrade,
) -> Response {
    if headers["authorization"] == "Bearer split-echo" {
        return ws.on_upgrade(|mut socket| async move {
            let _ = socket.recv().await;
            let _ = socket.recv().await;
            for bytes in [b"split-".as_slice(), b"echo"] {
                socket.send(Message::Binary(Bytes::from_static(bytes))).await.unwrap();
            }
            socket.send(Message::text(r#"{"event":"finish","code":"success"}"#)).await.unwrap();
        });
    }
    if headers["authorization"] == "Bearer rejected" {
        return (StatusCode::UNAUTHORIZED, KEY).into_response();
    }
    authorized(&headers);
    let voice = match uri.query() {
        Some("voice_id=stella&format=pcm") => "stella",
        Some("voice_id=tide&format=pcm") => "tide",
        _ => panic!("unexpected voice"),
    };
    s.voices.lock().await.push(voice.into());
    ws.on_upgrade(move |mut socket| async move {
        s.tts_connected.notify_one();
        while let Some(Ok(Message::Text(raw))) = socket.recv().await {
            let v: Value = serde_json::from_str(&raw).unwrap();
            if v["event"] == "finish_text" {
                let end = json!({"event":"finish","code":"success","message":KEY});
                let _ = socket.send(Message::Text(end.to_string().into())).await;
                return;
            }
            assert_eq!(v["event"], "text");
            let size = if v["text"] == "从前有座山" { 96000 } else { 480 };
            let _ = socket.send(Message::Binary(vec![1; size].into())).await;
        }
        s.tts_closed.notify_one();
    })
}

async fn serve(listener: TcpListener, router: Router) {
    axum::serve(listener, router).await.unwrap();
}

async fn setup() -> (Fixture, Arc<Service>, String) {
    let page = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = page.local_addr().unwrap();
    let f = fixture().await;
    let s = Arc::new(Service::default());
    let app = Router::new()
        .route("/v1/tools/asr", post(asr))
        .route("/chat/completions", post(model))
        .route("/v1/tools/tts", get(synth))
        .with_state(s.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    {
        let mut settings = f.pool.settings.write().await;
        settings.api_providers.deepseek.api_key = KEY.into();
        settings.api_providers.deepseek.base_url = format!("http://{}", listener.local_addr().unwrap());
        settings.bots[0].persona_prompt = "说话亲切".into();
    }
    tokio::spawn(serve(listener, app));
    tokio::spawn(serve(page, crate::multi_repo::build_pool_router(f.pool.clone())));
    (f, s, format!("ws://{addr}/api/v1/voice/call?bot=bot-a"))
}

async fn read(page: &mut Page) -> Value {
    let frame = timeout(LIMIT, page.next()).await.unwrap().unwrap().unwrap();
    assert!(!frame.clone().into_data().windows(KEY.len()).any(|w| w == KEY.as_bytes()));
    match frame {
        Frame::Binary(pcm) => json!({"type":"audio","bytes":pcm.len()}),
        Frame::Text(text) => serde_json::from_str(&text).unwrap(),
        Frame::Close(_) => json!({"type":"close"}),
        _ => panic!(),
    }
}

fn handshake(url: &str) -> axum::http::Request<()> {
    // The fixture and its internal project routers share a fixed Host, even on a random listener.
    let mut req = url.into_client_request().unwrap();
    let port = crate::server::tests::TEST_PORT;
    req.headers_mut().insert("host", format!("127.0.0.1:{port}").parse().unwrap());
    req
}

async fn connect(url: &str) -> Page {
    let mut page = connect_async(handshake(url)).await.unwrap().0;
    assert_eq!(read(&mut page).await["state"], "listening");
    page
}

fn wav(n: usize, sample: u8) -> Frame {
    let mut b = b"RIFF....WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data....".to_vec();
    b[4..8].copy_from_slice(&(36 + n as u32).to_le_bytes());
    b[40..44].copy_from_slice(&(n as u32).to_le_bytes());
    b.resize(n + 44, sample);
    Frame::Binary(b.into())
}

async fn say(page: &mut Page, n: u8) {
    page.send(wav(3200, n)).await.unwrap();
    assert_eq!(read(page).await["state"], "thinking");
}

async fn spoken(page: &mut Page) -> String {
    let mut words = String::new();
    let mut audio = false;
    loop {
        let msg = read(page).await;
        match msg["type"].as_str().unwrap() {
            "subtitle" if msg["role"] == "bot" => words.push_str(msg["text"].as_str().unwrap()),
            "audio" => audio = msg["bytes"].as_u64().unwrap() > 0,
            "state" if msg["state"] == "listening" => {
                assert!(audio);
                return words;
            }
            "state" | "subtitle" => {}
            _ => panic!("{msg}"),
        }
    }
}

#[tokio::test]
async fn answers_once_with_recent_context_and_no_bot_turn() {
    let (f, s, url) = setup().await;
    for i in 1..=18 {
        calls::record(&f.pool, CHAT, ChatRole::User, &format!("内容{i}")).await.unwrap();
    }
    let mut page = connect(&url).await;
    say(&mut page, 1).await;
    assert_eq!(read(&mut page).await["text"], "你好");
    assert_eq!(spoken(&mut page).await, "你好！");
    f.idle(CHAT).await;
    let all = f.messages(CHAT).await;
    assert_eq!(all.len(), 20);
    assert_eq!(all[19].content, "你好！");
    let requests = s.requests.lock().await;
    assert_eq!(requests.len(), 1);
    let req = &requests[0];
    assert_eq!(req["model"], "deepseek-flash");
    assert_eq!(req["thinking"]["type"], "disabled");
    assert_eq!(req["stream"], true);
    assert_eq!(req["tools"].as_array().unwrap().len(), 2);
    let messages = req["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 18);
    assert_eq!(messages[1]["content"], "内容3");
    assert!(messages[0]["content"].as_str().unwrap().contains("说话亲切"));
    assert!(!req.to_string().contains(KEY));
}

#[tokio::test]
async fn interrupt_drops_both_streams_and_keeps_only_the_played_prefix() {
    let (f, s, url) = setup().await;
    let mut page = connect(&url).await;
    say(&mut page, 3).await;
    assert_eq!(read(&mut page).await["role"], "user");
    assert_eq!(read(&mut page).await["text"], "从前有座山");
    assert_eq!(read(&mut page).await["state"], "speaking");
    assert_eq!(read(&mut page).await["bytes"], 96000);
    page.send(Frame::text(r#"{"type":"interrupt","played_ms":800}"#)).await.unwrap();
    assert_eq!(read(&mut page).await["state"], "listening");
    timeout(LIMIT, s.tts_closed.notified()).await.unwrap();
    timeout(LIMIT, s.model_closed.notified()).await.unwrap();
    let all = f.messages(CHAT).await;
    assert_eq!(all[1].content, "从前");
    say(&mut page, 1).await;
    assert_eq!(spoken(&mut page).await, "你好！");
}

#[tokio::test]
async fn hands_original_words_to_chat_and_reads_the_reply_without_more_tools() {
    let (f, s, url) = setup().await;
    let mut page = connect(&url).await;
    say(&mut page, 2).await;
    assert_eq!(spoken(&mut page).await, "我去办");
    assert_eq!(spoken(&mut page).await, "查到了。");
    f.idle(CHAT).await;
    let all = f.messages(CHAT).await;
    assert_eq!(all.iter().filter(|m| m.role == ChatRole::User).count(), 1);
    assert!(all.iter().any(|m| m.content.contains("[mock]") && m.content.contains("查一下文件")));
    assert!(!all.iter().any(|m| m.content.contains("模型改写")));
    let requests = s.requests.lock().await;
    assert_eq!(requests.len(), 2);
    assert!(requests[1]["tools"].is_null());
    assert!(requests[1].to_string().contains("[mock]"));
}

#[tokio::test]
async fn hang_up_leaves_the_handoff_and_project_running() {
    let (f, _, url) = setup().await;
    let mut page = connect(&url).await;
    say(&mut page, 2).await;
    assert_eq!(read(&mut page).await["role"], "user");
    assert_eq!(read(&mut page).await["text"], "我去办");
    f.tools(TrustLevel::InternalDerived)
        .call("start_task", json!({"title":"查文件","prompt":"查一下文件","project":"shop/app"}))
        .await
        .unwrap();
    page.send(Frame::text("hang_up")).await.unwrap();
    while read(&mut page).await["type"] != "close" {}
    let watcher = tokio::spawn(runs::watch(f.pool.clone()));
    timeout(Duration::from_secs(30), async {
        while !f.messages(CHAT).await.iter().any(|m| m.runs.contains(&1)) {
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .unwrap();
    watcher.abort();
    f.idle(CHAT).await;
    assert_eq!(f.run_view(1).await["status"], "done");
    assert!(f.messages(CHAT).await.iter().any(|m| m.content.contains("[mock]") && m.content.contains("查一下文件")));
}

async fn ask(a: &Fixture, tool: &str, args: Value) {
    use crate::server::tests::{register_bridge, seed_work_item, tool_ok};
    let repo = a.projects[0].to_string_lossy().into_owned();
    let entry = a.pool.get_mounted(&repo).await.unwrap();
    let state = &entry.state;
    let (item, attempts) = seed_work_item(state, 1).await;
    let (_, folder) = state.kernel.lock().await.start_attempt(attempts[0], now_ms()).unwrap();
    if tool == "complete_turn" {
        std::fs::write(folder.join("change.txt"), "proposal").unwrap();
        let recipe = VerificationRecipe::new("git", vec!["hash-object".into(), "change.txt".into()], LIMIT, None);
        state.kernel.lock().await.set_work_item_recipe(ade_proto::WorkItemId(item), recipe).unwrap();
    }
    let meta = serde_json::from_value(json!({
        "attempt_id": attempts[0].0, "work_item_id": item, "title": "Set it up", "prompt": "Do it.", "driver": "mock",
        "sandbox_tier": "native", "workspace_path": folder, "turns_used": 1, "started_at_ms": now_ms(), "elapsed_ms": 0,
        "verify_args": [],
    }));
    state.attempt_meta.write().await.insert(attempts[0].0, meta.unwrap());
    let run: runs::TaskRun = serde_json::from_value(json!({
        "id": 1, "channel_id": "bot:bot-a", "bot_id": "bot-a", "lead_bot_id": "bot-a", "repo_path": repo,
        "project": "app", "title": "Set it up", "work_item_id": item, "attempt_id": attempts[0].0, "created_at_ms": now_ms(),
    }))
    .unwrap();
    a.pool.main_chats.data.lock().await.index.runs.insert(1, run);
    let (token, _guard) = register_bridge(state, attempts[0], None).await;
    tool_ok(state, &token, tool, args).await;
    let said = crate::server::outcome::take_declared_outcome(state, attempts[0], crate::server::TurnId(1)).unwrap();
    let mut k = state.kernel.lock().await;
    k.resolve_turn_outcome(attempts[0], crate::server::TurnId(1), Some(said), now_ms()).unwrap();
}

#[tokio::test]
async fn oral_yes_goes_to_the_bot_for_an_ordinary_question() {
    let (a, s, url) = setup().await;
    ask(
        &a,
        "ask_human",
        json!({"question":"用蓝色可以吗？","options":[{"id":"a","label":"蓝色"},{"id":"b","label":"绿色"}]}),
    )
    .await;
    let mut page = connect(&url).await;
    say(&mut page, 4).await;
    assert_eq!(spoken(&mut page).await, "我去办");
    assert_eq!(spoken(&mut page).await, "查到了。");
    let requests = s.requests.lock().await;
    assert!(requests[0]["messages"][0]["content"].as_str().unwrap().contains("用蓝色可以吗"));
    assert!(a.messages(CHAT).await.iter().any(|m| m.content.contains("[mock]") && m.content.contains("可以")));
}

#[tokio::test]
async fn the_bot_hangs_up_after_a_goodbye() {
    for (words, last) in [(10, "你好！"), (11, "我去办")] {
        let (a, _s, url) = setup().await;
        let mut page = connect(&url).await;
        say(&mut page, words).await;
        let mut said = String::new();
        loop {
            let msg = read(&mut page).await;
            match msg["type"].as_str().unwrap() {
                "ended" => break,
                "subtitle" if msg["role"] == "bot" => said.push_str(msg["text"].as_str().unwrap()),
                "state" => assert_ne!(msg["state"], "listening", "it waits for more words"),
                _ => {}
            }
        }
        assert_eq!(said, last);
        assert_eq!(read(&mut page).await["type"], "close");
        // What was asked for in the same breath still reaches the Bot.
        let handed = timeout(LIMIT, async {
            while !a.messages(CHAT).await.iter().any(|m| m.content.contains("[mock]")) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        if words == 11 {
            handed.await.unwrap();
        }
    }
}

#[tokio::test]
async fn a_wish_with_a_grave_word_reaches_the_bot() {
    let (a, _s, url) = setup().await;
    let mut page = connect(&url).await;
    say(&mut page, 9).await;
    assert_eq!(spoken(&mut page).await, "我去办");
    assert!(a.messages(CHAT).await.iter().any(|m| m.content.contains("发邮件")));
}

#[tokio::test]
async fn oral_yes_cannot_approve_a_real_pending_command() {
    let (a, s, url) = setup().await;
    ask(&a, "request_host_command", json!({"command":"echo hi","reason":"It needs a tool."})).await;
    let mut page = connect(&url).await;
    let card = read(&mut page).await;
    assert_eq!(card["type"], "approval");
    assert_eq!(card["request"]["kind"], "command");
    assert_eq!(card["request"]["run"], 1);
    assert_eq!(spoken(&mut page).await, "有个操作要你点一下");
    say(&mut page, 4).await;
    assert_eq!(read(&mut page).await["text"], "可以");
    assert_eq!(spoken(&mut page).await, "我把它放到屏幕上了，你点一下");
    assert!(s.requests.lock().await.is_empty());
    assert_eq!(devices::phone::question(&a.pool, 1).await.unwrap()["host_command"], "echo hi");
    assert_eq!(a.messages(CHAT).await.len(), 3);
    page.send(Frame::text("hang_up")).await.unwrap();
    assert_eq!(read(&mut page).await["type"], "close");
    assert_eq!(devices::phone::question(&a.pool, 1).await.unwrap()["host_command"], "echo hi");
}

#[tokio::test]
async fn a_card_during_speech_does_not_cut_the_stream() {
    let (a, s, url) = setup().await;
    let mut page = connect(&url).await;
    say(&mut page, 3).await;
    while read(&mut page).await["type"] != "audio" {}
    ask(&a, "request_host_command", json!({"command":"echo hi","reason":"Check the shell."})).await;
    assert_eq!(read(&mut page).await["type"], "approval");
    assert!(timeout(Duration::from_millis(100), s.tts_closed.notified()).await.is_err());
    page.send(Frame::text("interrupt")).await.unwrap();
    assert_eq!(read(&mut page).await["state"], "listening");
    assert_eq!(spoken(&mut page).await, "有个操作要你点一下");
}

#[tokio::test]
async fn decisions_use_existing_question_api_and_call_continues() {
    for (option, words) in [("approve", "命令已批准。"), ("deny", "好，这条命令不执行。")] {
        let (a, s, url) = setup().await;
        let mut page = connect(&url).await;
        ask(&a, "request_host_command", json!({"command":"echo hi","reason":"Check the shell."})).await;
        let card = read(&mut page).await;
        assert_eq!(card["type"], "approval");
        let r = &card["request"];
        assert_eq!(r["kind"], "command");
        assert_eq!(spoken(&mut page).await, "有个操作要你点一下");
        let repo = a.pool.get_mounted(&a.projects[0].to_string_lossy()).await.unwrap();
        let body = json!({"kind":"AnswerQuestion","attempt_id":r["attempt"],"ask_id":r["ask"],"choice":{"Option":option}});
        a.pool.command(&repo, &body).await.unwrap();
        assert_eq!(read(&mut page).await, json!({"type":"approval","request":null}));
        assert_eq!(spoken(&mut page).await, words);
        assert!(devices::phone::question(&a.pool, 1).await.is_none());
        say(&mut page, 1).await;
        assert_eq!(spoken(&mut page).await, "你好！");
        assert!(s.requests.lock().await.last().unwrap()["messages"][0]["content"].as_str().unwrap().contains(words));
    }
}

#[tokio::test]
async fn drafts_queue_by_bot_and_hang_up_preserves_the_rest() {
    let (a, _, url) = setup().await;
    let file = a.pool.settings_path.with_file_name("mail-drafts.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let draft = |id, bot| json!({"id":id, "version":1, "mailbox":"work", "bot_id":bot, "state":"waiting",
        "from":"a@example.test","to":["b@example.test"],"cc":[],"subject":"Hi","body":KEY,"files":[]});
    let book = json!({"last":3,"drafts":[draft(1,"bot-b"),draft(2,"bot-a"),draft(3,"bot-a")]});
    std::fs::write(file, book.to_string()).unwrap();
    let mut page = connect(&url).await;
    let card = |id| json!({"type":"approval","request":{"kind":"mail","draft":id,"version":1}});
    assert_eq!(read(&mut page).await, card(2));
    assert_eq!(spoken(&mut page).await, "有个操作要你点一下");
    say(&mut page, 1).await;
    assert_eq!(spoken(&mut page).await, "你好！");
    assert_eq!(a.call("DELETE", "/api/v1/mail-drafts/2", Value::Null).await.0, StatusCode::OK);
    assert_eq!(read(&mut page).await, card(3));
    assert_eq!(spoken(&mut page).await, "好，这封邮件不发了。");
    assert_eq!(spoken(&mut page).await, "有个操作要你点一下");
    page.send(Frame::text("hang_up")).await.unwrap();
    assert_eq!(read(&mut page).await["type"], "close");
    let mut again = connect(&url).await;
    assert_eq!(read(&mut again).await, card(3));
    assert_eq!(spoken(&mut again).await, "有个操作要你点一下");
    // No mailbox in this fixture. Accepting a send request does not imply delivery.
    let send = json!({"version":1,"to":["b@example.test"],"subject":"Hi","body":"Test"});
    assert_eq!(a.call("POST", "/api/v1/mail-drafts/3/send", send).await.0, StatusCode::OK);
    assert_eq!(read(&mut again).await, json!({"type":"approval","request":null}));
    assert_eq!(spoken(&mut again).await, "邮件发送没能确认，请到聊天里查看。");
}

#[tokio::test]
async fn refusing_a_merge_keeps_the_revision_for_the_task_page() {
    let (a, _, url) = setup().await;
    ask(&a, "complete_turn", json!({"kind":"code_candidate"})).await;
    let mut page = connect(&url).await;
    let card = read(&mut page).await;
    assert_eq!(card["request"]["kind"], "merge");
    assert!(card["request"]["revision"].is_u64());
    assert_eq!(spoken(&mut page).await, "有个操作要你点一下");
    let dismiss = json!({"type":"dismiss_merge","request":card["request"]});
    page.send(Frame::text(dismiss.to_string())).await.unwrap();
    assert_eq!(read(&mut page).await, json!({"type":"approval","request":null}));
    assert_eq!(spoken(&mut page).await, "好，这次不合入，改动还在任务里。");
    let mut again = connect(&url).await;
    assert_eq!(read(&mut again).await, card);
    assert_eq!(spoken(&mut again).await, "有个操作要你点一下");
    let repo = a.pool.get_mounted(&a.projects[0].to_string_lossy()).await.unwrap();
    let uri = format!("/api/v1/arbiter/attempts/{}/verify-merge", card["request"]["attempt"]);
    let body = json!({"expected_revision":card["request"]["revision"]});
    let result = a.pool.ask_repo(&repo, axum::http::Method::POST, &uri, &body).await.unwrap();
    assert_eq!(result["outcome"], "Passed", "{result}");
    assert_eq!(read(&mut again).await, json!({"type":"approval","request":null}));
    assert_eq!(spoken(&mut again).await, "改动已合入。");
}

#[tokio::test]
async fn checks_origin_audio_and_safe_errors() {
    let (f, _, url) = setup().await;
    let mut request = handshake(&url);
    request.headers_mut().insert("origin", "https://elsewhere.invalid".parse().unwrap());
    assert!(connect_async(request).await.is_err());
    let mut page = connect(&url).await;
    for bad in [wav(0, 1), wav(3, 1), wav(120 * 32000 + 2, 1), Frame::binary(vec![1, 2])] {
        page.send(bad).await.unwrap();
        assert_eq!(read(&mut page).await["code"], "invalid_wav");
    }
    for (n, code) in [(5, "insufficient_balance"), (6, "rate_limited"), (7, "service_error"), (8, "service_error")] {
        say(&mut page, n).await;
        if n == 8 {
            assert_eq!(read(&mut page).await["role"], "user");
        }
        assert_eq!(read(&mut page).await["code"], code);
        assert_eq!(read(&mut page).await["state"], "listening");
    }
    f.pool.settings.write().await.api_providers.deepseek.api_key.clear();
    let mut missing = connect_async(handshake(&url)).await.unwrap().0;
    assert_eq!(read(&mut missing).await["code"], "missing_key");
    {
        let mut cfg = f.pool.settings.write().await;
        cfg.api_providers.deepseek.api_key = KEY.into();
        cfg.api_providers.deepseek.base_url = "http://127.0.0.1:0".into();
    }
    let mut offline = connect(&url).await;
    say(&mut offline, 1).await;
    assert_eq!(read(&mut offline).await["code"], "network");
    assert!(f.messages(CHAT).await.iter().all(|m| !m.content.contains(KEY)));
}

#[tokio::test]
async fn settings_share_the_model_key_and_never_return_it() {
    let f = fixture().await;
    let uri = "/api/v1/arbiter/settings";
    let (status, original) = f.call("GET", uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(original["settings"]["call_provider"], "deepseek");
    assert_eq!(original["settings"]["call_voice"], "stella");
    let vendors = original["api_provider_status"].as_object().unwrap();
    assert_eq!(vendors.values().filter(|v| v["call_voices"].is_array()).count(), 1);
    assert_eq!(vendors["deepseek"]["call_voices"], json!(["stella", "tide", "microsoft_female", "microsoft_male"]));

    let mut draft = original["settings"].clone();
    draft["api_providers"]["deepseek"]["api_key"] = json!(KEY);
    for voice in ["tide", "microsoft_male"] {
        draft["call_voice"] = json!(voice);
        let (status, saved) = f.call("PUT", uri, draft).await;
        assert_eq!(status, StatusCode::OK);
        assert!(!saved.to_string().contains(KEY));
        assert_eq!(saved["api_provider_status"]["deepseek"]["configured"], true);
        draft = saved["settings"].clone();
        assert_eq!(draft["api_providers"]["deepseek"]["api_key"], "");
        let disk = crate::settings::load_settings(&f.pool.settings_path);
        assert!(disk.api_providers.deepseek.api_key == KEY);
        assert_eq!(json!(disk.call_voice), voice);
        assert_eq!(json!(disk.reading_voice), "default");
    }
    for path in [uri, "/api/v1/query/settings"] {
        let (status, data) = f.call("GET", path, Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert!(!data.to_string().contains(KEY));
        assert_eq!(data["settings"]["call_voice"], "microsoft_male");
        assert_eq!(data["api_provider_status"]["deepseek"]["key_hint"], if path == uri { "sk-v•••turn" } else { "" });
    }
    assert_eq!(draft["call_recognition"], "auto");
    for choice in ["local", "cloud"] {
        draft["call_recognition"] = json!(choice);
        assert_eq!(f.call("PUT", uri, draft.clone()).await.0, StatusCode::OK);
        assert_eq!(json!(crate::settings::load_settings(&f.pool.settings_path).call_recognition), choice);
    }
    for field in ["call_voice", "call_provider", "call_recognition"] {
        let mut invalid = draft.clone();
        invalid[field] = json!("unsupported");
        assert_eq!(f.call("PUT", uri, invalid).await.0, StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn preview_uses_draft_or_saved_key_and_calls_follow_the_saved_voice() {
    let (f, service, url) = setup().await;
    let endpoint = url.replace("ws://", "http://").replace("call?bot=bot-a", "test");
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let request = |token: &str, key: &str| {
        client
            .post(&endpoint)
            .header("host", format!("127.0.0.1:{}", crate::server::tests::TEST_PORT))
            .header("x-ade-arbiter-token", token)
            .json(&json!({"voice":"tide","chinese":true,"api_key":key}))
    };
    let token = "token-0123456789";
    assert_eq!(request("", "").send().await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let failure = request(token, "rejected").send().await.unwrap();
    assert_eq!(failure.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(failure.text().await.unwrap(), "invalid_key");
    let echo = request(token, "split-echo").send().await.unwrap();
    assert_eq!(echo.text().await.unwrap(), "service_error");
    for key in ["", KEY] {
        let result = request(token, key).send().await.unwrap();
        assert_eq!(result.headers()["content-type"], "audio/wav");
        let wav = result.bytes().await.unwrap();
        assert!(wav.starts_with(b"RIFF") && wav.len() == 44 + 480);
        assert_eq!(&wav[24..28], &24000u32.to_le_bytes());
        assert!(!wav.windows(KEY.len()).any(|s| s == KEY.as_bytes()));
        f.pool.settings.write().await.api_providers.deepseek.api_key.clear();
    }
    let mut cfg = f.pool.settings.write().await;
    assert!(cfg.api_providers.deepseek.api_key.is_empty());
    assert_eq!(json!(cfg.call_voice), "stella");
    cfg.api_providers.deepseek.api_key = KEY.into();
    cfg.call_voice = crate::settings::CallVoice::Tide;
    drop(cfg);
    let mut page = connect(&url).await;
    say(&mut page, 1).await;
    assert_eq!(spoken(&mut page).await, "你好！");
    assert_eq!(*service.voices.lock().await, ["tide"; 3]);
}

#[tokio::test]
async fn missing_local_model_does_not_send_audio_to_deepseek() {
    let (f, _service, url) = setup().await;
    f.pool.settings.write().await.call_recognition = crate::settings::CallRecognition::Local;
    let mut page = connect(&url).await;
    say(&mut page, 1).await;
    assert_eq!(read(&mut page).await["code"], "local_unavailable");
}

#[tokio::test]
async fn downloaded_model_transcribes_offline_and_becomes_the_call_default() {
    let Some(dir) = std::env::var_os("TOMO_VOICE_TEST_DIR").map(PathBuf::from) else { return };
    if !dir.join("model.int8.onnx").is_file() || !dir.join("test_wavs/zh.wav").is_file() { return; }
    let (f, _service, url) = setup().await;
    let dest = f.pool.settings_path.with_file_name("sensevoice-small-int8-2024-07-17");
    std::fs::create_dir(&dest).unwrap();
    for name in ["model.int8.onnx", "tokens.txt"] {
        std::fs::copy(dir.join(name), dest.join(name)).unwrap();
    }
    let wav = std::fs::read(dir.join("test_wavs/zh.wav")).unwrap();
    let endpoint = url.replace("ws://", "http://").replace("call?bot=bot-a", "transcribe");
    let response = reqwest::Client::builder().no_proxy().build().unwrap().post(endpoint)
        .header("host", format!("127.0.0.1:{}", crate::server::tests::TEST_PORT))
        .header("x-ade-arbiter-token", f.pool.session_token.as_str())
        .body(wav.clone()).send().await.unwrap();
    let heard: Value = response.error_for_status().unwrap().json().await.unwrap();
    assert!(heard["text"].as_str().unwrap().contains("早上"));
    let mut page = connect(&url).await;
    page.send(Frame::binary(wav)).await.unwrap();
    assert_eq!(read(&mut page).await["state"], "thinking");
    assert_eq!(read(&mut page).await["text"], heard["text"]);
    assert_eq!(spoken(&mut page).await, "你好！");
}
