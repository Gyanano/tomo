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

    fn from_snapshot(cursor: u64, mut snapshot: Self::Snapshot) -> Self {
        let mut attempt_to_work = BTreeMap::new();
        // Deduplicate any AttemptId deterministically across nodes so snapshot round-trip
        // always matches sequential apply (T9).
        let node_ids: Vec<u64> = snapshot.nodes.keys().copied().collect();
        let mut removals: Vec<(u64, AttemptId)> = Vec::new();
        for wid in node_ids {
            if let Some(node) = snapshot.nodes.get_mut(&wid) {
                let mut seen = BTreeMap::new();
                for att in node.attempts.drain(..) {
                    seen.insert(att.attempt_id.0, att);
                }
                node.attempts = seen.into_values().collect();
                for att in &node.attempts {
                    if let Some(prev_wid) = attempt_to_work.insert(att.attempt_id.0, wid) {
                        if prev_wid != wid {
                            removals.push((prev_wid, att.attempt_id));
                        }
                    }
                }
            }
        }
        for (prev_wid, aid) in removals {
            if let Some(prev_node) = snapshot.nodes.get_mut(&prev_wid) {
                prev_node.attempts.retain(|a| a.attempt_id != aid);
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
                if !self.nodes.contains_key(&wid.0) {
                    return None;
                }
                // Remove any prior association of `aid` on a different work node
                if let Some(prev_wid) = self.attempt_to_work.insert(aid.0, wid.0) {
                    if prev_wid != wid.0 {
                        if let Some(prev_node) = self.nodes.get_mut(&prev_wid) {
                            prev_node.attempts.retain(|a| a.attempt_id != aid);
                        }
                    }
                }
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
                    node.attempts.sort_by_key(|a| a.attempt_id.0);
                }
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
            KernelDomainEvent::WorkerSpawned {
                parent_attempt_id,
                child_attempt_id,
                ..
            } => (|| {
                let wid = event.work_item_id?;
                self.attempt_to_work.insert(child_attempt_id.0, wid.0);
                let node = self.nodes.get_mut(&wid.0)?;
                if let Some(p) = node
                    .attempts
                    .iter_mut()
                    .find(|a| a.attempt_id == *parent_attempt_id)
                {
                    p.state = AttemptState::WaitingChildren;
                }
                let child = DagAttemptNode {
                    attempt_id: *child_attempt_id,
                    parent_attempt_id: Some(*parent_attempt_id),
                    state: AttemptState::Queued,
                };
                if !node
                    .attempts
                    .iter()
                    .any(|a| a.attempt_id == *child_attempt_id)
                {
                    node.attempts.push(child.clone());
                    node.attempts.sort_by_key(|a| a.attempt_id.0);
                }
                Some(DagTopologyDelta::WorkNodeUpdated(node.clone()))
            })(),
            KernelDomainEvent::ChildReturned {
                child_attempt_id, ..
            } => (|| {
                let wid_key = event
                    .work_item_id
                    .map(|w| w.0)
                    .or_else(|| self.attempt_to_work.get(&child_attempt_id.0).copied())?;
                let node = self.nodes.get_mut(&wid_key)?;
                let attempt = node
                    .attempts
                    .iter_mut()
                    .find(|a| a.attempt_id == *child_attempt_id)?;
                attempt.state = AttemptState::Returned;
                Some(DagTopologyDelta::AttemptNodeUpdated {
                    work_item_id: node.work_item_id,
                    attempt: attempt.clone(),
                })
            })(),
            KernelDomainEvent::ParentResumedFromChildren {
                parent_attempt_id, ..
            } => (|| {
                let wid_key = event
                    .work_item_id
                    .map(|w| w.0)
                    .or_else(|| self.attempt_to_work.get(&parent_attempt_id.0).copied())?;
                let node = self.nodes.get_mut(&wid_key)?;
                let attempt = node
                    .attempts
                    .iter_mut()
                    .find(|a| a.attempt_id == *parent_attempt_id)?;
                attempt.state = AttemptState::Executing;
                Some(DagTopologyDelta::AttemptNodeUpdated {
                    work_item_id: node.work_item_id,
                    attempt: attempt.clone(),
                })
            })(),
            KernelDomainEvent::NonCodeDecisionAdopted {
                winner_attempt_id, ..
            } => (|| {
                let wid_key = event
                    .work_item_id
                    .map(|w| w.0)
                    .or_else(|| self.attempt_to_work.get(&winner_attempt_id.0).copied())?;
                let node = self.nodes.get_mut(&wid_key)?;
                let attempt = node
                    .attempts
                    .iter_mut()
                    .find(|a| a.attempt_id == *winner_attempt_id)?;
                attempt.state = AttemptState::Integrated;
                Some(DagTopologyDelta::AttemptNodeUpdated {
                    work_item_id: node.work_item_id,
                    attempt: attempt.clone(),
                })
            })(),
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
