use super::*;
use axum::body::to_bytes;
use futures_util::SinkExt;
use tokio::{
    net::{TcpListener, TcpStream},
    time::{timeout, Instant},
};
use tokio_tungstenite::{accept_async, tungstenite::Message, WebSocketStream};
use tower::ServiceExt;

use crate::{multi_repo::build_pool_router, settings::UserSettings};

fn request(text: &str) -> Request {
    Request { text: text.into(), voice: None, split: false }
}

#[test]
fn cleans_what_would_be_spoken() {
    let text = "# **标题**\n\n- [说明](https://example.org) 和 `Tomo`\n- 见https://a.test/a?b=1，继续\n\n\
                ~~~rust\nprivate()\n~~~\n\n名字 | 内容\n---|---\n甲|乙\n\n> *结束*";
    assert_eq!(clean(text, true), "标题 说明 和 Tomo 见 ，继续 这里有一段代码 结束");
    assert_eq!(clean("```js\nsecret\n```\n\n<https://a.test> www.test.com", false), "Here is a code block.");
    assert_eq!(clean("    indented code\n", true), "这里有一段代码");
    assert!(prepare(request("https://example.org"), true, ReadingVoice::Default).is_err());
}

#[test]
fn voice_and_size_follow_the_text() {
    let read = |text| prepare(request(text), true, ReadingVoice::Default).unwrap().voice;
    assert_eq!(read("Only English"), EN);
    assert_eq!(read("中"), ZH);
    assert_eq!(read("English with one 汉"), ZH);
    assert_eq!(read(&"中".repeat(10_000)), ZH);
    assert!(prepare(request(&"a".repeat(10_001)), true, ReadingVoice::Default).is_err());
    let mut r = request("Hello");
    r.voice = Some("en-US-GuyNeural".into());
    assert_eq!(prepare(r, false, ReadingVoice::Default).unwrap().voice, "en-US-GuyNeural");
    let mut r = request("Hello");
    r.voice = Some("bad'/>".into());
    assert!(prepare(r, false, ReadingVoice::Default).is_err());
}

fn frame(data: &[u8]) -> Message {
    let head = b"Content-Type:audio/mpeg\r\nPath:audio\r\n";
    Message::binary([&(head.len() as u16).to_be_bytes()[..], head, data].concat())
}

// The local proxy itself answers the WebSocket upgrade. Even a missed proxy stays on loopback.
async fn mock(text: &str) -> (Audio, tokio::task::JoinHandle<WebSocketStream<TcpStream>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let settings = UserSettings {
        https_proxy: format!("http://{}", listener.local_addr().unwrap()),
        auto_system_proxy: false,
        ..UserSettings::default()
    };
    let service = tokio::spawn(async move {
        let mut ws = accept_async(listener.accept().await.unwrap().0).await.unwrap();
        let config = ws.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(config.contains("Path:speech.config") && config.contains("mono-mp3"));
        let xml = ws.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(xml.contains("XiaoxiaoNeural") && xml.contains("甲 &amp; Tomo"));
        ws.send(Message::text("Path:turn.start\r\n\r\n")).await.unwrap();
        ws.send(frame(b"")).await.unwrap();
        ws
    });
    let speech = prepare(request(text), true, ReadingVoice::Default).unwrap();
    (edge::speak(speech, edge::proxy(&settings), "http://127.0.0.1:1/voice"), service)
}

fn offline() -> Audio {
    stream::iter([Ok(Bytes::from_static(b"local"))]).boxed()
}

#[tokio::test]
async fn streams_before_the_end_and_strips_frame_headers() {
    let (edge, service) = mock("甲 & Tomo").await;
    let peer = tokio::spawn(async move {
        let mut ws = service.await.unwrap();
        ws.send(frame(b"first")).await.unwrap();
        ws
    });
    let response = timeout(Duration::from_secs(2), synthesize(edge, offline())).await.unwrap().unwrap();
    assert_eq!(response.headers()[PROVIDER], "edge");
    assert_eq!(response.headers()[header::CONTENT_TYPE], "audio/mpeg");
    let mut body = response.into_body().into_data_stream();
    assert_eq!(body.next().await.unwrap().unwrap(), "first");
    let mut ws = peer.await.unwrap();
    ws.send(frame(b"second")).await.unwrap();
    ws.send(Message::text("Path:turn.end\r\n\r\n")).await.unwrap();
    assert_eq!(body.next().await.unwrap().unwrap(), "second");
    assert!(body.next().await.is_none());
}

#[tokio::test]
async fn silent_service_times_out_and_closes_before_offline_audio() {
    let (edge, service) = mock("甲 & Tomo").await;
    let start = Instant::now();
    let response = synthesize(edge, offline()).await.unwrap();
    assert!(start.elapsed() >= FIRST_SOUND && start.elapsed() < FIRST_SOUND + Duration::from_secs(2));
    assert_eq!(response.headers()[PROVIDER], "system");
    assert_eq!(response.headers()[header::CONTENT_TYPE], "audio/wav");
    assert_eq!(to_bytes(response.into_body(), 100).await.unwrap(), "local");
    disconnected(service.await.unwrap()).await;
}

async fn disconnected(mut ws: WebSocketStream<TcpStream>) {
    assert!(matches!(
        timeout(Duration::from_secs(2), ws.next()).await.unwrap(),
        None | Some(Err(_) | Ok(Message::Close(_)))
    ));
}

