//! Runs the turns of a main chat, one at a time per channel.

use ade_harness::{ActorHandler, DriverRole, TurnStartSpec};

use super::super::turn_watch::TurnWatch;
use super::*;
use crate::memory_provenance::MemoryAuthor;

/// Earlier messages that a new session is given.
const HISTORY_MESSAGES: usize = 24;
const HISTORY_CHARS: usize = 12_000;
const HISTORY_MESSAGE_CHARS: usize = 1_500;
const MAX_ACTIVITY_CHARS: usize = 200;

/// What the next turn of a channel answers.
struct Work {
    messages: Vec<ChatMessage>,
    reports: Vec<u64>,
}

pub(super) struct TurnResult {
    pub(super) text: String,
    size: Option<ContextSize>,
    session: Option<SessionRef>,
    tokens: Option<u64>,
}

pub(super) struct TurnError {
    /// `rate_limited`, `auth_expired`, `start_failed`, `stopped` or `failed`.
    reason: &'static str,
    detail: String,
    /// The harness did something before it failed, so the same prompt must not run again unasked.
    acted: bool,
    /// How long the engine asked to wait.
    pub(super) wait_ms: Option<u64>,
}

/// Starts the loop of a channel unless it runs already.
pub(super) fn wake(pool: &RepoPool, channel_id: &str) {
    let main = &pool.main_chats;
    let mut busy = main.busy.lock().unwrap_or_else(|e| e.into_inner());
    if !busy.insert(channel_id.to_string()) {
        return;
    }
    drop(busy);
    let (pool, channel) = (pool.clone(), channel_id.to_string());
    tokio::spawn(async move {
        while let Some(work) = next_work(&pool, &channel).await {
            answer(&pool, &channel, work).await;
            pool.main_chats.changed();
        }
        pool.main_chats.changed();
    });
}

/// Takes everything that waits. The channel counts as idle once this returns `None`.
async fn next_work(pool: &RepoPool, channel_id: &str) -> Option<Work> {
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    let ids: BTreeSet<u64> = data
        .index
        .waiting
        .get(channel_id)
        .map(|ids| ids.iter().copied().collect())
        .unwrap_or_default();
    let mut reports = data.index.reports.get(channel_id).cloned().unwrap_or_default();
    let mut messages: Vec<ChatMessage> = data
        .chats
        .get(channel_id)
        .and_then(|s| s.messages().get(channel_id))
        .into_iter()
        .flatten()
        .filter(|m| ids.contains(&m.id))
        .cloned()
        .collect();
    // Other people read the answer in a group, so a turn for it takes up nothing else.
    let room = |m: &ChatMessage| m.origin.as_ref().and_then(|o| o.room.clone());
    if let Some(first) = messages.first().map(room) {
        let same = messages.iter().take_while(|m| room(m) == first).count();
        messages.truncate(same);
        if first.is_some() {
            reports.clear();
        }
    }
    let stop = pool.shutting_down.load(Ordering::SeqCst);
    if stop || (messages.is_empty() && reports.is_empty()) {
        if !stop && !ids.is_empty() {
            data.index.waiting.remove(channel_id);
            let _ = main.save_index(&mut data);
        }
        // Still under the data lock: a message stored after this finds the channel idle.
        main.busy.lock().unwrap_or_else(|e| e.into_inner()).remove(channel_id);
        return None;
    }
    Some(Work { messages, reports })
}

