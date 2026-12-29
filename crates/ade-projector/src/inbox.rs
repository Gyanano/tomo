use std::collections::{BTreeMap, BTreeSet};

use ade_proto::{
    AttentionKey, AttentionRequired, AttentionStatus, DeltaBatch, EventEnvelope, KernelDomainEvent,
};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::ViewProjector;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxItem {
    pub attention: AttentionRequired,
    pub raised_seq: u64,
    pub resolved: bool,
    pub resolution: Option<String>,
}

impl InboxItem {
    fn status(&self) -> AttentionStatus {
        if self.resolved {
            AttentionStatus::Closed
        } else {
            AttentionStatus::Open
        }
    }
}

/// Items keyed by the same `AttentionKey` the kernel index uses.
///
/// JSON objects need string keys and clients look items up by `dedupe_key`, so the wire form maps
/// each label to its latest occurrence and lists older occurrences under their full key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArbiterInboxSnapshot {
    pub items: BTreeMap<AttentionKey, InboxItem>,
}

#[derive(Serialize)]
struct WireRef<'a> {
    items: WireItems<'a>,
}

struct WireItems<'a>(&'a BTreeMap<AttentionKey, InboxItem>);

impl Serialize for WireItems<'_> {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        let mut latest: BTreeMap<&str, &InboxItem> = BTreeMap::new();
        for item in self.0.values() {
            let slot = latest.entry(&item.attention.dedupe_key).or_insert(item);
            if item.raised_seq > slot.raised_seq {
                *slot = item;
            }
        }
        let shown: BTreeSet<&AttentionKey> = latest.values().map(|i| &i.attention.key).collect();
        let mut map = ser.serialize_map(Some(self.0.len()))?;
        for (label, item) in &latest {
            map.serialize_entry(label, item)?;
        }
        for (key, item) in self.0.iter().filter(|(k, _)| !shown.contains(k)) {
            let full = serde_json::to_string(key).map_err(serde::ser::Error::custom)?;
            map.serialize_entry(&full, item)?;
        }
        map.end()
    }
}

impl Serialize for ArbiterInboxSnapshot {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        WireRef {
            items: WireItems(&self.items),
        }
        .serialize(ser)
    }
}

impl<'de> Deserialize<'de> for ArbiterInboxSnapshot {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            items: BTreeMap<String, InboxItem>,
        }
        let wire = Wire::deserialize(de)?;
        Ok(Self {
            items: wire
                .items
                .into_values()
                .map(|i| (i.attention.key.clone(), i))
                .collect(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArbiterInboxDelta {
    Raised(InboxItem),
    Resolved {
        key: AttentionKey,
        dedupe_key: String,
        resolution: String,
    },
}

#[derive(Clone, Debug, Default)]
pub struct ArbiterInboxProjector {
    cursor: u64,
    items: BTreeMap<AttentionKey, InboxItem>,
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
    const PROJECTOR_VERSION: u32 = 2;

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
                let prev = self.items.get(&attention.key).map(InboxItem::status);
                match AttentionStatus::on_raised(prev, attention.key.kind) {
                    AttentionStatus::Closed => None,
                    AttentionStatus::Open => {
                        let item = InboxItem {
                            attention: attention.clone(),
                            raised_seq: event.seq_id,
                            resolved: false,
                            resolution: None,
                        };
                        self.items.insert(attention.key.clone(), item.clone());
                        Some(ArbiterInboxDelta::Raised(item))
                    }
                }
            }
            KernelDomainEvent::AttentionResolved { key, resolution } => self
                .items
                .get_mut(key)
                .filter(|item| AttentionStatus::is_effective_close(Some(item.status())))
                .map(|item| {
                    item.resolved = true;
                    item.resolution = Some(resolution.clone());
                    ArbiterInboxDelta::Resolved {
                        key: key.clone(),
                        dedupe_key: item.attention.dedupe_key.clone(),
                        resolution: resolution.clone(),
                    }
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
        (
            self.cursor,
            ArbiterInboxSnapshot {
                items: self.items.clone(),
            },
        )
    }
}
