//! HTTP endpoints for turn outcomes and clarification questions (Wave 1 stub).

use super::*;

type HttpError = (StatusCode, String);

pub(super) fn handles(cmd: &KernelCommand) -> bool {
    matches!(cmd, KernelCommand::AnswerQuestion { .. })
}

pub(super) async fn run(
    _state: &AppState,
    _session: &ArbiterSession,
    _cmd: KernelCommand,
) -> Result<Json<serde_json::Value>, HttpError> {
    Err((StatusCode::NOT_IMPLEMENTED, "not implemented".to_string()))
}

pub(super) async fn get_question(
    State(_state): State<AppState>,
    _headers: HeaderMap,
    Path(_attempt_id): Path<u64>,
) -> Result<Json<serde_json::Value>, HttpError> {
    Err((StatusCode::NOT_IMPLEMENTED, "not implemented".to_string()))
}
