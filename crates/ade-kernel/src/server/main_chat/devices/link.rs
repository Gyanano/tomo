//! Keeps the connection to one paired device and passes on what the user does in its chats.

use axum::body::Body;

use super::serve::{clean, News, PairRequest, WatchRequest, IDLE};
use super::*;

/// How long a look at the local network may take before Tailscale is tried.
const NEAR_LIMIT: Duration = Duration::from_millis(1500);
const FAR_LIMIT: Duration = Duration::from_secs(5);
/// On a detour, the local network is tried again this often.
const LOOK_NEAR: Duration = Duration::from_secs(20);
const SAVE_EVERY: Duration = Duration::from_secs(30);
const WAITS: [u64; 4] = [2, 4, 8, 15];
/// A lost answer is noticed after this, and the request goes out again.
const CALL_LIMIT: Duration = Duration::from_secs(10);
/// For a file of the largest size over a slow network.
pub(super) const FILE_LIMIT: Duration = Duration::from_secs(120);
/// An engine may be asked what fills its session.
const CONTEXT_LIMIT: Duration = Duration::from_secs(45);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Route {
    base: String,
    rank: u8,
}

impl Route {
    pub(super) fn kind(&self) -> &'static str {
        match self.rank {
            0 => "lan",
            1 => "tailscale",
            _ => "other",
        }
    }
}

/// 0 for the local network, 1 for Tailscale, 2 for others. Lower ones are tried first.
pub(super) fn rank(address: &str) -> u8 {
    let host = address.rsplit_once(':').map_or(address, |(host, _)| host);
    match host.parse::<std::net::Ipv4Addr>() {
        Ok(ip) if ip.is_private() || ip.is_loopback() => 0,
        Ok(ip) if ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64 => 1,
        _ => 2,
    }
}

fn http(devices: &Devices, print: &str) -> Result<reqwest::Client, String> {
    let config = tls::client(&devices.identity()?, print)?;
    reqwest::Client::builder()
        .use_preconfigured_tls(config)
        // A proxy cannot reach the local network, and need not know of it.
        .no_proxy()
        .http1_only()
        .connect_timeout(FAR_LIMIT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())
}

fn client_of(devices: &Devices, id: &str) -> Result<reqwest::Client, String> {
    if let Some(known) = lock(&devices.clients).get(id) {
        return Ok(known.clone());
    }
    let device = devices.device(id).ok_or("unknown device")?;
    let new = http(devices, &device.print)?;
    lock(&devices.clients).insert(id.to_string(), new.clone());
    Ok(new)
}

/// Finds an address that answers with the right certificate. A stranger gets an answer too.
async fn find(client: &reqwest::Client, addresses: &[String], ranks: std::ops::RangeInclusive<u8>) -> Option<Route> {
    for wanted in ranks {
        let limit = if wanted == 0 { NEAR_LIMIT } else { FAR_LIMIT };
        let mut looks = tokio::task::JoinSet::new();
        for address in addresses.iter().filter(|a| rank(a) == wanted) {
            let (client, base) = (client.clone(), format!("https://{address}"));
            looks.spawn(async move {
                let asked = client.get(format!("{base}/v1/hello")).timeout(limit).send().await;
                let there = asked.is_ok_and(|a| a.status() != StatusCode::SERVICE_UNAVAILABLE);
                there.then_some(Route { base, rank: wanted })
            });
        }
        while let Some(done) = looks.join_next().await {
            if let Ok(Some(route)) = done {
                return Some(route);
            }
        }
    }
    None
}

pub(super) async fn pair(devices: &Devices, invitation: &Invitation) -> Result<Card, HttpError> {
    let client = http(devices, &invitation.print).map_err(internal)?;
    let route = find(&client, &invitation.addresses, 0..=2).await;
    let route = route.ok_or((StatusCode::BAD_GATEWAY, "device_unreachable".to_string()))?;
    let ask = PairRequest { secret: invitation.secret.clone(), card: devices.card() };
    let answer = client.post(format!("{}/v1/pair", route.base)).json(&ask).timeout(FAR_LIMIT).send().await;
    let answer = answer.map_err(|_| (StatusCode::BAD_GATEWAY, "device_unreachable".to_string()))?;
    if answer.status() == StatusCode::FORBIDDEN {
        return Err(bad("code_invalid"));
    }
    let card: Card = answer.json().await.map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(clean(card))
}

