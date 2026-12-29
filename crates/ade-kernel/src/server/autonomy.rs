//! HTTP endpoints for soft autonomy preferences (Wave 1 stub).

use super::*;

type HttpError = (StatusCode, String);

pub(super) fn handles(cmd: &KernelCommand) -> bool {
    matches!(
        cmd,
        KernelCommand::CreateAutonomyGrant { .. }
            | KernelCommand::RevokeAutonomyGrant { .. }
            | KernelCommand::ConfirmAutonomyProposal { .. }
            | KernelCommand::RejectAutonomyProposal { .. }
    )
}

pub(super) async fn run(
    _state: &AppState,
    _session: &ArbiterSession,
    _cmd: KernelCommand,
) -> Result<Json<serde_json::Value>, HttpError> {
    Err((StatusCode::NOT_IMPLEMENTED, "not implemented".to_string()))
}

pub(super) async fn get_preferences(
    State(_state): State<AppState>,
    _headers: HeaderMap,
) -> Result<Json<serde_json::Value>, HttpError> {
    Err((StatusCode::NOT_IMPLEMENTED, "not implemented".to_string()))
}
