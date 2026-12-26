use axum::{
    extract::{Path, State},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};

use crate::{
    error::{ApiError, ApiResult},
    state::AppState,
    util,
};

pub fn router() -> Router<AppState> {
    Router::new().route("/user/{username}", get(user))
}

async fn profile(state: &AppState, username: &str) -> Result<Value, ApiError> {
    let username = username.trim_start_matches('@');
    let html = util::get_text_cookies(
        state,
        &format!("https://www.tiktok.com/@{username}"),
        "TikTok",
    )
    .await?;
    let doc = scraper::Html::parse_document(&html);
    let selector = scraper::Selector::parse(
        r#"script[id="__UNIVERSAL_DATA_FOR_REHYDRATION__"]"#,
    )
    .map_err(|error| ApiError::upstream(error.to_string()))?;

    let raw = doc
        .select(&selector)
        .next()
        .map(|node| node.inner_html())
        .ok_or_else(|| ApiError::not_found(format!("@{username} was not found on TikTok")))?;
    let data: Value = serde_json::from_str(&raw)?;
    let detail = data
        .pointer("/__DEFAULT_SCOPE__/webapp.user-detail")
        .ok_or_else(|| ApiError::upstream("TikTok did not include user data"))?;

    if detail.get("statusCode").and_then(Value::as_u64).unwrap_or(0) != 0 {
        let message = detail
            .get("statusMsg")
            .and_then(Value::as_str)
            .unwrap_or("account unavailable");

        return Err(ApiError::not_found(format!("@{username}: {message}")));
    }

    Ok(detail.get("userInfo").cloned().unwrap_or(Value::Null))
}

async fn user(State(state): State<AppState>, Path(username): Path<String>) -> ApiResult {
    let info = profile(&state, &username).await?;

    Ok(Json(json!({
        "user": info.get("user"),
        "stats": info.get("statsV2").or_else(|| info.get("stats")),
    })))
}

