//! The only decoder for persisted WAL events (`docs/ade-spec.md` v2.2 §5.2 B43).
//!
//! `orchestrator.rs` and `recovery.rs` both read history through [`decode_history`], and every
//! append in `wal.rs` passes [`validate_v4_envelope`]. Migration is a conservative read-time
//! interpretation: rows on disk are never rewritten, and facts v2/v3 did not record stay unknown.

use std::collections::BTreeSet;

use ade_proto::{
    AttemptId, AttentionKey, AttentionKind, AttentionRequired, AttentionScope, EffectId,
    EffectPhase, EventEnvelope, KernelDomainEvent, MergeAuthorization, PolicyDecisionKind,
    Principal, ResumeAuthority, WaitReason, WorkItemId,
};
use serde_json::Value;

use crate::error::KernelError;

pub const OLDEST_READABLE_SCHEMA: u16 = 2;

/// `(seq_id, schema_version, envelope_json)` as stored in `wal_events`.
pub type RawWalRow = (u64, u16, String);

/// Why a row, and with it the aggregate it belongs to, cannot be recovered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryBlock {
    pub seq_id: u64,
    pub schema_version: u16,
    /// Best-effort identity of the affected aggregate. Both `None` means the whole repository.
    pub work_item_id: Option<WorkItemId>,
    pub attempt_id: Option<AttemptId>,
    pub detail: String,
}

impl HistoryBlock {
    pub fn attention(&self) -> AttentionRequired {
        let dedupe_key = format!("recovery:blocked-event:{}", self.seq_id);
        let scope = match (self.attempt_id, self.work_item_id) {
            (Some(aid), _) => AttentionScope::Attempt(aid),
            (None, Some(wid)) => AttentionScope::WorkItem(wid),
            (None, None) => AttentionScope::System,
        };
        AttentionRequired {
            key: AttentionKey::new(
                scope,
                AttentionKind::RecoveryBlocked,
                self.seq_id.to_string(),
            ),
            dedupe_key,
            reason: WaitReason::RecoveryUnknown,
            blocking: true,
            work_item_id: self.work_item_id,
            attempt_id: self.attempt_id,
            request_id: None,
            summary: self.to_string(),
            manifest_digest_hex: None,
            protected_paths: Vec::new(),
        }
    }
}

impl std::fmt::Display for HistoryBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "WAL event at seq {} (schema_version {}) blocks recovery: {}",
            self.seq_id, self.schema_version, self.detail
        )
    }
}

impl From<HistoryBlock> for KernelError {
    fn from(b: HistoryBlock) -> Self {
        KernelError::RecoveryBlocked(b.to_string())
    }
}

/// Decodes all rows in order. Returns the valid prefix and the first blocking row, if any.
pub fn decode_history(rows: &[RawWalRow]) -> (Vec<EventEnvelope>, Option<HistoryBlock>) {
    let mut out: Vec<EventEnvelope> = Vec::with_capacity(rows.len());
    for row in rows {
        match decode_historical_event(row, out.last()) {
            Ok(env) => out.push(env),
            Err(block) => return (out, Some(block)),
        }
    }
    (out, None)
}

