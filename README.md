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
| `SPOTIFY_CLIENT_ID` / `SPOTIFY_CLIENT_SECRET` | optional Spotify Web API credentials; required for `/spotify/search` and `query` lookups |
| `SPOTIFY_MARKET` | optional Spotify market code (e.g. `US`) |
| `SOUNDCLOUD_CLIENT_ID` | optional SoundCloud web client id override (scraped from soundcloud.com when unset) |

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

### Spotify
Lookups return `{"ok": true, "platform": "spotify", "type": "...", "data": {...}}`.
With `SPOTIFY_CLIENT_ID` + `SPOTIFY_CLIENT_SECRET` set, requests use the official
Web API (client credentials). Without them, `track`/`album`/`artist`/`playlist`
fall back to the public embed pages; search then responds `503`.

| route | parameters |
|---|---|
| `GET /spotify/search` | `q` (required), `type` = `track` (default), `album`, `artist`, `playlist`, `limit` (default 10, max 50), `offset` (default 0) |
| `GET /spotify/track` | exactly one of `query`, `id` (22-char id), `url` |
| `GET /spotify/album` | exactly one of `query`, `id`, `url` |
| `GET /spotify/artist` | exactly one of `query`, `id`, `url` |
| `GET /spotify/playlist` | exactly one of `query`, `id`, `url` |

Examples:

```bash
curl 'http://localhost:8080/spotify/search?q=never+gonna+give+you+up&type=track&limit=10&offset=0'
curl 'http://localhost:8080/spotify/track?id=4uLU6hMCjMI75M1A2tKUQC'
curl 'http://localhost:8080/spotify/track?url=https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC'
```

Search response (`data` is the item list, `total` is the upstream total):

```json
{
  "ok": true,
  "platform": "spotify",
  "type": "track",
  "query": "never gonna give you up",
  "limit": 10,
  "offset": 0,
  "total": 1,
  "data": [
    {
      "id": "4uLU6hMCjMI75M1A2tKUQC",
      "title": "Never Gonna Give You Up",
      "artists": [{ "id": "0gxyHStUsqpMadRV0Di1Qt", "name": "Rick Astley", "url": "https://open.spotify.com/artist/0gxyHStUsqpMadRV0Di1Qt" }],
      "album": { "id": "6dVIqQ8qmQ5GBnJ9shOYGE", "name": "Whenever You Need Somebody", "release_date": "1987-11-12", "url": "https://open.spotify.com/album/6dVIqQ8qmQ5GBnJ9shOYGE" },
      "artwork": "https://i.scdn.co/image/...",
      "duration_ms": 213560,
      "explicit": false,
      "preview_url": "https://p.scdn.co/mp3-preview/...",
      "popularity": 78,
      "url": "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC"
    }
  ]
}
```

Lookup example:

```json
{
  "ok": true,
  "platform": "spotify",
  "type": "track",
  "data": {
    "id": "4uLU6hMCjMI75M1A2tKUQC",
    "title": "Never Gonna Give You Up",
    "artists": [{ "name": "Rick Astley" }],
    "album": null,
    "artwork": "https://image-cdn-ak.spotifycdn.com/image/...",
    "duration_ms": 213560,
    "explicit": false,
    "preview_url": "https://p.scdn.co/mp3-preview/...",
    "url": "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC"
  }
}
```

(`album` is populated from the Web API and `null` in the keyless embed
fallback, which does not expose album metadata.)

Errors: `400` missing/invalid/conflicting parameters or bad id/url, `404`
resource not found, `429` Spotify rate limit, `502` upstream failure,
`504` upstream timeout, `503` search without credentials.

### SoundCloud
Lookups return `{"ok": true, "platform": "soundcloud", "type": "...", "data": {...}}`.
Requests use SoundCloud's public web API with the site's public client id.

| route | parameters |
|---|---|
| `GET /soundcloud/search` | `q` (required), `type` = `track` (default), `user`, `playlist`, `limit` (default 10, max 50), `offset` (default 0) |
| `GET /soundcloud/track` | exactly one of `query`, `id`, `url` |
| `GET /soundcloud/user` | exactly one of `query`, `id`, `url` |
| `GET /soundcloud/playlist` | exactly one of `query`, `id`, `url` |
| `GET /soundcloud/stream` | exactly one of `id`, `url` |

Examples:

