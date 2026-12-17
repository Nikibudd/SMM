//! Installed mods: a folder with a `mod.json` and a `files\` folder laid out
//! like the game folder (e.g. `files\Data\Scripts\game\MenuGame.lua`).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    /// The Steam build id the mod was made for, if known.
    #[serde(default)]
    pub game_build: Option<String>,
    /// Image slots the mod needs per `SmmImages` folder, by size (see
    /// `images`): `[{ "count": 2, "width": 4608, "height": 3584 }]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_slots: Vec<crate::images::SlotSpec>,
    /// Settings the user can change per profile (see `settings`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<crate::settings::Setting>,
    /// Mods this one needs (see `depends`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends: Vec<crate::depends::Dependency>,
}

#[derive(Debug, Clone)]
pub struct Mod {
    pub manifest: Manifest,
    pub dir: PathBuf,
    /// Its native code files (`.dll`, `.exe`), relative to the game folder:
    /// they run with the user's rights, unlike Lua (see `dll`).
    pub native: Vec<PathBuf>,
}

/// Whether a mod file is native code.
pub fn is_native(rel: &Path) -> bool {
    rel.extension().is_some_and(|x| ["dll", "exe", "asi"].iter().any(|n| x.eq_ignore_ascii_case(n)))
}

/// Top-level game folders a mod may not touch: SMM manages them itself.
const RESERVED: [&str; 2] = ["Cache", "Logs"];

impl Mod {
    pub fn load(dir: &Path) -> Result<Mod> {
        let path = dir.join("mod.json");
        let text = std::fs::read_to_string(&path).with_context(|| format!("Couldn't read {}", path.display()))?;
        // PowerShell and Notepad like to write a BOM.
        let manifest: Manifest = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .with_context(|| format!("{} isn't a valid mod.json", path.display()))?;
        if manifest.id.is_empty() || manifest.id.contains(['/', '\\']) {
            bail!("{}: invalid mod id {:?}", path.display(), manifest.id);
        }
        crate::settings::validate(&manifest.id, &manifest.settings)?;
        let mut m = Mod { manifest, dir: dir.to_path_buf(), native: Vec::new() };
        m.native = m.files().unwrap_or_default().into_iter().filter(|f| is_native(f)).collect();
        Ok(m)
    }

    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    pub fn files_dir(&self) -> PathBuf {
        self.dir.join("files")
    }

    /// The mod's files as paths relative to the game folder.
    pub fn files(&self) -> Result<Vec<PathBuf>> {
        let root = self.files_dir();
        let mut out = Vec::new();
        if root.is_dir() {
            walk(&root, Path::new(""), &mut out)?;
        }
        for rel in &out {
            let top = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_string());
            if top.is_some_and(|t| RESERVED.iter().any(|r| r.eq_ignore_ascii_case(&t))) {
                bail!("Mod {} changes {}: SMM manages that folder itself", self.id(), rel.display());
            }
        }
        out.sort();
        Ok(out)
    }

    pub fn patches_dir(&self) -> PathBuf {
        self.dir.join("patches")
    }

    /// The mod's patches (see `patch`): (game file it changes, patch file
    /// relative to `patches_dir`), sorted by game file.
    pub fn patches(&self) -> Result<Vec<(PathBuf, PathBuf)>> {
        let root = self.patches_dir();
        let mut found = Vec::new();
        if root.is_dir() {
            walk(&root, Path::new(""), &mut found)?;
        }
        let mut out = Vec::new();
        for rel in found {
            let Some(target) = crate::patch::target(&rel) else {
                bail!("Mod {}: {} in patches isn't named <game file>{}", self.id(), rel.display(), crate::patch::SUFFIX);
            };
            let top = target.components().next().map(|c| c.as_os_str().to_string_lossy().to_string());
            if top.is_some_and(|t| RESERVED.iter().any(|r| r.eq_ignore_ascii_case(&t))) {
                bail!("Mod {} patches {}: SMM manages that folder itself", self.id(), target.display());
            }
            out.push((target, rel));
        }
        out.sort();
        Ok(out)
    }
}

