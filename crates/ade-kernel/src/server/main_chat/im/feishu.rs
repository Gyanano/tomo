//! Feishu through its open platform: a long connection for messages, REST for the rest.
//! It follows the official SDK (`larksuite/node-sdk`).

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use super::frame::Frame;
use super::*;
use crate::server::voice::local;

const HANDSHAKE: Duration = Duration::from_secs(15);
/// The connection is dead when a ping stays unanswered for this long.
const PONG_WITHIN: Duration = Duration::from_secs(30);
const LOOK_EVERY: Duration = Duration::from_secs(5);
const DEFAULT_PING: Duration = Duration::from_secs(120);
const MAX_PARTS: usize = 64;
/// Feishu wants to hear about a press within three seconds.
const PRESSED_WITHIN: Duration = Duration::from_millis(2_300);
const TOKEN_EXPIRED: [i64; 3] = [99991661, 99991663, 99991664];
const LOGIN_REFUSED: [i64; 6] = [10003, 10014, 20001, 99991660, 99991665, 1_000_040_345];
/// Rate limits, and a message that is still being sent.
const PASSING: [i64; 3] = [99991400, 230020, 230049];
const BAD_CARD: i64 = 230099;

pub(super) struct ApiError {
    /// 0 when there was no answer.
    status: u16,
    pub(super) code: i64,
    words: String,
}

impl ApiError {
    fn passes(&self) -> bool {
        matches!(self.status, 0 | 408 | 429 | 500..) || PASSING.contains(&self.code)
    }

    pub(super) fn is_login(&self) -> bool {
        LOGIN_REFUSED.contains(&self.code)
    }
}

impl From<reqwest::Error> for ApiError {
    fn from(e: reqwest::Error) -> Self {
        Self { status: 0, code: 0, words: e.without_url().to_string() }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "status {}, code {}: {}", self.status, self.code, self.words)
    }
}

pub(super) struct Client {
    http: reqwest::Client,
    base: String,
    app_id: String,
    app_secret: String,
    token: Mutex<Option<(String, Instant)>>,
}

async fn read(response: reqwest::Response) -> Result<Value, ApiError> {
    let status = response.status();
    let raw = response.bytes().await?;
    let body: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    let code = body["code"].as_i64().unwrap_or(0);
    if status.is_success() && code == 0 {
        return Ok(body);
    }
    let words = body["msg"].as_str().unwrap_or_default().to_string();
    Err(ApiError { status: status.as_u16(), code, words })
}

/// An answer as a card, because only cards show Markdown.
pub(super) fn card(letter: &Letter) -> Value {
    let markdown = letter.text.as_str();
    let first = markdown.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
    let summary: String = first.chars().filter(|c| !matches!(c, '*' | '#' | '`')).take(60).collect();
    let text = json!({ "tag": "markdown", "content": markdown });
    let buttons = letter.choices.iter().enumerate().map(|(n, choice)| {
        let mut value = choice.value.clone();
        value["label"] = json!(choice.label);
        value["room"] = json!(letter.room);
        json!({
            "tag": "button", "width": "fill",
            "type": if n == 0 { "primary" } else { "default" },
            "text": { "tag": "plain_text", "content": choice.label },
            "behaviors": [{ "type": "callback", "value": value }],
        })
    });
    let elements: Vec<Value> = std::iter::once(text).chain(buttons).collect();
    let mut card = json!({
        "schema": "2.0",
        // A card that changes after a click changes for everybody who sees it.
        "config": { "summary": { "content": summary.trim() }, "update_multi": true },
        "body": { "elements": elements },
    });
    if let Some(Headline { title, color }) = &letter.headline {
        card["header"] = json!({ "template": color, "title": { "tag": "plain_text", "content": title } });
    }
    card
}

impl Client {
    pub(super) fn new(http: reqwest::Client, base: String, app_id: &str, app_secret: &str) -> Self {
        Self {
            http,
            base,
            app_id: app_id.to_string(),
            app_secret: app_secret.to_string(),
            token: Mutex::new(None),
        }
    }

