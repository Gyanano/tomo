//! Links the Tomo of this computer with those on the user's other devices, as equals.
//!
//! Each device keeps its own Bots, chats and memory. A paired device shows the chats of the others
//! and passes on what the user writes there; nothing is copied, apart from what it showed last. In
//! the app such a chat is `bot:<id>@<device>`. The devices talk directly, in the local network or
//! over Tailscale, and know each other by their certificates (see `tls`).

mod link;
pub(super) mod orders;
pub(super) mod phone;
mod serve;
mod tls;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde_json::{json, Value};
use tokio::sync::Notify;

use super::im::lock;
use super::*;
use crate::chat::FromDevice;
pub(crate) use link::route_remote;

const FILE: &str = "devices.json";
const FIRST_PORT: u16 = 47_611;
const PORTS: u16 = 20;
const CODE_PREFIX: &str = "tomo1.";
const CODE_LIVES_MS: u64 = 10 * 60_000;
/// Tasks of other devices get IDs of their own here, apart by this much.
const RUNS_APART: u64 = 1_000_000_000;

/// A phone that did not come by for this long is forgotten. It may be lost.
const PHONE_FORGOTTEN_MS: u64 = 30 * 24 * 60 * 60_000;

/// A phone has no Bots of its own and is never called. It may decide what the user can decide at
/// the computer, which no other computer may.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DeviceKind {
    #[default]
    Computer,
    Phone,
}

/// What a device tells about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Card {
    /// Settled when the device is paired.
    kind: DeviceKind,
    name: String,
    os: String,
    version: String,
    /// `ip:port` in the local network and in Tailscale.
    addresses: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Device {
    /// SHA-256 of its certificate.
    print: String,
    card: Card,
    /// Sets the IDs of its tasks apart. Never used again for another device.
    slot: u64,
    paired_at_ms: u64,
    /// When a phone was last here, to the hour.
    #[serde(default)]
    seen_at_ms: u64,
}

