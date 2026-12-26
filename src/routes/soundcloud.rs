use std::{collections::HashMap, time::Duration};

use axum::{
    extract::{Query, State},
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

const CACHE_TTL: Duration = Duration::from_secs(600);
const SEARCH_TTL: Duration = Duration::from_secs(300);
const CLIENT_ID_KEY: &str = "soundcloud:client_id";
const CLIENT_ID_TTL: Duration = Duration::from_secs(6 * 3600);
const DEFAULT_LIMIT: u32 = 10;
const MAX_LIMIT: u32 = 50;
const MAX_OFFSET: u32 = 10_000;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/search", get(search))
        .route("/track", get(track))
        .route("/user", get(user))
        .route("/playlist", get(playlist))
        .route("/stream", get(stream))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Track,
    User,
    Playlist,
}

impl Kind {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "track" => Some(Self::Track),
            "user" => Some(Self::User),
            "playlist" => Some(Self::Playlist),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Track => "track",
            Self::User => "user",
            Self::Playlist => "playlist",
        }
    }

    /// Collection name in the API and the search path segment.
    fn collection(self) -> &'static str {
        match self {
            Self::Track => "tracks",
            Self::User => "users",
            Self::Playlist => "playlists",
        }
    }

    fn matches(self, resolved: &str) -> bool {
        resolved == self.as_str()
    }
}

