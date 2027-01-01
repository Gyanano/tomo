//! Ordinary mailboxes: IMAP to read, SMTP to send. Nothing that is read counts as read for the user.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use futures_util::TryStreamExt;
use mail_parser::{MessageParser, MimeHeaders};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use super::oauth::Problem;

/// A direct way that leads nowhere must not hold up the one through a proxy.
const DIAL_LIMIT: Duration = Duration::from_secs(7);
pub(super) const WORK_LIMIT: Duration = Duration::from_secs(60);
/// A mailbox counts sign-ins, so one is used for several calls.
const KEPT: Duration = Duration::from_secs(120);
const MAX_MAIL: u32 = 40 * 1024 * 1024;
const MAX_WORDS: usize = 40_000;
/// Mails whose heads are looked through here, because many servers cannot search for Chinese.
const LOOKED_THROUGH: usize = 200;
const MAX_FOUND: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Lock {
    Tls,
    StartTls,
    /// Only on this computer.
    None,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Host {
    pub(super) name: String,
    pub(super) port: u16,
    pub(super) lock: Lock,
}

impl Host {
    /// Reads `imap.example.com` or `imap.example.com:993`.
    pub(super) fn read(raw: &str, usual: u16) -> Option<Self> {
        let (name, port) = match raw.trim().rsplit_once(':') {
            Some((name, port)) => (name, port.parse().ok()?),
            None => (raw.trim(), usual),
        };
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
        if name.is_empty() || name.len() > 253 || !name.chars().all(plain) {
            return None;
        }
        let lock = match port {
            _ if name == "127.0.0.1" => Lock::None,
            587 | 143 | 25 => Lock::StartTls,
            _ => Lock::Tls,
        };
        Some(Self { name: name.to_ascii_lowercase(), port, lock })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Mailbox {
    pub(super) address: String,
    pub(super) secret: String,
    pub(super) imap: Host,
    pub(super) smtp: Host,
}

/// An address that fits into a command and a head without changing either.
pub(super) fn is_address(raw: &str) -> bool {
    let Some((who, domain)) = raw.split_once('@') else { return false };
    let plain = |c: char| c.is_ascii_graphic() && !"<>()[],;:\\\"@".contains(c);
    raw.len() <= 254 && !who.is_empty() && domain.contains('.') && !domain.starts_with('.') && raw.chars().filter(|c| *c == '@').count() == 1 && raw.replace('@', "").chars().all(plain)
}

// ---------------------------------------------------------------------------------------------
// The way there
// ---------------------------------------------------------------------------------------------

trait Wire: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + std::fmt::Debug> Wire for T {}
type Line = Box<dyn Wire>;

fn io(words: impl Into<String>) -> std::io::Error {
    std::io::Error::other(words.into())
}

async fn locked(name: &str, line: Line) -> std::io::Result<Line> {
    static KNOWN: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    let config = KNOWN.get_or_init(|| {
        let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        #[allow(deprecated)]
        let base = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()));
        let base = base.with_safe_default_protocol_versions().expect("ring knows the usual versions");
        Arc::new(base.with_root_certificates(roots).with_no_client_auth())
    });
    let name = rustls::pki_types::ServerName::try_from(name.to_string()).map_err(|_| io("this is no name of a server"))?;
    Ok(Box::new(tokio_rustls::TlsConnector::from(config.clone()).connect(name, line).await?))
}

/// The HTTP proxy of the user, as `host:port` with the sign-in for it.
#[derive(Clone, Debug, Default)]
pub(super) struct Proxy(Option<(String, Option<String>)>);

impl Proxy {
    pub(super) fn of(settings: &crate::settings::UserSettings) -> Self {
        let pick = |env: &BTreeMap<String, String>| {
            let keys = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "HTTP_PROXY", "http_proxy"];
            keys.iter().filter_map(|k| env.get(*k)).find_map(|raw| {
                let url = reqwest::Url::parse(raw.trim()).ok().filter(|u| u.scheme() == "http")?;
                let pass = (!url.username().is_empty()).then(|| {
                    base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", url.username(), url.password().unwrap_or_default()))
                });
                Some((format!("{}:{}", url.host_str()?, url.port_or_known_default()?), pass))
            })
        };
        let own = pick(&settings.proxy_env_overrides());
        let off = std::env::var_os("ADE_DISABLE_SYSTEM_PROXY").is_some() || !settings.auto_system_proxy;
        Self(own.or_else(|| if off { None } else { pick(&ade_harness::detect_system_proxy_env()) }))
    }
}

