//! The main chat of each Bot: one long conversation that belongs to no project.
//!
//! A Bot answers here from its own folder with a session that continues over messages and restarts.
//! Work on a project runs as a task in that project's kernel. This module starts such tasks for the
//! Bot, watches them, and wakes the Bot with a report when one finishes or needs the user.

pub(super) mod calls;
mod cards;
#[cfg(test)]
mod voice_tests;
pub(crate) mod context;
pub mod desk;
pub(crate) mod devices;
pub(crate) mod first_run;
pub(crate) mod history;
pub(crate) mod im;
mod import;
pub(crate) mod linear;
pub(crate) mod models;
pub(crate) mod plans;
pub(crate) mod quota;
mod runs;
mod tools;
mod turn;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::AtomicBool;

use ade_harness::ContextSize;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, Mutex, MutexGuard};

use super::*;
use crate::chat::{validate_channel_id, CardPick, ChatCard, ChatStore, FromDevice, MessageOrigin};
use crate::limits::{self, Limits};
use crate::multi_repo::RepoPool;

pub(crate) use runs::{start_scheduled_task, use_file};
pub(super) use plans::{plan_for, start_planned, MAX_NOTE_CHARS as MAX_PLAN_NOTE};
pub(super) use runs::{results_of_run, show_file, task_for_plugins, tasks_for_plugins};
use runs::{RunStatus, RunView, TaskRun};
pub(crate) use tools::{main_chat_mcp_route, main_chat_tool_route};
#[cfg(test)]
pub(super) use tools::specs_with_plugins;

/// Tasks kept in the index. Older ones that ended move to the archive.
const MAX_RUNS: usize = 400;

/// Session of one Bot in one channel.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ChatSession {
    #[serde(default)]
    session: Option<SessionRef>,
    /// Newest message the Bot has seen.
    #[serde(default)]
    seen: u64,
    /// Digest of the persona and memory that the session was given.
    #[serde(default)]
    context: String,
    /// The Bot read a report that contains text from an outside source.
    #[serde(default)]
    tainted: bool,
    /// How full the session was after its last turn, and the model that ran it.
    #[serde(default)]
    size: Option<ContextSize>,
    #[serde(default)]
    model: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    #[serde(default)]
    next_run: u64,
    #[serde(default)]
    runs: BTreeMap<u64, TaskRun>,
    /// Tasks that nobody started yet. They share their IDs with `runs`.
    #[serde(default)]
    plans: BTreeMap<u64, plans::Plan>,
    /// Keyed by channel, Bot and driver.
    #[serde(default)]
    sessions: BTreeMap<String, ChatSession>,
    /// Messages of the user that no Bot has answered yet.
    #[serde(default)]
    waiting: BTreeMap<String, Vec<u64>>,
    /// Tasks whose news the Bot has not told the user yet.
    #[serde(default)]
    reports: BTreeMap<String, Vec<u64>>,
    /// Bots that a Bot suggests to create.
    #[serde(default)]
    bot_drafts: Vec<first_run::BotDraft>,
    #[serde(default)]
    imported: bool,
}

struct Data {
    chats: BTreeMap<String, ChatStore>,
    index: Index,
}

/// How long a page still hears of a task that ended.
const JUST_ENDED_MS: u64 = 24 * 60 * 60 * 1000;

/// A turn that runs now.
#[derive(Clone)]
struct Live {
    bot_id: String,
    started_at_ms: u64,
    activity: String,
    /// Messages of the user that this turn answers.
    answering: Vec<u64>,
    cancel: Arc<AtomicBool>,
}

#[derive(Debug, Serialize)]
struct LiveView {
    bot_id: String,
    started_at_ms: u64,
    activity: String,
}

/// What the tools of a running turn may act for.
#[derive(Clone)]
struct TurnAuth {
    channel_id: String,
    bot_id: String,
    trust: TrustLevel,
    /// Messenger that the turn answers. Tasks of the turn report there.
    via: Option<im::MessengerKind>,
    /// Tasks started or continued in this turn.
    touched: Arc<std::sync::Mutex<Vec<u64>>>,
    /// A tool returned words that somebody else wrote.
    outside: Arc<AtomicBool>,
    /// Messages of the user that the turn answers.
    asked: Vec<u64>,
    /// Cards that the answer of the turn shows.
    cards: Arc<std::sync::Mutex<Vec<ChatCard>>>,
}

