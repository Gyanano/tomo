use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::settings::{
    ensure_settings_config_dir, BotProfile, ChatCategory, ChatGroup,
};

/// Channel of the main Bot that earlier versions had. It is read only to import its messages.
pub const FORMER_MAIN_CHANNEL: &str = "superagent";
pub const MAX_CHAT_STORE_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_CHAT_MESSAGES_TOTAL: usize = 500;
pub const MAX_CHAT_MESSAGE_BYTES: usize = 16 * 1024;
pub const MAX_TRACKED_WORK_ITEMS: usize = 500;
pub const MAX_TRACKED_HANDOFFS: usize = 64;
pub const MAX_HANDOFF_BYTES: usize = 1024;
pub const MAX_NOTIFIED_EVENTS: usize = 1000;
pub const MAX_SYSTEM_EVENT_SUMMARY_CHARS: usize = 4096;
pub const MAX_SYSTEM_EVENT_NOTE_CHARS: usize = 1000;
pub const MAX_ACTION_PROPOSALS: usize = 100;
/// Pending proposals one attempt may hold, so a looping Bot cannot flood the user.
pub const MAX_PENDING_PROPOSALS_PER_ATTEMPT: usize = 8;
/// Total proposal text kept in `chat.json`. Well below `MAX_CHAT_STORE_BYTES`, because an oversized
/// store evicts chat messages.
pub const MAX_ACTION_PROPOSALS_BYTES: usize = 384 * 1024;