    async fn token(&self) -> Result<String, ApiError> {
        let mut kept = self.token.lock().await;
        if let Some((token, until)) = kept.as_ref() {
            if Instant::now() < *until {
                return Ok(token.clone());
            }
        }
        let url = format!("{}/open-apis/auth/v3/tenant_access_token/internal", self.base);
        let body = json!({ "app_id": self.app_id, "app_secret": self.app_secret });
        let answer = read(self.http.post(url).json(&body).send().await?).await?;
        let token = answer["tenant_access_token"].as_str().unwrap_or_default().to_string();
        let lasts = answer["expire"].as_u64().unwrap_or(7200);
        // Renewed five minutes early, or earlier for a token that lasts only shortly.
        let lasts = lasts.saturating_sub(300.min(lasts / 5));
        *kept = Some((token.clone(), Instant::now() + Duration::from_secs(lasts)));
        Ok(token)
    }

    async fn call(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value, ApiError> {
        let mut renewed = false;
        loop {
            let token = self.token().await?;
            let mut request = self
                .http
                .request(method.clone(), format!("{}/open-apis{path}", self.base))
                .bearer_auth(token);
            if let Some(body) = body {
                request = request.json(body);
            }
            match read(request.send().await?).await {
                Err(e) if !renewed && TOKEN_EXPIRED.contains(&e.code) => {
                    *self.token.lock().await = None;
                    renewed = true;
                }
                other => return other,
            }
        }
    }

    /// Whether the app is approved and in use.
    pub(super) async fn is_enabled(&self) -> Result<bool, ApiError> {
        let info = self.call(reqwest::Method::GET, "/bot/v3/info", None).await?;
        Ok(info["bot"]["activate_status"].as_i64() == Some(2))
    }

    async fn send_as(&self, to: (&str, &str), kind: &str, content: &Value, uuid: String) -> Result<String, ApiError> {
        // Feishu sends a message with the same `uuid` only once within an hour.
        let body = json!({
            "receive_id": to.1,
            "msg_type": kind,
            "content": content.to_string(),
            "uuid": uuid,
        });
        let path = format!("/im/v1/messages?receive_id_type={}", to.0);
        let answer = self.call(reqwest::Method::POST, &path, Some(&body)).await?;
        Ok(answer["data"]["message_id"].as_str().unwrap_or_default().to_string())
    }

    pub(super) async fn send(&self, to: &str, out: &Outgoing) -> Result<String, SendError> {
        let uuid = format!("tomo-{}-{}", out.created_at_ms, out.id);
        let to = match &out.letter.room {
            Some(room) => ("chat_id", room.as_str()),
            None => ("open_id", to),
        };
        let mut sent = self.send_as(to, "interactive", &card(&out.letter), uuid.clone()).await;
        if sent.as_ref().is_err_and(|e| e.code == BAD_CARD) {
            let plain = json!({ "text": out.letter.text });
            sent = self.send_as(to, "text", &plain, format!("{uuid}-t")).await;
        }
        sent.map_err(|e| {
            // A login that is refused now may be renewed, and the answer should not be lost then.
            if e.passes() || e.is_login() {
                SendError::Later(e.to_string())
            } else {
                SendError::Refused(e.to_string())
            }
        })
    }

    pub(super) async fn add_reaction(&self, message_id: &str) -> Option<String> {
        let path = format!("/im/v1/messages/{message_id}/reactions");
        let body = json!({ "reaction_type": { "emoji_type": "Typing" } });
        let answer = self.call(reqwest::Method::POST, &path, Some(&body)).await.ok()?;
        answer["data"]["reaction_id"].as_str().map(str::to_string)
    }

    pub(super) async fn remove_reaction(&self, message_id: &str, reaction: &str) {
        let path = format!("/im/v1/messages/{message_id}/reactions/{reaction}");
        let _ = self.call(reqwest::Method::DELETE, &path, None).await;
    }

    pub(super) async fn download(&self, message_id: &str, key: &str, kind: &str) -> Result<Vec<u8>, String> {
        let token = self.token().await.map_err(|e| e.to_string())?;
        let url = format!(
            "{}/open-apis/im/v1/messages/{message_id}/resources/{key}?type={kind}",
            self.base
        );
        let request = self.http.get(url).bearer_auth(token).timeout(Duration::from_secs(120));
        read_file(request.send().await.map_err(|e| e.without_url().to_string())?).await
    }

    pub(super) async fn transcribe(
        &self, local: &local::Local, id: &str, key: &str, words: Words,
    ) -> Result<String, &'static str> {
        let setup = words.say(
            "请在电脑上打开 Tomo 的「设置」→「语音通话」，下载 SenseVoiceSmall 后再发语音。",
            "On your computer, open Tomo Settings → Voice calls and download SenseVoiceSmall, then resend your voice message.",
        );
        let retry = words.say("没听清这段语音，请重新录制或发文字。", "I couldn't hear that. Please record it again or send text.");
        // A call's cloud setting never applies to voice messages.
        if !local.installed() {
            return Err(setup);
        }
        let audio = self.download(id, key, "file").await.map_err(|_| {
            words.say("语音下载失败，请重新发送。", "I couldn't download the recording. Please send it again.")
        })?;
        local.hear_opus(audio).await.map_err(|e| if e == local::UNAVAILABLE { setup } else { retry })
    }

