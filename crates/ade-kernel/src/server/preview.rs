//! Shows web pages and videos of a result inside the app.
//!
//! Each preview has a port of its own on this computer, so for a browser it is another site than
//! the app: a page that a Bot made runs there as usual, and can reach neither the app nor other
//! programs on this computer. The port closes when nobody looks any more.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ade_proto::GitOpClass;
use ade_workspace::{git_stdout, run_safe_git};
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::Response;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::now_ms;
use super::skills::inside;

const IDLE_MS: u64 = 20 * 60 * 1000;
const MAX_OPEN: usize = 12;
/// Files of a project are read at once.
const MAX_BLOB: u64 = 64 * 1024 * 1024;
const CHUNK: usize = 256 * 1024;
/// What every page of a plugin finds under `/__tomo/`.
const TOMO_JS: &str = include_str!("../../plugin-host/tomo.js");
const TOMO_CSS: &str = include_str!("../../plugin-host/tomo.css");

/// Where the files of a preview come from.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Site {
    /// A version of a project, started at one of its files.
    Tree { repo: PathBuf, commit: String, start: String },
    /// Files that a task handed over, by name.
    Files { files: Vec<(String, PathBuf)>, start: String },
    /// A page of a plugin, started at one of its files.
    Plugin { root: PathBuf, start: String },
}

struct Open {
    port: u16,
    used: Arc<AtomicU64>,
    stop: tokio::sync::oneshot::Sender<()>,
}

static OPEN: Mutex<Option<HashMap<Site, Open>>> = Mutex::new(None);

#[derive(Clone)]
struct Shown {
    site: Arc<Site>,
    host: String,
    used: Arc<AtomicU64>,
}

enum Content {
    Bytes(Vec<u8>),
    File(PathBuf),
}

fn mime(name: &str) -> &'static str {
    let ending = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ending.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" | "webmanifest" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "txt" | "md" | "csv" | "xml" | "vtt" | "srt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// A path without `..` and without hidden files such as `.env`.
fn plain(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let fine = parts.iter().all(|p| !p.starts_with('.') && !p.contains(['\\', '\0', ':']));
    fine.then(|| parts.join("/"))
}

fn blob(repo: &Path, commit: &str, path: &str) -> Option<Vec<u8>> {
    let at = format!("{commit}:{path}");
    let size = git_stdout(repo, GitOpClass::ReadOnly, &["cat-file", "-s", &at]).ok()?;
    if size.trim().parse::<u64>().ok()? > MAX_BLOB {
        return None;
    }
    run_safe_git(repo, GitOpClass::ReadOnly, &["cat-file", "blob", &at]).ok().map(|out| out.stdout)
}

impl Site {
    fn find(&self, path: &str) -> Option<(String, Content)> {
        match self {
            Self::Tree { repo, commit, start } => {
                let folder = start.rsplit_once('/').map(|(folder, _)| folder);
                // `/style.css` means the root of the site, which is often the folder of the page.
                let wanted = [Some(path.to_string()), folder.map(|f| format!("{f}/{path}"))];
                wanted.into_iter().flatten().find_map(|path| {
                    let index = format!("{}/index.html", path.trim_end_matches('/'));
                    [path, index.trim_start_matches('/').to_string()]
                        .into_iter()
                        .filter(|p| !p.is_empty())
                        .find_map(|p| blob(repo, commit, &p).map(|bytes| (p, Content::Bytes(bytes))))
                })
            }
            Self::Files { files, .. } => {
                let (name, path) = files.iter().find(|(name, _)| name == path)?;
                Some((name.clone(), Content::File(path.clone())))
            }
            Self::Plugin { root, .. } => match path {
                "__tomo/tomo.js" => Some((path.to_string(), Content::Bytes(TOMO_JS.into()))),
                "__tomo/tomo.css" => Some((path.to_string(), Content::Bytes(TOMO_CSS.into()))),
                _ => inside(root, path).filter(|p| p.is_file()).map(|p| (path.to_string(), Content::File(p))),
            },
        }
    }

    fn start(&self) -> &str {
        match self {
            Self::Tree { start, .. } | Self::Files { start, .. } | Self::Plugin { start, .. } => start,
        }
    }

    fn policy(&self) -> &'static str {
        match self {
            // Like any page on the web, but it may not knock at other programs on this computer.
            Self::Tree { .. } | Self::Files { .. } => "default-src 'self' https: data: blob: 'unsafe-inline' 'unsafe-eval'; form-action 'self'",
            // It works with what it has. What it learns from Tomo stays here.
            Self::Plugin { .. } => "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; \
                img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' data: blob:; connect-src 'self'; \
                worker-src 'self' blob:; frame-src 'none'; form-action 'none'; base-uri 'none'",
        }
    }
}

/// Whether a page only works after a build, as those of Vite do.
pub(super) fn needs_build(html: &str) -> bool {
    let html = html.to_ascii_lowercase();
    html.split("<script").skip(1).any(|tag| {
        let tag = tag.split('>').next().unwrap_or_default();
        let src = tag.split("src=").nth(1).unwrap_or_default().trim_start_matches(['"', '\'']);
        let src = src.split(['"', '\'', ' ', '?']).next().unwrap_or_default();
        [".ts", ".tsx", ".jsx", ".vue", ".svelte"].iter().any(|e| src.ends_with(e))
    })
}

