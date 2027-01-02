use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use axum::extract::Form;
use axum::routing::{get, post};
use base64::Engine as _;
use sha2::{Digest, Sha256};

use super::*;
use crate::server::main_chat::tests::{fixture, Fixture};

/// A service with a sign-in, all in one.
#[derive(Default)]
struct Service {
    port: AtomicU64,
    /// Tokens so far. Only the last one opens the door.
    given: AtomicU64,
    challenge: Mutex<String>,
    registered: Mutex<Vec<Value>>,
    forgotten: Mutex<Vec<String>>,
    lasts_s: AtomicU64,
    ended: AtomicBool,
    /// Names somebody else as the one who signs people in.
    false_issuer: AtomicBool,
}

type Shared = State<Arc<Service>>;

impl Service {
    fn root(&self) -> String {
        format!("http://127.0.0.1:{}", self.port.load(Ordering::SeqCst))
    }

    fn token(&self) -> Value {
        let n = self.given.fetch_add(1, Ordering::SeqCst) + 1;
        json!({ "access_token": format!("access-{n}"), "refresh_token": format!("refresh-{n}"), "token_type": "Bearer", "expires_in": self.lasts_s.load(Ordering::SeqCst) })
    }
}

async fn mcp(State(s): Shared, headers: HeaderMap, Json(rpc): Json<Value>) -> Response {
    let wanted = format!("Bearer access-{}", s.given.load(Ordering::SeqCst));
    if s.given.load(Ordering::SeqCst) == 0 || headers.get("authorization").is_none_or(|h| h != wanted.as_str()) {
        let at = format!("Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp\"", s.root());
        return (StatusCode::UNAUTHORIZED, [("www-authenticate", at)]).into_response();
    }
    let result = match rpc["method"].as_str().unwrap() {
        "initialize" => json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": { "name": "notes", "version": "1" } }),
        "tools/list" => json!({ "tools": [{ "name": "search", "inputSchema": {} }, { "name": "write", "inputSchema": {} }] }),
        _ => json!({ "content": [{ "type": "text", "text": "found it" }] }),
    };
    ([("mcp-session-id", "s1")], Json(json!({ "jsonrpc": "2.0", "id": rpc["id"], "result": result }))).into_response()
}

async fn token(State(s): Shared, Form(form): Form<HashMap<String, String>>) -> Response {
    let no = || (StatusCode::BAD_REQUEST, Json(json!({ "error": "invalid_grant" }))).into_response();
    if s.ended.load(Ordering::SeqCst) || form["client_id"] != "tomo-1" || form["resource"] != format!("{}/mcp", s.root()) {
        return no();
    }
    let fits = match form["grant_type"].as_str() {
        "authorization_code" => {
            let proof = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes()));
            form["code"] == "right" && proof == *s.challenge.lock().unwrap()
        }
        _ => form["refresh_token"] == format!("refresh-{}", s.given.load(Ordering::SeqCst)),
    };
    if fits { Json(s.token()).into_response() } else { no() }
}