async fn through(proxy: &(String, Option<String>), host: &Host) -> std::io::Result<Line> {
    let mut line = TcpStream::connect(&proxy.0).await?;
    let pass = proxy.1.as_ref().map(|p| format!("Proxy-Authorization: Basic {p}\r\n")).unwrap_or_default();
    line.write_all(format!("CONNECT {0}:{1} HTTP/1.1\r\nHost: {0}:{1}\r\n{pass}\r\n", host.name, host.port).as_bytes()).await?;
    // Byte by byte, so nothing of what the server says is lost.
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 8_192 {
            return Err(io("the proxy answers without an end"));
        }
        head.push(line.read_u8().await?);
    }
    match String::from_utf8_lossy(&head).split(' ').nth(1) {
        Some("200") => Ok(Box::new(line)),
        _ => Err(io("the proxy does not let mail through")),
    }
}

async fn dressed(host: &Host, line: Line) -> std::io::Result<Line> {
    match host.lock {
        Lock::Tls => locked(&host.name, line).await,
        _ => Ok(line),
    }
}

/// Connects directly, and through the proxy of the user if that leads nowhere.
async fn dial(host: &Host, proxy: &Proxy) -> std::io::Result<Line> {
    let direct = async { dressed(host, Box::new(TcpStream::connect((host.name.as_str(), host.port)).await?)).await };
    let first = tokio::time::timeout(DIAL_LIMIT, direct).await.unwrap_or_else(|_| Err(io("no answer")));
    match (first, &proxy.0) {
        (Err(_), Some(proxy)) => {
            let other = async { dressed(host, through(proxy, host).await?).await };
            tokio::time::timeout(DIAL_LIMIT * 2, other).await.unwrap_or_else(|_| Err(io("no answer")))
        }
        (first, _) => first,
    }
}

// ---------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------

type Session = async_imap::Session<Line>;

/// One sign-in for several calls.
#[derive(Clone, Default)]
pub(super) struct Desk(Arc<tokio::sync::Mutex<Option<(Session, Instant)>>>);

async fn sign_in(mailbox: &Mailbox, proxy: &Proxy) -> Result<Session, (Problem, String)> {
    let away = |e: &dyn std::fmt::Display| (Problem::Unreachable, e.to_string());
    let line = dial(&mailbox.imap, proxy).await.map_err(|e| away(&e))?;
    let mut client = async_imap::Client::new(line);
    client.read_response().await.map_err(|e| away(&e))?.ok_or_else(|| away(&"the server hung up"))?;
    if mailbox.imap.lock == Lock::StartTls {
        client.run_command_and_check_ok("STARTTLS", None).await.map_err(|e| away(&e))?;
        client = async_imap::Client::new(locked(&mailbox.imap.name, client.into_inner()).await.map_err(|e| away(&e))?);
    }
    // Apple wants only the name before the "@" here.
    let apple = mailbox.imap.name.ends_with(".mail.me.com");
    let user = if apple { mailbox.address.split('@').next().unwrap_or_default() } else { &mailbox.address };
    let mut session = match client.login(user, &mailbox.secret).await {
        Ok(session) => session,
        Err((async_imap::error::Error::No(words) | async_imap::error::Error::Bad(words), _)) => return Err((Problem::MailRefused, plain(&words))),
        Err((e, _)) => return Err(away(&e)),
    };
    // NetEase opens no folder for a program that does not say its name. Others may not know the command.
    let _ = session.id([("name", Some("Tomo")), ("version", Some(env!("CARGO_PKG_VERSION"))), ("vendor", Some("Tomo"))]).await;
    Ok(session)
}

/// A session in use. It is put back only after good work: one that was left in the middle answers the
/// wrong question.
struct Held<'a> {
    desk: tokio::sync::MutexGuard<'a, Option<(Session, Instant)>>,
    session: Session,
}

impl Held<'_> {
    fn back<T>(mut self, done: T) -> Result<T, String> {
        *self.desk = Some((self.session, Instant::now()));
        Ok(done)
    }
}

