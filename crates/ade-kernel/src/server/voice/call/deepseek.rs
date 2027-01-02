use super::*;
use crate::settings::{UserSettings, API_KEY_CLEAR_SENTINEL};
use futures_util::SinkExt;
use reqwest::{header, Client};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Error, Message as Ws};

#[derive(Clone)]
pub(super) struct DeepSeek {
    http: Client,
    base: String,
    key: String,
}

fn status(code: u16) -> &'static str {
    match code {
        401 | 403 => "invalid_key",
        402 => "insufficient_balance",
        429 => "rate_limited",
        408 | 504 => NETWORK,
        _ => SERVICE,
    }
}

fn parse(raw: &[u8]) -> ResultOf<Value> {
    serde_json::from_slice(raw).map_err(|_| SERVICE)
}

impl DeepSeek {
    pub(super) fn new(settings: &UserSettings, draft: &str) -> ResultOf<Self> {
        let key = match draft.trim() {
            API_KEY_CLEAR_SENTINEL => return Err("missing_key"),
            // Local stand-ins must never receive a key from the test runner's environment.
            #[cfg(test)]
            "" if settings.api_providers.deepseek.api_key.trim().is_empty() => return Err("missing_key"),
            "" => settings.resolve_api_key(ade_harness::ApiVendor::DeepSeek).ok_or("missing_key")?.1,
            s => s.to_owned(),
        };
        if key.len() > 512 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("invalid_key");
        }
        #[cfg(not(test))]
        let base = "https://api.deepseek.com";
        #[cfg(test)]
        let base = {
            let cfg = &settings.api_providers.deepseek;
            assert!(cfg.base_url.starts_with("http://127.0.0.1:"));
            &cfg.base_url
        };
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|_| NETWORK)?;
        Ok(Self { key, base: base.into(), http })
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.http.post(format!("{}{path}", self.base)).bearer_auth(&self.key)
    }

    async fn send(req: reqwest::RequestBuilder) -> ResultOf<reqwest::Response> {
        let response = req.send().await.map_err(|_| NETWORK)?;
        if !response.status().is_success() {
            return Err(status(response.status().as_u16()));
        }
        Ok(response)
    }
}

impl Recognizer for DeepSeek {
    async fn hear(&self, wav: Bytes) -> ResultOf<String> {
        let boundary = crate::server::generate_session_token();
        let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"voice.wav\"\r\nContent-Type: audio/wav\r\n\r\n").into_bytes();
        body.extend_from_slice(&wav);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let request = self
            .post("/v1/tools/asr")
            .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
            .body(body);
        let response = Self::send(request).await?.bytes().await.map_err(|_| NETWORK)?;
        let result = parse(&response)?;
        let text = result["text"].as_str().ok_or(SERVICE)?.trim();
        if text.is_empty() {
            return Err("no_speech");
        }
        if text.contains(&self.key) {
            return Err(SERVICE);
        }
        Ok(text.to_owned())
    }
}

impl Model for DeepSeek {
    fn answer(&self, messages: Vec<Value>, can_hand: bool) -> Feed<'_, Delta> {
        Box::pin(async_stream::try_stream! {
            let mut body = json!({"model":"deepseek-flash","stream":true,"thinking":{"type":"disabled"},"messages":messages});
            if can_hand {
                body["tools"] = json!([{"type":"function","function":{"name":"hand_to_bot","description":"把用户原话交给 Bot 办理",
                    "parameters":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}}},
                    {"type":"function","function":{"name":"hang_up","description":"用户明确要结束通话时，道别后挂断",
                    "parameters":{"type":"object","properties":{}}}}]);
            }
            let mut response = Self::send(self.post("/chat/completions").json(&body)).await?;
            let mut buf = Vec::new();
            // Somebody can ask for something and say goodbye in one breath.
            let mut calls: [(String, String); 2] = Default::default();
            let mut pending = String::new();
            let mut done = false;
            'read: while let Some(bytes) = response.chunk().await.map_err(|_| NETWORK)? {
                buf.extend_from_slice(&bytes);
                while let Some(end) = buf.iter().position(|b| *b == b'\n') {
                    let line: Vec<_> = buf.drain(..=end).collect();
                    let Some(data) = line.strip_prefix(b"data:") else { continue };
                    if data.trim_ascii() == b"[DONE]" { done = true; break 'read; }
                    let event = parse(data)?;
                    if !event["error"].is_null() { Err(SERVICE)?; }
                    let choice = &event["choices"][0];
                    let delta = &choice["delta"];
                    for tool in delta["tool_calls"].as_array().into_iter().flatten() {
                        let at = tool["index"].as_u64().unwrap_or_default() as usize;
                        if !can_hand || at >= calls.len() { Err(SERVICE)?; }
                        let function = &tool["function"];
                        calls[at].0.push_str(function["name"].as_str().unwrap_or_default());
                        calls[at].1.push_str(function["arguments"].as_str().unwrap_or_default());
                    }
                    if let Some(text) = delta["content"].as_str() {
                        pending.push_str(text);
                        // Even an echoed key split across several SSE events must not reach a subtitle.
                        if pending.contains(&self.key) { Err(SERVICE)?; }
                        let cut = pending.char_indices().find(|(i, _)| self.key.starts_with(&pending[*i..]))
                            .map_or(pending.len(), |(i, _)| i);
                        if cut > 0 { yield Delta::Text(pending.drain(..cut).collect()); }
                    }
                    if let Some(reason) = choice["finish_reason"].as_str() {
                        if !matches!(reason, "stop" | "tool_calls") { Err(SERVICE)?; }
                        done = true;
                        break 'read;
                    }
                }
                if buf.len() > 1024 * 1024 { Err(SERVICE)?; }
            }
            if !done { Err(NETWORK)?; }
            if !pending.is_empty() { yield Delta::Text(pending); }
            for (name, args) in calls.iter().filter(|(name, _)| !name.is_empty()) {
                match name.as_str() {
                    "hand_to_bot" if parse(args.as_bytes())?["text"].is_string() => yield Delta::Hand,
                    "hang_up" => yield Delta::HangUp,
                    _ => Err(SERVICE)?,
                }
            }
        })
    }
}