async fn answer(pool: &RepoPool, channel_id: &str, work: Work) {
    let settings = pool.settings.read().await.clone();
    let installed = pool.installed_clis.read().await.clone();
    let bots = channel_bots(&settings, channel_id).unwrap_or_default();
    let speakers = if work.messages.is_empty() {
        let data = pool.main_chats.data.lock().await;
        let owner = work.reports.iter().find_map(|id| data.index.runs.get(id));
        let owner = owner.and_then(|r| bots.iter().find(|b| b.id == r.bot_id));
        owner.or(bots.first()).cloned().into_iter().collect()
    } else {
        let text: Vec<&str> = work.messages.iter().map(|m| m.content.as_str()).collect();
        addressed_bots(&bots, &installed, &text.join("\n"))
    };
    let message_ids: Vec<u64> = work.messages.iter().map(|m| m.id).collect();
    let reports = runs::take_reports(pool, channel_id, &work.reports).await;
    if speakers.is_empty() || (message_ids.is_empty() && reports.is_empty()) {
        finish(pool, channel_id, &message_ids).await;
        return;
    }
    for (n, bot) in speakers.iter().enumerate() {
        let reports = if n == 0 { reports.as_slice() } else { &[] };
        let mut places: BTreeSet<_> = origins(&work.messages).filter(|o| o.room.is_none()).map(|o| o.via).collect();
        let rooms: BTreeSet<_> = origins(&work.messages).filter_map(|o| Some((o.via, o.room.clone()?))).collect();
        places.extend(reports.iter().filter_map(|r| r.via));
        if !reports.is_empty() {
            places.extend(pool.main_chats.im.wanting_reports(&bot.id));
        }
        let (outcome, switched) =
            run_with_stand_ins(pool, &settings, &installed, channel_id, bot, &work.messages, reports, &places)
                .await;
        if pool.shutting_down.load(Ordering::SeqCst) {
            // Everything stays waiting, so the next start answers it.
            runs::put_back(pool, channel_id, reports).await;
            return;
        }
        let (text, made, failure) = match outcome {
            Ok((text, made)) => (text, made, None),
            Err((e, made)) => (String::new(), Made { cards: Vec::new(), ..made }, Some(e)),
        };
        let said = (!places.is_empty() || !rooms.is_empty()).then(|| {
            let asked: Vec<&str> = work.messages.iter().map(|m| m.content.as_str()).collect();
            let words = im::Words::pick(&settings, &asked.join("\n"));
            let note = match &switched {
                Some(ChatSystemEvent::EngineSwitched { from, to, until_ms, exact }) => {
                    format!("{}\n\n", words.switched(engine_name(from), engine_name(to), *until_ms, *exact))
                }
                _ => String::new(),
            };
            let speak = |numbers: bool| {
                let answer = spoken_answer(words, &text, reports, !message_ids.is_empty(), &made, &failure, numbers);
                format!("{note}{answer}")
            };
            (speak(true), speak(false), made.cards.clone())
        });
        if let Some(event) = switched {
            let mut data = pool.main_chats.data.lock().await;
            if let Ok(store) = pool.main_chats.chat(&mut data, channel_id) {
                store.append_system_event(channel_id.to_string(), event, String::new(), now_ms());
            }
        }
        let stored = store_answer(pool, channel_id, bot, &message_ids, reports, text, made, failure).await;
        if let Some((numbered, plain, cards)) = said {
            let choices = choices_of(pool, stored, &cards, reports).await;
            let to = places.iter().map(|p| (*p, None)).chain(rooms.iter().map(|(p, room)| (*p, Some(room.clone()))));
            for (place, room) in to {
                // The result of a task goes to the user alone.
                let letter = match pool.main_chats.im.has_buttons(place, &bot.id) && !choices.is_empty() {
                    true => im::Letter { text: plain.clone(), choices: choices.clone(), room, ..Default::default() },
                    false => im::Letter { text: numbered.clone(), room, ..Default::default() },
                };
                let headline = headline_of(reports).filter(|_| letter.room.is_none());
                pool.main_chats.im.post(place, &bot.id, im::Letter { headline, ..letter });
            }
        }
    }
    finish(pool, channel_id, &message_ids).await;
}

/// Runs a turn. When the quota of the engine is used up, the next one of the user's chain takes it
/// over. Also returns what the chat has to be told about that.
#[allow(clippy::too_many_arguments)]
async fn run_with_stand_ins(
    pool: &RepoPool,
    settings: &UserSettings,
    installed: &[String],
    channel_id: &str,
    bot: &BotProfile,
    messages: &[ChatMessage],
    reports: &[runs::Report],
    places: &BTreeSet<im::MessengerKind>,
) -> (Outcome, Option<ChatSystemEvent>) {
    let limits = Limits::of(&pool.settings_path);
    let own = canonical_driver_id(&bot.driver).to_string();
    let mut cut_off = false;
    loop {
        let stand_in = limits::stand_in(settings, installed, &limits, bot, now_ms());
        let speaker = stand_in.as_ref().unwrap_or(bot);
        let driver = canonical_driver_id(&speaker.driver).to_string();
        let mut with = settings.clone();
        if let Some(b) = with.bots.iter_mut().find(|b| b.id == bot.id) {
            b.clone_from(speaker);
        }
        let outcome =
            run_turn(pool, &with, channel_id, speaker, messages, reports, places, cut_off).await;
        match &outcome {
            Err((e, made)) if e.reason == "rate_limited" => {
                let noted = limits.note(&driver, &e.detail, e.wait_ms, now_ms());
                // Tasks that the turn started must not be started again.
                let again = noted.is_some() && made.runs.is_empty();
                if again && limits::stand_in(settings, installed, &limits, bot, now_ms()).is_some() {
                    cut_off |= e.acted;
                    continue;
                }
            }
            Ok(_) => limits.clear(&driver),
            Err(_) => {}
        }
        let news = match (&outcome, limits.until(&own, now_ms())) {
            (Ok(_), Some(until_ms)) if driver != own && limits.tell(&own, channel_id) => {
                let known = limits.current(now_ms());
                let exact = known.iter().any(|(d, l)| *d == own && l.exact);
                Some(ChatSystemEvent::EngineSwitched { from: own, to: driver, until_ms, exact })
            }
            _ => None,
        };
        return (outcome, news);
    }
}

