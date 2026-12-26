use axum::http::StatusCode;
use scraper::{Html, Selector};
use serde_json::Value;

use crate::{error::ApiError, state::AppState};

pub async fn get_text(state: &AppState, url: &str) -> Result<String, ApiError> {
    send(state.client.get(url)).await
}

/// Same as [`get_text`] but attaches the platform's cookie jar when one exists.
pub async fn get_text_cookies(
    state: &AppState,
    url: &str,
    platform: &str,
) -> Result<String, ApiError> {
    let mut request = state.client.get(url);

    if let Some(cookie) = crate::cookies::cookie_header(platform) {
        request = request.header(reqwest::header::COOKIE, cookie);
    }

    send(request).await
}

async fn send(request: reqwest::RequestBuilder) -> Result<String, ApiError> {
    let response = request.send().await?;
    let status = response.status();

    if !status.is_success() {
        return Err(ApiError::upstream(format!(
            "{} returned {status}",
            response.uri()
        )));
    }

    Ok(response.text().await?)
}

pub async fn get_json(state: &AppState, url: &str) -> Result<Value, ApiError> {
    let text = get_text(state, url).await?;
    Ok(serde_json::from_str(&text)?)
}

/// Map an upstream HTTP status to the API's error codes: rate limits stay
/// `429`, missing resources become `404` and everything else is a `502`.
pub fn status_error(upstream: &str, status: StatusCode) -> ApiError {
    match status.as_u16() {
        404 => ApiError::not_found(format!("{upstream} returned 404")),
        429 => ApiError::too_many_requests(format!("{upstream} rate limit reached")),
        _ => ApiError::upstream(format!("{upstream} returned {status}")),
    }
}

/// Send a request and decode the JSON body, translating upstream failures
/// into the documented error codes.
pub async fn send_json(
    request: reqwest::RequestBuilder,
    upstream: &str,
) -> Result<Value, ApiError> {
    let response = request.send().await?;
    let status = response.status();

    if !status.is_success() {
        return Err(status_error(upstream, status));
    }

    Ok(response.json().await?)
}

/// The JSON embedded in an inline script such as `var ytInitialData = {...};</script>`.
pub fn json_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let start = text.find(marker)? + marker.len();
    let rest = &text[start..];
    let end = rest.find(";</script>")?;
    Some(rest[..end].trim())
}

/// Depth-first search for the first value stored under `key`.
pub fn find_key<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => {
            if let Some(found) = map.get(key) {
                return Some(found);
            }

            map.values().find_map(|value| find_key(value, key))
        }
        Value::Array(items) => items.iter().find_map(|item| find_key(item, key)),
        _ => None,
    }
}

pub fn meta(doc: &Html, property: &str) -> Option<String> {
    let selector = Selector::parse(&format!("meta[property=\"{property}\"]")).ok()?;
    doc.select(&selector)
        .next()?
        .value()
        .attr("content")
        .map(str::to_string)
}

pub fn urlencode(input: &str) -> String {
    let mut output = String::new();

    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                output.push(byte as char)
            }
            _ => output.push_str(&format!("%{byte:02X}")),
        }
    }

    output
}

pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&input[index + 1..index + 3], 16) {
                output.push(byte);
                index += 3;
                continue;
            }
        }

        output.push(bytes[index]);
        index += 1;
    }

    String::from_utf8_lossy(&output).into_owned()
}

pub fn url_param(href: &str, key: &str) -> Option<String> {
    let query = href.split_once('?')?.1;

    query.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        (name == key).then(|| percent_decode(value))
    })
}
