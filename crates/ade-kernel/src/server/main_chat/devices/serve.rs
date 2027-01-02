//! What a paired device may ask of this one: its chats with the user, and nothing about settings,
//! rules, projects or files outside of them. A phone may also decide about tasks (see `phone`).

use axum::body::Body;
use axum::extract::connect_info::Connected;
use axum::extract::ConnectInfo;
use axum::serve::IncomingStream;
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::server::TlsStream;
use tokio_rustls::TlsAcceptor;

use super::super::runs;
use super::*;
use crate::server::parcels;

const HANDSHAKE_LIMIT: Duration = Duration::from_secs(8);
const MAX_HANDSHAKES: usize = 32;
/// An idle answer comes this often, so that the other side notices a lost network soon.
pub(super) const IDLE: Duration = Duration::from_secs(5);
const MAX_BODY: usize = MAX_CHAT_ATTACHMENT_BYTES + 64 * 1024;

/// Fingerprint of the certificate that the caller proved to have.
#[derive(Clone, Debug)]
pub(super) struct Caller(String);

struct Listener {
    ready: tokio::sync::mpsc::Receiver<(TlsStream<TcpStream>, Caller)>,
}

impl axum::serve::Listener for Listener {
    type Io = TlsStream<TcpStream>;
    type Addr = Caller;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.ready.recv().await {
            Some(next) => next,
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(Caller(String::new()))
    }
}

impl Connected<IncomingStream<'_, Listener>> for Caller {
    fn connect_info(stream: IncomingStream<'_, Listener>) -> Self {
        stream.remote_addr().clone()
    }
}

#[derive(Clone)]
pub(super) struct Serving {
    pub(super) pool: RepoPool,
    /// Routes of the app. Requests that `may_ask` go there.
    app: Router,
}