pub(super) fn engine_name(driver: &str) -> &str {
    match driver {
        "claude" => "Claude",
        "codex" => "Codex",
        "agy" => "Antigravity",
        "opencode" => "OpenCode",
        "pi" => "Pi",
        "dsh" => "DeepSeek Harness",
        "openai_api" => "OpenAI API",
        "anthropic_api" => "Anthropic API",
        "gemini_api" => "Gemini API",
        "deepseek_api" => "DeepSeek API",
        other => ade_harness::acp_engine(other).map_or(other, |e| &e.name),
    }
}

fn origins(messages: &[ChatMessage]) -> impl Iterator<Item = &MessageOrigin> + '_ {
    messages.iter().filter_map(|m| m.origin.as_ref())
}

/// What the user can choose with a button: an option of a card, or an answer that a task waits for.
async fn choices_of(pool: &RepoPool, stored: Option<u64>, cards: &[ChatCard], reports: &[runs::Report]) -> Vec<im::Choice> {
    let asks = cards.iter().enumerate().find(|(_, c)| cards::asks(c));
    if let (Some(message), Some((at, card))) = (stored, asks) {
        return cards::buttons(card, message, at);
    }
    match reports {
        [one] if one.status == runs::RunStatus::NeedsYou => devices::phone::choices(pool, one.run_id).await,
        _ => Vec::new(),
    }
}

/// The card about one task says at its top which one, and in which state it is.
fn headline_of(reports: &[runs::Report]) -> Option<im::Headline> {
    let [one] = reports else { return None };
    let color = match one.status {
        runs::RunStatus::Done => "green",
        runs::RunStatus::NeedsYou => "orange",
        runs::RunStatus::Failed => "red",
        _ => "grey",
    };
    Some(im::Headline { title: one.title.clone(), color: color.to_string() })
}

/// What a messenger is sent for a turn. The app shows more, such as task cards and a retry button.
fn spoken_answer(
    words: im::Words,
    text: &str,
    reports: &[runs::Report],
    asked: bool,
    made: &Made,
    failure: &Option<TurnError>,
    // Without buttons, a number chooses.
    numbers: bool,
) -> String {
    let mut text = strip_turn_trailer(text).trim().to_string();
    for card in &made.cards {
        text = format!("{text}\n\n{}", card.text).trim().to_string();
        if numbers && cards::asks(card) {
            text = format!("{text}\n\n{}", words.choose());
        }
    }
    match failure {
        None if !text.is_empty() => text,
        None if !made.runs.is_empty() => words.started().to_string(),
        None => words.failure("failed").to_string(),
        Some(e) => {
            let mut parts = Vec::new();
            if !reports.is_empty() {
                parts.push(runs::plain_report(reports));
            }
            if asked {
                parts.push(words.failure(e.reason).to_string());
            }
            parts.join("\n\n")
        }
    }
}

/// Marks messages as answered.
async fn finish(pool: &RepoPool, channel_id: &str, message_ids: &[u64]) {
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    if let Some(waiting) = data.index.waiting.get_mut(channel_id) {
        waiting.retain(|id| !message_ids.contains(id));
        if waiting.is_empty() {
            data.index.waiting.remove(channel_id);
        }
    }
    if let Err(e) = main.save_index(&mut data) {
        tracing::error!(error = %e, "failed to save the main chat index");
    }
}

