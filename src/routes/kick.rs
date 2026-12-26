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
    Router::new().route("/channel/{slug}", get(channel))
}

async fn channel(State(state): State<AppState>, Path(slug): Path<String>) -> ApiResult {
    let data =
        util::get_json(&state, &format!("https://kick.com/api/v1/channels/{slug}")).await?;

    if data.get("id").is_none() {
        return Err(ApiError::not_found(format!("{slug} was not found on Kick")));
    }

    let user = data.get("user").cloned().unwrap_or(Value::Null);
    let stream = data.get("livestream").cloned().unwrap_or(Value::Null);
    let live = !stream.is_null();

    Ok(Json(json!({
        "slug": data.get("slug"),
        "name": user.get("username"),
        "bio": user.get("bio"),
        "avatar": user.get("profile_pic"),
        "verified": !data.get("verified").unwrap_or(&Value::Null).is_null(),
        "followers": data.get("followersCount"),
        "banner": data.get("banner_image").and_then(|banner| banner.get("url")),
        "live": live,
        "stream": if live {
            json!({
                "id": stream.get("id"),
                "title": stream.get("session_title"),
                "viewers": stream.get("viewer_count"),
                "thumbnail": stream.get("thumbnail").and_then(|thumbnail| thumbnail.get("url")),
                "created_at": stream.get("created_at"),
            })
        } else {
            Value::Null
        },
        "socials": {
            "twitter": user.get("twitter"),
            "instagram": user.get("instagram"),
            "youtube": user.get("youtube"),
            "tiktok": user.get("tiktok"),
            "discord": user.get("discord"),
        },
    })))
}
