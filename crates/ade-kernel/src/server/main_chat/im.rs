//! Links a Bot's main chat to a messenger, so the user can go on with the same chat on the phone.
//!
//! The kernel connects out from this computer; nothing needs a public address. A message goes into
//! the main chat of the Bot like one from the app, and its answer goes back to where it was asked.
//! Only the person who set up the link is heard.

mod feishu;
mod frame;
mod login;
mod text;
mod weixin;

use std::collections::VecDeque;

use tokio::sync::Notify;

use super::*;
use crate::chat::MessageOrigin;
pub(super) use crate::chat::MessengerKind;
pub(super) use login::qr_picture;
pub(crate) use login::{cancel_login, login_state, send_code, start_login};

const FILE: &str = "messengers.json";
/// Answers that could not be sent for this long are dropped; the app still shows them.
const KEEP_UNSENT_MS: u64 = 24 * 60 * 60 * 1000;
const KEPT_SENT: usize = 100;
const KEPT_SEEN: usize = 500;
const QUOTE_CHARS: usize = 300;
/// People often send one thought as several messages, and a picture before the words about it.
const HOLD_WORDS: Duration = Duration::from_millis(1200);
const HOLD_PICTURE: Duration = Duration::from_secs(8);
const RETRY_SECS: [u64; 5] = [2, 5, 15, 30, 60];

/// Where the services are. Tests point this to a local server.
#[derive(Clone, Debug)]
pub(super) struct Endpoints {
    pub(super) feishu_api: String,
    pub(super) feishu_accounts: String,
    pub(super) weixin: String,
}

impl Endpoints {
    fn from_env() -> Self {
        // An address outside this computer is ignored: it would receive the secrets.
        let local = |name: &str, default: &str| {
            let set = std::env::var(name).ok().filter(|v| is_local(v));
            set.unwrap_or_else(|| default.to_string())
        };
        Self {
            feishu_api: local("TOMO_FEISHU_URL", "https://open.feishu.cn"),
            feishu_accounts: local("TOMO_FEISHU_URL", "https://accounts.feishu.cn"),
            weixin: local("TOMO_WEIXIN_URL", "https://ilinkai.weixin.qq.com"),
        }
    }
}

pub(super) fn is_local(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| u.host_str() == Some("127.0.0.1"))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Account {
    Feishu { app_id: String, app_secret: String },
    Weixin { account_id: String, token: String, base_url: String },
}