#[allow(clippy::too_many_arguments)]
async fn store_answer(
    pool: &RepoPool,
    channel_id: &str,
    bot: &BotProfile,
    message_ids: &[u64],
    reports: &[runs::Report],
    text: String,
    Made { runs: mut touched, cards }: Made,
    failure: Option<TurnError>,
) -> Option<u64> {
    let main = &pool.main_chats;
    let text = strip_turn_trailer(&text);
    // The user hears about a task even when the Bot cannot answer.
    let text = match &failure {
        Some(_) if !reports.is_empty() => runs::plain_report(reports),
        _ => text,
    };
    for report in reports {
        if !touched.contains(&report.run_id) {
            touched.push(report.run_id);
        }
    }
    let mut data = main.data.lock().await;
    let store = match main.chat(&mut data, channel_id) {
        Ok(store) => store,
        Err(e) => {
            tracing::error!(error = %e, "failed to store the answer of a Bot");
            return None;
        }
    };
    let mut stored = None;
    if !text.trim().is_empty() || !touched.is_empty() || !cards.is_empty() {
        let message = store.append_message(
            channel_id.to_string(),
            ChatRole::Bot,
            Some(bot.id.clone()),
            bot.name.clone(),
            text.trim().to_string(),
            now_ms(),
            None,
            Vec::new(),
            Vec::new(),
            false,
        );
        stored = Some(message.id);
        if let Some(m) = store.get_message_mut(message.id) {
            m.runs = touched;
            m.cards = cards;
            m.typed = first_run::shows_around(&pool.settings_path, &bot.id);
        }
    } else if failure.is_none() {
        // Silence would look like a lost message.
        store.append_system_event(
            channel_id.to_string(),
            ChatSystemEvent::TurnFailed {
                reason: "failed".to_string(),
                detail: String::new(),
                message_ids: message_ids.to_vec(),
                driver: canonical_driver_id(&bot.driver).to_string(),
            },
            String::new(),
            now_ms(),
        );
    }
    if let Some(e) = failure.filter(|_| !message_ids.is_empty()) {
        store.append_system_event(
            channel_id.to_string(),
            ChatSystemEvent::TurnFailed {
                reason: e.reason.to_string(),
                detail: e.detail,
                message_ids: message_ids.to_vec(),
                driver: canonical_driver_id(&bot.driver).to_string(),
            },
            String::new(),
            now_ms(),
        );
    }
    if let Err(e) = store.save() {
        tracing::error!(error = %e, "failed to save a main chat");
    } else if main.replies.receiver_count() > 0 {
        if let Some(reply) = stored.and_then(|id| store.get_message(id)) {
            let _ = main.replies.send(Arc::new(reply.clone()));
        }
    }
    stored
}

/// Removes the outcome block that some harnesses still add from habit.
fn strip_turn_trailer(text: &str) -> String {
    match text.find("```tomo-turn-outcome") {
        Some(at) => text[..at].trim_end().to_string(),
        None => text.to_string(),
    }
}

/// What a turn leaves behind besides its words.
#[derive(Default)]
struct Made {
    /// Tasks that it started or continued.
    runs: Vec<u64>,
    cards: Vec<ChatCard>,
}

type Outcome = Result<(String, Made), (TurnError, Made)>;

#[allow(clippy::too_many_arguments)]
async fn run_turn(
    pool: &RepoPool,
    settings: &UserSettings,
    channel_id: &str,
    bot: &BotProfile,
    messages: &[ChatMessage],
    reports: &[runs::Report],
    places: &BTreeSet<im::MessengerKind>,
    cut_off: bool,
) -> Outcome {
    let main = pool.main_chats.clone();
    let key = session_key(channel_id, bot);
    let cancel = Arc::new(AtomicBool::new(false));
    let live = Live {
        bot_id: bot.id.clone(),
        started_at_ms: now_ms(),
        activity: String::new(),
        answering: messages.iter().map(|m| m.id).collect(),
        cancel: cancel.clone(),
    };
    main.live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(channel_id.to_string(), live);
    main.changed();
    let _live = OnDrop(Some({
        let (main, channel) = (main.clone(), channel_id.to_string());
        move || {
            main.live.lock().unwrap_or_else(|e| e.into_inner()).remove(&channel);
        }
    }));

    let mut previous = {
        let data = main.data.lock().await;
        let sessions = &data.index.sessions;
        let mut own = sessions.get(&key).cloned().unwrap_or_default();
        // Another engine of this Bot went on with the chat, so this session missed a part of it.
        let person = format!("{channel_id}|{}|", bot.id);
        let others = sessions.iter().filter(|(k, _)| k.starts_with(&person) && **k != key);
        if others.map(|(_, s)| s.seen).max() > Some(own.seen) {
            own.session = None;
        }
        own
    };
    previous.tainted |= reports.iter().any(|r| r.tainted);
    let outside = Arc::new(AtomicBool::new(false));
    let touched = Arc::new(std::sync::Mutex::new(Vec::new()));
    let cards = Arc::new(std::sync::Mutex::new(Vec::new()));
    let taken = || Made {
        runs: std::mem::take(&mut *touched.lock().unwrap_or_else(|e| e.into_inner())),
        cards: std::mem::take(&mut *cards.lock().unwrap_or_else(|e| e.into_inner())),
    };

    let mut result = Err(TurnError {
        reason: "failed",
        detail: String::new(),
        acted: false,
        wait_ms: None,
    });
    let mut home = None;
    let in_group = origins(messages).any(|o| o.room.is_some());
    let read_in: BTreeSet<_> = places.iter().copied().chain(origins(messages).map(|o| o.via)).collect();
    let open_tasks = runs::open_tasks(pool, channel_id, reports).await;
    // A session that the harness no longer knows is replaced by a new one, once.
    for fresh in [previous.session.is_none(), true] {
        let context = match BotContext::load(pool, bot) {
            Ok(c) => c,
            Err(e) => {
                result = Err(TurnError { reason: "start_failed", detail: e, acted: false, wait_ms: None });
                break;
            }
        };
        let trust = if previous.tainted { TrustLevel::UntrustedExternal } else { context.trust };
        let auth = TurnAuth {
            channel_id: channel_id.to_string(),
            bot_id: bot.id.clone(),
            trust,
            via: origins(messages).next().map(|o| o.via).or(reports.iter().find_map(|r| r.via)),
            touched: touched.clone(),
            outside: outside.clone(),
            asked: messages.iter().map(|m| m.id).collect(),
            cards: cards.clone(),
        };
        let resume = if fresh { None } else { previous.session.clone() };
        let show_context = fresh || previous.context != context.digest;
        let prompt = {
            let data = main.data.lock().await;
            let store = data.chats.get(channel_id);
            build_prompt(&main, store, channel_id, bot, &previous, fresh, messages, reports)
        };
        let taken_over = if cut_off { CUT_OFF_NOTE } else { "" };
        let prompt = format!("{taken_over}{open_tasks}{}{prompt}", im::place_note(&read_in, in_group));
        let block = if show_context { context.block.as_str() } else { "" };
        previous.context = context.digest.clone();
        let run = Run { pool, settings, bot, auth, cancel: &cancel, channel_id, looks: false };
        let resumed = resume.is_some();
        result = run.go(&context, block, &prompt, resume).await;
        home = Some((context, trust));
        match &result {
            Err(e) if resumed && !e.acted && e.reason == "failed" => {}
            _ => break,
        }
    }
    previous.tainted |= outside.load(Ordering::SeqCst);
    if let Some((context, trust)) = home {
        let trust = if previous.tainted { TrustLevel::UntrustedExternal } else { trust };
        context.record_writes(&bot.id, trust);
        if trust != TrustLevel::UntrustedExternal {
            context.show_new_soul(pool, &bot.id).await;
        }
    }

    let newest = messages.iter().map(|m| m.id).max();
    let mut data = main.data.lock().await;
    let entry = data.index.sessions.entry(key).or_default();
    entry.tainted = previous.tainted;
    match result {
        Ok(done) => {
            entry.session = done.session;
            entry.size = done.size;
            entry.model = model_of(settings, bot);
            entry.context = previous.context;
            entry.seen = newest.unwrap_or(entry.seen).max(entry.seen);
            if let Some(tokens) = done.tokens {
                if let Ok(store) = main.chat(&mut data, channel_id) {
                    store.add_channel_token_usage(channel_id, tokens, 0);
                }
            }
            let _ = main.save_index(&mut data);
            Ok((done.text, taken()))
        }
        Err(e) => {
            // A stopped or failed turn may be half in the session, so the next one starts anew from
            // the visible history.
            entry.session = None;
            entry.size = None;
            entry.context.clear();
            let _ = main.save_index(&mut data);
            Err((e, taken()))
        }
    }
}