impl TurnAuth {
    fn trust(&self) -> TrustLevel {
        match self.outside.load(Ordering::SeqCst) {
            true => TrustLevel::UntrustedExternal,
            false => self.trust,
        }
    }
}

pub struct MainChats {
    /// Inside the settings directory, which no sandboxed turn can read.
    dir: PathBuf,
    /// Attachments. Turns read them here, so they live outside `dir`.
    files: PathBuf,
    data: Mutex<Data>,
    live: std::sync::Mutex<BTreeMap<String, Live>>,
    busy: std::sync::Mutex<BTreeSet<String>>,
    tokens: std::sync::Mutex<BTreeMap<String, TurnAuth>>,
    views: std::sync::Mutex<BTreeMap<u64, RunView>>,
    /// Channels whose next message may belong to the last one, so the turn waits a moment.
    holds: std::sync::Mutex<BTreeMap<String, Instant>>,
    /// What filled a session when somebody last looked, by session key.
    contexts: std::sync::Mutex<BTreeMap<String, context::Seen>>,
    im: im::Messengers,
    devices: devices::Devices,
    linear: linear::Linear,
    pub(crate) events: broadcast::Sender<String>,
    // Only completed Bot turns. Playing a call transcript must never feed it back.
    pub(super) replies: broadcast::Sender<Arc<ChatMessage>>,
}

type HttpError = (StatusCode, String);

fn internal(e: String) -> HttpError {
    (StatusCode::INTERNAL_SERVER_ERROR, e)
}

fn chat_file(channel_id: &str) -> String {
    format!("{}.json", channel_id.replace(':', "-"))
}

fn session_key(channel_id: &str, bot: &BotProfile) -> String {
    format!("{channel_id}|{}|{}", bot.id, bot.driver)
}

impl MainChats {
    pub fn load(settings_path: &FsPath) -> Self {
        let config = settings_path.parent().unwrap_or(FsPath::new("."));
        let home = config.parent().unwrap_or(config);
        let dir = config.join("chats");
        let mut chats = BTreeMap::new();
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let channel = name
                .strip_suffix(".json")
                .and_then(|n| n.split_once('-'))
                .map(|(kind, id)| format!("{kind}:{id}"));
            if let Some(channel) = channel.filter(|c| validate_channel_id(c).is_ok()) {
                chats.insert(channel, ChatStore::load(entry.path()));
            }
        }
        let index = std::fs::read(dir.join("index.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        Self {
            im: im::Messengers::load(&config.join("chats")),
            devices: devices::Devices::load(&config.join("chats")),
            linear: linear::Linear::load(&config.join("chats")),
            dir,
            files: home.join("chat-files"),
            data: Mutex::new(Data { chats, index }),
            live: std::sync::Mutex::default(),
            busy: std::sync::Mutex::default(),
            tokens: std::sync::Mutex::default(),
            views: std::sync::Mutex::default(),
            holds: std::sync::Mutex::default(),
            contexts: std::sync::Mutex::default(),
            events: broadcast::channel(256).0,
            replies: broadcast::channel(64).0,
        }
    }

    /// Chat and project name of the task that an attempt works on.
    pub(super) async fn chat_of_attempt(&self, repo_path: &str, attempt_id: u64) -> Option<(String, Option<String>)> {
        let data = self.data.lock().await;
        let run = data.index.runs.values().find(|r| r.repo_path == repo_path && r.attempt_id == attempt_id)?;
        Some((run.channel_id.clone(), Some(run.project.clone())))
    }

    pub(super) fn changed(&self) {
        let _ = self.events.send("main_chat".to_string());
    }