impl Account {
    fn kind(&self) -> MessengerKind {
        match self {
            Self::Feishu { .. } => MessengerKind::Feishu,
            Self::Weixin { .. } => MessengerKind::Weixin,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Sent {
    message_id: String,
    text: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Link {
    bot_id: String,
    account: Account,
    /// Messenger ID of the person who set up the link.
    owner: String,
    linked_at_ms: u64,
    /// Results of tasks that were started in the app go there too.
    #[serde(default)]
    all_reports: bool,
    /// WeChat: how far messages were read.
    #[serde(default)]
    cursor: String,
    /// WeChat: comes with each message of the user and goes back with the answers.
    #[serde(default)]
    context_token: String,
    /// Latest messages of the Bot, to know what a quote means.
    #[serde(default)]
    sent: VecDeque<Sent>,
    /// Feishu: its app hears clicks on cards and groups. Those from before do not.
    #[serde(default)]
    buttons: bool,
}

/// Something that the user can choose with a button on a card.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Choice {
    pub(super) label: String,
    pub(super) value: serde_json::Value,
}

/// Title of a card about a task, with the color of how it stands.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Headline {
    pub(super) title: String,
    /// `green`, `orange`, `red` or `grey`
    pub(super) color: String,
}

/// An answer that goes out.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Letter {
    pub(super) text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) headline: Option<Headline>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) choices: Vec<Choice>,
    /// A group instead of the private chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) room: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Outgoing {
    id: u64,
    link: String,
    #[serde(flatten)]
    letter: Letter,
    created_at_ms: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Book {
    #[serde(default)]
    links: BTreeMap<String, Link>,
    #[serde(default)]
    outbox: Vec<Outgoing>,
    #[serde(default)]
    next: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum LinkState {
    #[default]
    Connecting,
    Online,
    Offline,
    /// The messenger no longer accepts the login.
    LoginExpired,
    /// The Feishu app waits for an approval.
    NotEnabled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum SendProblem {
    /// The messenger refused an answer for good.
    Refused,
    /// WeChat sends nothing before the user writes again.
    NeedsMessage,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Condition {
    state: LinkState,
    problem: Option<SendProblem>,
}

#[derive(Debug, Serialize)]
struct LinkView {
    kind: MessengerKind,
    bot_id: String,
    linked_at_ms: u64,
    all_reports: bool,
    state: LinkState,
    problem: Option<SendProblem>,
    /// Answers that wait to be sent.
    unsent: usize,
    /// Feishu: ID of the app, for its page in the developer console.
    app_id: Option<String>,
    /// Buttons and groups work.
    buttons: bool,
}

pub(super) fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn kind_name(kind: MessengerKind) -> &'static str {
    match kind {
        MessengerKind::Feishu => "feishu",
        MessengerKind::Weixin => "weixin",
    }
}

fn link_id(kind: MessengerKind, bot_id: &str) -> String {
    format!("{}:{bot_id}", kind_name(kind))
}

pub(super) struct Messengers {
    dir: PathBuf,
    book: std::sync::Mutex<Book>,
    conditions: std::sync::Mutex<BTreeMap<String, Condition>>,
    logins: std::sync::Mutex<BTreeMap<String, login::Login>>,
    /// Messages that were handled since the start. Messengers may deliver one twice.
    seen: std::sync::Mutex<VecDeque<String>>,
    declined: std::sync::Mutex<BTreeMap<String, Instant>>,
    changed: Notify,
    pub(super) endpoints: std::sync::Mutex<Endpoints>,
}

impl Messengers {
    pub(super) fn load(dir: &FsPath) -> Self {
        let book = match std::fs::read(dir.join(FILE)) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|e| {
                tracing::error!(error = %e, "the messenger links are unreadable");
                Book::default()
            }),
            Err(_) => Book::default(),
        };
        Self {
            dir: dir.to_path_buf(),
            book: std::sync::Mutex::new(book),
            conditions: std::sync::Mutex::default(),
            logins: std::sync::Mutex::default(),
            seen: std::sync::Mutex::default(),
            declined: std::sync::Mutex::default(),
            changed: Notify::new(),
            endpoints: std::sync::Mutex::new(Endpoints::from_env()),
        }
    }

    fn change<T>(&self, change: impl FnOnce(&mut Book) -> T) -> T {
        let mut book = lock(&self.book);
        let out = change(&mut book);
        let saved = serde_json::to_vec_pretty(&*book)
            .map_err(|e| e.to_string())
            .and_then(|raw| crate::memory::write_regular_atomic(&self.dir, FILE, &raw));
        if let Err(e) = saved {
            tracing::error!(error = %e, "failed to save the messenger links");
        }
        out
    }

    fn change_link(&self, id: &str, change: impl FnOnce(&mut Link)) {
        self.change(|book| {
            if let Some(link) = book.links.get_mut(id) {
                change(link);
            }
        });
    }

    fn link(&self, id: &str) -> Option<Link> {
        lock(&self.book).links.get(id).cloned()
    }

    fn condition(&self, id: &str) -> Condition {
        lock(&self.conditions).get(id).copied().unwrap_or_default()
    }

    /// Returns whether something changed.
    fn set_condition(&self, id: &str, change: impl FnOnce(&mut Condition)) -> bool {
        let mut all = lock(&self.conditions);
        let known = all.entry(id.to_string()).or_default();
        let before = *known;
        change(known);
        before != *known
    }

    fn views(&self) -> Vec<LinkView> {
        let book = lock(&self.book);
        let views = book.links.iter().map(|(id, link)| {
            let Condition { state, problem } = self.condition(id);
            LinkView {
                kind: link.account.kind(),
                bot_id: link.bot_id.clone(),
                linked_at_ms: link.linked_at_ms,
                all_reports: link.all_reports,
                buttons: link.buttons,
                state,
                problem,
                unsent: book.outbox.iter().filter(|o| o.link == *id).count(),
                app_id: match &link.account {
                    Account::Feishu { app_id, .. } => Some(app_id.clone()),
                    Account::Weixin { .. } => None,
                },
            }
        });
        views.collect()
    }

    fn add_link(&self, link: Link) {
        let id = link_id(link.account.kind(), &link.bot_id);
        lock(&self.conditions).remove(&id);
        self.change(|book| book.links.insert(id, link));
        self.changed.notify_waiters();
    }

    fn remove_link(&self, id: &str) -> bool {
        lock(&self.conditions).remove(id);
        let found = self.change(|book| {
            book.outbox.retain(|o| o.link != id);
            book.links.remove(id).is_some()
        });
        self.changed.notify_waiters();
        found
    }

    /// Messengers that also want results of tasks which were started in the app.
    pub(super) fn wanting_reports(&self, bot_id: &str) -> Vec<MessengerKind> {
        let book = lock(&self.book);
        let mine = book.links.values().filter(|l| l.bot_id == bot_id && l.all_reports);
        mine.map(|l| l.account.kind()).collect()
    }

    /// Queues an answer. It is sent as soon as the messenger can be reached.
    pub(super) fn post(&self, kind: MessengerKind, bot_id: &str, letter: Letter) {
        let link = link_id(kind, bot_id);
        let Letter { text: words, headline, choices, room } = letter;
        let words = words.as_str();
        let parts = match kind {
            // A card holds 30 KB.
            MessengerKind::Feishu => text::split(&text::without_images(words), 7_000),
            MessengerKind::Weixin => text::split(&text::for_weixin(words), 4_000),
        };
        self.change(|book| {
            if !book.links.contains_key(&link) {
                return;
            }
            let last = parts.len().saturating_sub(1);
            for (n, text) in parts.into_iter().enumerate() {
                book.next += 1;
                let (id, link) = (book.next, link.clone());
                let letter = Letter {
                    text,
                    headline: headline.clone().filter(|_| n == 0),
                    choices: if n == last { choices.clone() } else { Vec::new() },
                    room: room.clone(),
                };
                book.outbox.push(Outgoing { id, link, letter, created_at_ms: now_ms() });
            }
        });
        self.changed.notify_waiters();
    }

    /// Whether a click on a card of this Bot comes back.
    pub(super) fn has_buttons(&self, kind: MessengerKind, bot_id: &str) -> bool {
        self.link(&link_id(kind, bot_id)).is_some_and(|l| l.buttons)
    }

    /// Waits for a change, but not longer than `limit`, because a change in between can be missed.
    async fn pause(&self, limit: Duration) {
        let _ = tokio::time::timeout(limit, self.changed.notified()).await;
    }

    fn first_time(&self, link: &str, message_id: &str) -> bool {
        let key = format!("{link}|{message_id}");
        let mut seen = lock(&self.seen);
        if seen.contains(&key) {
            return false;
        }
        seen.push_back(key);
        if seen.len() > KEPT_SEEN {
            seen.pop_front();
        }
        true
    }
}