const CUT_OFF_NOTE: &str = "<taken_over>\nFrom Tomo: another engine began to answer this and was cut off when its quota ran out. It may have done a part already. Check that before you do something that must not happen twice.\n</taken_over>\n\n";

struct OnDrop<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

/// Persona and memory of a Bot, and the folder its main chat runs in.
pub(super) struct BotContext {
    store: BotWorkspaceStore,
    dir: PathBuf,
    pub(super) block: String,
    digest: String,
    trust: TrustLevel,
    before: Option<MemorySnapshot>,
    soul: String,
}

impl BotContext {
    pub(super) fn load(pool: &RepoPool, bot: &BotProfile) -> Result<Self, String> {
        let store = BotWorkspaceStore::from_settings_path(&pool.settings_path)?;
        let persona = Some(bot.persona_prompt.as_str());
        let dir = store.ensure_workspace(&bot.id, persona)?;
        let read = |file: &str, persona: Option<&str>| {
            let found = store.read_file(&bot.id, file, persona).ok();
            found.and_then(|f| f.content).unwrap_or_default()
        };
        let soul = read("SOUL.md", persona);
        let memory = read("MEMORY.md", None);
        let prefs = read("USER.md", None);
        let trust = [("SOUL.md", &soul), ("MEMORY.md", &memory), ("USER.md", &prefs)]
            .into_iter()
            .filter_map(|(file, text)| store.memory_trust(&bot.id, file, text))
            .fold(TrustLevel::InternalDerived, TrustLevel::min_trust);
        let block = format!(
            "Your name is {0}. If SOUL.md names you differently, use {0}. Your role in the team: {1}.\n\n{2}",
            bot.name,
            if bot.role.is_empty() { "none given" } else { &bot.role },
            format_bot_context_prompt(&soul, &memory, &prefs, Some(&dir))
        );
        let digest = hex::encode(Sha256::digest(block.as_bytes()));
        let before = store.snapshot_memory(&bot.id).ok();
        Ok(Self { store, dir, block, digest, trust, before, soul })
    }