fn text_frame(s: &str) -> Ws {
    Ws::Text(json!({"event":"text","text":s}).to_string().into())
}

impl DeepSeek {
    pub(super) fn contains_key(&self, bytes: &[u8]) -> bool {
        bytes.windows(self.key.len()).any(|w| w == self.key.as_bytes())
    }

    pub(super) fn speak<'a>(&'a self, voice: &'static str, mut text: Feed<'a, String>) -> Feed<'a, Output> {
        Box::pin(async_stream::try_stream! {
            let url = format!("{}/v1/tools/tts?voice_id={voice}&format=pcm", self.base.replacen("http","ws",1));
            let mut req = url.into_client_request().map_err(|_| SERVICE)?;
            let mut auth = header::HeaderValue::from_str(&format!("Bearer {}", self.key)).map_err(|_| "invalid_key")?;
            auth.set_sensitive(true);
            req.headers_mut().insert(header::AUTHORIZATION, auth);
            // Overlap the handshake with model startup. Interrupt still drops both futures.
            let dial = async {
                tokio::time::timeout(Duration::from_secs(30), tokio_tungstenite::connect_async(req))
                    .await.map_err(|_| NETWORK)?.map_err(|e| match e {
                        Error::Http(r) => status(r.status().as_u16()), _ => NETWORK,
                    })
            };
            let (first, (mut ws, _)) = tokio::try_join!(async { text.next().await.ok_or(SERVICE)? }, dial)?;
            ws.send(text_frame(&first)).await.map_err(|_| NETWORK)?;
            yield Output::Words(first);
            let (mut finished, mut heard) = (false, false);
            loop {
                let incoming = tokio::select! {
                    part = text.next(), if !finished => Ok(part),
                    frame = ws.next() => Err(frame),
                };
                match incoming {
                    Ok(Some(part)) => {
                        let words = part?;
                        ws.send(text_frame(&words)).await.map_err(|_| NETWORK)?;
                        yield Output::Words(words);
                    }
                    Ok(None) => {
                        ws.send(Ws::Text(r#"{"event":"finish_text"}"#.into())).await.map_err(|_| NETWORK)?;
                        finished = true;
                    }
                    Err(Some(Ok(Ws::Binary(pcm)))) => {
                        if pcm.is_empty() || pcm.len() % 2 != 0 || self.contains_key(&pcm) {
                            Err(SERVICE)?;
                        }
                        heard = true;
                        yield Output::Audio(pcm);
                    }
                    Err(Some(Ok(Ws::Text(raw)))) => {
                        let result = parse(raw.as_bytes())?;
                        if result["event"] != "finish" { Err(SERVICE)?; }
                        match result["code"].as_str() {
                            Some("success") if finished && heard => break,
                            Some("invalid_key" | "invalid_api_key") => Err("invalid_key")?,
                            Some("insufficient_balance") => Err("insufficient_balance")?,
                            Some("rate_limit" | "rate_limited") => Err("rate_limited")?,
                            _ => Err(SERVICE)?,
                        }
                    }
                    Err(Some(Ok(Ws::Ping(_) | Ws::Pong(_)))) => {}
                    _ => Err(NETWORK)?,
                }
            }
        })
    }
}