/// Decodes one row and migrates v2/v3 payloads to the v4 in-memory form. The returned envelope
/// keeps its original `schema_version` as the provenance marker.
pub fn decode_historical_event(
    row: &RawWalRow,
    prev: Option<&EventEnvelope>,
) -> Result<EventEnvelope, HistoryBlock> {
    let (seq_id, schema_version, json) = row;
    let mut value: Value = serde_json::from_str(json).unwrap_or(Value::Null);
    let id_of = |v: &Value, field: &str| v.get(field).and_then(Value::as_u64);
    let work_item_id = id_of(&value, "work_item_id").map(WorkItemId);
    let attempt_id = id_of(&value, "attempt_id").map(AttemptId);
    let block = |detail: String| HistoryBlock {
        seq_id: *seq_id,
        schema_version: *schema_version,
        work_item_id,
        attempt_id,
        detail,
    };

    if !(OLDEST_READABLE_SCHEMA..=EventEnvelope::CURRENT_SCHEMA_VERSION).contains(schema_version) {
        return Err(block("unsupported schema_version".into()));
    }
    let legacy = *schema_version < 4;
    if legacy {
        migrate_legacy(&mut value, attempt_id);
    }
    // Unknown payload variants, principals, or enum values fail here instead of being skipped.
    let env: EventEnvelope = serde_json::from_value(value)
        .map_err(|e| block(format!("unknown or malformed event: {e}")))?;

    if env.schema_version != *schema_version {
        return Err(block("row and envelope disagree on schema_version".into()));
    }
    if env.seq_id != *seq_id {
        return Err(block("row and envelope disagree on seq_id".into()));
    }
    if env.causation_id.is_some_and(|c| c >= env.seq_id) {
        return Err(block("causation_id does not precede the event".into()));
    }
    if env.transaction_id > env.seq_id {
        return Err(block("transaction_id is later than its event".into()));
    }
    if let Some(p) = prev {
        if env.seq_id <= p.seq_id {
            return Err(block("seq_id is not increasing".into()));
        }
        if env.transaction_id != p.transaction_id && env.transaction_id <= p.seq_id {
            return Err(block("transaction group is interleaved with another".into()));
        }
    }
    if legacy {
        if matches!(env.principal, Principal::Policy(_)) {
            return Err(block("Policy principal did not exist before v4".into()));
        }
        if is_v4_only_event(&env.payload) {
            return Err(block("event kind did not exist before v4".into()));
        }
    } else {
        validate_v4_envelope(&env).map_err(|detail| block(detail.into()))?;
    }
    Ok(env)
}

/// Effects whose authorization was recorded before v4. An `Intent` among them must not be
/// dispatched, because its authority cannot be re-established.
pub fn legacy_effect_intents(events: &[EventEnvelope]) -> BTreeSet<EffectId> {
    events
        .iter()
        .filter(|e| e.schema_version < 4)
        .filter_map(|e| match &e.payload {
            KernelDomainEvent::TokenConsumedAndEffectIntent { effect_id, .. }
            | KernelDomainEvent::ScopedGrantUsedAndEffectIntent { effect_id, .. }
            | KernelDomainEvent::EffectPhaseChanged {
                effect_id,
                to: EffectPhase::Intent,
                ..
            } => Some(*effect_id),
            _ => None,
        })
        .collect()
}

/// Applies the v2/v3 migration to raw JSON. Anything resembling v4 authentication evidence is
/// dropped, because v2/v3 kernels never recorded it (A13).
fn migrate_legacy(value: &mut Value, attempt_id: Option<AttemptId>) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    for field in ["auth_method", "origin_mount_generation", "command_id"] {
        obj.remove(field);
    }
    let Some(payload) = obj.get_mut("payload") else {
        return;
    };
    // v2/v3 kernels recorded no budget, so none may be read out of such a row.
    if let Some(created) = payload
        .get_mut("WorkItemCreated")
        .and_then(Value::as_object_mut)
    {
        created.remove("root_budget");
        created.remove("plan_id");
        created.remove("dispatch_origin");
    }
    let set_key = |target: &mut Value, attempt_id: Option<AttemptId>| {
        let Some(t) = target.as_object_mut() else {
            return;
        };
        let Some(label) = t.get("dedupe_key").and_then(Value::as_str) else {
            return;
        };
        let key = AttentionKey::from_legacy(attempt_id, label);
        if let Ok(v) = serde_json::to_value(key) {
            t.insert("key".into(), v);
        }
    };
    if let Some(attention) = payload.pointer_mut("/AttentionRaised/attention") {
        let own = attention
            .get("attempt_id")
            .and_then(Value::as_u64)
            .map(AttemptId);
        set_key(attention, attempt_id.or(own));
    } else if let Some(resolved) = payload.get_mut("AttentionResolved") {
        set_key(resolved, attempt_id);
    }
}

