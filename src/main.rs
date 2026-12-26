mod cache;
mod cookies;
mod error;
mod routes;
mod state;
mod text;
mod util;

use axum::{routing::get, Json, Router};
use serde_json::json;
use state::AppState;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive("expel_scraper=info".parse()?),
        )
        .init();

    if let Err(error) = cookies::materialize_env() {
        tracing::warn!("could not write env cookies: {error}");
    }

    let state = AppState::new()?;

    let app = Router::new()
        .route(
            "/",
            get(|| async { Json(json!({ "name": "expel-scraper", "ok": true })) }),
        )
        .route("/health", get(|| async { Json(json!({ "ok": true })) }))
        .nest("/youtube", routes::youtube::router())
        .nest("/kick", routes::kick::router())
        .nest("/tiktok", routes::tiktok::router())
        .nest("/twitch", routes::twitch::router())
        .nest("/lastfm", routes::lastfm::router())
        .nest("/google", routes::google::router())
        .nest("/spotify", routes::spotify::router())
        .nest("/soundcloud", routes::soundcloud::router())
        .nest("/images", routes::images::router())
        .with_state(state);

    let port = std::env::var("PORT").unwrap_or_else(|_| "8080".to_string());
    let address = format!("0.0.0.0:{port}");
    let listener = tokio::net::TcpListener::bind(&address).await?;

    tracing::info!("listening on {address}");
    axum::serve(listener, app).await?;

    Ok(())
}
