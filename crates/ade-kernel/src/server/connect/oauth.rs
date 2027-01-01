//! Signing in to an MCP server as its specification asks for: OAuth 2.1 with PKCE. The server names
//! who signs people in (RFC 9728), that service says how (RFC 8414) and takes Tomo as a new client
//! by itself (RFC 7591), so nobody has to set up an app first.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::now_ms;

const MAX_BODY: usize = 1024 * 1024;
const PROTOCOL: &str = "2025-06-18";

/// Why a service cannot be connected. The page has words for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Problem {
    /// No answer, or none of an MCP server.
    Unreachable,
    /// It takes only clients that were registered by hand.
    NoRegistration,
    /// Its answers do not fit together, so the sign-in could go to somebody else.
    Untrusted,
    /// The user said no.
    Denied,
    /// Nobody finished it.
    Expired,
    /// The service refused the sign-in or the key.
    Refused,
    /// The mailbox refused the code.
    MailRefused,
    /// The mail server did not take this mail. Nobody got it.
    MailRejected,
    /// The line broke at the end, so the mail may have left.
    MailUnsure,
}

/// Who signs people in, and where.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Issuer {
    pub(super) issuer: String,
    authorize: String,
    token: String,
    #[serde(default)]
    register: Option<String>,
    #[serde(default)]
    revoke: Option<String>,
    /// What the sign-in is for (RFC 8707).
    resource: String,
    #[serde(default)]
    scope: Option<String>,
    /// How a client may prove itself.
    #[serde(default)]
    methods: Vec<String>,
}

/// Tomo as the service knows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Client {
    id: String,
    #[serde(default)]
    secret: Option<String>,
    #[serde(default)]
    method: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Token {
    pub(super) access: String,
    #[serde(default)]
    pub(super) refresh: Option<String>,
    #[serde(default)]
    pub(super) until_ms: Option<u64>,
}

pub(super) enum Need {
    Nothing,
    SignIn(Box<Issuer>),
}

/// A sign-in that the user does in the browser now.
pub(super) struct Attempt {
    pub(super) page: String,
    pub(super) state: String,
    verifier: String,
    redirect: String,
}

fn url(raw: &str) -> Option<reqwest::Url> {
    reqwest::Url::parse(raw.trim()).ok()
}

fn is_local(url: &reqwest::Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// Encrypted, or on this computer.
pub(super) fn is_safe(raw: &str) -> bool {
    url(raw).is_some_and(|u| u.username().is_empty() && (u.scheme() == "https" || (u.scheme() == "http" && is_local(&u))))
}

/// A service on the web must not send the sign-in into the network of the user.
fn stays_outside(server: &str, endpoint: &str) -> bool {
    let (Some(server), Some(endpoint)) = (url(server), url(endpoint)) else { return false };
    let inside = |u: &reqwest::Url| {
        let host = u.host_str().unwrap_or_default().trim_matches(['[', ']']).to_string();
        is_local(u)
            || host.ends_with(".localhost")
            || host.ends_with(".local")
            || match host.parse::<std::net::IpAddr>() {
                Ok(std::net::IpAddr::V4(ip)) => ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified(),
                Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unspecified() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80,
                Err(_) => false,
            }
    };
    inside(&server) || !inside(&endpoint)
}

async fn read(mut answer: reqwest::Response) -> Option<Value> {
    let mut raw = Vec::new();
    while let Ok(Some(part)) = answer.chunk().await {
        raw.extend_from_slice(&part);
        if raw.len() > MAX_BODY {
            return None;
        }
    }
    serde_json::from_slice(&raw).ok()
}

async fn get(http: &reqwest::Client, at: &str) -> Option<Value> {
    let answer = http.get(at).header("accept", "application/json").header("mcp-protocol-version", PROTOCOL).send().await.ok()?;
    if !answer.status().is_success() || !is_safe(answer.url().as_str()) {
        return None;
    }
    read(answer).await
}

fn text(of: &Value, key: &str) -> Option<String> {
    of[key].as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string)
}

fn list(of: &Value, key: &str) -> Vec<String> {
    of[key].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect()
}

