//! HTTP endpoint for read-only panorama view (Wave 1 stub).

use super::*;

type HttpError = (StatusCode, String);

pub(super) async fn get_panorama(
    State(_state): State<AppState>,
    _headers: HeaderMap,
) -> Result<Json<serde_json::Value>, HttpError> {
    Err((StatusCode::NOT_IMPLEMENTED, "not implemented".to_string()))
}
