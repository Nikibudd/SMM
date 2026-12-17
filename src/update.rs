//! Update checks and in-app updates (#9), as in discord-clip.
//!
//! Every release publishes an update manifest (`latest.json`, made by
//! `.github/workflows/build.yml`) at a fixed URL. SMM polls it, and when it
//! names a newer version the user can update from the window:
//!
//! * Installed copy: download the installer, check its SHA-256, run it
//!   silently and quit. The installer replaces the exe; it does NOT start
//!   SMM again (#23: the game crashes when SMM was started by setup), the
//!   user opens it from the Start menu.
//! * Portable copy: download the new exe, check it, swap it in for the
//!   running one (Windows allows renaming a running exe) and restart.
//!
//! Network work happens on short-lived worker threads; the window is told
//! about changes through the callback given to [`init`] and reads [`status`].

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const MANIFEST_URL: &str = "https://github.com/Nikibudd/SMM/releases/latest/download/latest.json";
pub const RELEASES_URL: &str = "https://github.com/Nikibudd/SMM/releases";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

const FIRST_CHECK_AFTER: Duration = Duration::from_secs(3);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone, Debug, Deserialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

/// `latest.json`. Only the fields we use; unknown ones are ignored.
#[derive(Clone, Debug, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    pub version: String,
    #[serde(default)]
    pub notes_url: String,
    pub installer: Asset,
    pub portable: Asset,
}

#[derive(Clone, Debug, Default)]
pub enum State {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Manifest),
    Downloading {
        manifest: Manifest,
        done: u64,
        total: u64,
    },
    /// Downloaded and verified; the window hands over to it ([`apply`]).
    Ready {
        manifest: Manifest,
        file: PathBuf,
    },
    /// `manifest` is set when the check worked but the download failed.
    Failed {
        error: String,
        manifest: Option<Manifest>,
    },
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub state: State,
    pub last_checked: Option<SystemTime>,
}

static STATUS: Mutex<Status> = Mutex::new(Status { state: State::Idle, last_checked: None });
/// A check or download is running.
static BUSY: AtomicBool = AtomicBool::new(false);
/// Path of our exe, recorded at startup (before a portable update renames it).
static EXE: OnceLock<PathBuf> = OnceLock::new();
/// Wakes the window when the status changes.
static NOTIFY: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

pub fn status() -> Status {
    STATUS.lock().unwrap().clone()
}

fn changed() {
    if let Some(f) = NOTIFY.get() {
        f();
    }
}

fn set_state(state: State) {
    STATUS.lock().unwrap().state = state;
    changed();
}

/// Call once when the window opens: `notify` is called (from any thread)
/// whenever the status changes. Starts the automatic checks.
pub fn init(notify: impl Fn() + Send + Sync + 'static) {
    let exe = std::env::current_exe().unwrap_or_default();
    // Left behind by a portable update.
    let _ = std::fs::remove_file(old_exe_path(&exe));
    let _ = EXE.set(exe);
    let _ = NOTIFY.set(Box::new(notify));
    // Dev builds never replace themselves with a release (#58).
    if crate::dirs::RELEASE {
        spawn_auto_checker();
    }
}

pub fn exe_path() -> PathBuf {
    EXE.get().cloned().unwrap_or_else(|| std::env::current_exe().unwrap_or_default())
}

fn old_exe_path(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_owned();
    s.push(".old");
    PathBuf::from(s)
}

/// True if we're the copy the installer put in `%LOCALAPPDATA%\Programs\smm`
/// (else we're a portable exe).
pub fn is_installed() -> bool {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else { return false };
    let dir = PathBuf::from(local).join("Programs").join("smm");
    exe_path()
        .parent()
        .is_some_and(|p| p.as_os_str().to_string_lossy().eq_ignore_ascii_case(&dir.to_string_lossy()))
}

/// Compares versions; `false` if either doesn't parse.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (semver::Version::parse(candidate), semver::Version::parse(current)) {
        (Ok(a), Ok(b)) => a > b,
        _ => false,
    }
}

/// Remembers which version ran last (`<app dir>\last_version`). Returns the
/// previous version if this start is the first one after an update.
pub fn note_version(app_dir: &Path) -> Option<String> {
    let path = app_dir.join("last_version");
    let previous = std::fs::read_to_string(&path).ok().map(|s| s.trim().to_string());
    if previous.as_deref() != Some(CURRENT) {
        let _ = std::fs::create_dir_all(app_dir);
        let _ = std::fs::write(&path, CURRENT);
    }
    previous.filter(|p| is_newer(CURRENT, p))
}

