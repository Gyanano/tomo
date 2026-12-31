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
    for _ in 0..200 {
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
    *lock(&devices.code) = Some(Code { secret: secret.clone(), until_ms: now_ms() + 60_000 });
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
    at_home(&b, &a_id, port(&a));
    until("being back", || async { state_of_link(&b, &a_id) == LinkState::Online }).await;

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