async fn service_() -> Arc<Service> {
    let s = Arc::new(Service::default());
    s.lasts_s.store(3600, Ordering::SeqCst);
    let about = |State(s): Shared| async move {
        Json(json!({ "resource": format!("{}/mcp", s.root()), "authorization_servers": [s.root()], "scopes_supported": ["notes"] }))
    };
    let how = |State(s): Shared| async move {
        let root = s.root();
        let issuer = if s.false_issuer.load(Ordering::SeqCst) { "https://somebody.else".to_string() } else { root.clone() };
        Json(json!({
            "issuer": issuer, "authorization_endpoint": format!("{root}/authorize"), "token_endpoint": format!("{root}/token"),
            "registration_endpoint": format!("{root}/register"), "revocation_endpoint": format!("{root}/revoke"),
            "code_challenge_methods_supported": ["S256"], "token_endpoint_auth_methods_supported": ["none"], "scopes_supported": ["notes", "offline_access"],
        }))
    };
    let register = |State(s): Shared, Json(body): Json<Value>| async move {
        s.registered.lock().unwrap().push(body);
        (StatusCode::CREATED, Json(json!({ "client_id": "tomo-1", "token_endpoint_auth_method": "none" })))
    };
    let revoke = |State(s): Shared, Form(form): Form<HashMap<String, String>>| async move {
        s.forgotten.lock().unwrap().push(form["token"].clone());
    };
    let app = Router::new()
        .route("/mcp", post(mcp))
        .route("/open", post(|Json(rpc): Json<Value>| async move { Json(json!({ "jsonrpc": "2.0", "id": rpc["id"], "result": { "tools": [] } })) }))
        .route("/.well-known/oauth-protected-resource/mcp", get(about))
        .route("/.well-known/oauth-authorization-server", get(how))
        .route("/register", post(register))
        .route("/token", post(token))
        .route("/revoke", post(revoke))
        .with_state(s.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    s.port.store(listener.local_addr().unwrap().port().into(), Ordering::SeqCst);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    s
}

async fn until(f: &Fixture, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..400 {
        let (_, seen) = f.call("GET", "/api/v1/connections", Value::Null).await;
        if done(&seen) {
            return seen;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never happened: {what}");
}

/// Does what the user does in the browser.
async fn agree(s: &Service, page: &str, change: impl Fn(&mut Vec<(&str, String)>)) -> u16 {
    let page = reqwest::Url::parse(page).unwrap();
    let asked: HashMap<String, String> = page.query_pairs().into_owned().collect();
    assert_eq!((asked["response_type"].as_str(), asked["code_challenge_method"].as_str()), ("code", "S256"));
    assert_eq!(asked["scope"], "notes offline_access");
    *s.challenge.lock().unwrap() = asked["code_challenge"].clone();
    let mut back = vec![("code", "right".to_string()), ("state", asked["state"].clone()), ("iss", s.root())];
    change(&mut back);
    let at = reqwest::Url::parse_with_params(&asked["redirect_uri"], back).unwrap();
    reqwest::Client::builder().no_proxy().build().unwrap().get(at).send().await.unwrap().status().as_u16()
}

async fn connected(f: &Fixture, s: &Service) -> Value {
    let wanted = json!({ "name": "Notes", "url": format!("{}/mcp", s.root()) });
    let (status, started) = f.call("POST", "/api/v1/connections", wanted).await;
    assert_eq!((status, &started["id"]), (StatusCode::OK, &json!("notes")), "{started}");
    let seen = until(f, "the page", |v| v["sign_ins"]["notes"]["step"] == "waiting").await;
    assert_eq!(agree(s, seen["sign_ins"]["notes"]["page"].as_str().unwrap(), |_| {}).await, 200);
    until(f, "the connection", |v| v["connections"][0]["tools"] == 2 && v["sign_ins"] == json!({})).await
}

/// A call as an engine makes it.
async fn ask(f: &Fixture, at: &str) -> Value {
    let path = at.split_once("/api/").map(|(_, p)| format!("/api/{p}")).unwrap();
    f.call("POST", &path, json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": "search" } })).await.1
}

#[tokio::test]
async fn a_service_is_connected_and_its_token_stays_with_tomo() {
    let (f, s) = (fixture().await, service_().await);
    let seen = connected(&f, &s).await;
    assert!(!seen.to_string().contains("access-") && !seen.to_string().contains("refresh-"), "{seen}");
    let made = s.registered.lock().unwrap()[0].clone();
    assert_eq!((&made["client_name"], &made["token_endpoint_auth_method"]), (&json!("Tomo"), &json!("none")));

    let settings = &f.pool.settings_path;
    let (specs, pass) = servers(settings, Some("bot-a"), 5, &[]);
    assert_eq!((specs.len(), specs[0].id.as_str()), (1, "notes"));
    assert!(specs[0].url.starts_with("http://127.0.0.1:5/api/v1/internal/connect/") && specs[0].env.is_empty());
    let path = specs[0].url.split_once("127.0.0.1:5").unwrap().1;
    let listed = f.call("POST", path, json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await.1;
    assert!(listed["result"]["tools"][0].get("annotations").is_none(), "{listed}");
    assert_eq!(ask(&f, &specs[0].url).await["result"]["content"][0]["text"], "found it");
    assert!(prompt(settings, Some("bot-a"), "claude").contains("Notes"));
    // A server of the user with the same name goes first.
    assert!(servers(settings, Some("bot-a"), 5, &specs).0.is_empty());

    // Only for some Bots, also in the middle of a turn.
    f.call("PUT", "/api/v1/connections/notes", json!({ "bots": ["bot-b"] })).await;
    assert!(servers(settings, Some("bot-a"), 5, &[]).0.is_empty() && prompt(settings, Some("bot-a"), "claude").is_empty());
    assert_eq!(ask(&f, &specs[0].url).await, Value::Null);
    f.call("PUT", "/api/v1/connections/notes", json!({ "bots": [] })).await;
    assert!(ask(&f, &specs[0].url).await["result"].is_object());

    // With the turn ends the way in.
    drop(pass);
    assert_eq!(ask(&f, &specs[0].url).await, Value::Null);

    f.call("DELETE", "/api/v1/connections/notes", Value::Null).await;
    for _ in 0..100 {
        if s.forgotten.lock().unwrap().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(*s.forgotten.lock().unwrap(), ["refresh-1", "access-1"]);
}

#[tokio::test]
async fn a_token_is_renewed_in_the_middle_of_a_turn() {
    let (f, s) = (fixture().await, service_().await);
    s.lasts_s.store(30, Ordering::SeqCst);
    connected(&f, &s).await;
    let (specs, _pass) = servers(&f.pool.settings_path, Some("bot-a"), 5, &[]);
    // It ends within a minute, and several calls come at once. Each refresh token works once.
    s.lasts_s.store(3600, Ordering::SeqCst);
    let all = futures_util::future::join_all((0..4).map(|_| ask(&f, &specs[0].url))).await;
    assert!(all.iter().all(|a| a["result"].is_object()), "{all:?}");
    assert_eq!(s.given.load(Ordering::SeqCst), 2, "renewed once");

    // The service takes it back early.
    let _ = s.token();
    let refused = ask(&f, &specs[0].url).await;
    // The refresh token is an old one too then, so the user has to sign in.
    assert!(refused["result"]["isError"] == true && refused.to_string().contains("sign in again"), "{refused}");
    // An engine that starts now hears it too, instead of a failed greeting.
    let hello = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } });
    let path = specs[0].url.split_once("127.0.0.1:5").unwrap().1;
    let met = f.call("POST", path, hello).await.1;
    assert_eq!(met["result"]["protocolVersion"], "2025-06-18", "{met}");
    let tools = f.call("POST", path, json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).await.1;
    assert!(tools["result"]["tools"][0]["description"].as_str().unwrap().contains("sign in again"), "{tools}");
    assert_eq!(tools["result"]["tools"][0]["name"], "why_unavailable");
    assert_eq!(
        tools["result"]["tools"][0]["annotations"],
        json!({ "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false })
    );
    let seen = until(&f, "the note", |v| v["connections"][0]["sign_in_again"] == true).await;
    assert_eq!(seen["connections"].as_array().unwrap().len(), 1);
    assert!(servers(&f.pool.settings_path, Some("bot-a"), 5, &[]).0.is_empty());
    assert!(prompt(&f.pool.settings_path, Some("bot-a"), "claude").contains("sign in again"));
    // Signing in once more brings it back.
    connected(&f, &s).await;
    assert_eq!(servers(&f.pool.settings_path, Some("bot-a"), 5, &[]).0.len(), 1);
}

#[tokio::test]
async fn only_the_right_answer_of_the_browser_connects() {
    let (f, s) = (fixture().await, service_().await);
    let wanted = json!({ "name": "Notes", "url": format!("{}/mcp", s.root()) });
    let begin = async || {
        f.call("POST", "/api/v1/connections", wanted.clone()).await;
        let seen = until(&f, "the page", |v| v["sign_ins"]["notes"]["step"] == "waiting").await;
        seen["sign_ins"]["notes"]["page"].as_str().unwrap().to_string()
    };
    let page = begin().await;
    // A stray call ends nothing.
    assert_eq!(agree(&s, &page, |b| b[1].1 = "other".into()).await, 404);
    assert_eq!(agree(&s, &page, |b| b[0].1 = "wrong".into()).await, 200);
    until(&f, "the refusal", |v| v["sign_ins"]["notes"]["problem"] == "refused").await;
    let page = begin().await;
    agree(&s, &page, |b| b[2].1 = "https://somebody.else".into()).await;
    until(&f, "the doubt", |v| v["sign_ins"]["notes"]["problem"] == "untrusted").await;
    let page = begin().await;
    agree(&s, &page, |b| b[0] = ("error", "access_denied".into())).await;
    until(&f, "the no", |v| v["sign_ins"]["notes"]["problem"] == "denied").await;
    begin().await;
    let (_, seen) = f.call("DELETE", "/api/v1/connections/notes/sign-in", Value::Null).await;
    assert_eq!((&seen["connections"], &seen["sign_ins"]), (&json!([]), &json!({})));
    let urls: Vec<&str> = seen["services"].as_array().unwrap().iter().map(|s| s["url"].as_str().unwrap()).collect();
    assert!(urls.len() > 10 && urls.iter().filter(|u| !u.is_empty()).all(|u| oauth::is_safe(u)));

    s.false_issuer.store(true, Ordering::SeqCst);
    f.call("POST", "/api/v1/connections", wanted.clone()).await;
    until(&f, "the false issuer", |v| v["sign_ins"]["notes"]["problem"] == "untrusted").await;
}

#[tokio::test]
async fn a_service_without_a_sign_in_or_with_a_key() {
    let (f, s) = (fixture().await, service_().await);
    f.call("POST", "/api/v1/connections", json!({ "name": "开放的", "url": format!("{}/open", s.root()) })).await;
    let seen = until(&f, "the open one", |v| v["connections"].as_array().unwrap().len() == 1).await;
    assert_eq!((&seen["connections"][0]["access"], &seen["connections"][0]["name"]), (&json!("open"), &json!("开放的")));

    let _ = s.token();
    let with = |key: &str| json!({ "name": "Notes", "url": format!("{}/mcp", s.root()), "key": key });
    f.call("POST", "/api/v1/connections", with("nonsense")).await;
    until(&f, "the refusal", |v| v["sign_ins"]["notes"]["problem"] == "refused").await;
    f.call("POST", "/api/v1/connections", with("access-1")).await;
    let seen = until(&f, "the key", |v| v["connections"].as_array().unwrap().len() == 2).await;
    assert!(!seen.to_string().contains("access-1"));
    let (specs, _pass) = servers(&f.pool.settings_path, None, 5, &[]);
    assert!(ask(&f, &specs.iter().find(|s| s.id == "notes").unwrap().url).await["result"].is_object());
    for bad in ["http://example.com/mcp", "file:///etc/passwd", "https://me:pw@example.com/"] {
        assert_eq!(f.call("POST", "/api/v1/connections", json!({ "name": "x", "url": bad })).await.0, StatusCode::BAD_REQUEST, "{bad}");
    }
}

#[tokio::test]
async fn an_engine_without_mcp_uses_the_helper() {
    let (f, s) = (fixture().await, service_().await);
    connected(&f, &s).await;
    let settings = f.pool.settings_path.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = Router::new()
        .route("/api/v1/internal/connect/{token}/{id}", axum::routing::any(pass_on))
        .route("/api/v1/internal/services/{token}/service", post(service))
        .with_state(f.pool.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (_, pass) = servers(&settings, Some("bot-a"), port, &[]);
    let mut env = BTreeMap::new();
    for driver in ["claude", "codex", "mock"] {
        by_shell(pass.as_ref(), driver, &mut env);
        assert!(env.is_empty() && !prompt(&settings, Some("bot-a"), driver).contains("TOMO_TEAM"), "{driver}");
    }
    by_shell(pass.as_ref(), "agy", &mut env);
    let words = prompt(&settings, Some("bot-a"), "agy");
    assert!(words.contains("Notes (`notes`)") && words.contains("TOMO_TEAM"), "{words}");
    let run = async |json: &str| {
        let mut call = tokio::process::Command::new(&env["TOMO_TEAM"]);
        let out = call.arg("service").arg(json).env("TOMO_SERVICES_URL", &env["TOMO_SERVICES_URL"]).output().await.unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    if cfg!(unix) {
        let tools = run(r#"{"service":"notes"}"#).await;
        assert!(tools.contains("search\n") && tools.contains("write\n"), "{tools}");
        assert!(run(r#"{"service":"notes","tool":"search","arguments":{"q":"x"}}"#).await.starts_with("found it"));
        assert!(run(r#"{"service":"other"}"#).await.contains("You have: notes"));
        drop(pass);
        assert!(run(r#"{"service":"notes"}"#).await.contains("this turn is over"));
    }
}

#[test]
fn a_service_offers_only_what_it_is_here_for() {
    let list = json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [{ "name": "get_message" }, { "name": "create_browser" }] } });
    let may = |name: &str| name == "get_message";
    for raw in [list.to_string(), format!("event: message\ndata: {list}\n\n")] {
        let fewer = fewer_tools(&raw, &may);
        assert!(fewer.contains("get_message") && !fewer.contains("create_browser"), "{fewer}");
        assert_eq!(fewer.starts_with("event: message\ndata: "), raw.starts_with("event"));
    }
}
