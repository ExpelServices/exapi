use std::time::Duration;

#[derive(Clone)]
pub struct AppState {
    pub client: reqwest::Client,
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
        })
    }
}