    /// The Bot may edit its `SOUL.md` itself. The settings then show the new text.
    async fn show_new_soul(&self, pool: &RepoPool, bot_id: &str) {
        let read = self.store.read_file(bot_id, "SOUL.md", None).ok();
        let Some(now) = read.and_then(|f| f.content) else { return };
        if now == self.soul || now.trim().is_empty() {
            return;
        }
        let Some(entry) = pool.open_entries().await.into_iter().next() else { return };
        if let Err(e) = team::adopt_persona(&entry.state, bot_id, &now).await {
            tracing::warn!(bot_id, error = %e, "the settings show old instructions of a Bot");
        }
    }

    fn record_writes(&self, bot_id: &str, trust: TrustLevel) {
        let Some(before) = &self.before else { return };
        let author = MemoryAuthor::Attempt {
            attempt_id: AttemptId(0),
            repo_instance_id: "main-chat".to_string(),
            execution_trust: trust,
        };
        if let Err(e) = self.store.record_attempt_writes(bot_id, before, &author) {
            tracing::warn!(bot_id, error = %e, "bot files written in the main chat stay untrusted");
        }
    }
}

fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

/// Words of one message with its files.
fn message_text(main: &MainChats, m: &ChatMessage) -> String {
    let files = format_attachments_prompt_block(&main.files, &m.attachments);
    format!("{}{files}", m.content)
}

#[allow(clippy::too_many_arguments)]
fn build_prompt(
    main: &MainChats,
    store: Option<&ChatStore>,
    channel_id: &str,
    bot: &BotProfile,
    session: &ChatSession,
    fresh: bool,
    messages: &[ChatMessage],
    reports: &[runs::Report],
) -> String {
    let group = channel_id.starts_with("group:");
    let new: BTreeSet<u64> = messages.iter().map(|m| m.id).collect();
    let first_new = new.first().copied().unwrap_or(u64::MAX);
    let mut out = String::new();
    if let Some(store) = store {
        let floor = store.context_floor(channel_id);
        let from = if fresh { floor } else { session.seen.max(floor) };
        // A running session knows its own words; it only missed what others wrote in a group.
        let earlier: Vec<&ChatMessage> = store
            .messages()
            .get(channel_id)
            .into_iter()
            .flatten()
            .filter(|m| m.id > from && m.id < first_new && m.system_event.is_none())
            .filter(|m| fresh || (group && m.bot_id.as_deref() != Some(&bot.id)))
            .collect();
        if fresh {
            if let Some(summary) = store.channel_summary(channel_id) {
                out.push_str(&format!("<earlier_summary>\n{}\n</earlier_summary>\n\n", summary.summary));
            }
        }
        let stopped = store.stopped_messages(channel_id);
        let mut lines = Vec::new();
        let mut used = 0;
        for m in earlier.iter().rev().take(HISTORY_MESSAGES) {
            let who = if m.role == ChatRole::User { "User" } else { m.author_name.as_str() };
            let note = if stopped.contains(&m.id) {
                " [The user stopped your answer to this. Do not take it up again unless asked.]"
            } else {
                ""
            };
            let line = format!("{who}: {}{note}\n", clip(&m.words(), HISTORY_MESSAGE_CHARS));
            used += line.chars().count();
            if used > HISTORY_CHARS {
                break;
            }
            lines.push(line);
        }
        lines.reverse();
        if !lines.is_empty() {
            out.push_str(&format!("<earlier_messages>\n{}</earlier_messages>\n\n", lines.concat()));
        }
    }
    if !reports.is_empty() {
        out.push_str(&runs::report_prompt(reports));
        out.push('\n');
    }
    for m in messages {
        let text = message_text(main, m);
        if group {
            out.push_str(&format!("User: {text}\n\n"));
        } else {
            out.push_str(&format!("{text}\n\n"));
        }
    }
    out.trim_end().to_string()
}

pub(super) struct Run<'a> {
    pub(super) pool: &'a RepoPool,
    pub(super) settings: &'a UserSettings,
    pub(super) bot: &'a BotProfile,
    pub(super) auth: TurnAuth,
    pub(super) cancel: &'a AtomicBool,
    pub(super) channel_id: &'a str,
    /// Only asks what fills the session. It changes nothing and is not shown as a turn.
    pub(super) looks: bool,
}

