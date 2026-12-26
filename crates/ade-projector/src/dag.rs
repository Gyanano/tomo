use std::collections::BTreeMap;

use ade_proto::{
    AttemptId, AttemptState, DeltaBatch, EventEnvelope, KernelDomainEvent, WorkItemId, WorkState,
};
use serde::{Deserialize, Serialize};

use crate::ViewProjector;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DagAttemptNode {
    pub attempt_id: AttemptId,
    pub parent_attempt_id: Option<AttemptId>,
    pub state: AttemptState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DagNode {
    pub work_item_id: WorkItemId,
    pub title: String,
    pub state: WorkState,
    pub dependencies: Vec<WorkItemId>,
    pub attempts: Vec<DagAttemptNode>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DagTopologySnapshot {
    pub nodes: BTreeMap<u64, DagNode>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DagTopologyDelta {
    WorkNodeUpdated(DagNode),
    AttemptNodeUpdated {
        work_item_id: WorkItemId,
        attempt: DagAttemptNode,
    },
}

#[derive(Clone, Debug, Default)]
pub struct DagTopologyProjector {
    cursor: u64,
    nodes: BTreeMap<u64, DagNode>,
    attempt_to_work: BTreeMap<u64, u64>,
}

impl DagTopologyProjector {
    pub fn new() -> Self {
        Self::default()
    }
}

impl ViewProjector for DagTopologyProjector {
    type Snapshot = DagTopologySnapshot;
    type Delta = DagTopologyDelta;
    const PROJECTOR_VERSION: u32 = 1;

    fn cursor(&self) -> u64 {
        self.cursor
    }

    fn from_snapshot(cursor: u64, snapshot: Self::Snapshot) -> Self {
        let mut attempt_to_work = BTreeMap::new();
        for (&wid, node) in &snapshot.nodes {
            for att in &node.attempts {
                attempt_to_work.insert(att.attempt_id.0, wid);
            }
        }
        Self {
            cursor,
            nodes: snapshot.nodes,
            attempt_to_work,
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
                dependencies,
                ..
            } => event.work_item_id.map(|wid| {
                let node = DagNode {
                    work_item_id: wid,
                    title: title.clone(),
                    state: WorkState::Blocked,
                    dependencies: dependencies.clone(),
                    attempts: Vec::new(),
                };
                if let Some(prev) = self.nodes.insert(wid.0, node.clone()) {
                    for att in prev.attempts {
                        self.attempt_to_work.remove(&att.attempt_id.0);
                    }
                }
                DagTopologyDelta::WorkNodeUpdated(node)
            }),
            KernelDomainEvent::WorkStateChanged { to, .. } => {
                event.work_item_id.and_then(|wid| {
                    let node = self.nodes.get_mut(&wid.0)?;
                    node.state = *to;
                    Some(DagTopologyDelta::WorkNodeUpdated(node.clone()))
                })
            }
            KernelDomainEvent::AttemptCreated {
                parent_attempt_id, ..
            } => event.attempt_id.and_then(|aid| {
                let wid = event.work_item_id?;
                let node = self.nodes.get_mut(&wid.0)?;
                let attempt = DagAttemptNode {
                    attempt_id: aid,
                    parent_attempt_id: *parent_attempt_id,
                    state: AttemptState::Queued,
                };
                if let Some(existing) = node.attempts.iter_mut().find(|a| a.attempt_id == aid) {
                    *existing = attempt.clone();
                } else {
                    node.attempts.push(attempt.clone());
                }
                self.attempt_to_work.insert(aid.0, wid.0);
                Some(DagTopologyDelta::AttemptNodeUpdated {
                    work_item_id: wid,
                    attempt,
                })
            }),
            KernelDomainEvent::AttemptStateChanged { to, .. } => {
                event.attempt_id.and_then(|aid| {
                    let wid_key = event
                        .work_item_id
                        .map(|w| w.0)
                        .or_else(|| self.attempt_to_work.get(&aid.0).copied())?;
                    let node = self.nodes.get_mut(&wid_key)?;
                    let attempt = node.attempts.iter_mut().find(|a| a.attempt_id == aid)?;
                    attempt.state = *to;
                    Some(DagTopologyDelta::AttemptNodeUpdated {
                        work_item_id: node.work_item_id,
                        attempt: attempt.clone(),
                    })
                })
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
            DagTopologySnapshot {
                nodes: self.nodes.clone(),
            },
        )
    }
}
