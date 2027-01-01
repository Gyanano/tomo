//! WeChat through Tencent's iLink Bot API: a long poll for messages, plain requests for the rest.
//! It follows Tencent's own open-source client (`Tencent/openclaw-weixin`).

use aes::cipher::{generic_array::GenericArray, BlockDecrypt, KeyInit};
use base64::Engine as _;
use serde_json::{json, Value};

use super::*;

const POLL: Duration = Duration::from_secs(40);
const LOGIN_EXPIRED: i64 = -14;
const NO_CONTEXT: i64 = -2;
/// How long Tencent asks clients to stay quiet after a login expired.
const EXPIRED_PAUSE: Duration = Duration::from_secs(3600);
const CDN: &str = "https://novac2c.cdn.weixin.qq.com/c2c";

/// Hosts that may receive the login.
pub(super) fn is_weixin(url: &str) -> bool {
    let ours = |u: reqwest::Url| {
        let host = u.host_str().unwrap_or_default().to_string();
        u.scheme() == "https" && (host == "weixin.qq.com" || host.ends_with(".weixin.qq.com"))
    };
    is_local(url) || reqwest::Url::parse(url).is_ok_and(ours)
}

pub(super) struct Media {
    /// Full address, or the parameter for the usual one.
    pub(super) url: String,
    pub(super) key: String,
}

pub(super) struct Client {
    http: reqwest::Client,
    base: String,
    token: String,
}

fn base_info() -> Value {
    json!({ "channel_version": env!("CARGO_PKG_VERSION") })
}

/// Tencent expects a random number here with every request.
fn wechat_uin() -> String {
    let mut raw = [0u8; 4];
    let _ = getrandom::fill(&mut raw);
    base64::engine::general_purpose::STANDARD.encode(u32::from_be_bytes(raw).to_string())
}

fn code(answer: &Value) -> i64 {
    let of = |key: &str| answer[key].as_i64().unwrap_or(0);
    if of("errcode") != 0 { of("errcode") } else { of("ret") }
}

