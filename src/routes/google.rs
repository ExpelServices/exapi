use axum::{
    extract::{Query, State},
    routing::get,
    Json, Router,
};
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    error::{ApiError, ApiResult},
    state::AppState,
    util,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/search", get(search))
        .route("/images", get(images))
}

#[derive(Deserialize)]
struct SearchParams {
    q: String,
    safe: Option<bool>,
}

fn selector(query: &str) -> Result<Selector, ApiError> {
    Selector::parse(query).map_err(|error| ApiError::upstream(error.to_string()))
}

fn google_results(doc: &Html) -> Result<Vec<Value>, ApiError> {
    let blocks = selector("div.MjjYud")?;
    let headings = selector("a h3")?;
    let snippets = selector("div.VwiC3b, span.aCOpRe, div.IsZvec")?;

    let mut results = Vec::new();

    for block in doc.select(&blocks) {
        let Some(heading) = block.select(&headings).next() else {
            continue;
        };
        let link = heading
            .parent()
            .and_then(scraper::ElementRef::wrap)
            .and_then(|anchor| anchor.value().attr("href"))
            .unwrap_or_default();
        let link = util::url_param(link, "q").unwrap_or_else(|| link.to_string());

        if !link.starts_with("http") {
            continue;
        }

        results.push(json!({
            "title": heading.text().collect::<String>(),
            "url": link,
            "snippet": block
                .select(&snippets)
                .next()
                .map(|node| node.text().collect::<String>())
                .unwrap_or_default(),
        }));
    }

    Ok(results)
}

async fn duckduckgo_results(
    state: &AppState,
    query: &str,
    safe: bool,
) -> Result<Vec<Value>, ApiError> {
    let html = util::get_text_cookies(
        state,
        &format!(
            "https://lite.duckduckgo.com/lite/?q={}&p={}",
            util::urlencode(query),
            if safe { "1" } else { "-1" }
        ),
        "Youtube",
    )
    .await?;
    let doc = Html::parse_document(&html);
    let links = selector("a.result-link")?;
    let snippets = selector("td.result-snippet")?;

    Ok(doc
        .select(&links)
        .enumerate()
        .filter_map(|(index, link)| {
            let mut href = link.value().attr("href")?.to_string();

            if href.starts_with("//") {
                href = format!("https:{href}");
            }
            if href.contains("duckduckgo.com/l/") {
                href = util::url_param(&href, "uddg").unwrap_or(href);
            }
            if !href.starts_with("http") {
                return None;
            }

            Some(json!({
                "title": link.text().collect::<String>(),
                "url": href,
                "snippet": doc
                    .select(&snippets)
                    .nth(index)
                    .map(|node| node.text().collect::<String>())
                    .unwrap_or_default(),
            }))
        })
        .collect())
}

async fn search(State(state): State<AppState>, Query(params): Query<SearchParams>) -> ApiResult {
    let safe = params.safe.unwrap_or(true);
    let mut results = Vec::new();
    let mut source = "google";

    if let Ok(html) = util::get_text_cookies(
        &state,
        &format!(
            "https://www.google.com/search?q={}&num=10&hl=en&safe={}",
            util::urlencode(&params.q),
            if safe { "active" } else { "off" }
        ),
        "Youtube",
    )
    .await
    {
        results = google_results(&Html::parse_document(&html))?;
    }

    if results.is_empty() {
        results = duckduckgo_results(&state, &params.q, safe)
            .await
            .unwrap_or_default();
        source = "duckduckgo";
    }

    if results.is_empty() {
        return Err(ApiError::not_found(format!(
            "no search results for {}",
            params.q
        )));
    }

    Ok(Json(json!({
        "source": source,
        "query": params.q,
        "results": results,
    })))
}

fn extract_vqd(html: &str) -> Option<String> {
    for marker in ["vqd=\"", "vqd='", "\"vqd\":\""] {
        if let Some(start) = html.find(marker) {
            let rest = &html[start + marker.len()..];
            let end = rest.find(['"', '\'']).unwrap_or(rest.len());
            return Some(rest[..end].to_string());
        }
    }

    None
}

async fn images(State(state): State<AppState>, Query(params): Query<SearchParams>) -> ApiResult {
    // Google's image tab is JS-rendered; DuckDuckGo's JSON endpoint is the
    // keyless source that actually works, so it backs this endpoint.
    let html = util::get_text_cookies(
        &state,
        &format!(
            "https://duckduckgo.com/?q={}&iax=images&ia=images",
            util::urlencode(&params.q)
        ),
        "Youtube",
    )
    .await?;
    let vqd = extract_vqd(&html)
        .ok_or_else(|| ApiError::upstream("could not get a DuckDuckGo vqd token"))?;

    let response = state
        .client
        .get("https://duckduckgo.com/i.js")
        .query(&[
            ("l", "us-en"),
            ("o", "json"),
            ("q", params.q.as_str()),
            ("vqd", vqd.as_str()),
        ])
        .header("Referer", "https://duckduckgo.com/")
        .send()
        .await?;
    let status = response.status();

    if !status.is_success() {
        return Err(ApiError::upstream(format!(
            "duckduckgo images returned {status}"
        )));
    }

    let data: Value = response.json().await?;
    let results: Vec<Value> = data
        .get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|result| {
            json!({
                "title": result.get("title"),
                "image": result.get("image"),
                "thumbnail": result.get("thumbnail"),
                "url": result.get("url"),
                "width": result.get("width"),
                "height": result.get("height"),
            })
        })
        .collect();

    Ok(Json(json!({
        "source": "duckduckgo",
        "query": params.q,
        "results": results,
    })))
}