/// Asks a device. If the way there is gone, another one is looked for.
pub(super) async fn call(
    devices: &Devices,
    id: &str,
    ask: impl Fn(&reqwest::Client, &str) -> reqwest::RequestBuilder,
) -> Result<reqwest::Response, String> {
    call_within(devices, id, CALL_LIMIT, ask).await
}

pub(super) async fn call_within(
    devices: &Devices,
    id: &str,
    limit: Duration,
    ask: impl Fn(&reqwest::Client, &str) -> reqwest::RequestBuilder,
) -> Result<reqwest::Response, String> {
    let client = client_of(devices, id)?;
    if let Some(route) = devices.condition(id).route {
        match ask(&client, &route.base).timeout(limit).send().await {
            Ok(answer) if answer.status() != StatusCode::SERVICE_UNAVAILABLE => return Ok(answer),
            Ok(_) => {}
            Err(e) => tracing::info!(device = %id, error = %e, "the way to a device is gone"),
        }
    }
    let addresses = devices.device(id).ok_or("unknown device")?.card.addresses;
    let route = find(&client, &addresses, 0..=2).await.ok_or("device_offline")?;
    let answer = ask(&client, &route.base).timeout(limit).send().await;
    answer.map_err(|_| "device_offline".to_string())
}

/// Follows a device until it is unpaired.
pub(super) async fn keep(pool: RepoPool, id: String) {
    let devices = &pool.main_chats.devices;
    let mut failures = 0usize;
    let mut saved = Instant::now();
    loop {
        let (Ok(client), Some(device)) = (client_of(devices, &id), devices.device(&id)) else { return };
        let Some(mut route) = find(&client, &device.card.addresses, 0..=2).await else {
            if devices.set_state(&id, LinkState::Offline, None) {
                devices.save_seen(&id);
                pool.main_chats.changed();
            }
            let wait = Duration::from_secs(WAITS[failures.min(WAITS.len() - 1)]);
            failures += 1;
            let _ = tokio::time::timeout(wait, devices.changed.notified()).await;
            continue;
        };
        failures = 0;
        let mut looked = Instant::now();
        loop {
            match watch(&pool, &client, &id, &route).await {
                Ok(true) => pool.main_chats.changed(),
                Ok(false) => {}
                Err(Lost::Unpaired) => {
                    if devices.set_state(&id, LinkState::Unpaired, None) {
                        pool.main_chats.changed();
                    }
                    let _ = tokio::time::timeout(Duration::from_secs(60), devices.changed.notified()).await;
                    break;
                }
                Err(Lost::Network) => {
                    devices.drop_route(&id);
                    break;
                }
            }
            if saved.elapsed() > SAVE_EVERY {
                saved = Instant::now();
                devices.save_seen(&id);
            }
            if route.rank > 0 && looked.elapsed() > LOOK_NEAR {
                looked = Instant::now();
                let addresses = devices.device(&id).map(|d| d.card.addresses).unwrap_or_default();
                if let Some(near) = find(&client, &addresses, 0..=0).await {
                    tracing::info!(device = %id, "back in the local network");
                    route = near;
                }
            }
        }
    }
}

enum Lost {
    Network,
    Unpaired,
}

