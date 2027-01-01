//! Sets up a link by scanning a QR code. Feishu creates an app for the Bot that way, WeChat a
//! chat with the Bot. Both are done by the user on the phone; the kernel waits for the result.

use base64::Engine as _;
use serde_json::{json, Value};

use super::*;

const FEISHU_PATH: &str = "/oauth/v1/app/registration";
/// What the Bot's own app may do: private messages with its owner, and groups when it is mentioned.
const FEISHU_SCOPES: [&str; 6] = [
    "im:message:send_as_bot",
    "im:message.p2p_msg:readonly",
    "im:message.group_at_msg:readonly",
    "im:message:readonly",
    "im:message.reactions:write_only",
    "im:resource",
];
const WEIXIN_LASTS: Duration = Duration::from_secs(480);
const WEIXIN_NEW_CODES: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    Waiting,
    /// Scanned, but not confirmed yet.
    Scanned,
    /// WeChat shows a number on the phone that has to be typed in.
    NeedsCode,
    WrongCode,
    Connected,
    Expired,
    Denied,
    /// This WeChat account talks to another Bot already.
    AlreadyLinked,
    /// The account belongs to Lark, the international service.
    LarkAccount,
    Failed,
}

impl Step {
    fn is_over(self) -> bool {
        !matches!(self, Self::Waiting | Self::Scanned | Self::NeedsCode | Self::WrongCode)
    }
}

pub(super) struct Login {
    id: String,
    step: Step,
    url: String,
    expires_at_ms: u64,
    code: Option<String>,
    task: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Debug, Serialize)]
pub(crate) struct LoginView {
    id: String,
    step: Step,
    /// The code as a picture, and the same address to open on this computer.
    qr: String,
    url: String,
    expires_at_ms: u64,
}

impl Login {
    fn view(&self) -> LoginView {
        LoginView {
            id: self.id.clone(),
            step: self.step,
            qr: qr_picture(&self.url),
            url: self.url.clone(),
            expires_at_ms: self.expires_at_ms,
        }
    }
}

pub(in crate::server::main_chat) fn qr_picture(url: &str) -> String {
    let Ok(code) = qrcode::QrCode::with_error_correction_level(url, qrcode::EcLevel::L) else {
        return String::new();
    };
    let svg = code.render::<qrcode::render::svg::Color>().min_dimensions(220, 220).build();
    let raw = base64::engine::general_purpose::STANDARD.encode(svg);
    format!("data:image/svg+xml;base64,{raw}")
}

struct Attempt {
    pool: RepoPool,
    /// Key of the login: the link it will create.
    key: String,
    id: String,
    bot: BotProfile,
    http: reqwest::Client,
    endpoints: Endpoints,
}

impl Attempt {
    /// `None` when the login was cancelled or replaced.
    fn change<T>(&self, change: impl FnOnce(&mut Login) -> T) -> Option<T> {
        let mut logins = lock(&self.pool.main_chats.im.logins);
        logins.get_mut(&self.key).filter(|l| l.id == self.id).map(change)
    }

    fn step(&self, step: Step) {
        self.change(|l| l.step = step);
    }

    fn finish(&self, owner: String, account: Account) {
        if self.change(|_| ()).is_none() {
            return;
        }
        let im = &self.pool.main_chats.im;
        let all_reports = im.link(&self.key).is_some_and(|l| l.all_reports);
        im.add_link(Link {
            bot_id: self.bot.id.clone(),
            buttons: matches!(account, Account::Feishu { .. }),
            account,
            owner,
            linked_at_ms: now_ms(),
            all_reports,
            cursor: String::new(),
            context_token: String::new(),
            sent: VecDeque::new(),
        });
        self.step(Step::Connected);
        self.pool.main_chats.changed();
    }

