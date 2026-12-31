//! Requests to Linear.

use serde_json::{json, Value};

use super::*;

const TICKET_FIELDS: &str = "id identifier title description url creator { isMe } state { name type } \
    labels { nodes { id name } } team { key }";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum LinearError {
    /// Linear cannot be reached now.
    Offline(String),
    Login,
    /// Too many requests. Seconds to wait.
    Limit(u64),
    /// This request will never work, for example because the ticket was deleted.
    Refused(String),
}

impl std::fmt::Display for LinearError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Offline(why) => write!(f, "Linear cannot be reached: {why}"),
            Self::Login => write!(f, "Linear does not accept the API key"),
            Self::Limit(secs) => write!(f, "Linear asks to wait {secs} seconds"),
            Self::Refused(why) => write!(f, "Linear refused the request: {why}"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Issue {
    pub(super) id: String,
    pub(super) key: String,
    pub(super) url: String,
    pub(super) title: String,
    pub(super) description: String,
    pub(super) state: String,
    /// `triage`, `backlog`, `unstarted`, `started`, `completed`, `canceled` or `duplicate`.
    pub(super) state_type: String,
    pub(super) labels: Vec<String>,
    pub(super) label_ids: Vec<String>,
    pub(super) team: String,
    /// The owner of the API key wrote it.
    pub(super) mine: bool,
}

impl Issue {
    fn read(v: &Value) -> Option<Self> {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let labels = |field: &str| -> Vec<String> {
            v["labels"]["nodes"].as_array().into_iter().flatten().map(|l| text(&l[field])).collect()
        };
        Some(Self {
            id: v["id"].as_str()?.to_string(),
            key: text(&v["identifier"]),
            url: text(&v["url"]),
            title: text(&v["title"]),
            description: text(&v["description"]),
            state: text(&v["state"]["name"]),
            state_type: text(&v["state"]["type"]),
            labels: labels("name"),
            label_ids: labels("id"),
            team: text(&v["team"]["key"]),
            mine: v["creator"]["isMe"].as_bool().unwrap_or(false),
        })
    }

    pub(super) fn is_open(&self) -> bool {
        matches!(self.state_type.as_str(), "triage" | "backlog" | "unstarted")
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Team {
    pub(super) id: String,
    pub(super) name: String,
    /// `(id, type, position)`, in the order of the board.
    states: Vec<(String, String, f64)>,
}

impl Team {
    /// First state of the first of `kinds` that the team has.
    pub(super) fn state(&self, kinds: &[&str]) -> Option<String> {
        kinds.iter().find_map(|kind| {
            self.states.iter().find(|(_, k, _)| k == kind).map(|(id, _, _)| id.clone())
        })
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Workspace {
    pub(super) teams: BTreeMap<String, Team>,
    /// Label IDs by lower-case name.
    pub(super) labels: BTreeMap<String, String>,
}

pub(super) struct Api {
    http: reqwest::Client,
    url: String,
    key: String,
}

impl Api {
    pub(super) fn new(http: reqwest::Client, url: String, key: String) -> Self {
        Self { http, url, key }
    }

    async fn call(&self, query: &str, variables: Value) -> Result<Value, LinearError> {
        let offline = |e: reqwest::Error| LinearError::Offline(e.without_url().to_string());
        let request = self
            .http
            .post(&self.url)
            .header(header::AUTHORIZATION, &self.key)
            .json(&json!({ "query": query, "variables": variables }));
        let response = request.send().await.map_err(offline)?;
        let status = response.status().as_u16();
        let wait = response.headers().get(header::RETRY_AFTER);
        let wait = wait.and_then(|v| v.to_str().ok()?.parse().ok()).unwrap_or(60);
        let raw = response.bytes().await.map_err(offline)?;
        let body: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        let error = &body["errors"][0];
        let code = error["extensions"]["code"].as_str().unwrap_or_default();
        match status {
            429 => return Err(LinearError::Limit(wait)),
            401 => return Err(LinearError::Login),
            500.. => return Err(LinearError::Offline(format!("status {status}"))),
            _ => {}
        }
        if error.is_object() {
            return Err(match code {
                "RATELIMITED" => LinearError::Limit(wait),
                "AUTHENTICATION_ERROR" => LinearError::Login,
                _ => {
                    let said = &error["extensions"]["userPresentableMessage"];
                    let said = said.as_str().or(error["message"].as_str());
                    LinearError::Refused(said.unwrap_or("no reason given").chars().take(300).collect())
                }
            });
        }
        if status >= 400 || !body["data"].is_object() {
            return Err(LinearError::Offline(format!("status {status}")));
        }
        Ok(body["data"].clone())
    }

    pub(super) async fn workspace(&self) -> Result<Workspace, LinearError> {
        let data = self
            .call(
                "query { teams(first: 50) { nodes { id key name states(first: 50) { nodes { id type position } } } } \
                 issueLabels(first: 250, filter: { name: { startsWith: \"bot:\" } }) { nodes { id name } } }",
                json!({}),
            )
            .await?;
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let teams = data["teams"]["nodes"].as_array().into_iter().flatten().map(|t| {
            let states = t["states"]["nodes"].as_array().into_iter().flatten();
            let mut states: Vec<_> = states
                .map(|s| (text(&s["id"]), text(&s["type"]), s["position"].as_f64().unwrap_or(0.0)))
                .collect();
            states.sort_by(|a, b| a.2.total_cmp(&b.2));
            (text(&t["key"]), Team { id: text(&t["id"]), name: text(&t["name"]), states })
        });
        let labels = data["issueLabels"]["nodes"].as_array().into_iter().flatten();
        Ok(Workspace {
            teams: teams.collect(),
            labels: labels.map(|l| (text(&l["name"]).to_lowercase(), text(&l["id"]))).collect(),
        })
    }

    pub(super) async fn create_label(&self, name: &str) -> Result<String, LinearError> {
        let input = json!({ "name": name, "color": "#95a2b3" });
        let data = self
            .call(
                "mutation($input: IssueLabelCreateInput!) { issueLabelCreate(input: $input) { issueLabel { id } } }",
                json!({ "input": input }),
            )
            .await?;
        let id = data["issueLabelCreate"]["issueLabel"]["id"].as_str();
        id.map(str::to_string).ok_or_else(|| LinearError::Refused("no label came back".to_string()))
    }

    pub(super) async fn rename_label(&self, id: &str, name: &str) -> Result<(), LinearError> {
        let query = "mutation($id: String!, $input: IssueLabelUpdateInput!) { issueLabelUpdate(id: $id, input: $input) { success } }";
        self.call(query, json!({ "id": id, "input": { "name": name } })).await.map(|_| ())
    }

    pub(super) async fn create(&self, input: Value) -> Result<Issue, LinearError> {
        let data = self
            .call(
                &format!("mutation($input: IssueCreateInput!) {{ issueCreate(input: $input) {{ issue {{ {TICKET_FIELDS} }} }} }}"),
                json!({ "input": input }),
            )
            .await?;
        Issue::read(&data["issueCreate"]["issue"])
            .ok_or_else(|| LinearError::Refused("no ticket came back".to_string()))
    }

    pub(super) async fn update(&self, id: &str, input: Value) -> Result<(), LinearError> {
        let query = "mutation($id: String!, $input: IssueUpdateInput!) { issueUpdate(id: $id, input: $input) { success } }";
        self.call(query, json!({ "id": id, "input": input })).await.map(|_| ())
    }

    /// `id` is chosen here, so that a repeated request does not write twice.
    pub(super) async fn comment(&self, id: &str, issue_id: &str, body: &str) -> Result<(), LinearError> {
        let input = json!({ "id": id, "issueId": issue_id, "body": body });
        let query = "mutation($input: CommentCreateInput!) { commentCreate(input: $input) { success } }";
        self.call(query, json!({ "input": input })).await.map(|_| ())
    }

    /// `None` when there is no such ticket.
    pub(super) async fn issue(&self, id: &str) -> Result<Option<Issue>, LinearError> {
        let query = format!("query($id: String!) {{ issue(id: $id) {{ {TICKET_FIELDS} }} }}");
        match self.call(&query, json!({ "id": id })).await {
            Ok(data) => Ok(Issue::read(&data["issue"])),
            Err(LinearError::Refused(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// `(name, written by the owner of the key, body)` of the latest comments, oldest first.
    pub(super) async fn comments(&self, id: &str) -> Result<Vec<(String, bool, String)>, LinearError> {
        let query = "query($id: String!) { issue(id: $id) { comments(last: 30) { nodes { body createdAt user { name isMe } botActor { name } } } } }";
        let data = self.call(query, json!({ "id": id })).await?;
        let mut nodes = data["issue"]["comments"]["nodes"].as_array().cloned().unwrap_or_default();
        nodes.sort_by_key(|c| c["createdAt"].as_str().unwrap_or_default().to_string());
        let read = |c: &Value| {
            let name = c["user"]["name"].as_str().or(c["botActor"]["name"].as_str());
            let mine = c["user"]["isMe"].as_bool().unwrap_or(false);
            let body = c["body"].as_str().unwrap_or_default().to_string();
            (name.unwrap_or("unknown").to_string(), mine, body)
        };
        Ok(nodes.iter().map(read).collect())
    }

    /// Tickets that match `filter`, and whether these are all.
    pub(super) async fn issues(&self, filter: Value, first: usize) -> Result<(Vec<Issue>, bool), LinearError> {
        let query = format!(
            "query($filter: IssueFilter, $first: Int) {{ issues(first: $first, filter: $filter, orderBy: updatedAt) {{ pageInfo {{ hasNextPage }} nodes {{ {TICKET_FIELDS} }} }} }}"
        );
        let data = self.call(&query, json!({ "filter": filter, "first": first })).await?;
        let nodes = data["issues"]["nodes"].as_array().into_iter().flatten();
        let more = data["issues"]["pageInfo"]["hasNextPage"].as_bool().unwrap_or(true);
        Ok((nodes.filter_map(Issue::read).collect(), !more))
    }
}
