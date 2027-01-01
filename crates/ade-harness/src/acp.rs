//! Drives an engine over the Agent Client Protocol: JSON-RPC lines on stdin and stdout. One process
//! runs one turn, as with the other engines, and a later turn resumes the session.

use std::collections::VecDeque;

use ade_proto::ActorEvent;
use serde_json::{json, Value};

use crate::driver::{classify_error_event, GenericStreamParser, TurnStreamParser};

const INITIALIZE: u64 = 1;
const SESSION: u64 = 2;
const PROMPT: u64 = 3;
const SIGN_IN: u64 = 4;
/// Choices of model and effort count up from here.
const CHOICE: u64 = 10;
/// The engine wants a sign-in first.
const NOT_SIGNED_IN: i64 = -32000;

/// What an engine gets besides the prompt.
#[derive(Default)]
pub(crate) struct Extras {
    /// Ways to sign in that need no browser, best first.
    pub(crate) auth: &'static [String],
    /// Command with which the user signs in.
    pub(crate) login: &'static str,
    /// MCP servers, as Claude Code reads them from a file.
    pub(crate) servers: Value,
}

/// The servers of a file of Claude Code in the form of this protocol.
fn servers_of(config: &Value, takes_http: bool) -> Value {
    let pairs = |v: &Value| -> Value {
        v.as_object().into_iter().flatten().map(|(name, value)| json!({ "name": name, "value": value })).collect()
    };
    let all = config["mcpServers"].as_object().into_iter().flatten();
    all.filter_map(|(name, s)| match s["url"].as_str() {
        Some(url) => takes_http.then(|| json!({ "type": "http", "name": name, "url": url, "headers": pairs(&s["headers"]) })),
        None => Some(json!({ "name": name, "command": s["command"], "args": s["args"], "env": pairs(&s["env"]) })),
    })
    .collect()
}

pub(crate) struct AcpTurn {
    work_dir: String,
    prompt: String,
    resume: Option<String>,
    /// `(category of the option, wanted value)`
    choices: VecDeque<(&'static str, String)>,
    session: String,
    options: Value,
    /// Lines for stdin.
    out: Vec<String>,
    /// Answer or thinking that still arrives in pieces.
    text: String,
    thinking: String,
    messages: Vec<String>,
    /// While a session is loaded, the engine repeats what was said before.
    live: bool,
    done: bool,
    lines: GenericStreamParser,
    extras: Extras,
    /// Answer to `initialize`.
    about: Value,
    signing_in: bool,
    /// Number of the request that has no answer yet. They go out one at a time.
    waiting: u64,
    /// The engine did or said something.
    active: bool,
}

impl AcpTurn {
    pub(crate) fn new(
        work_dir: String,
        prompt: String,
        resume: Option<String>,
        model: Option<String>,
        effort: Option<String>,
        extras: Extras,
    ) -> Self {
        let model = model.map(|m| ("model", m));
        let effort = effort.map(|e| ("thought_level", e));
        let mut turn = Self {
            work_dir,
            prompt,
            resume,
            choices: model.into_iter().chain(effort).collect(),
            session: String::new(),
            options: Value::Null,
            out: Vec::new(),
            text: String::new(),
            thinking: String::new(),
            messages: Vec::new(),
            live: false,
            done: false,
            lines: GenericStreamParser::default(),
            extras,
            about: Value::Null,
            signing_in: false,
            waiting: 0,
            active: false,
        };
        turn.request(INITIALIZE, "initialize", initialize());
        turn
    }

    fn request(&mut self, id: u64, method: &str, params: Value) {
        self.waiting = id;
        self.out.push(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string());
    }

    /// Hands a line in the form of the other engines on, so that tools and text look the same.
    fn emit(&mut self, line: Value, events: &mut Vec<ActorEvent>) {
        events.extend(self.lines.push_line(&line.to_string()).1);
    }

    fn flush(&mut self, events: &mut Vec<ActorEvent>) {
        let thinking = std::mem::take(&mut self.thinking);
        if !thinking.trim().is_empty() {
            self.emit(json!({ "type": "thinking", "text": thinking }), events);
        }
        let text = std::mem::take(&mut self.text);
        if !text.trim().is_empty() {
            self.emit(json!({ "type": "text", "text": text }), events);
            self.messages.push(text.trim().to_string());
        }
    }