    fn save_index(&self, data: &mut MutexGuard<'_, Data>) -> Result<(), String> {
        while data.index.runs.len() > MAX_RUNS {
            let oldest = data.index.runs.iter().find(|(_, r)| r.is_over()).map(|(id, _)| *id);
            let Some(id) = oldest else { break };
            if let Some(run) = data.index.runs.get(&id) {
                history::archive(&self.dir, run)?;
            }
            data.index.runs.remove(&id);
        }
        let raw = serde_json::to_vec_pretty(&data.index).map_err(|e| e.to_string())?;
        let dir = crate::memory::ensure_private_dir(&self.dir)?;
        crate::memory::write_regular_atomic(&dir, "index.json", &raw)
    }

    fn chat<'a>(&self, data: &'a mut Data, channel_id: &str) -> Result<&'a mut ChatStore, String> {
        if !data.chats.contains_key(channel_id) {
            let dir = crate::memory::ensure_private_dir(&self.dir)?;
            let store = ChatStore::load(dir.join(chat_file(channel_id)));
            data.chats.insert(channel_id.to_string(), store);
        }
        data.chats
            .get_mut(channel_id)
            .ok_or_else(|| "the chat is not available".to_string())
    }

    /// Writes a line into the chat of a Bot that needs no turn.
    pub(in crate::server) async fn note(&self, pool: &RepoPool, bot_id: &str, text: &str) {
        let known = pool.settings.read().await.bots.iter().find(|b| b.id == bot_id).map(|b| b.name.clone());
        let Some(name) = known else { return };
        let channel = format!("bot:{bot_id}");
        let mut data = self.data.lock().await;
        let stored = self.chat(&mut data, &channel).and_then(|store| {
            store.append_message(channel.clone(), ChatRole::Bot, Some(bot_id.to_string()), name, text.to_string(), now_ms(), None, Vec::new(), Vec::new(), false);
            store.save()
        });
        if let Err(e) = stored {
            tracing::warn!(error = %e, "cannot write into the chat");
        }
    }

    /// Messages of all chats, for the search.
    pub(crate) async fn all_messages(&self) -> Vec<ChatMessage> {
        let data = self.data.lock().await;
        let lists = data.chats.values().flat_map(|store| store.messages().values());
        lists.flatten().filter(|m| m.system_event.is_none()).cloned().collect()
    }

    fn live_views(&self) -> BTreeMap<String, LiveView> {
        let live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        live.iter()
            .map(|(channel, l)| {
                let view = LiveView {
                    bot_id: l.bot_id.clone(),
                    started_at_ms: l.started_at_ms,
                    activity: l.activity.clone(),
                };
                (channel.clone(), view)
            })
            .collect()
    }

    fn cancel_turn(&self, channel_id: &str) -> bool {
        let live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        let Some(turn) = live.get(channel_id) else {
            return false;
        };
        turn.cancel.store(true, Ordering::SeqCst);
        true
    }

    /// Waits until the turns noticed that the server stops. Their messages stay unanswered and are
    /// picked up at the next start.
    pub(crate) async fn settle(&self, limit: Duration) {
        let end = Instant::now() + limit;
        while Instant::now() < end {
            if self.live.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// Bots of a channel that can answer: the Bot itself, or the enabled members of a group.
fn channel_bots(settings: &UserSettings, channel_id: &str) -> Result<Vec<BotProfile>, HttpError> {
    validate_channel_id(channel_id).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    crate::chat::resolve_channel_candidates(channel_id, &settings.bots, &settings.chat_groups)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))
}

fn model_of(settings: &UserSettings, bot: &BotProfile) -> String {
    let driver = canonical_driver_id(&bot.driver).to_string();
    bot_model_for_driver(settings, Some(&bot.id), &driver).0.unwrap_or_default()
}

/// Bots that answer `text`: the mentioned members of a group, or its first one that can run.
fn addressed_bots(bots: &[BotProfile], installed: &[String], text: &str) -> Vec<BotProfile> {
    let mentioned = crate::chat::mentioned_bots(text, bots);
    if !mentioned.is_empty() {
        return mentioned;
    }
    let runs = |b: &&BotProfile| installed.contains(&b.driver) || b.driver == "mock";
    bots.iter().find(runs).or(bots.first()).cloned().into_iter().collect()
}

