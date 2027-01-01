//! Shows the page of the phone in a browser on this computer, for work on it:
//! `cargo run --example browser -- <folder for its data> <port>`

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::Value;
use tomo_phone_lib::link::Link;
use tomo_phone_lib::page::{grant, Wish};

async fn tomo(State(link): State<Arc<Link>>, Json(wish): Json<Wish>) -> Result<Json<Value>, (StatusCode, String)> {
    grant(&link, wish).await.map(Json).map_err(|e| (StatusCode::BAD_GATEWAY, e))
}

async fn page(path: Option<Path<String>>) -> impl IntoResponse {
    let name = path.map_or_else(|| "phone.html".to_string(), |Path(p)| p);
    let kind = match name.rsplit('.').next() {
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("html") => "text/html; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    };
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../dist").join(&name);
    match std::fs::read(file) {
        Ok(raw) if !name.contains("..") => ([(header::CONTENT_TYPE, kind)], raw).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().expect("a folder"));
    let port: u16 = args.next().and_then(|p| p.parse().ok()).expect("a port");
    std::fs::create_dir_all(&dir).expect("the folder");
    let link = Link::open(&dir, true);
    link.call_me("Browser");
    tokio::spawn(link.clone().run(|_, _| ()));
    let app = Router::new().route("/", get(page)).route("/{*path}", get(page)).route("/tomo", post(tomo)).with_state(link);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.expect("the port");
    axum::serve(listener, app).await.expect("the server");
}
