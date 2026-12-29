use ade_phase0_verify::policy::{ActionManifest, ApprovalToken};

fn consume_twice(tok: ApprovalToken, m: &ActionManifest) {
    let _ = tok.consume(m, 10);
    let _ = tok.consume(m, 10); // ERROR: use of moved value
}

fn main() {}
