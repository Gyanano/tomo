use std::collections::BTreeMap;

use ade_proto::{AttentionRequired, DeltaBatch, EventEnvelope, KernelDomainEvent};
use serde::{Deserialize, Serialize};

use crate::ViewProjector;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxItem {
    pub attention: AttentionRequired,
    pub raised_seq: u64,
    pub resolved: bool,
    pub resolution: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArbiterInboxSnapshot {
    pub items: BTreeMap<String, InboxItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArbiterInboxDelta {
    Raised(InboxItem),
    Resolved { dedupe_key: String, resolution: String },
}

#[derive(Clone, Debug, Default)]
pub struct ArbiterInboxProjector {
    cursor: u64,
    items: BTreeMap<String, InboxItem>,
}

impl ArbiterInboxProjector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pending_items(&self) -> Vec<&InboxItem> {
        self.items.values().filter(|i| !i.resolved).collect()
    }
}

impl ViewProjector for ArbiterInboxProjector {
    type Snapshot = ArbiterInboxSnapshot;
    type Delta = ArbiterInboxDelta;
    const PROJECTOR_VERSION: u32 = 1;

    fn cursor(&self) -> u64 {
        self.cursor
    }

    fn from_snapshot(cursor: u64, snapshot: Self::Snapshot) -> Self {
        Self {
            cursor,
            items: snapshot.items,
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
            KernelDomainEvent::AttentionRaised { attention } => {
                let item = InboxItem {
                    attention: attention.clone(),
                    raised_seq: event.seq_id,
                    resolved: false,
                    resolution: None,
                };
                self.items.insert(attention.dedupe_key.clone(), item.clone());
                Some(ArbiterInboxDelta::Raised(item))
            }
            KernelDomainEvent::AttentionResolved {
                dedupe_key,
                resolution,
            } => {
                if let Some(item) = self.items.get_mut(dedupe_key) {
                    item.resolved = true;
                    item.resolution = Some(resolution.clone());
                    Some(ArbiterInboxDelta::Resolved {
                        dedupe_key: dedupe_key.clone(),
                        resolution: resolution.clone(),
                    })
                } else {
                    None
                }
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
            ArbiterInboxSnapshot {
                items: self.items.clone(),
            },
        )
    }
}