    /// Asks for the address of the long connection.
    async fn socket_address(&self) -> Result<(String, Duration), ApiError> {
        let body = json!({ "AppID": self.app_id, "AppSecret": self.app_secret });
        let url = format!("{}/callback/ws/endpoint", self.base);
        let request = self.http.post(url).header("locale", "zh").json(&body);
        let answer = read(request.send().await?).await?;
        let url = answer["data"]["URL"].as_str().unwrap_or_default().to_string();
        let secs = answer["data"]["ClientConfig"]["PingInterval"].as_u64().filter(|s| *s > 0);
        Ok((url, secs.map_or(DEFAULT_PING, Duration::from_secs)))
    }
}

/// Words, pictures and files of a message. Kinds that the chat cannot take leave it empty.
fn read_content(kind: &str, content: &Value, out: &mut Inbound) {
    let picture = |key: &Value| {
        key.as_str().map(|key| InFile {
            name: "picture".to_string(),
            // The kind of picture is read from its content.
            mime: "application/octet-stream",
            at: FileRef::Feishu { key: key.to_string(), kind: "image" },
        })
    };
    match kind {
        "text" => out.text = content["text"].as_str().unwrap_or_default().to_string(),
        "audio" => out.audio_key = content["file_key"].as_str().filter(|k| !k.is_empty()).map(str::to_owned),
        "image" => out.files.extend(picture(&content["image_key"])),
        "file" => {
            if let Some(key) = content["file_key"].as_str() {
                out.files.push(InFile {
                    name: content["file_name"].as_str().unwrap_or("file").to_string(),
                    mime: "application/octet-stream",
                    at: FileRef::Feishu { key: key.to_string(), kind: "file" },
                });
            }
        }
        "post" => {
            let mut lines: Vec<String> = Vec::new();
            lines.extend(content["title"].as_str().filter(|t| !t.is_empty()).map(str::to_string));
            for row in content["content"].as_array().into_iter().flatten() {
                let mut line = String::new();
                for node in row.as_array().into_iter().flatten() {
                    let words = node["text"].as_str().unwrap_or_default();
                    match node["tag"].as_str().unwrap_or_default() {
                        "img" => out.files.extend(picture(&node["image_key"])),
                        "a" => match node["href"].as_str().filter(|href| *href != words) {
                            Some(href) => line.push_str(&format!("{words} ({href})")),
                            None => line.push_str(words),
                        },
                        "code_block" => line.push_str(&format!("```\n{words}\n```")),
                        _ => line.push_str(words),
                    }
                }
                lines.push(line);
            }
            out.text = lines.join("\n").trim().to_string();
        }
        _ => {}
    }
}

