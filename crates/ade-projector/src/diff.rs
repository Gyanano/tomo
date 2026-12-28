use std::collections::BTreeMap;

use ade_proto::{
    ActionManifest, ArtifactRef, AttemptId, AttemptState, DeltaBatch, EventEnvelope,
    KernelDomainEvent, TrustLevel, VerifyOutcome, WorkItemId, WorkState,
};
use serde::{Deserialize, Serialize};

use crate::{upsert_artifact_list, ViewProjector};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkItemView {
    pub work_item_id: WorkItemId,
    pub title: String,
    pub state: WorkState,
    pub trust: TrustLevel,
    pub spec_revision: u64,
    pub winner_attempt_id: Option<AttemptId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptView {
    pub attempt_id: AttemptId,
    pub work_item_id: Option<WorkItemId>,
    pub state: AttemptState,
    pub verify_outcome: VerifyOutcome,
    pub pending_manifest: Option<ActionManifest>,
    pub pending_protected_paths: Vec<String>,
    pub base_oid: Option<String>,
    pub candidate_oid: Option<String>,
    pub changed_paths: Vec<String>,
    pub protected_paths: Vec<String>,
    pub diff_summary: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffArtifactSnapshot {
    pub work_items: BTreeMap<u64, WorkItemView>,
    pub attempts: BTreeMap<u64, AttemptView>,
    pub artifacts: BTreeMap<String, ArtifactRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffArtifactDelta {
    WorkItemUpdated(WorkItemView),
    AttemptUpdated(Box<AttemptView>),
    ArtifactAdded(ArtifactRef),
}

#[derive(Clone, Debug, Default)]
pub struct DiffArtifactProjector {
    cursor: u64,
    state: DiffArtifactSnapshot,
}

impl DiffArtifactProjector {
    pub fn new() -> Self {
        Self::default()
    }
}

impl ViewProjector for DiffArtifactProjector {
    type Snapshot = DiffArtifactSnapshot;
    type Delta = DiffArtifactDelta;
    const PROJECTOR_VERSION: u32 = 1;

    fn cursor(&self) -> u64 {
        self.cursor
    }

    fn from_snapshot(cursor: u64, snapshot: Self::Snapshot) -> Self {
        Self {
            cursor,
            state: snapshot,
        }
    }

    fn apply(&mut self, event: &EventEnvelope) -> DeltaBatch<Self::Delta> {
        let from = self.cursor;
        if event.seq_id <= from {
            return DeltaBatch {
                projector_version: Self::PROJECTOR_VERSION,
                from_cursor_exclusive: from,
                to_cursor_inclusive: from,
                delta: None,
            };
        }
        self.cursor = event.seq_id;

        let delta = match &event.payload {
            KernelDomainEvent::WorkItemCreated {
                title,
                spec_revision,
                trust,
                ..
            } => event.work_item_id.map(|wid| {
                let v = WorkItemView {
                    work_item_id: wid,
                    title: title.clone(),
                    state: WorkState::Blocked,
                    trust: *trust,
                    spec_revision: *spec_revision,
                    winner_attempt_id: None,
                };
                self.state.work_items.insert(wid.0, v.clone());
                DiffArtifactDelta::WorkItemUpdated(v)
            }),
            KernelDomainEvent::WorkStateChanged {
                to,
                winner_attempt_id,
                ..
            } => event.work_item_id.and_then(|wid| {
                let v = self.state.work_items.get_mut(&wid.0)?;
                v.state = *to;
                if winner_attempt_id.is_some() {
                    v.winner_attempt_id = *winner_attempt_id;
                }
                Some(DiffArtifactDelta::WorkItemUpdated(v.clone()))
            }),
            KernelDomainEvent::AttemptCreated { .. } => event.attempt_id.map(|aid| {
                let v = AttemptView {
                    attempt_id: aid,
                    work_item_id: event.work_item_id,
                    state: AttemptState::Queued,
                    verify_outcome: VerifyOutcome::None,
                    pending_manifest: None,
                    pending_protected_paths: Vec::new(),
                    base_oid: None,
                    candidate_oid: None,
                    changed_paths: Vec::new(),
                    protected_paths: Vec::new(),
                    diff_summary: None,
                };
                self.state.attempts.insert(aid.0, v.clone());
                DiffArtifactDelta::AttemptUpdated(Box::new(v))
            }),
            KernelDomainEvent::AttemptStateChanged { from, to, .. } => {
                event.attempt_id.and_then(|aid| {
                    let v = self.state.attempts.get_mut(&aid.0)?;
                    // Clear stale verification outcome and pending approval when resuming for a new turn.
                    if *to == AttemptState::Executing
                        && matches!(
                            from,
                            AttemptState::WaitingHuman | AttemptState::Failed | AttemptState::Cooldown
                        )
                    {
                        v.verify_outcome = VerifyOutcome::None;
                        v.pending_manifest = None;
                        v.pending_protected_paths.clear();
                    }
                    v.state = *to;
                    Some(DiffArtifactDelta::AttemptUpdated(Box::new(v.clone())))
                })
            }
            KernelDomainEvent::ApprovalRequested {
                manifest,
                protected_paths,
                ..
            } => event.attempt_id.and_then(|aid| {
                let v = self.state.attempts.get_mut(&aid.0)?;
                v.pending_manifest = Some(manifest.clone());
                v.pending_protected_paths = protected_paths.clone();
                Some(DiffArtifactDelta::AttemptUpdated(Box::new(v.clone())))
            }),
            KernelDomainEvent::DiffUpdated {
                base_oid,
                candidate_oid,
                changed_paths,
                protected_paths,
                diff_summary,
            } => event.attempt_id.and_then(|aid| {
                let v = self.state.attempts.get_mut(&aid.0)?;
                v.base_oid = Some(base_oid.clone());
                v.candidate_oid = Some(candidate_oid.clone());
                v.changed_paths = changed_paths.clone();
                v.protected_paths = protected_paths.clone();
                v.diff_summary = Some(diff_summary.clone());
                Some(DiffArtifactDelta::AttemptUpdated(Box::new(v.clone())))
            }),
            KernelDomainEvent::VerificationCompleted { outcome, .. } => {
                event.attempt_id.and_then(|aid| {
                    let v = self.state.attempts.get_mut(&aid.0)?;
                    v.verify_outcome = *outcome;
                    Some(DiffArtifactDelta::AttemptUpdated(Box::new(v.clone())))
                })
            }
            KernelDomainEvent::ChildReturned {
                child_attempt_id, ..
            } => self.state.attempts.get_mut(&child_attempt_id.0).map(|v| {
                v.state = AttemptState::Returned;
                DiffArtifactDelta::AttemptUpdated(Box::new(v.clone()))
            }),
            KernelDomainEvent::ParentResumedFromChildren {
                parent_attempt_id, ..
            } => self.state.attempts.get_mut(&parent_attempt_id.0).map(|v| {
                v.state = AttemptState::Executing;
                DiffArtifactDelta::AttemptUpdated(Box::new(v.clone()))
            }),
            KernelDomainEvent::NonCodeDecisionAdopted {
                winner_attempt_id, ..
            } => self.state.attempts.get_mut(&winner_attempt_id.0).map(|v| {
                v.state = AttemptState::Integrated;
                v.pending_manifest = None;
                v.pending_protected_paths.clear();
                DiffArtifactDelta::AttemptUpdated(Box::new(v.clone()))
            }),
            KernelDomainEvent::ArtifactPublished { artifact_ref, .. } => {
                upsert_artifact_list(&mut self.state.artifacts, artifact_ref.clone());
                Some(DiffArtifactDelta::ArtifactAdded(artifact_ref.clone()))
            }
            _ => None,
        };

        DeltaBatch {
            projector_version: Self::PROJECTOR_VERSION,
            from_cursor_exclusive: from,
            to_cursor_inclusive: self.cursor,
            delta,
        }
    }

    fn snapshot(&self) -> (u64, Self::Snapshot) {
        (self.cursor, self.state.clone())
    }
}
