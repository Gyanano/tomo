//! Turn outcome resolution and human clarification questions (`docs/ade-spec.md` v2.2 B04/B38).
//!
//! Wave 1 stub module: public types, replay fold hook, and signatures are locked for Wave 2.

use std::collections::BTreeMap;

use ade_policy::arbiter::{self, AuthenticatedHumanDecision};
use ade_proto::{
    AnswerChoice, AskId, AskOption, AttemptId, EventEnvelope, KernelDomainEvent, OptionId,
    TurnDowngrade, TurnId, TurnOutcome,
};

use super::Kernel;
use crate::error::KernelError;

/// Unanswered clarification question raised by an attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingQuestion {
    pub ask_id: AskId,
    pub attempt_id: AttemptId,
    pub question: String,
    pub options: Vec<AskOption>,
    pub recommended: Option<OptionId>,
    pub raised_at_ms: u64,
}

/// Replay-folded turn outcome and pending question state.
#[derive(Clone, Debug, Default)]
pub(super) struct TurnBook {
    pub(super) pending_questions: BTreeMap<AttemptId, PendingQuestion>,
    pub(super) answered_asks: BTreeMap<AskId, AnswerChoice>,
    pub(super) last_outcomes: BTreeMap<AttemptId, (TurnId, TurnOutcome, Option<TurnDowngrade>)>,
    pub(super) next_ask_id: u64,
}

impl Kernel {
    pub(super) fn fold_turns(&mut self, env: &EventEnvelope) {
        match &env.payload {
            KernelDomainEvent::TurnOutcomeResolved {
                turn_id,
                outcome,
                downgrade,
            } => {
                if let Some(aid) = env.attempt_id {
                    self.turns
                        .last_outcomes
                        .insert(aid, (*turn_id, outcome.clone(), *downgrade));
                }
            }
            KernelDomainEvent::AskRaised {
                ask_id,
                question,
                options,
                recommended,
            } => {
                self.turns.next_ask_id = self.turns.next_ask_id.max(ask_id.0);
                if let Some(aid) = env.attempt_id {
                    self.turns.pending_questions.insert(
                        aid,
                        PendingQuestion {
                            ask_id: *ask_id,
                            attempt_id: aid,
                            question: question.clone(),
                            options: options.clone(),
                            recommended: recommended.clone(),
                            raised_at_ms: env.timestamp_ms,
                        },
                    );
                }
            }
            KernelDomainEvent::HumanAnswered { ask_id, choice, .. } => {
                self.turns.next_ask_id = self.turns.next_ask_id.max(ask_id.0);
                self.turns.answered_asks.insert(*ask_id, choice.clone());
                if let Some(aid) = env.attempt_id {
                    if self
                        .turns
                        .pending_questions
                        .get(&aid)
                        .is_some_and(|q| q.ask_id == *ask_id)
                    {
                        self.turns.pending_questions.remove(&aid);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn pending_question(&self, attempt_id: AttemptId) -> Option<&PendingQuestion> {
        self.turns.pending_questions.get(&attempt_id)
    }

    pub fn resolve_turn_outcome(
        &mut self,
        _attempt_id: AttemptId,
        _turn_id: TurnId,
        _raw_outcome: Option<serde_json::Value>,
        _now_ms: u64,
    ) -> Result<(TurnOutcome, Option<TurnDowngrade>), KernelError> {
        Err(KernelError::InvalidState("not implemented".to_string()))
    }

    pub fn answer_question(
        &mut self,
        _decision: AuthenticatedHumanDecision<arbiter::AnswerQuestion>,
        _terms: arbiter::AnswerQuestion,
        _now_ms: u64,
    ) -> Result<(), KernelError> {
        Err(KernelError::InvalidState("not implemented".to_string()))
    }
}