#[derive(Debug, Serialize)]
struct MainChatState {
    #[serde(flatten)]
    chat: ChatStateResponse,
    live: BTreeMap<String, LiveView>,
    /// Messages that wait for the running turn to end.
    queued: BTreeMap<String, Vec<u64>>,
    /// Open tasks, and the ones that messages show. `history` finds the others.
    runs: BTreeMap<u64, RunView>,
    plans: BTreeMap<u64, plans::Plan>,
    /// Suggestions of Bots that wait for the user.
    reviews: Vec<super::reviews::Open>,
    /// What waits for the user in the plugins, by plugin.
    waiting: BTreeMap<&'static str, usize>,
    bot_drafts: Vec<first_run::BotDraft>,
    /// Mails that Bots wrote and that only the user sends.
    mail_drafts: Vec<super::connect::MailDraft>,
}

async fn state_of(pool: &RepoPool) -> MainChatState {
    let main = &pool.main_chats;
    let settings = pool.settings.read().await.clone();
    let mut chat = ChatStateResponse {
        chat_categories: settings.chat_categories.clone(),
        chat_groups: settings.chat_groups.clone(),
        bot_category_map: settings.bot_category_map.clone(),
        pinned_channel_ids: settings.pinned_channel_ids.clone(),
        messages: BTreeMap::new(),
        channel_budgets: BTreeMap::new(),
        bot_proposals: Vec::new(),
        channel_context_floor: BTreeMap::new(),
        action_proposals: Vec::new(),
    };
    // Proposals belong to a project, but the user decides on all of them in one place.
    for entry in pool.open_entries().await {
        let store = entry.state.chat_store.lock().await;
        chat.bot_proposals.extend(store.bot_proposals().iter().cloned());
        chat.action_proposals
            .extend(store.action_proposals().iter().cloned().map(|mut p| {
                p.repo_path = Some(entry.repo_path.clone());
                p
            }));
    }
    let data = main.data.lock().await;
    for (channel, store) in &data.chats {
        let messages = store.messages().get(channel).cloned().unwrap_or_default();
        let (driver, model, soft) = resolve_channel_driver_and_model(&settings, channel);
        let mut budget = compute_channel_budget(
            channel,
            &messages,
            store.channel_summary(channel),
            store.channel_token_usage(channel),
            &driver,
            &model,
            settings.context_compaction_threshold,
            soft,
            store.context_floor(channel),
        );
        let bots = channel_bots(&settings, channel).unwrap_or_default();
        let sessions = bots.iter().filter_map(|bot| {
            let session = data.index.sessions.get(&session_key(channel, bot))?;
            Some((session.size?, session.model == model_of(&settings, bot)))
        });
        // In a group every Bot has its own session; the fullest one matters.
        if let Some((size, same_model)) = sessions.max_by_key(|(size, _)| size.used) {
            budget.measure(size.used, size.window.filter(|_| same_model));
        }
        chat.channel_budgets.insert(channel.clone(), budget);
        let floor = store.context_floor(channel);
        if floor > 0 {
            chat.channel_context_floor.insert(channel.clone(), floor);
        }
        chat.messages.insert(channel.clone(), messages);
    }
    let live = main.live_views();
    let mut queued = BTreeMap::new();
    for (channel, turn) in main.live.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        let waiting = data.index.waiting.get(channel).into_iter().flatten();
        let ids: Vec<u64> = waiting.copied().filter(|id| !turn.answering.contains(id)).collect();
        if !ids.is_empty() {
            queued.insert(channel.clone(), ids);
        }
    }
    let now = now_ms();
    let shown: BTreeSet<u64> = data
        .chats
        .values()
        .flat_map(|store| store.messages().values().flatten())
        .flat_map(|m| m.runs.iter().copied())
        .collect();
    let kept = parcels_of(&pool.settings_path);
    let views = main.views.lock().unwrap_or_else(|e| e.into_inner());
    let runs = data
        .index
        .runs
        .values()
        // One that just ended may be open on a page although no message shows it, for example because
        // another device gave it.
        .filter(|run| !run.is_over() || shown.contains(&run.id) || run.updated_at_ms + JUST_ENDED_MS > now)
        .map(|run| {
            // Nobody looks after a task whose project is not open, for example after a restart.
            let view = views.get(&run.id).cloned().unwrap_or_else(|| run.archived_view(&kept));
            (run.id, view)
        })
        .collect();
    let reviews = match super::plugins::is_on(&pool.settings_path, super::plugins::REVIEW) {
        true => super::reviews::open(&pool.settings_path),
        false => Vec::new(),
    };
    let pending = reviews.iter().map(|r| r.pending).sum();
    MainChatState { chat, live, queued, runs, plans: data.index.plans.clone(), reviews, bot_drafts: data.index.bot_drafts.clone(), mail_drafts: super::connect::open_drafts(&pool.settings_path), waiting: [(super::plugins::REVIEW, pending)].into() }
}