impl Desk {
    /// The sign-in of the last call if it still holds, else a new one.
    async fn open(&self, mailbox: &Mailbox, proxy: &Proxy) -> Result<Held<'_>, String> {
        let mut desk = self.0.lock().await;
        if let Some((mut session, at)) = desk.take() {
            if at.elapsed() < KEPT && session.noop().await.is_ok() {
                return Ok(Held { desk, session });
            }
        }
        match sign_in(mailbox, proxy).await {
            Ok(session) => Ok(Held { desk, session }),
            Err((Problem::MailRefused, words)) => Err(format!("the mailbox refused the sign-in: {words}. The user can enter a new code in Tomo under {}", super::WHERE)),
            Err((_, words)) => Err(format!("the mail server cannot be reached: {words}")),
        }
    }
}

/// The words of the server, without what the library puts around them.
fn plain(words: &str) -> String {
    let said = words.split_once("info: Some(\"").and_then(|(_, rest)| rest.rsplit_once("\")"));
    said.map_or(words, |(said, _)| said).to_string()
}

fn fault(e: async_imap::error::Error) -> String {
    plain(&e.to_string())
}

/// Folder names travel in a form of UTF-7 (RFC 3501, 5.1.3).
fn from_wire(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let Some(end) = rest[at..].find('-') else { break };
        let code = &rest[at + 1..at + end];
        let engine = base64::engine::GeneralPurpose::new(&base64::alphabet::IMAP_MUTF7, base64::engine::general_purpose::NO_PAD.with_decode_allow_trailing_bits(true));
        match code.is_empty() {
            true => out.push('&'),
            false => {
                let raw = engine.decode(code).unwrap_or_default();
                let units: Vec<u16> = raw.chunks_exact(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect();
                out.push_str(&String::from_utf16_lossy(&units));
            }
        }
        rest = &rest[at + end + 1..];
    }
    out + rest
}

fn to_wire(name: &str) -> String {
    let engine = base64::engine::GeneralPurpose::new(&base64::alphabet::IMAP_MUTF7, base64::engine::general_purpose::NO_PAD);
    let (mut out, mut wide) = (String::new(), Vec::new());
    let close = |wide: &mut Vec<u8>, out: &mut String| {
        if !wide.is_empty() {
            out.push_str(&format!("&{}-", engine.encode(&*wide)));
            wide.clear();
        }
    };
    for c in name.chars() {
        if (' '..='~').contains(&c) {
            close(&mut wide, &mut out);
            out.push(c);
            if c == '&' {
                out.push('-');
            }
        } else {
            let mut units = [0u16; 2];
            wide.extend(c.encode_utf16(&mut units).iter().flat_map(|u| u.to_be_bytes()));
        }
    }
    close(&mut wide, &mut out);
    out
}

