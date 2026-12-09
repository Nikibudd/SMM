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
//! Downloads run in-process (WinHTTP, `http`), HTTPS only and size-capped.

use crate::dirs::Dirs;
use crate::library::Imported;
use crate::mods::Mod;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Largest feed file accepted.
const MAX_FEED: u64 = 256 * 1024;
/// Largest mod zip accepted.
const MAX_ZIP: u64 = 1024 * 1024 * 1024;
pub(crate) const SOURCE_FILE: &str = "source.json";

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
#[derive(Debug, Clone)]
pub struct Download {
    pub zip: PathBuf,
    /// The feed it came from (URL and contents), if the URL was a feed.
    pub feed: Option<(String, Feed)>,
}

impl Download {
    /// Deletes the downloaded zip (after installing it, or when cancelled).
    pub fn discard(&self) {
        let _ = std::fs::remove_file(&self.zip);
    }
}

/// Reads the mod in a download and checks it's the one its feed names.
pub fn peek(d: &Download) -> Result<Mod> {
    let m = crate::library::peek(&d.zip)?;
    if let Some((url, feed)) = &d.feed {
        if feed.id != m.id() {
            bail!("{url} names the mod {:?}, but its zip contains {:?}", feed.id, m.id());
        }
    }
    Ok(m)
}

/// Installs a download (replacing a mod with the same id only if `replace`)
/// and remembers its feed, so its updates are found. Deletes the zip.
pub fn install(dirs: &Dirs, d: &Download, replace: bool) -> Result<Imported> {
    let result = (|| {
        peek(d)?;
        let got = crate::library::import(dirs, &d.zip, replace)?;
        if let Some((url, _)) = &d.feed {
            save_source(&dirs.mods().join(&got.id), &Source { feed: url.clone() })?;
        }
        Ok(got)
    })();
    d.discard();
    result
}

/// The feed an installed mod came from, if any.
pub fn feed_of(m: &Mod) -> Option<String> {
    load_source(&m.dir).map(|s| s.feed)
}

/// Checks an installed mod's feed: `Some(feed)` if it names a newer version.
pub fn check(m: &Mod) -> Result<Option<Feed>> {
    let Some(url) = feed_of(m) else { return Ok(None) };
    let feed = fetch_feed(&url)?;
    if feed.id != m.id() {
        bail!("{url} is now the feed of {:?}, not {:?}", feed.id, m.id());
    }
    Ok(newer(&feed.version, &m.manifest.version).then_some(feed))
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

/// Whether version `available` is newer than `installed`, like semver but
/// lenient (#49): a leading "v" and build metadata ("+...") are ignored; the
/// dotted core is compared part by part, as numbers where both are numbers
/// ("0.10.0" > "0.9.3"), else as text, missing parts counting as 0 ("1.0" =
/// "1.0.0"). On an equal core a release is newer than its pre-release
/// ("0.2.0" > "0.2.0-beta"), and pre-releases compare part by part: numbers
/// as numbers and below words, more parts newer when the rest is equal
/// ("beta.2" > "beta.1" > "beta" > "alpha").
pub fn newer(available: &str, installed: &str) -> bool {
    use std::cmp::Ordering;
    fn split(v: &str) -> (Vec<&str>, Option<Vec<&str>>) {
        let v = v.trim().trim_start_matches(['v', 'V']);
        let v = v.split('+').next().unwrap_or("");
        let (core, pre) = match v.split_once('-') {
            Some((core, pre)) => (core, Some(pre.split('.').collect())),
            None => (v, None),
        };
        (core.split('.').collect(), pre)
    }
    fn part(x: &str, y: &str) -> Ordering {
        match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            _ => x.cmp(y),
        }
    }
    let ((ca, pa), (cb, pb)) = (split(available), split(installed));
    for i in 0..ca.len().max(cb.len()) {
        let ord = part(ca.get(i).copied().unwrap_or("0"), cb.get(i).copied().unwrap_or("0"));
        if ord != Ordering::Equal {
            return ord == Ordering::Greater;
        }
    }
    match (pa, pb) {
        (None, None) => false,
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (Some(pa), Some(pb)) => {
            for (x, y) in pa.iter().zip(&pb) {
                let ord = part(x, y);
                if ord != Ordering::Equal {
                    return ord == Ordering::Greater;
                }
            }
            pa.len() > pb.len()
        }
    }
}