    async fn feishu(self, device: String, mut every: u64, until: Instant) {
        loop {
            tokio::time::sleep(Duration::from_secs(every)).await;
            if Instant::now() >= until {
                return self.step(Step::Expired);
            }
            let form = [("action", "poll"), ("device_code", device.as_str())];
            let Ok(answer) = feishu_registration(&self.http, &self.endpoints, &form).await else {
                continue;
            };
            let user = &answer["user_info"];
            if user["tenant_brand"].as_str() == Some("lark") {
                return self.step(Step::LarkAccount);
            }
            if let (Some(app_id), Some(app_secret)) =
                (answer["client_id"].as_str(), answer["client_secret"].as_str())
            {
                // Without knowing the owner anybody could command the Bot.
                let Some(owner) = user["open_id"].as_str().filter(|o| !o.is_empty()) else {
                    return self.step(Step::Failed);
                };
                let account = Account::Feishu {
                    app_id: app_id.to_string(),
                    app_secret: app_secret.to_string(),
                };
                self.finish(owner.to_string(), account);
                let words = Words::pick(&*self.pool.settings.read().await, "");
                let im = &self.pool.main_chats.im;
                im.post(MessengerKind::Feishu, &self.bot.id, Letter { text: words.greeting(&self.bot.name), ..Letter::default() });
                return;
            }
            match answer["error"].as_str() {
                None | Some("authorization_pending") => {}
                Some("slow_down") => every += 5,
                Some("access_denied") => return self.step(Step::Denied),
                Some("expired_token") => return self.step(Step::Expired),
                Some(other) => {
                    tracing::warn!(error = other, "Feishu did not create the app");
                    return self.step(Step::Failed);
                }
            }
        }
    }

    async fn weixin(self, mut code: String) {
        let mut base = self.endpoints.weixin.clone();
        let until = Instant::now() + WEIXIN_LASTS;
        let mut renewed = 0;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let Some(typed) = self.change(|l| l.code.clone()) else { return };
            if Instant::now() >= until {
                return self.step(Step::Expired);
            }
            let mut query = vec![("qrcode", code.as_str())];
            if let Some(typed) = typed.as_deref() {
                query.push(("verify_code", typed));
            }
            let request = self
                .http
                .get(format!("{base}/ilink/bot/get_qrcode_status"))
                .query(&query)
                .timeout(Duration::from_secs(40));
            let answer: Value = match request.send().await {
                Ok(response) => response.json().await.unwrap_or(Value::Null),
                // The request waits for a scan and may run out of time.
                Err(_) => continue,
            };
            let status = answer["status"].as_str().unwrap_or("wait");
            match status {
                "wait" => {}
                "scaned" => {
                    self.change(|l| {
                        l.code = None;
                        l.step = Step::Scanned;
                    });
                }
                "scaned_but_redirect" => {
                    let host = answer["redirect_host"].as_str().unwrap_or_default();
                    let next = format!("https://{host}");
                    if weixin::is_weixin(&next) {
                        base = next;
                    }
                }
                "confirmed" => {
                    let field = |key: &str| {
                        answer[key].as_str().filter(|v| !v.is_empty()).map(str::to_string)
                    };
                    let (Some(token), Some(owner)) = (field("bot_token"), field("ilink_user_id")) else {
                        return self.step(Step::Failed);
                    };
                    let home = field("baseurl").filter(|url| weixin::is_weixin(url));
                    let account = Account::Weixin {
                        account_id: field("ilink_bot_id").unwrap_or_default(),
                        token,
                        base_url: home.unwrap_or(self.endpoints.weixin.clone()),
                    };
                    return self.finish(owner, account);
                }
                "binded_redirect" => return self.step(Step::AlreadyLinked),
                "expired" | "verify_code_blocked" => {
                    renewed += 1;
                    if renewed > WEIXIN_NEW_CODES {
                        return self.step(Step::Expired);
                    }
                    let Ok((next, url)) = weixin_code(&self.pool, &self.http, &base, &self.key).await else {
                        return self.step(Step::Expired);
                    };
                    code = next;
                    self.change(|l| {
                        (l.url, l.code, l.step) = (url, None, Step::Waiting);
                    });
                }
                s if s.contains("need_verifycode") => {
                    self.change(|l| {
                        if typed.is_some() {
                            l.step = Step::WrongCode;
                            // Another number may have been typed while this one was checked.
                            if l.code == typed {
                                l.code = None;
                            }
                        } else if l.step != Step::WrongCode {
                            l.step = Step::NeedsCode;
                        }
                    });
                }
                other => tracing::warn!(status = other, "WeChat answered with an unknown status"),
            }
        }
    }
}

