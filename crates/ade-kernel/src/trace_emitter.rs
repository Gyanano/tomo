use std::fs::File;
use std::io::Write;
use std::path::Path;

use ade_proto::{
    CanonicalTraceRecord, EffectPhase, EventEnvelope, KernelDomainEvent, VerifyOutcome,
};

use crate::error::KernelError;

/// Maps live `ade-kernel` WAL `EventEnvelope`s onto `CanonicalTraceRecord` JSONL
/// accepted by `specs/traces/trace_validator.mjs` (G9 continuous refinement check).
///
/// The export is a schema v3 projection. v3 has no action for an interruption or a resume, so an
/// attempt keeps its first `AcquireLease` record across them. It has no action for a standing rule
/// either, so effects that rest on one are left out.
pub fn export_wal_events_to_jsonl(
    events: &[EventEnvelope],
    out_path: &Path,
) -> Result<usize, KernelError> {
    let mut records = Vec::new();
    let mut pending_cand: std::collections::BTreeMap<u64, String> = Default::default();
    let mut last_ws: std::collections::BTreeMap<u64, (u64, u64, String)> = Default::default();
    let mut interrupted: std::collections::BTreeSet<ade_proto::AttemptId> = Default::default();

    let by_rule: std::collections::BTreeSet<ade_proto::EffectId> = events
        .iter()
        .filter_map(|ev| match &ev.payload {
            KernelDomainEvent::PolicyDecisionApplied { effect_id, .. } => Some(*effect_id),
            _ => None,
        })
        .collect();

    for ev in events {
        let mut rec = match &ev.payload {
            KernelDomainEvent::EffectPhaseChanged { effect_id, .. }
                if by_rule.contains(effect_id) =>
            {
                None
            }
            KernelDomainEvent::WorkspaceTransitioned {
                to: ade_proto::WorkspaceState::Leased,
                ..
            } if ev.attempt_id.is_some_and(|a| interrupted.remove(&a)) => None,
            KernelDomainEvent::AttemptInterrupted { fact } => {
                interrupted.insert(fact.attempt_id);
                None
            }
            KernelDomainEvent::WorkspaceTransitioned {
                workspace_id,
                to: ade_proto::WorkspaceState::Leased,
                generation,
                base_oid,
                ..
            } => {
                let aid = ev.attempt_id.map(|a| a.0).unwrap_or(0);
                let b = base_oid.clone().unwrap_or_else(|| "h0".to_string());
                last_ws.insert(aid, (workspace_id.0, *generation, b.clone()));
                let mut r = CanonicalTraceRecord::new(ev.seq_id, "AcquireLease");
                r.attempt_id = Some(aid);
                r.attempt_epoch = Some(1);
                r.tree_id = Some(workspace_id.0);
                r.workspace_id = Some(workspace_id.0);
                r.fencing_token = Some(*generation);
                r.base_oid = Some(b);
                r.state_revision_to = Some(ev.state_revision_to);
                Some(r)
            }
            KernelDomainEvent::WorkspaceTransitioned {
                workspace_id,
                to: ade_proto::WorkspaceState::Absent,
                ..
            } => {
                let mut r = CanonicalTraceRecord::new(ev.seq_id, "SafeGC");
                r.tree_id = Some(workspace_id.0);
                r.workspace_id = Some(workspace_id.0);
                Some(r)
            }
            KernelDomainEvent::ApprovalRequested {
                request_id,
                manifest,
                ..
            } => {
                let mut r = CanonicalTraceRecord::new(ev.seq_id, "RequestApproval");
                r.attempt_id = ev.attempt_id.map(|a| a.0);
                r.attempt_epoch = Some(manifest.attempt_epoch.0);
                r.request_id = Some(request_id.0);
                r.state_revision_to = Some(ev.state_revision_to);
                Some(r)
            }
            KernelDomainEvent::TokenIssued {
                token_id,
                request_id,
                epoch,
                policy_revision,
            } => {
                let mut r = CanonicalTraceRecord::new(ev.seq_id, "IssueToken");
                r.attempt_id = ev.attempt_id.map(|a| a.0);
                r.attempt_epoch = Some(epoch.0);
                r.request_id = Some(request_id.0);
                r.token_id = Some(token_id.0);
                r.policy_revision = Some(*policy_revision);
                Some(r)
            }
            KernelDomainEvent::TokenConsumedAndEffectIntent {
                token_id,
                request_id,
                epoch,
                policy_revision,
                effect_id,
                action_class,
                ..
            } => {
                let mut r = CanonicalTraceRecord::new(ev.seq_id, "ConsumeAndRecordIntent");
                r.attempt_id = ev.attempt_id.map(|a| a.0);
                r.attempt_epoch = Some(epoch.0);
                r.request_id = Some(request_id.0);
                r.token_id = Some(token_id.0);
                r.policy_revision = Some(*policy_revision);
                r.effect_id = Some(effect_id.0);
                r.action_class = Some(action_class.as_trace_str().to_string());
                r.state_revision_to = Some(ev.state_revision_to);
                Some(r)
            }
            KernelDomainEvent::ScopedGrantUsedAndEffectIntent {
                effect_id,
                action_class,
                ..
            } => {
                let mut r = CanonicalTraceRecord::new(ev.seq_id, "UseScopedGrant");
                r.attempt_id = ev.attempt_id.map(|a| a.0);
                r.effect_id = Some(effect_id.0);
                r.action_class = Some(action_class.as_trace_str().to_string());
                Some(r)
            }
            KernelDomainEvent::EffectPhaseChanged {
                effect_id,
                to: EffectPhase::Dispatching,
                ..
            } => {
                let mut r = CanonicalTraceRecord::new(ev.seq_id, "DispatchEffect");
                r.effect_id = Some(effect_id.0);
                r.effect_phase = Some("Dispatching".to_string());
                Some(r)
            }
            KernelDomainEvent::EffectPhaseChanged {
                effect_id,
                to: EffectPhase::Unknown,
                ..
            } => {
                let mut r = CanonicalTraceRecord::new(ev.seq_id, "MarkEffectUnknown");
                r.effect_id = Some(effect_id.0);
                r.effect_phase = Some("Unknown".to_string());
                Some(r)
            }
            KernelDomainEvent::AttemptStateChanged {
                to: ade_proto::AttemptState::Verifying,
                epoch,
                ..
            } => {
                let aid = ev.attempt_id.map(|a| a.0).unwrap_or(0);
                let mut r = CanonicalTraceRecord::new(ev.seq_id, "SubmitCandidate");
                r.attempt_id = Some(aid);
                r.attempt_epoch = Some(epoch.0);
                r.candidate_oid = pending_cand.get(&aid).cloned();
                r.state_revision_to = Some(ev.state_revision_to);
                Some(r)
            }
            KernelDomainEvent::DiffUpdated { candidate_oid, .. } => {
                if let Some(aid) = ev.attempt_id {
                    pending_cand.insert(aid.0, candidate_oid.clone());
                }
                None
            }
            KernelDomainEvent::VerificationCompleted {
                base_oid,
                candidate_oid,
                outcome: VerifyOutcome::Passed,
                ..
            } => {
                let mut r = CanonicalTraceRecord::new(ev.seq_id, "VerifyPassed");
                r.attempt_id = ev.attempt_id.map(|a| a.0);
                r.base_oid = Some(base_oid.clone());
                r.candidate_oid = Some(candidate_oid.clone());
                r.verified_oid = Some(candidate_oid.clone());
                r.verify_outcome = Some("Passed".to_string());
                r.state_revision_to = Some(ev.state_revision_to);
                Some(r)
            }
            KernelDomainEvent::VerificationCompleted {
                outcome: VerifyOutcome::Flaky,
                ..
            } => {
                let mut r = CanonicalTraceRecord::new(ev.seq_id, "VerifyFlaky");
                r.attempt_id = ev.attempt_id.map(|a| a.0);
                r.verify_outcome = Some("Flaky".to_string());
                Some(r)
            }
            KernelDomainEvent::MergeCasCommitted {
                old_oid, new_oid, ..
            } => {
                let mut r = CanonicalTraceRecord::new(ev.seq_id, "MergeCasCommitted");
                r.attempt_id = ev.attempt_id.map(|a| a.0);
                r.old_oid = Some(old_oid.clone());
                r.new_oid = Some(new_oid.clone());
                r.state_revision_to = Some(ev.state_revision_to);
                Some(r)
            }
            KernelDomainEvent::HeartbeatTick { .. } => {
                Some(CanonicalTraceRecord::new(ev.seq_id, "HeartbeatOk"))
            }
            _ => None,
        };

        if let Some(ref mut r) = rec {
            r.repo_id = Some(ev.repo_id.0);
            r.target_ref = ev.target_ref.as_ref().map(|t| t.0.clone());
            r.work_item_id = ev.work_item_id.map(|w| w.0);
            records.push(r.clone());
        }
    }

    let mut f = File::create(out_path)?;
    for r in &records {
        writeln!(f, "{}", serde_json::to_string(r)?)?;
    }
    Ok(records.len())
}
