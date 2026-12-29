//! HTTP endpoints for merge intent reconciliation (Wave 1 stub).

use super::*;

type HttpError = (StatusCode, String);

pub(super) fn handles(cmd: &KernelCommand) -> bool {
    matches!(cmd, KernelCommand::ResolveMergeIntent { .. })
}

pub(super) async fn run(
    _state: &AppState,
    _session: &ArbiterSession,
    _cmd: KernelCommand,
) -> Result<Json<serde_json::Value>, HttpError> {
    Err((StatusCode::NOT_IMPLEMENTED, "not implemented".to_string()))
}
