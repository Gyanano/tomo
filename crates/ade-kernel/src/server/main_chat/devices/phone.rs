//! What a paired phone may do besides chatting: see the tasks and decide about them, as the user
//! could at this computer. It is the remote control of the user and has no Bots, so nobody else
//! speaks through it. Settings, rules and everything that needs the owner of the computer in front
//! of it stay here.

use serde_json::{json, Value};

use super::super::runs::{self, RunStatus, RunView, TaskRun};
use super::serve::{known, refused, Caller, Serving};
use super::*;
use crate::server::{results, team};
use axum::extract::ConnectInfo;

/// A decision that takes longer goes on while the phone watches the task.
const DECIDE_LIMIT: Duration = Duration::from_secs(4);
const PAGE: usize = 50;

pub(super) fn routes() -> Router<Serving> {
    Router::new()
        .route("/v1/phone/older", get(older))
        .route("/v1/phone/runs/{id}", get(look).post(decide))
        .route("/v1/phone/runs/{id}/content", get(content))
        .route("/v1/phone/plans/{id}/start", post(start))
}

fn phone(serving: &Serving, caller: &Caller) -> Result<(), HttpError> {
    match known(serving, caller)?.1.is_phone() {
        true => Ok(()),
        false => Err((StatusCode::FORBIDDEN, "only for phones".to_string())),
    }
}

/// Words that the phone knows how to say to the user.
fn stale() -> HttpError {
    (StatusCode::CONFLICT, "changed".to_string())
}

fn gone() -> HttpError {
    (StatusCode::NOT_FOUND, "gone".to_string())
}

async fn attempt(pool: &RepoPool, run: u64) -> Option<(Arc<Entry>, u64)> {
    let run = pool.main_chats.data.lock().await.index.runs.get(&run).filter(|r| r.far.is_none()).cloned()?;
    Some((pool.get_mounted(&run.repo_path).await?, run.attempt_id))
}

pub(in crate::server::main_chat) async fn question(pool: &RepoPool, run: u64) -> Option<Value> {
    let (entry, attempt) = attempt(pool, run).await?;
    let uri = format!("/api/v1/arbiter/attempts/{attempt}/question");
    pool.ask_repo(&entry, axum::http::Method::GET, &uri, &Value::Null).await.ok()
}

/// Open tasks, with what they ask, and planned ones.
pub(in crate::server::main_chat) async fn tasks(pool: &RepoPool, all: &Value, plans: &Value) -> Value {
    let mut open = Vec::new();
    for run in all.as_object().into_iter().flat_map(|runs| runs.values()) {
        let status = run["status"].as_str().unwrap_or_default();
        if !matches!(status, "working" | "needs_you") {
            continue;
        }
        let mut run = run.clone();
        if run["reason"] == "question" {
            if let Some(asked) = question(pool, run["id"].as_u64().unwrap_or_default()).await {
                run["ask"] = json!({ "question": asked["question"], "command": asked["host_command"] });
            }
        }
        open.push(run);
    }
    let plans: Vec<&Value> = plans.as_object().into_iter().flat_map(|all| all.values()).collect();
    json!({ "open": open, "plans": plans })
}

#[derive(Deserialize)]
struct Older {
    channel: String,
    /// ID of the oldest message that the phone has.
    before: u64,
}

async fn older(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    Query(wanted): Query<Older>,
) -> Result<Json<Value>, HttpError> {
    phone(&serving, &caller)?;
    if !wanted.channel.starts_with("bot:") && !wanted.channel.starts_with("group:") {
        return Err(gone());
    }
    let pool = &serving.pool;
    let main = &pool.main_chats;
    let (messages, more) = {
        let data = main.data.lock().await;
        let store = data.chats.get(&wanted.channel).ok_or_else(gone)?;
        let all = store.messages().get(&wanted.channel).cloned().unwrap_or_default();
        let mut before: Vec<_> = all.into_iter().filter(|m| m.id < wanted.before).collect();
        let over = before.len().saturating_sub(PAGE);
        before.drain(..over);
        (before, over > 0)
    };
    let mut runs = Vec::new();
    for id in messages.iter().flat_map(|m| m.runs.iter().copied()).collect::<BTreeSet<u64>>() {
        runs.extend(view_of(pool, id).await);
    }
    Ok(Json(json!({ "messages": messages, "runs": runs, "more": more })))
}

async fn run_of(pool: &RepoPool, id: u64) -> Option<TaskRun> {
    let known = pool.main_chats.data.lock().await.index.runs.get(&id).cloned();
    known.or_else(|| history::archived(&pool.main_chats.dir).into_iter().find(|r| r.id == id))
}

async fn view_of(pool: &RepoPool, id: u64) -> Option<RunView> {
    let run = run_of(pool, id).await?;
    let seen = pool.main_chats.views.lock().unwrap_or_else(|e| e.into_inner()).get(&id).cloned();
    Some(seen.unwrap_or_else(|| run.archived_view(&crate::server::parcels_of(&pool.settings_path))))
}