async fn search(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    let query = required_query(&params, "q")?;
    let kind = match params.get("type") {
        Some(value) => Kind::parse(value)
            .ok_or_else(|| ApiError::bad_request("type must be one of: track, user, playlist"))?,
        None => Kind::Track,
    };
    let limit = parse_limit(&params)?;
    let offset = parse_offset(&params)?;
    let key = search_key(kind, &query, limit, offset);

    if let Some(cached) = state.cache.get(&key) {
        return Ok(Json(cached));
    }

    let page = search_upstream(&state, kind, &query, limit, offset).await?;
    let body = json!({
        "ok": true,
        "platform": "soundcloud",
        "type": kind.as_str(),
        "query": query,
        "limit": limit,
        "offset": offset,
        "total": page.total,
        "data": page.items,
    });
    state.cache.insert(key, body.clone(), SEARCH_TTL);

    Ok(Json(body))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Identifier {
    Query,
    Id,
    Url,
}

enum Source {
    Query(String),
    Id(String),
    Url(String),
}

fn source(params: &HashMap<String, String>) -> Result<Source, ApiError> {
    let mut found: Vec<(&str, &str)> = Vec::new();

    for name in ["query", "id", "url"] {
        if let Some(value) = params.get(name) {
            let value = value.trim();

            if value.is_empty() {
                return Err(ApiError::bad_request(format!("{name} must not be empty")));
            }

            found.push((name, value));
        }
    }

    match found.as_slice() {
        [] => Err(ApiError::bad_request(
            "provide exactly one of query, id or url",
        )),
        [("query", value)] => Ok(Source::Query(value.to_string())),
        [("id", value)] => Ok(Source::Id(value.to_string())),
        [("url", value)] => Ok(Source::Url(value.to_string())),
        _ => Err(ApiError::bad_request(
            "provide only one of query, id or url",
        )),
    }
}

impl Source {
    fn kind(&self) -> Identifier {
        match self {
            Self::Query(_) => Identifier::Query,
            Self::Id(_) => Identifier::Id,
            Self::Url(_) => Identifier::Url,
        }
    }

    fn value(&self) -> &str {
        match self {
            Self::Query(value) | Self::Id(value) | Self::Url(value) => value,
        }
    }
}

fn identifier_key(identifier: Identifier, value: &str) -> String {
    let name = match identifier {
        Identifier::Query => "query",
        Identifier::Id => "id",
        Identifier::Url => "url",
    };
    format!("{name}:{value}")
}

fn lookup_key(kind: Kind, source: &Source) -> String {
    format!(
        "soundcloud:lookup:{}:{}",
        kind.as_str(),
        identifier_key(source.kind(), source.value())
    )
}

fn entity_key(kind: Kind, id: &str) -> String {
    format!("soundcloud:entity:{}:{id}", kind.as_str())
}

fn parse_id(id: &str) -> Result<u64, ApiError> {
    match id.trim().parse::<u64>() {
        Ok(value) if value > 0 => Ok(value),
        _ => Err(ApiError::bad_request(format!("invalid SoundCloud id: {id}"))),
    }
}

fn validate_url(url: &str) -> Result<(), ApiError> {
    let invalid = || ApiError::bad_request("invalid SoundCloud URL");
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(invalid)?;
    let mut parts = rest.split('/');
    let host = parts
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let allowed = [
        "soundcloud.com",
        "www.soundcloud.com",
        "m.soundcloud.com",
        "on.soundcloud.com",
    ];

    if !allowed.contains(&host.as_str()) {
        return Err(invalid());
    }

    let path = parts.next().unwrap_or_default();
    if path.is_empty() || path.starts_with('?') {
        return Err(invalid());
    }

    Ok(())
}

fn required_query(params: &HashMap<String, String>, name: &str) -> Result<String, ApiError> {
    let value = params
        .get(name)
        .map(|value| value.trim())
        .unwrap_or_default();

    if value.is_empty() {
        return Err(ApiError::bad_request(format!("{name} is required")));
    }

    Ok(value.to_string())
}

fn parse_limit(params: &HashMap<String, String>) -> Result<u32, ApiError> {
    let Some(value) = params.get("limit") else {
        return Ok(DEFAULT_LIMIT);
    };
    let limit: u32 = value
        .trim()
        .parse()
        .map_err(|_| ApiError::bad_request("limit must be an integer"))?;

    if limit == 0 || limit > MAX_LIMIT {
        return Err(ApiError::bad_request(format!(
            "limit must be between 1 and {MAX_LIMIT}"
        )));
    }

    Ok(limit)
}

fn parse_offset(params: &HashMap<String, String>) -> Result<u32, ApiError> {
    let Some(value) = params.get("offset") else {
        return Ok(0);
    };
    let offset: u32 = value
        .trim()
        .parse()
        .map_err(|_| ApiError::bad_request("offset must be a non-negative integer"))?;

    if offset > MAX_OFFSET {
        return Err(ApiError::bad_request(format!(
            "offset must be at most {MAX_OFFSET}"
        )));
    }

    Ok(offset)
}

fn search_key(kind: Kind, query: &str, limit: u32, offset: u32) -> String {
    format!(
        "soundcloud:search:{}:{}:{limit}:{offset}:{query}",
        kind.as_str()
    )
}

async fn track(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    lookup(state, Kind::Track, params).await
}

async fn user(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    lookup(state, Kind::User, params).await
}

async fn playlist(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    lookup(state, Kind::Playlist, params).await
}

async fn lookup(
    state: AppState,
    kind: Kind,
    params: HashMap<String, String>,
) -> ApiResult {
    let source = source(&params)?;
    let key = lookup_key(kind, &source);

    if let Some(cached) = state.cache.get(&key) {
        return Ok(Json(cached));
    }

    let record = match &source {
        Source::Id(id) => fetch_by_id(&state, kind, parse_id(id)?).await?,
        Source::Url(url) => {
            validate_url(url)?;
            let resolved = api_get(&state, "/resolve", &[("url", url.as_str())]).await?;
            let resolved_kind = resolved.get("kind").and_then(Value::as_str).unwrap_or_default();

            if !kind.matches(resolved_kind) {
                return Err(ApiError::bad_request(format!(
                    "url is not a SoundCloud {} URL",
                    kind.as_str()
                )));
            }

            resolved
        }
        Source::Query(query) => {
            let page = search_upstream(&state, kind, query, 1, 0).await?;
            let id = page
                .items
                .first()
                .and_then(|item| item.get("id"))
                .and_then(Value::as_u64)
                .ok_or_else(|| {
                    ApiError::not_found(format!(
                        "no SoundCloud {} found for \"{query}\"",
                        kind.as_str()
                    ))
                })?;

            fetch_by_id(&state, kind, id).await?
        }
    };

    let data = match kind {
        Kind::Track => normalize_track(&record),
        Kind::User => normalize_user(&record),
        Kind::Playlist => normalize_playlist(&record),
    };
    let body = json!({
        "ok": true,
        "platform": "soundcloud",
        "type": kind.as_str(),
        "data": data,
    });
    state.cache.insert(key, body.clone(), CACHE_TTL);

    Ok(Json(body))
}

async fn stream(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    if params.contains_key("query") {
        return Err(ApiError::bad_request(
            "stream accepts id or url, not query",
        ));
    }

    let source = source(&params)?;
    let record = match &source {
        Source::Id(id) => fetch_by_id(&state, Kind::Track, parse_id(id)?).await?,
        Source::Url(url) => {
            validate_url(url)?;
            let resolved = api_get(&state, "/resolve", &[("url", url.as_str())]).await?;

            if resolved.get("kind").and_then(Value::as_str) != Some("track") {
                return Err(ApiError::bad_request(
                    "url is not a SoundCloud track URL",
                ));
            }

            resolved
        }
        Source::Query(_) => {
            return Err(ApiError::bad_request(
                "stream accepts id or url, not query",
            ));
        }
    };

    let streamable = record
        .get("streamable")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let access = record.get("access").and_then(Value::as_str);
    let transcodings: Vec<Value> = record
        .pointer("/media/transcodings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|transcoding| {
            json!({
                "url": transcoding.get("url"),
                "preset": transcoding.get("preset"),
                "quality": transcoding.get("quality"),
                "protocol": transcoding.pointer("/format/protocol"),
                "mime_type": transcoding.pointer("/format/mime_type"),
                "snipped": transcoding.get("snipped"),
                "duration_ms": transcoding.get("duration"),
            })
        })
        .collect();
    let available = streamable && access != Some("blocked") && !transcodings.is_empty();
    let playback = if available {
        resolve_stream_url(&state, &record).await?
    } else {
        None
    };

    Ok(Json(json!({
        "ok": true,
        "platform": "soundcloud",
        "type": "stream",
        "data": {
            "id": record.get("id"),
            "title": record.get("title"),
            "url": record.get("permalink_url"),
            "available": available,
            "streamable": streamable,
            "access": access,
            "transcodings": transcodings,
            "stream_url": playback.as_ref().and_then(|url| url.get("stream_url")).cloned().unwrap_or(Value::Null),
            "expires_at": playback.as_ref().and_then(|url| url.get("expires_at")).cloned().unwrap_or(Value::Null),
            "message": if available { Value::Null } else { json!("streaming is not available for this track") },
        },
    })))
}