/// GETs a URL into memory, at most `max` bytes (WinHTTP, see `http`).
fn get(url: &str, max: u64) -> Result<Vec<u8>> {
    check_url(url)?;
    let url = url.trim();
    let mut bytes = Vec::new();
    crate::http::get(url, |chunk| {
        bytes.extend_from_slice(chunk);
        if bytes.len() as u64 > max {
            bail!("{url} is bigger than {} MB", max / (1024 * 1024));
        }
        Ok(())
    })
    .with_context(|| format!("Couldn't download {url}"))?;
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
        // Pre-releases and build metadata (#49).
        assert!(!newer("1.0", "1.0.0"));
        assert!(!newer("1.0.0", "1.0"));
        assert!(newer("0.2.0", "0.2.0-beta"));
        assert!(!newer("0.2.0-beta", "0.2.0"));
        assert!(newer("0.2.1-beta", "0.2.0"));
        assert!(newer("0.2.0-beta.2", "0.2.0-beta.1"));
        assert!(newer("0.2.0-beta.10", "0.2.0-beta.9"));
        assert!(newer("0.2.0-beta.1", "0.2.0-beta"));
        assert!(newer("0.2.0-beta", "0.2.0-alpha"));
        assert!(newer("0.2.0-beta", "0.2.0-1"));
        assert!(!newer("0.2.0-beta", "0.2.0-beta"));
        assert!(!newer("0.2.0+abc", "0.2.0+def"));
        assert!(newer("v0.3.0", "0.3.0-rc.1"));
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

    fn zip_with(path: &Path, id: &str, version: &str) {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        zip.start_file("mod.json", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(format!(r#"{{"id":"{id}","name":"N","version":"{version}"}}"#).as_bytes()).unwrap();
        zip.start_file("files/Data/a.lua", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"a").unwrap();
        zip.finish().unwrap();
    }

    fn feed(id: &str, version: &str) -> Feed {
        Feed { id: id.into(), name: "N".into(), version: version.into(), url: "https://x/m.zip".into(), notes: String::new() }
    }

    #[test]
    fn installs_a_download_and_remembers_its_feed() {
        let t = crate::testdir::TestDir::new("remote-install");
        let dirs = Dirs { root: t.path("smm") };
        let zip = t.path("m.zip");
        zip_with(&zip, "m", "1.0");
        let d = Download { zip: zip.clone(), feed: Some(("https://x/smm.json".into(), feed("m", "1.0"))) };
        let got = install(&dirs, &d, false).unwrap();
        assert_eq!(got.id, "m");
        assert!(!zip.exists(), "the downloaded zip is deleted");
        let m = Mod::load(&dirs.mods().join("m")).unwrap();
        assert_eq!(feed_of(&m).as_deref(), Some("https://x/smm.json"));

        // An update replaces it and keeps the feed.
        zip_with(&zip, "m", "1.1");
        let d = Download { zip: zip.clone(), feed: Some(("https://x/smm.json".into(), feed("m", "1.1"))) };
        install(&dirs, &d, true).unwrap();
        let m = Mod::load(&dirs.mods().join("m")).unwrap();
        assert_eq!(m.manifest.version, "1.1");
        assert_eq!(feed_of(&m).as_deref(), Some("https://x/smm.json"));

        // A plain zip URL: installed, no feed.
        zip_with(&zip, "plain", "1");
        install(&dirs, &Download { zip: zip.clone(), feed: None }, false).unwrap();
        assert_eq!(feed_of(&Mod::load(&dirs.mods().join("plain")).unwrap()), None);
    }

    #[test]
    fn refuses_a_zip_that_isnt_the_feeds_mod() {
        let t = crate::testdir::TestDir::new("remote-mismatch");
        let dirs = Dirs { root: t.path("smm") };
        let zip = t.path("m.zip");
        zip_with(&zip, "other", "1.0");
        let d = Download { zip: zip.clone(), feed: Some(("https://x/smm.json".into(), feed("m", "1.0"))) };
        assert!(install(&dirs, &d, false).unwrap_err().to_string().contains("contains \"other\""));
        assert!(!dirs.mods().join("other").exists());
        assert!(!zip.exists());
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