#[derive(Deserialize)]
struct Look {
    /// The differences are large, so they come only when they are wanted.
    #[serde(default)]
    diff: bool,
}

/// Everything about one task: what it asks, why it stopped, what came out of it.
async fn look(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    Path(id): Path<u64>,
    Query(wanted): Query<Look>,
) -> Result<Json<Value>, HttpError> {
    phone(&serving, &caller)?;
    let pool = &serving.pool;
    let run = view_of(pool, id).await.ok_or_else(gone)?;
    let mut out = json!({ "sandboxed": !cfg!(windows) });
    if run.status == RunStatus::NeedsYou {
        out["question"] = question(pool, id).await.unwrap_or_default();
        if let Some((entry, attempt)) = attempt(pool, id).await {
            out["revision"] = json!(revision(&entry, attempt).await);
            if let Some(fact) = interruption(pool, &entry, attempt).await {
                let open = |key: &str| fact["effects"][key].as_array().is_some_and(|all| !all.is_empty());
                out["interruption"] = json!({
                    "interruption_id": fact["interruption_id"], "attempt_epoch": fact["attempt_epoch"],
                    "reason": fact["observed"]["normalized_reason"], "not_before_ms": fact["not_before_ms"],
                    "dirty": fact["workspace"]["dirty"],
                    // Nobody knows whether something that it did outside went through.
                    "unclear": open("dispatching") || open("unknown"),
                });
                out["engines"] = json!(engines(pool, &entry, attempt).await);
            }
        }
    }
    if run.status != RunStatus::Working {
        if let Some(source) = runs::results_of_run(pool, id).await {
            let mut result = serde_json::to_value(results::view(pool, source).await?).unwrap_or_default();
            let diff = result["diff"].as_str().unwrap_or_default();
            let count = |sign: &str, head: &str| diff.lines().filter(|l| l.starts_with(sign) && !l.starts_with(head)).count();
            (result["added"], result["removed"]) = (json!(count("+", "+++")), json!(count("-", "---")));
            if !wanted.diff {
                result["diff"] = json!("");
            }
            out["result"] = result;
        }
    }
    out["run"] = json!(run);
    Ok(Json(out))
}

type Entry = crate::multi_repo::RepoEntry;

async fn revision(entry: &Entry, attempt: u64) -> Option<u64> {
    let k = entry.state.kernel.lock().await;
    k.attempts.get(&crate::server::AttemptId(attempt)).map(|a| a.state_revision)
}

async fn interruption(pool: &RepoPool, entry: &Entry, attempt: u64) -> Option<Value> {
    let uri = format!("/api/v1/arbiter/attempts/{attempt}/interruption");
    let mut found = pool.ask_repo(entry, axum::http::Method::GET, &uri, &Value::Null).await.ok()?;
    Some(found["fact"].take())
}

/// Engines with which an interrupted task could go on instead.
async fn engines(pool: &RepoPool, entry: &Entry, attempt: u64) -> Vec<String> {
    let used = entry.state.attempt_meta.read().await.get(&attempt).map(|m| m.driver.clone());
    let settings = pool.settings.read().await.clone();
    let found = tokio::task::spawn_blocking(move || {
        let mut all = crate::server::detect_cli_ids(&settings);
        all.extend(settings.ready_api_driver_ids());
        all
    });
    let mut found = found.await.unwrap_or_default();
    found.retain(|d| Some(d) != used.as_ref());
    found
}

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
enum Decision {
    Answer {
        // Calls show the attempt as well as the question. Older phones send only the question.
        attempt_id: Option<u64>,
        ask_id: u64,
        option: Option<String>,
        text: Option<String>,
        /// The command that the phone showed. Another one is not run.
        command: Option<String>,
    },
    Resume { interruption_id: u64, attempt_epoch: u64 },
    /// Goes on with another engine.
    Switch { driver: String },
    Abandon { interruption_id: u64, attempt_epoch: u64 },
    /// Merges what the phone showed.
    Merge { revision: u64, attempt_id: Option<u64> },
    Stop,
    Undo,
    Redo,
}

async fn decide(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    Path(id): Path<u64>,
    Json(decision): Json<Decision>,
) -> Result<Json<Value>, HttpError> {
    phone(&serving, &caller)?;
    let pool = serving.pool.clone();
    // It goes on when the connection breaks.
    let mut done = tokio::spawn(async move {
        let done = carry_out(&pool, id, decision).await;
        pool.main_chats.changed();
        done
    });
    match tokio::time::timeout(DECIDE_LIMIT, &mut done).await {
        Ok(done) => done.map_err(|e| internal(e.to_string()))??,
        Err(_) => return Ok(Json(json!({ "ok": true, "running": true }))),
    }
    Ok(Json(json!({ "ok": true })))
}