#[tokio::test]
async fn dropping_http_body_cancels_speech() {
    let (edge, service) = mock("甲 & Tomo").await;
    let peer = tokio::spawn(async move {
        let mut ws = service.await.unwrap();
        ws.send(frame(b"first")).await.unwrap();
        ws
    });
    let response = synthesize(edge, offline()).await.unwrap();
    assert_eq!(response.headers()[PROVIDER], "edge");
    drop(response);
    disconnected(peer.await.unwrap()).await;
}

#[tokio::test]
async fn malformed_audio_falls_back_immediately() {
    let (edge, service) = mock("甲 & Tomo").await;
    let peer = tokio::spawn(async move {
        service.await.unwrap().send(Message::binary(vec![0, 255])).await.unwrap();
    });
    let response = timeout(Duration::from_secs(2), synthesize(edge, offline())).await.unwrap().unwrap();
    peer.await.unwrap();
    assert_eq!(response.headers()[PROVIDER], "system");
}

#[tokio::test]
async fn route_checks_authority_and_size_before_synthesis() {
    let tmp = tempfile::tempdir().unwrap();
    let pool = RepoPool::new(
        "local-token".into(),
        49390,
        "code".into(),
        "local-human".into(),
        UserSettings::default(),
        tmp.path().join("config/settings.json"),
    );
    let app = build_pool_router(pool);
    for (token, expected) in [("", StatusCode::UNAUTHORIZED), ("local-token", StatusCode::BAD_REQUEST)] {
        let req = axum::http::Request::post("/api/v1/voice/speech")
            .header("host", "127.0.0.1:49390")
            .header("x-ade-arbiter-token", token)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::json!({"text": "中".repeat(10_001)}).to_string()))
            .unwrap();
        assert_eq!(app.clone().oneshot(req).await.unwrap().status(), expected);
    }
}

#[tokio::test]
async fn long_text_resumes_at_the_next_character() {
    let text = format!("甲 & Tomo{}乙", "好".repeat(642));
    let (edge, service) = mock(&text).await;
    let peer = tokio::spawn(async move {
        let mut ws = service.await.unwrap();
        for part in ["one", "two"] {
            if part == "two" {
                let config = ws.next().await.unwrap().unwrap().into_text().unwrap();
                assert!(config.contains("Path:speech.config"));
                let xml = ws.next().await.unwrap().unwrap().into_text().unwrap();
                assert!(xml.contains(">乙</prosody>"));
            }
            ws.send(frame(part.as_bytes())).await.unwrap();
            ws.send(Message::text("Path:turn.end\r\n\r\n")).await.unwrap();
        }
    });
    let response = synthesize(edge, offline()).await.unwrap();
    let data = to_bytes(response.into_body(), 100).await.unwrap();
    peer.await.unwrap();
    assert_eq!(data, "onetwo");
}

#[tokio::test]
async fn no_audio_from_either_source_is_an_error() {
    let fail = || stream::once(async { Err(io::Error::other("private details")) }).boxed();
    let (status, message) = synthesize(fail(), fail()).await.unwrap_err();
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(!message.contains("private details"));
}

#[test]
fn reading_preferences_and_sentence_boundaries() {
    let settings: UserSettings = serde_json::from_str("{}").unwrap();
    assert!(!settings.auto_read);
    assert_eq!(settings.reading_voice, ReadingVoice::Default);
    let male = |text| prepare(request(text), false, ReadingVoice::Male).unwrap().voice;
    assert_eq!(male("Hello"), "en-US-GuyNeural");
    assert_eq!(male("你好"), "zh-CN-YunxiNeural");
    let words = clean("一。3.14 is pi. Next!\n\nA | B\n---|---\nPrivate. | Data", false);
    assert_eq!(sentences(&words), ["一。", "3.14 is pi.", "Next!"]);
    let long = "甲😊".repeat(101);
    let parts = sentences(&long);
    assert_eq!(parts.len(), 2);
    assert_eq!(parts.concat(), long);
}

#[tokio::test]
async fn free_call_preview_needs_no_key_and_decodes_edge_as_mono_pcm() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let settings = UserSettings {
        https_proxy: format!("http://{}", listener.local_addr().unwrap()),
        auto_system_proxy: false,
        ..UserSettings::default()
    };
    let tmp = tempfile::tempdir().unwrap();
    let pool = RepoPool::new(
        "local-token".into(),
        49390,
        "code".into(),
        "local-human".into(),
        settings,
        tmp.path().join("config/settings.json"),
    );
    let service = tokio::spawn(async move {
        let mut ws = accept_async(listener.accept().await.unwrap().0).await.unwrap();
        let _config = ws.next().await.unwrap().unwrap();
        let xml = ws.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(xml.contains("YunxiNeural"));
        // Three silent MPEG-2 Layer III frames, 48 kbps, 24 kHz, mono.
        let mut silence = [0; 144];
        silence[..4].copy_from_slice(&[0xff, 0xf3, 0x64, 0xc0]);
        let mp3 = silence.repeat(3);
        ws.send(frame(&mp3[..75])).await.unwrap();
        ws.send(frame(&mp3[75..])).await.unwrap();
        ws.send(Message::text("Path:turn.end\r\n\r\n")).await.unwrap();
    });
    let req = axum::http::Request::post("/api/v1/voice/test")
        .header("host", "127.0.0.1:49390")
        .header("x-ade-arbiter-token", "local-token")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"voice":"microsoft_male","chinese":true}"#))
        .unwrap();
    let resp = build_pool_router(pool).oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    service.await.unwrap();
    let wav = to_bytes(resp.into_body(), 4096).await.unwrap();
    assert_eq!(wav.len(), 44 + 3 * 576 * 2);
    assert!(wav[44..].iter().all(|&byte| byte == 0));
}