/// `bytes=a-b` as the first and the last byte.
fn range(headers: &HeaderMap, size: u64) -> Option<(u64, u64)> {
    let raw = headers.get(header::RANGE)?.to_str().ok()?.strip_prefix("bytes=")?;
    let (from, to) = raw.split_once('-')?;
    let last = size.checked_sub(1)?;
    match (from.trim().parse::<u64>(), to.trim().parse::<u64>()) {
        (Ok(from), to) if from <= last => Some((from, to.unwrap_or(last).min(last))),
        // The last bytes.
        (Err(_), Ok(count)) if count > 0 => Some((size.saturating_sub(count), last)),
        _ => None,
    }
}

async fn stream(path: &Path, from: u64, count: u64) -> std::io::Result<Body> {
    let mut file = tokio::fs::File::open(path).await?;
    file.seek(std::io::SeekFrom::Start(from)).await?;
    let parts = futures_util::stream::try_unfold((file, count), |(mut file, left)| async move {
        if left == 0 {
            return Ok::<_, std::io::Error>(None);
        }
        let mut part = vec![0; CHUNK.min(usize::try_from(left).unwrap_or(CHUNK))];
        let read = file.read(&mut part).await?;
        part.truncate(read);
        Ok((read > 0).then(|| (Bytes::from(part), (file, left - read as u64))))
    });
    Ok(Body::from_stream(parts))
}

fn plainly(status: StatusCode) -> Response {
    let mut answer = Response::new(Body::from(status.canonical_reason().unwrap_or_default()));
    *answer.status_mut() = status;
    answer
}

async fn serve(State(shown): State<Shown>, req: Request) -> Response {
    shown.used.store(now_ms(), Ordering::Relaxed);
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or_default();
    // Another name for this address would be a page from elsewhere that wants to read along.
    if host != shown.host {
        return plainly(StatusCode::FORBIDDEN);
    }
    if !matches!(*req.method(), Method::GET | Method::HEAD) {
        return plainly(StatusCode::METHOD_NOT_ALLOWED);
    }
    let path = crate::multi_repo::percent_decode(req.uri().path()).ok().and_then(|p| plain(&p));
    let Some(path) = path else { return plainly(StatusCode::NOT_FOUND) };
    let site = shown.site.clone();
    let found = tokio::task::spawn_blocking(move || site.find(&path)).await.ok().flatten();
    let Some((name, content)) = found else { return plainly(StatusCode::NOT_FOUND) };
    let size = match &content {
        Content::Bytes(bytes) => bytes.len() as u64,
        Content::File(path) => match tokio::fs::metadata(path).await {
            Ok(meta) => meta.len(),
            Err(_) => return plainly(StatusCode::NOT_FOUND),
        },
    };
    let part = range(req.headers(), size);
    let (from, to) = part.unwrap_or((0, size.saturating_sub(1)));
    let count = if size == 0 { 0 } else { to - from + 1 };
    let body = match content {
        _ if *req.method() == Method::HEAD => Body::empty(),
        Content::Bytes(bytes) => Body::from(bytes[from as usize..(from + count) as usize].to_vec()),
        Content::File(path) => match stream(&path, from, count).await {
            Ok(body) => body,
            Err(_) => return plainly(StatusCode::NOT_FOUND),
        },
    };
    let mut answer = Response::builder()
        .status(if part.is_some() { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK })
        .header(header::CONTENT_TYPE, mime(&name))
        .header(header::CONTENT_LENGTH, count)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::REFERRER_POLICY, "no-referrer")
        .header("permissions-policy", "microphone=(), camera=()")
        .header(header::X_DNS_PREFETCH_CONTROL, "off")
        .header(header::CONTENT_SECURITY_POLICY, shown.site.policy());
    if part.is_some() {
        answer = answer.header(header::CONTENT_RANGE, format!("bytes {from}-{to}/{size}"));
    }
    answer.body(body).unwrap_or_else(|_| plainly(StatusCode::INTERNAL_SERVER_ERROR))
}

