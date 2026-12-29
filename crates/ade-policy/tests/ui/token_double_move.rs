use ade_policy::ApprovalToken;
use ade_proto::ActionManifest;

fn consume_twice(tok: ApprovalToken, m: &ActionManifest) {
    let _ = tok.consume(m, 10);
    let _ = tok.consume(m, 11);
}

fn main() {}
