//! Bridge handlers for `spawn_workers` and `ask_teammate` (Wave 1 stub).

use super::*;

pub(super) async fn bridge_spawn_workers(
    _bridge: &ServerKernelToolBridge,
    _args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    Err("not implemented".to_string())
}

pub(super) async fn bridge_ask_teammate(
    _bridge: &ServerKernelToolBridge,
    _args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    Err("not implemented".to_string())
}