/// Waits for news. Returns whether there were some.
async fn watch(pool: &RepoPool, client: &reqwest::Client, id: &str, route: &Route) -> Result<bool, Lost> {
    let devices = &pool.main_chats.devices;
    let has = {
        let seen = lock(&devices.seen);
        let seen = seen.get(id);
        let chats = seen.into_iter().flat_map(|s| &s.chats);
        let mut has: BTreeMap<String, String> = chats.map(|(c, (digest, _))| (c.clone(), digest.clone())).collect();
        if let Some(seen) = seen {
            has.insert("bots".to_string(), seen.mark.clone());
            has.insert("orders".to_string(), seen.orders_mark.clone());
        }
        has
    };
    // On a new way, any answer shows that the device is there.
    let wait = devices.condition(id).route.as_ref() == Some(route);
    let ask = WatchRequest { card: devices.card(), has, wait, route: Some(route.kind().to_string()), tail: None, idle_s: None, groups: false };
    let sent = client.post(format!("{}/v1/watch", route.base)).json(&ask).timeout(IDLE + Duration::from_secs(4));
    let answer = sent.send().await.map_err(|_| Lost::Network)?;
    if answer.status() == StatusCode::FORBIDDEN {
        return Err(Lost::Unpaired);
    }
    if !answer.status().is_success() {
        return Err(Lost::Network);
    }
    let news: News = answer.json().await.map_err(|e| {
        tracing::warn!(device = %id, error = %e, "news of a device are unreadable");
        Lost::Network
    })?;
    devices.learn(id, &clean(news.card));
    let mut changed = devices.set_state(id, LinkState::Online, Some(route.clone()));
    if let Some((_, orders)) = &news.orders {
        orders::learn(pool, id, orders.clone()).await;
    }
    if let Some((_, bots)) = &news.bots {
        fetch_avatars(client, route, bots).await;
    }
    {
        let mut all = lock(&devices.seen);
        let seen = all.entry(id.to_string()).or_default();
        changed |= news.bots.is_some() || news.orders.is_some() || !news.chats.is_empty() || seen.chats.len() != news.all.len();
        if let Some((mark, bots)) = news.bots {
            (seen.mark, seen.bots) = (mark, bots);
        }
        if let Some((mark, _)) = news.orders {
            seen.orders_mark = mark;
        }
        seen.projects = news.projects;
        seen.chats.extend(news.chats);
        seen.chats.retain(|channel, _| news.all.contains(channel));
    }
    devices.news.notify_waiters();
    Ok(changed)
}

/// Pictures that the user uploaded there. Their names are digests, so they fit in with those here.
async fn fetch_avatars(client: &reqwest::Client, route: &Route, bots: &[Value]) {
    for file in bots.iter().filter_map(|b| b["avatar"].as_str()?.strip_prefix("custom:")) {
        if let Err(e) = crate::server::keep_custom_avatar(file, || async {
            let url = format!("{}/api/v1/avatars/{file}", route.base);
            let answer = client.get(url).timeout(FILE_LIMIT).send().await.map_err(|e| e.to_string())?;
            answer.error_for_status().map_err(|e| e.to_string())?.bytes().await.map_err(|e| e.to_string())
        })
        .await
        {
            tracing::info!(error = %e, "the picture of a Bot did not arrive");
        }
    }
}

/// Passes requests for the chats of other devices on to them.
pub(crate) async fn route_remote(
    State(pool): State<RepoPool>,
    req: Request,
    next: axum::middleware::Next,
) -> Response {
    let path = req.uri().path().to_string();
    let Some(rest) = path.strip_prefix("/api/v1/chat/") else { return next.run(req).await };
    let named = rest.strip_prefix("channels/").and_then(|r| r.split('/').next());
    let named = named.map(|c| c.replace("%3A", ":").replace("%40", "@"));
    let in_body = matches!(rest, "compact" | "reset" | "restore-context");
    if !in_body && !named.as_deref().is_some_and(|c| split_remote(c).is_some()) {
        if let Some(file) = rest.strip_prefix("attachments/").filter(|_| req.method() == "GET") {
            let headers = req.headers().clone();
            let file = file.to_string();
            let answer = next.run(req).await;
            if answer.status() == StatusCode::NOT_FOUND && crate::multi_repo::verify_pool_arbiter_request(&headers, &pool).is_ok() {
                return attachment(&pool, &file).await.unwrap_or(answer);
            }
            return answer;
        }
        return next.run(req).await;
    }
    let (parts, body) = req.into_parts();
    let Ok(body) = axum::body::to_bytes(body, MAX_CHAT_MESSAGE_BYTES * 2 + 64 * 1024).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let mut json: Value = serde_json::from_slice(&body).unwrap_or_default();
    let channel = named.or_else(|| json["channel_id"].as_str().map(str::to_string)).unwrap_or_default();
    let Some((there, id)) = split_remote(&channel) else {
        return next.run(Request::from_parts(parts, Body::from(body))).await;
    };
    if let Err(e) = crate::multi_repo::verify_pool_arbiter_request(&parts.headers, &pool) {
        return e.into_response();
    }
    if in_body {
        json["channel_id"] = json!(there);
    }
    let tail = rest.strip_prefix("channels/").and_then(|r| r.split_once('/')).map(|(_, tail)| tail);
    let to = match tail {
        Some(tail) => format!("/api/v1/chat/channels/{there}/{tail}"),
        None => path.clone(),
    };
    match send_on(&pool, id, &parts.method, &to, json).await {
        Ok(answer) if in_body && answer.status().is_success() => {
            // The app expects the new state of its chats with these.
            let raw = axum::body::to_bytes(answer.into_body(), MAX_CHAT_ATTACHMENT_BYTES).await;
            let mut json: Value = raw.ok().and_then(|r| serde_json::from_slice(&r).ok()).unwrap_or_default();
            json["chat_state"] = app_state(&pool).await;
            Json(json).into_response()
        }
        Ok(answer) => answer,
        Err(e) => (StatusCode::BAD_GATEWAY, e).into_response(),
    }
}