fn people(of: Option<&mail_parser::Address<'_>>) -> Vec<String> {
    let all = of.into_iter().flat_map(|a| a.iter());
    all.filter_map(|a| {
        let address = a.address.as_deref()?;
        Some(a.name.as_deref().map_or_else(|| address.to_string(), |n| format!("{n} <{address}>")))
    })
    .collect()
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Search {
    words: String,
    from: String,
    unread: bool,
    days: Option<u32>,
    folder: String,
    limit: Option<usize>,
}

fn folder_of(name: &str) -> String {
    if name.trim().is_empty() { "INBOX".to_string() } else { to_wire(name.trim()) }
}

/// Text in quotes for a command. Line ends cannot be part of it.
fn quoted(text: &str) -> String {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

async fn heads(session: &mut Session, ids: &BTreeSet<u32>) -> Result<Vec<Value>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let set = ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let found: Vec<_> = session
        .uid_fetch(set, "(UID FLAGS RFC822.SIZE BODY.PEEK[HEADER.FIELDS (FROM TO CC SUBJECT DATE)])")
        .await
        .map_err(|e| e.to_string())?
        .try_collect()
        .await
        .map_err(|e| e.to_string())?;
    let mut all: Vec<Value> = found
        .iter()
        .filter_map(|mail| {
            let head = MessageParser::default().parse_headers(mail.header()?)?;
            Some(json!({
                "id": mail.uid?,
                "date": head.date().map(|d| d.to_rfc3339()),
                "from": people(head.from()).join(", "),
                "to": people(head.to()).join(", "),
                "subject": head.subject().unwrap_or_default(),
                "unread": !mail.flags().any(|f| f == async_imap::types::Flag::Seen),
                "size": mail.size,
            }))
        })
        .collect();
    all.sort_by_key(|m| std::cmp::Reverse(m["id"].as_u64()));
    Ok(all)
}

pub(super) async fn search(desk: &Desk, mailbox: &Mailbox, proxy: &Proxy, ask: Search) -> Result<Value, String> {
    let limit = ask.limit.unwrap_or(20).clamp(1, MAX_FOUND);
    let mut when = Vec::new();
    if ask.unread {
        when.push("UNSEEN".to_string());
    }
    if let Some(days) = ask.days {
        let since = chrono::Utc::now() - chrono::Duration::days(days.min(36_500).into());
        when.push(format!("SINCE {}", since.format("%-d-%b-%Y")));
    }
    let base = if when.is_empty() { "ALL".to_string() } else { when.join(" ") };
    let (words, from) = (ask.words.trim().to_lowercase(), ask.from.trim().to_lowercase());
    let mut held = desk.open(mailbox, proxy).await?;
    let session = &mut held.session;
    session.examine(folder_of(&ask.folder)).await.map_err(fault)?;
    let all: BTreeSet<u32> = session.uid_search(&base).await.map_err(fault)?.into_iter().collect();
    let newest = |n: usize, of: &BTreeSet<u32>| of.iter().rev().take(n).copied().collect::<BTreeSet<u32>>();
    if words.is_empty() && from.is_empty() {
        let found = json!({ "found": all.len(), "mails": heads(session, &newest(limit, &all)).await? });
        return held.back(found);
    }
    // The server also looks into the text. What it misses in the heads is found here.
    let mut asked = base.clone();
    if !from.is_empty() {
        asked.push_str(&format!(" FROM {}", quoted(&from)));
    }
    if !words.is_empty() {
        asked.push_str(&format!(" TEXT {}", quoted(&words)));
    }
    if !asked.is_ascii() {
        asked = format!("CHARSET UTF-8 {asked}");
    }
    let mut hits: BTreeSet<u32> = match session.uid_search(&asked).await {
        Ok(hits) => hits.into_iter().collect(),
        Err(async_imap::error::Error::No(_) | async_imap::error::Error::Bad(_)) => BTreeSet::new(),
        Err(e) => return Err(fault(e)),
    };
    let has = |mail: &Value, key: &str, text: &str| mail[key].as_str().is_some_and(|t| t.to_lowercase().contains(text));
    for mail in heads(session, &newest(LOOKED_THROUGH, &all)).await? {
        let fits = (from.is_empty() || has(&mail, "from", &from))
            && (words.is_empty() || ["subject", "from", "to"].iter().any(|k| has(&mail, k, &words)));
        if let (true, Some(id)) = (fits, mail["id"].as_u64()) {
            hits.extend(u32::try_from(id));
        }
    }
    let found = json!({ "found": hits.len(), "mails": heads(session, &newest(limit, &hits)).await? });
    held.back(found)
}

pub(super) async fn folders(desk: &Desk, mailbox: &Mailbox, proxy: &Proxy) -> Result<Value, String> {
    let mut held = desk.open(mailbox, proxy).await?;
    let all: Vec<_> = held.session.list(Some(""), Some("*")).await.map_err(fault)?.try_collect().await.map_err(fault)?;
    let names: Vec<String> = all.iter().map(|f| from_wire(f.name())).collect();
    held.back(json!({ "folders": names }))
}

/// A whole mail as it came.
pub(super) async fn raw(desk: &Desk, mailbox: &Mailbox, proxy: &Proxy, folder: &str, id: u32) -> Result<Vec<u8>, String> {
    let mut held = desk.open(mailbox, proxy).await?;
    let session = &mut held.session;
    session.examine(folder_of(folder)).await.map_err(fault)?;
    let size: Vec<_> = session.uid_fetch(id.to_string(), "(UID RFC822.SIZE)").await.map_err(fault)?.try_collect().await.map_err(fault)?;
    let size = size.iter().find(|m| m.uid == Some(id)).ok_or("there is no mail with this id in this folder")?.size;
    if size.is_some_and(|s| s > MAX_MAIL) {
        return Err("this mail is too large".to_string());
    }
    let found: Vec<_> = session.uid_fetch(id.to_string(), "(UID BODY.PEEK[])").await.map_err(fault)?.try_collect().await.map_err(fault)?;
    let mail = found.iter().find(|m| m.uid == Some(id)).and_then(|m| m.body()).ok_or("the mail is empty")?.to_vec();
    held.back(mail)
}

/// What an answer to a mail needs.
pub(super) struct Thread {
    pub(super) to: Vec<String>,
    pub(super) subject: String,
    pub(super) id: Option<String>,
    pub(super) before: Vec<String>,
}

pub(super) fn thread(raw: &[u8]) -> Option<Thread> {
    let mail = MessageParser::default().parse_headers(raw)?;
    let back = mail.reply_to().or_else(|| mail.from());
    let to = back.into_iter().flat_map(|a| a.iter()).filter_map(|a| a.address.as_deref().map(str::to_string)).collect();
    let before = mail.references().as_text_list().unwrap_or_default().iter().map(ToString::to_string).collect();
    Some(Thread { to, subject: mail.subject().unwrap_or_default().to_string(), id: mail.message_id().map(str::to_string), before })
}

pub(super) fn words(raw: &[u8]) -> Result<Value, String> {
    let mail = MessageParser::default().parse(raw).ok_or("the mail cannot be read")?;
    let mut text = (0..mail.text_body_count()).filter_map(|n| mail.body_text(n)).collect::<Vec<_>>().join("\n");
    let cut = text.chars().count() > MAX_WORDS;
    if cut {
        text = text.chars().take(MAX_WORDS).collect();
    }
    let files: Vec<Value> = mail.attachments().map(|a| json!({ "name": a.attachment_name().unwrap_or("attachment"), "size": a.contents().len() })).collect();
    Ok(json!({
        "from": people(mail.from()), "to": people(mail.to()), "cc": people(mail.cc()),
        "date": mail.date().map(|d| d.to_rfc3339()), "subject": mail.subject().unwrap_or_default(),
        "text": text, "cut": cut, "attachments": files,
    }))
}

/// A name that is only a name on every system.
fn file_name(raw: &str, number: usize) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last.chars().filter(|c| !c.is_control() && !"<>:\"|?*".contains(*c)).take(120).collect();
    let clean = clean.trim_matches([' ', '.']);
    match clean.is_empty() {
        true => format!("attachment-{number}"),
        false => clean.to_string(),
    }
}

