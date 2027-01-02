use super::*;
use axum::{body::Body, http::Request, routing::get, Router};
use reqwest::{header, Client};
use tower::ServiceExt;

#[tokio::test]
async fn resumes_on_mirror_and_restarts_if_range_ignored() {
    let app = Router::new()
        .route("/down", get(|| async { StatusCode::BAD_GATEWAY }))
        .route(
            "/resume",
            get(|h: HeaderMap| async move {
                assert_eq!(h[header::RANGE], "bytes=3-");
                (
                    StatusCode::PARTIAL_CONTENT,
                    [(header::CONTENT_RANGE, "bytes 3-5/6")],
                    "def",
                )
            }),
        )
        .route("/bad", get(|| async { "broken" }))
        .route("/full", get(|| async { "abcdef" }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let tmp = tempfile::tempdir().unwrap();
    let part = tmp.path().join("model.part");
    let client = Client::builder().no_proxy().build().unwrap();
    let hash = hex::encode(Sha256::digest(b"abcdef"));
    for route in ["resume", "full"] {
        fs::write(&part, "abc").unwrap();
        let urls = [&*format!("{url}/down"), &*format!("{url}/{route}")];
        download::retrieve(&client, &urls, &part, 6, &hash).await.unwrap();
        assert_eq!(fs::read(&part).unwrap(), b"abcdef");
    }
    fs::write(&part, "abc").unwrap();
    assert!(download::retrieve(&client, &[&format!("{url}/bad")], &part, 6, &hash)
        .await
        .is_err());
    assert!(!part.exists());
}

fn pool(tmp: &Path) -> RepoPool {
    RepoPool::new(
        "local-token".into(),
        49390,
        "code".into(),
        "human".into(),
        Default::default(),
        tmp.join("config/settings.json"),
    )
}

async fn request(pool: &RepoPool, method: Method, route: &str, token: &str, body: Vec<u8>) -> axum::response::Response {
    let req = Request::builder()
        .method(method)
        .uri(format!("/api/v1/voice/{route}"))
        .header("host", "127.0.0.1:49390")
        .header("x-ade-arbiter-token", token)
        .body(Body::from(body))
        .unwrap();
    crate::multi_repo::build_pool_router(pool.clone())
        .oneshot(req)
        .await
        .unwrap()
}

#[tokio::test]
async fn model_control_requires_authority_and_cancel_preserves_partial() {
    let tmp = tempfile::tempdir().unwrap();
    let pool = pool(tmp.path());
    for method in [Method::GET, Method::POST, Method::DELETE] {
        assert_eq!(
            request(&pool, method, "model", "", vec![]).await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let local = &pool.recognition;
    assert!(local.for_call(CallRecognition::Auto).is_none());
    assert!(local.for_call(CallRecognition::Local).is_some());
    let cancel = Arc::new(Notify::new());
    local.transfer.lock().await.cancel = Some(cancel.clone());
    let part = local.dir.with_extension("part");
    fs::write(&part, "abc").unwrap();
    let response = request(&pool, Method::DELETE, "model", "local-token", vec![]).await;
    assert_eq!(response.status(), StatusCode::OK);
    tokio::time::timeout(std::time::Duration::from_secs(1), cancel.notified())
        .await
        .unwrap();
    assert_eq!(fs::read(&part).unwrap(), b"abc");
    fs::create_dir(&local.dir).unwrap();
    assert!(local.for_call(CallRecognition::Auto).is_some());
    assert!(local.for_call(CallRecognition::Cloud).is_none());
    assert!(!verified(&local.dir));
}

#[tokio::test]
async fn standalone_needs_no_key_and_rejects_bad_wav_or_unverified_model() {
    let tmp = tempfile::tempdir().unwrap();
    let pool = pool(tmp.path());
    let wav = b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data\x02\0\0\0\x01\0";
    for (token, data, status) in [
        ("", wav.to_vec(), StatusCode::UNAUTHORIZED),
        ("local-token", vec![], StatusCode::BAD_REQUEST),
        ("local-token", wav.to_vec(), StatusCode::SERVICE_UNAVAILABLE),
    ] {
        assert_eq!(
            request(&pool, Method::POST, "transcribe", token, data).await.status(),
            status
        );
    }
}
