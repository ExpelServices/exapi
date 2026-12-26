# expel-scraper

Rust scraping API for the expel bot. Every scraper is keyless: it talks to the
public endpoints the platforms serve to browsers.

## Run

```bash
cargo run            # listens on 0.0.0.0:8080
PORT=9000 cargo run  # custom port
```

Environment:

| variable | meaning |
|---|---|
| `PORT` | listen port (default `8080`) |
| `PROXY_URL` | optional outbound proxy, e.g. `http://host:port` |
| `COOKIES_DIR` | cookie export folder (default `cookies/`) |
| `RUST_LOG` | log filter (default `expel_scraper=info`) |

## Deploy (Vercel)

The API runs on Vercel as a container. Build and run it locally with:

```bash
docker build -t expel-scraper .
docker run -p 8080:80 -e PORT=80 expel-scraper
```

On Vercel, keep the project's Framework Preset set to Container so the
root `Dockerfile` is used. The native Rust runtime cannot build this crate
because `btls-sys` needs CMake and `libclang` to compile BoringSSL.

## Cookies

Some platforms block anonymous requests. The loader reads Netscape cookie
exports laid out like the bore (kayo) bot's folder:

```
cookies/
  Youtube/*.txt
  TikTok/*.txt
```

One account is picked (rotating) per request. To reuse bore's exports without
copying them:

```bash
COOKIES_DIR=/home/voby/bots/bore/cookies cargo run
```

Files in `cookies/` are git-ignored. Missing folders simply mean
unauthenticated scraping.

On Vercel (and other read-only hosts) there is no `cookies/` folder to mount.
Pass the full Netscape export text as environment variables instead —
`COOKIES_YOUTUBE` and `COOKIES_TIKTOK`, with extra accounts as
`COOKIES_YOUTUBE_1`, `COOKIES_YOUTUBE_2`, … They are written to
`$COOKIES_DIR` (or `/tmp/cookies`) when the server starts:

```bash
vercel env add COOKIES_YOUTUBE production   # paste the Netscape export
vercel env add COOKIES_TIKTOK production
```

## Endpoints

All endpoints return JSON; errors are `{"error": "..."}` with a proper status.

### YouTube
| route | description |
|---|---|
| `GET /youtube/resolve?query=@mkbhd` | channel id/handle/name from a handle, URL or id |
| `GET /youtube/channel?query=@mkbhd` | name, avatar, description, subscribers, handle |
| `GET /youtube/feed?query=UC...` | latest videos from the channel RSS feed |
| `GET /youtube/video?id=dQw4w9WgXcQ` | oEmbed title/author + thumbnail |


### Kick
| route | description |
|---|---|
| `GET /kick/channel/{slug}` | profile, followers, socials, live stream |

### TikTok
| route | description |
|---|---|
| `GET /tiktok/user/{username}` | profile + stats |


### Twitch
| route | description |
|---|---|
| `GET /twitch/user/{login}` | profile, followers, live stream |
| `GET /twitch/stream/{login}` | live stream only |

### Last.fm
| route | description |
|---|---|
| `GET /lastfm/user/{username}` | now playing + recent scrobbles (scraped, the API is paid) |

### Google
| route | description |
|---|---|
| `GET /google/search?q=...&safe=true` | web results (Google, falls back to DuckDuckGo) |
| `GET /google/images?q=...` | image results (DuckDuckGo-backed, Google's image tab is JS-only) |

## Notes

The HTTP client is `wreq` (a reqwest-compatible fork, renamed to `reqwest` in
`Cargo.toml`) configured with `wreq_util::Emulation::Chrome149`, so TLS/HTTP2
fingerprints match a real Chrome. That is what gets past Kick's and Google's
bot checks.

As of the last test run from this host: YouTube, Kick, Twitch, TikTok lookups
and Google search/images work directly; Last.fm needs `PROXY_URL` with a
residential IP (datacenter ranges are blocked).

Scraping is inherently fragile: markup changes break parsers, and platforms
rate-limit or block datacenter IPs. Set `PROXY_URL` when that happens.
