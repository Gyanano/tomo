use ade_phase0_verify::deps::PolicyDeps;
use ade_phase0_verify::evidence::{PolicyDecisionProof, PolicyProofBinding};

fn forge(binding: PolicyProofBinding, policy_deps: PolicyDeps) {
    let _ = PolicyDecisionProof {
        binding,
        policy_deps,
        _priv: (),
    };
}

fn main() {}