/// Answers a question of a task from a messenger. Commands are approved in the apps only, because
/// there the user sees the whole command first.
pub(in crate::server::main_chat) async fn answer(pool: &RepoPool, run: u64, ask_id: u64, option: String) -> Result<(), HttpError> {
    let done = carry_out(pool, run, Decision::Answer { attempt_id: None, ask_id, option: Some(option), text: None, command: None }).await;
    pool.main_chats.changed();
    done
}

/// What a task asks, as choices for a card of a messenger.
pub(in crate::server::main_chat) async fn choices(pool: &RepoPool, run: u64) -> Vec<im::Choice> {
    let Some(asked) = question(pool, run).await.filter(|q| !q["host_command"].is_string()) else { return Vec::new() };
    let options = asked["options"].as_array().into_iter().flatten().filter_map(|o| {
        let label = o["label"].as_str()?.chars().take(60).collect();
        Some(im::Choice { label, value: json!({ "tomo": "ask", "run": run, "ask": asked["ask_id"], "option": o["id"] }) })
    });
    options.take(8).collect()
}

async fn carry_out(pool: &RepoPool, id: u64, decision: Decision) -> Result<(), HttpError> {
    let run = run_of(pool, id).await.ok_or_else(gone)?;
    if matches!(decision, Decision::Stop) {
        return runs::abort(pool, &run, "stopped by the user").await.map_err(refused);
    }
    if matches!(decision, Decision::Undo | Decision::Redo) {
        let source = runs::results_of_run(pool, id).await.ok_or_else(gone)?;
        return results::reverse(pool, source, matches!(decision, Decision::Redo), false);
    }
    let (entry, attempt) = attempt(pool, id).await.ok_or_else(gone)?;
    if let Decision::Answer { attempt_id: Some(seen), .. } | Decision::Merge { attempt_id: Some(seen), .. } = &decision {
        if *seen != attempt {
            return Err(stale());
        }
    }
    let post = axum::http::Method::POST;
    let resumes = matches!(decision, Decision::Resume { .. });
    let mut uri = "/api/v1/arbiter/command".to_string();
    let body = match decision {
        Decision::Answer { ask_id, option, text, command, .. } => {
            let asked = question(pool, id).await.ok_or_else(stale)?;
            let runs_it = option.as_deref() == Some(team::APPROVE_OPTION);
            let wanted = asked["host_command"].as_str();
            if asked["ask_id"] != ask_id || (runs_it && wanted != command.as_deref()) {
                return Err(stale());
            }
            let choice = match (option, text) {
                (Some(option), None) => json!({ "Option": option }),
                (None, Some(text)) if !text.trim().is_empty() => json!({ "FreeText": text }),
                _ => return Err(bad("an option or a text")),
            };
            json!({ "kind": "AnswerQuestion", "attempt_id": attempt, "ask_id": ask_id, "choice": choice })
        }
        Decision::Resume { interruption_id, attempt_epoch } | Decision::Abandon { interruption_id, attempt_epoch } => {
            let fact = interruption(pool, &entry, attempt).await.ok_or_else(stale)?;
            if fact["interruption_id"] != interruption_id || fact["attempt_epoch"] != attempt_epoch {
                return Err(stale());
            }
            json!({
                "kind": if resumes { "ResumeInterrupted" } else { "AbandonInterrupted" },
                "attempt_id": attempt, "interruption_id": interruption_id, "attempt_epoch": attempt_epoch,
            })
        }
        Decision::Switch { driver } => {
            uri = format!("/api/v1/arbiter/attempts/{attempt}/followup");
            json!({ "prompt": "Go on with the task.", "driver": driver })
        }
        Decision::Merge { revision: seen, .. } => {
            if revision(&entry, attempt).await != Some(seen) {
                return Err(stale());
            }
            uri = format!("/api/v1/arbiter/attempts/{attempt}/verify-merge");
            json!({ "expected_revision": seen })
        }
        Decision::Stop | Decision::Undo | Decision::Redo => unreachable!("handled above"),
    };
    pool.ask_repo(&entry, post, &uri, &body).await.map(|_| ()).map_err(|(status, words)| {
        // The words are for developers, so the phone gets its own.
        tracing::warn!(run = id, %status, words, "a decision from a phone was not taken");
        refused("refused".to_string())
    })
}

async fn content(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    Path(id): Path<u64>,
    Query(which): Query<results::Which>,
) -> Result<Response, HttpError> {
    phone(&serving, &caller)?;
    let source = runs::results_of_run(&serving.pool, id).await.ok_or_else(gone)?;
    results::bytes(&serving.pool, source, which, results::PHONE_PREVIEW).await
}

async fn start(
    State(serving): State<Serving>,
    ConnectInfo(caller): ConnectInfo<Caller>,
    Path(id): Path<u64>,
) -> Result<Json<Value>, HttpError> {
    phone(&serving, &caller)?;
    plans::start_planned(&serving.pool, id).await?;
    Ok(Json(json!({ "ok": true })))
}