impl Device {
    fn is_phone(&self) -> bool {
        self.card.kind == DeviceKind::Phone
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Book {
    on: bool,
    name: String,
    /// Certificate and key of this device, in Base64.
    cert: String,
    key: String,
    port: u16,
    slots: u64,
    /// Folder of the copy of a project of another device, by device and path there.
    copies: BTreeMap<String, String>,
    /// Keyed by the first characters of the fingerprint.
    devices: BTreeMap<String, Device>,
}

/// What another device showed last. Kept on disk, so that its chats can be read while it is off.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Seen {
    bots: Vec<Value>,
    /// Digest of `bots`.
    mark: String,
    /// Digest of the news about the tasks that were ordered there. A restart asks for all again.
    #[serde(skip)]
    orders_mark: String,
    /// Names of the projects there.
    projects: Vec<String>,
    /// Digest and content by channel.
    chats: BTreeMap<String, (String, Value)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum LinkState {
    #[default]
    Connecting,
    Online,
    Offline,
    /// The other device no longer knows this one.
    Unpaired,
}

/// A Bot of a paired device, for the Bots here.
#[derive(Clone, Debug)]
pub(super) struct FarBot {
    /// `bot@device`
    pub(super) id: String,
    pub(super) name: String,
    pub(super) role: String,
    pub(super) driver: String,
    /// ID over there.
    pub(super) bot: String,
    pub(super) device: String,
    pub(super) device_name: String,
    pub(super) online: bool,
    pub(super) projects: Vec<String>,
}

#[derive(Clone, Default)]
struct Condition {
    state: LinkState,
    since_ms: u64,
    route: Option<link::Route>,
    /// How that device gets here. A firewall may close one way and leave the other open.
    their_route: Option<&'static str>,
    /// Until when a phone that says nothing more counts as connected.
    until_ms: u64,
}

struct Code {
    secret: String,
    kind: DeviceKind,
    until_ms: u64,
}

/// Content of a pairing code. Whoever holds it can pair once within ten minutes.
#[derive(Serialize, Deserialize)]
struct Invitation {
    #[serde(rename = "p")]
    print: String,
    #[serde(rename = "s")]
    secret: String,
    #[serde(rename = "a")]
    addresses: Vec<String>,
}

impl Invitation {
    fn write(&self) -> Result<String, String> {
        let raw = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        Ok(format!("{CODE_PREFIX}{}", URL_SAFE_NO_PAD.encode(raw)))
    }

    fn read(code: &str) -> Option<Self> {
        let clean: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        let raw = URL_SAFE_NO_PAD.decode(clean.strip_prefix(CODE_PREFIX)?).ok()?;
        let read: Self = serde_json::from_slice(&raw).ok()?;
        (read.print.len() == 64 && !read.addresses.is_empty()).then_some(read)
    }
}

pub(super) struct Devices {
    dir: PathBuf,
    book: std::sync::Mutex<Book>,
    code: std::sync::Mutex<Option<Code>>,
    seen: std::sync::Mutex<BTreeMap<String, Seen>>,
    conditions: std::sync::Mutex<BTreeMap<String, Condition>>,
    clients: std::sync::Mutex<BTreeMap<String, reqwest::Client>>,
    /// Tasks for other devices that something is being done for right now.
    tending: std::sync::Mutex<BTreeSet<u64>>,
    /// Files that a device may fetch, by digest.
    offers: std::sync::Mutex<BTreeMap<String, (String, PathBuf)>>,
    /// Held while a task of another device is taken in.
    placing: Mutex<()>,
    /// Something in the book or the network changed.
    changed: Notify,
    /// News of another device arrived.
    news: Notify,
}

fn random_hex(bytes: usize) -> Result<String, String> {
    let mut raw = vec![0u8; bytes];
    getrandom::fill(&mut raw).map_err(|e| e.to_string())?;
    Ok(hex::encode(raw))
}

fn id_of(print: &str) -> String {
    print.chars().take(12).collect()
}

/// `bot:x@device` → `(bot:x, device)`
pub(super) fn split_remote(channel: &str) -> Option<(&str, &str)> {
    channel.starts_with("bot:").then(|| channel.rsplit_once('@')).flatten()
}

fn computer_name() -> String {
    #[cfg(target_os = "macos")]
    let named = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    #[cfg(not(target_os = "macos"))]
    let named = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).ok();
    clean_name(&named.unwrap_or_default()).unwrap_or_else(|| "Tomo".to_string())
}

fn clean_name(name: &str) -> Option<String> {
    let clean: String = name.trim().chars().filter(|c| !c.is_control()).take(40).collect();
    (!clean.is_empty()).then_some(clean)
}

/// Addresses at which other devices can reach this one.
fn own_addresses(port: u16) -> Vec<String> {
    // Tests put a relay in between that they can cut.
    if let Ok(set) = std::env::var("TOMO_DEVICE_ADDRESSES") {
        return set.split(',').map(str::trim).filter(|a| !a.is_empty()).map(str::to_string).collect();
    }
    let all = if_addrs::get_if_addrs().unwrap_or_default();
    let mut found: Vec<std::net::Ipv4Addr> = all
        .into_iter()
        .filter_map(|i| match i.ip() {
            std::net::IpAddr::V4(ip) => Some(ip),
            std::net::IpAddr::V6(_) => None,
        })
        // 198.18.0.0/15 belongs to proxies that play a network card.
        .filter(|ip| !ip.is_loopback() && !ip.is_link_local() && !(ip.octets()[0] == 198 && ip.octets()[1] & 0xfe == 18))
        .collect();
    found.sort_by_key(|ip| link::rank(&ip.to_string()));
    found.dedup();
    found.into_iter().map(|ip| format!("{ip}:{port}")).collect()
}

impl Devices {
    pub(super) fn load(dir: &FsPath) -> Self {
        let book: Book = match std::fs::read(dir.join(FILE)) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|e| {
                tracing::error!(error = %e, "the list of paired devices is unreadable");
                Book::default()
            }),
            Err(_) => Book::default(),
        };
        let own = dir.join("devices");
        let seen = book.devices.keys().filter_map(|id| {
            let raw = std::fs::read(own.join(format!("{id}.json"))).ok()?;
            Some((id.clone(), serde_json::from_slice(&raw).ok()?))
        });
        Self {
            seen: std::sync::Mutex::new(seen.collect()),
            dir: dir.to_path_buf(),
            book: std::sync::Mutex::new(book),
            code: std::sync::Mutex::default(),
            conditions: std::sync::Mutex::default(),
            clients: std::sync::Mutex::default(),
            tending: std::sync::Mutex::default(),
            offers: std::sync::Mutex::default(),
            placing: Mutex::default(),
            changed: Notify::new(),
            news: Notify::new(),
        }
    }

    fn change<T>(&self, change: impl FnOnce(&mut Book) -> T) -> T {
        let mut book = lock(&self.book);
        let out = change(&mut book);
        let saved = serde_json::to_vec_pretty(&*book)
            .map_err(|e| e.to_string())
            .and_then(|raw| crate::memory::write_regular_atomic(&self.dir, FILE, &raw));
        if let Err(e) = saved {
            tracing::error!(error = %e, "failed to save the paired devices");
        }
        drop(book);
        self.changed.notify_waiters();
        out
    }

    /// Certificate of this device. The first use makes one.
    fn identity(&self) -> Result<tls::Identity, String> {
        // The listener and the app may both be the first to need it.
        static MAKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _making = lock(&MAKING);
        let plain = |text: &str| URL_SAFE_NO_PAD.decode(text).ok().filter(|b| !b.is_empty());
        {
            let book = lock(&self.book);
            if let (Some(cert), Some(key)) = (plain(&book.cert), plain(&book.key)) {
                return Ok(tls::Identity { cert, key });
            }
        }
        let new = tls::Identity::new()?;
        self.change(|book| {
            book.cert = URL_SAFE_NO_PAD.encode(&new.cert);
            book.key = URL_SAFE_NO_PAD.encode(&new.key);
        });
        Ok(new)
    }

    fn turn_on(&self) {
        self.change(|book| {
            book.on = true;
            if book.name.is_empty() {
                book.name = computer_name();
            }
        });
    }

    fn card(&self) -> Card {
        let book = lock(&self.book);
        Card {
            kind: DeviceKind::Computer,
            name: book.name.clone(),
            os: std::env::consts::OS.to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            addresses: if book.on && book.port > 0 { own_addresses(book.port) } else { Vec::new() },
        }
    }

    fn device(&self, id: &str) -> Option<Device> {
        lock(&self.book).devices.get(id).cloned()
    }

    fn pair(&self, print: &str, card: Card) -> String {
        let id = id_of(print);
        lock(&self.clients).remove(&id);
        lock(&self.conditions).remove(&id);
        self.change(|book| {
            let slot = book.devices.get(&id).map(|d| d.slot).unwrap_or_else(|| {
                book.slots += 1;
                book.slots
            });
            let device = Device { print: print.to_string(), card, slot, paired_at_ms: now_ms(), seen_at_ms: now_ms() };
            book.devices.insert(id.clone(), device);
        });
        tracing::info!(device = %id, "a device was paired");
        id
    }

    fn forget(&self, id: &str) -> Option<Device> {
        let gone = self.change(|book| book.devices.remove(id));
        lock(&self.seen).remove(id);
        lock(&self.conditions).remove(id);
        lock(&self.clients).remove(id);
        let _ = std::fs::remove_file(self.dir.join("devices").join(format!("{id}.json")));
        gone
    }

    /// Keeps the name and addresses that a device tells. What kind it is does not change.
    fn learn(&self, id: &str, card: &Card) {
        let Some(known) = self.device(id) else { return };
        let card = Card { kind: known.card.kind, ..card.clone() };
        if known.card != card {
            self.change(|book| {
                if let Some(device) = book.devices.get_mut(id) {
                    device.card = card;
                }
            });
        }
    }

    /// A phone waits here for news for at most `wait`.
    fn phone_is_here(&self, id: &str, wait: Duration) {
        let now = now_ms();
        {
            let mut all = lock(&self.conditions);
            let known = all.entry(id.to_string()).or_default();
            if known.until_ms < now {
                known.since_ms = now;
            }
            known.until_ms = now + wait.as_millis() as u64 + 10_000;
        }
        if self.device(id).is_some_and(|d| d.seen_at_ms + 60 * 60_000 < now) {
            self.change(|book| {
                if let Some(device) = book.devices.get_mut(id) {
                    device.seen_at_ms = now;
                }
            });
        }
    }

    fn condition(&self, id: &str) -> Condition {
        lock(&self.conditions).get(id).cloned().unwrap_or_default()
    }

    /// Returns whether the state changed.
    fn set_state(&self, id: &str, state: LinkState, route: Option<link::Route>) -> bool {
        let mut all = lock(&self.conditions);
        let known = all.entry(id.to_string()).or_default();
        let changed = known.state != state || known.route != route;
        if known.state != state || known.since_ms == 0 {
            known.since_ms = now_ms();
        }
        known.state = state;
        known.route = route;
        changed
    }

    fn reached_by(&self, id: &str, route: Option<&str>) {
        let route = ["lan", "tailscale", "other"].into_iter().find(|r| Some(*r) == route);
        lock(&self.conditions).entry(id.to_string()).or_default().their_route = route;
    }

    /// The way there does not answer any more. Whether the device is gone shows the next look.
    fn drop_route(&self, id: &str) {
        if let Some(known) = lock(&self.conditions).get_mut(id) {
            known.route = None;
        }
    }

    fn save_seen(&self, id: &str) {
        let Some(raw) = lock(&self.seen).get(id).and_then(|s| serde_json::to_vec(s).ok()) else { return };
        let dir = self.dir.join("devices");
        if let Err(e) = crate::memory::write_regular_atomic(&dir, &format!("{id}.json"), &raw) {
            tracing::warn!(error = %e, "cannot keep the chats of another device");
        }
    }

    /// Finds a Bot of another device by its ID there with `@device`, or by a name that only one has.
    pub(super) fn far_bot(&self, wanted: &str) -> Option<FarBot> {
        let all = self.far_bots();
        let by_id = all.iter().find(|b| b.id == wanted);
        let mut named = all.iter().filter(|b| b.name == wanted);
        by_id.or_else(|| named.next().filter(|_| named.next().is_none())).cloned()
    }

    pub(super) fn far_bots(&self) -> Vec<FarBot> {
        let book = lock(&self.book);
        let seen = lock(&self.seen);
        let mut out = Vec::new();
        for (id, device) in book.devices.iter().filter(|_| book.on) {
            let online = self.condition(id).state == LinkState::Online;
            let Some(seen) = seen.get(id) else { continue };
            for bot in &seen.bots {
                let text = |key: &str| bot[key].as_str().unwrap_or_default().to_string();
                out.push(FarBot {
                    id: format!("{}@{id}", text("id")),
                    name: text("name"),
                    role: text("role"),
                    driver: text("driver"),
                    bot: text("id"),
                    device: id.clone(),
                    device_name: device.card.name.clone(),
                    online,
                    projects: seen.projects.clone(),
                });
            }
        }
        out
    }

    /// Adds the chats of the other devices to the state of the app.
    pub(super) fn add_chats(&self, state: &mut Value) {
        let devices = lock(&self.book).devices.clone();
        let seen = lock(&self.seen).clone();
        for (id, seen) in &seen {
            let Some(device) = devices.get(id) else { continue };
            let online = self.condition(id).state == LinkState::Online;
            for (channel, (_, chat)) in &seen.chats {
                add_chat(state, id, device, online, channel, chat.clone());
            }
        }
    }

    fn view(&self) -> Value {
        let print = self.identity().map(|i| i.print()).unwrap_or_default();
        let (card, code) = (self.card(), lock(&self.code).as_ref().map(|c| c.until_ms));
        let book = lock(&self.book);
        let seen = lock(&self.seen);
        let devices: Vec<Value> = book.devices.iter().map(|(id, device)| {
            let Condition { mut state, mut since_ms, route, their_route, until_ms } = self.condition(id);
            if device.is_phone() {
                let here = until_ms > now_ms();
                state = if here { LinkState::Online } else { LinkState::Offline };
                if !here {
                    since_ms = until_ms.max(device.seen_at_ms);
                }
            }
            let mut bots = seen.get(id).map(|s| s.bots.clone()).unwrap_or_default();
            for bot in &mut bots {
                far(&mut bot["id"], id);
            }
            json!({
                "id": id, "kind": device.card.kind, "name": device.card.name, "os": device.card.os, "bots": bots,
                "state": state, "since_ms": since_ms, "paired_at_ms": device.paired_at_ms,
                "route": route.map(|r| r.kind()), "their_route": their_route,
            })
        }).collect();
        json!({
            "on": book.on, "id": id_of(&print), "name": book.name, "addresses": card.addresses,
            "code_until_ms": code, "devices": devices,
        })
    }
}

