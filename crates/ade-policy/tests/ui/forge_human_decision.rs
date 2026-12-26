use ade_policy::arbiter::{AuthMethod, AuthenticatedHumanDecision};

fn main() {
    let _ = AuthenticatedHumanDecision {
        principal: "evil-bot".to_string(),
        method: AuthMethod::IpcSessionSecret,
        _priv: (),
    };
}
