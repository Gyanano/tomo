use std::collections::BTreeMap;

use ade_proto::{
    AttemptId, AttemptState, DeltaBatch, EventEnvelope, KernelDomainEvent, WaitReason,
};
use serde::{Deserialize, Serialize};

use crate::ViewProjector;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineEntry {
    pub seq_id: u64,
    pub timestamp_ms: u64,
    pub attempt_id: AttemptId,
    pub from: AttemptState,
    pub to: AttemptState,
    pub reason: Option<WaitReason>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineSwimlaneSnapshot {
    pub lanes: BTreeMap<u64, Vec<TimelineEntry>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineSwimlaneDelta {
    pub entry: TimelineEntry,
}

#[derive(Clone, Debug, Default)]
pub struct TimelineSwimlaneProjector {
    cursor: u64,
    lanes: BTreeMap<u64, Vec<TimelineEntry>>,
}

impl TimelineSwimlaneProjector {
    pub fn new() -> Self {
        Self::default()
    }
}

impl ViewProjector for TimelineSwimlaneProjector {
    type Snapshot = TimelineSwimlaneSnapshot;
    type Delta = TimelineSwimlaneDelta;
    const PROJECTOR_VERSION: u32 = 1;

    fn cursor(&self) -> u64 {
        self.cursor
    }

    fn from_snapshot(cursor: u64, snapshot: Self::Snapshot) -> Self {
        Self {
            cursor,
            lanes: snapshot.lanes,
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
            KernelDomainEvent::AttemptStateChanged {
                from, to, reason, ..
            } => event.attempt_id.map(|aid| {
                let entry = TimelineEntry {
                    seq_id: event.seq_id,
                    timestamp_ms: event.timestamp_ms,
                    attempt_id: aid,
                    from: *from,
                    to: *to,
                    reason: *reason,
                };
                self.lanes.entry(aid.0).or_default().push(entry.clone());
                TimelineSwimlaneDelta { entry }
            }),
            KernelDomainEvent::NonCodeDecisionAdopted {
                winner_attempt_id, ..
            } => {
                let entry = TimelineEntry {
                    seq_id: event.seq_id,
                    timestamp_ms: event.timestamp_ms,
                    attempt_id: *winner_attempt_id,
                    from: AttemptState::WaitingHuman,
                    to: AttemptState::Integrated,
                    reason: None,
                };
                self.lanes
                    .entry(winner_attempt_id.0)
                    .or_default()
                    .push(entry.clone());
                Some(TimelineSwimlaneDelta { entry })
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
        (
            self.cursor,
            TimelineSwimlaneSnapshot {
                lanes: self.lanes.clone(),
            },
        )
    }
}