/// Marks an ID as one of another device.
fn far(value: &mut Value, device: &str) {
    if let Some(id) = value.as_str() {
        *value = json!(format!("{id}@{device}"));
    }
}

fn add_chat(state: &mut Value, id: &str, device: &Device, online: bool, channel: &str, mut chat: Value) {
    let here = format!("{channel}@{id}");
    let run_here = |n: &Value| n.as_u64().map(|n| device.slot * RUNS_APART + n);
    let mut messages = chat["messages"].take();
    for m in messages.as_array_mut().into_iter().flatten() {
        m["channel_id"] = json!(here);
        far(&mut m["bot_id"], id);
        for run in m["runs"].as_array_mut().into_iter().flatten() {
            *run = json!(run_here(run));
        }
        let blocks = m["cards"].as_array_mut().into_iter().flatten().filter_map(|c| c["blocks"].as_array_mut()).flatten();
        for step in blocks.filter_map(|b| b["items"].as_array_mut()).flatten() {
            if let Some(n) = step.get("task").and_then(&run_here) {
                step["task"] = json!(n);
            }
        }
    }
    state["messages"][&here] = messages;
    let mut live = chat["live"].take();
    if online && live.is_object() {
        far(&mut live["bot_id"], id);
        state["live"][&here] = live;
    }
    for (from, to) in [("queued", "queued"), ("budget", "channel_budgets"), ("floor", "channel_context_floor")] {
        let part = chat[from].take();
        if !part.is_null() && (online || from != "queued") {
            state[to][&here] = part;
        }
    }
    let mut runs = chat["runs"].take();
    for run in runs.as_array_mut().into_iter().flatten() {
        let Some(n) = run_here(&run["id"]) else { continue };
        run["id"] = json!(n);
        run["channel_id"] = json!(here);
        run["device"] = json!(device.card.name);
        far(&mut run["bot_id"], id);
        far(&mut run["lead_bot_id"], id);
        state["runs"][n.to_string()] = run.take();
    }
}