async fn bind(kept: u16) -> Result<(TcpListener, u16), String> {
    // Windows keeps a port busy until the last connection from before has ended.
    if cfg!(windows) && kept > 0 {
        for _ in 0..40 {
            match TcpListener::bind(("0.0.0.0", kept)).await {
                Ok(listener) => return Ok((listener, kept)),
                Err(_) => tokio::time::sleep(Duration::from_millis(250)).await,
            }
        }
    }
    let mut last = String::new();
    let usual = FIRST_PORT..FIRST_PORT + PORTS;
    for port in std::iter::once(kept).filter(|p| *p > 0).chain(usual) {
        match TcpListener::bind(("0.0.0.0", port)).await {
            Ok(listener) => return Ok((listener, port)),
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

/// Listens until the sender is dropped. Connections end after the request they are at.
pub(super) async fn start(
    pool: &RepoPool,
) -> Result<(tokio::task::JoinHandle<()>, tokio::sync::watch::Sender<()>), String> {
    let devices = &pool.main_chats.devices;
    let config = tls::server(&devices.identity()?)?;
    let kept = lock(&devices.book).port;
    let (tcp, port) = bind(kept).await?;
    if port != kept {
        devices.change(|book| book.port = port);
    }
    tracing::info!(port, "listening for paired devices");
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let (tx, ready) = tokio::sync::mpsc::channel(16);
    let serving = Serving { pool: pool.clone(), app: crate::multi_repo::build_pool_router(pool.clone()) };
    let app = Router::new()
        .route("/v1/hello", get(hello))
        .route("/v1/pair", post(pair))
        .route("/v1/unpair", post(unpair))
        .route("/v1/watch", post(watch))
        .route("/v1/orders", post(take_order))
        .route("/v1/orders/{run}/say", post(take_words))
        .route("/v1/orders/{run}/stop", post(stop_order))
        .route("/v1/orders/{run}/code", post(give_code))
        .route("/v1/parcels/{sha}", get(give_piece).put(take_piece))
        .route("/v1/parcels/{sha}/have", get(have_parcel))
        .merge(phone::routes())
        .fallback(ask_app)
        .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY))
        .with_state(serving)
        .into_make_service_with_connect_info::<Caller>();
    let (stop, mut stopped) = tokio::sync::watch::channel(());
    let mut closing = stopped.clone();
    let task = tokio::spawn(async move {
        let handshakes = Arc::new(tokio::sync::Semaphore::new(MAX_HANDSHAKES));
        let accepting = async move {
            loop {
                let accepted = tokio::select! {
                    accepted = tcp.accept() => accepted,
                    _ = stopped.changed() => return,
                };
                let Ok((stream, _)) = accepted else {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                };
                // Strangers in the network can only hold up other strangers.
                let Ok(slot) = handshakes.clone().try_acquire_owned() else { continue };
                let (acceptor, tx) = (acceptor.clone(), tx.clone());
                tokio::spawn(async move {
                    let _ = stream.set_nodelay(true);
                    let done = tokio::time::timeout(HANDSHAKE_LIMIT, acceptor.accept(stream)).await;
                    drop(slot);
                    let Ok(Ok(stream)) = done else { return };
                    let cert = stream.get_ref().1.peer_certificates().and_then(|c| c.first());
                    let Some(caller) = cert.map(|c| Caller(tls::print_of(c))) else { return };
                    let _ = tx.send((stream, caller)).await;
                });
            }
        };
        let serving = axum::serve(Listener { ready }, app).with_graceful_shutdown(async move {
            let _ = closing.changed().await;
        });
        let mut serving = std::pin::pin!(std::future::IntoFuture::into_future(serving));
        let done = tokio::select! {
            () = accepting => serving.await,
            done = &mut serving => done,
        };
        if let Err(e) = done {
            tracing::error!(error = %e, "the listener for devices stopped");
        }
    });
    Ok((task, stop))
}

/// The paired device that calls.
pub(super) fn known(serving: &Serving, caller: &Caller) -> Result<(String, Device), HttpError> {
    let devices = &serving.pool.main_chats.devices;
    let id = id_of(&caller.0);
    if !lock(&devices.book).on {
        // A connection from before can outlive the switch.
        return Err((StatusCode::SERVICE_UNAVAILABLE, "off".to_string()));
    }
    let device = devices.device(&id).filter(|d| d.print == caller.0);
    device.map(|d| (id, d)).ok_or((StatusCode::FORBIDDEN, "unpaired".to_string()))
}

/// The paired computer that calls. A phone does not work with the Bots here as another Tomo does.
fn computer(serving: &Serving, caller: &Caller) -> Result<(String, Device), HttpError> {
    known(serving, caller).and_then(|(id, device)| match device.is_phone() {
        true => Err((StatusCode::FORBIDDEN, "not for phones".to_string())),
        false => Ok((id, device)),
    })
}

async fn hello(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
) -> Result<Json<Card>, HttpError> {
    known(&serving, &caller)?;
    Ok(Json(serving.pool.main_chats.devices.card()))
}

#[derive(Serialize, Deserialize)]
pub(super) struct PairRequest {
    pub(super) secret: String,
    pub(super) card: Card,
}

async fn pair(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    Json(req): Json<PairRequest>,
) -> Result<Json<Card>, HttpError> {
    let devices = &serving.pool.main_chats.devices;
    {
        let mut code = lock(&devices.code);
        let fits = code.as_ref().is_some_and(|c| {
            c.until_ms > now_ms() && c.kind == req.card.kind && crate::server::constant_time_eq(c.secret.as_bytes(), req.secret.as_bytes())
        });
        if !fits {
            return Err((StatusCode::FORBIDDEN, "code_invalid".to_string()));
        }
        // A code pairs one device.
        *code = None;
    }
    devices.pair(&caller.0, clean(req.card));
    serving.pool.main_chats.changed();
    Ok(Json(devices.card()))
}

/// Words of another device, cut to what the app can show.
pub(super) fn clean(card: Card) -> Card {
    let short = |s: String| s.chars().filter(|c| !c.is_control()).take(40).collect::<String>();
    let addresses = card.addresses.into_iter().filter(|a| a.parse::<std::net::SocketAddr>().is_ok());
    Card {
        kind: card.kind,
        name: clean_name(&card.name).unwrap_or_else(|| "Tomo".to_string()),
        os: short(card.os),
        version: short(card.version),
        addresses: addresses.take(16).collect(),
    }
}

async fn unpair(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
) -> Result<Json<Value>, HttpError> {
    let (id, _) = known(&serving, &caller)?;
    serving.pool.main_chats.devices.forget(&id);
    serving.pool.main_chats.changed();
    Ok(Json(json!({ "ok": true })))
}

#[derive(Serialize, Deserialize)]
pub(super) struct WatchRequest {
    pub(super) card: Card,
    /// Digests of what the caller has, by channel. The Bots are under `bots`.
    pub(super) has: BTreeMap<String, String>,
    /// Without news, the answer may take a while.
    pub(super) wait: bool,
    /// How the caller gets here.
    #[serde(default)]
    pub(super) route: Option<String>,
    /// A phone wants this many of the last messages of a chat only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tail: Option<usize>,
    /// How long a phone is ready to wait for news.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) idle_s: Option<u64>,
    /// A phone that shows groups and reviews. An older one would take a group for a Bot.
    #[serde(default)]
    pub(super) groups: bool,
}

#[derive(Serialize, Deserialize)]
pub(super) struct News {
    pub(super) card: Card,
    /// Set when they changed.
    pub(super) bots: Option<(String, Vec<Value>)>,
    /// The tasks that the caller ordered here. Set when they changed.
    #[serde(default)]
    pub(super) orders: Option<(String, BTreeMap<u64, orders::OrderNews>)>,
    #[serde(default)]
    pub(super) projects: Vec<String>,
    pub(super) chats: BTreeMap<String, (String, Value)>,
    /// All chats that there are.
    pub(super) all: Vec<String>,
    /// Open and planned tasks, for a phone. Set when they changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tasks: Option<(String, Value)>,
    /// Somebody uses this computer right now, so a phone need not ring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) at_desk: Option<bool>,
}

pub(super) fn digest(value: &Value) -> String {
    hex::encode(&Sha256::digest(value.to_string().as_bytes())[..8])
}

/// `tail` is set for a phone.
async fn news(pool: &RepoPool, device: &str, has: &BTreeMap<String, String>, tail: Option<usize>, groups: bool) -> News {
    let bots: Vec<BotProfile> =
        pool.settings.read().await.bots.iter().filter(|b| b.enabled).cloned().collect();
    let mut state = serde_json::to_value(state_of(pool).await).unwrap_or_default();
    let all_runs = state["runs"].take();
    let tasks = match tail {
        Some(_) => {
            let mut tasks = phone::tasks(pool, &all_runs, &state["plans"]).await;
            if groups {
                tasks["reviews"] = state["reviews"].take();
                tasks["mails"] = state["mail_drafts"].take();
            }
            let mark = digest(&tasks);
            (has.get("tasks") != Some(&mark)).then_some((mark, tasks))
        }
        None => None,
    };
    let mut chats = BTreeMap::new();
    let mut all = Vec::new();
    let groups: Vec<_> = match groups {
        true => pool.settings.read().await.chat_groups.clone(),
        false => Vec::new(),
    };
    let channels = bots.iter().map(|b| format!("bot:{}", b.id)).chain(groups.iter().map(|g| format!("group:{}", g.id)));
    for channel in channels {
        let mut messages = state["messages"][&channel].take();
        let mut more = false;
        if let (Some(tail), Some(all)) = (tail, messages.as_array_mut()) {
            let over = all.len().saturating_sub(tail);
            more = over > 0;
            all.drain(..over);
        }
        let shown: BTreeSet<u64> = messages
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|m| m["runs"].as_array().into_iter().flatten().filter_map(Value::as_u64))
            .collect();
        let runs: Vec<&Value> = all_runs
            .as_object()
            .into_iter()
            .flat_map(|runs| runs.values())
            .filter(|r| r["id"].as_u64().is_some_and(|id| shown.contains(&id)))
            .collect();
        let mut chat = json!({
            "messages": if messages.is_null() { json!([]) } else { messages },
            "live": state["live"][&channel], "queued": state["queued"][&channel],
            "budget": state["channel_budgets"][&channel],
            "floor": state["channel_context_floor"][&channel], "runs": runs,
        });
        if more {
            chat["more"] = json!(true);
        }
        let digest = digest(&chat);
        if has.get(&channel) != Some(&digest) {
            chats.insert(channel.clone(), (digest, chat));
        }
        all.push(channel);
    }
    let cards: Vec<Value> = bots
        .iter()
        .map(|b| {
            let about: String = b.persona_prompt.chars().take(300).collect();
            json!({ "id": b.id, "name": b.name, "role": b.role, "avatar": b.avatar,
                "driver": b.driver, "persona_prompt": about })
        })
        .chain(groups.iter().map(|g| json!({ "id": g.id, "kind": "group", "name": g.name, "role": "", "members": g.member_bot_ids })))
        .collect();
    let mark = digest(&json!(cards));
    let bots = (has.get("bots") != Some(&mark)).then_some((mark, cards));
    let orders = orders::for_device(pool, device).await;
    let mark = digest(&serde_json::to_value(&orders).unwrap_or_default());
    let orders = (has.get("orders") != Some(&mark)).then_some((mark, orders));
    let paths = pool.repo_paths().await;
    let projects = paths.iter().map(|p| runs::project_label(p, &paths)).collect();
    let at_desk = tail.map(|_| ade_proto::os::at_desk());
    News { card: pool.main_chats.devices.card(), bots, orders, projects, chats, all, tasks, at_desk }
}

