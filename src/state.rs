use std::time::Duration;

use crate::cache::Cache;

#[derive(Clone, Debug)]
pub struct SpotifySettings {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub api_base: String,
    pub accounts_base: String,
    pub open_base: String,
    pub market: Option<String>,
}

impl SpotifySettings {
    fn from_env() -> Self {
        Self {
            client_id: env_opt("SPOTIFY_CLIENT_ID"),
            client_secret: env_opt("SPOTIFY_CLIENT_SECRET"),
            api_base: env_or("SPOTIFY_API_BASE", "https://api.spotify.com/v1"),
            accounts_base: env_or("SPOTIFY_ACCOUNTS_BASE", "https://accounts.spotify.com"),
            open_base: env_or("SPOTIFY_OPEN_BASE", "https://open.spotify.com"),
            market: env_opt("SPOTIFY_MARKET"),
        }
    }

    pub fn has_credentials(&self) -> bool {
        self.client_id.is_some() && self.client_secret.is_some()
    }
}

#[derive(Clone, Debug)]
pub struct SoundCloudSettings {
    pub client_id: Option<String>,
    pub api_base: String,
    pub web_base: String,
}

impl SoundCloudSettings {
    fn from_env() -> Self {
        Self {
            client_id: env_opt("SOUNDCLOUD_CLIENT_ID"),
            api_base: env_or("SOUNDCLOUD_API_BASE", "https://api-v2.soundcloud.com"),
            web_base: env_or("SOUNDCLOUD_WEB_BASE", "https://soundcloud.com"),
        }
    }
}

fn env_opt(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn env_or(name: &str, default: &str) -> String {
    env_opt(name)
        .unwrap_or_else(|| default.to_string())
        .trim_end_matches('/')
        .to_string()
}

#[derive(Clone)]
pub struct AppState {
    pub client: reqwest::Client,
    pub cache: Cache,
    pub spotify: SpotifySettings,
    pub soundcloud: SoundCloudSettings,
}

impl AppState {
    pub fn new() -> anyhow::Result<Self> {
        // `reqwest` is the wreq crate renamed in Cargo.toml; the Chrome
        // emulation makes the TLS/HTTP2 fingerprint match a real browser.
        let mut builder = reqwest::Client::builder()
            .emulation(wreq_util::Emulation::Chrome149)
            .timeout(Duration::from_secs(20));

        if let Ok(proxy) = std::env::var("PROXY_URL") {
            builder = builder.proxy(reqwest::Proxy::all(proxy)?);
        }

        Ok(Self {
            client: builder.build()?,
            cache: Cache::new(1024),
            spotify: SpotifySettings::from_env(),
            soundcloud: SoundCloudSettings::from_env(),
        })
    }
}