/// Puts the attachments of a mail into a new folder in `home`. They are laid out elsewhere first and
/// moved there as a whole, so nothing in `home` can lead the writing away.
pub(super) fn save_files(raw: &[u8], home: &std::path::Path, aside: &std::path::Path, id: u32) -> Result<Value, String> {
    let mail = MessageParser::default().parse(raw).ok_or("the mail cannot be read")?;
    let fault = |e: std::io::Error| e.to_string();
    let draft = tempfile::tempdir_in(aside).map_err(fault)?;
    let mut names = Vec::new();
    for (n, file) in mail.attachments().enumerate() {
        let mut name = file_name(file.attachment_name().unwrap_or_default(), n + 1);
        if names.contains(&name) {
            name = format!("{}-{name}", n + 1);
        }
        std::fs::write(draft.path().join(&name), file.contents()).map_err(fault)?;
        names.push(name);
    }
    if names.is_empty() {
        return Err("this mail has no attachments".to_string());
    }
    let folder = home.join(format!("mail-{id}-{}", &super::generate_session_token()[..8]));
    std::fs::rename(draft.path(), &folder).map_err(fault)?;
    Ok(json!({ "saved": names.iter().map(|n| folder.join(n)).collect::<Vec<_>>() }))
}

// ---------------------------------------------------------------------------------------------
// Sending
// ---------------------------------------------------------------------------------------------

/// Why a mail did not leave.
#[derive(Debug)]
pub(super) enum Unsent {
    /// It is certain that nobody got it.
    No(Problem, String),
    /// The line broke after the last word, so nobody knows.
    Unsure,
}

struct Smtp(BufReader<Line>);

impl Smtp {
    async fn hear(&mut self) -> std::io::Result<(u16, String)> {
        let mut all = String::new();
        loop {
            let mut line = String::new();
            if (&mut self.0).take(4_096).read_line(&mut line).await? == 0 {
                return Err(io("the server hung up"));
            }
            let code = line.get(..3).and_then(|c| c.parse().ok()).ok_or_else(|| io("this is no mail server"))?;
            all.push_str(line.get(4..).unwrap_or_default());
            if line.as_bytes().get(3) != Some(&b'-') {
                return Ok((code, all.trim().to_string()));
            }
            if all.len() > 65_536 {
                return Err(io("the server talks without an end"));
            }
        }
    }