    fn end(&mut self, exit_code: i32, summary: String, events: &mut Vec<ActorEvent>) {
        self.flush(events);
        self.done = true;
        events.push(ActorEvent::TurnTerminated { exit_code: Some(exit_code), summary, candidate_branch: None });
    }

    fn answered(&mut self, id: u64, result: &Value, events: &mut Vec<ActorEvent>) {
        match id {
            INITIALIZE => {
                self.about = result.clone();
                self.open_session();
            }
            SIGN_IN => self.open_session(),
            PROMPT => {
                let reason = result["stopReason"].as_str().unwrap_or("end_turn");
                let fine = matches!(reason, "end_turn" | "max_tokens" | "max_turn_requests");
                // Some engines stay silent instead of saying that nobody is signed in.
                if fine && !self.active {
                    return self.needs_sign_in("The engine gave an empty answer", events);
                }
                self.end(if fine { 0 } else { 1 }, format!("the turn ended: {reason}"), events);
            }
            _ => {
                if id == SESSION {
                    if let Some(session) = result["sessionId"].as_str() {
                        self.session = session.to_string();
                    }
                }
                if result["configOptions"].is_array() {
                    self.options = result["configOptions"].clone();
                }
                self.choose_or_prompt();
            }
        }
    }

    fn open_session(&mut self) {
        let abilities = &self.about["agentCapabilities"];
        let servers = servers_of(&self.extras.servers, abilities["mcpCapabilities"]["http"] == true);
        let resumes = abilities["sessionCapabilities"]["resume"].is_object();
        let mut params = json!({ "cwd": self.work_dir, "mcpServers": servers });
        let method = match self.resume.clone() {
            None => "session/new",
            Some(session) => {
                params["sessionId"] = json!(session);
                self.session = session;
                if resumes { "session/resume" } else { "session/load" }
            }
        };
        self.request(SESSION, method, params);
    }

    /// Uses a sign-in that the engine has kept. One that opens a browser would wait for nobody.
    fn sign_in(&mut self) -> bool {
        let offered: Vec<&str> = self.about["authMethods"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str()).collect();
        let way = self.extras.auth.iter().find(|a| offered.contains(&a.as_str()));
        let Some(way) = way.filter(|_| !self.signing_in) else { return false };
        self.signing_in = true;
        self.request(SIGN_IN, "authenticate", json!({ "methodId": way }));
        true
    }

    fn needs_sign_in(&mut self, why: &str, events: &mut Vec<ActorEvent>) {
        // A plan without access is refused in the same way, so the words of the engine come first.
        let why = why.trim_end_matches('.');
        let words = match self.extras.login {
            "" => format!("{why}."),
            login => format!("{why}. If you are not signed in, run `{login}` in a terminal."),
        };
        self.flush(events);
        events.push(ActorEvent::RateLimitedOrOffline { reason: words.clone(), retry_after_ms: None, auth_expired: true });
        self.end(1, words, events);
    }

    /// Sets the next wanted option, and sends the prompt after the last one.
    fn choose_or_prompt(&mut self) {
        while let Some((category, wanted)) = self.choices.pop_front() {
            let mut options = self.options.as_array().into_iter().flatten();
            let option = options.find(|o| o["category"] == category).cloned();
            let Some(option) = option else { continue };
            // An engine without this value keeps its default.
            let Some(value) = pick_value(&option, &wanted) else { continue };
            if option["currentValue"] == value.as_str() {
                continue;
            }
            let id = CHOICE + self.choices.len() as u64;
            let params = json!({ "sessionId": self.session, "configId": option["id"], "value": value });
            self.request(id, "session/set_config_option", params);
            return;
        }
        self.live = true;
        let prompt = json!([{ "type": "text", "text": std::mem::take(&mut self.prompt) }]);
        let session = self.session.clone();
        self.request(PROMPT, "session/prompt", json!({ "sessionId": session, "prompt": prompt }));
    }

