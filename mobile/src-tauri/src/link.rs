//! The link of the phone to the computers of the user.
//!
//! A phone is a device without Bots: it connects to each computer directly, in the local network or
//! over Tailscale, and both know each other by their certificates. What a computer showed last is
//! kept, so that it can be read without a connection. Android runs this twice, once for the page and
//! once for the service in the background.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Notify;

use crate::tls;

mod call;

const BOOK: &str = "link.json";
const NEAR_LIMIT: Duration = Duration::from_millis(1500);
const FAR_LIMIT: Duration = Duration::from_secs(5);
/// On a detour, the local network is tried again this often.
const LOOK_NEAR: Duration = Duration::from_secs(20);
const SAVE_EVERY: Duration = Duration::from_secs(10);
const WAITS: [u64; 4] = [1, 3, 8, 15];
const CALL_LIMIT: Duration = Duration::from_secs(10);
const FILE_LIMIT: Duration = Duration::from_secs(90);
/// Messages of a chat that are kept and asked for.
pub const TAIL: usize = 50;

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a device tells about itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Card {
    pub kind: String,
    pub name: String,
    pub os: String,
    pub version: String,
    pub addresses: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Computer {
    print: String,
    card: Card,
}

/// Certificate of this phone, and the computers that it is paired with.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Book {
    name: String,
    cert: String,
    key: String,
    computers: BTreeMap<String, Computer>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Connecting,
    Online,
    Offline,
    /// The computer does not know this phone any more.
    Unpaired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Route {
    base: String,
    rank: u8,
}

impl Route {
    fn kind(&self) -> &'static str {
        ["lan", "tailscale", "other"][usize::from(self.rank.min(2))]
    }
}

/// A part of what a computer shows, with the count of changes at which it came.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Part {
    #[serde(skip)]
    at: u64,
    mark: String,
    value: Value,
}

/// What a computer showed last.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Seen {
    #[serde(skip)]
    state: State,
    #[serde(skip)]
    route: Option<Route>,
    /// Somebody sits at the computer.
    #[serde(skip)]
    at_desk: bool,
    /// Since when it is as it is.
    #[serde(skip)]
    since_ms: u64,
    /// When it last answered.
    heard_ms: u64,
    bots: Part,
    tasks: Part,
    chats: BTreeMap<String, Part>,
}

#[derive(Deserialize)]
struct News {
    card: Card,
    bots: Option<(String, Value)>,
    tasks: Option<(String, Value)>,
    chats: BTreeMap<String, (String, Value)>,
    all: Vec<String>,
    at_desk: Option<bool>,
}

/// Content of a pairing code.
#[derive(Deserialize)]
struct Invitation {
    #[serde(rename = "p")]
    print: String,
    #[serde(rename = "s")]
    secret: String,
    #[serde(rename = "a")]
    addresses: Vec<String>,
}

impl Invitation {
    fn read(code: &str) -> Option<Self> {
        let clean: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        let raw = B64.decode(clean.strip_prefix("tomo1.")?).ok()?;
        let read: Self = serde_json::from_slice(&raw).ok()?;
        (read.print.len() == 64 && !read.addresses.is_empty()).then_some(read)
    }
}

/// Answer of a computer to a request of the page.
#[derive(Serialize)]
pub struct Answer {
    pub status: u16,
    pub body: Value,
}

pub struct Link {
    dir: PathBuf,
    /// It works for the page, and has nothing to do while nobody looks at it.
    page: bool,
    book: Mutex<Book>,
    seen: Mutex<BTreeMap<String, Seen>>,
    call: Mutex<Option<call::Call>>,
    clients: Mutex<BTreeMap<String, reqwest::Client>>,
    /// Counts the changes of what is seen.
    at: AtomicU64,
    /// Somebody looks at the page, so a lost connection has to show soon.
    awake: AtomicBool,
    changed: Notify,
    /// Look for the computers again at once.
    nudged: Notify,
}

fn id_of(print: &str) -> String {
    print.chars().take(12).collect()
}

