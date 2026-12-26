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
const TOKEN_KEY: &str = "spotify:token";
const DEFAULT_LIMIT: u32 = 10;
const MAX_LIMIT: u32 = 50;
const MAX_OFFSET: u32 = 10_000;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/search", get(search))
        .route("/track", get(track))
        .route("/album", get(album))
        .route("/artist", get(artist))
        .route("/playlist", get(playlist))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Track,
    Album,
    Artist,
    Playlist,
}

impl Kind {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "track" => Some(Self::Track),
            "album" => Some(Self::Album),
            "artist" => Some(Self::Artist),
            "playlist" => Some(Self::Playlist),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Track => "track",
            Self::Album => "album",
            Self::Artist => "artist",
            Self::Playlist => "playlist",
        }
    }

    /// Collection name in the Web API and SoundCloud-style plural.
    fn collection(self) -> &'static str {
        match self {
            Self::Track => "tracks",
            Self::Album => "albums",
            Self::Artist => "artists",
            Self::Playlist => "playlists",
        }
    }
}

async fn search(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    let query = required_query(&params, "q")?;
    let kind = match params.get("type") {
        Some(value) => Kind::parse(value).ok_or_else(|| {
            ApiError::bad_request("type must be one of: track, album, artist, playlist")
        })?,
        None => Kind::Track,
    };
    let limit = parse_limit(&params)?;
    let offset = parse_offset(&params)?;
    let key = search_key(kind, &query, limit, offset);

    if let Some(cached) = state.cache.get(&key) {
        return Ok(Json(cached));
    }

    let (items, total) = api_search(&state, kind, &query, limit, offset).await?;
    let body = json!({
        "ok": true,
        "platform": "spotify",
        "type": kind.as_str(),
        "query": query,
        "limit": limit,
        "offset": offset,
        "total": total,
        "data": items,
    });
    state.cache.insert(key, body.clone(), SEARCH_TTL);

    Ok(Json(body))
}

async fn track(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    lookup(state, Kind::Track, params).await
}

async fn album(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    lookup(state, Kind::Album, params).await
}

async fn artist(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    lookup(state, Kind::Artist, params).await
}

async fn playlist(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult {
    lookup(state, Kind::Playlist, params).await
}

enum Identifier {
    Query(String),
    Id(String),
    Url(String),
}

fn identifier(params: &HashMap<String, String>) -> Result<Identifier, ApiError> {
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
        [("query", value)] => Ok(Identifier::Query(value.to_string())),
        [("id", value)] => Ok(Identifier::Id(value.to_string())),
        [("url", value)] => Ok(Identifier::Url(value.to_string())),
        _ => Err(ApiError::bad_request(
            "provide only one of query, id or url",
        )),
    }
}

fn identifier_key(identifier: &Identifier) -> String {
    match identifier {
        Identifier::Query(value) => format!("query:{value}"),
        Identifier::Id(value) => format!("id:{value}"),
        Identifier::Url(value) => format!("url:{value}"),
    }
}

fn validate_id(id: &str) -> Result<(), ApiError> {
    if id.len() == 22 && id.chars().all(|c| c.is_ascii_alphanumeric()) {
        Ok(())
    } else {
        Err(ApiError::bad_request(format!("invalid Spotify id: {id}")))
    }
}

/// Extract the entity kind and id from a Spotify web URL, e.g.
/// `https://open.spotify.com/intl-de/track/4uLU...?si=...`.
fn parse_url(url: &str) -> Result<(Kind, String), ApiError> {
    let invalid = || ApiError::bad_request("invalid Spotify URL");
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(invalid)?;
    let (host, path) = rest.split_once('/').ok_or_else(invalid)?;

    if !host.eq_ignore_ascii_case("open.spotify.com")
        && !host.eq_ignore_ascii_case("play.spotify.com")
    {
        return Err(invalid());
    }

    let path = path.split(['?', '#']).next().unwrap_or(path);
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    let mut first = segments.next().ok_or_else(invalid)?;

    if first == "embed" {
        first = segments.next().ok_or_else(invalid)?;
    } else if first.starts_with("intl-") {
        first = segments.next().ok_or_else(invalid)?;
    }

    let kind = Kind::parse(first).ok_or_else(invalid)?;
    let id = segments.next().ok_or_else(invalid)?;
    validate_id(id)?;

    Ok((kind, id.to_string()))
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
        "spotify:search:{}:{}:{limit}:{offset}:{query}",
        kind.as_str()
    )
}