    fn updated(&mut self, update: &Value, events: &mut Vec<ActorEvent>) {
        let piece = update["content"]["text"].as_str().unwrap_or_default();
        self.active |= matches!(
            update["sessionUpdate"].as_str(),
            Some("agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "tool_call_update" | "plan")
        );
        match update["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => {
                if !self.thinking.is_empty() {
                    self.flush(events);
                }
                self.text.push_str(piece);
            }
            "agent_thought_chunk" => self.thinking.push_str(piece),
            "tool_call" => {
                self.flush(events);
                let line = json!({
                    "type": "tool_call", "toolCallId": update["toolCallId"],
                    "name": update["title"], "args": update["rawInput"],
                });
                self.emit(line, events);
                self.tool_ended(update, events);
            }
            "tool_call_update" => self.tool_ended(update, events),
            _ => {}
        }
    }

    fn tool_ended(&mut self, update: &Value, events: &mut Vec<ActorEvent>) {
        let status = update["status"].as_str().unwrap_or_default();
        if !matches!(status, "completed" | "failed") {
            return;
        }
        let parts = update["content"].as_array().into_iter().flatten();
        let words: Vec<&str> = parts.filter_map(|p| p["content"]["text"].as_str()).collect();
        let line = json!({
            "type": "tool_result", "toolCallId": update["toolCallId"],
            "output": words.join("\n"), "is_error": status == "failed",
        });
        self.emit(line, events);
    }

    /// Answers a question of the engine. Tomo's own sandbox sets the limits, so it may do what it asks.
    fn asked(&mut self, id: &Value, method: &str, params: &Value) {
        let options = params["options"].as_array().cloned().unwrap_or_default();
        let kind = |k: &str| options.iter().find(|o| o["kind"] == k);
        let allowed = kind("allow_always").or_else(|| kind("allow_once"));
        let answer = match allowed.filter(|_| method == "session/request_permission") {
            Some(option) => json!({ "jsonrpc": "2.0", "id": id, "result": {
                "outcome": { "outcome": "selected", "optionId": option["optionId"] }
            } }),
            None => json!({ "jsonrpc": "2.0", "id": id, "error": {
                "code": -32601, "message": "not supported"
            } }),
        };
        self.out.push(answer.to_string());
    }
}

fn initialize() -> Value {
    json!({
        "protocolVersion": 1,
        "clientCapabilities": {},
        "clientInfo": { "name": "tomo", "version": env!("CARGO_PKG_VERSION") },
    })
}

/// All values of an option. They may come in groups.
fn values(option: &Value) -> impl Iterator<Item = &Value> {
    option["options"].as_array().into_iter().flatten().flat_map(|o| match o["options"].as_array() {
        Some(group) => group.iter().collect::<Vec<_>>(),
        None => vec![o],
    })
}

/// `["provider","model"]`, as DeepSeek Harness writes it, becomes `provider/model`.
pub(crate) fn readable(value: &str) -> String {
    match serde_json::from_str::<Vec<String>>(value) {
        Ok(parts) if parts.len() == 2 => parts.join("/"),
        _ => value.to_string(),
    }
}

fn pick_value(option: &Value, wanted: &str) -> Option<String> {
    let all: Vec<&str> = values(option).filter_map(|v| v["value"].as_str()).collect();
    let same = all.iter().find(|v| **v == wanted || readable(v) == wanted);
    // DeepSeek Harness calls the highest level `max`.
    let highest = || all.iter().find(|v| wanted == "xhigh" && **v == "max");
    same.or_else(highest).map(|v| v.to_string())
}

/// A model that an engine offers.
pub(crate) struct OfferedModel {
    pub(crate) id: String,
    pub(crate) name: String,
}

/// Reads models and levels of thinking from the answer to `session/new`.
pub(crate) fn offered(session: &Value) -> (Vec<OfferedModel>, Vec<String>) {
    let of = |category: &str| {
        let mut options = session["configOptions"].as_array().into_iter().flatten();
        options.find(|o| o["category"] == category).map(|o| values(o).cloned().collect::<Vec<_>>())
    };
    let models = of("model").unwrap_or_default().iter().filter_map(|v| {
        let id = readable(v["value"].as_str()?);
        let name = v["name"].as_str().unwrap_or(&id).to_string();
        Some(OfferedModel { id, name })
    }).collect();
    let efforts = of("thought_level").unwrap_or_default();
    (models, efforts.iter().filter_map(|v| v["value"].as_str().map(str::to_string)).collect())
}

pub(crate) fn current_model(session: &Value) -> Option<String> {
    let mut options = session["configOptions"].as_array()?.iter();
    options.find(|o| o["category"] == "model")?["currentValue"].as_str().map(readable)
}

/// Lines that open a session, only to see what it offers.
pub(crate) fn probe_lines(work_dir: &str) -> [String; 2] {
    let session = json!({ "cwd": work_dir, "mcpServers": [] });
    [(INITIALIZE, "initialize", initialize()), (SESSION, "session/new", session)].map(|(id, method, params)| {
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
    })
}

impl TurnStreamParser for AcpTurn {
    fn push_line(&mut self, line: &str) -> (Option<String>, Vec<ActorEvent>) {
        let mut events = Vec::new();
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else { return (None, events) };
        let before = self.session.clone();
        match (message["method"].as_str(), message.get("id")) {
            (Some(method), Some(id)) => self.asked(&id.clone(), method, &message["params"]),
            (Some("session/update"), None) if self.live && !self.done => {
                self.updated(&message["params"]["update"], &mut events);
            }
            (Some(_), None) => {}
            // Grok Build also sends answers to requests of its own.
            (None, id) if id.and_then(Value::as_u64) != Some(self.waiting) || self.done => {}
            (None, _) => {
                let id = self.waiting;
                let error = &message["error"];
                // A refused model or effort is no reason to do nothing.
                if error.is_object() && id >= CHOICE {
                    self.choose_or_prompt();
                } else if error["code"] == NOT_SIGNED_IN && self.sign_in() {
                    // The session is opened again after that.
                } else if error["code"] == NOT_SIGNED_IN {
                    let said = error["message"].as_str().unwrap_or("The engine asks for a sign-in").to_string();
                    self.needs_sign_in(&said, &mut events);
                } else if error.is_object() {
                    let detail = error["data"].as_str().or(error["data"]["message"].as_str());
                    let said = error["message"].as_str().unwrap_or("unknown error");
                    let words = detail.map_or(said.to_string(), |d| format!("{said}: {d}"));
                    self.flush(&mut events);
                    events.push(classify_error_event(&words));
                    self.end(1, words, &mut events);
                } else {
                    self.answered(id, &message["result"], &mut events);
                }
            }
        }
        let session = (self.session != before).then(|| self.session.clone());
        (session, events)
    }

