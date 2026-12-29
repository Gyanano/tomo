use ade_phase0_verify::evidence::{PresenceBinding, PresenceEvidence};

fn forge(binding: PresenceBinding) {
    let _ = PresenceEvidence { binding, _priv: () };
}

fn main() {}