fn lookup_key(kind: Kind, identifier: &Identifier) -> String {
    format!(
        "spotify:lookup:{}:{}",
        kind.as_str(),
        identifier_key(identifier)
    )
}

fn entity_key(kind: Kind, id: &str) -> String {
    format!("spotify:entity:{}:{id}", kind.as_str())
}

async fn lookup(
    state: AppState,
    kind: Kind,
    params: HashMap<String, String>,
) -> ApiResult {
    let identifier = identifier(&params)?;
    let key = lookup_key(kind, &identifier);

    if let Some(cached) = state.cache.get(&key) {
        return Ok(Json(cached));
    }

    let id = resolve_id(&state, kind, &identifier).await?;
    let data = if let Some(cached) = state.cache.get(&entity_key(kind, &id)) {
        cached
    } else {
        let data = if state.spotify.has_credentials() {
            api_entity(&state, kind, &id).await?
        } else {
            embed_entity(&state, kind, &id).await?
        };
        state.cache.insert(entity_key(kind, &id), data.clone(), CACHE_TTL);
        data
    };

    let body = json!({
        "ok": true,
        "platform": "spotify",
        "type": kind.as_str(),
        "data": data,
    });
    state.cache.insert(key, body.clone(), CACHE_TTL);

    Ok(Json(body))
}

async fn resolve_id(
    state: &AppState,
    kind: Kind,
    identifier: &Identifier,
) -> Result<String, ApiError> {
    match identifier {
        Identifier::Id(id) => {
            validate_id(id)?;
            Ok(id.clone())
        }
        Identifier::Url(url) => {
            let (url_kind, id) = parse_url(url)?;

            if url_kind != kind {
                return Err(ApiError::bad_request(format!(
                    "url is not a Spotify {} URL",
                    kind.as_str()
                )));
            }

            Ok(id)
        }
        Identifier::Query(query) => {
            let (items, _) = api_search(state, kind, query, 1, 0).await?;
            let id = items
                .first()
                .and_then(|item| item.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ApiError::not_found(format!(
                        "no Spotify {} found for \"{query}\"",
                        kind.as_str()
                    ))
                })?;

            Ok(id.to_string())
        }
    }
}

fn credentials_error() -> ApiError {
    ApiError::service_unavailable(
        "Spotify search and query lookups need SPOTIFY_CLIENT_ID and SPOTIFY_CLIENT_SECRET; \
         id and url lookups work without them",
    )
}

async fn spotify_token(state: &AppState) -> Result<String, ApiError> {
    let (Some(client_id), Some(client_secret)) =
        (&state.spotify.client_id, &state.spotify.client_secret)
    else {
        return Err(credentials_error());
    };

    if let Some(token) = state
        .cache
        .get(TOKEN_KEY)
        .and_then(|value| value.as_str().map(str::to_string))
    {
        return Ok(token);
    }

    let response = state
        .client
        .post(format!("{}/api/token", state.spotify.accounts_base))
        .basic_auth(client_id, Some(client_secret))
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .body("grant_type=client_credentials")
        .send()
        .await?;
    let status = response.status();

    if !status.is_success() {
        return Err(match status.as_u16() {
            429 => ApiError::too_many_requests("spotify token endpoint rate limit reached"),
            _ => ApiError::upstream(format!("spotify token endpoint returned {status}")),
        });
    }

    let data: Value = response.json().await?;
    let token = data
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::upstream("spotify token response had no access token"))?
        .to_string();
    let expires_in = data
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(3600);
    let ttl = Duration::from_secs(expires_in.saturating_sub(60).max(30));
    state.cache.insert(TOKEN_KEY, json!(token), ttl);

    Ok(token)
}