```bash
curl 'http://localhost:8080/soundcloud/search?q=lofi&type=track&limit=10&offset=0'
curl 'http://localhost:8080/soundcloud/track?id=293'
curl 'http://localhost:8080/soundcloud/track?url=https://soundcloud.com/forss/flickermood'
curl 'http://localhost:8080/soundcloud/stream?id=293'
```

Track lookup response:

```json
{
  "ok": true,
  "platform": "soundcloud",
  "type": "track",
  "data": {
    "id": 293,
    "title": "Flickermood",
    "url": "https://soundcloud.com/forss/flickermood",
    "artwork": "https://i1.sndcdn.com/artworks-...-large.jpg",
    "duration_ms": 213886,
    "genre": "Electronic",
    "description": "...",
    "user": { "id": 1, "username": "Forss", "url": "https://soundcloud.com/forss", "avatar": "...", "verified": false },
    "playback_count": 12345,
    "likes_count": 678,
    "comment_count": 0,
    "reposts_count": 0,
    "created_at": "2007-09-22T14:45:46Z",
    "streamable": true,
    "access": "playable"
  }
}
```

Stream response (the playback URL is the same short-lived, signed URL the
SoundCloud web player receives; no download or protection bypass):

```json
{
  "ok": true,
  "platform": "soundcloud",
  "type": "stream",
  "data": {
    "id": 2444399448,
    "title": "Example track",
    "url": "https://soundcloud.com/...",
    "available": true,
    "streamable": true,
    "access": "playable",
    "transcodings": [
      { "url": "https://api-v2.soundcloud.com/media/...", "preset": "aac_96k", "quality": "lq", "protocol": "hls", "mime_type": "audio/mp4", "snipped": false, "duration_ms": 268863 }
    ],
    "stream_url": "https://playback.media-streaming.soundcloud.cloud/....m3u8?expires=...",
    "expires_at": 1798311344,
    "message": null
  }
}
```

When a track cannot be streamed the endpoint still returns `200` with
`available: false`, `stream_url: null` and an explanatory `message`.

Errors: `400` missing/invalid/conflicting parameters or bad id/url, `404`
resource not found, `429` SoundCloud rate limit, `502` upstream failure,
`504` upstream timeout.

### Images
| route | description |
|---|---|
| `POST /images/quote` | Discord-style quote image from JSON, returns PNG |
| `POST /images/caption` | adds a white caption bar to an uploaded image (PNG or animated GIF) |

#### `POST /images/quote`
JSON body:

| field | required | description |
|---|---|---|
| `avatar_url` | yes | http(s) URL of the avatar image |
| `content` | yes | quote text (max 2000 chars) |
| `display_name` | yes | name shown under the quote |
| `username` | yes | handle shown as `@username` |
| `font` | no | bundled font filename, default `M PLUS Rounded 1c (mplus).ttf` |
| `color` | no | `black` (default) or `white` |
| `contrast`, `flip`, `new`, `blur`, `brightness`, `pixelate`, `solarize` | no | boolean render effects |
| `gif` | no | accepted for compatibility; quote output is always PNG |

```bash
curl -X POST http://localhost:8080/images/quote \
  -H 'Content-Type: application/json' \
  -d '{"avatar_url":"https://i.imgur.com/example.png","content":"never gonna give you up","display_name":"Rick","username":"rickastley","color":"black"}'
```

Response: `200` `image/png` raw bytes. Errors: `400` invalid JSON, missing or
too-long fields, unknown font, bad `avatar_url`, or an invalid image; `429`
avatar host rate limit; `502` avatar download failure; `504` avatar timeout;
`500` render/encode failure.

#### `POST /images/caption`
`multipart/form-data` fields:

| field | required | description |
|---|---|---|
| `image` | yes | image file (JPEG, PNG, GIF, ...; max 10 MB) |
| `caption` | no | caption text (max 2000 chars) |
| `togif` | no | accepted for compatibility; animated GIF input always returns GIF, still images return PNG |

```bash
curl -X POST http://localhost:8080/images/caption \
  -F 'image=@meme.png' -F 'caption=when the code compiles'
```

Response: `200` `image/png` for still images, `image/gif` for GIF input.
Errors: `400` missing image, invalid multipart or image, unsupported
dimensions, too-long caption; `500` render/encode failure.

Fonts are bundled into the binary from `assets/fonts/` (ported from the
`oyga-gaga` reference implementation). Emoji are rendered only when the
selected font contains the glyph; Discord custom emoji images are not fetched.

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
