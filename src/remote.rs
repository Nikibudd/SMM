//! Mods from a URL, and their updates.
//!
//! A pasted URL is either a mod's zip (installed once) or a feed: a small
//! JSON file at a fixed address that names the mod's current version and
//! where its zip is:
//!
//! ```json
//! { "id": "realistic-engines", "name": "Realistic Engines", "version": "0.4.2",
//!   "url": "https://example.pages.dev/realistic-engines-0.4.2-smm.zip",
//!   "notes": "What's new" }
//! ```
//!
//! A mod installed from a feed remembers it in `mods\<id>\source.json`; SMM
//! checks it for a newer version and offers the update.
//!
//! Downloads run in-process (ureq), HTTPS only and size-capped.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Largest feed file accepted.
const MAX_FEED: u64 = 256 * 1024;
/// Largest mod zip accepted.
const MAX_ZIP: u64 = 1024 * 1024 * 1024;
const SOURCE_FILE: &str = "source.json";

/// A mod's update feed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Feed {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub version: String,
    /// Where the zip for `version` is.
    pub url: String,
    #[serde(default)]
    pub notes: String,
}

/// Where an installed mod came from (`mods\<id>\source.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    /// The feed URL it was installed from.
    pub feed: String,
}

/// A downloaded mod zip, waiting to be imported.
#[derive(Debug)]
pub struct Download {
    pub zip: PathBuf,
    /// The feed it came from (URL and contents), if the URL was a feed.
    pub feed: Option<(String, Feed)>,
}

pub fn load_source(mod_dir: &Path) -> Option<Source> {
    let text = std::fs::read_to_string(mod_dir.join(SOURCE_FILE)).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

pub fn save_source(mod_dir: &Path, source: &Source) -> Result<()> {
    let path = mod_dir.join(SOURCE_FILE);
    std::fs::write(&path, serde_json::to_string_pretty(source)?).with_context(|| format!("Couldn't write {}", path.display()))
}

/// Reads a feed file and checks it makes sense.
pub fn parse_feed(bytes: &[u8]) -> Result<Feed> {
    let text = std::str::from_utf8(bytes).context("The feed isn't text")?;
    let feed: Feed = serde_json::from_str(text.trim_start_matches('\u{feff}')).context("Not a mod feed (expected JSON with id, version and url)")?;
    if feed.id.is_empty() || feed.id.contains(['/', '\\']) || feed.id.starts_with('.') {
        bail!("The feed has an invalid mod id {:?}", feed.id);
    }
    if feed.version.trim().is_empty() {
        bail!("The feed has no version");
    }
    check_url(&feed.url).context("The feed's zip URL")?;
    Ok(feed)
}

/// Only HTTPS: a mod can carry code, so it mustn't be swappable on the way.
pub fn check_url(url: &str) -> Result<()> {
    let url = url.trim();
    if !url.to_ascii_lowercase().starts_with("https://") || url.len() <= "https://".len() {
        bail!("Only https:// links are supported ({url:?})");
    }
    Ok(())
}

/// Whether version `available` is newer than `installed`: dotted parts are
/// compared as numbers where both are numbers ("0.10.0" > "0.9.3"), else as
/// text; a leading "v" is ignored. Unequal but not comparable counts as newer.
pub fn newer(available: &str, installed: &str) -> bool {
    let norm = |v: &str| v.trim().trim_start_matches(['v', 'V']).to_owned();
    let (a, b) = (norm(available), norm(installed));
    if a == b {
        return false;
    }
    let (pa, pb): (Vec<&str>, Vec<&str>) = (a.split(['.', '-', '+']).collect(), b.split(['.', '-', '+']).collect());
    for i in 0..pa.len().max(pb.len()) {
        let (x, y) = (pa.get(i).copied().unwrap_or("0"), pb.get(i).copied().unwrap_or("0"));
        let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            _ => x.cmp(y),
        };
        if ord != std::cmp::Ordering::Equal {
            return ord == std::cmp::Ordering::Greater;
        }
    }
    true
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .user_agent(concat!("SMM/", env!("CARGO_PKG_VERSION"), " (Scrap Mechanic Mod Manager)"))
        .build()
}