async fn api_search(
    state: &AppState,
    kind: Kind,
    query: &str,
    limit: u32,
    offset: u32,
) -> Result<(Vec<Value>, u64), ApiError> {
    let token = spotify_token(state).await?;
    let limit = limit.to_string();
    let offset = offset.to_string();
    let mut request = state
        .client
        .get(format!("{}/search", state.spotify.api_base))
        .bearer_auth(token)
        .query(&[
            ("q", query),
            ("type", kind.as_str()),
            ("limit", limit.as_str()),
            ("offset", offset.as_str()),
        ]);

    if let Some(market) = &state.spotify.market {
        request = request.query(&[("market", market.as_str())]);
    }

    let data = util::send_json(request, "spotify").await?;
    let collection = data.get(kind.collection()).cloned().unwrap_or(Value::Null);
    let items: Vec<Value> = collection
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| normalize_api(kind, item))
        .collect();
    let total = collection
        .get("total")
        .and_then(Value::as_u64)
        .unwrap_or(items.len() as u64);

    Ok((items, total))
}

async fn api_entity(state: &AppState, kind: Kind, id: &str) -> Result<Value, ApiError> {
    let token = spotify_token(state).await?;
    let mut request = state
        .client
        .get(format!(
            "{}/{}/{}",
            state.spotify.api_base,
            kind.collection(),
            id
        ))
        .bearer_auth(token);

    if let Some(market) = &state.spotify.market {
        request = request.query(&[("market", market.as_str())]);
    }

    let data = util::send_json(request, "spotify").await?;
    let data = normalize_api(kind, &data)
        .ok_or_else(|| ApiError::not_found(format!("Spotify {} {id} was not found", kind.as_str())))?;
    Ok(data)
}

/// Keyless lookup through the public embed page, used when no Web API
/// credentials are configured.
async fn embed_entity(state: &AppState, kind: Kind, id: &str) -> Result<Value, ApiError> {
    let url = format!(
        "{}/embed/{}/{}",
        state.spotify.open_base,
        kind.as_str(),
        id
    );
    let response = state.client.get(&url).send().await?;
    let status = response.status();

    if !status.is_success() {
        return Err(util::status_error("spotify", status));
    }

    let html = response.text().await?;
    let entity = parse_embed(&html).ok_or_else(|| {
        ApiError::not_found(format!("Spotify {} {id} was not found", kind.as_str()))
    })?;

    Ok(normalize_embed(kind, &entity))
}

