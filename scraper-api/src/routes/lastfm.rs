use axum::{
    extract::{Path, State},
    routing::get,
    Json, Router,
};
use scraper::{Html, Selector};
use serde_json::{json, Value};

use crate::{
    error::{ApiError, ApiResult},
    state::AppState,
    util,
};

pub fn router() -> Router<AppState> {
    Router::new().route("/user/{username}", get(user))
}

fn selector(query: &str) -> Result<Selector, ApiError> {
    Selector::parse(query).map_err(|error| ApiError::upstream(error.to_string()))
}

async fn user(State(state): State<AppState>, Path(username): Path<String>) -> ApiResult {
    let html = util::get_text(&state, &format!("https://www.last.fm/user/{username}")).await?;
    let doc = Html::parse_document(&html);

    let rows = selector("tr.chartlist-row")?;
    let names = selector("td.chartlist-name a")?;
    let artists = selector("td.chartlist-artist a")?;
    let images = selector("td.chartlist-image img")?;
    let times = selector("td.chartlist-timestamp time")?;

    let mut now_playing = Value::Null;
    let mut recent: Vec<Value> = Vec::new();

    for row in doc.select(&rows) {
        let classes = row.value().classes().collect::<Vec<_>>().join(" ");
        let text = |selector: &Selector| {
            row.select(selector)
                .next()
                .map(|node| node.text().collect::<String>().trim().to_string())
        };

        let played_at = row
            .select(&times)
            .next()
            .and_then(|node| node.value().attr("datetime"))
            .map(str::to_string);
        let entry = json!({
            "track": text(&names),
            "artist": text(&artists),
            "image": row
                .select(&images)
                .next()
                .and_then(|node| node.value().attr("src"))
                .map(str::to_string),
            "played_at": played_at,
        });

        if classes.contains("now-scrobbling") || played_at.is_none() {
            now_playing = entry;
        } else {
            recent.push(entry);
        }
    }

    if now_playing.is_null() && recent.is_empty() {
        return Err(ApiError::not_found(format!(
            "no scrobbles found for {username}{}",
            util::meta(&doc, "og:title")
                .map(|title| format!(" ({title})"))
                .unwrap_or_default()
        )));
    }

    Ok(Json(json!({
        "username": username,
        "now_playing": now_playing,
        "recent": recent,
    })))
}
