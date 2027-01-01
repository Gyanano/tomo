//! What fills the context of a chat, in as much detail as the harness gives.

use super::turn::{BotContext, Run};
use super::*;
use crate::context_budget::estimate_tokens;

/// The last answer for a session. It holds as long as the session stays as it is.
pub(super) struct Seen {
    session_id: String,
    used: u64,
    report: ClaudeReport,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Row {
    /// `system_prompt`, `system_tools`, `mcp`, `agents`, `memory_files`, `skills`, `tomo`,
    /// `my_words`, `replies`, `other_messages`, `engine`, `reserved` or `on_demand`.
    id: &'static str,
    tokens: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Part {
    name: String,
    tokens: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ClaudeReport {
    used: u64,
    window: u64,
    rows: Vec<Row>,
    messages: u64,
    skills: Vec<Part>,
    mcp: Vec<Part>,
    files: Vec<Part>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ContextView {
    /// `used` comes from the harness. Otherwise everything is estimated.
    measured: bool,
    /// The harness itself split up what it put into the context.
    detailed: bool,
    used: u64,
    window: u64,
    rows: Vec<Row>,
    skills: Vec<Part>,
    mcp: Vec<Part>,
    files: Vec<Part>,
}

/// `4.4k`, `730`, `~110`, `< 20` or `1.2M`.
fn count(raw: &str) -> Option<u64> {
    let raw = raw.trim().trim_start_matches(['~', '<', ' ']).replace(',', "");
    let (number, unit) = match raw.strip_suffix(['k', 'K']) {
        Some(n) => (n, 1_000.0),
        None => raw.strip_suffix(['m', 'M']).map_or((raw.as_str(), 1.0), |n| (n, 1_000_000.0)),
    };
    let number: f64 = number.trim().parse().ok()?;
    Some((number * unit).round() as u64)
}

/// Reads the tables that `/context` of Claude Code prints.
fn parse_claude(text: &str) -> Option<ClaudeReport> {
    let mut out = ClaudeReport::default();
    let mut section = String::new();
    let mut row = |id: &'static str, tokens: u64| {
        match out.rows.iter_mut().find(|r| r.id == id) {
            Some(known) => known.tokens += tokens,
            None => out.rows.push(Row { id, tokens }),
        }
    };
    for line in text.lines().map(str::trim) {
        if let Some(title) = line.strip_prefix("### ") {
            section = title.to_ascii_lowercase();
            continue;
        }
        if let Some(size) = line.strip_prefix("**Tokens:**") {
            let (used, window) = size.split_once('/')?;
            out.used = count(used)?;
            out.window = count(window.split('(').next()?)?;
            continue;
        }
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        if !line.starts_with('|') || cells.len() < 2 {
            continue;
        }
        if section.contains("by category") {
            let Some(tokens) = count(cells[1]) else { continue };
            let name = cells[0].to_ascii_lowercase();
            if name == "messages" {
                out.messages = tokens;
                continue;
            }
            let id = match name.as_str() {
                n if n.contains("deferred") => "on_demand",
                "system prompt" => "system_prompt",
                "system tools" => "system_tools",
                "memory files" => "memory_files",
                "custom agents" => "agents",
                "skills" => "skills",
                "free space" => continue,
                n if n.contains("mcp") => "mcp",
                n if n.contains("buffer") => "reserved",
                _ => "engine",
            };
            row(id, tokens);
            continue;
        }
        let Some(tokens) = cells.last().and_then(|c| count(c)) else { continue };
        let list = match section.as_str() {
            "skills" => &mut out.skills,
            "mcp tools" => &mut out.mcp,
            "memory files" => &mut out.files,
            _ => continue,
        };
        let name = if section == "memory files" { cells[1] } else { cells[0] };
        list.push(Part { name: name.to_string(), tokens });
    }
    for list in [&mut out.skills, &mut out.mcp, &mut out.files] {
        list.sort_by_key(|p| std::cmp::Reverse(p.tokens));
    }
    (out.window > 0 && out.messages + out.rows.len() as u64 > 0).then_some(out)
}

/// Tokens of what is visible in the chat, and of what Tomo adds to it.
struct Known {
    tomo: u64,
    mine: u64,
    replies: u64,
}

impl Known {
    /// Splits `total`. What is left over was read or written by tools.
    fn split(&self, total: u64, rest: &'static str) -> Vec<Row> {
        let mut left = total;
        let mut rows = Vec::new();
        for (id, tokens) in [("my_words", self.mine), ("replies", self.replies), ("tomo", self.tomo)] {
            let tokens = tokens.min(left);
            left -= tokens;
            rows.push(Row { id, tokens });
        }
        rows.push(Row { id: rest, tokens: left });
        rows
    }
}

pub(crate) async fn get_context(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path(channel_id): Path<String>,
) -> Result<Json<ContextView>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let settings = pool.settings.read().await.clone();
    let bots = channel_bots(&settings, &channel_id)?;
    let main = &pool.main_chats;
    let budget = {
        let state = state_of(&pool).await;
        state.chat.channel_budgets.get(&channel_id).cloned()
    };
    let (bot, session, mut known) = {
        let data = main.data.lock().await;
        let session = |b: &BotProfile| data.index.sessions.get(&session_key(&channel_id, b)).cloned();
        // The Bot whose session the ring shows.
        let bot = bots
            .iter()
            .max_by_key(|b| session(b).and_then(|s| s.size).map_or(0, |s| s.used))
            .cloned()
            .ok_or((StatusCode::NOT_FOUND, "no enabled Bot is in this chat".to_string()))?;
        let mut known = Known { tomo: 0, mine: 0, replies: 0 };
        if let Some(store) = data.chats.get(&channel_id) {
            let floor = store.context_floor(&channel_id);
            let folded = store.channel_summary(&channel_id);
            let from = folded.map_or(0, |s| s.compacted_up_to_message_id).max(floor);
            let messages = store.messages().get(&channel_id).into_iter().flatten();
            for m in messages.filter(|m| m.id > from && m.system_event.is_none()) {
                let tokens = estimate_tokens(&m.content);
                if m.role == ChatRole::User {
                    known.mine += tokens;
                } else {
                    known.replies += tokens;
                }
            }
            known.tomo += folded.map_or(0, |s| estimate_tokens(&s.summary));
        }
        (bot.clone(), session(&bot).unwrap_or_default(), known)
    };
    let context = BotContext::load(&pool, &bot).map_err(internal)?;
    let guide = tools::guide(false, channel_id.starts_with("group:"));
    known.tomo += estimate_tokens(&context.block) + estimate_tokens(&guide);

    if let Some(report) = ask_claude(&pool, &settings, &channel_id, &bot, &context, &session).await {
        let mut rows = report.rows.clone();
        rows.extend(known.split(report.messages, "other_messages"));
        rows.retain(|r| r.tokens > 0);
        return Ok(Json(ContextView {
            measured: true,
            detailed: true,
            used: report.used,
            window: report.window,
            rows,
            skills: report.skills,
            mcp: report.mcp,
            files: report.files,
        }));
    }
    let sum = known.mine + known.replies + known.tomo;
    let measured = budget.as_ref().is_some_and(|b| b.measured);
    let used = budget.as_ref().filter(|b| b.measured).map_or(sum, |b| b.estimated_tokens);
    let mut rows = known.split(used, "engine");
    rows.retain(|r| r.tokens > 0);
    Ok(Json(ContextView {
        measured,
        detailed: false,
        used,
        window: budget.map_or(0, |b| b.context_window),
        rows,
        skills: Vec::new(),
        mcp: Vec::new(),
        files: Vec::new(),
    }))
}

/// Claude Code lists what fills a session, without a model call.
async fn ask_claude(
    pool: &RepoPool,
    settings: &UserSettings,
    channel_id: &str,
    bot: &BotProfile,
    context: &BotContext,
    session: &ChatSession,
) -> Option<ClaudeReport> {
    if canonical_driver_id(&bot.driver) != "claude" {
        return None;
    }
    let resume = session.session.clone()?;
    let used = session.size.map_or(0, |s| s.used);
    let key = session_key(channel_id, bot);
    let seen = &pool.main_chats.contexts;
    if let Some(known) = seen.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        if known.session_id == resume.session_id && known.used == used {
            return Some(known.report.clone());
        }
    }
    let session_id = resume.session_id.clone();
    let run = Run {
        pool,
        settings,
        bot,
        auth: TurnAuth {
            channel_id: channel_id.to_string(),
            bot_id: bot.id.clone(),
            trust: if session.tainted { TrustLevel::UntrustedExternal } else { TrustLevel::InternalDerived },
            via: None,
            touched: Arc::default(),
            outside: Arc::default(),
            asked: Vec::new(),
                cards: Arc::default(),
        },
        cancel: &AtomicBool::new(false),
        channel_id,
        looks: true,
    };
    let asked = tokio::time::timeout(Duration::from_secs(30), run.go(context, "", "", Some(resume)));
    let report = match asked.await {
        Ok(Ok(done)) => parse_claude(&done.text),
        _ => None,
    };
    let Some(report) = report else {
        tracing::warn!(bot_id = %bot.id, "Claude did not say what fills its context");
        return None;
    };
    let kept = Seen { session_id, used, report: report.clone() };
    seen.lock().unwrap_or_else(|e| e.into_inner()).insert(key, kept);
    Some(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = "## Context Usage\n\n**Model:** claude-haiku-5-5  \n**Tokens:** 45.9k / 400k (11%)\n\n\
        ### Estimated usage by category\n\n| Category | Tokens | Percentage |\n|----------|--------|------------|\n\
        | System prompt | 4.4k | 1.1% |\n| System tools | 23.4k | 5.8% |\n| MCP tools | 730 | 0.2% |\n\
        | MCP server instructions | 719 | 0.2% |\n| MCP tools (deferred) | 10.4k | 2.6% |\n| Skills | 9.9k | 2.5% |\n\
        | Messages | 5.8k | 1.5% |\n| Free space | 321.1k | 80.3% |\n| Autocompact buffer | 33k | 8.3% |\n\n\
        ### MCP Tools\n\n| Tool | Server | Tokens |\n|------|--------|--------|\n| a | s | 161 |\n| b | s | 1.1k |\n\n\
        ### Memory Files\n\n| Type | Path | Tokens |\n|---|---|---|\n| User | /x/CLAUDE.md | 353 |\n\n\
        ### Skills\n\n| Skill | Source | Tokens |\n|---|---|---|\n| small | User | < 20 |\n| big | User | ~300 |\n";

    #[test]
    fn the_report_of_claude_is_read() {
        let r = parse_claude(REPORT).unwrap();
        assert_eq!((r.used, r.window, r.messages), (45_900, 400_000, 5_800));
        let of = |id: &str| r.rows.iter().find(|r| r.id == id).map(|r| r.tokens);
        assert_eq!(of("mcp"), Some(1_449));
        assert_eq!(of("on_demand"), Some(10_400));
        assert_eq!(of("reserved"), Some(33_000));
        assert_eq!(of("engine"), None);
        assert_eq!(r.mcp[0], Part { name: "b".into(), tokens: 1_100 });
        assert_eq!(r.skills[0], Part { name: "big".into(), tokens: 300 });
        assert_eq!(r.files[0].name, "/x/CLAUDE.md");
        assert!(parse_claude("Unknown command: /context").is_none());
    }

    #[test]
    fn the_parts_never_exceed_the_whole() {
        let known = Known { tomo: 500, mine: 300, replies: 400 };
        let sum = |rows: Vec<Row>| rows.iter().map(|r| r.tokens).sum::<u64>();
        assert_eq!(sum(known.split(600, "engine")), 600);
        let rows = known.split(2_000, "engine");
        assert_eq!(rows.last().unwrap(), &Row { id: "engine", tokens: 800 });
    }
}
