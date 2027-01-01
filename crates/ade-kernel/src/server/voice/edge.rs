//! Edge Read Aloud. Use the workspace WebSocket stack and the MIT edge-tts-rust
//! protocol helpers so rustls keeps a single provider (ring).

use std::{collections::BTreeMap, io, time::SystemTime};

use axum::http::{header, StatusCode};
use edge_tts_rust::{
    build_ssml, generate_sec_ms_gec, normalize_voice, speech_config_message, Boundary, DEFAULT_OUTPUT_FORMAT_MP3,
};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::{
    tungstenite::{
        handshake::{client::generate_key, derive_accept_key},
        protocol::Role,
        Message,
    },
    WebSocketStream,
};

use super::{Audio, Bytes, Speech};
use crate::settings::UserSettings;

pub(super) const SERVICE: &str = "https://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1";
const CLIENT: &str = "6A5AA1D4EAFF4E9FB37E23D68491D6F4";

pub(super) fn proxy(settings: &UserSettings) -> Result<Option<reqwest::Proxy>, reqwest::Error> {
    let pick = |vars: BTreeMap<String, String>| {
        ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "HTTP_PROXY", "http_proxy"]
            .iter()
            .find_map(|k| vars.get(*k).cloned())
    };
    let url = pick(settings.proxy_env_overrides()).or_else(|| {
        (settings.auto_system_proxy && std::env::var_os("ADE_DISABLE_SYSTEM_PROXY").is_none())
            .then(|| pick(ade_harness::detect_system_proxy_env()))
            .flatten()
    });
    url.map(|url| reqwest::Proxy::all(url).map(|p| p.no_proxy(reqwest::NoProxy::from_string(&settings.no_proxy))))
        .transpose()
}

fn failed<T>(_: T) -> io::Error {
    // Network errors can contain the request URI or proxy credentials.
    io::Error::other("speech service unavailable")
}

fn id() -> String {
    crate::server::generate_session_token()[..32].to_owned()
}

async fn connect(service: &str, proxy: Option<reqwest::Proxy>) -> io::Result<WebSocketStream<reqwest::Upgraded>> {
    // Let reqwest tunnel the HTTP upgrade for HTTP, HTTPS and SOCKS proxies alike.
    let mut client = reqwest::Client::builder().http1_only().no_proxy().redirect(reqwest::redirect::Policy::none());
    if let Some(proxy) = proxy {
        client = client.proxy(proxy);
    }
    let key = generate_key();
    let response = client.build().map_err(failed)?.get(service)
        .query(&[("TrustedClientToken", CLIENT), ("ConnectionId", &id()),
            ("Sec-MS-GEC", &generate_sec_ms_gec(SystemTime::now())), ("Sec-MS-GEC-Version", "2-155.0.4283.45")])
        .header(header::ORIGIN, "chrome-extension://jdiccldimpdaibmpdkjnbmckianbfold")
        .header(header::USER_AGENT, "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36 Edg/155.0.0.0")
        .header(header::CACHE_CONTROL, "no-cache").header(header::PRAGMA, "no-cache")
        .header(header::CONNECTION, "Upgrade").header(header::UPGRADE, "websocket")
        .header(header::SEC_WEBSOCKET_VERSION, "13").header(header::SEC_WEBSOCKET_KEY, &key)
        .send().await.map_err(failed)?;
    let accept = derive_accept_key(key.as_bytes());
    if response.status() != StatusCode::SWITCHING_PROTOCOLS
        || response.headers().get(header::SEC_WEBSOCKET_ACCEPT).is_none_or(|v| v != accept.as_str())
    {
        return Err(failed(()));
    }
    Ok(WebSocketStream::from_raw_socket(response.upgrade().await.map_err(failed)?, Role::Client, None).await)
}

fn audio(frame: Bytes) -> io::Result<Bytes> {
    let size = u16::from_be_bytes(frame.first_chunk().copied().ok_or_else(|| failed(()))?) as usize;
    let head = frame.get(2..size + 2).ok_or_else(|| failed(()))?;
    if !std::str::from_utf8(head).map_err(failed)?.lines().any(|s| s == "Path:audio") {
        return Err(failed(()));
    }
    Ok(frame.slice(2 + size..))
}

// Even six-byte XML entities fit in a 4 KiB turn. Prefer a pause near the end.
fn next_part(text: &str) -> (&str, &str) {
    let Some((limit, _)) = text.char_indices().nth(650) else { return (text, "") };
    let end = text[..limit]
        .rmatch_indices([' ', '。', '！', '？'])
        .find(|(i, _)| *i > limit / 2)
        .map_or(limit, |(i, pause)| i + pause.len());
    text.split_at(end)
}

pub(super) fn speak(
    speech: Speech,
    proxy: Result<Option<reqwest::Proxy>, reqwest::Error>,
    service: &'static str,
) -> Audio {
    async_stream::try_stream! {
        let voice = normalize_voice(&speech.voice).map_err(failed)?;
        let mut ws = connect(service, proxy.map_err(failed)?).await?;
        let mut rest = speech.text.as_str();
        while !rest.is_empty() {
            let (part, tail) = next_part(rest);
            rest = tail;
            let config = speech_config_message(Boundary::Sentence, DEFAULT_OUTPUT_FORMAT_MP3);
            let xml = build_ssml(&voice, "+0%", "+0%", "+0Hz", part);
            let ssml = format!("X-RequestId:{}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{}\r\nPath:ssml\r\n\r\n{xml}", id(), chrono::Utc::now().to_rfc2822());
            ws.send(Message::text(config)).await.map_err(failed)?;
            ws.send(Message::text(ssml)).await.map_err(failed)?;
            let mut heard = false;
            loop {
                let msg = tokio::time::timeout(super::FIRST_SOUND, ws.next())
                    .await.map_err(failed)?.ok_or_else(|| failed(()))?.map_err(failed)?;
                match msg {
                    Message::Binary(frame) => {
                        let bytes = audio(frame)?;
                        if !bytes.is_empty() {
                            heard = true;
                            yield bytes;
                        }
                    }
                    Message::Text(s) if s.lines().any(|l| l == "Path:turn.end") => break,
                    Message::Text(s) if s.lines().any(|l| l == "Path:error") => Err(failed(()))?,
                    Message::Close(_) => Err(failed(()))?,
                    _ => {}
                }
            }
            if !heard { Err(failed(()))?; }
        }
    }.boxed()
}
