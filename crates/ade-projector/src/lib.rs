use std::collections::BTreeMap;

use ade_proto::{
    ActionManifest, ArtifactRef, AttemptId, DeltaBatch, EventEnvelope, KernelDomainEvent,
    WorkItemId, WorkState,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProjectionError {
    #[error("cursor gap detected: expected seq {expected}, got {got}")]
    Gap { expected: u64, got: u64 },
}

/// Pure, side-effect-free read projector (`docs/ade-spec.md` v2.0 §3 Domain 9, §5.2).
/// MUST NOT depend on `ade-kernel`, wall-clock, randomness, or external I/O.
pub trait ViewProjector: Send + Sync {
    type Snapshot: Serialize + for<'de> Deserialize<'de> + Clone + PartialEq + std::fmt::Debug;
    type Delta: Serialize + Clone + PartialEq + std::fmt::Debug;

    const PROJECTOR_VERSION: u32;

    fn cursor(&self) -> u64;
    fn from_snapshot(cursor: u64, snapshot: Self::Snapshot) -> Self;
    fn apply(&mut self, event: &EventEnvelope) -> DeltaBatch<Self::Delta>;
    fn snapshot(&self) -> (u64, Self::Snapshot);

    /// Strict cursor-checked apply: skips duplicates idempotently, errors on gaps,
    /// and advances watermark even when `delta` is `None`.
    fn apply_checked(
        &mut self,
        event: &EventEnvelope,
    ) -> Result<DeltaBatch<Self::Delta>, ProjectionError> {
        let cur = self.cursor();
        if event.seq_id <= cur {
            return Ok(DeltaBatch {
                projector_version: Self::PROJECTOR_VERSION,
                from_cursor_exclusive: cur,
                to_cursor_inclusive: cur,
                delta: None,
            });
        }
        if event.seq_id != cur + 1 {
            return Err(ProjectionError::Gap {
                expected: cur + 1,
                got: event.seq_id,
            });
        }
        Ok(self.apply(event))
    }
}

pub mod autonomy;
pub mod dag;
pub mod diff;
pub mod inbox;
pub mod kanban;
pub mod panorama;
pub mod timeline;

pub use ade_proto::{AttentionRequired, AttemptState};
pub use autonomy::{render_autonomy_md, AUTONOMY_DISCLAIMER};
pub use dag::{
    DagAttemptNode, DagNode, DagTopologyDelta, DagTopologyProjector, DagTopologySnapshot,
};
pub use diff::{
    AttemptView, DiffArtifactDelta, DiffArtifactProjector, DiffArtifactSnapshot, WorkItemView,
};
pub use inbox::{ArbiterInboxDelta, ArbiterInboxProjector, ArbiterInboxSnapshot, InboxItem};
pub use kanban::{KanbanBoardDelta, KanbanBoardProjector, KanbanBoardSnapshot, KanbanCard};
pub use panorama::{
    BlockerReason, PanoramaAttempt, PanoramaBucket, PanoramaDelta, PanoramaProducer,
    PanoramaProjector, PanoramaSnapshot, PanoramaTask, PanoramaUsage, PanoramaWorker,
};
pub use timeline::{
    TimelineEntry, TimelineSwimlaneDelta, TimelineSwimlaneProjector, TimelineSwimlaneSnapshot,
};

pub(crate) fn upsert_artifact_list(
    map: &mut BTreeMap<String, ArtifactRef>,
    r: ArtifactRef,
) {
    map.insert(format!("{}@{}", r.id.0, r.version), r);
}

pub(crate) fn _unused(_: (&ActionManifest, &KernelDomainEvent, &WorkItemId, &AttemptId, WorkState)) {}
