//! Game files a mod replaces, and whether a game update changed them (#5).
//!
//! A mod that ships a whole game file (`files\Survival\...\X.lua`) replaces
//! it as the mod's author knew it. When a game update changes that file,
//! the mod's older copy silently undoes the update's changes there.
//!
//! So SMM remembers what each replaced game file looked like: the first
//! time it sees the mod while the game's build is the one the mod was made
//! for (`game_build`, or any build if it names none), it writes
//! `mods\<id>\base.json` with the build and a SHA-256 per file. Importing
//! a new version replaces the mod's folder, so it's recorded again. After a
//! game update the files are compared: those that changed (or are gone)
//! are reported. If none did, the record moves to the new build.

use crate::game::Game;
use crate::mods::Mod;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const BASE_FILE: &str = "base.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Base {
    /// The game build the hashes were taken from.
    build: String,
    /// SHA-256 (hex) of each game file the mod replaces, by path relative to
    /// the game folder.
    files: BTreeMap<PathBuf, String>,
}

/// The game files `m` replaces that a game update has changed (or removed)
/// since they were recorded; empty if none, or if nothing is recorded.
/// Records them first if they aren't yet and the build fits the mod.
pub fn changed_files(game: &Game, m: &Mod) -> Result<Vec<PathBuf>> {
    let path = m.dir.join(BASE_FILE);
    let Some(base) = load(&path) else {
        if m.manifest.game_build.as_ref().is_none_or(|b| b == &game.build_id) {
            save(&path, &record(game, m)?)?;
        }
        return Ok(Vec::new());
    };
    if base.build == game.build_id {
        return Ok(Vec::new());
    }
    let mut changed = Vec::new();
    for (rel, hash) in &base.files {
        if hash_file(&game.dir.join(rel)).ok().as_ref() != Some(hash) {
            changed.push(rel.clone());
        }
    }
    if changed.is_empty() {
        // Still the same files: compare against this build from now on.
        save(&path, &Base { build: game.build_id.clone(), ..base })?;
    }
    Ok(changed)
}

/// Hashes the game files `m` replaces, as they are now.
fn record(game: &Game, m: &Mod) -> Result<Base> {
    let mut files = BTreeMap::new();
    for rel in m.files()? {
        let original = game.dir.join(&rel);
        if original.is_file() {
            files.insert(rel, hash_file(&original)?);
        }
    }
    Ok(Base { build: game.build_id.clone(), files })
}

fn hash_file(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).with_context(|| format!("Couldn't read {}", path.display()))?;
    Ok(Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect())
}

fn load(path: &Path) -> Option<Base> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn save(path: &Path, base: &Base) -> Result<()> {
    std::fs::write(path, serde_json::to_string_pretty(base)?).with_context(|| format!("Couldn't write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    fn game(t: &TestDir, build: &str) -> Game {
        Game { dir: t.path("game"), build_id: build.into() }
    }

    #[test]
    fn reports_replaced_files_a_game_update_changed() {
        let t = TestDir::new("baseline");
        t.write(r"game\Survival\a.lua", "a1");
        t.write(r"game\Survival\b.lua", "b1");
        t.write(r"m\mod.json", r#"{"id":"m","name":"M","game_build":"1"}"#);
        t.write(r"m\files\Survival\a.lua", "mod a");
        t.write(r"m\files\Survival\b.lua", "mod b");
        t.write(r"m\files\Survival\new.lua", "only in the mod");
        let m = Mod::load(&t.path("m")).unwrap();

        // Recorded on build 1; nothing to report.
        assert!(changed_files(&game(&t, "1"), &m).unwrap().is_empty());
        let base = load(&t.path(r"m\base.json")).unwrap();
        assert_eq!(base.build, "1");
        assert_eq!(base.files.keys().collect::<Vec<_>>(), [Path::new(r"Survival\a.lua"), Path::new(r"Survival\b.lua")]);

        // Build 2 changed nothing the mod replaces: the record moves on.
        assert!(changed_files(&game(&t, "2"), &m).unwrap().is_empty());
        assert_eq!(load(&t.path(r"m\base.json")).unwrap().build, "2");

        // Build 3 changed a.lua and removed b.lua: both reported, on every
        // check (the record stays), until the mod is replaced.
        t.write(r"game\Survival\a.lua", "a3");
        std::fs::remove_file(t.path(r"game\Survival\b.lua")).unwrap();
        let want = [PathBuf::from(r"Survival\a.lua"), PathBuf::from(r"Survival\b.lua")];
        assert_eq!(changed_files(&game(&t, "3"), &m).unwrap(), want);
        assert_eq!(changed_files(&game(&t, "3"), &m).unwrap(), want);
        assert_eq!(load(&t.path(r"m\base.json")).unwrap().build, "2");
    }

    #[test]
    fn records_only_on_the_mods_own_build() {
        let t = TestDir::new("baseline-build");
        t.write(r"game\Data\x.lua", "x");
        t.write(r"old\mod.json", r#"{"id":"old","name":"Old","game_build":"1"}"#);
        t.write(r"old\files\Data\x.lua", "mod x");
        let old = Mod::load(&t.path("old")).unwrap();
        assert!(changed_files(&game(&t, "2"), &old).unwrap().is_empty());
        assert!(!t.path(r"old\base.json").exists(), "made for another build: its files aren't known");

        t.write(r"any\mod.json", r#"{"id":"any","name":"Any"}"#);
        t.write(r"any\files\Data\x.lua", "mod x");
        let any = Mod::load(&t.path("any")).unwrap();
        assert!(changed_files(&game(&t, "2"), &any).unwrap().is_empty());
        assert_eq!(load(&t.path(r"any\base.json")).unwrap().build, "2", "no game_build: recorded on any build");
    }
}