/// What the app shows: the chats here and those of the paired devices.
async fn app_state(pool: &RepoPool) -> serde_json::Value {
    let mut state = serde_json::to_value(state_of(pool).await).unwrap_or_default();
    pool.main_chats.devices.add_chats(&mut state);
    state
}

pub(crate) async fn get_state(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
) -> Result<Response, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    Ok(Json(app_state(&pool).await).into_response())
}

pub(crate) async fn post_message(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path(channel_id): Path<String>,
    Json(req): Json<PostChatMessageRequest>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let message =
        accept(&pool, &channel_id, &req.content, req.attachments, None, req.device, req.card).await?;
    turn::wake(&pool, &channel_id);
    Ok(Json(serde_json::json!({ "ok": true, "user_message": message })))
}

/// Stores a message of the user for the next turn. Returns `None` for one that is known already.
async fn accept(
    pool: &RepoPool,
    channel_id: &str,
    content: &str,
    attachments: Vec<ChatAttachmentRef>,
    origin: Option<MessageOrigin>,
    device: Option<FromDevice>,
    pick: Option<CardPick>,
) -> Result<Option<ChatMessage>, HttpError> {
    if pool.shutting_down.load(Ordering::SeqCst) {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "server is shutting down".to_string()));
    }
    let bots = channel_bots(&*pool.settings.read().await, channel_id)?;
    if bots.is_empty() {
        return Err((StatusCode::CONFLICT, "no enabled Bot is in this chat".to_string()));
    }
    let content = content.trim();
    if content.is_empty() && attachments.is_empty() && pick.is_none() {
        return Err((StatusCode::BAD_REQUEST, "content must not be empty".to_string()));
    }
    if content.len() > MAX_CHAT_MESSAGE_BYTES || content.contains('\0') {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("content must be <= {MAX_CHAT_MESSAGE_BYTES} bytes without NUL bytes"),
        ));
    }
    if attachments.len() > MAX_CHAT_ATTACHMENTS_PER_MSG {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("too many attachments (max {MAX_CHAT_ATTACHMENTS_PER_MSG})"),
        ));
    }
    let main = pool.main_chats.clone();
    let attachments = attachments
        .iter()
        .map(|a| verify_attachment_metadata(&main.files, a))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let message = {
        let mut data = main.data.lock().await;
        let store = main.chat(&mut data, channel_id).map_err(internal)?;
        let known = store.messages().get(channel_id).into_iter().flatten();
        let again = |m: &ChatMessage| {
            (origin.is_some() && m.origin == origin) || (device.is_some() && m.device == device)
        };
        if known.into_iter().any(again) {
            return Ok(None);
        }
        let all = store.messages().get(channel_id).map(Vec::as_slice).unwrap_or_default();
        let pick = pick.or_else(|| origin.as_ref().and_then(|_| cards::by_number(all, content)));
        let mut content = content.to_string();
        if let Some(pick) = &pick {
            let asked = all.iter().find(|m| m.id == pick.message);
            let card = asked.and_then(|m| m.cards.get(pick.card));
            let card = card.ok_or_else(|| (StatusCode::NOT_FOUND, "gone".to_string()))?;
            if card.answer.is_some() {
                return Err((StatusCode::CONFLICT, "answered".to_string()));
            }
            content = cards::words_of(card, &pick.picks).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
            // In a group the answer is for the Bot that asked.
            let name = asked.map(|m| m.author_name.as_str()).unwrap_or_default();
            if channel_id.starts_with("group:") && !name.is_empty() {
                content = format!("@{name} {content}");
            }
        }
        let mut message = store.append_message_with_attachments(
            channel_id.to_string(),
            ChatRole::User,
            None,
            pool.human_principal.clone(),
            content,
            now_ms(),
            None,
            Vec::new(),
            Vec::new(),
            false,
            attachments,
        );
        message.origin = origin;
        message.device = device;
        if let Some(kept) = store.get_message_mut(message.id) {
            kept.clone_from(&message);
        }
        if let Some(pick) = pick {
            let card = store.get_message_mut(pick.message).and_then(|m| m.cards.get_mut(pick.card));
            if let Some(card) = card {
                card.answer = Some(cards::answered(&pick, message.id, now_ms()));
            }
        }
        store.save().map_err(internal)?;
        queue(&main, &mut data, channel_id, message.id)?;
        message
    };
    main.changed();
    Ok(Some(message))
}