fn pick_transcoding(track: &Value) -> Option<&Value> {
    let transcodings = track.pointer("/media/transcodings")?.as_array()?;

    transcodings
        .iter()
        .find(|transcoding| {
            transcoding.pointer("/format/protocol").and_then(Value::as_str) == Some("progressive")
        })
        .or_else(|| transcodings.first())
}

/// Ask SoundCloud to authorize the track's chosen transcoding. The returned
/// URL is the same short-lived, signed playback URL the web player receives.
async fn resolve_stream_url(state: &AppState, track: &Value) -> Result<Option<Value>, ApiError> {
    let Some(transcoding) = pick_transcoding(track) else {
        return Ok(None);
    };
    let Some(url) = transcoding.get("url").and_then(Value::as_str) else {
        return Ok(None);
    };

    let data = get_json(state, url, &[]).await?;
    let Some(stream_url) = data.get("url").and_then(Value::as_str) else {
        return Ok(None);
    };

    Ok(Some(json!({
        "stream_url": stream_url,
        "expires_at": util::url_param(stream_url, "expires").and_then(|value| value.parse::<u64>().ok()),
    })))
}

async fn fetch_by_id(state: &AppState, kind: Kind, id: u64) -> Result<Value, ApiError> {
    let key = entity_key(kind, &id.to_string());

    if let Some(cached) = state.cache.get(&key) {
        return Ok(cached);
    }

    let record = api_get(
        state,
        &format!("/{}/{id}", kind.collection()),
        &[],
    )
    .await?;

    if record.get("id").is_none() {
        return Err(ApiError::not_found(format!(
            "SoundCloud {} {id} was not found",
            kind.as_str()
        )));
    }

    state.cache.insert(key, record.clone(), CACHE_TTL);

    Ok(record)
}