/// Why something could not be sent.
enum SendError {
    /// It may work later.
    Later(String),
    Refused(String),
    NeedsMessage,
}

/// A file of an incoming message that is not downloaded yet.
enum FileRef {
    Feishu { key: String, kind: &'static str },
    Weixin(weixin::Media),
}

struct InFile {
    name: String,
    mime: &'static str,
    at: FileRef,
}

enum Quote {
    Text(String),
    Id(String),
}

#[derive(Default)]
struct Inbound {
    sender: String,
    message_id: String,
    text: String,
    quote: Option<Quote>,
    audio_key: Option<String>,
    files: Vec<InFile>,
    context_token: Option<String>,
    /// Set when it was written in a group.
    room: Option<String>,
}

/// A button that was pressed on a card.
struct Click {
    sender: String,
    /// The message with the card.
    message_id: String,
    room: Option<String>,
    value: serde_json::Value,
}

/// What the person sees after pressing a button.
struct Pressed {
    ok: bool,
    words: String,
    /// The card without its buttons.
    card: Option<serde_json::Value>,
}

enum Client {
    Feishu(feishu::Client),
    Weixin(weixin::Client),
}

/// One link while it runs.
struct Running {
    pool: RepoPool,
    id: String,
    bot_id: String,
    client: Client,
}

impl Running {
    fn new(pool: &RepoPool, id: &str, link: &Link) -> Result<Self, String> {
        let endpoints = lock(&pool.main_chats.im.endpoints).clone();
        let http = http_client()?;
        let client = match &link.account {
            Account::Feishu { app_id, app_secret } => {
                Client::Feishu(feishu::Client::new(http, endpoints.feishu_api, app_id, app_secret))
            }
            Account::Weixin { token, base_url, .. } => {
                Client::Weixin(weixin::Client::new(http, base_url, token))
            }
        };
        let (pool, id, bot_id) = (pool.clone(), id.to_string(), link.bot_id.clone());
        Ok(Self { pool, id, bot_id, client })
    }

    fn im(&self) -> &Messengers {
        &self.pool.main_chats.im
    }

    fn channel(&self) -> String {
        format!("bot:{}", self.bot_id)
    }

    fn kind(&self) -> MessengerKind {
        match self.client {
            Client::Feishu(_) => MessengerKind::Feishu,
            Client::Weixin(_) => MessengerKind::Weixin,
        }
    }

    fn set_state(&self, state: LinkState) {
        if self.im().set_condition(&self.id, |c| c.state = state) {
            tracing::info!(link = %self.id, ?state, "messenger link");
            self.pool.main_chats.changed();
        }
    }