/// Answers as soon as something differs from what the caller has, or after [`IDLE`].
async fn watch(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    Json(req): Json<WatchRequest>,
) -> Result<Json<News>, HttpError> {
    let pool = &serving.pool;
    let (id, device) = known(&serving, &caller)?;
    let devices = &pool.main_chats.devices;
    devices.learn(&id, &clean(req.card));
    devices.reached_by(&id, req.route.as_deref());
    if devices.condition(&id).state == LinkState::Offline {
        // It is back, so the way there is worth another look.
        devices.changed.notify_waiters();
    }
    let mut idle = IDLE;
    let mut tail = None;
    if device.is_phone() {
        // Few answers spare its battery.
        idle = req.idle_s.map_or(IDLE, |s| Duration::from_secs(s.clamp(1, 60)));
        tail = Some(req.tail.unwrap_or(50).clamp(1, 200));
        devices.phone_is_here(&id, idle);
    }
    let mut events = pool.main_chats.events.subscribe();
    let end = Instant::now() + if req.wait { idle } else { Duration::ZERO };
    loop {
        let news = news(pool, &id, &req.has, tail, req.groups && tail.is_some()).await;
        let gone = |c: &String| c.starts_with("bot:") && !news.all.contains(c);
        let same = news.bots.is_none()
            && news.orders.is_none()
            && news.chats.is_empty()
            && news.tasks.is_none()
            && !req.has.keys().any(gone);
        if !same || Instant::now() >= end || pool.shutting_down.load(Ordering::SeqCst) {
            // The user may have unpaired it meanwhile.
            known(&serving, &caller)?;
            return Ok(Json(news));
        }
        // Changes of the settings send no event, so there is a look every two seconds too.
        let wait = Duration::from_secs(2).min(end.saturating_duration_since(Instant::now()));
        if let Ok(event) = tokio::time::timeout(wait, events.recv()).await {
            if matches!(event, Err(broadcast::error::RecvError::Closed)) {
                return Err(internal("the chats are closed".to_string()));
            }
            // A running turn changes the chat many times a second; the last change is enough.
            tokio::time::sleep(Duration::from_millis(120)).await;
            while let Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) = events.try_recv() {}
        }
    }
}

