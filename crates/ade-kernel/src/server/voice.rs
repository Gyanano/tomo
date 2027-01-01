//! Read aloud. The response owns the stream, so disconnecting also stops synthesis.

pub(crate) mod call;
mod edge;
pub(crate) mod local;
mod system;
#[cfg(test)]
mod tests;

use std::{io, sync::OnceLock, time::Duration};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::{
    stream::{self, BoxStream},
    StreamExt,
};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde::Deserialize;

use crate::multi_repo::{verify_pool_arbiter_request, RepoPool};
use crate::settings::ReadingVoice;

type Audio = BoxStream<'static, io::Result<Bytes>>;
type HttpError = (StatusCode, String);
const FIRST_SOUND: Duration = Duration::from_secs(5);
const PROVIDER: &str = "x-tomo-voice-provider";
const ZH: &str = "zh-CN-XiaoxiaoNeural";
const EN: &str = "en-US-AriaNeural";

#[derive(Deserialize)]
pub(crate) struct Request {
    text: String,
    voice: Option<String>,
    #[serde(default)]
    split: bool,
}

#[derive(Clone)]
struct Speech {
    text: String,
    voice: String,
}

fn clean(text: &str, chinese: bool) -> String {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut words = String::new();
    let mut events = Parser::new_ext(text, options);
    while let Some(event) = events.next() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => {
                words.push_str(if chinese { " 这里有一段代码 " } else { " Here is a code block. " });
                events.find(|e| matches!(e, Event::End(TagEnd::CodeBlock)));
            }
            Event::Start(Tag::Table(_)) => {
                events.find(|e| matches!(e, Event::End(TagEnd::Table)));
            }
            Event::Text(s) | Event::Code(s) => words.push_str(&s),
            Event::SoftBreak
            | Event::HardBreak
            | Event::Rule
            | Event::End(TagEnd::Item | TagEnd::Heading(_) | TagEnd::Paragraph) => words.push(' '),
            _ => {}
        }
    }
    // Bare addresses can span several Markdown events. Keep the Chinese sentence after a URL.
    static URL: OnceLock<regex_lite::Regex> = OnceLock::new();
    let url = URL
        .get_or_init(|| regex_lite::Regex::new(r"(?i)(?:https?://|ftp://|www\.)[^\s<>，。！？；、（）【】]+").unwrap());
    url.replace_all(&words, " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

// Split after Markdown removal so a boundary cannot expose part of a code block or table.
fn sentences(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut count = 0;
    for (i, c) in text.char_indices() {
        count += 1;
        let end = i + c.len_utf8();
        if matches!(c, '。' | '？' | '！' | '!' | '?')
            || (c == '.' && text[end..].starts_with(' '))
            || (count >= 100 && matches!(c, ' ' | '，' | '；'))
            || count >= 180
        {
            parts.push(&text[start..end]);
            start = end;
            count = 0;
        }
    }
    parts.push(&text[start..]);
    parts.into_iter().map(str::trim).filter(|s| !s.is_empty()).collect()
}

fn prepare(req: Request, chinese: bool, choice: ReadingVoice) -> Result<Speech, HttpError> {
    let bad = |msg: &str| (StatusCode::BAD_REQUEST, msg.to_string());
    if req.text.chars().count() > 10_000 {
        return Err(bad("text exceeds 10000 characters"));
    }
    let text = clean(&req.text, chinese);
    if text.is_empty() {
        return Err(bad("nothing to read"));
    }
    // Even one Han character in mixed speech calls for the bilingual Chinese voice.
    let han = text
        .chars()
        .any(|c| matches!(c, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{323af}'));
    let default = match (choice, han) {
        (ReadingVoice::Male, true) => "zh-CN-YunxiNeural",
        (ReadingVoice::Male, false) => "en-US-GuyNeural",
        (_, true) => ZH,
        (_, false) => EN,
    };
    let voice = req.voice.unwrap_or_else(|| default.to_owned());
    if voice.is_empty() || voice.len() > 100 || !voice.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
        return Err(bad("invalid voice"));
    }
    Ok(Speech { text, voice })
}

pub(crate) async fn speech(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<Request>,
) -> Result<Response, HttpError> {
    verify_pool_arbiter_request(&headers, &pool)?;
    let settings = pool.settings.read().await;
    let chinese = match settings.language.as_str() {
        "zh-CN" => true,
        "en" => false,
        _ => headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| s.to_ascii_lowercase().starts_with("zh")),
    };
    if req.split {
        return Ok(Json(sentences(&clean(&req.text, chinese))).into_response());
    }
    let choice = settings.reading_voice;
    let speech = prepare(req, chinese, choice)?;
    let online = if choice == ReadingVoice::System {
        stream::empty().boxed()
    } else {
        edge::speak(speech.clone(), edge::proxy(&settings), edge::SERVICE)
    };
    drop(settings);
    synthesize(online, system::speak(speech)).await
}

async fn synthesize(mut edge: Audio, mut system: Audio) -> Result<Response, HttpError> {
    // Commit to one codec only after a nonempty frame. WAV cannot follow MP3 in the same body.
    let (provider, mime, first, rest) = match tokio::time::timeout(FIRST_SOUND, edge.next()).await {
        Ok(Some(Ok(bytes))) => ("edge", "audio/mpeg", bytes, edge),
        _ => {
            drop(edge);
            let Some(Ok(bytes)) = system.next().await else {
                return Err((StatusCode::SERVICE_UNAVAILABLE, "speech unavailable".into()));
            };
            ("system", "audio/wav", bytes, system)
        }
    };
    let audio = stream::once(async move { Ok(first) }).chain(rest);
    Ok((
        [
            ("content-type", mime),
            (PROVIDER, provider),
            ("access-control-expose-headers", PROVIDER),
            ("cache-control", "no-store"),
        ],
        Body::from_stream(audio),
    )
        .into_response())
}