    fn set_problem(&self, problem: Option<SendProblem>) {
        if self.im().set_condition(&self.id, |c| c.problem = problem) {
            self.pool.main_chats.changed();
        }
    }

    async fn run(self: Arc<Self>) {
        let receive = async {
            match &self.client {
                Client::Feishu(client) => feishu::receive(&self, client).await,
                Client::Weixin(client) => weixin::receive(&self, client).await,
            }
        };
        tokio::join!(receive, self.send_all());
    }

    async fn send_all(&self) {
        let mut failures = 0;
        loop {
            let next = lock(&self.im().book).outbox.iter().find(|o| o.link == self.id).cloned();
            let Some(out) = next else {
                self.im().pause(Duration::from_secs(5)).await;
                continue;
            };
            if now_ms().saturating_sub(out.created_at_ms) > KEEP_UNSENT_MS {
                self.im().change(|book| book.outbox.retain(|o| o.id != out.id));
                continue;
            }
            let Some(link) = self.im().link(&self.id) else { return };
            let result = match &self.client {
                Client::Feishu(client) => client.send(&link.owner, &out).await,
                Client::Weixin(client) => client.send(&link.owner, &link.context_token, &out).await,
            };
            match result {
                Ok(message_id) => {
                    failures = 0;
                    self.im().change(|book| {
                        book.outbox.retain(|o| o.id != out.id);
                        if let Some(link) = book.links.get_mut(&self.id) {
                            let text = text::clip(&out.letter.text, QUOTE_CHARS);
                            link.sent.push_back(Sent { message_id, text });
                            if link.sent.len() > KEPT_SENT {
                                link.sent.pop_front();
                            }
                        }
                    });
                    self.set_problem(None);
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                Err(SendError::Later(why)) => {
                    let secs = RETRY_SECS[failures.min(RETRY_SECS.len() - 1)];
                    failures += 1;
                    tracing::warn!(link = %self.id, why, secs, "an answer could not be sent yet");
                    tokio::time::sleep(Duration::from_secs(secs)).await;
                }
                Err(SendError::Refused(why)) => {
                    tracing::warn!(link = %self.id, why, "the messenger refused an answer");
                    self.im().change(|book| book.outbox.retain(|o| o.id != out.id));
                    self.set_problem(Some(SendProblem::Refused));
                }
                Err(SendError::NeedsMessage) => {
                    self.set_problem(Some(SendProblem::NeedsMessage));
                    // The next message of the user brings a new token.
                    while self.im().link(&self.id).is_some_and(|l| l.context_token == link.context_token) {
                        self.im().pause(Duration::from_secs(5)).await;
                    }
                }
            }
        }
    }

    fn reply(&self, words: &str) {
        self.im().post(self.kind(), &self.bot_id, Letter { text: words.to_string(), ..Letter::default() });
    }

    /// Tells a stranger once an hour that the Bot does not answer them.
    async fn decline(&self, message: &Inbound) {
        {
            let mut declined = lock(&self.im().declined);
            declined.retain(|_, at| at.elapsed() < Duration::from_secs(3600));
            let key = format!("{}|{}", self.id, message.sender);
            if declined.insert(key, Instant::now()).is_some() {
                return;
            }
        }
        let words = Words::pick(&*self.pool.settings.read().await, &message.text);
        let out = Outgoing {
            id: 0,
            link: message.message_id.clone(),
            letter: Letter { text: words.not_for_you().to_string(), ..Letter::default() },
            created_at_ms: now_ms(),
        };
        let token = message.context_token.as_deref().unwrap_or_default();
        let _ = match &self.client {
            Client::Feishu(client) => client.send(&message.sender, &out).await,
            Client::Weixin(client) => client.send(&message.sender, token, &out).await,
        };
    }

    /// Takes one message of the messenger into the main chat.
    async fn take(self: &Arc<Self>, mut message: Inbound) {
        let Some(link) = self.im().link(&self.id) else { return };
        if !self.im().first_time(&self.id, &message.message_id) {
            return;
        }
        if message.sender != link.owner {
            // Others in a group did not ask for an explanation.
            if message.room.is_none() {
                self.decline(&message).await;
            }
            return;
        }
        if let Some(token) = message.context_token.clone().filter(|t| *t != link.context_token) {
            self.im().change_link(&self.id, |l| l.context_token = token);
            self.im().changed.notify_waiters();
        }
        self.set_problem(None);
        let settings = self.pool.settings.read().await.clone();
        if let (Client::Feishu(client), Some(key)) = (&self.client, message.audio_key.take()) {
            let words = Words::pick(&settings, "");
            match client.transcribe(&self.pool.recognition, &message.message_id, &key, words).await {
                Ok(text) => message.text = text,
                Err(reason) => {
                    let letter = Letter { text: reason.into(), room: message.room, ..Letter::default() };
                    self.im().post(self.kind(), &self.bot_id, letter);
                    return;
                }
            }
        }
        let words = Words::pick(&settings, &message.text);
        let text = message.text.trim();
        if message.files.is_empty() && self.command(text, words).await {
            return;
        }
        if text.is_empty() && message.files.is_empty() {
            self.reply(words.cannot_read());
            return;
        }
        let mut attachments = Vec::new();
        let mut missing = String::new();
        for file in message.files.iter().take(MAX_CHAT_ATTACHMENTS_PER_MSG) {
            match self.fetch(&message.message_id, file).await {
                Ok(kept) => attachments.push(kept),
                Err(e) => {
                    tracing::warn!(link = %self.id, error = %e, "a file was not taken");
                    missing.push_str(&words.file_missing(&file.name));
                    missing.push('\n');
                }
            }
        }
        if text.is_empty() && attachments.is_empty() {
            self.reply(missing.trim());
            return;
        }
        let quoted = match &message.quote {
            Some(Quote::Text(quoted)) => Some(quoted.clone()),
            Some(Quote::Id(id)) => self.quoted(&link, id).await,
            None => None,
        };
        let mut content = String::new();
        for line in quoted.iter().flat_map(|q| q.lines()) {
            content.push_str(&format!("> {line}\n"));
        }
        content = [content.as_str(), text, missing.trim()]
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let origin = MessageOrigin { via: self.kind(), message_id: message.message_id.clone(), room: message.room.clone() };
        let channel = self.channel();
        let hold = if text.is_empty() { HOLD_PICTURE } else { HOLD_WORDS };
        lock(&self.pool.main_chats.holds).insert(channel.clone(), Instant::now() + hold);
        match super::accept(&self.pool, &channel, &content, attachments, Some(origin), None, None).await {
            Ok(Some(taken)) => {
                let this = self.clone();
                tokio::spawn(async move {
                    let wake = async {
                        tokio::time::sleep(hold).await;
                        turn::wake(&this.pool, &channel);
                    };
                    tokio::join!(wake, this.show_working(taken.id, &message));
                });
            }
            Ok(None) => {}
            Err(_) if self.pool.shutting_down.load(Ordering::SeqCst) => {}
            Err((code, e)) => {
                tracing::warn!(link = %self.id, error = %e, "a message was not taken");
                self.reply(match code {
                    StatusCode::BAD_REQUEST => words.too_long(),
                    _ => words.not_available(),
                });
            }
        }
    }

    /// Does what a button stands for. It can only answer what a Bot or a task asked.
    async fn click(&self, click: Click) -> Pressed {
        let words = Words::pick(&*self.pool.settings.read().await, "");
        let no = |words: &str| Pressed { ok: false, words: words.to_string(), card: None };
        let Some(link) = self.im().link(&self.id).filter(|l| l.owner == click.sender) else {
            return no(words.only_the_owner());
        };
        let value = &click.value;
        let label = value["label"].as_str().unwrap_or_default().to_string();
        let number = |key: &str| value[key].as_u64().unwrap_or_default();
        let done = match value["tomo"].as_str() {
            Some("card") => {
                let id = value["id"].as_str().unwrap_or_default().to_string();
                let picks = BTreeMap::from([(id, vec![label.clone()])]);
                let pick = CardPick { message: number("message"), card: number("card") as usize, picks };
                let origin = MessageOrigin {
                    via: self.kind(), message_id: format!("{}#click", click.message_id), room: click.room.clone(),
                };
                let channel = self.channel();
                let taken = super::accept(&self.pool, &channel, "", Vec::new(), Some(origin), None, Some(pick)).await;
                if taken.is_ok() {
                    turn::wake(&self.pool, &channel);
                }
                taken.map(|_| ())
            }
            Some("ask") => {
                let option = value["option"].as_str().unwrap_or_default().to_string();
                devices::phone::answer(&self.pool, number("run"), number("ask"), option).await
            }
            _ => return no(words.button_gone()),
        };
        match done {
            Ok(()) => {
                let said = words.chosen(&label);
                let asked = link.sent.iter().find(|s| s.message_id == click.message_id).map(|s| s.text.clone());
                let text = [asked.unwrap_or_default(), format!("**{said}**")].into_iter().filter(|t| !t.is_empty());
                let text = text.collect::<Vec<_>>().join("\n\n");
                Pressed { ok: true, words: said, card: Some(feishu::card(&Letter { text, ..Letter::default() })) }
            }
            Err((StatusCode::CONFLICT, _)) => no(words.button_gone()),
            Err((status, e)) => {
                tracing::warn!(link = %self.id, %status, error = %e, "a click was not taken");
                no(words.button_gone())
            }
        }
    }

    /// What a quoted message says, if the chat knows it.
    async fn quoted(&self, link: &Link, message_id: &str) -> Option<String> {
        if let Some(sent) = link.sent.iter().find(|s| s.message_id == message_id) {
            return Some(sent.text.clone());
        }
        let data = self.pool.main_chats.data.lock().await;
        let channel = self.channel();
        let messages = data.chats.get(&channel)?.messages().get(&channel)?;
        let found = messages
            .iter()
            .find(|m| m.origin.as_ref().is_some_and(|o| o.message_id == message_id))?;
        Some(text::clip(&found.content, QUOTE_CHARS))
    }

    async fn fetch(&self, message_id: &str, file: &InFile) -> Result<ChatAttachmentRef, String> {
        let bytes = match (&self.client, &file.at) {
            (Client::Feishu(client), FileRef::Feishu { key, kind }) => {
                client.download(message_id, key, kind).await?
            }
            (Client::Weixin(client), FileRef::Weixin(media)) => client.download(media).await?,
            _ => return Err("the file belongs to another messenger".to_string()),
        };
        let mut headers = HeaderMap::new();
        let name: String = file
            .name
            .bytes()
            .map(|b| match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect();
        headers.insert("x-tomo-filename", name.parse().map_err(|_| "bad file name")?);
        headers.insert(header::CONTENT_TYPE, header::HeaderValue::from_static(file.mime));
        store_attachment(&self.pool.main_chats.files, &headers, bytes.into())
            .await
            .map(|Json(kept)| kept)
            .map_err(|(_, e)| e)
    }

    /// Runs `text` if it is a command.
    async fn command(&self, text: &str, words: Words) -> bool {
        let channel = self.channel();
        match text.to_lowercase().as_str() {
            "/stop" => {
                if !self.pool.main_chats.cancel_turn(&channel) {
                    self.reply(words.nothing_runs());
                }
            }
            // Without a running answer these are words for the Bot, for example about a task.
            "stop" | "停" | "停止" => return self.pool.main_chats.cancel_turn(&channel),
            "/new" | "/clear" => {
                let reset = change_context(&self.pool, &channel, |store| {
                    Ok(store.reset_context(&channel, "new", now_ms()))
                });
                self.reply(match reset.await {
                    Ok(_) => words.new_topic(),
                    Err(_) => words.still_busy(),
                });
            }
            "/help" | "/start" => self.reply(words.help()),
            _ => return false,
        }
        true
    }

    /// Shows in the messenger that the Bot works on a message, until it is answered.
    async fn show_working(&self, id: u64, message: &Inbound) {
        let channel = self.channel();
        let waits = || async {
            let data = self.pool.main_chats.data.lock().await;
            data.index.waiting.get(&channel).is_some_and(|ids| ids.contains(&id))
        };
        match &self.client {
            Client::Feishu(client) => {
                let Some(reaction) = client.add_reaction(&message.message_id).await else { return };
                while waits().await {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                client.remove_reaction(&message.message_id, &reaction).await;
            }
            Client::Weixin(client) => {
                let token = message.context_token.as_deref().unwrap_or_default();
                let Some(ticket) = client.typing_ticket(&message.sender, token).await else { return };
                let mut ticks = 0u32;
                while waits().await {
                    if ticks.is_multiple_of(16) {
                        client.set_typing(&message.sender, &ticket, true).await;
                    }
                    ticks += 1;
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                client.set_typing(&message.sender, &ticket, false).await;
            }
        }
    }
}

fn http_client() -> Result<reqwest::Client, String> {
    // Both services are in mainland China and are reached directly, as the official clients do.
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())
}

/// Reads a body of at most the size that the chat accepts.
async fn read_file(mut response: reqwest::Response) -> Result<Vec<u8>, String> {
    if !response.status().is_success() {
        return Err(format!("the download failed with status {}", response.status().as_u16()));
    }
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.without_url().to_string())? {
        out.extend_from_slice(&chunk);
        // WeChat files are padded to the next 16 bytes.
        if out.len() > MAX_CHAT_ATTACHMENT_BYTES + 16 {
            return Err("the file is too large".to_string());
        }
    }
    Ok(out)
}

/// What the kernel itself says in a messenger.
#[derive(Clone, Copy)]
pub(super) struct Words {
    english: bool,
}

impl Words {
    /// Follows the language setting, or the user's own words when it is automatic.
    pub(super) fn pick(settings: &UserSettings, sample: &str) -> Self {
        let english = match settings.language.as_str() {
            "en" => true,
            "zh-CN" => false,
            _ => {
                sample.chars().any(|c| c.is_ascii_alphabetic())
                    && !sample.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
            }
        };
        Self { english }
    }

    pub(super) fn is_english(self) -> bool {
        self.english
    }

    fn say(self, zh: &'static str, en: &'static str) -> &'static str {
        if self.english { en } else { zh }
    }

    fn greeting(self, bot: &str) -> String {
        if self.english {
            format!("This is {bot} from Tomo. Write to me here, and we go on with the same chat as in the app.\n\n{}", self.help())
        } else {
            format!("我是 Tomo 里的「{bot}」。直接在这里发消息，我们接着 App 里的同一个聊天继续。\n\n{}", self.help())
        }
    }

    fn help(self) -> &'static str {
        self.say(
            "/stop：停止正在写的回答\n/new：开始新话题，之前的聊天不再带入\n也可以发图片和文本文件。",
            "/stop: stop the answer that is being written\n/new: start a new topic without the earlier chat\nYou can also send pictures and text files.",
        )
    }