async fn send_on(
    pool: &RepoPool,
    id: &str,
    method: &axum::http::Method,
    to: &str,
    mut json: Value,
) -> Result<Response, String> {
    let main = &pool.main_chats;
    let devices = &main.devices;
    if to.ends_with("/messages") {
        for a in json["attachments"].as_array().into_iter().flatten() {
            let file = a["file"].as_str().unwrap_or_default();
            send_file(main, id, file, a["filename"].as_str().unwrap_or(file)).await?;
        }
        // The same ID on every try, so a message arrives once.
        json["device"] = json!({ "request": random_hex(12)? });
    }
    let news = devices.news.notified();
    let limit = if to.ends_with("/context") { CONTEXT_LIMIT } else { CALL_LIMIT };
    let answer = call_within(devices, id, limit, |http, base| {
        let ask = http.request(method.clone(), format!("{base}{to}"));
        if method == "GET" { ask } else { ask.json(&json) }
    })
    .await?;
    let status = answer.status();
    let kind = answer.headers().get(header::CONTENT_TYPE).cloned();
    let body = answer.bytes().await.map_err(|e| e.to_string())?;
    if status.is_success() && method != "GET" {
        // The app looks at the chat next. The change should be there by then.
        let _ = tokio::time::timeout(Duration::from_millis(800), news).await;
    }
    let mut back = (status, body).into_response();
    if let Some(kind) = kind {
        back.headers_mut().insert(header::CONTENT_TYPE, kind);
    }
    Ok(back)
}

async fn send_file(main: &MainChats, id: &str, file: &str, name: &str) -> Result<(), String> {
    let kept = read_attachment(&main.files, file);
    let kind = kept.headers().get(header::CONTENT_TYPE).cloned();
    if !kept.status().is_success() {
        return Err("the attachment is gone".to_string());
    }
    let bytes = axum::body::to_bytes(kept.into_body(), MAX_CHAT_ATTACHMENT_BYTES).await.map_err(|e| e.to_string())?;
    let encoded: String = name.bytes().map(|b| format!("%{b:02X}")).collect();
    let answer = call_within(&main.devices, id, FILE_LIMIT, |http, base| {
        let ask = http.post(format!("{base}/api/v1/chat/attachments")).header("x-tomo-filename", encoded.as_str());
        let ask = kind.iter().fold(ask, |ask, kind| ask.header(header::CONTENT_TYPE, kind.clone()));
        ask.body(bytes.clone())
    })
    .await?;
    answer.error_for_status().map(|_| ()).map_err(|e| e.to_string())
}

/// Fetches a file of a chat that lives on another device, and keeps it.
async fn attachment(pool: &RepoPool, file: &str) -> Option<Response> {
    let main = &pool.main_chats;
    let shown = {
        let seen = lock(&main.devices.seen);
        let quoted = format!("\"{file}\"");
        seen.iter().find(|(_, s)| s.chats.values().any(|(_, c)| c["messages"].to_string().contains(&quoted))).map(|(id, _)| id.clone())
    }?;
    let answer = call_within(&main.devices, &shown, FILE_LIMIT, |http, base| http.get(format!("{base}/api/v1/chat/attachments/{file}"))).await.ok()?;
    let answer = answer.error_for_status().ok()?;
    let mut headers = HeaderMap::new();
    if let Some(kind) = answer.headers().get(header::CONTENT_TYPE) {
        headers.insert(header::CONTENT_TYPE, kind.clone());
    }
    headers.insert("x-tomo-filename", file.parse().ok()?);
    let kept = store_attachment(&main.files, &headers, answer.bytes().await.ok()?).await.ok()?;
    (kept.0.file == file).then(|| read_attachment(&main.files, file))
}
