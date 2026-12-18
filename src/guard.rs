//! Guarding the real install while the game runs (#3).
//!
//! An instance's game files are hardlinks to the real install: a program
//! that writes into one of them in place (instead of replacing it) changes
//! the real file. The game itself only writes into `Cache` and `Logs`, which
//! are real folders, and mods' Lua saves new files; but a mod saving onto a
//! file the game ships, a future game version or a hand edit would go
//! through. So after every session `smm watch` checks the real install for
//! files changed while the game ran ([`after_session`]): it remembers them,
//! so builds copy them instead of linking them ([`copied`]), and leaves a
//! report the window (and `smm status`) shows until it is read.

use crate::dirs::Dirs;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Game files that were written through a hardlink once: copied from now on.
const COPIED_FILE: &str = "copy-instead.json";
/// The last check that found changes, until the user has seen it.
const REPORT_FILE: &str = "install-changed.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub profile: String,
    /// Seconds since 1970 when the game closed.
    pub at: u64,
    /// Paths relative to the game folder.
    pub files: Vec<PathBuf>,
}

/// Every file in the game folder changed (or created) at or after `since`.
pub fn changed_since(game_dir: &Path, since: SystemTime) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    walk(game_dir, Path::new(""), since, &mut out)?;
    out.sort();
    Ok(out)
}

fn walk(dir: &Path, rel: &Path, since: SystemTime, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| format!("Couldn't read {}", dir.display()))? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let rel = rel.join(entry.file_name());
        if kind.is_dir() {
            walk(&entry.path(), &rel, since, out)?;
        } else if kind.is_file() {
            let modified = entry.metadata()?.modified()?;
            if modified >= since {
                out.push(rel);
            }
        }
    }
    Ok(())
}

/// Game files builds copy instead of hardlinking (relative paths inside the
/// game folder only).
pub fn copied(dirs: &Dirs) -> BTreeSet<PathBuf> {
    let list: BTreeSet<PathBuf> = std::fs::read_to_string(dirs.root.join(COPIED_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    list.into_iter().filter(|p| p.components().all(|c| matches!(c, Component::Normal(_)))).collect()
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(value)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// The check after a session of `profile` that started at `since`: returns
/// the changed files (empty when the install is untouched). Changed files
/// are added to the copied list and reported; a report not read yet keeps
/// its files.
pub fn after_session(dirs: &Dirs, game_dir: &Path, profile: &str, since: SystemTime) -> Result<Vec<PathBuf>> {
    let files = changed_since(game_dir, since)?;
    if files.is_empty() {
        return Ok(files);
    }
    let mut copy = copied(dirs);
    copy.extend(files.iter().cloned());
    write_json(&dirs.root.join(COPIED_FILE), &copy)?;
    let mut all: BTreeSet<PathBuf> = report(dirs).map(|r| r.files.into_iter().collect()).unwrap_or_default();
    all.extend(files.iter().cloned());
    let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    write_json(&dirs.root.join(REPORT_FILE), &Report { profile: profile.to_owned(), at, files: all.into_iter().collect() })?;
    Ok(files)
}

/// The report not read yet, if any.
pub fn report(dirs: &Dirs) -> Option<Report> {
    std::fs::read_to_string(dirs.root.join(REPORT_FILE)).ok().and_then(|t| serde_json::from_str(&t).ok())
}

/// The user has seen the report.
pub fn dismiss(dirs: &Dirs) {
    let _ = std::fs::remove_file(dirs.root.join(REPORT_FILE));
}

/// What to do about it, for the window and the CLI.
pub const REPAIR: &str = "Steam > Scrap Mechanic > Properties > Installed Files > Verify integrity of game files \
puts the originals back. SMM copies these files into profiles from now on instead of linking them.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_files_changed_in_the_session_and_remembers_them() {
        let t = crate::testdir::TestDir::new("guard");
        t.write("game/Data/old.json", "old");
        let game = t.path("game");
        let old = SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(game.join("Data").join("old.json")).unwrap().set_modified(old).unwrap();
        let dirs = Dirs { root: t.path("smm") };
        std::fs::create_dir_all(&dirs.root).unwrap();

        let since = SystemTime::now() - std::time::Duration::from_secs(60);
        assert!(after_session(&dirs, &game, "P", since).unwrap().is_empty());
        assert!(report(&dirs).is_none());

        std::fs::write(game.join("Data").join("old.json"), "written through a link").unwrap();
        let changed = after_session(&dirs, &game, "P", since).unwrap();
        assert_eq!(changed, vec![PathBuf::from(r"Data\old.json")]);
        assert_eq!(report(&dirs).unwrap().files, changed);
        assert!(copied(&dirs).contains(Path::new(r"Data\old.json")));

        dismiss(&dirs);
        assert!(report(&dirs).is_none());
        assert!(copied(&dirs).contains(Path::new(r"Data\old.json")), "the copied list stays");
    }
}