/// Words that the other side shows to its Bot.
pub(super) fn refused(words: String) -> HttpError {
    (StatusCode::UNPROCESSABLE_ENTITY, words)
}

async fn take_order(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    Json(order): Json<orders::Order>,
) -> Result<Json<orders::Placed>, HttpError> {
    let (id, device) = computer(&serving, &caller)?;
    // It goes on when the connection breaks, and the repeated order finds the task.
    let pool = serving.pool.clone();
    let taken = tokio::spawn(async move { orders::accept(&pool, (&id, &device.card.name), order).await });
    let taken = taken.await.map_err(|e| internal(e.to_string()))?;
    serving.pool.main_chats.changed();
    taken.map(Json).map_err(refused)
}

async fn take_words(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    Path(run): Path<u64>,
    Json(say): Json<orders::Say>,
) -> Result<Json<bool>, HttpError> {
    let (id, _) = computer(&serving, &caller)?;
    let pool = serving.pool.clone();
    let heard = tokio::spawn(async move { orders::hear(&pool, &id, run, say).await });
    heard.await.map_err(|e| internal(e.to_string()))?.map(Json).map_err(refused)
}

async fn stop_order(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    Path(run): Path<u64>,
) -> Result<Json<bool>, HttpError> {
    let (id, _) = computer(&serving, &caller)?;
    orders::halt(&serving.pool, &id, run).await.map(Json).map_err(refused)
}