fn address(port: u16, start: &str) -> String {
    let path: Vec<String> = start
        .split('/')
        .map(|part| {
            let fine = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
            part.bytes().map(|b| if fine(b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
        })
        .collect();
    format!("http://127.0.0.1:{port}/{}", path.join("/"))
}

/// Closes the pages of a plugin.
pub(super) fn close_plugin(dir: &Path) {
    let mut all = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let theirs = |site: &Site| matches!(site, Site::Plugin { root, .. } if root == dir);
    for (_, open) in all.iter_mut().flat_map(|all| all.extract_if(|site, _| theirs(site))) {
        let _ = open.stop.send(());
    }
}

/// Opens a site and returns the address of its first page.
pub(super) async fn open(site: Site) -> Result<String, String> {
    let start = site.start().to_string();
    {
        let mut all = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        let all = all.get_or_insert_with(HashMap::new);
        all.retain(|_, open| !open.stop.is_closed());
        if let Some(open) = all.get(&site) {
            open.used.store(now_ms(), Ordering::Relaxed);
            return Ok(address(open.port, &start));
        }
        if all.len() >= MAX_OPEN {
            let oldest = all.iter().min_by_key(|(_, o)| o.used.load(Ordering::Relaxed)).map(|(s, _)| s.clone());
            if let Some(open) = oldest.and_then(|s| all.remove(&s)) {
                let _ = open.stop.send(());
            }
        }
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let used = Arc::new(AtomicU64::new(now_ms()));
    let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
    let shown = Shown { site: Arc::new(site.clone()), host: format!("127.0.0.1:{port}"), used: used.clone() };
    let app = axum::Router::new().fallback(serve).with_state(shown);
    let last = used.clone();
    tokio::spawn(async move {
        let over = async move {
            loop {
                tokio::select! {
                    _ = &mut stopped => return,
                    () = tokio::time::sleep(Duration::from_secs(60)) => {
                        if last.load(Ordering::Relaxed) + IDLE_MS < now_ms() {
                            return;
                        }
                    }
                }
            }
        };
        tokio::select! {
            _ = axum::serve(listener, app) => {}
            () = over => {}
        }
    });
    let mut all = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    all.get_or_insert_with(HashMap::new).insert(site, Open { port, used, stop });
    Ok(address(port, &start))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_that_need_a_build_are_known() {
        assert!(needs_build(r#"<script type="module" src="/src/main.tsx"></script>"#));
        assert!(needs_build("<SCRIPT src='app.ts'></SCRIPT>"));
        assert!(!needs_build(r#"<script src="app.js"></script><p>main.tsx</p>"#));
        assert!(!needs_build("<script>let a = 1</script>"));
    }

    #[test]
    fn parts_of_a_file_are_found() {
        let of = |raw: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::RANGE, raw.parse().unwrap());
            range(&headers, 100)
        };
        assert_eq!(of("bytes=0-1"), Some((0, 1)));
        assert_eq!(of("bytes=90-"), Some((90, 99)));
        assert_eq!(of("bytes=50-900"), Some((50, 99)));
        assert_eq!(of("bytes=-10"), Some((90, 99)));
        assert_eq!(of("bytes=100-"), None);
        assert_eq!(range(&HeaderMap::new(), 100), None);
    }

    #[tokio::test]
    async fn a_page_gets_its_files_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("p");
        std::fs::create_dir_all(repo.join("web/img")).unwrap();
        for (name, text) in [
            ("web/index.html", "<h1>page</h1>"), ("web/style.css", "h1{}"), ("web/img/中.txt", "0123456789"),
            (".env", "SECRET"), ("other.js", "1"),
        ] {
            std::fs::write(repo.join(name), text).unwrap();
        }
        let git = |args: &[&str]| run_safe_git(&repo, GitOpClass::WorktreeLocal, args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["add", "-A", "-f"]);
        git(&["-c", "user.name=T", "-c", "user.email=t@local", "commit", "-qm", "init"]);
        let site = Site::Tree { repo: repo.clone(), commit: "HEAD".into(), start: "web/index.html".into() };
        let url = open(site.clone()).await.unwrap();
        assert_eq!(open(site).await.unwrap(), url, "the same page keeps its port");
        let root = url.strip_suffix("/web/index.html").unwrap();
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let get = async |path: &str| {
            let answer = http.get(format!("{root}{path}")).send().await.unwrap();
            if answer.status().is_success() {
                assert_eq!(answer.headers()["permissions-policy"], "microphone=(), camera=()");
            }
            (answer.status().as_u16(), answer.text().await.unwrap())
        };
        assert_eq!(get("/web/index.html").await, (200, "<h1>page</h1>".into()));
        assert_eq!(get("/style.css").await, (200, "h1{}".into()), "the folder of the page is its root too");
        assert_eq!(get("/web/").await.0, 200);
        assert_eq!(get("/.env").await.0, 404);
        assert_eq!(get("/web/%2e%2e/.env").await.0, 404);
        assert_eq!(get("/nothing").await.0, 404);
        let part = http.get(format!("{root}/web/img/%E4%B8%AD.txt")).header("range", "bytes=2-4").send().await.unwrap();
        assert_eq!(part.status(), 206);
        assert_eq!(part.headers()["content-range"], "bytes 2-4/10");
        assert_eq!(part.text().await.unwrap(), "234");
        let other = http.get(&url).header("host", "evil.example").send().await.unwrap();
        assert_eq!(other.status(), 403);

        let film = repo.join("web/img/中.txt");
        let files = Site::Files { files: vec![("a b.mp4".into(), film)], start: "a b.mp4".into() };
        let url = open(files).await.unwrap();
        let part = http.get(&url).header("range", "bytes=8-").send().await.unwrap();
        assert_eq!((part.status().as_u16(), part.headers()["content-type"].to_str().unwrap()), (206, "video/mp4"));
        assert_eq!(part.text().await.unwrap(), "89");
    }
}