pub(super) async fn run(pool: RepoPool) {
    let devices = &pool.main_chats.devices;
    let kept = crate::server::parcels_of(&pool.settings_path);
    tokio::task::spawn_blocking(move || kept.tidy());
    let mut server: Option<(tokio::task::JoinHandle<()>, tokio::sync::watch::Sender<()>)> = None;
    let mut links: BTreeMap<String, (u64, tokio::task::JoinHandle<()>)> = BTreeMap::new();
    while !pool.shutting_down.load(Ordering::SeqCst) {
        let (on, known, lost) = {
            let book = lock(&devices.book);
            let computers = book.devices.iter().filter(|(_, d)| !d.is_phone());
            let long_ago = now_ms().saturating_sub(PHONE_FORGOTTEN_MS);
            let lost = book.devices.iter().filter(|(_, d)| d.is_phone() && d.seen_at_ms < long_ago);
            (
                book.on,
                computers.map(|(id, d)| (id.clone(), d.paired_at_ms)).collect::<BTreeMap<_, _>>(),
                lost.map(|(id, _)| id.clone()).collect::<Vec<_>>(),
            )
        };
        for id in lost {
            tracing::info!(device = %id, "forgot a phone that has not been here for a month");
            devices.forget(&id);
            pool.main_chats.changed();
        }
        server = server.filter(|(task, _)| on && !task.is_finished());
        if on && server.is_none() {
            match serve::start(&pool).await {
                Ok(started) => server = Some(started),
                Err(e) => tracing::error!(error = %e, "cannot listen for other devices"),
            }
        }
        links.retain(|id, (paired_at, task)| {
            let same = on && known.get(id) == Some(paired_at) && !task.is_finished();
            if !same {
                task.abort();
            }
            same
        });
        for (id, paired_at) in known.iter().filter(|_| on) {
            if !links.contains_key(id) {
                let task = tokio::spawn(link::keep(pool.clone(), id.clone()));
                links.insert(id.clone(), (*paired_at, task));
            }
        }
        let _ = tokio::time::timeout(Duration::from_secs(1), devices.changed.notified()).await;
    }
    for id in links.keys() {
        devices.save_seen(id);
    }
    // Tomo ends: nobody waits for open requests any more.
    if let Some((task, _)) = &server {
        task.abort();
    }
    for (_, task) in links.into_values() {
        task.abort();
    }
}