/// GETs a URL into memory, at most `max` bytes.
fn get(url: &str, max: u64) -> Result<Vec<u8>> {
    check_url(url)?;
    let resp = agent().get(url.trim()).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => anyhow::anyhow!("The server answered {code} for {url}"),
        e => anyhow::anyhow!("Couldn't download {url}: {e}"),
    })?;
    let mut bytes = Vec::new();
    resp.into_reader().take(max + 1).read_to_end(&mut bytes).with_context(|| format!("Download of {url} broke off"))?;
    if bytes.len() as u64 > max {
        bail!("{url} is bigger than {} MB", max / (1024 * 1024));
    }
    Ok(bytes)
}

/// Fetches and checks a feed.
pub fn fetch_feed(url: &str) -> Result<Feed> {
    parse_feed(&get(url, MAX_FEED)?).with_context(|| format!("Reading {url}"))
}

fn is_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

/// Downloads what a pasted URL points to: a feed (then its zip) or a zip.
/// The zip lands in the temp folder; the caller imports and deletes it.
pub fn download(url: &str) -> Result<Download> {
    let url = url.trim();
    let first = get(url, MAX_ZIP)?;
    let (bytes, feed) = if is_zip(&first) {
        (first, None)
    } else {
        if first.len() as u64 > MAX_FEED {
            bail!("{url} is neither a mod zip nor a mod feed");
        }
        let feed = parse_feed(&first).with_context(|| format!("{url} is neither a mod zip nor a mod feed"))?;
        let zip = get(&feed.url, MAX_ZIP)?;
        if !is_zip(&zip) {
            bail!("The feed's download ({}) isn't a zip", feed.url);
        }
        (zip, Some((url.to_owned(), feed)))
    };
    let path = temp_zip_path();
    std::fs::write(&path, &bytes).with_context(|| format!("Couldn't save the download to {}", path.display()))?;
    Ok(Download { zip: path, feed })
}

fn temp_zip_path() -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    std::env::temp_dir().join(format!("smm-download-{}-{nanos}.zip", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(newer("0.4.2", "0.4.1"));
        assert!(newer("0.10.0", "0.9.3"));
        assert!(newer("v1.0", "0.9"));
        assert!(newer("1.0.1", "1.0"));
        assert!(!newer("0.4.1", "0.4.1"));
        assert!(!newer("v0.4.1", "0.4.1"));
        assert!(!newer("0.4.0", "0.4.1"));
        assert!(!newer("1.0", "1.0.1"));
    }

    #[test]
    fn parses_a_feed() {
        let f = parse_feed(
            b"\xef\xbb\xbf{\"id\":\"realistic-engines\",\"name\":\"Realistic Engines\",\"version\":\"0.4.2\",\"url\":\"https://x.pages.dev/a.zip\",\"notes\":\"n\"}",
        )
        .unwrap();
        assert_eq!(f.id, "realistic-engines");
        assert_eq!(f.version, "0.4.2");
    }

    #[test]
    fn rejects_bad_feeds() {
        assert!(parse_feed(b"<html>").is_err());
        assert!(parse_feed(br#"{"id":"a","version":"1","url":"http://x/a.zip"}"#).is_err());
        assert!(parse_feed(br#"{"id":"../a","version":"1","url":"https://x/a.zip"}"#).is_err());
        assert!(parse_feed(br#"{"id":"a","version":" ","url":"https://x/a.zip"}"#).is_err());
    }

    #[test]
    fn only_https() {
        assert!(check_url("https://example.com/smm.json").is_ok());
        assert!(check_url("  HTTPS://example.com/a.zip ").is_ok());
        assert!(check_url("http://example.com/a.zip").is_err());
        assert!(check_url("file:///C:/a.zip").is_err());
        assert!(check_url("https://").is_err());
    }

    #[test]
    fn source_round_trip() {
        let dir = crate::testdir::TestDir::new("remote-source");
        let m = dir.path("mod");
        std::fs::create_dir_all(&m).unwrap();
        assert_eq!(load_source(&m), None);
        let s = Source { feed: "https://x.pages.dev/smm.json".into() };
        save_source(&m, &s).unwrap();
        assert_eq!(load_source(&m), Some(s));
    }
}