/// 0 for the local network, 1 for Tailscale, 2 for others. Lower ones are tried first.
fn rank(address: &str) -> u8 {
    let host = address.rsplit_once(':').map_or(address, |(host, _)| host);
    match host.parse::<std::net::Ipv4Addr>() {
        Ok(ip) if ip.is_private() || ip.is_loopback() => 0,
        Ok(ip) if ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64 => 1,
        _ => 2,
    }
}

fn write(path: &Path, raw: &[u8]) -> Result<(), String> {
    let part = path.with_extension("part");
    std::fs::write(&part, raw).and_then(|()| std::fs::rename(&part, path)).map_err(|e| e.to_string())
}

fn client(me: &tls::Identity, print: &str) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .use_preconfigured_tls(tls::client(me, print)?)
        .no_proxy()
        .http1_only()
        .connect_timeout(FAR_LIMIT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())
}

/// Finds an address that answers with the right certificate.
async fn find(client: &reqwest::Client, addresses: &[String], ranks: std::ops::RangeInclusive<u8>) -> Option<Route> {
    for wanted in ranks {
        let limit = if wanted == 0 { NEAR_LIMIT } else { FAR_LIMIT };
        let mut looks = tokio::task::JoinSet::new();
        for address in addresses.iter().filter(|a| rank(a) == wanted) {
            let (client, base) = (client.clone(), format!("https://{address}"));
            looks.spawn(async move {
                let asked = client.get(format!("{base}/v1/hello")).timeout(limit).send().await;
                let there = asked.is_ok_and(|a| a.status().as_u16() != 503);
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

impl Link {
    pub fn open(dir: &Path, page: bool) -> Arc<Self> {
        let _ = std::fs::create_dir_all(dir.join("seen"));
        let _ = std::fs::create_dir_all(dir.join("files"));
        let link = Self {
            dir: dir.to_path_buf(),
            page,
            book: Mutex::default(),
            seen: Mutex::default(),
            call: Mutex::default(),
            clients: Mutex::default(),
            at: AtomicU64::new(1),
            awake: AtomicBool::new(page),
            changed: Notify::new(),
            nudged: Notify::new(),
        };
        link.reread();
        Arc::new(link)
    }

    /// Reads the book again. The page may have paired a computer meanwhile.
    fn reread(&self) {
        let read = |path: PathBuf| std::fs::read(path).ok();
        let Some(raw) = read(self.dir.join(BOOK)) else { return };
        let Ok(book) = serde_json::from_slice::<Book>(&raw) else { return };
        let mut seen = lock(&self.seen);
        seen.retain(|id, _| book.computers.contains_key(id));
        for id in book.computers.keys() {
            seen.entry(id.clone()).or_insert_with(|| {
                let kept = read(self.dir.join("seen").join(format!("{id}.json")));
                kept.and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
            });
        }
        *lock(&self.book) = book;
    }

    fn change<T>(&self, change: impl FnOnce(&mut Book) -> T) -> Result<T, String> {
        let mut book = lock(&self.book);
        let mut next = book.clone();
        let out = change(&mut next);
        write(&self.dir.join(BOOK), &serde_json::to_vec(&next).map_err(|e| e.to_string())?)?;
        *book = next;
        Ok(out)
    }

    fn identity(&self) -> Result<tls::Identity, String> {
        let plain = |text: &str| B64.decode(text).ok().filter(|b| !b.is_empty());
        {
            let book = lock(&self.book);
            if let (Some(cert), Some(key)) = (plain(&book.cert), plain(&book.key)) {
                return Ok(tls::Identity { cert, key });
            }
        }
        let new = tls::Identity::new()?;
        self.change(|book| (book.cert, book.key) = (B64.encode(&new.cert), B64.encode(&new.key)))?;
        Ok(new)
    }

    fn card(&self) -> Card {
        let name = lock(&self.book).name.clone();
        Card {
            kind: "phone".to_string(),
            name: if name.is_empty() { "Phone".to_string() } else { name },
            os: std::env::consts::OS.to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            addresses: Vec::new(),
        }
    }

    /// Name of this phone, as the computers show it.
    pub fn call_me(&self, name: &str) {
        if lock(&self.book).name.is_empty() && !name.trim().is_empty() {
            let _ = self.change(|book| book.name = name.trim().to_string());
        }
    }

    fn client_of(&self, id: &str) -> Result<reqwest::Client, String> {
        if let Some(known) = lock(&self.clients).get(id) {
            return Ok(known.clone());
        }
        let print = lock(&self.book).computers.get(id).map(|c| c.print.clone()).ok_or("unknown")?;
        let new = client(&self.identity()?, &print)?;
        lock(&self.clients).insert(id.to_string(), new.clone());
        Ok(new)
    }

    fn touch(&self) -> u64 {
        self.at.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn tell(&self) {
        self.touch();
        self.changed.notify_waiters();
    }

    /// Uses a pairing code. Returns the ID of the computer. The errors are words that the page
    /// explains.
    pub async fn pair(&self, code: &str) -> Result<String, String> {
        let invitation = Invitation::read(code).ok_or("code_unreadable")?;
        let client = client(&self.identity()?, &invitation.print)?;
        let route = find(&client, &invitation.addresses, 0..=2).await.ok_or("unreachable")?;
        let ask = json!({ "secret": invitation.secret, "card": self.card() });
        let answer = client.post(format!("{}/v1/pair", route.base)).json(&ask).timeout(FAR_LIMIT).send().await;
        let answer = answer.map_err(|_| "unreachable")?;
        if answer.status().as_u16() == 403 {
            return Err("code_invalid".to_string());
        }
        let card: Card = answer.json().await.map_err(|_| "unreachable")?;
        let id = id_of(&invitation.print);
        self.change(|book| book.computers.insert(id.clone(), Computer { print: invitation.print, card }))?;
        lock(&self.seen).insert(id.clone(), Seen { since_ms: now_ms(), ..Seen::default() });
        self.tell();
        self.nudged.notify_waiters();
        Ok(id)
    }

    /// Ends the connection to a computer and removes what was kept of it.
    pub async fn unpair(&self, id: &str) -> Result<(), String> {
        lock(&self.call).take_if(|call| call.computer == id);
        let _ = self.ask(id, "POST", "/v1/unpair", json!({})).await;
        self.change(|book| book.computers.remove(id))?;
        lock(&self.seen).remove(id);
        lock(&self.clients).remove(id);
        let _ = std::fs::remove_file(self.dir.join("seen").join(format!("{id}.json")));
        self.tell();
        self.nudged.notify_waiters();
        Ok(())
    }

    /// Whether somebody looks at the page.
    pub fn wake(&self, awake: bool) {
        self.awake.store(awake, Ordering::SeqCst);
        if awake {
            self.nudged.notify_waiters();
        } else {
            self.save();
        }
    }

    pub fn save(&self) {
        let seen = lock(&self.seen).clone();
        for (id, seen) in seen {
            if let Ok(raw) = serde_json::to_vec(&seen) {
                let _ = write(&self.dir.join("seen").join(format!("{id}.json")), &raw);
            }
        }
    }

    /// Everything that changed after `since`. The computers that are missing are gone.
    pub fn changes(&self, since: u64) -> Value {
        let at = self.at.load(Ordering::SeqCst);
        let book = lock(&self.book).clone();
        let seen = lock(&self.seen);
        let computers: Vec<Value> = book.computers.iter().map(|(id, computer)| {
            let empty = Seen::default();
            let seen = seen.get(id).unwrap_or(&empty);
            let new = |part: &Part| (part.at > since || since == 0).then(|| part.value.clone());
            let chats: BTreeMap<&String, Value> = seen.chats.iter().filter_map(|(c, p)| Some((c, new(p)?))).collect();
            json!({
                "id": id, "name": computer.card.name, "os": computer.card.os, "state": seen.state,
                "since_ms": seen.since_ms, "route": seen.route.as_ref().map(Route::kind), "at_desk": seen.at_desk,
                "bots": new(&seen.bots), "tasks": new(&seen.tasks), "chats": chats,
            })
        }).collect();
        json!({ "at": at, "name": self.card().name, "computers": computers })
    }

    /// Waits until there is something after `since`.
    pub async fn wait(&self, since: u64) -> Value {
        let end = Instant::now() + Duration::from_secs(25);
        loop {
            let changed = self.changed.notified();
            if self.at.load(Ordering::SeqCst) > since || Instant::now() >= end {
                return self.changes(since);
            }
            let _ = tokio::time::timeout(end.saturating_duration_since(Instant::now()), changed).await;
        }
    }

    async fn send(&self, id: &str, limit: Duration, ask: impl Fn(&reqwest::Client, &str) -> reqwest::RequestBuilder) -> Result<reqwest::Response, String> {
        let client = self.client_of(id)?;
        let known = lock(&self.seen).get(id).and_then(|s| s.route.clone());
        if let Some(route) = known {
            match ask(&client, &route.base).timeout(limit).send().await {
                Ok(answer) if answer.status().as_u16() != 503 => return Ok(answer),
                // It may have arrived, and not every request can be sent twice.
                Err(e) if !e.is_connect() => return Err("lost".to_string()),
                _ => {}
            }
        }
        let addresses = lock(&self.book).computers.get(id).map(|c| c.card.addresses.clone()).ok_or("unknown")?;
        let route = find(&client, &addresses, 0..=2).await.ok_or("offline")?;
        ask(&client, &route.base).timeout(limit).send().await.map_err(|_| "offline".to_string())
    }

    /// Passes a request of the page on to a computer.
    pub async fn ask(&self, id: &str, method: &str, path: &str, body: Value) -> Result<Answer, String> {
        let method: reqwest::Method = method.parse().map_err(|_| "method")?;
        let answer = self.send(id, CALL_LIMIT, |http, base| {
            let ask = http.request(method.clone(), format!("{base}{path}"));
            if method == reqwest::Method::GET { ask } else { ask.json(&body) }
        });
        let answer = answer.await?;
        let status = answer.status().as_u16();
        let audio = matches!(answer.headers().get("content-type").and_then(|v| v.to_str().ok()), Some("audio/mpeg" | "audio/wav"));
        let raw = answer.bytes().await.map_err(|_| "lost")?;
        // The page bridge carries JSON. Decoding speech as UTF-8 would lose samples.
        let body = if audio {
            json!(base64::engine::general_purpose::STANDARD.encode(&raw))
        } else {
            serde_json::from_slice(&raw).unwrap_or_else(|_| json!(String::from_utf8_lossy(&raw)))
        };
        Ok(Answer { status, body })
    }

    /// Sends a file for a message. Returns what the message has to say about it.
    pub async fn upload(&self, id: &str, name: &str, kind: &str, bytes: Vec<u8>) -> Result<Value, String> {
        let encoded: String = name.bytes().map(|b| format!("%{b:02X}")).collect();
        let answer = self.send(id, FILE_LIMIT, |http, base| {
            let ask = http.post(format!("{base}/api/v1/chat/attachments")).header("x-tomo-filename", encoded.as_str());
            ask.header("content-type", kind).body(bytes.clone())
        });
        let answer = answer.await?.error_for_status().map_err(|_| "refused")?;
        answer.json().await.map_err(|_| "lost".to_string())
    }

    /// A file of a computer as a `data:` address. Files with `keep` never change, so they are
    /// fetched once.
    pub async fn file(&self, id: &str, path: &str, keep: bool) -> Result<String, String> {
        let kept = self.dir.join("files").join(tls::print_of(format!("{id}{path}").as_bytes()));
        if keep {
            if let Ok(known) = std::fs::read_to_string(&kept) {
                return Ok(known);
            }
        }
        let answer = self.send(id, FILE_LIMIT, |http, base| http.get(format!("{base}{path}"))).await?;
        if answer.status().as_u16() == 413 {
            return Err("large".to_string());
        }
        let answer = answer.error_for_status().map_err(|_| "gone")?;
        let kind = answer.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("application/octet-stream");
        let kind = kind.split(';').next().unwrap_or_default().trim().to_string();
        let raw = answer.bytes().await.map_err(|_| "lost")?;
        let data = format!("data:{kind};base64,{}", base64::engine::general_purpose::STANDARD.encode(&raw));
        if keep {
            let _ = write(&kept, data.as_bytes());
        }
        Ok(data)
    }

    /// Follows all computers for as long as the process lives. `heard` is called after each answer,
    /// with the ID of the computer.
    pub async fn run(self: Arc<Self>, heard: impl Fn(&Self, &str) + Send + Sync + 'static) {
        let heard = Arc::new(heard);
        let mut following: BTreeMap<String, (String, tokio::task::JoinHandle<()>)> = BTreeMap::new();
        let mut read_at = self.book_changed();
        loop {
            if self.book_changed() != read_at {
                read_at = self.book_changed();
                self.reread();
            }
            let computers = lock(&self.book).computers.clone();
            following.retain(|id, (print, task)| {
                let same = computers.get(id).is_some_and(|c| c.print == *print) && !task.is_finished();
                if !same {
                    task.abort();
                }
                same
            });
            for (id, computer) in computers {
                following.entry(id.clone()).or_insert_with(|| {
                    let (link, heard) = (self.clone(), heard.clone());
                    (computer.print, tokio::spawn(async move { link.follow(id, &*heard).await }))
                });
            }
            let _ = tokio::time::timeout(Duration::from_secs(3), self.nudged.notified()).await;
        }
    }

    fn book_changed(&self) -> Option<SystemTime> {
        std::fs::metadata(self.dir.join(BOOK)).and_then(|m| m.modified()).ok()
    }

    /// Notes how the connection is. Returns whether that changed.
    fn set_state(&self, id: &str, state: State, route: Option<Route>) {
        let mut all = lock(&self.seen);
        let Some(seen) = all.get_mut(id) else { return };
        if seen.state == state && seen.route == route {
            return;
        }
        if seen.state != state {
            seen.since_ms = if state == State::Offline && seen.heard_ms > 0 { seen.heard_ms } else { now_ms() };
        }
        (seen.state, seen.route) = (state, route);
        drop(all);
        self.tell();
    }

    async fn follow(&self, id: String, heard: &(dyn Fn(&Self, &str) + Send + Sync)) {
        let mut failures = 0usize;
        let mut saved = Instant::now();
        loop {
            while self.page && !self.awake.load(Ordering::SeqCst) {
                let _ = tokio::time::timeout(Duration::from_secs(60), self.nudged.notified()).await;
            }
            let Ok(client) = self.client_of(&id) else { return };
            let addresses = lock(&self.book).computers.get(&id).map(|c| c.card.addresses.clone()).unwrap_or_default();
            let Some(mut route) = find(&client, &addresses, 0..=2).await else {
                self.set_state(&id, State::Offline, None);
                heard(self, &id);
                let wait = Duration::from_secs(WAITS[failures.min(WAITS.len() - 1)]);
                failures += 1;
                if tokio::time::timeout(wait, self.nudged.notified()).await.is_ok() {
                    failures = 0;
                }
                continue;
            };
            failures = 0;
            let mut looked = Instant::now();
            let mut first = true;
            loop {
                while self.page && !self.awake.load(Ordering::SeqCst) {
                    let _ = tokio::time::timeout(Duration::from_secs(60), self.nudged.notified()).await;
                    first = true;
                }
                let asked = tokio::select! {
                    asked = self.watch(&client, &id, &route, first) => asked,
                    // The way that was there before the phone slept may be gone.
                    () = self.nudged.notified(), if !first => { first = true; continue }
                };
                match asked {
                    Ok(()) => heard(self, &id),
                    Err(403) => {
                        self.set_state(&id, State::Unpaired, None);
                        heard(self, &id);
                        let _ = tokio::time::timeout(Duration::from_secs(60), self.nudged.notified()).await;
                        break;
                    }
                    Err(_) => break,
                }
                first = false;
                if saved.elapsed() > SAVE_EVERY {
                    saved = Instant::now();
                    self.save();
                }
                if route.rank > 0 && looked.elapsed() > LOOK_NEAR {
                    looked = Instant::now();
                    if let Some(near) = find(&client, &addresses, 0..=0).await {
                        route = near;
                        first = true;
                    }
                }
            }
        }
    }

    /// Waits for news of a computer and keeps them. The error is the status, or 0 for a lost
    /// connection.
    async fn watch(&self, client: &reqwest::Client, id: &str, route: &Route, first: bool) -> Result<(), u16> {
        let has: BTreeMap<String, String> = {
            let all = lock(&self.seen);
            let seen = all.get(id).ok_or(0u16)?;
            let chats = seen.chats.iter().map(|(c, p)| (c.clone(), p.mark.clone()));
            chats.chain([("bots".to_string(), seen.bots.mark.clone()), ("tasks".to_string(), seen.tasks.mark.clone())]).collect()
        };
        let idle = if self.awake.load(Ordering::SeqCst) { 5 } else { 50 };
        let ask = json!({ "card": self.card(), "has": has, "wait": !first, "route": route.kind(), "tail": TAIL, "idle_s": idle, "groups": true });
        let limit = if first { FAR_LIMIT } else { Duration::from_secs(idle + 5) };
        let answer = client.post(format!("{}/v1/watch", route.base)).json(&ask).timeout(limit).send().await.map_err(|_| 0u16)?;
        if !answer.status().is_success() {
            return Err(answer.status().as_u16());
        }
        let news: News = answer.json().await.map_err(|_| 0u16)?;
        let known = lock(&self.book).computers.get(id).map(|c| c.card.clone());
        if known.is_some_and(|k| k != news.card) {
            let _ = self.change(|book| {
                if let Some(computer) = book.computers.get_mut(id) {
                    computer.card = news.card;
                }
            });
        }
        self.set_state(id, State::Online, Some(route.clone()));
        let mut all = lock(&self.seen);
        let Some(seen) = all.get_mut(id) else { return Err(0) };
        seen.heard_ms = now_ms();
        seen.at_desk = news.at_desk.unwrap_or_default();
        let there: BTreeSet<&String> = news.all.iter().collect();
        let gone = seen.chats.keys().any(|c| !there.contains(c));
        if news.bots.is_none() && news.tasks.is_none() && news.chats.is_empty() && !gone {
            return Ok(());
        }
        let at = self.touch();
        let part = |(mark, value): (String, Value)| Part { at, mark, value };
        if let Some(bots) = news.bots {
            seen.bots = part(bots);
        }
        if let Some(tasks) = news.tasks {
            seen.tasks = part(tasks);
        }
        seen.chats.retain(|c, _| there.contains(c));
        seen.chats.extend(news.chats.into_iter().map(|(c, chat)| (c, part(chat))));
        drop(all);
        self.changed.notify_waiters();
        Ok(())
    }

    /// For the notifications: what a computer shows right now.
    pub fn look<T>(&self, id: &str, look: impl FnOnce(crate::rings::Scene<'_>) -> T) -> Option<T> {
        let all = lock(&self.seen);
        let seen = all.get(id)?;
        let name = lock(&self.book).computers.get(id).map(|c| c.card.name.clone()).unwrap_or_default();
        Some(look(crate::rings::Scene {
            computer: id,
            name: &name,
            online: seen.state == State::Online,
            at_desk: seen.at_desk,
            bots: &seen.bots.value,
            tasks: &seen.tasks.value,
            chats: seen.chats.iter().map(|(c, p)| (c.as_str(), &p.value)).collect(),
        }))
    }

    /// How many computers there are and how many of them are connected.
    pub fn online(&self) -> (usize, usize) {
        let all = lock(&self.seen);
        (all.values().filter(|s| s.state == State::Online).count(), all.len())
    }
}