fn bad(words: &str) -> HttpError {
    (StatusCode::BAD_REQUEST, words.to_string())
}

pub(crate) async fn list_devices(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    Ok(Json(pool.main_chats.devices.view()))
}

#[derive(Deserialize)]
pub(crate) struct ChangeDevices {
    on: Option<bool>,
    name: Option<String>,
}

pub(crate) async fn change_devices(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<ChangeDevices>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let devices = &pool.main_chats.devices;
    if let Some(name) = req.name {
        let name = clean_name(&name).ok_or_else(|| bad("the name is empty"))?;
        devices.change(|book| book.name = name);
    }
    match req.on {
        Some(true) => devices.turn_on(),
        Some(false) => {
            *lock(&devices.code) = None;
            devices.change(|book| book.on = false);
            lock(&devices.conditions).clear();
        }
        None => {}
    }
    pool.main_chats.changed();
    Ok(Json(devices.view()))
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct InviteDevice {
    /// The code is for a phone. A computer cannot use it, and a phone no other.
    phone: bool,
}

/// Makes a code with which one other device can be paired.
pub(crate) async fn invite_device(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<InviteDevice>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let devices = &pool.main_chats.devices;
    let print = devices.identity().map_err(internal)?.print();
    devices.turn_on();
    // The first time, the listener needs a moment to find its port.
    for _ in 0..30 {
        if lock(&devices.book).port > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let addresses = devices.card().addresses;
    if addresses.is_empty() {
        return Err((StatusCode::CONFLICT, "this device has no network".to_string()));
    }
    let secret = random_hex(16).map_err(internal)?;
    let until_ms = now_ms() + CODE_LIVES_MS;
    let kind = if req.phone { DeviceKind::Phone } else { DeviceKind::Computer };
    *lock(&devices.code) = Some(Code { secret: secret.clone(), kind, until_ms });
    let code = Invitation { print, secret, addresses }.write().map_err(internal)?;
    let qr = req.phone.then(|| super::im::qr_picture(&code));
    Ok(Json(json!({ "code": code, "qr": qr, "until_ms": until_ms })))
}

#[derive(Deserialize)]
pub(crate) struct JoinDevice {
    code: String,
}

/// Pairs with the device that made `code`.
pub(crate) async fn join_device(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<JoinDevice>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let devices = &pool.main_chats.devices;
    let invitation = Invitation::read(&req.code).ok_or_else(|| bad("code_unreadable"))?;
    if invitation.print == devices.identity().map_err(internal)?.print() {
        return Err(bad("code_own"));
    }
    devices.turn_on();
    for _ in 0..30 {
        if lock(&devices.book).port > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let card = link::pair(devices, &invitation).await?;
    let id = devices.pair(&invitation.print, card);
    pool.main_chats.changed();
    Ok(Json(json!({ "id": id, "devices": devices.view() })))
}

pub(crate) async fn forget_device(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let devices = &pool.main_chats.devices;
    // It is told while the connection is still known. What counts is that this side forgets it.
    let told = link::call(devices, &id, |http, base| http.post(format!("{base}/v1/unpair")));
    let _ = tokio::time::timeout(Duration::from_secs(3), told).await;
    devices.forget(&id).ok_or((StatusCode::NOT_FOUND, "unknown device".to_string()))?;
    pool.main_chats.changed();
    Ok(Json(devices.view()))
}

#[cfg(test)]
mod tests;