    fn not_for_you(self) -> &'static str {
        self.say("这个 Bot 只回答设置它的人。", "This Bot answers only the person who set it up.")
    }

    fn cannot_read(self) -> &'static str {
        self.say(
            "这种消息我还看不了。请发文字、图片或文本文件。",
            "I cannot read this kind of message yet. Please send text, a picture or a text file.",
        )
    }

    fn file_missing(self, name: &str) -> String {
        if self.english {
            format!("(The file “{name}” did not arrive. Pictures and text files up to 10 MB work.)")
        } else {
            format!("（文件「{name}」没有收到。支持图片和文本文件，最大 10 MB。）")
        }
    }

    fn too_long(self) -> &'static str {
        self.say(
            "这条消息太长了，我没有收下。请分成几条，或者作为文本文件发来。",
            "This message is too long, so I did not take it. Please split it or send it as a text file.",
        )
    }

    fn not_available(self) -> &'static str {
        self.say(
            "现在收不了消息。请在电脑上检查 Tomo 里这个 Bot 是否已启用。",
            "I cannot take messages now. Please check on the computer that this Bot is enabled in Tomo.",
        )
    }

    fn only_the_owner(self) -> &'static str {
        self.say("只有连接这个 Bot 的人可以点。", "Only the person who linked this Bot can choose.")
    }

    fn button_gone(self) -> &'static str {
        self.say("这个问题已经处理过了，或者不再有效。", "This was answered already, or it is no longer open.")
    }

    fn chosen(self, label: &str) -> String {
        if self.english { format!("You chose: {label}") } else { format!("你选了：{label}") }
    }

    pub(super) fn choose(self) -> &'static str {
        self.say("回复序号，或者直接说你的想法。", "Answer with the number, or in your own words.")
    }

    fn nothing_runs(self) -> &'static str {
        self.say("现在没有正在写的回答。", "No answer is being written now.")
    }

    fn new_topic(self) -> &'static str {
        self.say("好，我们开始新话题。", "All right, this is a new topic.")
    }

    fn still_busy(self) -> &'static str {
        self.say(
            "我还在写回答。请等我写完，或者先发 /stop。",
            "I am still writing an answer. Please wait for it or send /stop first.",
        )
    }

    pub(super) fn started(self) -> &'static str {
        self.say("已经开始做了，有结果就告诉你。", "I started. I will tell you the result.")
    }

    /// Which engine answers while the own one of the Bot has no quota.
    pub(super) fn switched(self, from: &str, to: &str, until_ms: u64, exact: bool) -> String {
        use chrono::{Local, TimeZone};
        let at = i64::try_from(until_ms).ok().and_then(|ms| Local.timestamp_millis_opt(ms).single());
        let time = at.map(|t| {
            let today = t.date_naive() == Local::now().date_naive();
            let format = match (today, self.english) {
                (true, _) => "%H:%M",
                (false, true) => "%b %-d, %H:%M",
                (false, false) => "%-m月%-d日 %H:%M",
            };
            t.format(format).to_string()
        });
        match (time.filter(|_| exact), self.english) {
            (Some(t), true) => format!("({from} has no quota left until {t}. {to} answers until then.)"),
            (Some(t), false) => format!("（{from} 的额度用完了，{t} 恢复。在那之前由 {to} 回答。）"),
            (None, true) => format!("({from} has no quota left. {to} answers for now.)"),
            (None, false) => format!("（{from} 的额度用完了，暂时由 {to} 回答。）"),
        }
    }

    pub(super) fn failure(self, reason: &str) -> &'static str {
        match reason {
            "stopped" => self.say("已停止。", "Stopped."),
            "rate_limited" => self.say(
                "这个 Bot 的额度用完了，这条还没有回答。额度恢复后请再发一次。",
                "The usage limit of this Bot is reached, so this is not answered yet. Please send it again later.",
            ),
            "auth_expired" => self.say(
                "这个 Bot 的引擎没有登录，或者账号没有权限，这条还没有回答。请在电脑上处理好，然后再发一次。",
                "The engine of this Bot is not signed in, or the account has no access, so this is not answered yet. Please sort that out on the computer, then send it again.",
            ),
            _ => self.say(
                "这条没有回答成功。请再发一次；原因可以在电脑上的 Tomo 里看到。",
                "I could not answer this. Please send it again; Tomo on the computer shows the reason.",
            ),
        }
    }
}