#[derive(Deserialize)]
struct Has {
    has: Vec<String>,
}

async fn give_code(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    Path(run): Path<u64>,
    Json(req): Json<Has>,
) -> Result<Json<orders::CodeBack>, HttpError> {
    let (id, _) = computer(&serving, &caller)?;
    orders::code_back(&serving.pool, &id, run, &req.has).await.map(Json).map_err(refused)
}

#[derive(Deserialize)]
struct Piece {
    at: u64,
    #[serde(default)]
    size: u64,
}

async fn have_parcel(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    Path(sha): Path<String>,
) -> Result<Json<u64>, HttpError> {
    computer(&serving, &caller)?;
    Ok(Json(crate::server::parcels_of(&serving.pool.settings_path).have(&sha)))
}

async fn take_piece(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    Path(sha): Path<String>,
    Query(piece): Query<Piece>,
    body: Bytes,
) -> Result<Json<u64>, HttpError> {
    computer(&serving, &caller)?;
    let kept = crate::server::parcels_of(&serving.pool.settings_path);
    let added = tokio::task::spawn_blocking(move || kept.add(&sha, piece.size, piece.at, &body)).await;
    added.map_err(|e| internal(e.to_string()))?.map(Json).map_err(refused)
}

/// Gives a piece of a file that was offered to this device.
async fn give_piece(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    Path(sha): Path<String>,
    Query(wanted): Query<Piece>,
) -> Result<Response, HttpError> {
    let (id, _) = computer(&serving, &caller)?;
    let offered = lock(&serving.pool.main_chats.devices.offers).get(&sha).cloned();
    let Some((_, path)) = offered.filter(|(device, _)| *device == id) else {
        return Err(refused("this file is not there any more".to_string()));
    };
    let bytes = tokio::task::spawn_blocking(move || parcels::piece(&path, wanted.at)).await;
    Ok(bytes.map_err(|e| internal(e.to_string()))?.map_err(refused)?.into_response())
}

