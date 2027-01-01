//! The standalone endpoint never uploads audio. Calls choose once, before the first utterance.
mod download;
#[cfg(test)]
mod tests;

use super::{call, edge, verify_pool_arbiter_request, Bytes, HeaderMap, HttpError, Json, RepoPool, State, StatusCode};
use crate::settings::CallRecognition;
use axum::http::Method;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    sync::{Mutex, Notify},
    task::spawn_blocking,
};

const MODEL: &str = "model.int8.onnx";
const TOKENS: &str = "tokens.txt";
const UNAVAILABLE: &str = "local_unavailable";

#[derive(Default)]
struct Transfer {
    cancel: Option<Arc<Notify>>,
    failed: bool,
}

pub(crate) struct Local {
    dir: PathBuf,
    transfer: Mutex<Transfer>,
    engine: Arc<Mutex<Option<OfflineRecognizer>>>,
}

fn matches_hash(path: &Path, expected: &str) -> bool {
    let mut hash = Sha256::new();
    fs::File::open(path)
        .and_then(|mut f| io::copy(&mut f, &mut hash))
        .is_ok()
        && hex::encode(hash.finalize()) == expected
}

fn verified(dir: &Path) -> bool {
    matches_hash(
        &dir.join(TOKENS),
        "f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc",
    ) && matches_hash(
        &dir.join(MODEL),
        "c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51",
    )
}

impl Local {
    pub(crate) fn new(settings: &Path) -> Self {
        Self {
            dir: settings.with_file_name("sensevoice-small-int8-2024-07-17"),
            transfer: Mutex::default(),
            engine: Arc::default(),
        }
    }

    pub(super) fn for_call(&self, choice: CallRecognition) -> Option<&Self> {
        match choice {
            CallRecognition::Cloud => None,
            // A broken installation must not silently send the recording to the cloud.
            CallRecognition::Auto if matches!(self.dir.try_exists(), Ok(false)) => None,
            _ => Some(self),
        }
    }

    pub(super) async fn hear(&self, wav: Bytes) -> Result<String, &'static str> {
        let dir = self.dir.clone();
        // Queue outside the blocking pool. Interrupting a queued turn drops it immediately.
        let mut engine = self.engine.clone().lock_owned().await;
        spawn_blocking(move || {
            let pcm = call::pcm(&wav).ok_or("invalid_wav")?;
            if engine.is_none() {
                if !verified(&dir) {
                    return Err(UNAVAILABLE);
                }
                let mut config = OfflineRecognizerConfig::default();
                let model = &mut config.model_config;
                model.sense_voice.model = Some(dir.join(MODEL).to_string_lossy().into_owned());
                model.sense_voice.language = Some("auto".into());
                model.sense_voice.use_itn = true;
                model.tokens = Some(dir.join(TOKENS).to_string_lossy().into_owned());
                model.num_threads = 2;
                *engine = OfflineRecognizer::create(&config);
            }
            let recognizer = engine.as_ref().ok_or(UNAVAILABLE)?;
            let samples: Vec<_> = pcm
                .chunks_exact(2)
                .map(|x| i16::from_le_bytes([x[0], x[1]]) as f32 / 32768.0)
                .collect();
            let stream = recognizer.create_stream();
            stream.accept_waveform(16000, &samples);
            recognizer.decode(&stream);
            let text = stream.get_result().ok_or(UNAVAILABLE)?.text.trim().to_owned();
            if text.is_empty() {
                Err("no_speech")
            } else {
                Ok(text)
            }
        })
        .await
        .map_err(|_| UNAVAILABLE)?
    }
}

pub(crate) async fn transcribe(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    wav: Bytes,
) -> Result<Json<Value>, HttpError> {
    verify_pool_arbiter_request(&headers, &pool)?;
    let text = pool.recognition.hear(wav).await.map_err(|code| {
        let status = match code {
            "invalid_wav" => StatusCode::BAD_REQUEST,
            "no_speech" => StatusCode::UNPROCESSABLE_ENTITY,
            _ => StatusCode::SERVICE_UNAVAILABLE,
        };
        (status, code.to_owned())
    })?;
    Ok(Json(json!({"text":text})))
}

pub(crate) async fn model(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    method: Method,
) -> Result<Json<Value>, HttpError> {
    verify_pool_arbiter_request(&headers, &pool)?;
    let local = pool.recognition.clone();
    let mut state = local.transfer.lock().await;
    let dir = local.dir.clone();
    let ready = state.cancel.is_none() && spawn_blocking(move || verified(&dir)).await.unwrap_or(false);
    if method == Method::POST && !ready && state.cancel.is_none() {
        let proxy =
            edge::proxy(&*pool.settings.read().await).map_err(|_| (StatusCode::BAD_REQUEST, "network".into()))?;
        let cancel = Arc::new(Notify::new());
        state.cancel = Some(cancel.clone());
        state.failed = false;
        let job = local.clone();
        tokio::spawn(async move {
            let failed = tokio::select! {
                biased;
                _ = cancel.notified() => false,
                result = download::install(&job.dir, proxy) => result.is_err(),
            };
            *job.transfer.lock().await = Transfer { cancel: None, failed };
        });
    } else if method == Method::DELETE {
        if let Some(cancel) = &state.cancel {
            cancel.notify_one();
        }
    }
    let auto_local = local.for_call(CallRecognition::Auto).is_some();
    let total = download::SIZE;
    let bytes = if ready {
        total
    } else {
        download::length(&local.dir.with_extension("part")).min(total)
    };
    Ok(Json(
        json!({"ready":ready, "auto_local":auto_local, "running":state.cancel.is_some(),
            "failed":state.failed, "bytes":bytes, "total":total}),
    ))
}