    async fn say(&mut self, words: &str) -> std::io::Result<(u16, String)> {
        self.0.get_mut().write_all(format!("{words}\r\n").as_bytes()).await?;
        self.0.get_mut().flush().await?;
        self.hear().await
    }

    /// Signs in. The server hears no name of this computer.
    async fn open(mailbox: &Mailbox, proxy: &Proxy) -> Result<Self, Unsent> {
        let away = |e: std::io::Error| Unsent::No(Problem::Unreachable, e.to_string());
        let wrong = |(_, words): (u16, String)| Unsent::No(Problem::Unreachable, words);
        let mut smtp = Self(BufReader::new(dial(&mailbox.smtp, proxy).await.map_err(away)?));
        let hello = smtp.hear().await.map_err(away)?;
        if hello.0 != 220 {
            return Err(wrong(hello));
        }
        let mut can = smtp.say("EHLO [127.0.0.1]").await.map_err(away)?;
        if mailbox.smtp.lock == Lock::StartTls {
            let go = smtp.say("STARTTLS").await.map_err(away)?;
            if go.0 != 220 {
                return Err(wrong(go));
            }
            // What came before the lock counts for nothing.
            smtp = Self(BufReader::new(locked(&mailbox.smtp.name, smtp.0.into_inner()).await.map_err(away)?));
            can = smtp.say("EHLO [127.0.0.1]").await.map_err(away)?;
        }
        if can.0 != 250 {
            return Err(wrong(can));
        }
        let code = |raw: &str| base64::engine::general_purpose::STANDARD.encode(raw);
        let plain = can.1.to_ascii_uppercase().lines().any(|l| l.starts_with("AUTH") && l.contains("PLAIN"));
        let said = if plain {
            smtp.say(&format!("AUTH PLAIN {}", code(&format!("\0{}\0{}", mailbox.address, mailbox.secret)))).await
        } else {
            let first = smtp.say("AUTH LOGIN").await.map_err(away)?;
            if first.0 != 334 {
                return Err(Unsent::No(Problem::MailRefused, first.1));
            }
            smtp.say(&code(&mailbox.address)).await.map_err(away)?;
            smtp.say(&code(&mailbox.secret)).await
        };
        match said.map_err(away)? {
            (235, _) => Ok(smtp),
            (_, words) => Err(Unsent::No(Problem::MailRefused, words)),
        }
    }
}

pub(super) async fn send(mailbox: &Mailbox, proxy: &Proxy, to: &[String], mail: &[u8]) -> Result<(), Unsent> {
    let late = || Unsent::No(Problem::Unreachable, "the mail server took too long".to_string());
    let before = async {
        let away = |e: std::io::Error| Unsent::No(Problem::Unreachable, e.to_string());
        let mut smtp = Smtp::open(mailbox, proxy).await?;
        let commands = std::iter::once(format!("MAIL FROM:<{}>", mailbox.address)).chain(to.iter().map(|a| format!("RCPT TO:<{a}>")));
        for command in commands.chain(["DATA".to_string()]) {
            let (code, words) = smtp.say(&command).await.map_err(away)?;
            // One address that is wrong stops the whole mail, so the user never has to ask who got it.
            if !matches!(code, 250 | 251 | 354) {
                return Err(Unsent::No(Problem::MailRejected, format!("{}: {words}", command.trim_start_matches("RCPT TO:"))));
            }
        }
        Ok(smtp)
    };
    let mut smtp = tokio::time::timeout(WORK_LIMIT, before).await.unwrap_or_else(|_| Err(late()))?;
    let mut body = Vec::with_capacity(mail.len() + 64);
    for line in mail.split_inclusive(|b| *b == b'\n') {
        if line.starts_with(b".") {
            body.push(b'.');
        }
        body.extend_from_slice(line);
    }
    if !body.ends_with(b"\r\n") {
        body.extend_from_slice(b"\r\n");
    }
    let last = async {
        smtp.0.get_mut().write_all(&body).await?;
        smtp.say(".").await
    };
    match tokio::time::timeout(WORK_LIMIT * 3, last).await {
        Ok(Ok((250, _))) => {
            let _ = tokio::time::timeout(Duration::from_secs(3), smtp.say("QUIT")).await;
            Ok(())
        }
        Ok(Ok((_, words))) => Err(Unsent::No(Problem::MailRejected, words)),
        _ => Err(Unsent::Unsure),
    }
}