async fn feishu_registration(
    http: &reqwest::Client,
    endpoints: &Endpoints,
    form: &[(&str, &str)],
) -> Result<Value, String> {
    let url = format!("{}{FEISHU_PATH}", endpoints.feishu_accounts);
    // "Not yet" comes with status 400, so the status says nothing.
    let sent = http.post(url).form(form).send().await;
    sent.map_err(|e| e.without_url().to_string())?.json().await.map_err(|e| e.without_url().to_string())
}

/// `raw` as a gzip file without compression, which every reader accepts.
fn gzip(raw: &[u8]) -> Vec<u8> {
    let mut crc = !0u32;
    for byte in raw {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
    let mut blocks = raw.chunks(0xffff).peekable();
    while let Some(block) = blocks.next() {
        let len = block.len() as u16;
        out.push(u8::from(blocks.peek().is_none()));
        out.extend(len.to_le_bytes());
        out.extend((!len).to_le_bytes());
        out.extend(block);
    }
    out.extend((!crc).to_le_bytes());
    out.extend((raw.len() as u32).to_le_bytes());
    out
}

/// Adds name and rights of the app, in the form that the official SDK uses.
fn feishu_page(raw: &str, bot: &BotProfile) -> Option<String> {
    let mut url = reqwest::Url::parse(raw).ok()?;
    let addons = json!({
        "preset": false,
        "scopes": { "tenant": FEISHU_SCOPES },
        "events": { "items": { "tenant": ["im.message.receive_v1"] } },
        "callbacks": { "items": ["card.action.trigger"] },
    });
    let addons = gzip(addons.to_string().as_bytes());
    url.query_pairs_mut()
        .append_pair("from", "sdk")
        .append_pair("source", "node-sdk/tomo")
        .append_pair("tp", "sdk")
        .append_pair("name", &bot.name)
        .append_pair("addons", &base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(addons))
        .append_pair("createOnly", "true");
    Some(url.into())
}

/// Asks WeChat for a new code. Returns its ID and the address to scan.
async fn weixin_code(
    pool: &RepoPool,
    http: &reqwest::Client,
    base: &str,
    key: &str,
) -> Result<(String, String), String> {
    // WeChat compares these to notice an account that is linked here already.
    let others: Vec<String> = {
        let book = lock(&pool.main_chats.im.book);
        let links = book.links.iter().filter(|(id, _)| *id != key);
        links
            .filter_map(|(_, l)| match &l.account {
                Account::Weixin { token, .. } => Some(token.clone()),
                Account::Feishu { .. } => None,
            })
            .collect()
    };
    let sent = http
        .post(format!("{base}/ilink/bot/get_bot_qrcode?bot_type=3"))
        .json(&json!({ "local_token_list": others }))
        .send()
        .await;
    let answer: Value = sent
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.without_url().to_string())?
        .json()
        .await
        .map_err(|e| e.without_url().to_string())?;
    let field = |key: &str| answer[key].as_str().unwrap_or_default().to_string();
    let (code, url) = (field("qrcode"), field("qrcode_img_content"));
    if code.is_empty() || url.is_empty() {
        return Err("WeChat gave no code".to_string());
    }
    Ok((code, url))
}

fn key_of(kind: &str, bot_id: &str) -> Result<(MessengerKind, String), HttpError> {
    let kind = parse_kind(kind)?;
    Ok((kind, link_id(kind, bot_id)))
}

fn view_of(pool: &RepoPool, key: &str) -> Result<Json<LoginView>, HttpError> {
    let logins = lock(&pool.main_chats.im.logins);
    let login = logins.get(key).ok_or((StatusCode::NOT_FOUND, "no login is running".to_string()))?;
    Ok(Json(login.view()))
}