/// A message to the Bot: a private one, or one in a group that mentions it.
fn parse(event: &Value) -> Option<Inbound> {
    if event["header"]["event_type"].as_str() != Some("im.message.receive_v1") {
        return None;
    }
    let (sender, message) = (&event["event"]["sender"], &event["event"]["message"]);
    if sender["sender_type"].as_str() != Some("user") {
        return None;
    }
    let room = match message["chat_type"].as_str() {
        Some("p2p") => None,
        // Feishu sends only those that mention the Bot.
        Some("group") => Some(message["chat_id"].as_str()?.to_string()),
        _ => return None,
    };
    let mut out = Inbound {
        sender: sender["sender_id"]["open_id"].as_str()?.to_string(),
        message_id: message["message_id"].as_str()?.to_string(),
        quote: message["parent_id"].as_str().map(|id| Quote::Id(id.to_string())),
        room,
        ..Inbound::default()
    };
    let content = serde_json::from_str(message["content"].as_str()?).ok()?;
    read_content(message["message_type"].as_str()?, &content, &mut out);
    // Mentions are placeholders such as `@_user_1`. The first one is how the Bot was called.
    for (n, mention) in message["mentions"].as_array().into_iter().flatten().enumerate() {
        let Some(key) = mention["key"].as_str() else { continue };
        let name = format!("@{}", mention["name"].as_str().unwrap_or_default());
        out.text = out.text.replace(key, if n == 0 && out.room.is_some() { "" } else { &name });
    }
    out.text = out.text.trim().to_string();
    Some(out)
}

/// A press on a button of a card.
fn press(event: &Value) -> Option<Click> {
    if event["header"]["event_type"].as_str() != Some("card.action.trigger") {
        return None;
    }
    let event = &event["event"];
    let value = event["action"]["value"].clone();
    Some(Click {
        sender: event["operator"]["open_id"].as_str()?.to_string(),
        message_id: event["context"]["open_message_id"].as_str().unwrap_or_default().to_string(),
        room: value["room"].as_str().map(str::to_string),
        value,
    })
}

