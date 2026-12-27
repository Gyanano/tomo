use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api_driver::{build_http_client, redact_secret};

const TRACKER_TIMEOUT_SECS: u64 = 15;
const LINEAR_GRAPHQL_URL: &str = "https://api.linear.app/graphql";
const GITHUB_API_BASE: &str = "https://api.github.com";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackerProvider {
    Linear,
    GitHub,
}

impl TrackerProvider {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "linear" => Some(Self::Linear),
            "github" | "gh" => Some(Self::GitHub),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::GitHub => "github",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalIssue {
    pub provider: String,
    pub id: String,
    pub key: String,
    pub title: String,
    pub description: String,
    pub state: String,
    pub state_type: String,
    pub priority: u8,
    pub assignee: Option<String>,
    pub labels: Vec<String>,
    pub url: String,
    pub team_or_repo: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrackerTestResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub message: String,
    pub count: usize,
}

fn sanitize_err(msg: &str, secret: &str) -> String {
    let redacted = redact_secret(msg, secret);
    let mut out = String::new();
    for (i, ch) in redacted.chars().enumerate() {
        if i >= 240 {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

pub fn parse_linear_issues_response(body: &Value) -> Result<Vec<ExternalIssue>, String> {
    if let Some(errs) = body.get("errors").and_then(Value::as_array) {
        if let Some(first) = errs.first() {
            let msg = first
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Linear GraphQL error");
            return Err(msg.to_string());
        }
    }
    let nodes = body
        .pointer("/data/issues/nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing data.issues.nodes in Linear response".to_string())?;
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        let id = node.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let key = node
            .get("identifier")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let title = node
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let description = node
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let state = node
            .pointer("/state/name")
            .and_then(Value::as_str)
            .unwrap_or("Unknown")
            .to_string();
        let state_type = node
            .pointer("/state/type")
            .and_then(Value::as_str)
            .unwrap_or("unstarted")
            .to_string();
        let priority = node
            .get("priority")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(4) as u8;
        let assignee = node
            .pointer("/assignee/name")
            .and_then(Value::as_str)
            .map(str::to_string);
        let labels = node
            .pointer("/labels/nodes")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|l| l.get("name").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let url = node
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let team_or_repo = node
            .pointer("/team/key")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let updated_at = node
            .get("updatedAt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if !key.is_empty() && !title.is_empty() {
            out.push(ExternalIssue {
                provider: "linear".to_string(),
                id,
                key,
                title,
                description,
                state,
                state_type,
                priority,
                assignee,
                labels,
                url,
                team_or_repo,
                updated_at,
            });
        }
    }
    Ok(out)
}

pub fn parse_github_issues_response(
    repo_slug: &str,
    body: &Value,
) -> Result<Vec<ExternalIssue>, String> {
    let arr = body
        .as_array()
        .ok_or_else(|| "expected array in GitHub issues response".to_string())?;
    let mut out = Vec::new();
    for item in arr {
        // GitHub's /issues endpoint mixes PRs; exclude PRs so users see real issues.
        if item.get("pull_request").is_some() {
            continue;
        }
        let number = item.get("number").and_then(Value::as_u64).unwrap_or(0);
        let id = item
            .get("id")
            .and_then(Value::as_u64)
            .map(|v| v.to_string())
            .unwrap_or_default();
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let description = item
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let raw_state = item
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("open")
            .to_string();
        let state_type = if raw_state.eq_ignore_ascii_case("closed") {
            "completed".to_string()
        } else {
            "unstarted".to_string()
        };
        let assignee = item
            .pointer("/assignee/login")
            .and_then(Value::as_str)
            .map(str::to_string);
        let labels = item
            .get("labels")
            .and_then(Value::as_array)
            .map(|ls| {
                ls.iter()
                    .filter_map(|l| l.get("name").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let url = item
            .get("html_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let updated_at = item
            .get("updated_at")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if number > 0 && !title.is_empty() {
            out.push(ExternalIssue {
                provider: "github".to_string(),
                id,
                key: format!("#{number}"),
                title,
                description,
                state: raw_state,
                state_type,
                priority: 0,
                assignee,
                labels,
                url,
                team_or_repo: repo_slug.to_string(),
                updated_at,
            });
        }
    }
    Ok(out)
}

pub async fn fetch_linear_issues(
    api_key: &str,
    team_key: &str,
    query: &str,
    state_filter: &str,
    auto_system_proxy: bool,
    proxy_env: &BTreeMap<String, String>,
) -> Result<Vec<ExternalIssue>, String> {
    let key = api_key.trim();
    if key.is_empty() {
        return Err("missing Linear API key".to_string());
    }
    let client = build_http_client(
        Duration::from_secs(TRACKER_TIMEOUT_SECS),
        auto_system_proxy,
        proxy_env,
    )
    .map_err(|e| sanitize_err(&e, key))?;

    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    let auth = HeaderValue::from_str(key)
        .map_err(|_| "Linear API key contains invalid header characters".to_string())?;
    headers.insert(AUTHORIZATION, auth);

    let mut filter_obj = serde_json::Map::new();
    let team_trimmed = team_key.trim();
    if !team_trimmed.is_empty() {
        filter_obj.insert("team".to_string(), json!({ "key": { "eq": team_trimmed } }));
    }
    match state_filter.trim().to_ascii_lowercase().as_str() {
        "open" | "unstarted" => {
            filter_obj.insert(
                "state".to_string(),
                json!({ "type": { "in": ["backlog", "unstarted", "triage"] } }),
            );
        }
        "started" | "in_progress" => {
            filter_obj.insert("state".to_string(), json!({ "type": { "eq": "started" } }));
        }
        "completed" | "done" => {
            filter_obj.insert(
                "state".to_string(),
                json!({ "type": { "in": ["completed", "canceled"] } }),
            );
        }
        _ => {}
    }

    let q_trimmed = query.trim();
    let gql = if !q_trimmed.is_empty() {
        filter_obj.insert(
            "title".to_string(),
            json!({ "containsIgnoreCase": q_trimmed }),
        );
        "query($filter: IssueFilter) { issues(first: 40, filter: $filter, orderBy: updatedAt) { nodes { id identifier title description priority url updatedAt state { name type } assignee { name } team { key } labels { nodes { name } } } } }"
    } else {
        "query($filter: IssueFilter) { issues(first: 40, filter: $filter, orderBy: updatedAt) { nodes { id identifier title description priority url updatedAt state { name type } assignee { name } team { key } labels { nodes { name } } } } }"
    };

    let resp = client
        .post(LINEAR_GRAPHQL_URL)
        .headers(headers)
        .json(&json!({
            "query": gql,
            "variables": { "filter": Value::Object(filter_obj) }
        }))
        .send()
        .await
        .map_err(|e| sanitize_err(&e.to_string(), key))?;

    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| sanitize_err(&e.to_string(), key))?;
    if !status.is_success() {
        return Err(format!(
            "Linear HTTP {}: {}",
            status.as_u16(),
            sanitize_err(&text, key)
        ));
    }
    let val: Value =
        serde_json::from_str(&text).map_err(|e| sanitize_err(&e.to_string(), key))?;
    parse_linear_issues_response(&val).map_err(|e| sanitize_err(&e, key))
}

pub async fn test_linear_connection(
    api_key: &str,
    team_key: &str,
    auto_system_proxy: bool,
    proxy_env: &BTreeMap<String, String>,
) -> TrackerTestResult {
    let started = Instant::now();
    match fetch_linear_issues(api_key, team_key, "", "all", auto_system_proxy, proxy_env).await {
        Ok(list) => TrackerTestResult {
            ok: true,
            latency_ms: started.elapsed().as_millis() as u64,
            message: format!("Linear reachable ({} issues)", list.len()),
            count: list.len(),
        },
        Err(msg) => TrackerTestResult {
            ok: false,
            latency_ms: started.elapsed().as_millis() as u64,
            message: msg,
            count: 0,
        },
    }
}

pub async fn fetch_github_issues(
    token: &str,
    repo_slug: &str,
    query: &str,
    state_filter: &str,
    auto_system_proxy: bool,
    proxy_env: &BTreeMap<String, String>,
) -> Result<Vec<ExternalIssue>, String> {
    let repo = repo_slug.trim().trim_matches('/');
    let mut parts = repo.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err("GitHub repo must be in 'owner/repo' format".to_string());
    };
    if owner.is_empty() || name.is_empty() {
        return Err("GitHub repo must be in 'owner/repo' format".to_string());
    }
    let tok = token.trim();
    let client = build_http_client(
        Duration::from_secs(TRACKER_TIMEOUT_SECS),
        auto_system_proxy,
        proxy_env,
    )
    .map_err(|e| sanitize_err(&e, tok))?;

    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static("TOMO-ADE"));
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/vnd.github+json"),
    );
    if !tok.is_empty() {
        let auth = HeaderValue::from_str(&format!("Bearer {tok}"))
            .map_err(|_| "GitHub token contains invalid header characters".to_string())?;
        headers.insert(AUTHORIZATION, auth);
    }

    let gh_state = match state_filter.trim().to_ascii_lowercase().as_str() {
        "completed" | "done" | "closed" => "closed",
        "all" => "all",
        _ => "open",
    };
    let url = format!("{GITHUB_API_BASE}/repos/{owner}/{name}/issues?state={gh_state}&per_page=40");
    let resp = client
        .get(&url)
        .headers(headers)
        .send()
        .await
        .map_err(|e| sanitize_err(&e.to_string(), tok))?;

    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| sanitize_err(&e.to_string(), tok))?;
    if !status.is_success() {
        return Err(format!(
            "GitHub HTTP {}: {}",
            status.as_u16(),
            sanitize_err(&text, tok)
        ));
    }
    let val: Value =
        serde_json::from_str(&text).map_err(|e| sanitize_err(&e.to_string(), tok))?;
    let mut issues = parse_github_issues_response(repo, &val)?;
    let q_lower = query.trim().to_ascii_lowercase();
    if !q_lower.is_empty() {
        issues.retain(|i| {
            i.title.to_ascii_lowercase().contains(&q_lower)
                || i.key.to_ascii_lowercase().contains(&q_lower)
        });
    }
    Ok(issues)
}

pub async fn test_github_connection(
    token: &str,
    repo_slug: &str,
    auto_system_proxy: bool,
    proxy_env: &BTreeMap<String, String>,
) -> TrackerTestResult {
    let started = Instant::now();
    match fetch_github_issues(token, repo_slug, "", "open", auto_system_proxy, proxy_env).await {
        Ok(list) => TrackerTestResult {
            ok: true,
            latency_ms: started.elapsed().as_millis() as u64,
            message: format!("GitHub reachable ({} open issues)", list.len()),
            count: list.len(),
        },
        Err(msg) => TrackerTestResult {
            ok: false,
            latency_ms: started.elapsed().as_millis() as u64,
            message: msg,
            count: 0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linear_issues_and_handles_errors() {
        let sample = json!({
            "data": {
                "issues": {
                    "nodes": [{
                        "id": "lin-1",
                        "identifier": "TOM-42",
                        "title": "Fix proxy precedence",
                        "description": "HTTPS should beat ALL_PROXY",
                        "priority": 2,
                        "url": "https://linear.app/tomo/issue/TOM-42",
                        "updatedAt": "2026-12-27T08:00:00Z",
                        "state": { "name": "In Progress", "type": "started" },
                        "assignee": { "name": "Alice" },
                        "team": { "key": "TOM" },
                        "labels": { "nodes": [{ "name": "bug" }] }
                    }]
                }
            }
        });
        let issues = parse_linear_issues_response(&sample).unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].key, "TOM-42");
        assert_eq!(issues[0].state_type, "started");
        assert_eq!(issues[0].labels, vec!["bug"]);

        let err_sample = json!({ "errors": [{ "message": "Auth failed" }] });
        assert!(parse_linear_issues_response(&err_sample).is_err());
    }

    #[test]
    fn parses_github_issues_and_filters_pull_requests() {
        let sample = json!([
            {
                "id": 10,
                "number": 7,
                "title": "Add notifications",
                "body": "Dock badge too",
                "state": "open",
                "assignee": { "login": "bob" },
                "labels": [{ "name": "enhancement" }],
                "html_url": "https://github.com/acme/tomo/issues/7",
                "updated_at": "2026-12-27T08:00:00Z"
            },
            {
                "id": 11,
                "number": 8,
                "title": "PR should be excluded",
                "state": "open",
                "pull_request": { "url": "https://api.github.com/repos/acme/tomo/pulls/8" }
            }
        ]);
        let issues = parse_github_issues_response("acme/tomo", &sample).unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].key, "#7");
        assert_eq!(issues[0].assignee.as_deref(), Some("bob"));
    }
}