impl Run<'_> {
    pub(super) async fn go(
        &self,
        context: &BotContext,
        context_block: &str,
        prompt: &str,
        resume: Option<SessionRef>,
    ) -> Result<TurnResult, TurnError> {
        let fail = |detail: String| TurnError { reason: "start_failed", detail, acted: false, wait_ms: None };
        let main = self.pool.main_chats.clone();
        let driver = canonical_driver_id(&self.bot.driver).to_string();
        let token = generate_session_token();
        main.tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(token.clone(), self.auth.clone());
        let _token = OnDrop(Some({
            let (main, token) = (main.clone(), token.clone());
            move || {
                main.tokens.lock().unwrap_or_else(|e| e.into_inner()).remove(&token);
            }
        }));
        if driver == "mock" {
            tokio::time::sleep(Duration::from_millis(30)).await;
            return Ok(TurnResult {
                text: format!("[mock] {prompt}"),
                size: None,
                session: None,
                tokens: Some(0),
            });
        }

        let is_api = ApiVendor::from_driver_id(&driver).is_some();
        let port = crate::multi_repo::team_bridge_port().unwrap_or(self.pool.bound_port);
        let base = format!("http://127.0.0.1:{port}/api/v1/internal/main/{token}");
        let mut specs = self.settings.mcp_specs_for_bot(Some(&self.bot.id));
        let kit = super::super::skills::kit(&self.pool.settings_path, self.settings, Some(&self.bot.id));
        specs.extend(kit.servers);
        let (connectors, connected) =
            super::super::connect::servers(&self.pool.settings_path, Some(&self.bot.id), port, &specs);
        specs.extend(connectors);
        let mut extra_env = BTreeMap::new();
        extra_env.insert(
            "TOMO_BOT_HOME".to_string(),
            context.dir.to_string_lossy().into_owned(),
        );
        super::super::connect::by_shell(connected.as_ref(), &driver, &mut extra_env);
        // Codex keeps to the helper, with which it was tried out.
        let uses_mcp = is_api || (driver != "codex" && ade_harness::takes_mcp_servers(&driver));
        if uses_mcp {
            specs.push(McpServerSpec {
                id: ade_harness::TEAM_SERVER_ID.to_string(),
                name: "Tomo".to_string(),
                transport: McpTransport::Http,
                command: String::new(),
                args: Vec::new(),
                url: format!("{base}/mcp"),
                env: BTreeMap::new(),
            });
        } else {
            let helper = team::materialize_helper()
                .ok_or_else(|| fail("the Tomo tools are not available".to_string()))?;
            extra_env.insert("TOMO_TEAM".to_string(), helper.to_string_lossy().into_owned());
            extra_env.insert("TOMO_TEAM_URL".to_string(), format!("{base}/tool"));
            extra_env.insert("TOMO_TEAM_REPO".to_string(), String::new());
        }
        let mut mcp_config_path = None;
        let mut _mcp_guard = None;
        if ade_harness::takes_mcp_servers(&driver) && !specs.is_empty() {
            let path = std::env::temp_dir().join(format!(
                "tomo-mcp-{}-main-{}.json",
                std::process::id(),
                generate_csp_nonce()
            ));
            write_mcp_config_json(&path, &specs).map_err(fail)?;
            _mcp_guard = Some(TempMcpConfigGuard { path: path.clone() });
            mcp_config_path = Some(path);
        }

        ensure_settings_config_dir(&self.pool.settings_path).map_err(fail)?;
        let mut denied_read_paths = canonical_settings_deny_paths(&self.pool.settings_path);
        for entry in self.pool.open_entries().await {
            denied_read_paths.push(entry.state_dir.clone());
        }
        let tier = parse_sandbox_tier(&default_chat_sandbox_tier(&self.bot.sandbox_tier, false))
            .map_err(|(_, e)| fail(e))?;
        let sandbox = select_admitted_sandbox(tier, self.auth.trust).map_err(|(_, e)| fail(e))?;
        let (binary_override, keep_user_mcp, auto_system_proxy, proxy_env_overrides) =
            driver_overrides_from_settings(self.settings, &driver);
        let (model, reasoning_effort) =
            bot_model_for_driver(self.settings, Some(&self.bot.id), &driver);
        let mut guide = tools::guide(!uses_mcp, self.channel_id.starts_with("group:"));
        guide.extend(first_run::guide(&context.dir));
        guide.push_str(&super::super::connect::prompt(&self.pool.settings_path, Some(&self.bot.id), &driver));
        guide.push_str(&kit.prompt);
        let mut extra_writable_paths = vec![context.dir.clone()];
        if self.auth.trust != TrustLevel::UntrustedExternal {
            extra_writable_paths.extend(kit.writable);
        }
        let spec = TurnStartSpec {
            attempt_id: AttemptId(0),
            epoch: AttemptEpoch(0),
            turn_id: TurnId(0),
            work_dir: context.dir.clone(),
            prompt: match self.looks {
                true => ade_harness::CLAUDE_CONTEXT_PROMPT.to_string(),
                false => format!("{context_block}{guide}{prompt}"),
            },
            role: DriverRole::Coder,
            resume,
            sandbox_tier: sandbox.tier(),
            kernel_port: Some(self.pool.bound_port),
            denied_read_paths,
            extra_writable_paths,
            read_only_paths: crate::memory::library_dirs(&self.pool.settings_path),
            binary_override,
            keep_user_mcp,
            auto_system_proxy,
            proxy_env_overrides,
            mcp_config_path,
            extra_env,
            model,
            reasoning_effort,
        };
        let iso = sandbox.capabilities();
        let started = if is_api {
            build_api_turn_config(self.settings, &driver, Some(&self.bot.id), None, true, specs)
                .map_err(ade_harness::HarnessError::Driver)
                .and_then(|cfg| DirectApiDriver::new().start_api_turn(&spec, ApiTurnConfig { readable_paths: kit.readable, ..cfg }))
        } else {
            start_cli_turn(&driver, iso, &spec, sandbox)
        };
        let handler = started.map_err(|e| fail(e.to_string()))?;
        self.follow(handler).await
    }

    async fn follow(&self, mut handler: Box<dyn ActorHandler>) -> Result<TurnResult, TurnError> {
        let mut watch = TurnWatch::new(u64::MAX / 2, &self.settings.automation);
        let mut reason = "failed";
        // Words of the engine about a limit, such as the time when it ends.
        let mut limit = String::new();
        let mut wait_ms = None;
        let mut acted = false;
        let mut ended: Option<(Option<i32>, String)> = None;
        let mut stuck = None;
        while ended.is_none() {
            stuck = watch.stuck(handler.as_ref());
            if stuck.is_some()
                || self.cancel.load(Ordering::SeqCst)
                || self.pool.shutting_down.load(Ordering::SeqCst)
            {
                break;
            }
            while let Some(event) = handler.poll_domain_event() {
                watch.observe(&event.payload);
                match event.payload {
                    ActorEvent::ProgressUpdated { summary, .. } => {
                        acted |= ["[tool", "[cmd", "[assistant"]
                            .iter()
                            .any(|p| summary.trim_start().starts_with(p));
                        self.show(&summary);
                    }
                    ActorEvent::RateLimitedOrOffline { auth_expired, reason: words, retry_after_ms } => {
                        reason = if auth_expired { "auth_expired" } else { "rate_limited" };
                        limit = words;
                        wait_ms = retry_after_ms.or(wait_ms);
                    }
                    ActorEvent::TurnTerminated { exit_code, summary, .. } => {
                        ended = Some((exit_code, summary));
                        break;
                    }
                    _ => {}
                }
            }
            if ended.is_none() {
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
        }
        if ended.is_none() {
            let _ = handler.cancel_turn();
        }
        for _ in 0..60 {
            if handler.is_process_stopped() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let words = handler
            .final_message()
            .or_else(|| handler.verbatim_assistant_output())
            .filter(|t| !t.trim().is_empty());
        // Some engines report a used-up quota as if it were their answer.
        let notice = words.clone().filter(|w| ade_harness::is_quota_notice(w));
        if let (Some((Some(0), _)), Some(detail)) = (&ended, notice) {
            return Err(TurnError { reason: "rate_limited", detail, acted, wait_ms });
        }
        match ended {
            Some((Some(0), summary)) => Ok(TurnResult {
                text: words.unwrap_or(summary),
                size: handler.context_size(),
                session: handler.session_ref(),
                tokens: handler.reported_tokens(),
            }),
            Some((_, summary)) => {
                let detail = if limit.is_empty() { summary } else { limit };
                Err(TurnError { reason, detail: clip(&detail, 600), acted, wait_ms })
            }
            None => Err(TurnError {
                reason: if stuck.is_some() { "failed" } else { "stopped" },
                detail: stuck.map(|why| format!("the turn was stopped: it {why}")).unwrap_or_default(),
                acted: true,
                wait_ms: None,
            }),
        }
    }

    fn show(&self, line: &str) {
        if self.looks {
            return;
        }
        let main = &self.pool.main_chats;
        let line = clip(line.trim().lines().next().unwrap_or_default(), MAX_ACTIVITY_CHARS);
        let mut live = main.live.lock().unwrap_or_else(|e| e.into_inner());
        let Some(turn) = live.get_mut(self.channel_id) else { return };
        if turn.activity != line {
            turn.activity = line;
            drop(live);
            main.changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_messenger_gets_a_card_in_words() {
        let card = serde_json::json!({ "title": "颜色", "blocks": [{ "kind": "choices", "options": ["红", "蓝"] }] });
        let made = Made { runs: Vec::new(), cards: vec![cards::read(card, &|_| false).unwrap()] };
        let words = im::Words::pick(&UserSettings::default(), "你好");
        let said = spoken_answer(words, "选一个。", &[], true, &made, &None, true);
        assert_eq!(said, "选一个。\n\n**颜色**\n\n1. 红\n2. 蓝\n\n回复序号，或者直接说你的想法。");
    }
}
