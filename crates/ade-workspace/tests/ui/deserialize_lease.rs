use ade_workspace::ExclusiveWorktreeLease;

fn main() {
    let _: ExclusiveWorktreeLease = serde_json::from_str("{}").unwrap();
}