fn is_v4_only_event(payload: &KernelDomainEvent) -> bool {
    matches!(
        payload,
        KernelDomainEvent::BudgetReserved { .. }
            | KernelDomainEvent::BudgetSettled { .. }
            | KernelDomainEvent::BudgetToppedUp { .. }
            | KernelDomainEvent::DispatchPlanAccepted { .. }
            | KernelDomainEvent::AuthorizationDenied { .. }
            | KernelDomainEvent::ScopedGrantRevoked { .. }
            | KernelDomainEvent::StandingRuleRevoked { .. }
            | KernelDomainEvent::StandingRuleCreated { .. }
            | KernelDomainEvent::StandingRuleProposed { .. }
            | KernelDomainEvent::StandingRuleProposalRejected { .. }
            | KernelDomainEvent::AuthorizationCardRaised { .. }
            | KernelDomainEvent::AuthorizationDecided { .. }
            | KernelDomainEvent::PolicyDecisionApplied { .. }
            | KernelDomainEvent::AttemptInterrupted { .. }
            | KernelDomainEvent::AttemptResumed { .. }
            | KernelDomainEvent::InterruptedAbandoned { .. }
            | KernelDomainEvent::ResumeRejected { .. }
            | KernelDomainEvent::TurnOutcomeResolved { .. }
            | KernelDomainEvent::AskRaised { .. }
            | KernelDomainEvent::HumanAnswered { .. }
            | KernelDomainEvent::AutonomyGrantProposed { .. }
            | KernelDomainEvent::AutonomyGrantProposalRejected { .. }
            | KernelDomainEvent::AutonomyGrantCreated { .. }
            | KernelDomainEvent::AutonomyGrantRevoked { .. }
            | KernelDomainEvent::TeammateConsultStarted { .. }
            | KernelDomainEvent::TeammateConsultFinished { .. }
            | KernelDomainEvent::ReviewRecorded { .. }
            | KernelDomainEvent::MergeIntentRecorded { .. }
            | KernelDomainEvent::MergeIntentCancelled { .. }
            | KernelDomainEvent::MergeReceiptRecorded { .. }
            | KernelDomainEvent::MergeIntentResolved { .. }
            | KernelDomainEvent::AttemptStateChanged {
                reason: Some(WaitReason::Interrupted(_)),
                ..
            }
    )
}

/// Who may write each budget event, and what it must be bound to (B11~B13).
fn validate_budget_event(env: &EventEnvelope) -> Result<(), &'static str> {
    let kernel = env.principal == Principal::Kernel;
    match &env.payload {
        KernelDomainEvent::BudgetReserved { amount, .. } => {
            if !kernel || env.work_item_id.is_none() || env.attempt_id.is_none() {
                return Err("only the kernel may reserve budget, for one attempt of a work item");
            }
            if amount.turns != 1 {
                return Err("a reservation must pay for exactly one turn");
            }
        }
        KernelDomainEvent::BudgetSettled { .. } => {
            if !kernel || env.work_item_id.is_none() || env.attempt_id.is_none() {
                return Err("only the kernel may settle budget, for one attempt of a work item");
            }
        }
        KernelDomainEvent::BudgetToppedUp { command_id, .. } => {
            if !matches!(env.principal, Principal::Human(_))
                || env.command_id != Some(*command_id)
                || env.work_item_id.is_none()
            {
                return Err("only an authenticated Human command may top up a root budget");
            }
        }
        KernelDomainEvent::DispatchPlanAccepted {
            plan_id,
            plan_digest,
            origin_command_id,
            ..
        } => {
            let ok = match &env.principal {
                Principal::Human(_) => {
                    origin_command_id.is_some() && *origin_command_id == env.command_id
                }
                Principal::Policy(PolicyDecisionKind::DispatchApprovedPlan(b)) => {
                    b.plan_id == *plan_id && b.plan_digest == *plan_digest
                }
                Principal::Kernel => origin_command_id.is_none(),
                _ => false,
            };
            if !ok {
                return Err("dispatch plan acceptance is not bound to its authority");
            }
        }
        _ => {}
    }
    Ok(())
}

