//! Netscape cookie jars, one folder per platform: `cookies/<Platform>/*.txt`.
//!
//! The format matches the exports used by the bore (kayo) bot: seven
//! tab-separated fields, `#HttpOnly_` prefixes and metadata lines in front.
//! A missing folder just means unauthenticated scraping.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const COOKIES_DIR: &str = "cookies";

/// Cookie domains each platform's jars must contain to be usable.
const DOMAINS: &[(&str, &[&str])] = &[
    ("Youtube", &["youtube.com", "google.com"]),
    ("YouTube", &["youtube.com", "google.com"]),
    ("TikTok", &["tiktok.com"]),
];

/// Vercel (and other read-only hosts) can't ship the `cookies/` folder, so
/// exports are passed in environment variables and written to a writable
/// directory once at startup.
const ENV_PLATFORMS: &[(&str, &str)] = &[("Youtube", "COOKIES_YOUTUBE"), ("TikTok", "COOKIES_TIKTOK")];

fn root() -> PathBuf {
    if let Ok(dir) = std::env::var("COOKIES_DIR") {
        return PathBuf::from(dir);
    }

    let local = PathBuf::from(COOKIES_DIR);

    if local.is_dir() {
        local
    } else {
        PathBuf::from("/tmp/cookies")
    }
}

pub fn materialize_env() -> std::io::Result<()> {
    for (folder, prefix) in ENV_PLATFORMS {
        let mut exports: Vec<(String, String)> = std::env::vars()
            .filter(|(name, _)| {
                name == prefix
                    || name
                        .strip_prefix(prefix)
                        .and_then(|rest| rest.strip_prefix('_'))
                        .is_some_and(|tail| {
                            !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit())
                        })
            })
            .collect();

        if exports.is_empty() {
            continue;
        }

        exports.sort();
        let dir = root().join(folder);
        fs::create_dir_all(&dir)?;

        for (name, contents) in exports {
            fs::write(dir.join(format!("{name}.txt")), contents.trim_start_matches('\u{feff}'))?;
        }
    }

    Ok(())
}

fn domains(platform: &str) -> Option<&'static [&'static str]> {
    DOMAINS
        .iter()
        .find(|(name, _)| *name == platform)
        .map(|(_, domains)| *domains)
}

fn matches_domain(domain: &str, allowed: &[&str]) -> bool {
    let domain = domain.trim_start_matches('.');

    allowed
        .iter()
        .any(|allowed| domain == *allowed || domain.ends_with(&format!(".{allowed}")))
}

fn collect(path: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();

        if path.is_dir() {
            collect(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "txt") {
            files.push(path);
        }
    }
}

pub fn netscape_lines(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };

    let mut lines = Vec::new();

    for raw in text.lines() {
        let line = raw.strip_prefix("#HttpOnly_").unwrap_or(raw);

        if line.trim_start().starts_with('#') {
            continue;
        }

        let fields: Vec<&str> = line.split('\t').collect();

        if fields.len() == 7 {
            lines.push(fields.join("\t"));
        }
    }

    lines
}

/// Exports that actually hold cookies for this platform (a folder can mix
/// exports from several sites).
pub fn platform_files(platform: &str) -> Vec<PathBuf> {
    let folder = root().join(platform);

    if !folder.is_dir() {
        return Vec::new();
    }

    let mut files = Vec::new();
    collect(&folder, &mut files);
    files.sort();

    let Some(allowed) = domains(platform) else {
        return files;
    };

    files.retain(|file| {
        netscape_lines(file).iter().any(|line| {
            line.split('\t')
                .next()
                .is_some_and(|domain| matches_domain(domain, allowed))
        })
    });

    files
}

fn rotate(length: usize) -> usize {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos() as usize)
        .unwrap_or(0)
        % length
}

/// `Cookie` header value from one account of this platform: only cookies for
/// the platform's domains, unexpired, one value per name.
pub fn cookie_header(platform: &str) -> Option<String> {
    let files = platform_files(platform);

    if files.is_empty() {
        return None;
    }

    let allowed = domains(platform);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);

    let mut cookies: Vec<(String, String)> = Vec::new();

    for line in netscape_lines(&files[rotate(files.len())]) {
        let fields: Vec<&str> = line.split('\t').collect();

        if fields.len() != 7 {
            continue;
        }

        if let Some(allowed) = allowed {
            if !matches_domain(fields[0], allowed) {
                continue;
            }
        }

        let expiry: u64 = fields[4].parse().unwrap_or(0);
        if expiry != 0 && expiry < now {
            continue;
        }

        let (name, value) = (fields[5].to_string(), fields[6].to_string());

        if let Some(existing) = cookies.iter_mut().find(|(key, _)| *key == name) {
            existing.1 = value;
        } else {
            cookies.push((name, value));
        }
    }

    if cookies.is_empty() {
        return None;
    }

    Some(
        cookies
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; "),
    )
}
