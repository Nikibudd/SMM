//! Profiles: a named list of enabled mods in load order (later mods win when
//! two change the same file). Stored as `profiles\<name>.json`.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    /// Enabled mod ids, in load order.
    #[serde(default)]
    pub mods: Vec<String>,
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
        Ok(Profile { name: name.into(), mods: Vec::new() })
    }

    pub fn load(dir: &Path, name: &str) -> Result<Profile> {
        check_name(name)?;
        let path = path(dir, name);
        let text = std::fs::read_to_string(&path).with_context(|| format!("No profile named {name:?}"))?;
        let mut profile: Profile =
            serde_json::from_str(&text).with_context(|| format!("{} isn't a valid profile", path.display()))?;
        profile.name = name.into();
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

    /// Enables a mod at the end of the load order. Returns false if it already was.
    pub fn enable(&mut self, id: &str) -> bool {
        if self.mods.iter().any(|m| m == id) {
            return false;
        }
        self.mods.push(id.into());
        true
    }

    /// Returns false if the mod wasn't enabled.
    pub fn disable(&mut self, id: &str) -> bool {
        let before = self.mods.len();
        self.mods.retain(|m| m != id);
        self.mods.len() != before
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
    names.sort();
    Ok(names)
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
        assert_eq!(loaded.mods, ["b"]);
    }

    #[test]
    fn rejects_bad_names() {
        for name in ["", "a/b", "..", " x", "x\\y", "con:"] {
            assert!(Profile::new(name).is_err(), "{name:?}");
        }
    }
}