pub(crate) async fn start_login(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path((kind, bot_id)): Path<(String, String)>,
) -> Result<Json<LoginView>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let (kind, key) = key_of(&kind, &bot_id)?;
    let bot = pool.settings.read().await.bots.iter().find(|b| b.id == bot_id).cloned();
    let bot = bot.ok_or((StatusCode::NOT_FOUND, "unknown Bot".to_string()))?;
    let unreachable = |e: String| {
        tracing::warn!(error = %e, "a messenger login did not start");
        (StatusCode::BAD_GATEWAY, "the messenger cannot be reached".to_string())
    };
    let http = http_client().map_err(internal)?;
    let endpoints = lock(&pool.main_chats.im.endpoints).clone();
    let id = generate_csp_nonce();
    let attempt = Attempt {
        pool: pool.clone(),
        key: key.clone(),
        id: id.clone(),
        bot,
        http,
        endpoints,
    };
    let (url, lasts, code, every) = match kind {
        MessengerKind::Feishu => {
            let form = [
                ("action", "begin"),
                ("archetype", "PersonalAgent"),
                ("auth_method", "client_secret"),
                ("request_user_info", "open_id tenant_brand"),
            ];
            let answer = feishu_registration(&attempt.http, &attempt.endpoints, &form).await.map_err(unreachable)?;
            let device = answer["device_code"].as_str().unwrap_or_default().to_string();
            let page = answer["verification_uri_complete"].as_str().unwrap_or_default();
            let page = feishu_page(page, &attempt.bot).filter(|_| !device.is_empty());
            let page = page.ok_or_else(|| unreachable("Feishu gave no code".to_string()))?;
            let lasts = Duration::from_secs(answer["expires_in"].as_u64().unwrap_or(600));
            (page, lasts, device, answer["interval"].as_u64().unwrap_or(5).max(1))
        }
        MessengerKind::Weixin => {
            let base = attempt.endpoints.weixin.clone();
            let (code, url) = weixin_code(&pool, &attempt.http, &base, &key).await.map_err(unreachable)?;
            (url, WEIXIN_LASTS, code, 1)
        }
    };
    let login = Login {
        id,
        step: Step::Waiting,
        url,
        expires_at_ms: now_ms() + lasts.as_millis() as u64,
        code: None,
        task: None,
    };
    {
        let mut logins = lock(&pool.main_chats.im.logins);
        stop(logins.insert(key.clone(), login));
        let task = match kind {
            MessengerKind::Feishu => tokio::spawn(attempt.feishu(code, every, Instant::now() + lasts)),
            MessengerKind::Weixin => tokio::spawn(attempt.weixin(code)),
        };
        if let Some(login) = logins.get_mut(&key) {
            login.task = Some(task);
        }
    }
    view_of(&pool, &key)
}

fn stop(login: Option<Login>) {
    if let Some(login) = login.filter(|l| !l.step.is_over()) {
        login.task.inspect(tokio::task::JoinHandle::abort);
    }
}

pub(crate) async fn login_state(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path((kind, bot_id)): Path<(String, String)>,
) -> Result<Json<LoginView>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    view_of(&pool, &key_of(&kind, &bot_id)?.1)
}

#[derive(Deserialize)]
pub(crate) struct CodeRequest {
    code: String,
}

/// Takes the number that WeChat shows on the phone.
pub(crate) async fn send_code(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path((kind, bot_id)): Path<(String, String)>,
    Json(req): Json<CodeRequest>,
) -> Result<Json<LoginView>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let code = req.code.trim().to_string();
    if code.is_empty() || code.len() > 16 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err((StatusCode::BAD_REQUEST, "the code consists of digits".to_string()));
    }
    let key = key_of(&kind, &bot_id)?.1;
    if let Some(login) = lock(&pool.main_chats.im.logins).get_mut(&key) {
        login.code = Some(code);
    }
    view_of(&pool, &key)
}

pub(crate) async fn cancel_login(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path((kind, bot_id)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let key = key_of(&kind, &bot_id)?.1;
    stop(lock(&pool.main_chats.im.logins).remove(&key));
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rights_of_the_app_are_a_valid_gzip_file() {
        // `printf hello | gzip` ends with the same checksum and size.
        let raw = gzip(b"hello");
        assert_eq!(raw[raw.len() - 8..], [0x86, 0xa6, 0x10, 0x36, 5, 0, 0, 0]);
        assert_eq!(raw[10..20], [1, 5, 0, 0xfa, 0xff, b'h', b'e', b'l', b'l', b'o']);
    }

    #[test]
    fn a_code_is_drawn_here_and_not_by_a_website() {
        let picture = qr_picture(&"https://open.feishu.cn/page/launcher?x=".repeat(12));
        assert!(picture.starts_with("data:image/svg+xml;base64,"));
    }
}
