//! Calls and the settings sample use the same voice and 24 kHz mono PCM.
use super::{deepseek::DeepSeek, *};
use crate::server::voice::{edge, prepare, Request as SpeechRequest};
use crate::settings::{CallProvider, CallVoice, ReadingVoice, UserSettings};
use axum::{
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};

pub(super) enum Speaker {
    DeepSeek(DeepSeek, &'static str),
    Microsoft(ReadingVoice, Option<reqwest::Proxy>),
}

impl Speaker {
    pub(super) fn for_call(settings: &UserSettings) -> ResultOf<(DeepSeek, Self)> {
        let client = match settings.call_provider {
            CallProvider::DeepSeek => DeepSeek::new(settings, "")?,
        };
        let voice = Self::new(settings, settings.call_voice, || Ok(client.clone()))?;
        Ok((client, voice))
    }

    fn new(settings: &UserSettings, voice: CallVoice, client: impl FnOnce() -> ResultOf<DeepSeek>) -> ResultOf<Self> {
        Ok(match voice {
            CallVoice::Stella => Self::DeepSeek(client()?, "stella"),
            CallVoice::Tide => Self::DeepSeek(client()?, "tide"),
            CallVoice::MicrosoftFemale | CallVoice::MicrosoftMale => {
                let reading =
                    if voice == CallVoice::MicrosoftMale { ReadingVoice::Male } else { ReadingVoice::Default };
                Self::Microsoft(reading, edge::proxy(settings).map_err(|_| NETWORK)?)
            }
        })
    }
}

impl Synthesizer for Speaker {
    fn speak<'a>(&'a self, mut text: Feed<'a, String>) -> Feed<'a, Output> {
        let (reading, proxy) = match self {
            Self::DeepSeek(client, voice) => return client.speak(voice, text),
            Self::Microsoft(reading, proxy) => (*reading, proxy.clone()),
        };
        Box::pin(async_stream::try_stream! {
            // Edge needs a whole phrase in one request. Keep model tokens out of separate requests.
            let mut phrase = String::new();
            loop {
                let end = match text.next().await {
                    Some(part) => {
                        let words = part?;
                        phrase.push_str(&words);
                        yield Output::Words(words);
                        if !phrase.ends_with(['。', '！', '？', '.', '!', '?', '\n']) && phrase.chars().count() < 120 {
                            continue;
                        }
                        false
                    }
                    None => true,
                };
                if !phrase.trim().is_empty() {
                    let req = SpeechRequest { text: std::mem::take(&mut phrase), voice: None, split: false };
                    let speech = prepare(req, true, reading).map_err(|_| SERVICE)?;
                    #[cfg(not(test))]
                    let service = edge::SERVICE;
                    #[cfg(test)]
                    let service = "http://127.0.0.1:1/voice";
                    let mut audio = edge::speak(speech, Ok(proxy.clone()), service);
                    let mut mp3 = Vec::new();
                    while let Some(frame) = audio.next().await {
                        mp3.extend_from_slice(&frame.map_err(|_| NETWORK)?);
                        if mp3.len() > 1024 * 1024 { Err(SERVICE)?; }
                    }
                    let decoded = nanomp3::decode_all::<i16>(&mp3);
                    if decoded.sample_rate != 24000 || decoded.channels != Some(nanomp3::Channels::Mono)
                        || decoded.samples.is_empty() || decoded.format_changed { Err(SERVICE)?; }
                    let pcm: Vec<u8> = decoded.samples.into_iter().flat_map(i16::to_le_bytes).collect();
                    yield Output::Audio(pcm.into());
                }
                if end { break; }
            }
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct Preview {
    voice: CallVoice,
    #[serde(default)]
    api_key: String,
    chinese: bool,
}

pub(crate) async fn preview(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<Preview>,
) -> Result<Response, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let failed = |code: &'static str| (StatusCode::BAD_GATEWAY, code.to_owned());
    let settings = pool.settings.read().await;
    let speaker = Speaker::new(&settings, req.voice, || DeepSeek::new(&settings, &req.api_key)).map_err(failed)?;
    drop(settings);
    let sample = if req.chinese {
        "你好，通话时你会听到这个声音。"
    } else {
        "Hello, this is how I’ll sound on a call."
    };
    let mut audio = speaker.speak(Box::pin(futures_util::stream::once(async move { Ok(sample.to_owned()) })));
    // DecodeAudioData needs a complete WAV. Wait for the provider's final status before replying.
    let mut wav = b"RIFF....WAVEfmt \x10\0\0\0\x01\0\x01\0\xc0\x5d\0\0\x80\xbb\0\0\x02\0\x10\0data....".to_vec();
    let deadline = Instant::now() + Duration::from_secs(30);
    while let Some(piece) = tokio::time::timeout_at(deadline, audio.next()).await.map_err(|_| failed(NETWORK))? {
        if let Output::Audio(pcm) = piece.map_err(failed)? {
            if wav.len() + pcm.len() > 48_000 * 30 {
                return Err(failed(SERVICE));
            }
            wav.extend_from_slice(&pcm);
        }
    }
    let len = wav.len() as u32;
    // Check the joined response too, in case an echo spanned two frames.
    if len == 44 || matches!(&speaker, Speaker::DeepSeek(client, _) if client.contains_key(&wav[44..])) {
        return Err(failed(SERVICE));
    }
    wav[4..8].copy_from_slice(&(len - 8).to_le_bytes());
    wav[40..44].copy_from_slice(&(len - 44).to_le_bytes());
    Ok(([("content-type", "audio/wav"), ("cache-control", "no-store")], wav).into_response())
}