/// IDs come as numbers above 2^53 or as text.
fn id(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

impl Client {
    pub(super) fn new(http: reqwest::Client, base: &str, token: &str) -> Self {
        Self { http, base: base.trim_end_matches('/').to_string(), token: token.to_string() }
    }

    async fn post(&self, path: &str, mut body: Value, limit: Duration) -> Result<Value, reqwest::Error> {
        body["base_info"] = base_info();
        let response = self
            .http
            .post(format!("{}/ilink/bot/{path}", self.base))
            .bearer_auth(&self.token)
            .header("AuthorizationType", "ilink_bot_token")
            .header("X-WECHAT-UIN", wechat_uin())
            .timeout(limit)
            .json(&body)
            .send()
            .await?
            .error_for_status()?;
        // Some requests are answered with an empty body.
        let raw = response.bytes().await?;
        Ok(serde_json::from_slice(&raw).unwrap_or(Value::Null))
    }

    pub(super) async fn send(&self, to: &str, context: &str, out: &Outgoing) -> Result<String, SendError> {
        // An old token is refused, but WeChat may still take a message without one.
        for context in [context, ""] {
            let message = json!({ "msg": {
                "from_user_id": "",
                "to_user_id": to,
                "client_id": format!("tomo-{}-{}", out.created_at_ms, out.id),
                "message_type": 2,
                "message_state": 2,
                "context_token": context,
                "item_list": [{ "type": 1, "text_item": { "text": out.letter.text } }],
            } });
            let answer = self.post("sendmessage", message, Duration::from_secs(15)).await;
            let answer = answer.map_err(|e| SendError::Later(e.without_url().to_string()))?;
            match code(&answer) {
                0 => return Ok(id(&answer["message_id"])),
                NO_CONTEXT | LOGIN_EXPIRED => {}
                other => return Err(SendError::Later(format!("WeChat answered with code {other}"))),
            }
        }
        Err(SendError::NeedsMessage)
    }

    pub(super) async fn typing_ticket(&self, user: &str, context: &str) -> Option<String> {
        let body = json!({ "ilink_user_id": user, "context_token": context });
        let answer = self.post("getconfig", body, Duration::from_secs(10)).await.ok()?;
        answer["typing_ticket"].as_str().filter(|t| !t.is_empty()).map(str::to_string)
    }

    pub(super) async fn set_typing(&self, user: &str, ticket: &str, on: bool) {
        let status = if on { 1 } else { 2 };
        let body = json!({ "ilink_user_id": user, "typing_ticket": ticket, "status": status });
        let _ = self.post("sendtyping", body, Duration::from_secs(10)).await;
    }

    pub(super) async fn download(&self, media: &Media) -> Result<Vec<u8>, String> {
        let url = if media.url.contains("://") {
            reqwest::Url::parse(&media.url).ok()
        } else {
            let query = [("encrypted_query_param", media.url.as_str())];
            reqwest::Url::parse_with_params(&format!("{CDN}/download"), query).ok()
        };
        let url = url.filter(|u| is_weixin(u.as_str())).ok_or("the file has a strange address")?;
        let response = self.http.get(url).timeout(Duration::from_secs(120)).send().await;
        let raw = read_file(response.map_err(|e| e.without_url().to_string())?).await?;
        if media.key.is_empty() { Ok(raw) } else { decrypt(raw, &media.key) }
    }
}

/// The key is 16 bytes, written as hex, as Base64, or as Base64 of the hex.
fn parse_key(key: &str) -> Option<[u8; 16]> {
    let from_hex = |raw: &[u8]| hex::decode(raw).ok()?.try_into().ok();
    if let Some(found) = from_hex(key.as_bytes()) {
        return Some(found);
    }
    let raw = base64::engine::general_purpose::STANDARD.decode(key).ok()?;
    raw.as_slice().try_into().ok().or_else(|| from_hex(&raw))
}

/// AES-128-ECB with PKCS#7, which is what the WeChat file server uses.
fn decrypt(mut raw: Vec<u8>, key: &str) -> Result<Vec<u8>, String> {
    let key = parse_key(key).ok_or("the file has a strange key")?;
    if raw.is_empty() || !raw.len().is_multiple_of(16) {
        return Err("the file is incomplete".to_string());
    }
    let cipher = aes::Aes128::new(&GenericArray::from(key));
    for block in raw.chunks_exact_mut(16) {
        cipher.decrypt_block(GenericArray::from_mut_slice(block));
    }
    let pad = usize::from(raw[raw.len() - 1]);
    if !(1..=16).contains(&pad) || raw[raw.len() - pad..].iter().any(|b| usize::from(*b) != pad) {
        return Err("the file cannot be decrypted".to_string());
    }
    raw.truncate(raw.len() - pad);
    Ok(raw)
}

fn media(item: &Value) -> Option<Media> {
    let at = &item["media"];
    let url = ["full_url", "encrypt_query_param"].into_iter().find_map(|k| at[k].as_str().filter(|v| !v.is_empty()))?;
    let key = item["aeskey"].as_str().or(at["aes_key"].as_str()).unwrap_or_default();
    Some(Media { url: url.to_string(), key: key.to_string() })
}

/// `None` for messages that no person wrote.
fn parse(message: &Value) -> Option<Inbound> {
    if message["message_type"].as_i64() != Some(1) || !message["group_id"].as_str().unwrap_or_default().is_empty() {
        return None;
    }
    let mut out = Inbound {
        sender: message["from_user_id"].as_str()?.to_string(),
        message_id: id(&message["message_id"]),
        context_token: message["context_token"].as_str().map(str::to_string),
        ..Inbound::default()
    };
    if out.message_id.is_empty() {
        out.message_id = id(&message["client_id"]);
    }
    let mut words = Vec::new();
    for item in message["item_list"].as_array().into_iter().flatten() {
        let quoted = &item["ref_msg"];
        if quoted.is_object() {
            let said = quoted["message_item"]["text_item"]["text"].as_str().or(quoted["title"].as_str());
            out.quote = match said.filter(|s| !s.trim().is_empty()) {
                Some(said) => Some(Quote::Text(text::clip(said, QUOTE_CHARS))),
                None => Some(id(&quoted["svr_id"])).filter(|s| !s.is_empty()).map(Quote::Id),
            };
        }
        match item["type"].as_i64() {
            Some(1) => words.extend(item["text_item"]["text"].as_str()),
            // WeChat writes down what was said.
            Some(3) => words.extend(item["voice_item"]["text"].as_str()),
            Some(2) => out.files.extend(media(&item["image_item"]).map(|at| InFile {
                name: "picture".to_string(),
                // The kind of picture is read from its content.
                mime: "application/octet-stream",
                at: FileRef::Weixin(at),
            })),
            Some(4) => {
                let file = &item["file_item"];
                out.files.extend(media(file).map(|at| InFile {
                    name: file["file_name"].as_str().unwrap_or("file").to_string(),
                    mime: "application/octet-stream",
                    at: FileRef::Weixin(at),
                }));
            }
            _ => {}
        }
    }
    out.text = words.join("\n");
    Some(out)
}

pub(super) async fn receive(link: &Arc<Running>, client: &Client) {
    let mut failures = 0;
    // The first poll is short, so the link does not look unconnected for as long as nobody writes.
    let mut limit = Duration::from_secs(3);
    loop {
        let Some(cursor) = link.im().link(&link.id).map(|l| l.cursor) else { return };
        let started = Instant::now();
        let answer = client.post("getupdates", json!({ "get_updates_buf": cursor }), limit).await;
        let answer = match answer {
            // Nothing new within the time of a poll is normal.
            Err(e) if e.is_timeout() && !e.is_connect() => json!({}),
            Err(e) => {
                tracing::debug!(link = %link.id, error = %e.without_url(), "WeChat is not reachable");
                Value::Null
            }
            Ok(v) => v,
        };
        if answer.is_object() && code(&answer) == LOGIN_EXPIRED {
            link.set_state(LinkState::LoginExpired);
            // A new login starts a new link, which ends this one.
            tokio::time::sleep(EXPIRED_PAUSE).await;
            continue;
        }
        if !answer.is_object() || code(&answer) != 0 {
            link.set_state(LinkState::Offline);
            let secs = RETRY_SECS[failures.min(RETRY_SECS.len() - 1)];
            failures += 1;
            tokio::time::sleep(Duration::from_secs(secs)).await;
            continue;
        }
        failures = 0;
        limit = POLL;
        link.set_state(LinkState::Online);
        let messages = answer["msgs"].as_array().cloned().unwrap_or_default();
        for message in messages.iter().filter_map(parse) {
            link.take(message).await;
        }
        if link.pool.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        // Only now: what was not taken before a crash is delivered again.
        if let Some(next) = answer["get_updates_buf"].as_str().filter(|n| !n.is_empty() && *n != cursor) {
            link.im().change_link(&link.id, |l| l.cursor = next.to_string());
        }
        if messages.is_empty() && started.elapsed() < Duration::from_secs(1) {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use aes::cipher::BlockEncrypt;

    pub(in super::super) fn encrypt(plain: &[u8], key: [u8; 16]) -> Vec<u8> {
        let pad = 16 - plain.len() % 16;
        let mut raw = plain.to_vec();
        raw.resize(plain.len() + pad, pad as u8);
        let cipher = aes::Aes128::new(&GenericArray::from(key));
        for block in raw.chunks_exact_mut(16) {
            cipher.encrypt_block(GenericArray::from_mut_slice(block));
        }
        raw
    }

    #[test]
    fn files_are_decrypted_with_every_form_of_the_key() {
        // From FIPS-197, appendix C.1.
        let key: [u8; 16] = std::array::from_fn(|n| n as u8);
        let plain = hex::decode("00112233445566778899aabbccddeeff").unwrap();
        let raw = encrypt(&plain, key);
        assert_eq!(hex::encode(&raw[..16]), "69c4e0d86a7b0430d8cdb78070b4c55a");
        let b64 = |v: &[u8]| base64::engine::general_purpose::STANDARD.encode(v);
        for form in [hex::encode(key), b64(&key), b64(hex::encode(key).as_bytes())] {
            assert_eq!(decrypt(raw.clone(), &form).unwrap(), plain);
        }
        assert!(decrypt(raw.clone(), "short").is_err());
        assert!(decrypt(raw[..20].to_vec(), &hex::encode(key)).is_err());
        assert!(decrypt(raw, &hex::encode([9u8; 16])).is_err());
    }

    #[test]
    fn the_login_goes_only_to_wechat() {
        assert!(is_weixin("https://ilinkai.weixin.qq.com"));
        assert!(is_weixin("http://127.0.0.1:9"));
        for bad in [
            "http://ilinkai.weixin.qq.com",
            "https://weixin.qq.com.evil.test",
            "https://evil-weixin.qq.com",
            "https://user@evil.test/.weixin.qq.com",
            "nothing",
        ] {
            assert!(!is_weixin(bad), "{bad}");
        }
    }

    #[test]
    fn a_message_is_read_with_its_quote_and_voice() {
        let raw = json!({
            "message_id": 7_430_000_000_000_000_123u64, "from_user_id": "u", "message_type": 1,
            "context_token": "c",
            "item_list": [
                { "type": 1, "text_item": { "text": "改成蓝色" }, "ref_msg": { "svr_id": 99 } },
                { "type": 3, "voice_item": { "text": "快一点" } },
                { "type": 2, "image_item": { "aeskey": "k", "media": { "encrypt_query_param": "q" } } },
            ],
        });
        let m = parse(&raw).unwrap();
        assert_eq!(m.message_id, "7430000000000000123");
        assert_eq!(m.text, "改成蓝色\n快一点");
        assert!(matches!(m.quote, Some(Quote::Id(ref id)) if id == "99"));
        assert_eq!(m.files.len(), 1);
        assert!(parse(&json!({ "message_type": 2, "from_user_id": "u" })).is_none());
    }
}
