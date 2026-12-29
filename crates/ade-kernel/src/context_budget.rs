use serde::{Deserialize, Serialize};

use crate::chat::{now_ms_chat, ChatMessage};

pub const DEFAULT_KEEP_RECENT_MESSAGES: usize = 10;
pub const AUTO_COMPACT_MIN_UNCOMPACTED: usize = 40;
pub const MAX_COMPACTED_SUMMARY_CHARS: usize = 4000;
/// Soft input budget for the stateless SuperAgent router (independent of downstream workers).
pub const SUPERAGENT_ROUTER_SOFT_BUDGET: u64 = 12_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelCompactionSummary {
    pub summary: String,
    pub compacted_up_to_message_id: u64,
    pub compacted_message_count: usize,
    pub updated_at_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelTokenUsage {
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContextBudgetSnapshot {
    pub channel_id: String,
    pub estimated_tokens: u64,
    pub context_window: u64,
    pub usage_ratio: f64,
    pub message_count: usize,
    pub compacted_count: usize,
    pub has_summary: bool,
    pub summary_updated_at_ms: Option<u64>,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub auto_compact_threshold: u8,
    /// `"router"` for the stateless SuperAgent channel, `"channel"` for Bot/Group conversations.
    #[serde(default = "default_budget_kind")]
    pub budget_kind: String,
    /// Resolved model name (when explicitly configured or mapped).
    #[serde(default)]
    pub model_name: String,
    /// Effective downward-clamped soft context budget (if configured by the user).
    #[serde(default)]
    pub soft_context_budget: Option<u64>,
}

fn default_budget_kind() -> String {
    "channel".to_string()
}

/// Fast CJK-aware token estimator:
/// - ASCII chars count as ~1/4 token
/// - Non-ASCII (CJK, emoji, etc.) count as ~2/3 token
pub fn estimate_tokens(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let mut ascii_count = 0u64;
    let mut non_ascii_count = 0u64;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii_count += 1;
        } else {
            non_ascii_count += 1;
        }
    }
    let ascii_tok = ascii_count.div_ceil(4);
    let non_ascii_tok = (non_ascii_count * 2).div_ceil(3);
    (ascii_tok + non_ascii_tok).max(1)
}

/// Context windows (in tokens) by model ID prefix. The first match wins, so a longer prefix must
/// precede any shorter prefix it extends.
pub const MODEL_CONTEXT_PREFIXES: &[(&str, u64)] = &[
    ("claude-haiku-4", 200_000),
    ("claude-", 1_000_000),
    ("gpt-5.4-mini", 400_000),
    ("gpt-6", 1_000_000),
    ("gpt-5", 1_000_000),
    ("gpt-4.1", 1_000_000),
    ("astra", 1_000_000),
    ("o3", 200_000),
    ("o4", 200_000),
    ("gemini", 1_000_000),
    ("deepseek", 1_000_000),
];

/// Codex CLI default window. `CodexDriver` never passes `model_context_window`, so larger API
/// windows are not reachable through the CLI.
pub const CODEX_CLI_CONTEXT_WINDOW: u64 = 272_000;

/// Returns the physical context window size (in tokens) for the given driver/model pair.
pub fn model_context_window(driver: &str, model: &str) -> u64 {
    let d = driver.trim().to_ascii_lowercase();
    let m = model.trim().to_ascii_lowercase();
    // Strip any `vendor/` prefix, e.g. `anthropic/claude-sonnet-4-6`.
    let bare = m.rsplit('/').next().unwrap_or_default();
    let is_codex = d.contains("codex");
    let known = MODEL_CONTEXT_PREFIXES
        .iter()
        .find(|(prefix, _)| bare.starts_with(prefix))
        .map(|(_, window)| *window);
    if let Some(window) = known {
        return if is_codex {
            window.min(CODEX_CLI_CONTEXT_WINDOW)
        } else {
            window
        };
    }
    // Driver defaults apply when the model is empty or unrecognized.
    if d == "agy" || d.contains("gemini") || d.contains("deepseek") {
        1_000_000
    } else if is_codex {
        CODEX_CLI_CONTEXT_WINDOW
    } else if d.contains("claude") || d.contains("anthropic") || d.contains("openai") {
        200_000
    } else {
        128_000
    }
}

