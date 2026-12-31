//! Shows the settings page which engines have no quota left, and lets the user try one again.

use super::*;

/// `[{ driver, until_ms, exact, words }]`
fn view(pool: &RepoPool) -> serde_json::Value {
    let limits = Limits::of(&pool.settings_path).current(now_ms());
    let list: Vec<serde_json::Value> = limits
        .into_iter()
        .map(|(driver, l)| {
            serde_json::json!({
                "driver": driver,
                "until_ms": l.until_ms,
                "exact": l.exact,
                "words": l.words,
            })
        })
        .collect();
    serde_json::json!({ "limits": list })
}

pub(crate) async fn get_limits(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    Ok(Json(view(&pool)))
}

pub(crate) async fn clear_limit(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path(driver): Path<String>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    Limits::of(&pool.settings_path).clear(&driver);
    Ok(Json(view(&pool)))
}
