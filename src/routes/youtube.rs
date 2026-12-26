use axum::{
    extract::{Query, State},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    error::{ApiError, ApiResult},
    state::AppState,
    util,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/feed", get(feed))
        .route("/channel", get(channel))
        .route("/resolve", get(resolve))
        .route("/video", get(video))
}

#[derive(Deserialize)]
struct QueryParam {
    query: String,
}

#[derive(Deserialize)]
struct VideoParam {
    id: String,
}

async fn feed(State(state): State<AppState>, Query(params): Query<QueryParam>) -> ApiResult {
    let url = format!(
        "https://www.youtube.com/feeds/videos.xml?channel_id={}",
        params.query
    );
    let text = util::get_text(&state, &url).await?;
    let parsed = feed_rs::parser::parse(text.as_bytes())
        .map_err(|error| ApiError::upstream(format!("invalid feed: {error}")))?;

    let entries: Vec<Value> = parsed
        .entries
        .iter()
        .map(|entry| {
            json!({
                "id": entry.id,
                "title": entry.title.as_ref().map(|title| title.content.clone()),
                "url": entry.links.first().map(|link| link.href.clone()),
                "published": entry.published.map(|date| date.to_rfc3339()),
                "updated": entry.updated.map(|date| date.to_rfc3339()),
                "author": entry.authors.first().map(|author| author.name.clone()),
                "thumbnail": entry
                    .media
                    .iter()
                    .flat_map(|media| media.thumbnails.iter())
                    .next()
                    .map(|thumbnail| thumbnail.image.uri.clone()),
            })
        })
        .collect();

    Ok(Json(json!({
        "channel_id": params.query,
        "title": parsed.title.map(|title| title.content),
        "entries": entries,
    })))
}

/// Scrape a channel page into normalized channel information.
async fn fetch_channel(state: &AppState, query: &str) -> Result<Value, ApiError> {
    let query = query.trim().trim_end_matches('/');

    let url = if let Some(id) = query.split("channel/").nth(1) {
        format!("https://youtube.com/channel/{id}")
    } else if query.starts_with("UC") && !query.contains('/') && !query.contains('@') {
        format!("https://youtube.com/channel/{query}")
    } else {
        let handle = query
            .split('/')
            .next_back()
            .unwrap_or(query)
            .trim_start_matches('@');
        format!("https://www.youtube.com/@{handle}")
    };

    let html = util::get_text_cookies(state, &url, "Youtube").await?;
    let doc = scraper::Html::parse_document(&html);

    let canonical = scraper::Selector::parse("link[rel=canonical]")
        .map_err(|error| ApiError::upstream(error.to_string()))?;
    let channel_id = doc
        .select(&canonical)
        .next()
        .and_then(|link| link.value().attr("href"))
        .and_then(|href| href.split("/channel/").nth(1))
        .map(str::to_string);

    let data = util::json_after(&html, "var ytInitialData = ")
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok());

    if channel_id.is_none() && data.is_none() {
        return Err(ApiError::not_found(format!(
            "no YouTube channel found for {query}"
        )));
    }

    let header = data
        .as_ref()
        .and_then(|data| {
            data.pointer("/header/pageHeaderRenderer/content/pageHeaderViewModel")
        });

    let name = header
        .and_then(|header| header.pointer("/title/dynamicTextViewModel/text/content"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| util::meta(&doc, "og:title"));
    let avatar = header
        .and_then(|header| {
            header.pointer("/image/decoratedAvatarViewModel/avatar/avatarViewModel/image/sources")
        })
        .and_then(Value::as_array)
        .and_then(|sources| sources.last())
        .and_then(|source| source.get("url"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| util::meta(&doc, "og:image"));
    let description = header
        .and_then(|header| util::find_key(&header["description"], "descriptionPreviewViewModel"))
        .and_then(|preview| preview.pointer("/description/content"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| util::meta(&doc, "og:description"));

    let mut handle = None;
    let mut subscribers = None;

    if let Some(rows) = header
        .and_then(|header| header.pointer("/metadata/contentMetadataViewModel/metadataRows"))
        .and_then(Value::as_array)
    {
        for row in rows {
            for part in row
                .get("metadataParts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(text) = part.pointer("/text/content").and_then(Value::as_str) {
                    if text.starts_with('@') {
                        handle = Some(text.to_string());
                    }
                }

                if let Some(label) = part.get("accessibilityLabel").and_then(Value::as_str) {
                    if label.contains("subscriber") {
                        subscribers = Some(label.to_string());
                    }
                }
            }
        }
    }

    Ok(json!({
        "channel_id": channel_id,
        "name": name,
        "handle": handle,
        "avatar": avatar,
        "description": description,
        "subscribers": subscribers,
        "url": channel_id.clone().map(|id| format!("https://youtube.com/channel/{id}")),
    }))
}

async fn channel(State(state): State<AppState>, Query(params): Query<QueryParam>) -> ApiResult {
    Ok(Json(fetch_channel(&state, &params.query).await?))
}

async fn resolve(State(state): State<AppState>, Query(params): Query<QueryParam>) -> ApiResult {
    let data = fetch_channel(&state, &params.query).await?;

    Ok(Json(json!({
        "query": params.query,
        "channel_id": data.get("channel_id"),
        "handle": data.get("handle"),
        "name": data.get("name"),
    })))
}

async fn video(State(state): State<AppState>, Query(params): Query<VideoParam>) -> ApiResult {
    let id = params.id.trim();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(ApiError::bad_request("invalid video id"));
    }

    let data = util::get_json(
        &state,
        &format!("https://www.youtube.com/oembed?url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3D{id}&format=json"),
    )
    .await?;

    Ok(Json(json!({
        "id": id,
        "title": data.get("title"),
        "author": data.get("author_name"),
        "author_url": data.get("author_url"),
        "thumbnail": format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"),
        "url": format!("https://www.youtube.com/watch?v={id}"),
    })))
}
