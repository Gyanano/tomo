//! Cards that a Bot shows in its chat: choices, comparisons, states and a few numbers.
//!
//! A card is data. The app draws it with its own parts, and messengers get it in words. All that a
//! card can do is to say something for the user, so it can never approve, merge or delete.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::chat::{CardAnswer, CardPick, ChatCard, ChatMessage, ChatRole};

/// Cards in one answer.
const MAX_CARDS: usize = 2;
const MAX_BYTES: usize = 8 * 1024;
const MAX_BLOCKS: usize = 12;
const MAX_OPTIONS: usize = 8;
const MAX_ITEMS: usize = 12;
const MAX_COLUMNS: usize = 3;
const MAX_LABEL: usize = 60;
const MAX_NOTE: usize = 200;
const MAX_TEXT: usize = 1_500;
const MAX_OWN_WORDS: usize = 2_000;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Block {
    Text {
        text: String,
    },
    Choices {
        #[serde(default)]
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        options: Vec<Choice>,
        #[serde(default)]
        multi: bool,
        #[serde(default)]
        other: bool,
    },
    Facts {
        /// Heads of the columns of a comparison.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        columns: Vec<String>,
        items: Vec<Fact>,
    },
    Steps {
        items: Vec<Step>,
    },
    Bars {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        unit: String,
        items: Vec<Bar>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(from = "ChoiceIn")]
struct Choice {
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    badge: Option<String>,
    /// Shown as a dot, as `#rrggbb`.
    #[serde(skip_serializing_if = "Option::is_none")]
    color: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    disabled: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ChoiceIn {
    Label(String),
    Full {
        label: String,
        #[serde(default)]
        note: Option<String>,
        #[serde(default)]
        badge: Option<String>,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        disabled: bool,
    },
}

impl From<ChoiceIn> for Choice {
    fn from(raw: ChoiceIn) -> Self {
        match raw {
            ChoiceIn::Label(label) => Self { label, note: None, badge: None, color: None, disabled: false },
            ChoiceIn::Full { label, note, badge, color, disabled } => Self { label, note, badge, color, disabled },
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fact {
    label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value: Option<String>,
    /// One for each column.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    values: Vec<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StepState {
    Todo,
    Running,
    Done,
    Blocked,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    label: String,
    state: StepState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    /// Task that a click opens. Comes as `t12` and is kept as a number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    task: Option<Value>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bar {
    label: String,
    value: f64,
}

fn is_cjk(text: &str) -> bool {
    text.chars().any(|c| ('\u{3400}'..='\u{9fff}').contains(&c))
}

fn short(name: &str, text: &mut String, max: usize) -> Result<(), String> {
    *text = text.trim().to_string();
    let size = text.chars().count();
    match size {
        0 => Err(format!("{name} is empty")),
        _ if size > max => Err(format!("{name} has {size} characters; at most {max} fit")),
        _ => Ok(()),
    }
}

fn maybe(name: &str, text: &mut Option<String>, max: usize) -> Result<(), String> {
    if text.as_ref().is_some_and(|t| t.trim().is_empty()) {
        *text = None;
    }
    text.as_mut().map_or(Ok(()), |t| short(name, t, max))
}

fn count(name: &str, len: usize, least: usize, most: usize) -> Result<(), String> {
    match (least..=most).contains(&len) {
        true => Ok(()),
        false => Err(format!("{name} has {len} entries; {least} to {most} are possible")),
    }
}

fn number(n: f64) -> String {
    let text = format!("{n:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl Block {
    fn check(&mut self, n: usize, known: &dyn Fn(u64) -> bool) -> Result<(), String> {
        match self {
            Self::Text { text } => short("text", text, MAX_TEXT),
            Self::Choices { id, title, options, .. } => {
                if id.trim().is_empty() {
                    *id = format!("c{n}");
                }
                maybe("title", title, MAX_LABEL)?;
                count("options", options.len(), 2, MAX_OPTIONS)?;
                for (i, o) in options.iter_mut().enumerate() {
                    short(&format!("options[{i}].label"), &mut o.label, MAX_LABEL)?;
                    maybe(&format!("options[{i}].note"), &mut o.note, MAX_NOTE)?;
                    maybe(&format!("options[{i}].badge"), &mut o.badge, 16)?;
                    let hex = |c: &String| c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|c| c.is_ascii_hexdigit());
                    if o.color.as_ref().is_some_and(|c| !hex(c)) {
                        return Err(format!("options[{i}].color must look like #0b5d3b"));
                    }
                }
                let mut labels: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
                labels.sort_unstable();
                labels.dedup();
                if labels.len() < options.len() {
                    return Err("two options have the same label".to_string());
                }
                match options.iter().all(|o| o.disabled) {
                    true => Err("every option is disabled".to_string()),
                    false => Ok(()),
                }
            }
            Self::Facts { columns, items } => {
                count("items", items.len(), 1, MAX_ITEMS)?;
                count("columns", columns.len(), 0, MAX_COLUMNS)?;
                for (i, c) in columns.iter_mut().enumerate() {
                    short(&format!("columns[{i}]"), c, MAX_LABEL)?;
                }
                let wide = columns.len().max(1);
                for (i, fact) in items.iter_mut().enumerate() {
                    short(&format!("items[{i}].label"), &mut fact.label, MAX_LABEL)?;
                    if let Some(value) = fact.value.take() {
                        fact.values.insert(0, value);
                    }
                    if fact.values.len() != wide {
                        return Err(format!("items[{i}] needs {wide} values, one for each column"));
                    }
                    for v in &mut fact.values {
                        short(&format!("items[{i}].values"), v, MAX_NOTE)?;
                    }
                }
                Ok(())
            }
            Self::Steps { items } => {
                count("items", items.len(), 1, MAX_ITEMS)?;
                for (i, step) in items.iter_mut().enumerate() {
                    short(&format!("items[{i}].label"), &mut step.label, MAX_LABEL)?;
                    maybe(&format!("items[{i}].note"), &mut step.note, MAX_NOTE)?;
                    let Some(task) = step.task.take().filter(|t| !t.is_null()) else { continue };
                    let raw = task.as_str().map_or_else(|| task.to_string(), str::to_string);
                    let id = raw.trim().trim_start_matches(['t', 'T', '#']).parse().ok().filter(|id| known(*id));
                    let id: u64 = id.ok_or_else(|| format!("items[{i}].task '{raw}' is unknown; see list_tasks"))?;
                    step.task = Some(id.into());
                }
                Ok(())
            }
            Self::Bars { max, unit, items } => {
                count("items", items.len(), 1, MAX_ITEMS)?;
                *unit = unit.trim().to_string();
                if unit.chars().count() > 12 {
                    return Err("unit is too long".to_string());
                }
                for (i, bar) in items.iter_mut().enumerate() {
                    short(&format!("items[{i}].label"), &mut bar.label, MAX_LABEL)?;
                    if !bar.value.is_finite() || bar.value < 0.0 {
                        return Err(format!("items[{i}].value must be 0 or more"));
                    }
                }
                let top = items.iter().map(|b| b.value).fold(0.0, f64::max);
                match *max {
                    Some(m) if m < top || m <= 0.0 => Err(format!("max is {m}, but a value is {top}")),
                    Some(_) => Ok(()),
                    None => {
                        *max = Some(if top > 0.0 { top } else { 1.0 });
                        Ok(())
                    }
                }
            }
        }
    }

    fn words(&self) -> String {
        let pair = |label: &str, rest: &str| match is_cjk(label) || is_cjk(rest) {
            true => format!("{label}：{rest}"),
            false => format!("{label}: {rest}"),
        };
        let lines: Vec<String> = match self {
            Self::Text { text } => vec![text.clone()],
            Self::Choices { title, options, .. } => {
                let mut open = 0;
                let options = options.iter().map(|o| {
                    let badge = match &o.badge {
                        Some(b) if is_cjk(b) => format!("（{b}）"),
                        Some(b) => format!(" ({b})"),
                        None => String::new(),
                    };
                    let head = format!("{}{badge}", o.label);
                    let line = o.note.as_ref().map_or(head.clone(), |note| pair(&head, note));
                    // The number is how the user answers in a messenger.
                    if o.disabled {
                        return format!("- {line}");
                    }
                    open += 1;
                    format!("{open}. {line}")
                });
                title.clone().into_iter().chain(options).collect()
            }
            Self::Facts { columns, items } if columns.is_empty() => {
                items.iter().map(|f| format!("- {}", pair(&f.label, &f.values.join(" ")))).collect()
            }
            Self::Facts { columns, items } => columns
                .iter()
                .enumerate()
                .flat_map(|(n, head)| {
                    let rows = items.iter().map(move |f| format!("- {}", pair(&f.label, &f.values[n])));
                    std::iter::once(format!("**{head}**")).chain(rows)
                })
                .collect(),
            Self::Steps { items } => items
                .iter()
                .map(|s| {
                    let mark = match s.state {
                        StepState::Todo => "[ ]",
                        StepState::Running => "[…]",
                        StepState::Done => "[x]",
                        StepState::Blocked => "[!]",
                    };
                    format!("{mark} {}", s.note.as_ref().map_or(s.label.clone(), |note| pair(&s.label, note)))
                })
                .collect(),
            Self::Bars { max, unit, items } => items
                .iter()
                .map(|b| {
                    let of = match max {
                        Some(m) if unit != "%" && items.iter().all(|b| b.value < *m) => format!(" / {}", number(*m)),
                        _ => String::new(),
                    };
                    format!("- {}", pair(&b.label, &format!("{}{of}{unit}", number(b.value))))
                })
                .collect(),
        };
        lines.join("\n")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CardIn {
    #[serde(default)]
    title: Option<String>,
    blocks: Value,
}

/// Reads a card of a Bot. An error says where it is wrong, so that the Bot can write it again.
pub(super) fn read(raw: Value, known: &dyn Fn(u64) -> bool) -> Result<ChatCard, String> {
    if raw.to_string().len() > MAX_BYTES {
        return Err(format!("the card is larger than {} KB; show less", MAX_BYTES / 1024));
    }
    let CardIn { mut title, blocks } = serde_json::from_value(raw).map_err(|e| e.to_string())?;
    maybe("title", &mut title, MAX_LABEL)?;
    // Some engines hand over lists as text.
    let blocks = match blocks {
        Value::String(s) => serde_json::from_str(&s).map_err(|e| format!("blocks: {e}"))?,
        other => other,
    };
    let Value::Array(blocks) = blocks else { return Err("blocks must be a list".to_string()) };
    count("blocks", blocks.len(), 1, MAX_BLOCKS)?;
    let mut kept = Vec::new();
    let mut words: Vec<String> = title.iter().map(|t| format!("**{t}**")).collect();
    let mut ids = Vec::new();
    for (n, block) in blocks.into_iter().enumerate() {
        let at = |e: String| format!("blocks[{n}]: {e}");
        let mut block: Block = serde_json::from_value(block).map_err(|e| at(e.to_string()))?;
        block.check(n, known).map_err(at)?;
        if let Block::Choices { id, .. } = &block {
            if ids.contains(id) {
                return Err(at(format!("the id '{id}' is used twice")));
            }
            ids.push(id.clone());
        }
        words.push(block.words());
        kept.push(serde_json::to_value(block).map_err(|e| at(e.to_string()))?);
    }
    Ok(ChatCard { v: 1, title, blocks: kept, text: words.join("\n\n"), answer: None })
}

/// Adds a card to those of a turn.
pub(super) fn add(cards: &std::sync::Mutex<Vec<ChatCard>>, card: ChatCard) -> Result<(), String> {
    let mut cards = cards.lock().unwrap_or_else(|e| e.into_inner());
    // The same card again corrects the first one.
    if card.title.is_some() {
        if let Some(old) = cards.iter_mut().find(|c| c.title == card.title) {
            *old = card;
            return Ok(());
        }
    }
    if cards.len() >= MAX_CARDS {
        return Err(format!("there are {MAX_CARDS} cards already; write the rest as text"));
    }
    cards.push(card);
    Ok(())
}

fn choices(card: &ChatCard) -> Vec<Block> {
    let blocks = card.blocks.iter().filter_map(|b| serde_json::from_value(b.clone()).ok());
    blocks.filter(|b| matches!(b, Block::Choices { .. })).collect()
}

/// Whether the user can answer a card.
pub(super) fn asks(card: &ChatCard) -> bool {
    card.answer.is_none() && !choices(card).is_empty()
}

/// The options of a card that asks one thing with one answer, as buttons. `message` shows the card.
pub(super) fn buttons(card: &ChatCard, message: u64, at: usize) -> Vec<super::im::Choice> {
    let mut all = choices(card);
    let Some(Block::Choices { id, options, multi: false, .. }) = all.pop().filter(|_| all.is_empty()) else {
        return Vec::new();
    };
    let open = options.into_iter().filter(|o| !o.disabled);
    open.map(|o| super::im::Choice {
        label: o.label,
        value: serde_json::json!({ "tomo": "card", "message": message, "card": at, "id": id }),
    })
    .collect()
}

/// What the user says by choosing `picks`. These words, and nothing else, go to the Bot.
pub(super) fn words_of(card: &ChatCard, picks: &BTreeMap<String, Vec<String>>) -> Result<String, String> {
    let choices = choices(card);
    let mut lines = Vec::new();
    for block in &choices {
        let Block::Choices { id, title, options, multi, other } = block else { continue };
        let said: Vec<&str> = picks.get(id).into_iter().flatten().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        if said.is_empty() {
            return Err("something is not chosen yet".to_string());
        }
        if said.len() > 1 && !multi {
            return Err("only one answer is possible".to_string());
        }
        for word in &said {
            let listed = options.iter().any(|o| !o.disabled && o.label == *word);
            if !listed && !(*other && word.chars().count() <= MAX_OWN_WORDS) {
                return Err("this answer is not on the card".to_string());
            }
        }
        let said = said.join(if said.iter().any(|s| is_cjk(s)) { "、" } else { ", " });
        lines.push(match title.as_ref().filter(|_| choices.len() > 1) {
            Some(t) if is_cjk(t) => format!("{t}：{said}"),
            Some(t) => format!("{t}: {said}"),
            None => said,
        });
    }
    match lines.is_empty() {
        true => Err("there is nothing to answer".to_string()),
        false => Ok(lines.join("\n")),
    }
}

/// What a number means that the user sends from a messenger, where a card is only text.
pub(super) fn by_number(messages: &[ChatMessage], text: &str) -> Option<CardPick> {
    let last = messages.iter().rev().find(|m| m.system_event.is_none())?;
    if last.role == ChatRole::User {
        return None;
    }
    let (card, asked) = last.cards.iter().enumerate().find(|(_, c)| asks(c))?;
    let mut all = choices(asked);
    let Some(Block::Choices { id, options, multi, .. }) = all.pop().filter(|_| all.is_empty()) else { return None };
    let text = text.trim().trim_end_matches(['.', '。']);
    let numbers: Option<Vec<usize>> = text
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | '、'))
        .filter(|p| !p.is_empty())
        .map(|p| p.parse().ok())
        .collect();
    let numbers = numbers.filter(|n| !n.is_empty() && (multi || n.len() == 1))?;
    let open: Vec<&Choice> = options.iter().filter(|o| !o.disabled).collect();
    let said: Option<Vec<String>> =
        numbers.iter().map(|n| n.checked_sub(1).and_then(|n| open.get(n)).map(|o| o.label.clone())).collect();
    Some(CardPick { message: last.id, card, picks: BTreeMap::from([(id, said?)]) })
}

pub(super) fn answered(pick: &CardPick, message: u64, now_ms: u64) -> CardAnswer {
    CardAnswer { picks: pick.picks.clone(), message, at_ms: now_ms }
}

/// Describes the tool. Every turn carries this, so it is short.
pub(super) fn spec() -> Value {
    serde_json::json!({
        "name": "show_card",
        "description": "Show a card below your answer, which then does not repeat it. Use it when the user has to choose (2 to 8 options), to compare options side by side, or for the state of several things or a few numbers. Plain answers, code and long tables stay text. The user's choice arrives as their next message. Example: {\"title\":\"Sign-in\",\"blocks\":[{\"kind\":\"facts\",\"columns\":[\"Sessions\",\"Tokens\"],\"items\":[{\"label\":\"Effort\",\"values\":[\"small\",\"4 files\"]}]},{\"kind\":\"choices\",\"options\":[{\"label\":\"Sessions\",\"note\":\"fits what is there\",\"badge\":\"Recommended\"},{\"label\":\"Tokens\"}]}]}",
        "inputSchema": { "type": "object", "required": ["blocks"], "properties": {
            "title": { "type": "string", "description": "Short, in the user's language" },
            "blocks": { "type": "array", "description": "From top to bottom", "items": {
                "type": "object", "required": ["kind"], "properties": {
                    "kind": { "type": "string", "enum": ["text", "choices", "facts", "steps", "bars"] },
                    "text": { "type": "string", "description": "text: short Markdown" },
                    "title": { "type": "string", "description": "choices: what is asked, needed if a card has several" },
                    "options": { "type": "array", "description": "choices: 2 to 8", "items": { "type": "object", "required": ["label"], "properties": {
                        "label": { "type": "string" }, "note": { "type": "string" }, "badge": { "type": "string" }, "color": { "type": "string", "description": "#rrggbb, when the choice is about a color" }, "disabled": { "type": "boolean" }
                    } } },
                    "multi": { "type": "boolean", "description": "choices: several can be chosen" },
                    "other": { "type": "boolean", "description": "choices: the user can also write an own answer" },
                    "columns": { "type": "array", "items": { "type": "string" }, "description": "facts: heads of up to 3 things to compare" },
                    "max": { "type": "number", "description": "bars: value of a full bar" },
                    "unit": { "type": "string", "description": "bars: such as %" },
                    "items": { "type": "array", "description": "facts: {label, values: one per column}. steps: {label, state: todo|running|done|blocked, note, task: such as t12, which a click opens}. bars: {label, value}", "items": { "type": "object" } }
                }
            } }
        } }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn card(raw: Value) -> Result<ChatCard, String> {
        read(raw, &|id| id == 12)
    }

    fn engine() -> ChatCard {
        card(json!({ "title": "选一个引擎", "blocks": [
            { "kind": "text", "text": "我建议 Codex。" },
            { "kind": "choices", "id": "e", "options": [
                { "label": "Codex", "note": "已登录", "badge": "推荐" },
                { "label": "agy", "note": "还没登录", "disabled": true },
                "Claude Code"
            ], "other": true }
        ] }))
        .unwrap()
    }

    #[test]
    fn a_card_is_also_there_in_words() {
        assert_eq!(
            engine().text,
            "**选一个引擎**\n\n我建议 Codex。\n\n1. Codex（推荐）：已登录\n- agy：还没登录\n2. Claude Code"
        );
        let all = card(json!({ "blocks": [
            { "kind": "facts", "columns": ["A", "B"], "items": [{ "label": "Cost", "values": ["low", "high"] }] },
            { "kind": "facts", "items": [{ "label": "Port", "value": "80" }] },
            { "kind": "steps", "items": [{ "label": "Build", "state": "blocked", "note": "2 tests fail", "task": "t12" }] },
            { "kind": "bars", "unit": "%", "max": 100, "items": [{ "label": "Claude", "value": 62.5 }] }
        ] }))
        .unwrap();
        assert_eq!(
            all.text,
            "**A**\n- Cost: low\n**B**\n- Cost: high\n\n- Port: 80\n\n[!] Build: 2 tests fail\n\n- Claude: 62.5%"
        );
        assert_eq!(all.blocks[2]["items"][0]["task"], 12);
    }

    #[test]
    fn a_wrong_card_says_where() {
        for (raw, words) in [
            (json!({ "blocks": [{ "kind": "chart" }] }), "blocks[0]: unknown variant `chart`, expected one of `text`"),
            (json!({ "blocks": [{ "kind": "text", "text": "a", "color": "red" }] }), "blocks[0]: unknown field `color`"),
            (json!({ "blocks": [{ "kind": "choices", "options": ["a"] }] }), "blocks[0]: options has 1 entries"),
            (json!({ "blocks": [{ "kind": "choices", "options": ["a", "a"] }] }), "the same label"),
            (json!({ "blocks": [{ "kind": "choices", "options": ["a", { "label": "b", "color": "url(x)" }] }] }), "options[1].color"),
            (json!({ "blocks": [{ "kind": "steps", "items": [{ "label": "a", "state": "done", "task": "t9" }] }] }), "'t9' is unknown"),
            (json!({ "blocks": [{ "kind": "bars", "max": 5, "items": [{ "label": "a", "value": 9 }] }] }), "max is 5"),
            (json!({ "blocks": [{ "kind": "facts", "columns": ["a", "b"], "items": [{ "label": "a", "value": "1" }] }] }), "needs 2 values"),
            (json!({ "blocks": [{ "kind": "text", "text": "x".repeat(9000) }] }), "larger than 8 KB"),
            (json!({ "blocks": [] }), "blocks has 0 entries"),
        ] {
            let e = card(raw).unwrap_err();
            assert!(e.contains(words), "{e}");
        }
        assert!(card(json!({ "blocks": "[{\"kind\":\"text\",\"text\":\"a\"}]" })).is_ok());
    }

    #[test]
    fn an_answer_says_only_what_the_card_shows() {
        let card = engine();
        let say = |words: &[&str]| {
            words_of(&card, &BTreeMap::from([("e".to_string(), words.iter().map(|w| w.to_string()).collect())]))
        };
        assert_eq!(say(&["Codex"]).unwrap(), "Codex");
        assert_eq!(say(&["my own"]).unwrap(), "my own");
        assert!(say(&["Codex", "Claude Code"]).is_err());
        assert!(say(&[]).is_err());
        let strict = self::card(json!({ "blocks": [
            { "kind": "choices", "id": "a", "title": "Color", "options": ["Red", "Blue"] },
            { "kind": "choices", "id": "b", "title": "放哪里", "options": ["左", "右", "中"], "multi": true }
        ] }))
        .unwrap();
        let picks = |a: &str| {
            BTreeMap::from([("a".to_string(), vec![a.to_string()]), ("b".to_string(), vec!["左".to_string(), "中".to_string()])])
        };
        assert_eq!(words_of(&strict, &picks("Red")).unwrap(), "Color: Red\n放哪里：左、中");
        assert!(words_of(&strict, &picks("Green")).is_err());
    }

    #[test]
    fn a_number_from_a_messenger_chooses() {
        let mut store = crate::chat::ChatStore::load(std::env::temp_dir().join("tomo-no-such-cards.json"));
        let mut add = |role: ChatRole, cards: Vec<ChatCard>| {
            let id = store
                .append_message("c".into(), role, None, "x".into(), "t".into(), 1, None, vec![], vec![], false)
                .id;
            store.get_message_mut(id).unwrap().cards = cards;
            store.messages()["c"].clone()
        };
        let all = add(ChatRole::Bot, vec![engine()]);
        let said = |all: &[ChatMessage], t: &str| by_number(all, t).map(|p| p.picks["e"].clone());
        // The number counts only what can be chosen, as the words do.
        assert_eq!(said(&all, " 2. "), Some(vec!["Claude Code".to_string()]));
        for other in ["3", "0", "1 2", "two", "", "2 please"] {
            assert_eq!(said(&all, other), None, "{other}");
        }
        assert_eq!(said(&add(ChatRole::User, vec![]), "1"), None, "the user went on already");
    }
}