fn effective_context_window(
    driver: &str,
    model: &str,
    soft_budget_override: Option<u64>,
) -> (u64, Option<u64>) {
    let physical = model_context_window(driver, model).max(1);
    match soft_budget_override {
        Some(soft) => {
            let clamped = soft.clamp(8_000, physical);
            (clamped, Some(clamped))
        }
        None => (physical, None),
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// Builds a deterministic rolling extractive summary of older messages so compaction is fast,
/// predictable, and works offline without blocking chat sends.
pub fn build_deterministic_summary(
    existing_summary: Option<&str>,
    messages: &[ChatMessage],
) -> String {
    let mut sections = Vec::new();
    if let Some(prev) = existing_summary.map(str::trim).filter(|s| !s.is_empty()) {
        sections.push(prev.to_string());
    }
    for msg in messages.iter().filter(|m| m.system_event.is_none()) {
        let single_line = msg
            .content
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if single_line.is_empty() {
            continue;
        }
        let clipped = truncate_chars(&single_line, 180);
        let author = if msg.author_name.trim().is_empty() {
            "msg"
        } else {
            msg.author_name.trim()
        };
        sections.push(format!("- [{author}] {clipped}"));
    }
    let joined = sections.join("\n");
    if joined.chars().count() <= MAX_COMPACTED_SUMMARY_CHARS {
        return joined;
    }
    // Keep the most recent summary tail within the cap so fresh facts survive.
    let chars: Vec<char> = joined.chars().collect();
    let start = chars.len().saturating_sub(MAX_COMPACTED_SUMMARY_CHARS - 20);
    let tail: String = chars[start..].iter().collect();
    let trimmed = tail.split_once('\n').map(|(_, rest)| rest).unwrap_or(&tail);
    format!("...[earlier compacted]\n{trimmed}")
}

/// True when `msg` may enter a model prompt: it is newer than the channel's context floor and is
/// not a system event card.
pub fn is_context_message(msg: &ChatMessage, context_floor_id: u64) -> bool {
    msg.id > context_floor_id && msg.system_event.is_none()
}

/// Computes the live context budget snapshot for a single chat channel. Messages at or below
/// `context_floor_id` and system events are ignored.
#[allow(clippy::too_many_arguments)]
pub fn compute_channel_budget(
    channel_id: &str,
    messages: &[ChatMessage],
    summary: Option<&ChannelCompactionSummary>,
    usage: Option<&ChannelTokenUsage>,
    driver: &str,
    model: &str,
    auto_compact_threshold: u8,
    soft_budget_override: Option<u64>,
    context_floor_id: u64,
) -> ContextBudgetSnapshot {
    let cutoff = summary.map(|s| s.compacted_up_to_message_id).unwrap_or(0);
    let mut estimated_tokens = summary
        .map(|s| estimate_tokens(&s.summary))
        .unwrap_or(0);
    let mut message_count = 0usize;
    for msg in messages
        .iter()
        .filter(|m| is_context_message(m, context_floor_id))
    {
        message_count += 1;
        if msg.id > cutoff {
            estimated_tokens = estimated_tokens.saturating_add(estimate_tokens(&msg.content) + 8);
        }
    }
    let is_router = channel_id == "superagent";
    let (context_window, effective_soft) = if is_router {
        (SUPERAGENT_ROUTER_SOFT_BUDGET, None)
    } else {
        effective_context_window(driver, model, soft_budget_override)
    };
    let usage_ratio = (estimated_tokens as f64 / context_window as f64).min(1.0);
    let threshold = auto_compact_threshold.clamp(50, 95);

    ContextBudgetSnapshot {
        channel_id: channel_id.to_string(),
        estimated_tokens,
        context_window,
        usage_ratio,
        message_count,
        compacted_count: summary.map(|s| s.compacted_message_count).unwrap_or(0),
        has_summary: summary.is_some(),
        summary_updated_at_ms: summary.map(|s| s.updated_at_ms),
        total_input_tokens: usage.map(|u| u.total_input_tokens).unwrap_or(0),
        total_output_tokens: usage.map(|u| u.total_output_tokens).unwrap_or(0),
        auto_compact_threshold: threshold,
        budget_kind: if is_router {
            "router".to_string()
        } else {
            "channel".to_string()
        },
        model_name: if is_router {
            String::new()
        } else {
            model.trim().to_string()
        },
        soft_context_budget: effective_soft,
    }
}

/// Compacts older uncompacted messages while keeping the latest `keep_recent` messages verbatim.
/// Returns `Some(new_summary)` if compaction ran, or `None` if nothing needed compacting.
/// Messages at or below `context_floor_id` and system events are ignored.
#[allow(clippy::too_many_arguments)]
pub fn compact_channel_messages(
    channel_id: &str,
    messages: &[ChatMessage],
    existing: Option<&ChannelCompactionSummary>,
    keep_recent: usize,
    driver: &str,
    model: &str,
    threshold_pct: u8,
    force: bool,
    soft_budget_override: Option<u64>,
    context_floor_id: u64,
) -> Option<ChannelCompactionSummary> {
    let messages: Vec<&ChatMessage> = messages
        .iter()
        .filter(|m| is_context_message(m, context_floor_id))
        .collect();
    if messages.len() <= keep_recent {
        return None;
    }
    let cutoff = existing.map(|s| s.compacted_up_to_message_id).unwrap_or(0);
    let eligible_end = messages.len() - keep_recent;
    let uncompacted_slice: Vec<ChatMessage> = messages[..eligible_end]
        .iter()
        .filter(|m| m.id > cutoff)
        .map(|m| (*m).clone())
        .collect();
    if uncompacted_slice.is_empty() {
        return None;
    }

    if !force {
        let mut active_tokens = existing.map(|s| estimate_tokens(&s.summary)).unwrap_or(0);
        for m in messages.iter().filter(|m| m.id > cutoff) {
            active_tokens = active_tokens.saturating_add(estimate_tokens(&m.content) + 8);
        }
        let window = if channel_id == "superagent" {
            SUPERAGENT_ROUTER_SOFT_BUDGET
        } else {
            effective_context_window(driver, model, soft_budget_override).0
        };
        let pct = (active_tokens as f64 / window as f64) * 100.0;
        let total_uncompacted = messages.iter().filter(|m| m.id > cutoff).count();
        if pct < f64::from(threshold_pct.clamp(50, 95))
            && total_uncompacted < AUTO_COMPACT_MIN_UNCOMPACTED
        {
            return None;
        }
    }

    let last_id = uncompacted_slice
        .last()
        .map(|m| m.id)
        .unwrap_or(cutoff);
    let prev_count = existing.map(|s| s.compacted_message_count).unwrap_or(0);
    let summary_text = build_deterministic_summary(
        existing.map(|s| s.summary.as_str()),
        &uncompacted_slice,
    );

    Some(ChannelCompactionSummary {
        summary: summary_text,
        compacted_up_to_message_id: last_id,
        compacted_message_count: prev_count + uncompacted_slice.len(),
        updated_at_ms: now_ms_chat(),
    })
}

/// Parses `(in=X, out=Y...)` usage annotations emitted by drivers in `TurnTerminated.summary`.
pub fn parse_usage_tokens_from_summary(summary: &str) -> Option<(u64, u64)> {
    let start = summary.rfind('(')?;
    let end = summary[start..].find(')')? + start;
    let inner = &summary[start + 1..end];
    let mut input = None;
    let mut output = None;
    for part in inner.split(',') {
        let p = part.trim();
        if let Some(val) = p.strip_prefix("in=") {
            input = val.trim().parse::<u64>().ok();
        } else if let Some(val) = p.strip_prefix("out=") {
            output = val.trim().parse::<u64>().ok();
        }
    }
    match (input, output) {
        (Some(i), Some(o)) => Some((i, o)),
        (Some(i), None) => Some((i, 0)),
        (None, Some(o)) => Some((0, o)),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{ChatRole, ChatSystemEvent};

    fn mk_msg(id: u64, author: &str, content: &str) -> ChatMessage {
        ChatMessage {
            id,
            channel_id: "bot:arch".into(),
            role: ChatRole::User,
            bot_id: None,
            author_name: author.into(),
            content: content.into(),
            created_at_ms: id * 1000,
            dispatch: None,
            linked_work_item_ids: vec![],
            linked_attempt_ids: vec![],
            pending_confirmation: false,
            attachments: vec![],
            comparison: None,
            source_message_id: None,
            system_event: None,
        }
    }

    #[test]
    fn context_floor_and_system_events_are_excluded_from_budget_and_compaction() {
        let mut msgs: Vec<ChatMessage> = (1..=30)
            .map(|i| mk_msg(i, "user", &format!("Decision number {i:02}")))
            .collect();
        msgs[24].system_event = Some(ChatSystemEvent::Remembered {
            bot_id: "arch".into(),
            note: "event".into(),
        });
        let budget = |floor: u64| {
            compute_channel_budget(
                "bot:arch", &msgs, None, None, "claude", "", 75, None, floor,
            )
        };
        assert_eq!(budget(0).message_count, 29);
        assert_eq!(budget(20).message_count, 9);
        assert!(budget(20).estimated_tokens < budget(0).estimated_tokens);
        assert_eq!(budget(30).estimated_tokens, 0);

        let compact = |floor: u64| {
            compact_channel_messages(
                "bot:arch", &msgs, None, 2, "claude", "", 75, true, None, floor,
            )
        };
        let compacted = compact(20).expect("7 messages above the floor are eligible");
        assert_eq!(compacted.compacted_message_count, 7);
        assert_eq!(compacted.compacted_up_to_message_id, 28);
        assert!(!compacted.summary.contains("Decision number 20"));
        assert!(compacted.summary.contains("Decision number 21"));
        assert!(!compacted.summary.contains("Decision number 25"));
        assert!(compact(30).is_none());
    }

    #[test]
    fn estimate_tokens_handles_ascii_and_cjk() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("hello world!"), 3);
        let cjk = estimate_tokens("你好世界测试上下文压缩");
        assert!((6..=12).contains(&cjk));
    }

    #[test]
    fn compact_preserves_recent_tail_and_updates_rolling_summary() {
        let msgs: Vec<ChatMessage> = (1..=45)
            .map(|i| mk_msg(i, "user", &format!("Decision point number {i}")))
            .collect();
        let compacted = compact_channel_messages("bot:arch", &msgs, None, 10, "claude", "claude-sonnet-4-6", 75, false, None, 0)
            .expect("should compact when uncompacted >= 40");
        assert_eq!(compacted.compacted_up_to_message_id, 35);
        assert_eq!(compacted.compacted_message_count, 35);
        assert!(compacted.summary.contains("Decision point number 1"));
        assert!(compacted.summary.contains("Decision point number 35"));
        assert!(!compacted.summary.contains("Decision point number 45"));

        let snap = compute_channel_budget(
            "bot:arch",
            &msgs,
            Some(&compacted),
            None,
            "claude",
            "claude-sonnet-4-6",
            75,
            None,
            0,
        );
        assert!(snap.has_summary);
        assert_eq!(snap.compacted_count, 35);
        assert_eq!(snap.message_count, 45);
        assert_eq!(snap.budget_kind, "channel");
        assert_eq!(snap.model_name, "claude-sonnet-4-6");
    }

    #[test]
    fn superagent_uses_router_budget_and_bot_clamps_soft_budget_downward() {
        let msgs = vec![mk_msg(1, "user", "dispatch this task")];
        let router = compute_channel_budget(
            "superagent",
            &msgs,
            None,
            None,
            "claude",
            "claude-sonnet-4-6",
            75,
            None,
            0,
        );
        assert_eq!(router.budget_kind, "router");
        assert_eq!(router.context_window, SUPERAGENT_ROUTER_SOFT_BUDGET);

        // Soft cap cannot exceed the physical model window (1M for claude-sonnet-4-6).
        let clamped_up = compute_channel_budget(
            "bot:arch",
            &msgs,
            None,
            None,
            "claude",
            "claude-sonnet-4-6",
            75,
            Some(2_000_000),
            0,
        );
        assert_eq!(clamped_up.context_window, 1_000_000);
        assert_eq!(clamped_up.soft_context_budget, Some(1_000_000));

        // Downward soft cap works cleanly.
        let clamped_down = compute_channel_budget(
            "bot:arch",
            &msgs,
            None,
            None,
            "claude",
            "claude-sonnet-4-6",
            75,
            Some(64_000),
            0,
        );
        assert_eq!(clamped_down.context_window, 64_000);
        assert_eq!(clamped_down.soft_context_budget, Some(64_000));

        // SuperAgent compacts against its 12k router budget rather than the driver's window.
        let router_msgs: Vec<ChatMessage> = (1..=12)
            .map(|i| mk_msg(i, "user", &"a".repeat(3800)))
            .collect();
        let router_compacted = compact_channel_messages(
            "superagent",
            &router_msgs,
            None,
            10,
            "claude",
            "claude-sonnet-4-6",
            75,
            false,
            None,
            0,
        );
        assert!(router_compacted.is_some());
    }

    #[test]
    fn model_context_window_uses_model_prefix_then_driver_default() {
        for (driver, model, expected) in [
            ("claude", "claude-opus-5-6", 1_000_000),
            ("claude", "claude-haiku-5-5", 1_000_000),
            ("claude", "claude-haiku-4-5", 200_000),
            ("pi", "anthropic/claude-sonnet-4-6", 1_000_000),
            ("openai_api", "gpt-5.4-mini", 400_000),
            ("openai_api", "gpt-6.3-astra", 1_000_000),
            ("openai_api", "gpt-4.1", 1_000_000),
            ("openai_api", "deepseek-chat", 1_000_000),
            // Codex CLI caps every model at its own default window.
            ("codex", "gpt-6.3-astra", 272_000),
            ("codex", "gpt-4.1", 272_000),
            ("codex", "o3", 200_000),
            ("codex", "", 272_000),
            ("agy", "", 1_000_000),
            // Use a driver with a different fallback to verify the Gemini prefix.
            ("pi", "gemini-pro-orchestrator-neon", 1_000_000),
            ("pi", "gemini-pro-orchestrator", 1_000_000),
            ("claude", "", 200_000),
            ("openai_api", "", 200_000),
            ("deepseek_api", "", 1_000_000),
            ("mock", "", 128_000),
        ] {
            assert_eq!(
                model_context_window(driver, model),
                expected,
                "{driver}/{model}"
            );
        }
    }

    #[test]
    fn model_context_prefixes_are_ordered_most_specific_first() {
        for (i, (earlier, _)) in MODEL_CONTEXT_PREFIXES.iter().enumerate() {
            for (later, _) in &MODEL_CONTEXT_PREFIXES[i + 1..] {
                assert!(
                    !later.starts_with(earlier),
                    "{later} is shadowed by {earlier}"
                );
            }
        }
    }

    #[test]
    fn parse_usage_tokens_from_summary_extracts_in_and_out() {
        assert_eq!(
            parse_usage_tokens_from_summary("done (in=120, out=45, tools=2)"),
            Some((120, 45))
        );
        assert_eq!(
            parse_usage_tokens_from_summary("turn completed (in=99)"),
            Some((99, 0))
        );
        assert_eq!(parse_usage_tokens_from_summary("no usage"), None);
    }
}