/// Whether the mailbox takes the sign-in for both ways.
pub(super) async fn check(mailbox: &Mailbox, proxy: &Proxy) -> Result<(), Problem> {
    let both = async {
        let mut session = sign_in(mailbox, proxy).await?;
        session.examine("INBOX").await.map_err(|e| (Problem::MailRefused, e.to_string()))?;
        let _ = session.logout().await;
        match Smtp::open(mailbox, proxy).await {
            Ok(mut smtp) => {
                let _ = smtp.say("QUIT").await;
                Ok(())
            }
            Err(Unsent::No(problem, words)) => Err((problem, words)),
            Err(Unsent::Unsure) => Err((Problem::Unreachable, String::new())),
        }
    };
    let done = tokio::time::timeout(WORK_LIMIT, both).await.unwrap_or_else(|_| Err((Problem::Unreachable, "too slow".to_string())));
    done.map_err(|(problem, words)| {
        tracing::warn!(host = %mailbox.imap.name, %words, "a mailbox cannot be connected");
        problem
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Greets the real servers in the list. It signs in to none of them.
    #[tokio::test]
    #[ignore = "needs the network"]
    async fn the_servers_in_the_list_answer() {
        let list: Vec<Value> = serde_json::from_str(super::super::SERVICES).unwrap();
        let proxy = Proxy(ade_harness::detect_system_proxy_env().get("HTTPS_PROXY").map(|p| (p.trim_start_matches("http://").trim_end_matches('/').to_string(), None)));
        let asked = list.iter().filter_map(|s| s["mail"]["imap"].as_str().filter(|h| !h.is_empty()).map(|h| (s, h))).map(|(s, imap)| {
            let proxy = &proxy;
            async move {
                let met = async {
                    let mut client = async_imap::Client::new(dial(&Host::read(imap, 993).unwrap(), proxy).await?);
                    client.read_response().await?.ok_or_else(|| io("hung up"))?;
                    let smtp = Host::read(s["mail"]["smtp"].as_str().unwrap(), 465).unwrap();
                    let mut line = Smtp(BufReader::new(dial(&smtp, proxy).await?));
                    line.hear().await?;
                    let mut can = line.say("EHLO [127.0.0.1]").await?;
                    if smtp.lock == Lock::StartTls {
                        line.say("STARTTLS").await?;
                        line = Smtp(BufReader::new(locked(&smtp.name, line.0.into_inner()).await?));
                        can = line.say("EHLO [127.0.0.1]").await?;
                    }
                    Ok::<_, std::io::Error>(can.1.lines().find(|l| l.starts_with("AUTH")).unwrap_or("no AUTH").to_string())
                };
                let met = met.await;
                println!("{} {met:?}", s["name"]);
                met.is_ok_and(|a| a.starts_with("AUTH"))
            }
        });
        assert!(futures_util::future::join_all(asked).await.iter().all(|ok| *ok));
    }

    #[test]
    fn folder_names_travel_and_come_back() {
        for (name, wire) in [("其他文件夹/发票", "&UXZO1mWHTvZZOQ-/&U9F5aA-"), ("A & B", "A &- B"), ("INBOX", "INBOX")] {
            assert_eq!((to_wire(name).as_str(), from_wire(wire).as_str()), (wire, name));
        }
        assert_eq!(from_wire("&broken"), "&broken");
    }

    #[test]
    fn only_plain_addresses_and_hosts() {
        for good in ["a@b.cn", "first.last+tag@mail.example.com"] {
            assert!(is_address(good), "{good}");
        }
        for bad in ["a", "a@b", "a@@b.cn", "a@b.cn\r\nBcc: x@y.z", "a b@c.de", "<a@b.cn>", "a@b.cn,c@d.ef", "@b.cn"] {
            assert!(!is_address(bad), "{bad}");
        }
        let locks = ["imap.qq.com", "smtp.mail.me.com:587", "127.0.0.1:2525"].map(|h| Host::read(h, 993).unwrap().lock);
        assert_eq!(locks, [Lock::Tls, Lock::StartTls, Lock::None]);
        assert!(Host::read("a b", 1).is_none() && Host::read("x:y", 1).is_none() && Host::read("", 1).is_none());
    }

    #[test]
    fn attachments_keep_to_their_folder() {
        assert_eq!(file_name("../../etc/passwd", 1), "passwd");
        assert_eq!(file_name("C:\\x\\月报.pdf", 1), "月报.pdf");
        assert_eq!(file_name("..", 2), "attachment-2");
    }
}