/// A value of a `WWW-Authenticate` header.
fn challenge(header: &str, key: &str) -> Option<String> {
    let at = header.match_indices(key).find(|(at, _)| {
        let before = header[..*at].chars().next_back();
        before.is_none_or(|c| c == ' ' || c == ',') && header[at + key.len()..].trim_start().starts_with('=')
    })?;
    let rest = header[at.0 + key.len()..].trim_start().strip_prefix('=')?.trim_start();
    let value = match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next()?,
        None => rest.split([',', ' ']).next()?,
    };
    (!value.is_empty()).then(|| value.to_string())
}

/// `/.well-known/<name>` for an address, with its path behind it and without.
fn well_known(raw: &str, name: &str) -> Vec<String> {
    let Some(at) = url(raw) else { return Vec::new() };
    let origin = at.origin().ascii_serialization();
    let path = at.path().trim_end_matches('/');
    let mut all = vec![format!("{origin}/.well-known/{name}{path}")];
    if !path.is_empty() {
        all.push(format!("{origin}/.well-known/{name}"));
    }
    all
}

/// Asks a server what it wants before it lets somebody in.
pub(super) async fn look(http: &reqwest::Client, server: &str) -> Result<Need, Problem> {
    let hello = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": { "name": "tomo", "version": env!("CARGO_PKG_VERSION") },
    } });
    let answer = http
        .post(server)
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", PROTOCOL)
        .json(&hello)
        .send()
        .await
        .map_err(|_| Problem::Unreachable)?;
    let status = answer.status().as_u16();
    if (200..300).contains(&status) {
        return Ok(Need::Nothing);
    }
    if status != 401 && status != 403 {
        return Err(Problem::Unreachable);
    }
    let header = answer.headers().get("www-authenticate").and_then(|h| h.to_str().ok()).unwrap_or_default().to_string();
    let mut about = None;
    let named = challenge(&header, "resource_metadata").filter(|at| is_safe(at) && stays_outside(server, at));
    for at in named.into_iter().chain(well_known(server, "oauth-protected-resource")) {
        about = get(http, &at).await.filter(|a| a["authorization_servers"].is_array());
        if about.is_some() {
            break;
        }
    }
    let about = about.unwrap_or(Value::Null);
    let named = list(&about, "authorization_servers").into_iter().next();
    // Servers from before this rule sign people in themselves.
    let issuer = named.clone().or_else(|| url(server).map(|u| u.origin().ascii_serialization())).ok_or(Problem::Unreachable)?;
    if !is_safe(&issuer) || !stays_outside(server, &issuer) {
        return Err(Problem::Untrusted);
    }
    let mut places = well_known(&issuer, "oauth-authorization-server");
    places.extend(well_known(&issuer, "openid-configuration"));
    places.push(format!("{}/.well-known/openid-configuration", issuer.trim_end_matches('/')));
    let mut how = None;
    for at in places {
        how = get(http, &at).await.filter(|a| a["authorization_endpoint"].is_string());
        if how.is_some() {
            break;
        }
    }
    let how = how.ok_or(Problem::NoRegistration)?;
    let says = text(&how, "issuer").unwrap_or_default();
    if named.is_some() && says.trim_end_matches('/') != issuer.trim_end_matches('/') {
        return Err(Problem::Untrusted);
    }
    let challenges = list(&how, "code_challenge_methods_supported");
    if !challenges.is_empty() && !challenges.iter().any(|m| m == "S256") {
        return Err(Problem::NoRegistration);
    }
    let (Some(authorize), Some(token)) = (text(&how, "authorization_endpoint"), text(&how, "token_endpoint")) else {
        return Err(Problem::NoRegistration);
    };
    let (register, revoke) = (text(&how, "registration_endpoint"), text(&how, "revocation_endpoint"));
    let all = [Some(&authorize), Some(&token), register.as_ref(), revoke.as_ref()];
    if all.into_iter().flatten().any(|e| !is_safe(e) || !stays_outside(server, e)) {
        return Err(Problem::Untrusted);
    }
    let mut scope = challenge(&header, "scope").or_else(|| {
        let all = list(&about, "scopes_supported");
        (!all.is_empty()).then(|| all.join(" "))
    });
    if let Some(scope) = scope.as_mut() {
        // Without this, some services want a new sign-in every hour.
        let offers = list(&how, "scopes_supported").iter().any(|s| s == "offline_access");
        if offers && !scope.split(' ').any(|s| s == "offline_access") {
            scope.push_str(" offline_access");
        }
    }
    Ok(Need::SignIn(Box::new(Issuer {
        issuer: if says.is_empty() { issuer } else { says },
        authorize,
        token,
        register,
        revoke,
        resource: text(&about, "resource").unwrap_or_else(|| server.to_string()),
        scope,
        methods: list(&how, "token_endpoint_auth_methods_supported"),
    })))
}