/// Tells the Bot that its answer is read on a phone.
pub(super) fn place_note(places: &BTreeSet<MessengerKind>, in_group: bool) -> String {
    let names: Vec<&str> = places
        .iter()
        .map(|p| match p {
            MessengerKind::Feishu => "Feishu",
            MessengerKind::Weixin => "WeChat",
        })
        .collect();
    if names.is_empty() {
        return String::new();
    }
    let others = match in_group {
        true => " The user wrote this in a group of the messenger, and your answer goes there, where other people read it. Say nothing private, and nothing about other projects, people or earlier talks that the user did not bring up there.",
        false => "",
    };
    format!(
        "<reading_place>\nFrom Tomo: the user reads this answer in {} on the phone. Keep it short, without wide tables. They cannot open files or task cards of this computer there, so say in words what matters, and mention it when something can be done only in Tomo on the computer.{others}\n</reading_place>\n\n",
        names.join(" and ")
    )
}

/// Keeps every link running until the server stops.
pub(super) async fn run(pool: RepoPool) {
    let im = &pool.main_chats.im;
    // The time tells a renewed link from the old one.
    let mut running: BTreeMap<String, (u64, tokio::task::JoinHandle<()>)> = BTreeMap::new();
    while !pool.shutting_down.load(Ordering::SeqCst) {
        let bots: BTreeSet<String> =
            pool.settings.read().await.bots.iter().map(|b| b.id.clone()).collect();
        let links = lock(&im.book).links.clone();
        running.retain(|id, (linked_at, task)| {
            let same = links.get(id).is_some_and(|l| l.linked_at_ms == *linked_at)
                && !task.is_finished();
            let has_bot = links.get(id).is_some_and(|l| bots.contains(&l.bot_id));
            if same && !has_bot {
                // The user deleted the Bot, so its login must not stay either.
                im.remove_link(id);
            }
            if !(same && has_bot) {
                task.abort();
            }
            same && has_bot
        });
        for (id, link) in &links {
            if running.contains_key(id) || !bots.contains(&link.bot_id) {
                continue;
            }
            match Running::new(&pool, id, link) {
                Ok(link_run) => {
                    let task = tokio::spawn(Arc::new(link_run).run());
                    running.insert(id.clone(), (link.linked_at_ms, task));
                }
                Err(e) => tracing::error!(link = %id, error = %e, "a messenger link did not start"),
            }
        }
        im.pause(Duration::from_secs(1)).await;
    }
    for (_, task) in running.into_values() {
        task.abort();
    }
}