/// What Feishu shows after a press, in the form of the official SDK.
fn pressed(done: Option<Pressed>) -> Vec<u8> {
    let Some(Pressed { ok, words, card }) = done else { return br#"{"code":200}"#.to_vec() };
    let mut answer = json!({ "toast": { "type": if ok { "success" } else { "warning" }, "content": words } });
    if let Some(card) = card {
        answer["card"] = json!({ "type": "raw", "data": card });
    }
    let data = base64::engine::general_purpose::STANDARD.encode(answer.to_string());
    json!({ "code": 200, "data": data }).to_string().into_bytes()
}

/// Puts the parts of an event together. Returns the whole event with its last part.
#[derive(Default)]
struct Parts(BTreeMap<String, Vec<Option<Vec<u8>>>>);

impl Parts {
    fn add(&mut self, frame: &Frame) -> Option<Vec<u8>> {
        let number = |key: &str| frame.header(key).and_then(|v| v.parse::<usize>().ok());
        let (sum, seq) = (number("sum").unwrap_or(1), number("seq").unwrap_or(0));
        if sum <= 1 {
            return Some(frame.payload.clone());
        }
        if sum > 1024 || seq >= sum {
            return None;
        }
        if self.0.len() >= MAX_PARTS {
            self.0.clear();
        }
        let id = frame.header("message_id")?.to_string();
        let parts = self.0.entry(id.clone()).or_insert_with(|| vec![None; sum]);
        *parts.get_mut(seq)? = Some(frame.payload.clone());
        if parts.iter().any(Option::is_none) {
            return None;
        }
        Some(self.0.remove(&id)?.into_iter().flatten().flatten().collect())
    }
}

/// Holds one connection until it breaks.
async fn connection(
    link: &Arc<Running>,
    url: &str,
    mut ping_every: Duration,
    inbox: &mpsc::UnboundedSender<Inbound>,
) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url).map_err(|e| e.to_string())?;
    if parsed.scheme() != "wss" && parsed.host_str() != Some("127.0.0.1") {
        return Err("the connection would not be encrypted".to_string());
    }
    let service = parsed.query_pairs().find(|(k, _)| k == "service_id");
    let service = service.and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
    let (socket, _) = tokio::time::timeout(HANDSHAKE, tokio_tungstenite::connect_async(url))
        .await
        .map_err(|_| "the handshake took too long".to_string())?
        .map_err(|e| e.to_string())?;
    link.set_state(LinkState::Online);
    let (mut write, mut read) = socket.split();
    let mut parts = Parts::default();
    let mut look = tokio::time::interval(LOOK_EVERY);
    let mut pinged: Option<Instant> = None;
    let mut next_ping = Instant::now();
    let mut clock = now_ms();
    loop {
        tokio::select! {
            _ = look.tick() => {
                // The computer slept: the connection is probably gone, so ask at once.
                let slept = now_ms().saturating_sub(clock) > 30_000;
                clock = now_ms();
                if pinged.is_some_and(|at| at.elapsed() > PONG_WITHIN) {
                    return Err("a ping was not answered".to_string());
                }
                if pinged.is_none() && (slept || Instant::now() >= next_ping) {
                    let ping = WsMessage::Binary(Frame::ping(service).encode().into());
                    write.send(ping).await.map_err(|e| e.to_string())?;
                    pinged = Some(Instant::now());
                    next_ping = Instant::now() + ping_every;
                }
            }
            message = read.next() => {
                let raw = match message {
                    Some(Ok(WsMessage::Binary(raw))) => raw,
                    Some(Ok(WsMessage::Close(_))) | None => return Err("Feishu closed the connection".to_string()),
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Err(e.to_string()),
                };
                pinged = None;
                let Some(mut frame) = Frame::decode(&raw) else { continue };
                if frame.method == 0 {
                    let config: Value = serde_json::from_slice(&frame.payload).unwrap_or(Value::Null);
                    if let Some(secs) = config["PingInterval"].as_u64().filter(|s| *s > 0) {
                        ping_every = Duration::from_secs(secs);
                    }
                    continue;
                }
                if frame.header("type") != Some("event") {
                    continue;
                }
                let Some(whole) = parts.add(&frame) else { continue };
                // Without a confirmation Feishu sends it again, to the next start.
                if link.pool.shutting_down.load(Ordering::SeqCst) {
                    return Err("the server stops".to_string());
                }
                let event: Value = serde_json::from_slice(&whole).unwrap_or(Value::Null);
                // Feishu sends an event again unless it is confirmed within three seconds, so the
                // message is worked on elsewhere.
                if let Some(message) = parse(&event) {
                    let _ = inbox.send(message);
                }
                let done = match press(&event) {
                    Some(click) => {
                        let link = link.clone();
                        // It goes on even if Feishu cannot wait for it.
                        let work = tokio::spawn(async move { link.click(click).await });
                        tokio::time::timeout(PRESSED_WITHIN, work).await.ok().and_then(Result::ok)
                    }
                    None => None,
                };
                frame.headers.push(("biz_rt".to_string(), "0".to_string()));
                frame.payload = pressed(done);
                write.send(WsMessage::Binary(frame.encode().into())).await.map_err(|e| e.to_string())?;
            }
        }
    }
}