/// Who may write each interruption event (T4.7 f). A resume that no human commanded is a `Policy`
/// decision about exactly this interruption.
fn validate_interruption_event(env: &EventEnvelope) -> Result<(), &'static str> {
    let kernel = env.principal == Principal::Kernel;
    match &env.payload {
        KernelDomainEvent::AttemptInterrupted { fact } => {
            if !kernel || env.work_item_id.is_none() || env.attempt_id != Some(fact.attempt_id) {
                return Err("only the kernel records an interruption, for the attempt it names");
            }
        }
        KernelDomainEvent::ResumeRejected { .. } if !kernel || env.attempt_id.is_none() => {
            return Err("only the kernel rejects a resume");
        }
        KernelDomainEvent::AttemptResumed {
            interruption_id,
            authority,
        }
        | KernelDomainEvent::InterruptedAbandoned {
            interruption_id,
            authority,
        } => {
            let ok = match &env.principal {
                Principal::Human(_) => *authority == ResumeAuthority::Human,
                Principal::Policy(PolicyDecisionKind::ResumeInterrupted(i)) => {
                    i == interruption_id && *authority != ResumeAuthority::Human
                }
                _ => false,
            };
            if !ok || env.attempt_id.is_none() {
                return Err("resume is not bound to its authority");
            }
        }
        _ => {}
    }
    Ok(())
}

/// Who may write each approval, rule and proposal event, and what it must be bound to (T4.8).
fn validate_rule_event(env: &EventEnvelope) -> Result<(), &'static str> {
    let kernel = env.principal == Principal::Kernel;
    let human = matches!(env.principal, Principal::Human(_));
    let ok = match &env.payload {
        KernelDomainEvent::AuthorizationCardRaised { .. } => kernel,
        KernelDomainEvent::AuthorizationDecided { .. } => human && env.attempt_id.is_some(),
        KernelDomainEvent::StandingRuleCreated { rule } => {
            env.principal == Principal::Human(rule.issued_by.0.clone())
                && env.command_id == Some(rule.command_id)
                && env.auth_method == Some(rule.auth_method)
                && rule.revoked_at_ms.is_none()
        }
        KernelDomainEvent::StandingRuleProposed { .. } => {
            matches!(env.principal, Principal::Attempt(a) if env.attempt_id == Some(a))
        }
        KernelDomainEvent::StandingRuleProposalRejected {
            refusal,
            predicate_digest,
            ..
        } => match refusal {
            Some(_) => kernel,
            None => human && predicate_digest.is_some(),
        },
        KernelDomainEvent::PolicyDecisionApplied { proof, .. } => {
            env.principal == Principal::Policy(proof.kind) && env.attempt_id.is_some()
        }
        _ => true,
    };
    if ok {
        Ok(())
    } else {
        Err("approval or rule event is not bound to its authority")
    }
}

