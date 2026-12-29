use ade_policy::arbiter::{
    AbortAttempt, ArbiterChannelEvidence, PolicyDecisionProof, PresenceEvidence,
};

fn needs_deserialize<T: serde::de::DeserializeOwned>() {}

fn main() {
    needs_deserialize::<ArbiterChannelEvidence<AbortAttempt>>();
    needs_deserialize::<PresenceEvidence>();
    needs_deserialize::<PolicyDecisionProof>();
}