/// Whether a device may send this request on to the app, and whether its body names a chat.
fn may_ask(kind: DeviceKind, method: &axum::http::Method, path: &str) -> Option<bool> {
    let own_chat = |channel: &str| channel.starts_with("bot%3A") || channel.starts_with("bot:");
    let near = |channel: &str| own_chat(channel) && !channel.contains('@') && !channel.contains("%40");
    let group = |channel: &str| {
        kind == DeviceKind::Phone && (channel.starts_with("group%3A") || channel.starts_with("group:"))
    };
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (method.as_str(), parts.as_slice()) {
        ("POST", ["api", "v1", "chat", "channels", c, "messages" | "retry"]) if near(c) || group(c) => Some(false),
        ("POST", ["api", "v1", "chat", "channels", c, "messages", "cancel"]) if near(c) || group(c) => Some(false),
        ("GET", ["api", "v1", "chat", "channels", c, "context"]) if near(c) && kind == DeviceKind::Computer => Some(false),
        ("POST", ["api", "v1", "chat", "compact" | "reset" | "restore-context"]) if kind == DeviceKind::Computer => Some(true),
        ("POST", ["api", "v1", "chat", "attachments"]) => Some(false),
        ("GET", ["api", "v1", "chat", "attachments", _]) => Some(false),
        ("GET", ["api", "v1", "avatars", _]) => Some(false),
        ("GET", ["api", "v1", "voice", "call"]) if kind == DeviceKind::Phone => Some(false),
        ("POST", ["api", "v1", "voice", "speech"]) if kind == DeviceKind::Phone => Some(false),
        // The user judges the suggestions of a Bot on the phone as they do here.
        ("GET", ["api", "v1", "reviews"] | ["api", "v1", "reviews", _, "picture"]) if kind == DeviceKind::Phone => Some(false),
        ("PUT", ["api", "v1", "reviews", _]) if kind == DeviceKind::Phone => Some(false),
        // The phone is in the hand of the user, so they may send a mail of a Bot there too.
        ("POST", ["api", "v1", "mail-drafts", _, "send"]) | ("DELETE", ["api", "v1", "mail-drafts", _]) if kind == DeviceKind::Phone => Some(false),
        ("POST", ["api", "v1", "reviews", _, "send"]) if kind == DeviceKind::Phone => Some(false),
        _ => None,
    }
}

