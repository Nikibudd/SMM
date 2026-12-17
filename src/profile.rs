//! Profiles: a named list of mods in load order (later mods win when two
//! change the same file), some of which may be switched off. Stored as
//! `profiles\<name>.json`; each profile's game copy is `instances\<name>`.

use crate::dirs::Dirs;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    /// The profile's mods, in load order.
    #[serde(default)]
    pub mods: Vec<String>,
    /// Mods in the profile that are switched off.
    #[serde(default)]
    pub disabled: Vec<String>,
    /// When the game was last started with this profile (Unix seconds).
    #[serde(default)]
    pub last_played: Option<u64>,
    /// Mod settings changed in this profile: mod id -> key -> value (the
    /// rest use the mod's defaults, see `settings`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub settings: std::collections::BTreeMap<String, serde_json::Map<String, serde_json::Value>>,
}

pub fn check_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ' ')
        && !name.starts_with(' ')
        && !name.ends_with(' ');
    if !ok {
        bail!("Invalid profile name {name:?}: use letters, digits, spaces, - and _");
    }
    Ok(())
}

fn path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.json"))
}

impl Profile {
    pub fn new(name: &str) -> Result<Profile> {
        check_name(name)?;
        Ok(Profile { name: name.into(), ..Default::default() })
    }

    pub fn load(dir: &Path, name: &str) -> Result<Profile> {
        check_name(name)?;
        let path = path(dir, name);
        let text = std::fs::read_to_string(&path).with_context(|| format!("No profile named {name:?}"))?;
        let mut profile: Profile =
            serde_json::from_str(&text).with_context(|| format!("{} isn't a valid profile", path.display()))?;
        profile.name = name.into();
        let mods = profile.mods.clone();
        profile.disabled.retain(|d| mods.contains(d));
        Ok(profile)
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        check_name(&self.name)?;
        std::fs::create_dir_all(dir)?;
        let path = path(dir, &self.name);
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn contains(&self, id: &str) -> bool {
        self.mods.iter().any(|m| m == id)
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        self.contains(id) && !self.disabled.iter().any(|d| d == id)
    }

    /// The mods that are switched on, in load order.
    pub fn enabled(&self) -> Vec<String> {
        self.mods.iter().filter(|m| !self.disabled.contains(m)).cloned().collect()
    }

    /// Adds a mod (switched on) at the end of the load order. Returns false
    /// if it was already in the profile.
    pub fn add(&mut self, id: &str) -> bool {
        if self.contains(id) {
            return false;
        }
        self.mods.push(id.into());
        true
    }

    /// Takes a mod out of the profile. Returns false if it wasn't in it.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.mods.len();
        self.mods.retain(|m| m != id);
        self.disabled.retain(|m| m != id);
        self.mods.len() != before
    }

    /// Switches a mod in the profile on or off.
    /// Stores a mod setting; a value equal to the default is dropped, so the
    /// profile only holds what was changed.
    pub fn set_setting(&mut self, id: &str, key: &str, value: serde_json::Value, default: &serde_json::Value) {
        let map = self.settings.entry(id.to_owned()).or_default();
        if &value == default {
            map.remove(key);
        } else {
            map.insert(key.to_owned(), value);
        }
        if map.is_empty() {
            self.settings.remove(id);
        }
    }

    pub fn reset_settings(&mut self, id: &str) {
        self.settings.remove(id);
    }

    pub fn set_enabled(&mut self, id: &str, on: bool) {
        self.disabled.retain(|d| d != id);
        if !on && self.contains(id) {
            self.disabled.push(id.into());
        }
    }

    /// Adds the mod if needed and switches it on. Returns false if it
    /// already was on.
    pub fn enable(&mut self, id: &str) -> bool {
        let was = self.is_enabled(id);
        self.add(id);
        self.set_enabled(id, true);
        !was
    }

    /// Switches the mod off (it stays in the profile). Returns false if it
    /// wasn't on.
    pub fn disable(&mut self, id: &str) -> bool {
        let was = self.is_enabled(id);
        self.set_enabled(id, false);
        was
    }

