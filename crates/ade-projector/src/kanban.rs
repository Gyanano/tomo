use std::collections::BTreeMap;

use ade_proto::{
    AttemptId, DeltaBatch, EventEnvelope, KernelDomainEvent, TrustLevel, WorkItemId, WorkState,
};
use serde::{Deserialize, Serialize};

use crate::ViewProjector;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KanbanCard {
    pub work_item_id: WorkItemId,
    pub title: String,
    pub state: WorkState,
    pub trust: TrustLevel,
    pub winner_attempt_id: Option<AttemptId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KanbanBoardSnapshot {
    pub columns: BTreeMap<String, Vec<KanbanCard>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KanbanBoardDelta {
    pub work_item_id: WorkItemId,
    pub state: WorkState,
}

#[derive(Clone, Debug, Default)]
pub struct KanbanBoardProjector {
    cursor: u64,
    cards: BTreeMap<u64, KanbanCard>,
}

impl KanbanBoardProjector {
    pub fn new() -> Self {
        Self::default()
    }
}

impl ViewProjector for KanbanBoardProjector {
    type Snapshot = KanbanBoardSnapshot;
    type Delta = KanbanBoardDelta;
    const PROJECTOR_VERSION: u32 = 1;

    fn cursor(&self) -> u64 {
        self.cursor
    }

    fn from_snapshot(cursor: u64, snapshot: Self::Snapshot) -> Self {
        let mut cards = BTreeMap::new();
        for card in snapshot.columns.into_values().flatten() {
            cards.insert(card.work_item_id.0, card);
        }
        Self { cursor, cards }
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
            KernelDomainEvent::WorkItemCreated { title, trust, .. } => {
                event.work_item_id.map(|wid| {
                    let card = KanbanCard {
                        work_item_id: wid,
                        title: title.clone(),
                        state: WorkState::Blocked,
                        trust: *trust,
                        winner_attempt_id: None,
                    };
                    self.cards.insert(wid.0, card);
                    KanbanBoardDelta {
                        work_item_id: wid,
                        state: WorkState::Blocked,
                    }
                })
            }
            KernelDomainEvent::WorkStateChanged {
                to,
                winner_attempt_id,
                ..
            } => event.work_item_id.and_then(|wid| {
                let card = self.cards.get_mut(&wid.0)?;
                card.state = *to;
                if winner_attempt_id.is_some() {
                    card.winner_attempt_id = *winner_attempt_id;
                }
                Some(KanbanBoardDelta {
                    work_item_id: wid,
                    state: *to,
                })
            }),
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
        let mut columns: BTreeMap<String, Vec<KanbanCard>> = BTreeMap::new();
        for card in self.cards.values() {
            columns
                .entry(format!("{:?}", card.state))
                .or_default()
                .push(card.clone());
        }
        (self.cursor, KanbanBoardSnapshot { columns })
    }
}