fn queue(main: &MainChats, data: &mut MutexGuard<'_, Data>, channel: &str, id: u64) -> Result<(), HttpError> {
    let waiting = data.index.waiting.entry(channel.to_string()).or_default();
    waiting.push(id);
    main.save_index(data).map_err(internal)
}

/// Stops the running turn of a chat.
pub(crate) async fn stop_turn(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path(channel_id): Path<String>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let cancelled = pool.main_chats.cancel_turn(&channel_id);
    Ok(Json(serde_json::json!({ "ok": true, "cancelled": cancelled })))
}

/// Answers the messages again whose turn failed or was stopped.
pub(crate) async fn retry_turn(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path(channel_id): Path<String>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    channel_bots(&*pool.settings.read().await, &channel_id)?;
    let main = &pool.main_chats;
    {
        let mut data = main.data.lock().await;
        let store = main.chat(&mut data, &channel_id).map_err(internal)?;
        let ids = store.take_failed_turn(&channel_id).ok_or_else(|| {
            (StatusCode::CONFLICT, "there is nothing to try again".to_string())
        })?;
        store.save().map_err(internal)?;
        let waiting = data.index.waiting.entry(channel_id.clone()).or_default();
        let mut all: BTreeSet<u64> = waiting.drain(..).collect();
        all.extend(ids);
        waiting.extend(all);
        main.save_index(&mut data).map_err(internal)?;
    }
    main.changed();
    turn::wake(&pool, &channel_id);
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Changes what a chat remembers. The next turn starts a new session from what is left.
async fn change_context(
    pool: &RepoPool,
    channel_id: &str,
    change: impl FnOnce(&mut ChatStore) -> Result<ChatMessage, HttpError>,
) -> Result<ChatMessage, HttpError> {
    channel_bots(&*pool.settings.read().await, channel_id)?;
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    if main.busy.lock().unwrap_or_else(|e| e.into_inner()).contains(channel_id) {
        return Err((
            StatusCode::CONFLICT,
            format!("channel '{channel_id}' is still generating a reply; wait for it or stop it first"),
        ));
    }
    let store = main.chat(&mut data, channel_id).map_err(internal)?;
    let backup = store.clone();
    let message = change(store)?;
    save_chat_store_or_restore(store, backup)?;
    let prefix = format!("{channel_id}|");
    data.index.sessions.retain(|key, _| !key.starts_with(&prefix));
    main.save_index(&mut data).map_err(internal)?;
    drop(data);
    main.changed();
    Ok(message)
}

pub(crate) async fn reset_context(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<ResetContextRequest>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let command = req.command.trim().to_string();
    if !matches!(command.as_str(), "new" | "clear") {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("invalid command '{command}' (expected 'new' or 'clear')"),
        ));
    }
    let channel = req.channel_id.trim().to_string();
    let message = change_context(&pool, &channel, |store| {
        Ok(store.reset_context(&channel, &command, now_ms()))
    })
    .await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "reset_message": message,
        "chat_state": app_state(&pool).await,
    })))
}

pub(crate) async fn restore_context(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<RestoreContextRequest>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let channel = req.channel_id.trim().to_string();
    let message = change_context(&pool, &channel, |store| {
        let code = if store.get_message(req.message_id).is_some() {
            StatusCode::CONFLICT
        } else {
            StatusCode::NOT_FOUND
        };
        store
            .restore_context(&channel, req.message_id, now_ms())
            .map_err(|e| (code, e))
    })
    .await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "restored_message": message,
        "chat_state": app_state(&pool).await,
    })))
}

