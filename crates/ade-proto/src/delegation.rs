use serde::{Deserialize, Serialize};

use crate::ids::{ArtifactRef, AttemptEpoch, AttemptId, DelegationGen, TurnId};
use crate::interruption::InterruptionFact;
use crate::sandbox::SandboxTier;
use crate::states::{AttemptState, TrustLevel};

/// Session-bound caller identity for privileged actor tools (v2.1 E3/F08).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorToolCaller {
    pub attempt_id: AttemptId,
    pub attempt_epoch: AttemptEpoch,
    pub turn_id: TurnId,
    pub driver_instance_id: u64,
    pub call_id: String,
}

/// High-freedom specialist profile specification (all free-text fields are treated as tainted data).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecialistSpec {
    pub name: String,
    pub role: String,
    pub instructions: String,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub materials: Vec<String>,
    pub requested_cap_bits: u64,
    pub requested_tier: SandboxTier,
    #[serde(default)]
    pub allowed_repo_paths: Vec<String>,
    #[serde(default)]
    pub driver_override: Option<String>,
}

/// Request from a root Executing attempt to spawn a child worker (`docs/ade-spec.md` v2.1 E2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnWorkerRequest {
    pub caller: ActorToolCaller,
    pub prompt: String,
    #[serde(default)]
    pub specialist: Option<SpecialistSpec>,
    #[serde(default)]
    pub persist_bot_proposal: bool,
}

/// Result returned synchronously to the harness after atomic child allocation & parent yield.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnWorkerOutcome {
    pub child_attempt_id: AttemptId,
    pub delegation_gen: DelegationGen,
    pub yielded: bool,
    #[serde(default)]
    pub proposal_id: Option<String>,
}

/// Immutable Artifact-backed summary of one terminated child attempt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildReturnSummary {
    pub child_attempt_id: AttemptId,
    pub terminal_state: AttemptState,
    pub trust: TrustLevel,
    #[serde(default)]
    pub artifact_ref: Option<ArtifactRef>,
    pub summary: String,
    /// Set while the child waits because of an interruption (B03).
    #[serde(default)]
    pub interruption: Option<InterruptionFact>,
}

/// Digest delivered to the parent attempt upon atomic `resume_parent_from_children`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildrenDigest {
    pub delegation_gen: DelegationGen,
    pub children: Vec<ChildReturnSummary>,
}

/// Identifier of one read-only `ask_teammate` consultation (`docs/ade-spec.md` v2.2 B19).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ConsultId(pub u64);

/// One child worker specification inside a batch `spawn_workers(k)` request (v2.2 B02).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnWorkerItem {
    pub prompt: String,
    #[serde(default)]
    pub specialist: Option<SpecialistSpec>,
    #[serde(default)]
    pub persist_bot_proposal: bool,
}

/// Atomic batch spawn request (`docs/ade-spec.md` v2.2 B02).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnWorkersRequest {
    pub caller: ActorToolCaller,
    pub workers: Vec<SpawnWorkerItem>,
}

/// Result returned synchronously after atomic `spawn_workers(k)` allocation and parent yield.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnWorkersOutcome {
    pub child_attempt_ids: Vec<AttemptId>,
    pub delegation_gen: DelegationGen,
}