struct Page {
    items: Vec<Value>,
    total: u64,
}

async fn search_upstream(
    state: &AppState,
    kind: Kind,
    query: &str,
    limit: u32,
    offset: u32,
) -> Result<Page, ApiError> {
    let limit = limit.to_string();
    let offset = offset.to_string();
    let data = api_get(
        state,
        &format!("/search/{}", kind.collection()),
        &[
            ("q", query),
            ("limit", limit.as_str()),
            ("offset", offset.as_str()),
        ],
    )
    .await?;
    let collection = data
        .get("collection")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let items: Vec<Value> = collection
        .iter()
        .filter_map(|item| normalize_summary(kind, item))
        .collect();
    let total = data
        .get("total_results")
        .and_then(Value::as_u64)
        .unwrap_or(items.len() as u64);

    Ok(Page { items, total })
}

/// GET a SoundCloud API resource with the public web client id attached.
async fn api_get(
    state: &AppState,
    path_or_url: &str,
    query: &[(&str, &str)],
) -> Result<Value, ApiError> {
    get_json(state, path_or_url, query).await
}

async fn get_json(
    state: &AppState,
    path_or_url: &str,
    query: &[(&str, &str)],
) -> Result<Value, ApiError> {
    let mut attempt = 0;

    loop {
        let client_id = client_id(state).await?;
        let url = if path_or_url.starts_with("http://") || path_or_url.starts_with("https://") {
            path_or_url.to_string()
        } else {
            format!("{}{}", state.soundcloud.api_base, path_or_url)
        };
        let mut pairs: Vec<(&str, &str)> = query.to_vec();
        pairs.push(("client_id", client_id.as_str()));
        let response = state.client.get(&url).query(&pairs).send().await?;
        let status = response.status();

        if status.is_success() {
            return Ok(response.json().await?);
        }

        // A rotated client id shows up as 401/403; refresh it once.
        if matches!(status.as_u16(), 401 | 403)
            && attempt == 0
            && state.soundcloud.client_id.is_none()
        {
            state.cache.remove(CLIENT_ID_KEY);
            attempt += 1;
            continue;
        }

        return Err(util::status_error("soundcloud", status));
    }
}

async fn client_id(state: &AppState) -> Result<String, ApiError> {
    if let Some(id) = &state.soundcloud.client_id {
        return Ok(id.clone());
    }

    if let Some(id) = state
        .cache
        .get(CLIENT_ID_KEY)
        .and_then(|value| value.as_str().map(str::to_string))
    {
        return Ok(id);
    }

    let id = scrape_client_id(state).await?;
    state
        .cache
        .insert(CLIENT_ID_KEY, json!(id), CLIENT_ID_TTL);

    Ok(id)
}

/// SoundCloud's website ships its public web client id in the page or one of
/// its JavaScript bundles. It is the id the browser itself uses.
async fn scrape_client_id(state: &AppState) -> Result<String, ApiError> {
    let response = state.client.get(&state.soundcloud.web_base).send().await?;
    let status = response.status();

    if !status.is_success() {
        return Err(util::status_error("soundcloud", status));
    }

    let html = response.text().await?;

    if let Some(id) = find_client_id(&html) {
        return Ok(id);
    }

    let doc = Html::parse_document(&html);
    let selector = Selector::parse("script[src]")
        .map_err(|error| ApiError::upstream(error.to_string()))?;
    let sources: Vec<String> = doc
        .select(&selector)
        .filter_map(|node| node.value().attr("src"))
        .map(str::to_string)
        .collect();

    for src in sources {
        if !src.ends_with(".js") || !src.contains("sndcdn.com") {
            continue;
        }

        let Ok(response) = state.client.get(&src).send().await else {
            continue;
        };

        if !response.status().is_success() {
            continue;
        }

        let Ok(text) = response.text().await else {
            continue;
        };

        if let Some(id) = find_client_id(&text) {
            return Ok(id);
        }
    }

    Err(ApiError::upstream(
        "could not determine the SoundCloud client id",
    ))
}