pub(crate) async fn compact(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<CompactChannelRequest>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let channel = req.channel_id.trim().to_string();
    let settings = pool.settings.read().await.clone();
    let mut done = None;
    let changed = change_context(&pool, &channel, |store| {
        let made = compact_store(store, &settings, &channel, req.force)
            .ok_or_else(|| (StatusCode::NO_CONTENT, String::new()))?;
        let message = made.message.clone();
        done = Some(made);
        Ok(message)
    })
    .await;
    match changed {
        // Nothing to fold is an answer, not a failure.
        Ok(_) | Err((StatusCode::NO_CONTENT, _)) => {}
        Err(e) => return Err(e),
    }
    let state = state_of(&pool).await;
    let budget = state.chat.channel_budgets.get(&channel).cloned();
    Ok(Json(serde_json::json!({
        "ok": true,
        "compacted": done.is_some(),
        "compacted_now": done.as_ref().map_or(0, |d| d.count),
        "tokens_before": done.as_ref().map_or(0, |d| d.tokens_before),
        "tokens_after": done.as_ref().map_or(0, |d| d.tokens_after),
        "summary": done.as_ref().map(|d| d.summary.clone()),
        "budget": budget,
        "chat_state": app_state(&pool).await,
    })))
}

pub(crate) async fn upload_attachment(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<ChatAttachmentRef>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    store_attachment(&pool.main_chats.files, &headers, body).await
}

pub(crate) async fn serve_attachment(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path(file): Path<String>,
) -> Response {
    if let Err(e) = crate::multi_repo::verify_pool_arbiter_request(&headers, &pool) {
        return e.into_response();
    }
    read_attachment(&pool.main_chats.files, &file)
}

/// `/remember`: saves a note and shows a card for it in the chat.
pub(crate) async fn remember(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path(bot_id): Path<String>,
    Json(req): Json<AppendBotMemoryRequest>,
) -> Result<Json<BotMemoryRecord>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let record = append_user_memory(&pool.settings_path, &bot_id, &req.note)?;
    if let Some(channel) = req.channel_id.as_deref().and_then(non_empty_trimmed) {
        validate_channel_id(&channel).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
        let main = &pool.main_chats;
        let mut data = main.data.lock().await;
        let store = main.chat(&mut data, &channel).map_err(internal)?;
        let event = ChatSystemEvent::Remembered { bot_id, note: req.note.trim().to_string() };
        store.append_system_event(channel, event, "Saved to memory.".to_string(), now_ms());
        // The note itself is saved, so a missing card must not fail the request.
        if let Err(e) = store.save() {
            tracing::warn!(error = %e, "failed to store the card of a saved note");
        }
        drop(data);
        main.changed();
    }
    Ok(Json(record))
}

/// Addresses of the open projects that have a remote, by folder.
pub(crate) async fn list_remotes(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
) -> Result<Json<BTreeMap<String, String>>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let paths = pool.repo_paths().await;
    let read = move || {
        let known = paths.into_iter().filter_map(|p| Some((p.clone(), code::remote_of(FsPath::new(&p))?)));
        // A password in an address is nobody's business.
        known.map(|(p, url)| (p, url.split_once("://").map_or(url.clone(), |(_, r)| r.rsplit_once('@').map_or(r, |(_, r)| r).to_string()))).collect()
    };
    tokio::task::spawn_blocking(read).await.map(Json).map_err(|e| internal(e.to_string()))
}

/// Watches the tasks of all main chats until the server stops.
pub(crate) async fn run(pool: RepoPool) {
    import::import_old_chats(&pool).await;
    tokio::join!(
        runs::watch(pool.clone()),
        linear::run(pool.clone()),
        devices::run(pool.clone()),
        im::run(pool)
    );
}

#[cfg(test)]
mod plugin_tests;
#[cfg(test)]
mod skill_tests;
#[cfg(test)]
pub(in crate::server) mod tests;