#[cfg(unix)]
static CHAT_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatRole {
    User,
    Superagent,
    Bot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DispatchMode {
    DirectReply,
    MergeFollowup,
    SingleTicket,
    SplitDag,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouterEngine {
    Llm,
    Rule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DispatchAction {
    DirectReply,
    FollowupAttempt,
    CreateWorkItem,
    CreateProject,
    CreateBot,
}

/// Persistent specialist Bot creation proposal emitted by autonomous delegation (v2.1 E3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotProposalRecord {
    pub id: String,
    pub specialist: ade_proto::SpecialistSpec,
    pub summary: String,
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_bot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator_bot_id: Option<String>,
    #[serde(default)]
    pub created_at_ms: u64,
    /// Project the proposal belongs to. Filled in when it is shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_path: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DispatchStepStatus {
    Pending,
    Dispatched,
    Failed,
}

fn default_best_of_n() -> u8 {
    1
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchStepRecord {
    pub step_index: usize,
    pub bot_id: String,
    pub bot_name: String,
    pub driver: String,
    pub action: DispatchAction,
    pub title: String,
    pub prompt: String,
    #[serde(default)]
    pub depends_on_steps: Vec<usize>,
    #[serde(default = "default_best_of_n")]
    pub best_of_n: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidate_drivers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidate_attempt_ids: Vec<u64>,
    #[serde(default)]
    pub target_attempt_id: Option<u64>,
    #[serde(default)]
    pub work_item_id: Option<u64>,
    #[serde(default)]
    pub attempt_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_project_path: Option<String>,
    pub status: DispatchStepStatus,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComparisonOptionItem {
    pub label: String,
    pub attempt_id: u64,
    pub summary: String,
    /// `summary` is only the beginning of a longer reply.
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub changed_files: Vec<String>,
    #[serde(default)]
    pub has_diff: bool,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revealed_driver: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revealed_bot_name: Option<String>,
    #[serde(default)]
    pub candidate_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionComparisonRecord {
    pub work_item_id: u64,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adopted_attempt_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_attempt_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub superseded: bool,
    #[serde(default)]
    pub options: Vec<ComparisonOptionItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchPlanRecord {
    pub mode: DispatchMode,
    pub router_engine: RouterEngine,
    pub denoised_summary: String,
    pub rationale: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derived_trust: Option<String>,
    #[serde(default)]
    pub steps: Vec<DispatchStepRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatAttachmentRef {
    pub id: String,
    pub file: String,
    pub filename: String,
    pub mime_type: String,
    pub bytes: u64,
    pub is_image: bool,
    pub url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessengerKind {
    Feishu,
    Weixin,
}

/// Where a message of the user was written, if not in the app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageOrigin {
    pub via: MessengerKind,
    /// ID that the messenger gave it.
    pub message_id: String,
    /// Group of the messenger in which it was written. The answer goes there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
}

/// Paired device on which the user wrote a message, if not on this one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FromDevice {
    pub id: String,
    pub name: String,
    /// ID of the request. A repeated one is not a new message.
    pub request: String,
}

/// A card that a Bot shows below a message. Only `main_chat/cards.rs` makes them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCard {
    pub v: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Kept as they are, so that a card of a newer version does not make a chat unreadable.
    pub blocks: Vec<serde_json::Value>,
    /// The card in words, for messengers, for the Bot and for apps that cannot draw it.
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<CardAnswer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardAnswer {
    /// What was chosen, by the ID of the block.
    pub picks: BTreeMap<String, Vec<String>>,
    /// Message that says it.
    pub message: u64,
    pub at_ms: u64,
}

/// What the user chose on a card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardPick {
    pub message: u64,
    /// Position of the card in the message.
    #[serde(default)]
    pub card: usize,
    pub picks: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: u64,
    pub channel_id: String,
    pub role: ChatRole,
    #[serde(default)]
    pub bot_id: Option<String>,
    pub author_name: String,
    pub content: String,
    pub created_at_ms: u64,
    #[serde(default)]
    pub dispatch: Option<DispatchPlanRecord>,
    #[serde(default)]
    pub linked_work_item_ids: Vec<u64>,
    #[serde(default)]
    pub linked_attempt_ids: Vec<u64>,
    #[serde(default)]
    pub pending_confirmation: bool,
    #[serde(default)]
    pub attachments: Vec<ChatAttachmentRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<OptionComparisonRecord>,
    /// On replies: the user message whose attachments this reply answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_message_id: Option<u64>,
    /// Set on feedback cards for slash commands. Such messages never enter a model prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_event: Option<ChatSystemEvent>,
    /// Tasks of the main chat that this message started, continued or reports on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<u64>,
    /// Project whose old chat the message comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<MessageOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<FromDevice>,
    /// The page shows it word by word when it is new.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub typed: bool,
    /// It was said in a call, so nobody has to be told of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spoken: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<ChatCard>,
}

impl ChatMessage {
    /// The message with its cards in words.
    pub fn words(&self) -> String {
        let cards = self.cards.iter().map(|c| c.text.as_str());
        std::iter::once(self.content.as_str()).chain(cards).filter(|t| !t.trim().is_empty()).collect::<Vec<_>>().join("\n\n")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatSystemEvent {
    Compact {
        compacted_count: usize,
        tokens_before: u64,
        tokens_after: u64,
        summary: String,
    },
    ContextReset {
        /// `"new"` or `"clear"`. Both behave the same.
        command: String,
        #[serde(default)]
        previous_floor_id: Option<u64>,
        #[serde(default)]
        previous_summary: Option<String>,
        /// Coverage of `previous_summary`, so a restore does not count summarized messages twice.
        #[serde(default)]
        previous_compacted_up_to_message_id: Option<u64>,
        #[serde(default)]
        previous_compacted_count: Option<usize>,
        #[serde(default)]
        restored: bool,
    },
    ContextRestored {
        restored_from_message_id: u64,
    },
    Remembered {
        bot_id: String,
        note: String,
    },
    /// A Bot could not answer the messages in `message_ids`.
    TurnFailed {
        /// `rate_limited`, `auth_expired`, `start_failed`, `stopped` or `failed`.
        reason: String,
        detail: String,
        message_ids: Vec<u64>,
        /// Engine of the Bot at that time.
        #[serde(default)]
        driver: String,
    },
    ScheduleStarted {
        name: String,
    },
    /// Another engine answers, because the own one of the Bot has used up its quota.
    EngineSwitched {
        from: String,
        to: String,
        /// When the own engine is back.
        until_ms: u64,
        /// The engine said when. Otherwise the time is a guess.
        exact: bool,
    },
    /// The user started a planned task in the task list.
    PlanStarted {
        title: String,
    },
}

fn bound_chars(text: &mut String, max_chars: usize) {
    let cut = text.char_indices().nth(max_chars).map(|(idx, _)| idx);
    if let Some(cut) = cut {
        text.truncate(cut);
    }
}

impl ChatSystemEvent {
    /// Caps free text so event cards cannot crowd real messages out of `chat.json`.
    fn bounded(mut self) -> Self {
        match &mut self {
            Self::Compact { summary, .. } => bound_chars(summary, MAX_SYSTEM_EVENT_SUMMARY_CHARS),
            Self::ContextReset {
                previous_summary: Some(summary),
                ..
            } => bound_chars(summary, MAX_SYSTEM_EVENT_SUMMARY_CHARS),
            Self::Remembered { note, .. } => bound_chars(note, MAX_SYSTEM_EVENT_NOTE_CHARS),
            Self::TurnFailed { detail, .. } => bound_chars(detail, MAX_SYSTEM_EVENT_NOTE_CHARS),
            Self::ContextReset { .. }
            | Self::ContextRestored { .. }
            | Self::PlanStarted { .. }
            | Self::EngineSwitched { .. }
            | Self::ScheduleStarted { .. } => {}
        }
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionProposalStatus {
    Pending,
    Confirmed,
    Dismissed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ActionProposalKind {
    ContractUpdate {
        contract_id: String,
        title: String,
        content: String,
        /// Hash of the content the Bot read. Empty means the contract must not exist yet.
        expected_sha256: String,
    },
    RequestReview {
        attempt_id: u64,
        #[serde(default)]
        reviewer_bot_id: Option<String>,
        reason: String,
    },
    CreateSchedule {
        name: String,
        prompt: String,
        schedule_kind: crate::schedule_kind::ScheduleKind,
        #[serde(default)]
        bot_id: Option<String>,
    },
}

/// Action a Bot asked for through `worker-bridge`. It takes effect only after a human confirms it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionProposalRecord {
    pub id: String,
    pub channel_id: String,
    #[serde(default)]
    pub work_item_id: Option<u64>,
    #[serde(default)]
    pub attempt_id: Option<u64>,
    #[serde(default)]
    pub creator_bot_id: Option<String>,
    pub kind: ActionProposalKind,
    pub summary: String,
    pub status: ActionProposalStatus,
    /// Why the last confirmation failed. The proposal stays pending in that case.
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub created_at_ms: u64,
    /// Project the proposal belongs to. Filled in when it is shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_path: Option<String>,
}

impl ActionProposalRecord {
    fn text_bytes(&self) -> usize {
        let kind_bytes = match &self.kind {
            ActionProposalKind::ContractUpdate { title, content, .. } => {
                title.len() + content.len()
            }
            ActionProposalKind::RequestReview { reason, .. } => reason.len(),
            ActionProposalKind::CreateSchedule { name, prompt, .. } => name.len() + prompt.len(),
        };
        kind_bytes + self.summary.len() + self.error.as_ref().map_or(0, String::len)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatStateResponse {
    pub chat_categories: Vec<ChatCategory>,
    pub chat_groups: Vec<ChatGroup>,
    pub bot_category_map: BTreeMap<String, String>,
    pub pinned_channel_ids: Vec<String>,
    pub messages: BTreeMap<String, Vec<ChatMessage>>,
    #[serde(default)]
    pub channel_budgets: BTreeMap<String, crate::context_budget::ContextBudgetSnapshot>,
    #[serde(default)]
    pub bot_proposals: Vec<BotProposalRecord>,
    /// Last message ID excluded from each channel's context by `/new` or `/clear`.
    #[serde(default)]
    pub channel_context_floor: BTreeMap<String, u64>,
    #[serde(default)]
    pub action_proposals: Vec<ActionProposalRecord>,
}

/// Validates channel IDs strictly: `"group:<id>"` or `"bot:<id>"`.
/// Rejects path traversal, unknown prefixes, NUL/control characters, and whitespace.
pub fn validate_channel_id(channel_id: &str) -> Result<(), String> {
    if channel_id.is_empty() || channel_id.len() > 128 {
        return Err("channel_id must be 1..=128 characters".to_string());
    }
    if channel_id
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\' | '\0'))
        || channel_id.contains("..")
    {
        return Err(format!("channel_id '{channel_id}' contains forbidden characters"));
    }
    let rest = if let Some(r) = channel_id.strip_prefix("group:") {
        r
    } else if let Some(r) = channel_id.strip_prefix("bot:") {
        r
    } else {
        return Err(format!(
            "channel_id '{channel_id}' must be 'group:<id>' or 'bot:<id>'"
        ));
    };
    if rest.is_empty() || rest.len() > 64 || rest == "." || rest == ".." || rest.contains(':') {
        return Err(format!("channel_id '{channel_id}' has invalid target id"));
    }
    Ok(())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ChatStoreData {
    #[serde(default)]
    next_message_id: u64,
    #[serde(default)]
    messages: BTreeMap<String, Vec<ChatMessage>>,
    #[serde(default)]
    work_item_channels: BTreeMap<u64, String>,
    /// Bounded set of already-notified monotonic kernel `event_id`s (F-09 / F-11).
    #[serde(default)]
    notified_event_ids: BTreeSet<u64>,
    #[serde(default)]
    channel_summaries: BTreeMap<String, crate::context_budget::ChannelCompactionSummary>,
    #[serde(default)]
    channel_token_usage: BTreeMap<String, crate::context_budget::ChannelTokenUsage>,
    #[serde(default)]
    work_item_contracts: BTreeMap<u64, String>,
    #[serde(default)]
    work_item_handoffs: BTreeMap<u64, String>,
    #[serde(default)]
    compared_work_items: BTreeSet<u64>,
    #[serde(default)]
    handoff_notified_work_items: BTreeSet<u64>,
    #[serde(default)]
    adopted_work_items: BTreeMap<u64, u64>,
    #[serde(default)]
    hidden_work_items: BTreeSet<u64>,
    #[serde(default)]
    bot_proposals: Vec<BotProposalRecord>,
    #[serde(default)]
    channel_context_floor: BTreeMap<String, u64>,
    #[serde(default)]
    action_proposals: Vec<ActionProposalRecord>,
}

/// Per-repo persistent IM chat store backed by `<state_dir>/chat.json` using hardened
/// `O_NOFOLLOW` `dir_fd` atomic persistence (2 MiB cap, FIFO trim to 500 messages while
/// protecting unconfirmed/in-flight plan messages, and bounded auxiliary maps).
#[derive(Clone, Debug)]
pub struct ChatStore {
    path: PathBuf,
    data: ChatStoreData,
}

impl ChatStore {
    pub fn load(path: PathBuf) -> Self {
        let data = load_chat_data(&path);
        let mut store = Self { path, data };
        if store.data.next_message_id == 0 {
            let max_id = store
                .data
                .messages
                .values()
                .flat_map(|v| v.iter().map(|m| m.id))
                .max()
                .unwrap_or(0);
            store.data.next_message_id = max_id + 1;
        }
        store.prune_aux_maps();
        store.enforce_fifo_limit();
        store
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn messages(&self) -> &BTreeMap<String, Vec<ChatMessage>> {
        &self.data.messages
    }

    pub fn channel_summary(
        &self,
        channel_id: &str,
    ) -> Option<&crate::context_budget::ChannelCompactionSummary> {
        self.data.channel_summaries.get(channel_id)
    }

    pub fn set_channel_summary(
        &mut self,
        channel_id: String,
        summary: crate::context_budget::ChannelCompactionSummary,
    ) {
        self.data.channel_summaries.insert(channel_id, summary);
    }

    pub fn channel_context_floor(&self) -> &BTreeMap<String, u64> {
        &self.data.channel_context_floor
    }

    /// Messages with an ID at or below this value are excluded from the channel's context.
    /// `0` means that nothing is excluded.
    pub fn context_floor(&self, channel_id: &str) -> u64 {
        self.data
            .channel_context_floor
            .get(channel_id)
            .copied()
            .unwrap_or(0)
    }

    pub fn set_context_floor(&mut self, channel_id: &str, floor_id: u64) {
        if floor_id == 0 {
            self.data.channel_context_floor.remove(channel_id);
        } else {
            self.data
                .channel_context_floor
                .insert(channel_id.to_string(), floor_id);
        }
    }

    /// Removes the channel's rolling summary and returns its text.
    pub fn clear_channel_summary(&mut self, channel_id: &str) -> Option<String> {
        self.data
            .channel_summaries
            .remove(channel_id)
            .map(|s| s.summary)
    }

    pub fn append_system_event(
        &mut self,
        channel_id: String,
        event: ChatSystemEvent,
        content: String,
        now_ms: u64,
    ) -> ChatMessage {
        let mut msg = self.append_message(
            channel_id,
            ChatRole::Superagent,
            None,
            "Tomo".to_string(),
            content,
            now_ms,
            None,
            Vec::new(),
            Vec::new(),
            false,
        );
        msg.system_event = Some(event.bounded());
        if let Some(stored) = self.get_message_mut(msg.id) {
            stored.system_event = msg.system_event.clone();
        }
        msg
    }

    /// Clears the channel's context without deleting messages: drops the rolling summary, raises
    /// the floor to the last real message, and records both old values for `restore_context`.
    pub fn reset_context(&mut self, channel_id: &str, command: &str, now_ms: u64) -> ChatMessage {
        let previous_floor = self.context_floor(channel_id);
        let previous = self.data.channel_summaries.get(channel_id).cloned();
        self.clear_channel_summary(channel_id);
        let last_id = self
            .data
            .messages
            .get(channel_id)
            .and_then(|list| list.iter().rev().find(|m| m.system_event.is_none()))
            .map_or(0, |m| m.id);
        self.set_context_floor(channel_id, last_id.max(previous_floor));
        self.append_system_event(
            channel_id.to_string(),
            ChatSystemEvent::ContextReset {
                command: command.to_string(),
                previous_floor_id: (previous_floor > 0).then_some(previous_floor),
                previous_compacted_up_to_message_id: previous
                    .as_ref()
                    .map(|s| s.compacted_up_to_message_id),
                previous_compacted_count: previous.as_ref().map(|s| s.compacted_message_count),
                previous_summary: previous.map(|s| s.summary),
                restored: false,
            },
            "Context cleared. Earlier messages stay in the history.".to_string(),
            now_ms,
        )
    }

    /// Undoes the reset recorded in `reset_message_id`. Later resets in the channel are marked
    /// restored too, because the older floor already covers what they removed.
    pub fn restore_context(
        &mut self,
        channel_id: &str,
        reset_message_id: u64,
        now_ms: u64,
    ) -> Result<ChatMessage, String> {
        let event = self
            .data
            .messages
            .get(channel_id)
            .and_then(|list| list.iter().find(|m| m.id == reset_message_id))
            .and_then(|m| m.system_event.clone());
        let Some(ChatSystemEvent::ContextReset {
            previous_floor_id,
            previous_summary,
            previous_compacted_up_to_message_id,
            previous_compacted_count,
            restored,
            ..
        }) = event
        else {
            return Err(format!(
                "message {reset_message_id} is not a context reset in channel '{channel_id}'"
            ));
        };
        if restored {
            return Err(format!(
                "context reset {reset_message_id} was already restored"
            ));
        }

        let floor = previous_floor_id.unwrap_or(0);
        self.set_context_floor(channel_id, floor);
        match previous_summary {
            Some(summary) => self.set_channel_summary(
                channel_id.to_string(),
                crate::context_budget::ChannelCompactionSummary {
                    summary,
                    compacted_up_to_message_id: previous_compacted_up_to_message_id
                        .unwrap_or(floor),
                    compacted_message_count: previous_compacted_count.unwrap_or(0),
                    updated_at_ms: now_ms,
                },
            ),
            None => {
                self.clear_channel_summary(channel_id);
            }
        }
        if let Some(list) = self.data.messages.get_mut(channel_id) {
            for msg in list.iter_mut().filter(|m| m.id >= reset_message_id) {
                if let Some(ChatSystemEvent::ContextReset { restored, .. }) =
                    msg.system_event.as_mut()
                {
                    *restored = true;
                }
            }
        }
        Ok(self.append_system_event(
            channel_id.to_string(),
            ChatSystemEvent::ContextRestored {
                restored_from_message_id: reset_message_id,
            },
            "Earlier context restored.".to_string(),
            now_ms,
        ))
    }

    pub fn action_proposals(&self) -> &[ActionProposalRecord] {
        &self.data.action_proposals
    }

    pub fn action_proposal(&self, proposal_id: &str) -> Option<&ActionProposalRecord> {
        self.data
            .action_proposals
            .iter()
            .find(|p| p.id == proposal_id)
    }

    /// Stores a pending proposal. Resolved proposals are dropped oldest first to make room, and a
    /// pending one is never dropped: the new proposal is refused instead.
    pub fn add_action_proposal(&mut self, proposal: ActionProposalRecord) -> Result<(), String> {
        let pending_for_attempt = self
            .data
            .action_proposals
            .iter()
            .filter(|p| {
                p.status == ActionProposalStatus::Pending
                    && p.attempt_id.is_some()
                    && p.attempt_id == proposal.attempt_id
            })
            .count();
        if pending_for_attempt >= MAX_PENDING_PROPOSALS_PER_ATTEMPT {
            return Err(format!(
                "this attempt already has {MAX_PENDING_PROPOSALS_PER_ATTEMPT} pending proposals; wait for the user to resolve them"
            ));
        }
        self.data.action_proposals.push(proposal);
        self.prune_action_proposals();
        if self.action_proposals_over_limit() {
            self.data.action_proposals.pop();
            return Err(
                "too many pending proposals; the user must confirm or dismiss some first"
                    .to_string(),
            );
        }
        Ok(())
    }

    /// Updates the status and last error, and returns the updated proposal.
    pub fn update_action_proposal(
        &mut self,
        proposal_id: &str,
        status: ActionProposalStatus,
        error: Option<String>,
    ) -> Option<ActionProposalRecord> {
        let proposal = self
            .data
            .action_proposals
            .iter_mut()
            .find(|p| p.id == proposal_id)?;
        proposal.status = status;
        proposal.error = error.map(|mut e| {
            bound_chars(&mut e, MAX_SYSTEM_EVENT_NOTE_CHARS);
            e
        });
        Some(proposal.clone())
    }

    fn action_proposals_over_limit(&self) -> bool {
        self.data.action_proposals.len() > MAX_ACTION_PROPOSALS
            || self
                .data
                .action_proposals
                .iter()
                .map(ActionProposalRecord::text_bytes)
                .sum::<usize>()
                > MAX_ACTION_PROPOSALS_BYTES
    }

    fn prune_action_proposals(&mut self) {
        while self.action_proposals_over_limit() {
            let Some(pos) = self
                .data
                .action_proposals
                .iter()
                .position(|p| p.status != ActionProposalStatus::Pending)
            else {
                break;
            };
            self.data.action_proposals.remove(pos);
        }
    }

    pub fn channel_token_usage(
        &self,
        channel_id: &str,
    ) -> Option<&crate::context_budget::ChannelTokenUsage> {
        self.data.channel_token_usage.get(channel_id)
    }

    pub fn add_channel_token_usage(
        &mut self,
        channel_id: &str,
        input_tokens: u64,
        output_tokens: u64,
    ) {
        let entry = self
            .data
            .channel_token_usage
            .entry(channel_id.to_string())
            .or_default();
        entry.total_input_tokens = entry.total_input_tokens.saturating_add(input_tokens);
        entry.total_output_tokens = entry.total_output_tokens.saturating_add(output_tokens);
    }

    pub fn work_item_channel(&self, work_item_id: u64) -> Option<&str> {
        self.data
            .work_item_channels
            .get(&work_item_id)
            .map(String::as_str)
    }

    pub fn work_item_channels(&self) -> &BTreeMap<u64, String> {
        &self.data.work_item_channels
    }

    pub fn register_work_item_channel(&mut self, work_item_id: u64, channel_id: String) {
        self.data
            .work_item_channels
            .insert(work_item_id, channel_id);
        self.prune_aux_maps();
    }

    /// Marks monotonic kernel `event_id` as notified; returns `true` iff this event had not yet
    /// been notified (F-11: ensures multi-round follow-ups still notify while replays dedup).
    pub fn mark_event_notified(&mut self, event_id: u64) -> bool {
        if !self.data.notified_event_ids.insert(event_id) {
            return false;
        }
        self.prune_aux_maps();
        true
    }

    pub fn work_item_contract(&self, work_item_id: u64) -> Option<&str> {
        self.data
            .work_item_contracts
            .get(&work_item_id)
            .map(String::as_str)
    }

    pub fn work_item_contracts(&self) -> &BTreeMap<u64, String> {
        &self.data.work_item_contracts
    }

    pub fn set_work_item_contract(&mut self, work_item_id: u64, contract_id: String) {
        self.data
            .work_item_contracts
            .insert(work_item_id, contract_id);
        self.prune_aux_maps();
    }

    pub fn work_item_handoff(&self, work_item_id: u64) -> Option<&str> {
        self.data
            .work_item_handoffs
            .get(&work_item_id)
            .map(String::as_str)
    }

    pub fn set_work_item_handoff(&mut self, work_item_id: u64, summary: String) {
        let trimmed = summary.trim();
        let capped = if trimmed.len() <= MAX_HANDOFF_BYTES {
            trimmed.to_string()
        } else {
            let mut end = MAX_HANDOFF_BYTES;
            while end > 0 && !trimmed.is_char_boundary(end) {
                end -= 1;
            }
            trimmed[..end].to_string()
        };
        self.data.work_item_handoffs.insert(work_item_id, capped);
        self.prune_aux_maps();
    }

    pub fn supersede_undecided_comparisons(&mut self, work_item_id: u64) -> bool {
        let mut updated = false;
        for list in self.data.messages.values_mut() {
            for msg in list.iter_mut() {
                if let Some(ref mut cmp) = msg.comparison {
                    if cmp.work_item_id == work_item_id
                        && cmp.adopted_attempt_id.is_none()
                        && cmp.merged_attempt_id.is_none()
                        && !cmp.superseded
                    {
                        cmp.superseded = true;
                        updated = true;
                    }
                }
            }
        }
        updated
    }

    /// Moves one candidate of the open comparison cards from revision `from` to `to`.
    pub fn refresh_comparison_revision(
        &mut self,
        work_item_id: u64,
        attempt_id: u64,
        from: u64,
        to: u64,
    ) -> bool {
        let mut updated = false;
        for cmp in self
            .data
            .messages
            .values_mut()
            .flatten()
            .filter_map(|m| m.comparison.as_mut())
            .filter(|c| c.work_item_id == work_item_id && !c.superseded)
        {
            for opt in &mut cmp.options {
                if opt.attempt_id == attempt_id && opt.candidate_revision == from {
                    opt.candidate_revision = to;
                    updated = true;
                }
            }
        }
        updated
    }

    pub fn mark_work_item_compared(&mut self, work_item_id: u64) -> bool {
        if !self.data.compared_work_items.insert(work_item_id) {
            return false;
        }
        self.prune_aux_maps();
        true
    }

    pub fn clear_work_item_compared(&mut self, work_item_id: u64) {
        self.data.compared_work_items.remove(&work_item_id);
    }

    pub fn mark_handoff_notified(&mut self, work_item_id: u64) -> bool {
        if !self.data.handoff_notified_work_items.insert(work_item_id) {
            return false;
        }
        self.prune_aux_maps();
        true
    }

    pub fn record_work_item_adopted(&mut self, work_item_id: u64, attempt_id: u64) {
        self.data.adopted_work_items.insert(work_item_id, attempt_id);
        self.prune_aux_maps();
    }

    pub fn adopted_attempt_for_work_item(&self, work_item_id: u64) -> Option<u64> {
        self.data.adopted_work_items.get(&work_item_id).copied()
    }

    /// Updates any comparison card for `work_item_id` in-place to mark `attempt_id` adopted and
    /// reveal attribution `(driver, bot_name)` across candidate options.
    pub fn mark_comparison_adopted(
        &mut self,
        work_item_id: u64,
        attempt_id: u64,
        reveal_map: &BTreeMap<u64, (Option<String>, Option<String>)>,
    ) -> bool {
        self.record_work_item_adopted(work_item_id, attempt_id);
        self.update_comparison_decision(work_item_id, Some(attempt_id), None, reveal_map)
    }

    /// Updates any comparison card for `work_item_id` in-place to mark `attempt_id` merged and
    /// reveal attribution `(driver, bot_name)` across candidate options.
    pub fn mark_comparison_merged(
        &mut self,
        work_item_id: u64,
        attempt_id: u64,
        reveal_map: &BTreeMap<u64, (Option<String>, Option<String>)>,
    ) -> bool {
        self.update_comparison_decision(work_item_id, None, Some(attempt_id), reveal_map)
    }

    fn update_comparison_decision(
        &mut self,
        work_item_id: u64,
        adopted_attempt_id: Option<u64>,
        merged_attempt_id: Option<u64>,
        reveal_map: &BTreeMap<u64, (Option<String>, Option<String>)>,
    ) -> bool {
        let mut updated = false;
        for list in self.data.messages.values_mut() {
            for msg in list.iter_mut() {
                if let Some(ref mut cmp) = msg.comparison {
                    if cmp.work_item_id == work_item_id {
                        if let Some(aid) = adopted_attempt_id {
                            cmp.adopted_attempt_id = Some(aid);
                        }
                        if let Some(aid) = merged_attempt_id {
                            cmp.merged_attempt_id = Some(aid);
                        }
                        for opt in &mut cmp.options {
                            if let Some((drv, bname)) = reveal_map.get(&opt.attempt_id) {
                                opt.revealed_driver = drv.clone();
                                opt.revealed_bot_name = bname.clone();
                            }
                        }
                        updated = true;
                    }
                }
            }
        }
        updated
    }

    pub fn hidden_work_items(&self) -> &BTreeSet<u64> {
        &self.data.hidden_work_items
    }

    pub fn hide_work_item(&mut self, work_item_id: u64) -> bool {
        let inserted = self.data.hidden_work_items.insert(work_item_id);
        while self.data.hidden_work_items.len() > MAX_TRACKED_WORK_ITEMS {
            self.data.hidden_work_items.pop_first();
        }
        inserted
    }

    /// F-09: Bound auxiliary maps so `chat.json` never grows unbounded toward the 2 MiB cap.
    fn prune_aux_maps(&mut self) {
        while self.data.work_item_channels.len() > MAX_TRACKED_WORK_ITEMS {
            self.data.work_item_channels.pop_first();
        }
        while self.data.notified_event_ids.len() > MAX_NOTIFIED_EVENTS {
            self.data.notified_event_ids.pop_first();
        }
        while self.data.work_item_contracts.len() > MAX_TRACKED_WORK_ITEMS {
            self.data.work_item_contracts.pop_first();
        }
        while self.data.work_item_handoffs.len() > MAX_TRACKED_HANDOFFS {
            self.data.work_item_handoffs.pop_first();
        }
        while self.data.compared_work_items.len() > MAX_TRACKED_WORK_ITEMS {
            self.data.compared_work_items.pop_first();
        }
        while self.data.handoff_notified_work_items.len() > MAX_TRACKED_WORK_ITEMS {
            self.data.handoff_notified_work_items.pop_first();
        }
        while self.data.adopted_work_items.len() > MAX_TRACKED_WORK_ITEMS {
            self.data.adopted_work_items.pop_first();
        }
        self.prune_action_proposals();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_message_with_attachments(
        &mut self,
        channel_id: String,
        role: ChatRole,
        bot_id: Option<String>,
        author_name: String,
        content: String,
        created_at_ms: u64,
        dispatch: Option<DispatchPlanRecord>,
        linked_work_item_ids: Vec<u64>,
        linked_attempt_ids: Vec<u64>,
        pending_confirmation: bool,
        attachments: Vec<ChatAttachmentRef>,
    ) -> ChatMessage {
        let id = self.data.next_message_id.max(1);
        self.data.next_message_id = id + 1;
        let msg = ChatMessage {
            id,
            channel_id: channel_id.clone(),
            role,
            bot_id,
            author_name,
            content,
            created_at_ms,
            dispatch,
            linked_work_item_ids,
            linked_attempt_ids,
            pending_confirmation,
            attachments,
            comparison: None,
            source_message_id: None,
            system_event: None,
            runs: Vec::new(),
            project: None,
            origin: None,
            device: None,
            typed: false,
            spoken: false,
            cards: Vec::new(),
        };
        self.data
            .messages
            .entry(channel_id)
            .or_default()
            .push(msg.clone());
        self.enforce_fifo_limit();
        msg
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_message(
        &mut self,
        channel_id: String,
        role: ChatRole,
        bot_id: Option<String>,
        author_name: String,
        content: String,
        created_at_ms: u64,
        dispatch: Option<DispatchPlanRecord>,
        linked_work_item_ids: Vec<u64>,
        linked_attempt_ids: Vec<u64>,
        pending_confirmation: bool,
    ) -> ChatMessage {
        self.append_message_with_attachments(
            channel_id,
            role,
            bot_id,
            author_name,
            content,
            created_at_ms,
            dispatch,
            linked_work_item_ids,
            linked_attempt_ids,
            pending_confirmation,
            Vec::new(),
        )
    }

    pub fn get_message(&self, message_id: u64) -> Option<&ChatMessage> {
        self.data
            .messages
            .values()
            .flat_map(|v| v.iter())
            .find(|m| m.id == message_id)
    }

    pub fn get_message_mut(&mut self, message_id: u64) -> Option<&mut ChatMessage> {
        self.data
            .messages
            .values_mut()
            .flat_map(|v| v.iter_mut())
            .find(|m| m.id == message_id)
    }

    /// Links a reply to the user message it answers and returns the updated reply.
    /// Removes the newest note about a failed turn and returns the messages it left unanswered.
    pub fn take_failed_turn(&mut self, channel_id: &str) -> Option<Vec<u64>> {
        let messages = self.data.messages.get_mut(channel_id)?;
        let at = messages.iter().rposition(|m| {
            matches!(m.system_event, Some(ChatSystemEvent::TurnFailed { .. }))
        })?;
        match messages.remove(at).system_event {
            Some(ChatSystemEvent::TurnFailed { message_ids, .. }) => Some(message_ids),
            _ => None,
        }
    }

    /// Messages of the user whose answer the user stopped.
    pub fn stopped_messages(&self, channel_id: &str) -> BTreeSet<u64> {
        let all = self.data.messages.get(channel_id).into_iter().flatten();
        all.filter_map(|m| match &m.system_event {
            Some(ChatSystemEvent::TurnFailed { reason, message_ids, .. }) if reason == "stopped" => {
                Some(message_ids.clone())
            }
            _ => None,
        })
        .flatten()
        .collect()
    }

    /// Puts older messages before the ones of a channel. They get new IDs.
    pub fn import_messages(&mut self, channel_id: &str, mut older: Vec<ChatMessage>) {
        let newer = self.data.messages.remove(channel_id).unwrap_or_default();
        let keep = MAX_CHAT_MESSAGES_TOTAL.saturating_sub(newer.len());
        older.drain(..older.len().saturating_sub(keep));
        older.extend(newer);
        for message in &mut older {
            message.id = self.data.next_message_id.max(1);
            self.data.next_message_id = message.id + 1;
        }
        self.data.messages.insert(channel_id.to_string(), older);
    }

    pub fn set_source_message(&mut self, reply_id: u64, source_id: u64) -> Option<ChatMessage> {
        let msg = self.get_message_mut(reply_id)?;
        msg.source_message_id = Some(source_id);
        Some(msg.clone())
    }

    pub fn remove_message(&mut self, channel_id: &str, message_id: u64) -> Option<ChatMessage> {
        let list = self.data.messages.get_mut(channel_id)?;
        let pos = list.iter().position(|m| m.id == message_id)?;
        let removed = list.remove(pos);
        if list.is_empty() {
            self.data.messages.remove(channel_id);
        }
        Some(removed)
    }

    pub fn total_messages(&self) -> usize {
        self.data.messages.values().map(Vec::len).sum()
    }

    /// F-06: Drop the oldest evictable non-pending message. NEVER evict `pending_confirmation`
    /// messages — returns `false` if no non-pending message exists.
    fn drop_oldest_message(&mut self) -> bool {
        let target = self
            .data
            .messages
            .iter()
            .filter_map(|(ch, list)| {
                list.iter()
                    .enumerate()
                    .find(|(_, m)| !m.pending_confirmation)
                    .map(|(idx, m)| (m.id, ch.clone(), idx))
            })
            .min_by_key(|(id, _, _)| *id)
            .map(|(_, ch, idx)| (ch, idx));

        let Some((ch, idx)) = target else {
            return false;
        };
        if let Some(list) = self.data.messages.get_mut(&ch) {
            if idx < list.len() {
                list.remove(idx);
            }
            if list.is_empty() {
                self.data.messages.remove(&ch);
            }
            return true;
        }
        false
    }

    fn enforce_fifo_limit(&mut self) {
        while self.total_messages() > MAX_CHAT_MESSAGES_TOTAL {
            if !self.drop_oldest_message() {
                break;
            }
        }
    }

    pub fn bot_proposals(&self) -> &[BotProposalRecord] {
        &self.data.bot_proposals
    }

    pub fn add_bot_proposal(&mut self, proposal: BotProposalRecord) {
        self.data.bot_proposals.push(proposal);
    }

    pub fn confirm_bot_proposal(
        &mut self,
        proposal_id: &str,
        created_bot_id: String,
    ) -> Option<BotProposalRecord> {
        let p = self
            .data
            .bot_proposals
            .iter_mut()
            .find(|p| p.id == proposal_id)?;
        p.confirmed = true;
        p.created_bot_id = Some(created_bot_id);
        Some(p.clone())
    }

    pub fn save(&mut self) -> Result<(), String> {
        self.prune_aux_maps();
        self.enforce_fifo_limit();
        if self.total_messages() > MAX_CHAT_MESSAGES_TOTAL {
            return Err(format!(
                "chat store cannot evict pending confirmations (exceeded {MAX_CHAT_MESSAGES_TOTAL} pending messages)"
            ));
        }
        let mut payload = serde_json::to_vec_pretty(&self.data)
            .map_err(|e| format!("failed to serialize chat store: {e}"))?;
        payload.push(b'\n');

        // Trim oldest non-pending messages if serialized store exceeds 2 MiB budget.
        while (payload.len() as u64) > MAX_CHAT_STORE_BYTES && self.drop_oldest_message() {
            payload = serde_json::to_vec_pretty(&self.data)
                .map_err(|e| format!("failed to serialize chat store: {e}"))?;
            payload.push(b'\n');
        }
        if (payload.len() as u64) > MAX_CHAT_STORE_BYTES {
            return Err(format!(
                "chat store exceeds maximum allowed size ({MAX_CHAT_STORE_BYTES} bytes) and remaining messages are pending confirmation"
            ));
        }

        save_chat_bytes_atomic(&self.path, &payload)
    }
}

fn load_chat_data(path: &Path) -> ChatStoreData {
    let Some(parent) = path.parent() else {
        return ChatStoreData::default();
    };
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return ChatStoreData::default();
    };

    #[cfg(unix)]
    let file = {
        use nix::errno::Errno;
        use nix::fcntl::{openat, OFlag};
        use nix::sys::stat::Mode;

        match std::fs::symlink_metadata(parent) {
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                warn!(path = %path.display(), "refusing to read chat store from symlink/non-dir parent");
                return ChatStoreData::default();
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return ChatStoreData::default();
            }
            Err(e) => {
                warn!(path = %path.display(), error = %e, "failed to stat chat store parent");
                return ChatStoreData::default();
            }
            Ok(_) => {}
        }

        let dir_fd = match crate::settings::open_verified_dir_fd(parent) {
            Ok(fd) => fd,
            Err(err) => {
                warn!(path = %path.display(), error = %err, "chat store parent dirfd verification failed");
                return ChatStoreData::default();
            }
        };

        match openat(
            &dir_fd,
            file_name,
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => File::from(fd),
            Err(Errno::ENOENT) => return ChatStoreData::default(),
            Err(err) => {
                warn!(path = %path.display(), error = %err, "failed to open chat store via dirfd openat");
                return ChatStoreData::default();
            }
        }
    };

    #[cfg(not(unix))]
    let file = {
        let _ = (parent, file_name);
        match File::open(path) {
            Ok(f) => f,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return ChatStoreData::default();
            }
            Err(err) => {
                warn!(path = %path.display(), error = %err, "failed to open chat store");
                return ChatStoreData::default();
            }
        }
    };

    match file.metadata() {
        Ok(m) if m.is_file() => {}
        _ => {
            warn!(path = %path.display(), "chat store path is not a regular file");
            return ChatStoreData::default();
        }
    }

    let mut buf = Vec::new();
    if let Err(err) = file.take(MAX_CHAT_STORE_BYTES + 1).read_to_end(&mut buf) {
        warn!(path = %path.display(), error = %err, "failed to read chat store");
        return ChatStoreData::default();
    }
    if (buf.len() as u64) > MAX_CHAT_STORE_BYTES {
        warn!(path = %path.display(), "chat store exceeds 2 MiB cap; falling back to empty");
        return ChatStoreData::default();
    }
    match serde_json::from_slice::<ChatStoreData>(&buf) {
        Ok(mut parsed) => {
            parsed
                .messages
                .retain(|ch, _| ch == FORMER_MAIN_CHANNEL || validate_channel_id(ch).is_ok());
            parsed
                .channel_context_floor
                .retain(|ch, floor| *floor > 0 && validate_channel_id(ch).is_ok());
            parsed
        }
        Err(err) => {
            warn!(path = %path.display(), error = %err, "corrupt chat store JSON; falling back to empty");
            ChatStoreData::default()
        }
    }
}

fn save_chat_bytes_atomic(path: &Path, payload: &[u8]) -> Result<(), String> {
    let _parent = path
        .parent()
        .ok_or_else(|| format!("chat path '{}' has no parent directory", path.display()))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| {
            !n.is_empty() && *n != "." && *n != ".." && !n.contains('/') && !n.contains('\\')
        })
        .ok_or_else(|| format!("chat path '{}' has invalid filename", path.display()))?;

    let canon_dir = ensure_settings_config_dir(path)?;

    #[cfg(unix)]
    {
        use nix::errno::Errno;
        use nix::fcntl::{openat, renameat, AtFlags, OFlag};
        use nix::sys::stat::{fchmod, fstatat, Mode, SFlag};
        use nix::unistd::fsync;

        let dir_fd = crate::settings::open_verified_dir_fd(&canon_dir)?;

        match fstatat(&dir_fd, file_name, AtFlags::AT_SYMLINK_NOFOLLOW) {
            Ok(st) => {
                let kind = SFlag::from_bits_truncate(st.st_mode);
                if kind.contains(SFlag::S_IFLNK) || !kind.contains(SFlag::S_IFREG) {
                    return Err(format!(
                        "refusing to write chat store through symlink or non-regular file '{}'",
                        path.display()
                    ));
                }
            }
            Err(Errno::ENOENT) => {}
            Err(e) => {
                return Err(format!(
                    "failed to inspect existing chat store '{}': {e}",
                    path.display()
                ));
            }
        }

        let seq = CHAT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(".{file_name}.tmp.{}.{seq}", std::process::id());
        let tmp_fd = openat(
            &dir_fd,
            tmp_name.as_str(),
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::from_bits_truncate(0o600),
        )
        .map_err(|e| format!("failed to create temp chat file '{tmp_name}': {e}"))?;
        let mut tmp_guard = crate::settings::OwnedTempFileGuard::new(&dir_fd, tmp_name.clone());

        fchmod(&tmp_fd, Mode::from_bits_truncate(0o600))
            .map_err(|e| format!("failed to chmod temp chat file '{tmp_name}': {e}"))?;

        let mut tmp_file = File::from(tmp_fd);
        tmp_file
            .write_all(payload)
            .map_err(|e| format!("failed to write temp chat file: {e}"))?;
        tmp_file
            .sync_all()
            .map_err(|e| format!("failed to sync temp chat file: {e}"))?;
        drop(tmp_file);

        renameat(&dir_fd, tmp_name.as_str(), &dir_fd, file_name)
            .map_err(|e| format!("failed to persist chat store '{}': {e}", path.display()))?;
        tmp_guard.disarm();

        fsync(&dir_fd).map_err(|e| {
            format!(
                "failed to fsync chat store directory '{}': {e}",
                canon_dir.display()
            )
        })?;
        Ok(())
    }

    #[cfg(not(unix))]
    {
        let _ = file_name;
        let mut tmp = tempfile::NamedTempFile::new_in(&canon_dir)
            .map_err(|e| format!("failed to create temp chat file: {e}"))?;
        tmp.as_file_mut()
            .write_all(payload)
            .map_err(|e| format!("failed to write temp chat file: {e}"))?;
        tmp.as_file_mut()
            .sync_all()
            .map_err(|e| format!("failed to sync temp chat file: {e}"))?;
        tmp.persist(path)
            .map_err(|e| format!("failed to persist chat store: {}", e.error))?;
        Ok(())
    }
}

// ============================================================================
// SuperAgent Denoising & Smart Hybrid Routing
// ============================================================================

/// Resolves enabled candidate Bots scoped strictly to `channel_id`.
pub fn resolve_channel_candidates(
    channel_id: &str,
    bots: &[BotProfile],
    groups: &[ChatGroup],
) -> Result<Vec<BotProfile>, String> {
    validate_channel_id(channel_id)?;
    if let Some(gid) = channel_id.strip_prefix("group:") {
        let grp = groups
            .iter()
            .find(|g| g.id == gid)
            .ok_or_else(|| format!("unknown chat group '{gid}'"))?;
        let enabled: Vec<BotProfile> = grp
            .member_bot_ids
            .iter()
            .filter_map(|mid| bots.iter().find(|b| b.id == *mid && b.enabled).cloned())
            .collect();
        if enabled.is_empty() {
            return Err(format!("chat group '{gid}' has no enabled member bots"));
        }
        return Ok(enabled);
    }
    if let Some(bid) = channel_id.strip_prefix("bot:") {
        let bot = bots
            .iter()
            .find(|b| b.id == bid)
            .cloned()
            .ok_or_else(|| format!("unknown bot '{bid}'"))?;
        if !bot.enabled {
            return Err(format!("bot '{bid}' is disabled"));
        }
        return Ok(vec![bot]);
    }
    Err(format!("unsupported channel_id '{channel_id}'"))
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn mention_right_boundary_ok(text: &str, end_byte: usize) -> bool {
    match text[end_byte..].chars().next() {
        None => true,
        Some(next_ch) => !is_word_char(next_ch),
    }
}

fn mention_left_boundary_ok(text: &str, start_byte: usize) -> bool {
    match text[..start_byte].chars().next_back() {
        None => true,
        Some(prev_ch) => !is_word_char(prev_ch),
    }
}

fn find_mention_outside_code(text: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let mut in_fence = false;
    let mut in_inline = false;
    let bytes = text.as_bytes();
    let needle_lower = needle.to_ascii_lowercase();
    let needle_len = needle.len();
    let mut i = 0usize;
    while i < bytes.len() {
        if text[i..].starts_with("```") {
            in_fence = !in_fence;
            i += 3;
            continue;
        }
        if !in_fence && bytes[i] == b'`' {
            in_inline = !in_inline;
            i += 1;
            continue;
        }
        if !in_fence
            && !in_inline
            && text.is_char_boundary(i)
            && i + needle_len <= bytes.len()
            && text.is_char_boundary(i + needle_len)
        {
            let slice = &text[i..i + needle_len];
            let matched = if needle.is_ascii() {
                slice.eq_ignore_ascii_case(&needle_lower)
            } else {
                slice == needle
            };
            if matched
                && mention_left_boundary_ok(text, i)
                && mention_right_boundary_ok(text, i + needle_len)
            {
                return Some(i);
            }
        }
        let ch_len = text[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }
    None
}

/// Bots that `text` mentions, in the order of their first mention.
pub fn mentioned_bots(text: &str, bots: &[BotProfile]) -> Vec<BotProfile> {
    let mut found: Vec<(usize, &BotProfile)> = bots
        .iter()
        .filter_map(|bot| {
            let at = [format!("@{}", bot.id), format!("@{}", bot.name)]
                .iter()
                .filter_map(|needle| find_mention_outside_code(text, needle))
                .min()?;
            Some((at, bot))
        })
        .collect();
    found.sort_by_key(|(at, _)| *at);
    found.into_iter().map(|(_, bot)| bot.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::default_bots;
    use tempfile::TempDir;

    #[test]
    fn channel_id_validation_rejects_traversal_and_bad_prefixes() {
        assert!(validate_channel_id("group:grp-delivery").is_ok());
        assert!(validate_channel_id("bot:bot-arch").is_ok());

        for bad in [
            "",
            "dm:bot-arch",
            "group:",
            "bot:",
            "group:../etc",
            "bot:a/b",
            "bot:a\\b",
            "bot:a:b",
            "superagent",
            "bot:x\n",
            "bot:bad id",
        ] {
            assert!(
                validate_channel_id(bad).is_err(),
                "expected channel_id '{bad}' to be rejected"
            );
        }
    }

    #[test]
    fn chat_store_persists_atomically_protects_pending_fifo_bounds_aux_maps_and_refuses_symlinks() {
        let tmp = TempDir::new().unwrap();
        let state_dir = tmp.path().join("state");
        std::fs::create_dir_all(&state_dir).unwrap();
        let chat_path = state_dir.join("chat.json");

        let mut store = ChatStore::load(chat_path.clone());
        // Message #1 is pending_confirmation -> MUST NOT be evicted by FIFO trim!
        let pending_msg = store.append_message(
            "bot:bot-arch".to_string(),
            ChatRole::Superagent,
            None,
            "SuperAgent".to_string(),
            "pending-plan".to_string(),
            900,
            None,
            Vec::new(),
            Vec::new(),
            true,
        );
        for i in 0..510u64 {
            store.append_message(
                "bot:bot-arch".to_string(),
                ChatRole::User,
                None,
                "You".to_string(),
                format!("msg-{i}"),
                1000 + i,
                None,
                Vec::new(),
                Vec::new(),
                false,
            );
        }
        assert_eq!(store.total_messages(), MAX_CHAT_MESSAGES_TOTAL);
        assert!(
            store.get_message(pending_msg.id).is_some(),
            "FIFO trim must protect pending_confirmation messages"
        );

        // F-09: Bound auxiliary maps cleanly
        for wid in 1..=520u64 {
            store.register_work_item_channel(wid, "group:grp-delivery".to_string());
        }
        assert_eq!(store.work_item_channels().len(), MAX_TRACKED_WORK_ITEMS);
        assert!(store.work_item_channel(1).is_none());
        assert_eq!(store.work_item_channel(520), Some("group:grp-delivery"));

        for eid in 1..=1020u64 {
            assert!(store.mark_event_notified(eid));
        }
        assert!(!store.mark_event_notified(1020));
        store.save().unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&chat_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let reloaded = ChatStore::load(chat_path.clone());
        assert_eq!(reloaded.total_messages(), MAX_CHAT_MESSAGES_TOTAL);
        assert!(reloaded.get_message(pending_msg.id).is_some());
        assert_eq!(reloaded.work_item_channel(520), Some("group:grp-delivery"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let sym_chat = state_dir.join("sym-chat.json");
            symlink(&chat_path, &sym_chat).unwrap();
            let loaded_sym = ChatStore::load(sym_chat.clone());
            assert_eq!(loaded_sym.total_messages(), 0);
            let mut writer = ChatStore::load(sym_chat);
            writer.append_message(
                "bot:bot-arch".to_string(),
                ChatRole::User,
                None,
                "You".to_string(),
                "nope".to_string(),
                1,
                None,
                Vec::new(),
                Vec::new(),
                false,
            );
            assert!(writer.save().is_err(), "save MUST refuse symlink target");
        }
    }

    fn say(store: &mut ChatStore, channel: &str, text: &str) -> u64 {
        store
            .append_message(
                channel.to_string(),
                ChatRole::User,
                None,
                "alice".to_string(),
                text.to_string(),
                1,
                None,
                vec![],
                vec![],
                false,
            )
            .id
    }

    #[test]
    fn reset_clears_context_without_deleting_messages_and_restore_undoes_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("chat.json");
        let ch = "bot:bot-ui";
        for command in ["new", "clear"] {
            let mut store = ChatStore::load(path.clone());
            store.data = ChatStoreData::default();
            let first = say(&mut store, ch, "one");
            let last = say(&mut store, ch, "two");
            store.set_channel_summary(
                ch.to_string(),
                crate::context_budget::ChannelCompactionSummary {
                    summary: "old summary".into(),
                    compacted_up_to_message_id: first,
                    compacted_message_count: 1,
                    updated_at_ms: 1,
                },
            );

            let reset = store.reset_context(ch, command, 2);
            assert_eq!(store.context_floor(ch), last);
            assert!(store.channel_summary(ch).is_none());
            assert_eq!(store.messages()[ch].len(), 3, "no message is deleted");
            store.save().unwrap();

            let mut store = ChatStore::load(path.clone());
            assert_eq!(store.context_floor(ch), last, "the floor survives a restart");
            assert!(store.restore_context(ch, last, 3).is_err());
            assert!(store.restore_context("superagent", reset.id, 3).is_err());
            let restored = store.restore_context(ch, reset.id, 3).unwrap();
            assert_eq!(
                restored.system_event,
                Some(ChatSystemEvent::ContextRestored {
                    restored_from_message_id: reset.id
                })
            );
            assert_eq!(store.context_floor(ch), 0);
            let summary = store.channel_summary(ch).unwrap();
            assert_eq!(summary.summary, "old summary");
            assert_eq!(summary.compacted_up_to_message_id, first);
            assert!(store.restore_context(ch, reset.id, 4).is_err());
        }
    }

    #[test]
    fn repeated_resets_skip_event_cards_and_restoring_the_older_one_covers_both() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut store = ChatStore::load(tmp.path().join("chat.json"));
        let ch = "superagent";
        let first = say(&mut store, ch, "one");
        let reset_a = store.reset_context(ch, "new", 2);
        // No new message: the floor stays on the last real message, not on the event card.
        store.reset_context(ch, "clear", 3);
        assert_eq!(store.context_floor(ch), first);
        let second = say(&mut store, ch, "two");
        let reset_b = store.reset_context(ch, "clear", 4);
        assert_eq!(store.context_floor(ch), second);

        store.restore_context(ch, reset_a.id, 5).unwrap();
        assert_eq!(store.context_floor(ch), 0);
        assert!(store.restore_context(ch, reset_b.id, 6).is_err());
    }

    #[test]
    fn system_event_text_is_bounded() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut store = ChatStore::load(tmp.path().join("chat.json"));
        let msg = store.append_system_event(
            "bot:bot-ui".into(),
            ChatSystemEvent::Remembered {
                bot_id: "bot-ui".into(),
                note: "字".repeat(5000),
            },
            "Saved to memory.".into(),
            1,
        );
        assert_eq!(store.get_message(msg.id), Some(&msg));
        let Some(ChatSystemEvent::Remembered { note, .. }) = msg.system_event else {
            panic!("expected a remembered event");
        };
        assert_eq!(note.chars().count(), MAX_SYSTEM_EVENT_NOTE_CHARS);
    }

    fn sample_proposal(id: usize, attempt_id: u64, content_bytes: usize) -> ActionProposalRecord {
        ActionProposalRecord {
            id: format!("act-{id}"),
            channel_id: "bot:bot-ui".into(),
            work_item_id: Some(1),
            attempt_id: Some(attempt_id),
            creator_bot_id: Some("bot-ui".into()),
            kind: ActionProposalKind::ContractUpdate {
                contract_id: "api".into(),
                title: "API".into(),
                content: "x".repeat(content_bytes),
                expected_sha256: String::new(),
            },
            summary: "update".into(),
            status: ActionProposalStatus::Pending,
            error: None,
            created_at_ms: 1,
            repo_path: None,
        }
    }

    #[test]
    fn action_proposals_are_bounded_and_pending_ones_are_never_evicted() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("chat.json");
        let mut store = ChatStore::load(path.clone());
        for i in 0..MAX_PENDING_PROPOSALS_PER_ATTEMPT {
            store.add_action_proposal(sample_proposal(i, 1, 1)).unwrap();
        }
        assert!(store.add_action_proposal(sample_proposal(50, 1, 1)).is_err());

        store
            .update_action_proposal("act-0", ActionProposalStatus::Dismissed, None)
            .unwrap();
        for i in 0..(MAX_ACTION_PROPOSALS - MAX_PENDING_PROPOSALS_PER_ATTEMPT) {
            store
                .add_action_proposal(sample_proposal(100 + i, 100 + i as u64, 1))
                .unwrap();
        }
        assert_eq!(store.action_proposals().len(), MAX_ACTION_PROPOSALS);
        // One more evicts the only resolved proposal. After that everything is pending.
        store
            .add_action_proposal(sample_proposal(900, 900, 1))
            .unwrap();
        assert!(store.action_proposal("act-0").is_none());
        assert!(store
            .add_action_proposal(sample_proposal(901, 901, 1))
            .is_err());
        assert!(store.action_proposal("act-901").is_none());

        store
            .update_action_proposal("act-1", ActionProposalStatus::Pending, Some("stale".into()))
            .unwrap();
        store.save().unwrap();
        let reloaded = ChatStore::load(path);
        let kept = reloaded.action_proposal("act-1").unwrap();
        assert_eq!(kept.status, ActionProposalStatus::Pending);
        assert_eq!(kept.error.as_deref(), Some("stale"));

        let mut big = ChatStore::load(tmp.path().join("big.json"));
        big.add_action_proposal(sample_proposal(1, 1, MAX_ACTION_PROPOSALS_BYTES - 100))
            .unwrap();
        assert!(big.add_action_proposal(sample_proposal(2, 2, 200)).is_err());
        assert_eq!(big.action_proposals().len(), 1);
    }

    #[test]
    fn handoff_store_caps_bytes_and_entries() {
        // M17: Handoff store enforces byte and entry caps
        let tmp = TempDir::new().unwrap();
        let mut store = ChatStore::load(tmp.path().join("chat.json"));
        let long_cjk = "中".repeat(1500);
        for wid in 1..=(MAX_TRACKED_HANDOFFS as u64 + 10) {
            store.set_work_item_handoff(wid, long_cjk.clone());
        }
        assert!(store.work_item_handoff(1).is_none());
        let last = store.work_item_handoff(MAX_TRACKED_HANDOFFS as u64 + 10).unwrap();
        assert!(last.len() <= MAX_HANDOFF_BYTES);
    }

    #[test]
    fn mentions_are_found_in_order_and_not_inside_code() {
        let bots = default_bots();
        let named = |text: &str| -> Vec<String> {
            mentioned_bots(text, &bots).into_iter().map(|b| b.id).collect()
        };
        assert_eq!(named("@小艺 先做，@bot-arch 再看"), ["bot-ui", "bot-arch"]);
        assert!(named("运行 `npx @小艺` 即可").is_empty());
        assert!(named("没有提到谁").is_empty());
    }
}
