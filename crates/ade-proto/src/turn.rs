//! Turn outcome protocol types (`docs/ade-spec.md` v2.2 §3 Domain 1 B04, Domain 8 B38).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

pub const MAX_ASK_OPTIONS: usize = 4;
pub const MAX_ASK_QUESTION_BYTES: usize = 4000;
pub const MAX_OPTION_LABEL_BYTES: usize = 80;
pub const MAX_OPTION_DETAIL_BYTES: usize = 400;

/// Identifier of one clarification question raised by an attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AskId(pub u64);

/// Identifier of one option inside a clarification question.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OptionId(pub String);

/// One candidate choice shown on a question card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskOption {
    pub id: OptionId,
    pub label: String,
    #[serde(default)]
    pub effect: Option<String>,
    #[serde(default)]
    pub future_tradeoff: Option<String>,
}

/// Kind of completion declared by a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CompleteKind {
    NonCode,
    CodeCandidate,
}

/// What a yielded turn is waiting on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum YieldTarget {
    Children,
    Teammate,
}

/// Closed 4-variant turn outcome (`docs/ade-spec.md` v2.2 B04). Defaults to `AskHuman`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum TurnOutcome {
    AskHuman {
        question: String,
        #[serde(default)]
        options: Vec<AskOption>,
        #[serde(default)]
        recommended: Option<OptionId>,
    },
    Complete {
        kind: CompleteKind,
    },
    Continue,
    Yield {
        waiting_on: YieldTarget,
    },
}

impl Default for TurnOutcome {
    fn default() -> Self {
        Self::AskHuman {
            question: String::new(),
            options: Vec::new(),
            recommended: None,
        }
    }
}

/// Why the kernel downgraded a declared (or missing) turn outcome to `AskHuman`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TurnDowngrade {
    Undeclared,
    Malformed,
    ProtectedPath,
    Tainted,
    BudgetExhausted,
    UnknownEffect,
    MultipleCandidates,
    GuardFailed,
}

/// Human answer to one clarification card (`docs/ade-spec.md` v2.2 B38).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnswerChoice {
    Option(OptionId),
    FreeText(String),
}

/// Strictly decodes and validates a model-declared `TurnOutcome`.
/// Rejects overflow and invalid fields instead of truncating.
pub fn decode_turn_outcome(value: serde_json::Value) -> Result<TurnOutcome, String> {
    let outcome: TurnOutcome = serde_json::from_value(value)
        .map_err(|e| format!("malformed turn outcome: {e}"))?;
    if let TurnOutcome::AskHuman {
        ref question,
        ref options,
        ref recommended,
    } = outcome
    {
        if question.len() > MAX_ASK_QUESTION_BYTES {
            return Err(format!(
                "question exceeds {MAX_ASK_QUESTION_BYTES} bytes (got {})",
                question.len()
            ));
        }
        if options.len() > MAX_ASK_OPTIONS {
            return Err(format!(
                "options count exceeds {MAX_ASK_OPTIONS} (got {})",
                options.len()
            ));
        }
        let mut seen = BTreeSet::new();
        for opt in options {
            if opt.id.0.trim().is_empty() {
                return Err("option id must not be empty".to_string());
            }
            if !seen.insert(opt.id.0.as_str()) {
                return Err(format!("duplicate option id '{}'", opt.id.0));
            }
            let label_len = opt.label.len();
            if !(1..=MAX_OPTION_LABEL_BYTES).contains(&label_len) || opt.label.trim().is_empty() {
                return Err(format!(
                    "option '{}' label length must be 1..={MAX_OPTION_LABEL_BYTES} bytes (got {label_len})",
                    opt.id.0
                ));
            }
            if let Some(ref effect) = opt.effect {
                if effect.len() > MAX_OPTION_DETAIL_BYTES {
                    return Err(format!(
                        "option '{}' effect exceeds {MAX_OPTION_DETAIL_BYTES} bytes (got {})",
                        opt.id.0,
                        effect.len()
                    ));
                }
            }
            if let Some(ref tradeoff) = opt.future_tradeoff {
                if tradeoff.len() > MAX_OPTION_DETAIL_BYTES {
                    return Err(format!(
                        "option '{}' future_tradeoff exceeds {MAX_OPTION_DETAIL_BYTES} bytes (got {})",
                        opt.id.0,
                        tradeoff.len()
                    ));
                }
            }
        }
        if let Some(ref rec) = recommended {
            if !seen.contains(rec.0.as_str()) {
                return Err(format!(
                    "recommended option '{}' is not present in options",
                    rec.0
                ));
            }
        }
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn default_is_ask_human() {
        assert!(matches!(TurnOutcome::default(), TurnOutcome::AskHuman { .. }));
    }

    #[test]
    fn decode_rejects_overflow_duplicates_and_bad_recommended() {
        assert!(decode_turn_outcome(json!({
            "AskHuman": { "question": "a".repeat(MAX_ASK_QUESTION_BYTES + 1) }
        }))
        .is_err());
        assert!(decode_turn_outcome(json!({
            "AskHuman": {
                "question": "q",
                "options": (0..5).map(|i| json!({ "id": format!("o{i}"), "label": "ok" })).collect::<Vec<_>>()
            }
        }))
        .is_err());
        assert!(decode_turn_outcome(json!({
            "AskHuman": {
                "question": "q",
                "options": [
                    { "id": "a", "label": "one" },
                    { "id": "a", "label": "two" }
                ]
            }
        }))
        .is_err());
        assert!(decode_turn_outcome(json!({
            "AskHuman": {
                "question": "q",
                "options": [{ "id": "a", "label": "x".repeat(81) }]
            }
        }))
        .is_err());
        assert!(decode_turn_outcome(json!({
            "AskHuman": {
                "question": "q",
                "options": [{ "id": "a", "label": "ok", "effect": "e".repeat(401) }]
            }
        }))
        .is_err());
        assert!(decode_turn_outcome(json!({
            "AskHuman": {
                "question": "q",
                "options": [{ "id": "a", "label": "ok", "future_tradeoff": "t".repeat(401) }]
            }
        }))
        .is_err());
        assert!(decode_turn_outcome(json!({
            "AskHuman": {
                "question": "q",
                "options": [{ "id": "a", "label": "ok" }],
                "recommended": "b"
            }
        }))
        .is_err());
        assert!(decode_turn_outcome(json!({
            "AskHuman": {
                "question": "q",
                "options": [{ "id": "a", "label": "ok", "effect": "now", "future_tradeoff": "later" }],
                "recommended": "a"
            }
        }))
        .is_ok());
        assert!(decode_turn_outcome(json!({ "Complete": { "kind": "NonCode" } })).is_ok());
        assert!(decode_turn_outcome(json!("Continue")).is_ok());
        assert!(decode_turn_outcome(json!({ "Yield": { "waiting_on": "Teammate" } })).is_ok());
    }
}
