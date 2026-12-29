use ade_phase0_verify::policy::ApprovalToken;

fn duplicate(tok: ApprovalToken) {
    let _ = tok.clone(); // ERROR: no method clone
}

fn main() {}