    /// Moves the mod at `from` in the load order to `to`.
    pub fn reorder(&mut self, from: usize, to: usize) {
        if from >= self.mods.len() {
            return;
        }
        let id = self.mods.remove(from);
        self.mods.insert(to.min(self.mods.len()), id);
    }
}

/// Names of all saved profiles, sorted.
pub fn list(dir: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    if !dir.is_dir() {
        return Ok(names);
    }
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "json") {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                names.push(stem.to_owned());
            }
        }
    }
    names.sort_by_key(|n| n.to_lowercase());
    Ok(names)
}

fn exists(dirs: &Dirs, name: &str) -> bool {
    path(&dirs.profiles(), name).is_file()
}

/// Renames a profile and its game copy.
pub fn rename(dirs: &Dirs, old: &str, new: &str) -> Result<()> {
    check_name(new)?;
    if old == new {
        return Ok(());
    }
    if exists(dirs, new) && !old.eq_ignore_ascii_case(new) {
        bail!("A profile named \"{new}\" already exists");
    }
    let mut p = Profile::load(&dirs.profiles(), old)?;
    p.name = new.into();
    let (from, to) = (dirs.instance(old), dirs.instance(new));
    if from.exists() {
        std::fs::rename(&from, &to).with_context(|| format!("Couldn't rename {}", from.display()))?;
    }
    let (from, to) = (crate::instance::kept_dir(dirs, old), crate::instance::kept_dir(dirs, new));
    if from.exists() {
        std::fs::rename(&from, &to).with_context(|| format!("Couldn't rename {}", from.display()))?;
    }
    std::fs::remove_file(path(&dirs.profiles(), old))?;
    p.save(&dirs.profiles())
}

/// Copies a profile's mod list under a new name (its game copy is built on
/// first launch).
pub fn duplicate(dirs: &Dirs, name: &str, new: &str) -> Result<()> {
    check_name(new)?;
    if exists(dirs, new) {
        bail!("A profile named \"{new}\" already exists");
    }
    let mut p = Profile::load(&dirs.profiles(), name)?;
    p.name = new.into();
    p.last_played = None;
    p.save(&dirs.profiles())
}

/// Prefix of game copies being deleted, in `instances`.
const DELETING: &str = ".deleting-";

/// Deletes a profile. Its game copy (~41,000 hardlinks, which take a while
/// to remove) is only renamed to `instances\.deleting-…`, which is instant;
/// `purge_deleted` removes it (the window does that in the background).
pub fn delete(dirs: &Dirs, name: &str) -> Result<()> {
    check_name(name)?;
    let inst = dirs.instance(name);
    if std::fs::symlink_metadata(&inst).is_ok() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let trash = dirs.instances().join(format!("{DELETING}{nanos}"));
        std::fs::rename(&inst, &trash)
            .with_context(|| format!("Couldn't delete the game copy of \"{name}\" (is the game running from it?)"))?;
    }
    let kept = crate::instance::kept_dir(dirs, name);
    if kept.exists() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        std::fs::rename(&kept, dirs.instances().join(format!("{DELETING}kept-{nanos}")))?;
    }
    let file = path(&dirs.profiles(), name);
    if file.exists() {
        std::fs::remove_file(file)?;
    }
    Ok(())
}

/// Removes the game copies of deleted profiles, until none are left.
pub fn purge_deleted(dirs: &Dirs) -> Result<()> {
    loop {
        let trash: Vec<PathBuf> = match std::fs::read_dir(dirs.instances()) {
            Ok(entries) => entries
                .filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().starts_with(DELETING))
                .map(|e| e.path())
                .collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if trash.is_empty() {
            return Ok(());
        }
        for dir in trash {
            crate::instance::remove_tree(&dir).with_context(|| format!("Couldn't remove {}", dir.display()))?;
        }
    }
}

/// `purge_deleted` on a background thread, one at a time.
pub fn purge_deleted_in_background(dirs: &Dirs) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let dirs = dirs.clone();
    std::thread::spawn(move || {
        let _ = purge_deleted(&dirs);
        RUNNING.store(false, Ordering::SeqCst);
    });
}