/// Introduces Tomo to the service.
pub(super) async fn register(http: &reqwest::Client, issuer: &Issuer, redirect: &str) -> Result<Client, Problem> {
    let at = issuer.register.as_ref().ok_or(Problem::NoRegistration)?;
    let offers = |m: &str| issuer.methods.iter().any(|x| x == m);
    let method = match () {
        () if offers("none") => "none",
        () if offers("client_secret_post") => "client_secret_post",
        () if offers("client_secret_basic") => "client_secret_basic",
        () => "none",
    };
    let wanted = json!({
        "client_name": "Tomo", "redirect_uris": [redirect], "response_types": ["code"],
        "grant_types": ["authorization_code", "refresh_token"], "token_endpoint_auth_method": method,
    });
    let mut tries = Vec::new();
    if let Some(scope) = &issuer.scope {
        let mut with = wanted.clone();
        with["scope"] = json!(scope);
        tries.push(with);
    }
    tries.push(wanted);
    for body in tries {
        let Ok(answer) = http.post(at).json(&body).send().await else { return Err(Problem::Unreachable) };
        if !answer.status().is_success() {
            continue;
        }
        let Some(made) = read(answer).await else { continue };
        if let Some(id) = text(&made, "client_id") {
            let method = text(&made, "token_endpoint_auth_method").unwrap_or_else(|| method.to_string());
            return Ok(Client { id, secret: text(&made, "client_secret"), method });
        }
    }
    Err(Problem::NoRegistration)
}

fn secret() -> String {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).expect("the system has no randomness");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

pub(super) fn begin(issuer: &Issuer, client: &Client, redirect: &str) -> Option<Attempt> {
    let (state, verifier) = (secret(), secret());
    let proof = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut page = url(&issuer.authorize)?;
    {
        let mut query = page.query_pairs_mut();
        query
            .append_pair("response_type", "code")
            .append_pair("client_id", &client.id)
            .append_pair("redirect_uri", redirect)
            .append_pair("state", &state)
            .append_pair("code_challenge", &proof)
            .append_pair("code_challenge_method", "S256")
            .append_pair("resource", &issuer.resource);
        if let Some(scope) = &issuer.scope {
            query.append_pair("scope", scope);
        }
        if issuer.issuer == "https://accounts.google.com" {
            query.append_pair("access_type", "offline").append_pair("prompt", "consent");
        }
    }
    Some(Attempt { page: page.into(), state, verifier, redirect: redirect.to_string() })
}

async fn ask_for_token(
    http: &reqwest::Client,
    issuer: &Issuer,
    client: &Client,
    mut form: Vec<(&str, String)>,
) -> Result<Token, Problem> {
    form.push(("resource", issuer.resource.clone()));
    let mut request = http.post(&issuer.token).header("accept", "application/json");
    match (&client.secret, client.method.as_str()) {
        (Some(secret), "client_secret_basic") => request = request.basic_auth(&client.id, Some(secret)),
        (secret, _) => {
            form.push(("client_id", client.id.clone()));
            if let Some(secret) = secret {
                form.push(("client_secret", secret.clone()));
            }
        }
    }
    let answer = request.form(&form).send().await.map_err(|_| Problem::Unreachable)?;
    let status = answer.status();
    if status.is_server_error() || status.as_u16() == 429 || status.as_u16() == 408 {
        return Err(Problem::Unreachable);
    }
    let said = read(answer).await.unwrap_or(Value::Null);
    let access = text(&said, "access_token").filter(|_| status.is_success()).ok_or(Problem::Refused)?;
    let lasts = said["expires_in"].as_u64().or_else(|| said["expires_in"].as_str()?.parse().ok());
    Ok(Token { access, refresh: text(&said, "refresh_token"), until_ms: lasts.map(|s| now_ms() + s * 1000) })
}