/// Release notes of a version.
pub fn notes_url(version: &str) -> String {
    format!("{RELEASES_URL}/tag/v{version}")
}

// ---------------------------------------------------------------------------
// Checking
// ---------------------------------------------------------------------------

/// Checks shortly after startup, then every few hours, for as long as SMM runs.
fn spawn_auto_checker() {
    let _ = std::thread::Builder::new().name("update-checker".into()).spawn(|| {
        std::thread::sleep(FIRST_CHECK_AFTER);
        loop {
            run_check();
            std::thread::sleep(CHECK_EVERY);
        }
    });
}

/// "Check for updates".
pub fn check_now() {
    let _ = std::thread::Builder::new().name("update-check".into()).spawn(run_check);
}

fn run_check() {
    if !crate::dirs::RELEASE {
        STATUS.lock().unwrap().last_checked = Some(SystemTime::now());
        changed();
        return;
    }
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    // Don't interrupt an update that's already under way.
    if !matches!(status().state, State::Downloading { .. } | State::Ready { .. }) {
        set_state(State::Checking);
        let state = match fetch_manifest() {
            Ok(m) if is_newer(&m.version, CURRENT) => State::Available(m),
            Ok(_) => State::UpToDate,
            Err(e) => State::Failed { error: format!("{e:#}"), manifest: None },
        };
        let mut s = STATUS.lock().unwrap();
        s.state = state;
        s.last_checked = Some(SystemTime::now());
        drop(s);
        changed();
    }
    BUSY.store(false, Ordering::SeqCst);
}

fn fetch_manifest() -> Result<Manifest> {
    let mut body = Vec::new();
    crate::http::get(MANIFEST_URL, |chunk| {
        body.extend_from_slice(chunk);
        if body.len() > 256 * 1024 {
            bail!("update manifest is too large");
        }
        Ok(())
    })?;
    parse_manifest(&body)
}

fn parse_manifest(body: &[u8]) -> Result<Manifest> {
    let text = std::str::from_utf8(body).context("reading update manifest")?;
    let m: Manifest = serde_json::from_str(text.trim_start_matches('\u{feff}')).context("reading update manifest")?;
    if m.schema != 1 {
        bail!("this version can't read the update info; download the new version from {RELEASES_URL}");
    }
    Ok(m)
}

// ---------------------------------------------------------------------------
// Downloading and installing
// ---------------------------------------------------------------------------

/// "Update now": downloads the update for the version found by the last
/// check. When it's verified, the state becomes `Ready`.
pub fn start_download() {
    if !crate::dirs::RELEASE {
        return;
    }
    let manifest = match status().state {
        State::Available(m) | State::Failed { manifest: Some(m), .. } => m,
        _ => return,
    };
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new().name("update-download".into()).spawn(move || {
        let asset = if is_installed() { &manifest.installer } else { &manifest.portable };
        match download(&manifest, asset) {
            Ok(file) => set_state(State::Ready { manifest: manifest.clone(), file }),
            Err(e) => set_state(State::Failed { error: format!("{e:#}"), manifest: Some(manifest.clone()) }),
        }
        BUSY.store(false, Ordering::SeqCst);
    });
    if spawned.is_err() {
        BUSY.store(false, Ordering::SeqCst);
    }
}