    fn finish(&mut self) -> Vec<ActorEvent> {
        let mut events = Vec::new();
        self.flush(&mut events);
        events
    }

    fn take_input(&mut self) -> Vec<String> {
        std::mem::take(&mut self.out)
    }

    fn keeps_stdin(&self) -> bool {
        !self.done
    }

    fn take_messages(&mut self) -> Vec<String> {
        std::mem::take(&mut self.messages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION_ANSWER: &str = r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s-1","configOptions":[
        {"id":"model","category":"model","currentValue":"[\"api\",\"flash\"]","options":[
            {"group":"api","options":[{"value":"[\"api\",\"flash\"]","name":"Flash"}]},
            {"group":"account","options":[{"value":"[\"account\",\"pro\"]","name":"Pro"}]}]},
        {"id":"reasoning_effort","category":"thought_level","currentValue":"high","options":[
            {"value":"high","name":"High"},{"value":"max","name":"Max"}]}]}}"#;
    const READY: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}}"#;

    fn turn(resume: Option<&str>, model: Option<&str>, effort: Option<&str>) -> AcpTurn {
        let own = |s: Option<&str>| s.map(str::to_string);
        AcpTurn::new("/w".into(), "do it".into(), own(resume), own(model), own(effort), Extras::default())
    }

    fn sent(turn: &mut AcpTurn) -> Vec<Value> {
        turn.take_input().iter().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    fn said(events: &[ActorEvent]) -> Vec<String> {
        events
            .iter()
            .map(|e| match e {
                ActorEvent::ProgressUpdated { summary, .. } => summary.clone(),
                other => format!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn a_turn_chooses_model_and_effort_and_ends_with_the_answer() {
        let mut t = turn(None, Some("account/pro"), Some("xhigh"));
        assert_eq!(sent(&mut t)[0]["method"], "initialize");
        t.push_line(READY);
        assert_eq!(sent(&mut t)[0]["method"], "session/new");
        let (session, _) = t.push_line(&SESSION_ANSWER.replace('\n', ""));
        assert_eq!(session.as_deref(), Some("s-1"));
        let choice = &sent(&mut t)[0];
        assert_eq!((&choice["params"]["configId"], &choice["params"]["value"]), (&json!("model"), &json!("[\"account\",\"pro\"]")));
        t.push_line(&json!({ "id": choice["id"], "result": {} }).to_string());
        let choice = &sent(&mut t)[0];
        assert_eq!(choice["params"]["value"], "max");
        // The engine refuses it, and the turn goes on.
        t.push_line(&json!({ "id": choice["id"], "error": { "message": "no" } }).to_string());
        assert_eq!(sent(&mut t)[0]["params"]["prompt"][0]["text"], "do it");

        let update = |t: &mut AcpTurn, u: Value| {
            t.push_line(&json!({ "method": "session/update", "params": { "update": u } }).to_string()).1
        };
        update(&mut t, json!({ "sessionUpdate": "agent_message_chunk", "content": { "text": "I look" } }));
        update(&mut t, json!({ "sessionUpdate": "agent_message_chunk", "content": { "text": " first." } }));
        let events = update(&mut t, json!({ "sessionUpdate": "tool_call", "toolCallId": "c", "title": "bash", "rawInput": { "command": "ls" }, "status": "in_progress" }));
        assert!(said(&events)[0].contains("I look first."), "{events:?}");
        assert!(said(&events)[1].contains("ls"), "{events:?}");
        let events = update(&mut t, json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c", "status": "completed", "content": [{ "content": { "text": "a.txt" } }] }));
        assert!(said(&events)[0].contains("a.txt"), "{events:?}");
        t.push_line(&json!({ "id": 7, "method": "session/request_permission", "params": { "options": [{ "optionId": "y", "kind": "allow_once" }] } }).to_string());
        assert_eq!(sent(&mut t)[0]["result"]["outcome"]["optionId"], "y");
        update(&mut t, json!({ "sessionUpdate": "agent_message_chunk", "content": { "text": "Done." } }));
        assert!(t.keeps_stdin());
        let (_, events) = t.push_line(r#"{"id":3,"result":{"stopReason":"end_turn"}}"#);
        assert!(matches!(events.last(), Some(ActorEvent::TurnTerminated { exit_code: Some(0), .. })));
        assert_eq!(t.take_messages(), ["I look first.", "Done."]);
        assert!(!t.keeps_stdin());
    }

    #[test]
    fn a_resumed_session_does_not_repeat_what_was_said() {
        let mut t = turn(Some("old"), None, None);
        t.push_line(&READY.replace(r#""resume":{}"#, ""));
        let load = &sent(&mut t)[1];
        assert_eq!((&load["method"], &load["params"]["sessionId"]), (&json!("session/load"), &json!("old")));
        let old = r#"{"method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"text":"old words"}}}}"#;
        assert!(t.push_line(old).1.is_empty());
        t.push_line(r#"{"id":2,"result":{}}"#);
        assert_eq!(sent(&mut t)[0]["method"], "session/prompt");
        assert!(t.take_messages().is_empty());

        let (_, events) = t.push_line(r#"{"id":3,"error":{"message":"Internal error","data":"usage limit reached, resets in 2h"}}"#);
        assert!(matches!(&events[0], ActorEvent::RateLimitedOrOffline { retry_after_ms: Some(ms), .. } if *ms > 7_000_000), "{events:?}");
        assert!(matches!(events.last(), Some(ActorEvent::TurnTerminated { exit_code: Some(1), .. })));
    }

    fn engine(servers: Value) -> AcpTurn {
        static WAYS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        let auth = WAYS.get_or_init(|| vec!["cached_token".to_string()]);
        AcpTurn::new("/w".into(), "do it".into(), None, None, None, Extras { auth, login: "x login", servers })
    }

    fn wants_sign_in(events: &[ActorEvent]) -> bool {
        let told = events.iter().any(|e| matches!(e, ActorEvent::RateLimitedOrOffline { auth_expired: true, reason, .. } if reason.contains("x login")));
        told && matches!(events.last(), Some(ActorEvent::TurnTerminated { exit_code: Some(1), .. }))
    }

    #[test]
    fn a_kept_sign_in_is_used_and_a_browser_is_never_waited_for() {
        let refused = r#"{"id":2,"error":{"code":-32000,"message":"Authentication required"}}"#;
        let ready = |way: &str| json!({ "id": 1, "result": { "authMethods": [{ "id": "browser" }, { "id": way }] } }).to_string();
        let mut t = engine(Value::Null);
        t.push_line(&ready("cached_token"));
        sent(&mut t);
        assert!(t.push_line(refused).1.is_empty());
        let ask = &sent(&mut t)[0];
        assert_eq!((&ask["method"], &ask["params"]["methodId"]), (&json!("authenticate"), &json!("cached_token")));
        t.push_line(r#"{"id":4,"result":{}}"#);
        assert_eq!(sent(&mut t)[0]["method"], "session/new");
        assert!(wants_sign_in(&t.push_line(refused).1), "once is enough");

        let mut t = engine(Value::Null);
        t.push_line(&ready("other"));
        assert!(wants_sign_in(&t.push_line(refused).1));
    }

    #[test]
    fn answers_to_others_are_left_alone() {
        let mut t = engine(Value::Null);
        for line in [READY, r#"{"id":2,"result":{"sessionId":"s"}}"#] {
            t.push_line(line);
        }
        assert_eq!(sent(&mut t).last().unwrap()["method"], "session/prompt");
        for stranger in [r#"{"id":"skills-reload","result":{}}"#, r#"{"id":2,"result":{}}"#, r#"{"id":99,"error":{"message":"no"}}"#] {
            assert!(t.push_line(stranger).1.is_empty());
        }
        assert!(sent(&mut t).is_empty(), "the prompt goes out once");
        assert!(t.keeps_stdin());
    }

    #[test]
    fn an_empty_answer_is_no_answer() {
        let mut t = engine(Value::Null);
        for line in [READY, r#"{"id":2,"result":{"sessionId":"s"}}"#] {
            t.push_line(line);
        }
        t.push_line(r#"{"method":"session/update","params":{"update":{"sessionUpdate":"session_info_update"}}}"#);
        assert!(wants_sign_in(&t.push_line(r#"{"id":3,"result":{"stopReason":"end_turn"}}"#).1));
    }

    #[test]
    fn servers_go_along_as_far_as_the_engine_takes_them() {
        let servers = json!({ "mcpServers": {
            "local": { "command": "node", "args": ["a.js"], "env": { "K": "v" } },
            "web": { "type": "http", "url": "https://x/mcp", "headers": { "A": "b" } },
        } });
        for http in [true, false] {
            let mut t = engine(servers.clone());
            t.push_line(&json!({ "id": 1, "result": { "agentCapabilities": { "mcpCapabilities": { "http": http } } } }).to_string());
            let given = sent(&mut t)[1]["params"]["mcpServers"].clone();
            let mut want = vec![json!({ "name": "local", "command": "node", "args": ["a.js"], "env": [{ "name": "K", "value": "v" }] })];
            if http {
                want.push(json!({ "type": "http", "name": "web", "url": "https://x/mcp", "headers": [{ "name": "A", "value": "b" }] }));
            }
            assert_eq!(given, json!(want));
        }
    }

    #[test]
    fn models_and_levels_are_read_from_a_session() {
        let answer: Value = serde_json::from_str(SESSION_ANSWER).unwrap();
        let (models, efforts) = offered(&answer["result"]);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["api/flash", "account/pro"]);
        assert_eq!(efforts, ["high", "max"]);
    }
}
