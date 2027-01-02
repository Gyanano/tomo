use super::super::runs;
use super::super::tests::{fixture, Fixture};
use super::*;
use axum::body::Body;

async fn ask(fx: &Fixture, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{}", fx.pool.bound_port))
        .header("x-ade-arbiter-token", fx.pool.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let app = crate::multi_repo::build_pool_router(fx.pool.clone());
    let answer = tower::ServiceExt::oneshot(app, req).await.unwrap();
    let status = answer.status();
    let raw = axum::body::to_bytes(answer.into_body(), 1 << 24).await.unwrap();
    let words = || json!(String::from_utf8_lossy(&raw));
    (status, serde_json::from_slice(&raw).unwrap_or_else(|_| words()))
}

async fn until<F: std::future::Future<Output = bool>>(what: &str, look: impl Fn() -> F) {
    // A refused connection takes Windows two seconds, and a busy computer is slow as well.
    for _ in 0..1200 {
        if look().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never happened: {what}");
}

/// Two devices that run, not yet paired.
async fn two() -> (Fixture, Fixture) {
    // All of it stays on this computer.
    std::env::set_var("TOMO_DEVICE_ADDRESSES", "");
    let (a, b) = (fixture().await, fixture().await);
    for (fx, name) in [(&a, "Mac"), (&b, "Windows")] {
        tokio::spawn(run(fx.pool.clone()));
        let (status, _) = ask(fx, "PUT", "/api/v1/devices", json!({ "on": true, "name": name })).await;
        assert_eq!(status, StatusCode::OK);
        until("a port", || async { lock(&fx.pool.main_chats.devices.book).port > 0 }).await;
    }
    (a, b)
}

fn port(fx: &Fixture) -> u16 {
    lock(&fx.pool.main_chats.devices.book).port
}

/// Code of `fx` that leads to this computer.
fn code(fx: &Fixture) -> String {
    let devices = &fx.pool.main_chats.devices;
    let secret = random_hex(16).unwrap();
    *lock(&devices.code) = Some(Code { secret: secret.clone(), kind: DeviceKind::Computer, until_ms: now_ms() + 60_000 });
    let print = devices.identity().unwrap().print();
    let addresses = vec!["127.0.0.1:1".to_string(), format!("127.0.0.1:{}", port(fx))];
    Invitation { print, secret, addresses }.write().unwrap()
}

/// Lets a device know where the other one is, as its network cards would.
fn at_home(fx: &Fixture, other: &str, port: u16) {
    fx.pool.main_chats.devices.change(|book| {
        book.devices.get_mut(other).unwrap().card.addresses = vec![format!("127.0.0.1:{port}")];
    });
}

fn state_of_link(fx: &Fixture, id: &str) -> LinkState {
    fx.pool.main_chats.devices.condition(id).state
}

#[tokio::test(flavor = "multi_thread")]
async fn paired_devices_chat_with_the_bots_of_each_other() {
    let (a, b) = two().await;
    let code = code(&a);
    let (status, words) = ask(&b, "POST", "/api/v1/devices/join", json!({ "code": code })).await;
    assert_eq!(status, StatusCode::OK, "{words}");
    // The code works once.
    let (status, words) = ask(&b, "POST", "/api/v1/devices/join", json!({ "code": code })).await;
    assert_eq!((status, words.as_str()), (StatusCode::BAD_REQUEST, Some("code_invalid")));
    let a_id = id_of(&a.pool.main_chats.devices.identity().unwrap().print());
    let b_id = id_of(&b.pool.main_chats.devices.identity().unwrap().print());
    at_home(&b, &a_id, port(&a));
    until("the link", || async { state_of_link(&b, &a_id) == LinkState::Online }).await;

    let bot = a.pool.settings.read().await.bots[0].id.clone();
    let far = format!("bot:{bot}@{a_id}");
    let to = format!("/api/v1/chat/channels/{far}/messages");
    let (status, words) = ask(&b, "POST", &to, json!({ "content": "hello from far" })).await;
    assert_eq!(status, StatusCode::OK, "{words}");
    until("the answer", || async {
        let (_, state) = ask(&b, "GET", "/api/v1/chat/state", json!({})).await;
        state["messages"][&far].as_array().is_some_and(|m| m.len() == 2)
    })
    .await;
    let (_, there) = ask(&a, "GET", "/api/v1/chat/state", json!({})).await;
    let mine = &there["messages"][format!("bot:{bot}")][0];
    assert_eq!(mine["content"], "hello from far");
    assert_eq!((&mine["device"]["id"], &mine["device"]["name"]), (&json!(b_id), &json!("Windows")));
    let (_, here) = ask(&b, "GET", "/api/v1/chat/state", json!({})).await;
    assert_eq!(here["messages"][&far][1]["bot_id"], format!("{bot}@{a_id}"));
    // The chat lives there only.
    assert!(here["messages"][format!("bot:{bot}")].is_null());
    let (_, list) = ask(&b, "GET", "/api/v1/devices", json!({})).await;
    assert_eq!(list["devices"][0]["name"], "Mac");
    assert_eq!(list["devices"][0]["bots"][0]["id"], format!("{bot}@{a_id}"));

    // Switched off is not unpaired.
    ask(&a, "PUT", "/api/v1/devices", json!({ "on": false })).await;
    until("being off", || async { state_of_link(&b, &a_id) == LinkState::Offline }).await;
    ask(&a, "PUT", "/api/v1/devices", json!({ "on": true })).await;
    until("being back", || async {
        // Another test may have taken the port meanwhile.
        at_home(&b, &a_id, port(&a));
        state_of_link(&b, &a_id) == LinkState::Online
    })
    .await;

    // A device that was unpaired gets nothing more, and the other side learns of it.
    let (status, _) = ask(&a, "DELETE", &format!("/api/v1/devices/{b_id}"), json!({})).await;
    assert_eq!(status, StatusCode::OK);
    until("the end", || async {
        state_of_link(&b, &a_id) == LinkState::Unpaired || b.pool.main_chats.devices.device(&a_id).is_none()
    })
    .await;
    let (status, _) = ask(&b, "POST", &to, json!({ "content": "still there?" })).await;
    assert_ne!(status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_and_impostors_get_nothing() {
    let (a, b) = two().await;
    let at = format!("https://127.0.0.1:{}", port(&a));
    let a_print = a.pool.main_chats.devices.identity().unwrap().print();
    let client = |me: &tls::Identity, print: &str| {
        let config = tls::client(me, print).unwrap();
        reqwest::Client::builder().use_preconfigured_tls(config).no_proxy().build().unwrap()
    };
    let me = b.pool.main_chats.devices.identity().unwrap();
    // A stranger may connect, but is told nothing.
    let stranger = client(&me, &a_print);
    for path in ["/v1/hello", "/api/v1/chat/attachments/x.png", "/api/v1/devices", "/"] {
        let answer = stranger.get(format!("{at}{path}")).send().await.unwrap();
        assert_eq!(answer.status(), StatusCode::FORBIDDEN, "{path}");
    }
    let guess = json!({ "secret": "0".repeat(32), "card": Card::default() });
    let answer = stranger.post(format!("{at}/v1/pair")).json(&guess).send().await.unwrap();
    assert_eq!(answer.status(), StatusCode::FORBIDDEN);
    // Another device at the known address is not taken for the known one.
    let other = client(&me, &tls::Identity::new().unwrap().print());
    assert!(other.get(format!("{at}/v1/hello")).send().await.is_err());
    // Plain HTTP and callers without a certificate do not get through.
    assert!(reqwest::get(format!("http://127.0.0.1:{}/v1/hello", port(&a))).await.is_err());
    // Switched off, nothing listens.
    ask(&a, "PUT", "/api/v1/devices", json!({ "on": false })).await;
    until("the end of listening", || async {
        std::net::TcpStream::connect(("127.0.0.1", port(&a))).is_err()
    })
    .await;
}

#[test]
fn codes_and_channels_are_read() {
    let print = "a".repeat(64);
    let code = Invitation { print: print.clone(), secret: "s".into(), addresses: vec!["192.168.1.2:47611".into()] };
    let written = code.write().unwrap();
    let (first, second) = written.split_at(40);
    // Messengers may break a long line.
    assert_eq!(Invitation::read(&format!(" {first}\n{second} ")).unwrap().print, print);
    assert!(Invitation::read("tomo1.abc").is_none());
    assert_eq!(split_remote("bot:ann@0123"), Some(("bot:ann", "0123")));
    assert_eq!(split_remote("bot:ann"), None);
    assert_eq!(split_remote("group:a@b"), None);
    let ranks = ["192.168.1.2:1", "100.90.1.2:1", "8.8.8.8:1", "10.0.0.1"].map(link::rank);
    assert_eq!(ranks, [0, 1, 2, 0]);
}

/// Two devices that know each other, with tasks being watched.
async fn paired() -> (Fixture, Fixture, String) {
    let (a, b) = two().await;
    let (status, words) = ask(&a, "POST", "/api/v1/devices/join", json!({ "code": code(&b) })).await;
    assert_eq!(status, StatusCode::OK, "{words}");
    let b_id = id_of(&b.pool.main_chats.devices.identity().unwrap().print());
    at_home(&a, &b_id, port(&b));
    until("the link", || async { !a.pool.main_chats.devices.far_bots().is_empty() }).await;
    for fx in [&a, &b] {
        tokio::spawn(runs::watch(fx.pool.clone()));
    }
    (a, b, b_id)
}

async fn run_of(fx: &Fixture, id: u64) -> Value {
    let (_, state) = ask(fx, "GET", "/api/v1/chat/state", json!({})).await;
    let known = state["runs"][id.to_string()].clone();
    if !known.is_null() {
        return known;
    }
    let data = fx.pool.main_chats.data.lock().await;
    data.index.runs.get(&id).map(|r| serde_json::to_value(r.last_known_view()).unwrap()).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_goes_to_another_device_and_its_code_comes_home() {
    let (a, b, b_id) = paired().await;
    let tools = a.tools(TrustLevel::InternalDerived);
    let team = tools.call("list_team", json!({})).await.unwrap();
    assert_eq!(team["on_other_devices"][0]["device"], "Windows");
    let far = format!("bot-b@{b_id}");
    let wanted = json!({ "title": "Add a cart", "prompt": "Do it.", "project": "shop/app", "bot_id": far });
    let started = tools.call("start_task", wanted).await.unwrap();
    assert_eq!(started["device"], "Windows", "{started}");
    let head = |fx: &Fixture| crate::server::code::oid(&fx.projects[0], "HEAD").unwrap();
    let (before, theirs) = (head(&a), head(&b));
    until("the merged result", || async { run_of(&a, 1).await["status"] == "done" }).await;
    let run = run_of(&a, 1).await;
    assert_eq!((&run["merged"], &run["device"]), (&json!(true), &json!("Windows")), "{run}");
    assert_ne!(head(&a), before);
    assert!(crate::server::code::contains(&a.projects[0], &head(&a), &before));
    // What it changed can be looked at here, and so can what the Bot there said.
    let (status, result) = ask(&a, "GET", "/api/v1/results?run=1", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert!(!result["changed"].as_array().unwrap().is_empty() && !result["diff"].as_str().unwrap().is_empty(), "{result}");
    assert!(!result["words"].as_str().unwrap().is_empty(), "{result}");
    // A project of the same name there is another project and stays as it was.
    assert_eq!(head(&b), theirs);

    // The one who gave the task hears of the result, and the Bot there says nothing.
    until("the report", || async { a.messages("bot:bot-a").await.iter().any(|m| m.runs == [1]) }).await;
    assert!(b.messages("bot:bot-b").await.is_empty());
    let there = b.pool.main_chats.data.lock().await.index.runs.values().next().cloned().unwrap();
    assert_eq!(there.last_known_view().ordered_by.unwrap(), "Mac · Ann");

    // A page there that has the task open hears that it ended, although no message shows it.
    let (_, state) = ask(&b, "GET", "/api/v1/chat/state", json!({})).await;
    assert_eq!(state["runs"][there.id.to_string()]["status"], "done", "{}", state["runs"]);

    // More words go to the same task, and its new result comes home too.
    let second = head(&a);
    let more = json!({ "task": "t1", "message": "And a button." });
    tools.call("send_to_task", more).await.unwrap();
    until("the second result", || async { head(&a) != second }).await;
    until("being done again", || async { run_of(&a, 1).await["status"] == "done" }).await;
    assert_eq!(b.pool.main_chats.data.lock().await.index.runs.len(), 1);

    // The next task uses the same copy.
    let wanted = json!({ "title": "Second", "prompt": "Do it.", "project": "shop/app", "bot_id": far });
    tools.call("start_task", wanted).await.unwrap();
    until("the next one", || async { run_of(&a, 2).await["status"] == "done" }).await;
    // Both rounds of the first task are taken out here, and the second task stays.
    let (status, words) = ask(&a, "POST", "/api/v1/results/undo", json!({ "run": 1 })).await;
    assert_eq!(status, StatusCode::OK, "{words}");
    until("the undo", || async {
        let (_, result) = ask(&a, "GET", "/api/v1/results?run=1", json!({})).await;
        assert!(result["undo"]["why"].is_null(), "{result}");
        result["undo"]["undone"] == true
    })
    .await;
    let known = tools.call("read_task", json!({ "task": "t1" })).await.unwrap();
    assert!(known["state"].as_str().unwrap().contains("taken its changes out"), "{known}");
    let paths: BTreeSet<String> = b.pool.main_chats.data.lock().await.index.runs.values().map(|r| r.repo_path.clone()).collect();
    assert_eq!(paths.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_go_along_and_come_back_and_a_dead_device_is_waited_for() {
    let (a, b, b_id) = paired().await;
    let tools = a.tools(TrustLevel::InternalDerived);
    let far = format!("bot-b@{b_id}");
    let secret = a.pool.settings_path.parent().unwrap().join("chats/devices.json");
    for bad in [secret.to_string_lossy().into_owned(), "relative.txt".to_string(), "/".to_string()] {
        let wanted = json!({ "title": "x", "prompt": "x", "bot_id": far, "files": [bad] });
        assert!(tools.call("start_task", wanted).await.is_err(), "{bad}");
    }
    let footage = a.projects[0].join("footage.mov");
    let content: Vec<u8> = (0..9_000_000u32).map(|n| (n % 251) as u8).collect();
    std::fs::write(&footage, &content).unwrap();

    ask(&b, "PUT", "/api/v1/devices", json!({ "on": false })).await;
    until("being off", || async { state_of_link(&a, &b_id) == LinkState::Offline }).await;
    let wanted = json!({ "title": "Cut it", "prompt": "Cut the footage.", "bot_id": far, "files": [footage] });
    let started = tools.call("start_task", wanted).await.unwrap();
    assert_eq!(started["status"], "waits for the device");
    let known = tools.call("read_task", json!({ "task": "t1" })).await.unwrap();
    assert!(known["state"].as_str().unwrap().contains("cannot be reached"), "{known}");
    ask(&b, "PUT", "/api/v1/devices", json!({ "on": true })).await;
    at_home(&a, &b_id, port(&b));

    until("the order", || async {
        // Other tests may take the port that it had.
        at_home(&a, &b_id, port(&b));
        !b.pool.main_chats.data.lock().await.index.runs.is_empty()
    })
    .await;
    let there = b.pool.main_chats.data.lock().await.index.runs.values().next().cloned().unwrap();
    let kept = crate::server::parcels_of(&b.pool.settings_path);
    let given = walk(&b.pool.settings_path.parent().unwrap().parent().unwrap().join("parcels/given"));
    assert_eq!(std::fs::read(&given[0]).unwrap(), content);

    // The Bot there hands a film over before it ends.
    let film = there_file(&b, "成片.mp4", b"the film");
    let item = crate::server::parcels::describe(&film).unwrap();
    kept.keep(&crate::server::result_key(&there.repo_path, there.work_item_id), &film, item).unwrap();
    until("the result", || async { run_of(&a, 1).await["status"] == "done" }).await;
    until("the film", || async {
        let run = run_of(&a, 1).await;
        run["files"][0]["path"].as_str().is_some_and(|p| std::fs::read(p).is_ok_and(|b| b == b"the film"))
    })
    .await;
    let known = tools.call("read_task", json!({ "task": "t1" })).await.unwrap();
    assert!(known["state"].as_str().unwrap().contains("成片.mp4"), "{known}");
    let (_, result) = ask(&a, "GET", "/api/v1/results?run=1", json!({})).await;
    let film = &result["files"][0];
    assert_eq!((&film["name"], &film["here"], &film["kind"]), (&json!("成片.mp4"), &json!(true), &json!("video")), "{result}");
}

/// A phone: a certificate, and requests to one computer.
struct Phone {
    http: reqwest::Client,
    base: String,
    id: String,
}

impl Phone {
    fn new(fx: &Fixture) -> Self {
        let me = tls::Identity::new().unwrap();
        let print = fx.pool.main_chats.devices.identity().unwrap().print();
        let config = tls::client(&me, &print).unwrap();
        let http = reqwest::Client::builder().use_preconfigured_tls(config).no_proxy().build().unwrap();
        Self { http, base: format!("https://127.0.0.1:{}", port(fx)), id: id_of(&me.print()) }
    }

    async fn ask(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let ask = self.http.request(method.parse().unwrap(), format!("{}{path}", self.base));
        let answer = if method == "GET" { ask } else { ask.json(&body) }.send().await.unwrap();
        let status = answer.status();
        let raw = answer.bytes().await.unwrap();
        (status, serde_json::from_slice(&raw).unwrap_or_else(|_| json!(String::from_utf8_lossy(&raw))))
    }

    async fn pair(&self, fx: &Fixture, for_phone: bool, kind: &str) -> StatusCode {
        // Without a network there is nothing to put into the code.
        let secret = random_hex(16).unwrap();
        let wanted = if for_phone { DeviceKind::Phone } else { DeviceKind::Computer };
        *lock(&fx.pool.main_chats.devices.code) = Some(Code { secret: secret.clone(), kind: wanted, until_ms: now_ms() + 60_000 });
        let card = json!({ "kind": kind, "name": "K60", "os": "android" });
        self.ask("POST", "/v1/pair", json!({ "secret": secret, "card": card })).await.0
    }

    async fn news(&self, has: Value, tail: usize) -> Value {
        // It says now that it is a computer, which changes nothing.
        let ask = json!({ "card": { "name": "K60", "os": "android" }, "has": has, "wait": false, "tail": tail });
        let (status, news) = self.ask("POST", "/v1/watch", ask).await;
        assert_eq!(status, StatusCode::OK, "{news}");
        news
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_paired_phone_can_call_and_unpairing_ends_the_call() {
    use futures_util::StreamExt;
    use tokio_tungstenite::{tungstenite::{handshake::client::generate_key, protocol::Role, Message}, WebSocketStream};

    let (a, _b) = two().await;
    let caller = Phone::new(&a);
    let dial = || caller.http.get(format!("{}/api/v1/voice/call?bot=bot-a", caller.base))
        .header("connection", "Upgrade").header("upgrade", "websocket")
        .header("sec-websocket-version", "13").header("sec-websocket-key", generate_key()).send();
    assert_eq!(dial().await.unwrap().status(), StatusCode::FORBIDDEN);
    assert_eq!(caller.pair(&a, false, "computer").await, StatusCode::OK);
    assert_eq!(dial().await.unwrap().status(), StatusCode::FORBIDDEN);
    a.pool.main_chats.devices.forget(&caller.id);
    assert_eq!(caller.pair(&a, true, "phone").await, StatusCode::OK);
    {
        let mut settings = a.pool.settings.write().await;
        settings.api_providers.deepseek.api_key = "local-test-only".into();
        settings.api_providers.deepseek.base_url = "http://127.0.0.1:1".into();
    }
    let response = dial().await.unwrap();
    assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
    let mut ws = WebSocketStream::from_raw_socket(response.upgrade().await.unwrap(), Role::Client, None).await;
    let first = ws.next().await.unwrap().unwrap().into_text().unwrap();
    assert_eq!(serde_json::from_str::<Value>(&first).unwrap(), json!({"type":"state", "state":"listening"}));
    a.pool.main_chats.devices.forget(&caller.id);
    let last = tokio::time::timeout(Duration::from_secs(4), ws.next()).await.unwrap();
    assert!(matches!(last, Some(Ok(Message::Close(_)))));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_sees_what_happens_and_reaches_nothing_else() {
    let (a, _b) = two().await;
    let phone = Phone::new(&a);
    // A code is for one kind of device, so that no computer gets the rights of a phone.
    assert_eq!(phone.pair(&a, false, "phone").await, StatusCode::FORBIDDEN);
    assert_eq!(phone.pair(&a, true, "computer").await, StatusCode::FORBIDDEN);
    assert_eq!(phone.pair(&a, true, "phone").await, StatusCode::OK);
    tokio::spawn(runs::watch(a.pool.clone()));

    let to = "/api/v1/chat/channels/bot:bot-a/messages";
    for n in 0..3 {
        let (status, words) = phone.ask("POST", to, json!({ "content": format!("hello {n}"), "device": { "request": n.to_string() } })).await;
        assert_eq!(status, StatusCode::OK, "{words}");
        until("the answer", || async { a.messages("bot:bot-a").await.len() == 2 * (n + 1) }).await;
    }
    let news = phone.news(json!({}), 3).await;
    let chat = &news["chats"]["bot:bot-a"][1];
    assert_eq!((chat["messages"].as_array().unwrap().len(), &chat["more"]), (3, &json!(true)));
    assert_eq!(chat["messages"][1]["device"]["name"], "K60");
    let first = chat["messages"][0]["id"].as_u64().unwrap();
    let (_, page) = phone.ask("GET", &format!("/v1/phone/older?channel=bot:bot-a&before={first}"), json!({})).await;
    assert_eq!((page["messages"].as_array().unwrap().len(), &page["more"]), (3, &json!(false)), "{page}");

    // The computer shows it as a phone that is here, and does not look for it.
    let (_, view) = ask(&a, "GET", "/api/v1/devices", json!({})).await;
    let shown = &view["devices"][0];
    assert_eq!((&shown["kind"], &shown["state"], &shown["id"]), (&json!("phone"), &json!("online"), &json!(phone.id)));
    assert!(a.pool.main_chats.devices.far_bots().is_empty());

    for (method, path) in [
        ("PUT", "/api/v1/arbiter/settings"),
        ("POST", "/api/v1/arbiter/command"),
        ("GET", "/api/v1/devices"),
        ("POST", "/api/v1/devices/code"),
        ("POST", "/api/v1/chat/reset"),
        ("POST", "/api/v1/results/undo"),
        ("PUT", "/v1/parcels/abc?at=0&size=1"),
        ("POST", "/v1/orders/1/stop"),
    ] {
        let (status, _) = phone.ask(method, path, json!({ "channel_id": "bot:bot-a" })).await;
        assert!(status == StatusCode::FORBIDDEN || status == StatusCode::UNSUPPORTED_MEDIA_TYPE, "{path}: {status}");
    }

    // A task ends, and its result can be seen and taken out again.
    let wanted = json!({ "title": "Add a cart", "prompt": "Do it.", "project": "shop/app" });
    a.tools(TrustLevel::InternalDerived).call("start_task", wanted).await.unwrap();
    until("the merged result", || async { run_of(&a, 1).await["merged"] == true }).await;
    let (status, seen) = phone.ask("GET", "/v1/phone/runs/1", json!({})).await;
    assert_eq!((status, &seen["run"]["status"]), (StatusCode::OK, &json!("done")), "{seen}");
    assert_eq!((&seen["result"]["diff"], seen["result"]["added"].as_u64() > Some(0)), (&json!(""), true), "{seen}");
    let (_, whole) = phone.ask("GET", "/v1/phone/runs/1?diff=true", json!({})).await;
    assert!(!whole["result"]["diff"].as_str().unwrap().is_empty());
    let path = seen["result"]["changed"][0]["path"].as_str().unwrap();
    let (status, _) = phone.ask("GET", &format!("/v1/phone/runs/1/content?path={path}"), json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let (status, words) = phone.ask("POST", "/v1/phone/runs/1", json!({ "do": "undo" })).await;
    assert_eq!(status, StatusCode::OK, "{words}");
    until("the undo", || async { run_of(&a, 1).await["undone"] == true }).await;
    let (status, _) = phone.ask("GET", "/v1/phone/runs/77", json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Unpaired, it gets nothing more.
    ask(&a, "DELETE", &format!("/api/v1/devices/{}", phone.id), json!({})).await;
    assert_eq!(phone.ask("GET", "/v1/phone/runs/1", json!({})).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_computer_does_not_decide_as_a_phone_does() {
    let (a, b, b_id) = paired().await;
    let answer = link::call(&a.pool.main_chats.devices, &b_id, |http, base| {
        http.post(format!("{base}/v1/phone/runs/1")).json(&json!({ "do": "stop" }))
    })
    .await
    .unwrap();
    assert_eq!(answer.status(), StatusCode::FORBIDDEN);
    drop(b);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_answers_what_it_saw_and_nothing_newer() {
    use crate::server::tests::{register_bridge, seed_work_item, tool_ok};
    let (a, _b) = two().await;
    let phone = Phone::new(&a);
    assert_eq!(phone.pair(&a, true, "phone").await, StatusCode::OK);
    let repo = a.projects[0].to_string_lossy().into_owned();
    let entry = a.pool.get_mounted(&repo).await.unwrap();
    let state = &entry.state;
    let (item, attempts) = seed_work_item(state, 1).await;
    let (_, folder) = state.kernel.lock().await.start_attempt(attempts[0], now_ms()).unwrap();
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
    let command = json!({ "command": "echo hi", "reason": "It needs a tool." });
    tool_ok(state, &token, "request_host_command", command).await;
    let said = crate::server::outcome::take_declared_outcome(state, attempts[0], crate::server::TurnId(1)).unwrap();
    let mut k = state.kernel.lock().await;
    k.resolve_turn_outcome(attempts[0], crate::server::TurnId(1), Some(said), now_ms()).unwrap();
    drop(k);
    tokio::spawn(runs::watch(a.pool.clone()));

    until("the question", || async { run_of(&a, 1).await["reason"] == "question" }).await;
    let news = phone.news(json!({}), 50).await;
    let asked = &news["tasks"][1]["open"][0]["ask"];
    assert_eq!((&asked["question"], &asked["command"]), (&json!("It needs a tool."), &json!("echo hi")), "{news}");
    // The same again is no news.
    let again = phone.news(json!({ "tasks": news["tasks"][0] }), 50).await;
    assert!(again["tasks"].is_null());

    let (_, seen) = phone.ask("GET", "/v1/phone/runs/1", json!({})).await;
    let ask_id = seen["question"]["ask_id"].as_u64().unwrap();
    let to = "/v1/phone/runs/1";
    for wrong in [
        json!({ "do": "answer", "ask_id": ask_id + 1, "option": "deny" }),
        json!({ "do": "answer", "attempt_id": attempts[0].0 + 1, "ask_id": ask_id, "option": "approve", "command": "echo hi" }),
        json!({ "do": "merge", "attempt_id": attempts[0].0 + 1, "revision": seen["revision"] }),
        // It saw another command, or none.
        json!({ "do": "answer", "ask_id": ask_id, "option": "approve", "command": "echo ho" }),
        json!({ "do": "answer", "ask_id": ask_id, "option": "approve" }),
    ] {
        let (status, words) = phone.ask("POST", to, wrong.clone()).await;
        assert_eq!((status, words.as_str()), (StatusCode::CONFLICT, Some("changed")), "{wrong}");
    }
    // A messenger shows no buttons for a command, and a forged press does not approve one.
    assert!(phone::choices(&a.pool, 1).await.is_empty());
    let forged = phone::answer(&a.pool, 1, ask_id, "approve".to_string()).await;
    assert_eq!(forged.unwrap_err().0, StatusCode::CONFLICT);
    let right = json!({ "do": "answer", "ask_id": ask_id, "option": "approve", "command": "echo hi" });
    let (status, words) = phone.ask("POST", to, right.clone()).await;
    assert_eq!(status, StatusCode::OK, "{words}");
    let (status, _) = phone.ask("POST", to, right).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

fn there_file(fx: &Fixture, name: &str, content: &[u8]) -> PathBuf {
    let path = fx.projects[1].join(name);
    std::fs::write(&path, content).unwrap();
    path
}

fn walk(dir: &FsPath) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match entry.path().is_dir() {
            true => out.extend(walk(&entry.path())),
            false => out.push(entry.path()),
        }
    }
    out
}