fn parse_kind(kind: &str) -> Result<MessengerKind, HttpError> {
    match kind {
        "feishu" => Ok(MessengerKind::Feishu),
        "weixin" => Ok(MessengerKind::Weixin),
        _ => Err((StatusCode::NOT_FOUND, "unknown messenger".to_string())),
    }
}

pub(crate) async fn list_links(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    Ok(Json(serde_json::json!({ "links": pool.main_chats.im.views() })))
}

#[derive(Deserialize)]
pub(crate) struct ChangeLinkRequest {
    all_reports: bool,
}

pub(crate) async fn change_link(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path((kind, bot_id)): Path<(String, String)>,
    Json(req): Json<ChangeLinkRequest>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let id = link_id(parse_kind(&kind)?, &bot_id);
    pool.main_chats.im.change_link(&id, |l| l.all_reports = req.all_reports);
    Ok(Json(serde_json::json!({ "links": pool.main_chats.im.views() })))
}

pub(crate) async fn delete_link(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path((kind, bot_id)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let id = link_id(parse_kind(&kind)?, &bot_id);
    if !pool.main_chats.im.remove_link(&id) {
        return Err((StatusCode::NOT_FOUND, "this Bot has no such link".to_string()));
    }
    Ok(Json(serde_json::json!({ "links": pool.main_chats.im.views() })))
}

#[cfg(test)]
mod tests;