async fn ask_app(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    req: Request,
) -> Result<Response, HttpError> {
    let (id, device) = known(&serving, &caller)?;
    let path = req.uri().path().to_string();
    let no = || (StatusCode::FORBIDDEN, "not allowed for other devices".to_string());
    let names_chat = may_ask(device.card.kind, req.method(), &path).ok_or_else(no)?;
    // Forwarding as a new HTTP request would discard the authenticated socket upgrade.
    if path == "/api/v1/voice/call" {
        let Query(target) = Query::try_from_uri(req.uri()).map_err(|_| bad("bot"))?;
        return crate::server::voice::call::start(serving.pool.clone(), target, req, move || {
            known(&serving, &caller).is_ok_and(|(_, d)| d.is_phone())
        }).await;
    }
    let (parts, body) = req.into_parts();
    let mut body = axum::body::to_bytes(body, MAX_BODY)
        .await
        .map_err(|_| (StatusCode::PAYLOAD_TOO_LARGE, "too large".to_string()))?;
    let is_message = path.ends_with("/messages");
    if names_chat || is_message {
        let mut json: Value = serde_json::from_slice(&body).map_err(|e| bad(&e.to_string()))?;
        if names_chat {
            let channel = json["channel_id"].as_str().unwrap_or_default();
            if !channel.starts_with("bot:") || channel.contains('@') {
                return Err(no());
            }
        }
        if is_message {
            // Who wrote it comes from the certificate, not from the request.
            let request = json["device"]["request"].as_str().unwrap_or_default().to_string();
            json["device"] = json!(FromDevice { id, name: device.card.name, request });
        }
        body = json.to_string().into();
    }
    let mut on = Request::builder()
        .method(parts.method)
        .uri(parts.uri.path_and_query().map_or(path.as_str(), |p| p.as_str()))
        .header(header::HOST, format!("127.0.0.1:{}", serving.pool.bound_port))
        .header("x-ade-arbiter-token", serving.pool.session_token.as_str());
    for name in [header::CONTENT_TYPE.as_str(), "x-tomo-filename"] {
        if let Some(value) = parts.headers.get(name) {
            on = on.header(name, value);
        }
    }
    let on = on.body(Body::from(body)).map_err(|e| internal(e.to_string()))?;
    let answer = tower::ServiceExt::oneshot(serving.app.clone(), on).await;
    let answer = answer.map_err(|e| internal(e.to_string()))?;
    if !names_chat || !answer.status().is_success() {
        return Ok(answer);
    }
    // The answer holds all chats, also those with groups. The caller gets its news by watching.
    let raw = axum::body::to_bytes(answer.into_body(), usize::MAX).await.map_err(|e| internal(e.to_string()))?;
    let mut json: Value = serde_json::from_slice(&raw).map_err(|e| internal(e.to_string()))?;
    if let Some(all) = json.as_object_mut() {
        all.remove("chat_state");
    }
    Ok(Json(json).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Method;

    #[test]
    fn a_device_reaches_chats_and_nothing_else() {
        let may = |m: Method, p: &str| may_ask(DeviceKind::Computer, &m, p).is_some();
        assert!(may(Method::POST, "/api/v1/chat/channels/bot:x/messages"));
        assert!(may(Method::POST, "/api/v1/chat/channels/bot:x/messages/cancel"));
        assert!(may(Method::GET, "/api/v1/chat/attachments/a.png"));
        for (method, path) in [
            (Method::POST, "/api/v1/chat/channels/bot:x@abc/messages"),
            (Method::GET, "/api/v1/chat/state"),
            (Method::PUT, "/api/v1/arbiter/settings"),
            (Method::GET, "/api/v1/devices"),
            (Method::POST, "/api/v1/devices/code"),
            (Method::POST, "/api/v1/projects/open"),
            (Method::POST, "/api/v1/chat/channels/bot:x/../../devices/code"),
        ] {
            assert!(!may(method.clone(), path), "{path}");
            assert!(may_ask(DeviceKind::Phone, &method, path).is_none(), "{path}");
        }
        let phone = |m: Method, p: &str| may_ask(DeviceKind::Phone, &m, p).is_some();
        let call = "/api/v1/voice/call";
        assert!(phone(Method::GET, call) && !may(Method::GET, call));
        assert!(!phone(Method::POST, call) && !phone(Method::PUT, call));
        for path in ["/api/v1/voice/call/test", "/api/v1/voice/test", "/api/v1/voice/transcribe",
            "/api/v1/voice/model", "/api/v1/voice/settings"] {
            assert!(!phone(Method::GET, path) && !phone(Method::POST, path));
        }
        let speech = "/api/v1/voice/speech";
        assert!(phone(Method::POST, speech) && !may(Method::POST, speech));
        assert!(!phone(Method::GET, speech) && !phone(Method::PUT, speech));
        assert!(!phone(Method::POST, "/api/v1/voice/settings"));
        assert!(phone(Method::POST, "/api/v1/chat/channels/bot:x/messages"));
        assert!(phone(Method::POST, "/api/v1/chat/channels/group:x/messages"));
        assert!(!may(Method::POST, "/api/v1/chat/channels/group:x/messages"), "a computer has its own groups");
        assert!(phone(Method::PUT, "/api/v1/reviews/3") && !may(Method::PUT, "/api/v1/reviews/3"));
        assert!(!phone(Method::DELETE, "/api/v1/reviews/3"));
        for (method, path) in [(Method::POST, "/api/v1/mail-drafts/3/send"), (Method::DELETE, "/api/v1/mail-drafts/3")] {
            assert!(phone(method.clone(), path) && !may(method, path), "only the user sends a mail of a Bot");
        }
        assert!(!phone(Method::POST, "/api/v1/mailboxes") && !phone(Method::POST, "/api/v1/connections"));
        assert!(!phone(Method::POST, "/api/v1/chat/reset"));
        assert!(!phone(Method::GET, "/api/v1/chat/channels/bot:x/context"));
    }
}