fn validate_stage_6_to_9_event(env: &EventEnvelope) -> Result<(), &'static str> {
    let kernel = env.principal == Principal::Kernel;
    let human = matches!(env.principal, Principal::Human(_));
    let auth_matches = |source: &MergeAuthorization| match source {
        MergeAuthorization::Human { command_id } => human && env.command_id == Some(*command_id),
        MergeAuthorization::AutoMerge(_) | MergeAuthorization::Unattributed => kernel,
    };
    let ok = match &env.payload {
        KernelDomainEvent::TurnOutcomeResolved { .. } | KernelDomainEvent::AskRaised { .. } => {
            kernel && env.attempt_id.is_some()
        }
        KernelDomainEvent::HumanAnswered { .. } => human && env.attempt_id.is_some(),
        KernelDomainEvent::AutonomyGrantProposed { .. } => {
            matches!(env.principal, Principal::Attempt(a) if env.attempt_id == Some(a))
        }
        KernelDomainEvent::AutonomyGrantProposalRejected { reason, .. } => match reason {
            Some(_) => kernel,
            None => human,
        },
        KernelDomainEvent::AutonomyGrantCreated { grant } => {
            env.principal == Principal::Human(grant.issued_by.0.clone())
                && env.command_id == Some(grant.command_id)
                && env.auth_method == Some(grant.auth_method)
                && grant.revoked_at_ms.is_none()
        }
        KernelDomainEvent::AutonomyGrantRevoked { .. } => human,
        KernelDomainEvent::TeammateConsultStarted { .. }
        | KernelDomainEvent::TeammateConsultFinished { .. } => kernel,
        KernelDomainEvent::ReviewRecorded { .. } => kernel && env.attempt_id.is_some(),
        KernelDomainEvent::MergeIntentRecorded { intent } => {
            auth_matches(&intent.authorization_source)
        }
        KernelDomainEvent::MergeIntentCancelled { .. } => kernel,
        KernelDomainEvent::MergeReceiptRecorded {
            authorization_source,
            ..
        } => auth_matches(authorization_source),
        KernelDomainEvent::MergeIntentResolved { .. } => human,
        _ => true,
    };
    if ok {
        Ok(())
    } else {
        Err("stage 6-9 event is not bound to its authority")
    }
}

/// Invariants of an event written by a v4 kernel (T4.7). Checked on append and again on replay.
pub fn validate_v4_envelope(env: &EventEnvelope) -> Result<(), &'static str> {
    if env.origin_mount_generation.is_none() {
        return Err("v4 event lacks origin_mount_generation");
    }
    match &env.principal {
        Principal::Human(user) => {
            if user.trim().is_empty() || env.command_id.is_none() || env.auth_method.is_none() {
                return Err("v4 Human event lacks user, command_id or auth_method");
            }
        }
        _ if env.auth_method.is_some() => {
            return Err("only Human events may carry auth_method");
        }
        Principal::Policy(_) => {
            let forbidden = match &env.payload {
                KernelDomainEvent::TokenIssued { .. }
                | KernelDomainEvent::TokenConsumedAndEffectIntent { .. }
                | KernelDomainEvent::ScopedGrantIssued { .. }
                | KernelDomainEvent::PolicyAmended { .. }
                | KernelDomainEvent::AutonomyGrantCreated { .. }
                | KernelDomainEvent::AutonomyGrantRevoked { .. } => true,
                KernelDomainEvent::AttentionResolved { key, .. } => {
                    key.kind == AttentionKind::Approval
                }
                _ => false,
            };
            if forbidden {
                return Err("Policy principal cannot create authority or close an approval");
            }
        }
        _ => {}
    }
    match &env.payload {
        KernelDomainEvent::AuthorizationDenied { .. } if env.principal != Principal::Kernel => {
            return Err("only the kernel records a denial");
        }
        KernelDomainEvent::ScopedGrantIssued { .. }
        | KernelDomainEvent::ScopedGrantRevoked { .. }
        | KernelDomainEvent::PolicyAmended { .. }
        | KernelDomainEvent::StandingRuleRevoked { .. }
            if !matches!(env.principal, Principal::Human(_)) =>
        {
            return Err("only an authenticated Human changes standing authority");
        }
        _ => {}
    }
    validate_budget_event(env)?;
    validate_interruption_event(env)?;
    validate_rule_event(env)?;
    validate_stage_6_to_9_event(env)?;
    if let KernelDomainEvent::AttentionRaised { attention } = &env.payload {
        if attention.key.kind == AttentionKind::Legacy {
            return Err("v4 attention must use a typed key");
        }
        if attention.key.attempt_id().is_some() && attention.key.attempt_id() != attention.attempt_id
        {
            return Err("attention key scope does not match its attempt");
        }
    }
    Ok(())
}