/// Turns the answer of the browser into a token.
pub(super) async fn finish(http: &reqwest::Client, issuer: &Issuer, client: &Client, attempt: &Attempt, code: &str) -> Result<Token, Problem> {
    let form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code.to_string()),
        ("redirect_uri", attempt.redirect.clone()),
        ("code_verifier", attempt.verifier.clone()),
    ];
    ask_for_token(http, issuer, client, form).await
}

pub(super) async fn renew(http: &reqwest::Client, issuer: &Issuer, client: &Client, token: &Token) -> Result<Token, Problem> {
    let refresh = token.refresh.clone().ok_or(Problem::Refused)?;
    let form = vec![("grant_type", "refresh_token".to_string()), ("refresh_token", refresh.clone())];
    let mut new = ask_for_token(http, issuer, client, form).await?;
    // Services that do not change it leave it out.
    new.refresh = new.refresh.or(Some(refresh));
    Ok(new)
}

/// Tells the service to forget a sign-in. Nothing depends on the answer.
pub(super) async fn forget(http: &reqwest::Client, issuer: &Issuer, client: &Client, token: &Token) {
    let Some(at) = &issuer.revoke else { return };
    for (kind, value) in [("refresh_token", token.refresh.as_ref()), ("access_token", Some(&token.access))] {
        let Some(value) = value else { continue };
        let mut form = vec![("token", value.clone()), ("token_type_hint", kind.to_string()), ("client_id", client.id.clone())];
        if let Some(secret) = &client.secret {
            form.push(("client_secret", secret.clone()));
        }
        let _ = http.post(at).form(&form).send().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_challenge_is_read() {
        let header = r#"Bearer realm="x", error="invalid_token", resource_metadata="https://a.example/.well-known/r", scope="read write""#;
        assert_eq!(challenge(header, "resource_metadata").as_deref(), Some("https://a.example/.well-known/r"));
        assert_eq!(challenge(header, "scope").as_deref(), Some("read write"));
        assert_eq!(challenge("Bearer resource_metadata=https://b.example/x, a=b", "resource_metadata").as_deref(), Some("https://b.example/x"));
        assert_eq!(challenge(header, "metadata"), None, "part of another word");
        assert_eq!(challenge("", "scope"), None);
    }

    #[test]
    fn a_service_on_the_web_cannot_point_into_the_network() {
        let web = "https://mcp.example.com/mcp";
        assert!(stays_outside(web, "https://login.example.com/token"));
        for inside in ["http://127.0.0.1:80/x", "https://192.168.1.1/x", "https://10.0.0.2/", "https://[::1]/", "https://169.254.169.254/", "https://nas.local/"] {
            assert!(!stays_outside(web, inside), "{inside}");
        }
        assert!(stays_outside("http://127.0.0.1:5/mcp", "http://127.0.0.1:6/token"));
        assert!(!is_safe("http://example.com/") && !is_safe("https://user@example.com/") && is_safe("https://example.com/"));
    }

    /// Asks the real services how they sign people in. It registers nothing there.
    #[tokio::test]
    #[ignore = "needs the network"]
    async fn the_services_in_the_list_sign_people_in() {
        let list: Vec<Value> = serde_json::from_str(super::super::SERVICES).unwrap();
        let http = ade_harness::build_http_client(std::time::Duration::from_secs(25), true, &Default::default()).unwrap();
        let asked = list.iter().filter(|s| s["key"] != true && s["mail"].is_null()).map(|s| async {
            let found = look(&http, s["url"].as_str().unwrap()).await;
            let fits = matches!(&found, Ok(Need::SignIn(i)) if i.register.is_some());
            println!("{} {}", s["name"], if fits { "ok".to_string() } else { format!("{:?}", found.err()) });
            fits
        });
        assert!(futures_util::future::join_all(asked).await.iter().all(|ok| *ok));
    }

    #[test]
    fn places_of_the_rules() {
        assert_eq!(
            well_known("https://a.example/v1/mcp/", "oauth-protected-resource"),
            ["https://a.example/.well-known/oauth-protected-resource/v1/mcp", "https://a.example/.well-known/oauth-protected-resource"]
        );
        assert_eq!(well_known("https://a.example", "x"), ["https://a.example/.well-known/x"]);
    }
}