fn find_client_id(text: &str) -> Option<String> {
    let mut rest = text;

    while let Some(index) = rest.find("client_id") {
        let after = &rest[index + "client_id".len()..];
        let after = after.trim_start();
        let after = after
            .strip_prefix(':')
            .or_else(|| after.strip_prefix('='))
            .unwrap_or(after);
        let after = after.trim_start_matches(|c: char| c.is_whitespace() || c == '"' || c == '\'');
        let candidate: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();

        if candidate.len() == 32 {
            return Some(candidate);
        }

        rest = after;
    }

    None
}

fn normalize_summary(kind: Kind, item: &Value) -> Option<Value> {
    if !item.is_object() {
        return None;
    }

    Some(match kind {
        Kind::Track => normalize_track(item),
        Kind::User => normalize_user(item),
        Kind::Playlist => normalize_playlist_summary(item),
    })
}

fn user_summary(user: &Value) -> Value {
    json!({
        "id": user.get("id"),
        "username": user.get("username"),
        "url": user.get("permalink_url"),
        "avatar": user.get("avatar_url"),
        "verified": user.get("verified"),
    })
}

fn normalize_track(track: &Value) -> Value {
    json!({
        "id": track.get("id"),
        "title": track.get("title"),
        "url": track.get("permalink_url"),
        "artwork": track.get("artwork_url"),
        "duration_ms": track.get("duration"),
        "genre": track.get("genre"),
        "description": track.get("description"),
        "user": track.get("user").map(user_summary),
        "playback_count": track.get("playback_count"),
        "likes_count": track.get("likes_count"),
        "comment_count": track.get("comment_count"),
        "reposts_count": track.get("reposts_count"),
        "created_at": track.get("created_at"),
        "streamable": track.get("streamable"),
        "access": track.get("access"),
    })
}

fn normalize_user(user: &Value) -> Value {
    json!({
        "id": user.get("id"),
        "username": user.get("username"),
        "full_name": user.get("full_name"),
        "url": user.get("permalink_url"),
        "avatar": user.get("avatar_url"),
        "description": user.get("description"),
        "country": user.get("country_code"),
        "city": user.get("city"),
        "followers": user.get("followers_count"),
        "followings": user.get("followings_count"),
        "track_count": user.get("track_count"),
        "playlist_count": user.get("playlist_count"),
        "verified": user.get("verified"),
        "created_at": user.get("created_at"),
    })
}

fn normalize_playlist_summary(playlist: &Value) -> Value {
    json!({
        "id": playlist.get("id"),
        "title": playlist.get("title"),
        "url": playlist.get("permalink_url"),
        "artwork": playlist.get("artwork_url"),
        "description": playlist.get("description"),
        "genre": playlist.get("genre"),
        "duration_ms": playlist.get("duration"),
        "track_count": playlist.get("track_count"),
        "user": playlist.get("user").map(user_summary),
        "likes_count": playlist.get("likes_count"),
        "created_at": playlist.get("created_at"),
    })
}

fn normalize_playlist(playlist: &Value) -> Value {
    let mut value = normalize_playlist_summary(playlist);
    let tracks: Option<Vec<Value>> = playlist
        .get("tracks")
        .and_then(Value::as_array)
        .map(|tracks| {
            tracks
                .iter()
                .filter(|track| track.get("id").is_some())
                .map(normalize_track)
                .collect()
        });

    if let Some(tracks) = tracks {
        if let Some(object) = value.as_object_mut() {
            object.insert("tracks".to_string(), json!(tracks));
        }
    }

    value
}