pub(super) async fn receive(link: &Arc<Running>, client: &Client) {
    let (inbox, mut taken) = mpsc::unbounded_channel();
    let take = async {
        while let Some(message) = taken.recv().await {
            link.take(message).await;
        }
    };
    let connect = async {
        let mut failures = 0;
        loop {
            match client.socket_address().await {
                Ok((url, ping_every)) => {
                    let since = Instant::now();
                    if let Err(why) = connection(link, &url, ping_every, &inbox).await {
                        tracing::info!(link = %link.id, why, "the Feishu connection ended");
                    }
                    if since.elapsed() > Duration::from_secs(60) {
                        failures = 0;
                    }
                    link.set_state(LinkState::Offline);
                }
                Err(e) if e.is_login() => link.set_state(LinkState::LoginExpired),
                Err(e) => {
                    tracing::warn!(link = %link.id, error = %e, "Feishu gave no connection");
                    let waits = e.status != 0 && matches!(client.is_enabled().await, Ok(false));
                    link.set_state(if waits { LinkState::NotEnabled } else { LinkState::Offline });
                }
            }
            let secs = RETRY_SECS[failures.min(RETRY_SECS.len() - 1)];
            failures += 1;
            tokio::time::sleep(Duration::from_secs(secs)).await;
        }
    };
    tokio::join!(take, connect);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: &str, content: Value) -> Value {
        json!({
            "schema": "2.0",
            "header": { "event_type": "im.message.receive_v1" },
            "event": {
                "sender": { "sender_id": { "open_id": "ou_me" }, "sender_type": "user" },
                "message": {
                    "message_id": "om_1", "chat_type": "p2p", "message_type": kind,
                    "content": content.to_string(),
                },
            },
        })
    }

    #[test]
    fn words_and_files_of_a_message_are_read() {
        let m = parse(&event("text", json!({ "text": "你好" }))).unwrap();
        assert_eq!((m.sender.as_str(), m.message_id.as_str(), m.text.as_str()), ("ou_me", "om_1", "你好"));
        let post = json!({ "title": "计划", "content": [
            [{ "tag": "text", "text": "看 " }, { "tag": "a", "text": "这里", "href": "https://a.test" }],
            [{ "tag": "img", "image_key": "img_1" }],
        ] });
        let m = parse(&event("post", post)).unwrap();
        assert_eq!(m.text, "计划\n看 这里 (https://a.test)");
        assert_eq!(m.files.len(), 1);
        let m = parse(&event("audio", json!({ "file_key": "f" }))).unwrap();
        assert_eq!(m.audio_key.as_deref(), Some("f"));
        assert!(m.text.is_empty() && m.files.is_empty());
    }

    #[test]
    fn a_group_is_known_and_other_bots_are_not_heard() {
        let mut group = event("text", json!({ "text": "@_user_1 问问 @_user_2" }));
        group["event"]["message"]["chat_type"] = json!("group");
        group["event"]["message"]["chat_id"] = json!("oc_1");
        group["event"]["message"]["mentions"] = json!([{ "key": "@_user_1", "name": "阿克" }, { "key": "@_user_2", "name": "小李" }]);
        let heard = parse(&group).unwrap();
        assert_eq!((heard.room.as_deref(), heard.text.as_str()), (Some("oc_1"), "问问 @小李"));
        let mut bot = event("text", json!({ "text": "hi" }));
        bot["event"]["sender"]["sender_type"] = json!("app");
        assert!(parse(&bot).is_none());
    }

    #[test]
    fn an_event_in_parts_is_put_together_in_any_order() {
        let part = |seq: usize, words: &str| Frame {
            headers: [("message_id", "m"), ("sum", "3"), ("seq", &seq.to_string())]
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .to_vec(),
            payload: words.as_bytes().to_vec(),
            ..Frame::default()
        };
        let mut parts = Parts::default();
        assert_eq!(parts.add(&part(2, "c")), None);
        assert_eq!(parts.add(&part(0, "a")), None);
        assert_eq!(parts.add(&part(9, "x")), None);
        assert_eq!(parts.add(&part(1, "b")).unwrap(), b"abc");
        assert!(parts.0.is_empty());
    }
}