fn walk(dir: &Path, rel: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| format!("Couldn't read {}", dir.display()))? {
        let entry = entry?;
        let rel = rel.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            walk(&entry.path(), &rel, out)?;
        } else {
            out.push(rel);
        }
    }
    Ok(())
}

/// All mods in `dir`, sorted by id.
pub fn list(dir: &Path) -> Result<Vec<Mod>> {
    let mut mods = Vec::new();
    if !dir.is_dir() {
        return Ok(mods);
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() && entry.path().join("mod.json").is_file() {
            mods.push(Mod::load(&entry.path())?);
        }
    }
    mods.sort_by(|a, b| a.id().cmp(b.id()));
    for pair in mods.windows(2) {
        if pair[0].id() == pair[1].id() {
            bail!("Two mods use the id {:?}: {} and {}", pair[0].id(), pair[0].dir.display(), pair[1].dir.display());
        }
    }
    Ok(mods)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    #[test]
    fn finds_native_code() {
        let t = TestDir::new("mods-native");
        t.write(r"m\mod.json", r#"{ "id": "m", "name": "M" }"#);
        t.write(r"m\files\Release\DLLModules\Fast.DLL", "");
        t.write(r"m\files\Release\DLLModules\Fast.ini", "");
        t.write(r"m\files\Survival\Scripts\a.lua", "");
        let m = Mod::load(&t.path("m")).unwrap();
        assert_eq!(m.native, [PathBuf::from(r"Release\DLLModules\Fast.DLL")]);
        t.write(r"lua\mod.json", r#"{ "id": "lua", "name": "Lua" }"#);
        t.write(r"lua\files\Survival\Scripts\a.lua", "");
        assert!(Mod::load(&t.path("lua")).unwrap().native.is_empty());
    }

    #[test]
    fn loads_mods_and_their_files() {
        let t = TestDir::new("mods");
        t.write("mods\\b\\mod.json", "\u{feff}{\"id\":\"b\",\"name\":\"B\"}");
        t.write("mods\\b\\files\\Data\\x.lua", "x");
        t.write("mods\\a\\mod.json", r#"{"id":"a","name":"A","version":"1.0.0","game_build":"1"}"#);
        t.write("mods\\a\\files\\Survival\\Scripts\\y.lua", "y");
        t.write("mods\\a\\files\\Data\\z.json", "{}");
        std::fs::create_dir_all(t.path("mods\\not-a-mod")).unwrap();

        let mods = list(&t.path("mods")).unwrap();
        assert_eq!(mods.iter().map(|m| m.id()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(mods[0].manifest.game_build.as_deref(), Some("1"));
        assert_eq!(
            mods[0].files().unwrap(),
            [PathBuf::from(r"Data\z.json"), PathBuf::from(r"Survival\Scripts\y.lua")]
        );
    }

    #[test]
    fn lists_patches() {
        let t = TestDir::new("mods-patches");
        t.write(r"m\mod.json", r#"{ "id": "m", "name": "M" }"#);
        t.write(r"m\patches\Survival\Scripts\b.lua.patch.json", "{}");
        t.write(r"m\patches\Data\a.json.patch.json", "{}");
        let m = Mod::load(&t.path("m")).unwrap();
        assert_eq!(
            m.patches().unwrap(),
            [
                (PathBuf::from(r"Data\a.json"), PathBuf::from(r"Data\a.json.patch.json")),
                (PathBuf::from(r"Survival\Scripts\b.lua"), PathBuf::from(r"Survival\Scripts\b.lua.patch.json")),
            ]
        );
        t.write(r"m\patches\Data\c.lua", "");
        assert!(m.patches().unwrap_err().to_string().contains("isn't named"));
    }

    #[test]
    fn refuses_reserved_folders_and_duplicate_ids() {
        let t = TestDir::new("bad-mods");
        t.write("mods\\a\\mod.json", r#"{"id":"a","name":"A"}"#);
        t.write("mods\\a\\files\\cache\\x", "x");
        let a = Mod::load(&t.path("mods\\a")).unwrap();
        assert!(a.files().unwrap_err().to_string().contains("manages that folder"));

        t.write("mods\\a2\\mod.json", r#"{"id":"a","name":"A again"}"#);
        assert!(list(&t.path("mods")).unwrap_err().to_string().contains("Two mods"));
    }
}
