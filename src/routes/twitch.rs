use axum::{
    extract::{Path, State},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};

use crate::{
    error::{ApiError, ApiResult},
    state::AppState,
};

/// The client-id Twitch serves to every visitor of twitch.tv (not a secret).
const CLIENT_ID: &str = "kimne78kx3ncx6brgo4mv6wki5h1ko";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/user/{login}", get(user))
        .route("/stream/{login}", get(stream))
}

fn sanitize(login: &str) -> Result<String, ApiError> {
    let login = login.trim().trim_start_matches('@').to_lowercase();

    if login.is_empty() || !login.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(ApiError::bad_request("invalid Twitch login"));
    }

    Ok(login)
}

async fn query(state: &AppState, login: &str, fields: &str) -> Result<Value, ApiError> {
    let body = json!([{ "query": format!("{{ user(login: \"{login}\") {{ {fields} }} }}") }]);
    let response = state
        .client
        .post("https://gql.twitch.tv/gql")
        .header("Client-Id", CLIENT_ID)
        .json(&body)
        .send()
        .await?;
    let status = response.status();

    if !status.is_success() {
        return Err(ApiError::upstream(format!("twitch gql returned {status}")));
    }

    let data: Value = response.json().await?;

    data.get(0)
        .and_then(|entry| entry.get("data"))
        .and_then(|data| data.get("user"))
        .cloned()
        .ok_or_else(|| ApiError::not_found(format!("{login} was not found on Twitch")))
}

async fn user(State(state): State<AppState>, Path(login): Path<String>) -> ApiResult {
    let login = sanitize(&login)?;
    let user = query(
        &state,
        &login,
        "id displayName description createdAt profileImageURL(width: 150) \
         followers { totalCount } \
         stream { id title createdAt viewersCount language previewImageURL(width: 640, height: 360) }",
    )
    .await?;

    Ok(Json(json!({
        "id": user.get("id"),
        "login": login,
        "display_name": user.get("displayName"),
        "description": user.get("description"),
        "created_at": user.get("createdAt"),
        "avatar": user.get("profileImageURL"),
        "followers": user.pointer("/followers/totalCount"),
        "live": !user.get("stream").unwrap_or(&Value::Null).is_null(),
        "stream": user.get("stream").cloned().unwrap_or(Value::Null),
    })))
}

async fn stream(State(state): State<AppState>, Path(login): Path<String>) -> ApiResult {
    let login = sanitize(&login)?;
    let user = query(
        &state,
        &login,
        "displayName stream { id title createdAt viewersCount language previewImageURL(width: 640, height: 360) }",
    )
    .await?;

    Ok(Json(json!({
        "login": login,
        "display_name": user.get("displayName"),
        "live": !user.get("stream").unwrap_or(&Value::Null).is_null(),
        "stream": user.get("stream").cloned().unwrap_or(Value::Null),
    })))
}