/// A free name like "Copy of X" / "Copy of X 2".
pub fn free_name(dirs: &Dirs, base: &str) -> String {
    let base: String = base.chars().take(56).collect();
    if !exists(dirs, &base) {
        return base;
    }
    (2..).map(|n| format!("{base} {n}")).find(|n| !exists(dirs, n)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    #[test]
    fn saves_and_loads() {
        let t = TestDir::new("profiles");
        let dir = t.path("profiles");
        let mut p = Profile::new("Big survival").unwrap();
        assert!(p.enable("a"));
        assert!(p.enable("b"));
        assert!(!p.enable("a"));
        p.save(&dir).unwrap();
        Profile::new("Vanilla").unwrap().save(&dir).unwrap();

        assert_eq!(list(&dir).unwrap(), ["Big survival", "Vanilla"]);
        let mut loaded = Profile::load(&dir, "Big survival").unwrap();
        assert_eq!(loaded.mods, ["a", "b"]);
        assert!(loaded.disable("a"));
        assert!(!loaded.disable("a"));
        assert_eq!(loaded.mods, ["a", "b"], "disabled mods stay in the profile");
        assert_eq!(loaded.enabled(), ["b"]);
        assert!(loaded.remove("a"));
        assert!(loaded.disabled.is_empty());
        assert_eq!(loaded.mods, ["b"]);
    }

    #[test]
    fn old_profile_files_still_load() {
        let t = TestDir::new("old-profile");
        t.write(r"profiles\Old.json", r#"{ "name": "Old", "mods": ["x", "y"] }"#);
        let p = Profile::load(&t.path("profiles"), "Old").unwrap();
        assert_eq!(p.enabled(), ["x", "y"]);
    }

    #[test]
    fn reorders() {
        let mut p = Profile::new("P").unwrap();
        for m in ["a", "b", "c"] {
            p.add(m);
        }
        p.reorder(0, 2);
        assert_eq!(p.mods, ["b", "c", "a"]);
        p.reorder(2, 0);
        assert_eq!(p.mods, ["a", "b", "c"]);
        p.reorder(9, 0);
        assert_eq!(p.mods, ["a", "b", "c"]);
    }

    #[test]
    fn rename_duplicate_delete() {
        let t = TestDir::new("profile-ops");
        let dirs = Dirs { root: t.path("smm") };
        let mut p = Profile::new("A").unwrap();
        p.add("m");
        p.save(&dirs.profiles()).unwrap();
        t.write(r"smm\instances\A\marker", "x");

        rename(&dirs, "A", "B").unwrap();
        assert_eq!(list(&dirs.profiles()).unwrap(), ["B"]);
        assert_eq!(t.read(r"smm\instances\B\marker"), "x", "game copy renamed too");

        assert_eq!(free_name(&dirs, "B"), "B 2");
        duplicate(&dirs, "B", "B 2").unwrap();
        assert_eq!(Profile::load(&dirs.profiles(), "B 2").unwrap().mods, ["m"]);
        assert!(duplicate(&dirs, "B", "B 2").is_err());
        assert!(rename(&dirs, "B 2", "B").is_err());

        delete(&dirs, "B").unwrap();
        assert_eq!(list(&dirs.profiles()).unwrap(), ["B 2"]);
        assert!(!t.path(r"smm\instances\B").exists(), "game copy moved away at once");
        // A new profile can take the name before the old copy is gone.
        t.write(r"smm\instances\B\marker", "new");
        purge_deleted(&dirs).unwrap();
        assert_eq!(t.read(r"smm\instances\B\marker"), "new");
        let left: Vec<_> = std::fs::read_dir(dirs.instances()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["B"], "only the new copy is left");
    }

    #[test]
    fn rejects_bad_names() {
        for name in ["", "a/b", "..", " x", "x\\y", "con:"] {
            assert!(Profile::new(name).is_err(), "{name:?}");
        }
    }
}