/// Read `props.pageProps.state.data.entity` out of the embed page's Next.js
/// data. Spotify renders its "page not found" state with a 200 status, so a
/// missing entity is the not-found signal.
fn parse_embed(html: &str) -> Option<Value> {
    let doc = Html::parse_document(html);
    let selector = Selector::parse(r#"script[id="__NEXT_DATA__"]"#).ok()?;
    let raw = doc.select(&selector).next()?.inner_html();
    let data: Value = serde_json::from_str(&raw).ok()?;
    let page = data.pointer("/props/pageProps")?;

    if page.get("status").is_some() {
        return None;
    }

    page.pointer("/state/data/entity")
        .filter(|entity| entity.is_object())
        .cloned()
}

fn normalize_api(kind: Kind, item: &Value) -> Option<Value> {
    if !item.is_object() {
        return None;
    }

    Some(match kind {
        Kind::Track => api_track(item),
        Kind::Album => api_album(item),
        Kind::Artist => api_artist(item),
        Kind::Playlist => api_playlist(item),
    })
}

fn normalize_embed(kind: Kind, entity: &Value) -> Value {
    match kind {
        Kind::Track => embed_track(entity),
        Kind::Album => embed_album(entity),
        Kind::Artist => embed_artist_entity(entity),
        Kind::Playlist => embed_playlist(entity),
    }
}

fn external_url(item: &Value) -> Value {
    item.pointer("/external_urls/spotify")
        .cloned()
        .unwrap_or(Value::Null)
}

fn api_artist_ref(artist: &Value) -> Value {
    json!({
        "id": artist.get("id"),
        "name": artist.get("name"),
        "url": external_url(artist),
    })
}

fn largest_image(images: Option<&Value>) -> Value {
    images
        .and_then(Value::as_array)
        .and_then(|images| {
            images.iter().max_by_key(|image| {
                image
                    .get("width")
                    .and_then(Value::as_u64)
                    .unwrap_or_default()
            })
        })
        .and_then(|image| image.get("url"))
        .cloned()
        .unwrap_or(Value::Null)
}

fn api_track(track: &Value) -> Value {
    let artists: Vec<Value> = track
        .get("artists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(api_artist_ref)
        .collect();
    let album = track.get("album");

    json!({
        "id": track.get("id"),
        "title": track.get("name"),
        "artists": artists,
        "album": album.map(|album| json!({
            "id": album.get("id"),
            "name": album.get("name"),
            "release_date": album.get("release_date"),
            "url": external_url(album),
        })),
        "artwork": largest_image(album.and_then(|album| album.get("images"))),
        "duration_ms": track.get("duration_ms"),
        "explicit": track.get("explicit"),
        "preview_url": track.get("preview_url"),
        "popularity": track.get("popularity"),
        "url": external_url(track),
    })
}

fn api_album(album: &Value) -> Value {
    let artists: Vec<Value> = album
        .get("artists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(api_artist_ref)
        .collect();
    let tracks: Vec<Value> = album
        .pointer("/tracks/items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|track| {
            json!({
                "id": track.get("id"),
                "title": track.get("name"),
                "artists": track
                    .get("artists")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(api_artist_ref)
                    .collect::<Vec<_>>(),
                "duration_ms": track.get("duration_ms"),
                "explicit": track.get("explicit"),
                "track_number": track.get("track_number"),
                "disc_number": track.get("disc_number"),
                "preview_url": track.get("preview_url"),
                "url": external_url(track),
            })
        })
        .collect();
    let mut value = json!({
        "id": album.get("id"),
        "title": album.get("name"),
        "artists": artists,
        "artwork": largest_image(album.get("images")),
        "release_date": album.get("release_date"),
        "album_type": album.get("album_type"),
        "total_tracks": album.get("total_tracks"),
        "label": album.get("label"),
        "genres": album.get("genres"),
        "tracks": tracks,
        "url": external_url(album),
    });

    if album.get("tracks").is_none() {
        if let Some(object) = value.as_object_mut() {
            object.remove("tracks");
        }
    }

    value
}

fn api_artist(artist: &Value) -> Value {
    json!({
        "id": artist.get("id"),
        "name": artist.get("name"),
        "artwork": largest_image(artist.get("images")),
        "genres": artist.get("genres"),
        "followers": artist.pointer("/followers/total"),
        "popularity": artist.get("popularity"),
        "url": external_url(artist),
    })
}

fn api_playlist(playlist: &Value) -> Value {
    let tracks: Vec<Value> = playlist
        .pointer("/tracks/items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("track").filter(|track| track.is_object()).map(api_track))
        .collect();
    let mut value = json!({
        "id": playlist.get("id"),
        "title": playlist.get("name"),
        "description": playlist.get("description"),
        "owner": playlist.get("owner").map(|owner| json!({
            "id": owner.get("id"),
            "name": owner.get("display_name"),
            "url": external_url(owner),
        })),
        "artwork": largest_image(playlist.get("images")),
        "followers": playlist.pointer("/followers/total"),
        "public": playlist.get("public"),
        "track_count": playlist.pointer("/tracks/total"),
        "tracks": tracks,
        "url": external_url(playlist),
    });

    if playlist.get("tracks").is_none() {
        if let Some(object) = value.as_object_mut() {
            object.remove("tracks");
        }
    }

    value
}

fn embed_artwork(entity: &Value) -> Value {
    entity
        .pointer("/visualIdentity/image")
        .and_then(Value::as_array)
        .and_then(|images| {
            images.iter().max_by_key(|image| {
                image
                    .get("maxHeight")
                    .and_then(Value::as_u64)
                    .unwrap_or_default()
            })
        })
        .and_then(|image| image.get("url"))
        .cloned()
        .or_else(|| {
            entity
                .pointer("/coverArt/sources")
                .and_then(Value::as_array)
                .and_then(|sources| sources.first())
                .and_then(|source| source.get("url"))
                .cloned()
        })
        .unwrap_or(Value::Null)
}

fn embed_url(entity: &Value, kind: &str) -> Value {
    let id = entity
        .get("id")
        .and_then(Value::as_str)
        .or_else(|| {
            entity
                .get("uri")
                .and_then(Value::as_str)
                .and_then(|uri| uri.rsplit(':').next())
        });

    match id {
        Some(id) => json!(format!("https://open.spotify.com/{kind}/{id}")),
        None => Value::Null,
    }
}

fn uri_id(uri: Option<&str>) -> Option<&str> {
    uri.and_then(|uri| uri.rsplit(':').next())
}

fn embed_artist_ref(artist: &Value) -> Value {
    let id = uri_id(artist.get("uri").and_then(Value::as_str));

    json!({
        "id": id,
        "name": artist.get("name"),
        "url": id.map(|id| format!("https://open.spotify.com/artist/{id}")),
    })
}

fn embed_track_list(entity: &Value) -> Vec<Value> {
    entity
        .get("trackList")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|track| {
            let id = uri_id(track.get("uri").and_then(Value::as_str));
            let artists = track
                .get("subtitle")
                .and_then(Value::as_str)
                .map(|name| vec![json!({ "name": name })])
                .unwrap_or_default();

            json!({
                "id": id,
                "title": track.get("title"),
                "artists": artists,
                "duration_ms": track.get("duration"),
                "explicit": track.get("isExplicit"),
                "preview_url": track.pointer("/audioPreview/url"),
                "url": id.map(|id| format!("https://open.spotify.com/track/{id}")),
            })
        })
        .collect()
}

fn embed_track(entity: &Value) -> Value {
    let artists: Vec<Value> = entity
        .get("artists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(embed_artist_ref)
        .collect();

    json!({
        "id": entity.get("id"),
        "title": entity.get("name"),
        "artists": artists,
        "album": Value::Null,
        "artwork": embed_artwork(entity),
        "duration_ms": entity.get("duration"),
        "explicit": entity.get("isExplicit"),
        "preview_url": entity.pointer("/audioPreview/url"),
        "url": embed_url(entity, "track"),
    })
}

fn embed_album(entity: &Value) -> Value {
    let artists = entity
        .get("subtitle")
        .and_then(Value::as_str)
        .map(|name| vec![json!({ "name": name })])
        .unwrap_or_default();
    let release_date = entity
        .pointer("/releaseDate/isoString")
        .and_then(Value::as_str)
        .map(|date| date.split('T').next().unwrap_or(date));

    json!({
        "id": entity.get("id"),
        "title": entity.get("name"),
        "artists": artists,
        "artwork": embed_artwork(entity),
        "release_date": release_date,
        "duration_ms": entity.get("duration"),
        "track_count": entity.get("trackList").and_then(Value::as_array).map(|list| list.len()),
        "tracks": embed_track_list(entity),
        "url": embed_url(entity, "album"),
    })
}

fn embed_artist_entity(entity: &Value) -> Value {
    json!({
        "id": entity.get("id"),
        "name": entity.get("name"),
        "artwork": embed_artwork(entity),
        "top_tracks": embed_track_list(entity),
        "url": embed_url(entity, "artist"),
    })
}

fn embed_playlist(entity: &Value) -> Value {
    json!({
        "id": entity.get("id"),
        "title": entity.get("name"),
        "owner": entity.get("subtitle").and_then(Value::as_str).map(|name| json!({ "name": name })),
        "artwork": embed_artwork(entity),
        "track_count": entity.get("trackList").and_then(Value::as_array).map(|list| list.len()),
        "tracks": embed_track_list(entity),
        "url": embed_url(entity, "playlist"),
    })
}