fn download(manifest: &Manifest, asset: &Asset) -> Result<PathBuf> {
    // Only ever a plain file name from our own manifest, but be safe.
    if asset.name.contains(['/', '\\']) || !asset.name.ends_with(".exe") {
        bail!("unexpected file name in update info: {}", asset.name);
    }
    let dir = std::env::temp_dir().join("smm-update");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join(&asset.name);
    let mut file = std::fs::File::create(&path).with_context(|| format!("creating {}", path.display()))?;

    let total = asset.size;
    let mut done = 0u64;
    let mut hasher = Sha256::new();
    let mut last_report = 0u64;
    set_state(State::Downloading { manifest: manifest.clone(), done, total });
    let result = crate::http::get(&asset.url, |chunk| {
        file.write_all(chunk)?;
        hasher.update(chunk);
        done += chunk.len() as u64;
        if done > total {
            bail!("download is bigger than expected");
        }
        if done - last_report >= 128 * 1024 || done == total {
            last_report = done;
            set_state(State::Downloading { manifest: manifest.clone(), done, total });
        }
        Ok(())
    });
    drop(file);
    let verify = result.and_then(|()| {
        if done != total {
            bail!("download incomplete ({done} of {total} bytes)");
        }
        let hash: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if !hash.eq_ignore_ascii_case(&asset.sha256) {
            bail!("downloaded file is corrupt (checksum mismatch)");
        }
        Ok(())
    });
    if let Err(e) = verify {
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    Ok(path)
}

/// How an update was handed over.
pub enum Applied {
    /// The installer is running; quit (the user reopens SMM, see #23).
    Installer,
    /// The exe was replaced; start it again and quit.
    Replaced,
}

/// Hands over to the downloaded update. On success the caller must quit
/// (after starting [`exe_path`] again for [`Applied::Replaced`]).
pub fn apply() -> Result<Applied> {
    let State::Ready { manifest, file } = status().state else {
        bail!("no update is ready");
    };
    let result = if is_installed() {
        std::process::Command::new(&file)
            .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
            .spawn()
            .with_context(|| format!("starting {}", file.display()))
            .map(|_| Applied::Installer)
    } else {
        replace_exe(&file).map(|()| Applied::Replaced)
    };
    if let Err(e) = &result {
        set_state(State::Failed { error: format!("{e:#}"), manifest: Some(manifest) });
    }
    result
}

/// Portable update: move the running exe aside and put the new one in its
/// place. The `.old` file is deleted on the next start.
fn replace_exe(new: &Path) -> Result<()> {
    let exe = exe_path();
    let old = old_exe_path(&exe);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).with_context(|| format!("moving {} aside", exe.display()))?;
    if let Err(e) = std::fs::copy(new, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(e).with_context(|| format!("writing {}", exe.display()));
    }
    let _ = std::fs::remove_file(new);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison() {
        assert!(is_newer("0.5.0", "0.4.1"));
        assert!(is_newer("0.4.2", "0.4.1"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("0.4.1", "0.4.1"));
        assert!(!is_newer("0.4.0", "0.4.1"));
        // A dev build of 0.5.0 is older than the 0.5.0 release.
        assert!(is_newer("0.5.0", "0.5.0-dev.gabc1234"));
        assert!(!is_newer("garbage", "0.4.1"));
    }

    #[test]
    fn parses_manifest() {
        let m = parse_manifest(
            br#"{"schema":1,"version":"0.4.1","tag":"v0.4.1","published":"2026-12-06T21:05:01Z",
                "notes_url":"https://github.com/Nikibudd/SMM/releases/tag/v0.4.1","min_windows":"10.0.19041",
                "installer":{"name":"smm-0.4.1-setup.exe","url":"https://x/a","size":1,"sha256":"ab"},
                "portable":{"name":"smm-0.4.1-portable.exe","url":"https://x/b","size":2,"sha256":"cd"}}"#,
        )
        .unwrap();
        assert_eq!(m.version, "0.4.1");
        assert_eq!(m.portable.size, 2);
        assert!(parse_manifest(br#"{"schema":2,"version":"9.0.0","installer":{"name":"a","url":"b","size":1,"sha256":"c"},"portable":{"name":"a","url":"b","size":1,"sha256":"c"}}"#).is_err());
    }

    #[test]
    fn notes_version_changes() {
        let t = crate::testdir::TestDir::new("update-version");
        let dir = t.path("app");
        assert_eq!(note_version(&dir), None); // first run ever
        std::fs::write(dir.join("last_version"), "0.0.1").unwrap();
        assert_eq!(note_version(&dir), Some("0.0.1".into()));
        assert_eq!(note_version(&dir), None); // only once
    }

    /// Setup must never start SMM (#23: the game crashes when SMM was started
    /// by setup), so the installer has no [Run] section. It came back once by
    /// copying discord-clip's installer.
    #[test]
    fn setup_never_starts_smm() {
        let iss = include_str!("../installer/smm.iss");
        assert!(
            !iss.lines().any(|l| l.trim().eq_ignore_ascii_case("[Run]")),
            "installer/smm.iss must not have a [Run] section (#23)"
        );
    }

    /// Hits GitHub: `cargo test -- --ignored live`.
    #[test]
    #[ignore]
    fn live_manifest_and_download() {
        let m = fetch_manifest().expect("fetch manifest");
        assert!(semver::Version::parse(&m.version).is_ok(), "{}", m.version);
        let file = download(&m, &m.portable).expect("download + verify portable exe");
        assert_eq!(std::fs::metadata(&file).unwrap().len(), m.portable.size);
        let _ = std::fs::remove_file(file);
    }
}
