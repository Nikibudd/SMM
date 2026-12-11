//! The local mod library: importing mods from a zip or folder into
//! `mods\<id>`, and deleting them.
//!
//! A mod to import has a `mod.json` either at its top level or one folder
//! down (zips often wrap everything in one folder).

use crate::dirs::Dirs;
use crate::mods::Mod;
use crate::profile::{self, Profile};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Imported {
    pub id: String,
    pub name: String,
    /// Whether a mod with the same id was replaced.
    pub replaced: bool,
}

/// Reads the manifest a zip or folder would install, without installing it.
pub fn peek(source: &Path) -> Result<Mod> {
    let staging = staging_dir(source)?;
    let result = (|| {
        unpack(source, &staging)?;
        Mod::load(&mod_root(&staging)?)
    })();
    let _ = std::fs::remove_dir_all(&staging);
    result
}

/// Installs the mod in `source` (a `.zip` or a folder) into the library.
/// An existing mod with the same id is replaced only if `replace` is set.
pub fn import(dirs: &Dirs, source: &Path, replace: bool) -> Result<Imported> {
    std::fs::create_dir_all(dirs.mods())?;
    let staging = dirs.mods().join(format!(".import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    let result = (|| {
        unpack(source, &staging)?;
        let root = mod_root(&staging)?;
        let m = Mod::load(&root)?;
        m.files()?; // validates the file list (no Cache / Logs)
        for (_, rel) in m.patches()? {
            crate::patch::Patch::load(&m.patches_dir().join(rel))?;
        }
        let target = dirs.mods().join(m.id());
        let replaced = target.exists();
        if replaced && !replace {
            bail!("A mod with the id \"{}\" is already installed", m.id());
        }
        // The feed the replaced mod was installed from stays with it (#48):
        // importing a test build over it mustn't stop its update checks.
        let source = crate::remote::SOURCE_FILE;
        let feed = if replaced { std::fs::read(target.join(source)).ok() } else { None };
        if replaced {
            std::fs::remove_dir_all(&target).with_context(|| format!("Couldn't remove {}", target.display()))?;
        }
        std::fs::rename(&root, &target).with_context(|| format!("Couldn't move the mod to {}", target.display()))?;
        if let Some(feed) = feed.filter(|_| !target.join(source).exists()) {
            std::fs::write(target.join(source), feed).with_context(|| format!("Couldn't keep the update feed of {}", m.id()))?;
        }
        Ok(Imported { id: m.manifest.id, name: m.manifest.name, replaced })
    })();
    let _ = std::fs::remove_dir_all(&staging);
    result
}

/// Deletes a mod from the library and from every profile.
pub fn delete(dirs: &Dirs, id: &str) -> Result<()> {
    if id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.') {
        bail!("Invalid mod id {id:?}");
    }
    for name in profile::list(&dirs.profiles())? {
        let mut p = Profile::load(&dirs.profiles(), &name)?;
        if p.remove(id) {
            p.save(&dirs.profiles())?;
        }
    }
    let dir = dirs.mods().join(id);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).with_context(|| format!("Couldn't remove {}", dir.display()))?;
    }
    Ok(())
}

/// A fresh folder per peek: two peeks of zips with the same name (two
/// downloads, or tests running in parallel) mustn't unpack into one folder.
fn staging_dir(source: &Path) -> Result<PathBuf> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let name = source.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let n = N.fetch_add(1, Ordering::Relaxed);
    Ok(std::env::temp_dir().join(format!("smm-peek-{}-{n}-{name}", std::process::id())))
}

fn is_zip(path: &Path) -> bool {
    path.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

/// Copies a folder, or extracts a zip, into `dst`.
fn unpack(source: &Path, dst: &Path) -> Result<()> {
    if source.is_dir() {
        copy_dir(source, dst)
    } else if is_zip(source) {
        extract_zip(source, dst)
    } else {
        bail!("{} isn't a folder or a .zip", source.display())
    }
}

fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src).with_context(|| format!("Couldn't read {}", src.display()))? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn extract_zip(zip_path: &Path, dst: &Path) -> Result<()> {
    let file = std::fs::File::open(zip_path).with_context(|| format!("Couldn't open {}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file))
        .with_context(|| format!("{} isn't a valid zip", zip_path.display()))?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        // enclosed_name rejects absolute paths and `..`, so nothing lands outside dst.
        let Some(rel) = entry.enclosed_name() else { continue };
        let target = dst.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut out = std::fs::File::create(&target)?;
            std::io::copy(&mut entry, &mut out)?;
        }
    }
    Ok(())
}

/// The folder holding `mod.json`: `dir` itself or its only subfolder.
fn mod_root(dir: &Path) -> Result<PathBuf> {
    if dir.join("mod.json").is_file() {
        return Ok(dir.to_path_buf());
    }
    let subdirs: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join("mod.json").is_file())
        .collect();
    match subdirs.as_slice() {
        [one] => Ok(one.clone()),
        [] => bail!("No mod.json found (it must be at the top or one folder down)"),
        _ => bail!("More than one mod.json found; import one mod at a time"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use std::io::Write;

    fn write_zip(path: &Path, files: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, contents) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(contents.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn imports_a_folder_and_a_wrapped_zip() {
        let t = TestDir::new("import");
        let dirs = Dirs { root: t.path("smm") };
        t.write(r"src\folder-mod\mod.json", r#"{"id":"folder-mod","name":"Folder mod"}"#);
        t.write(r"src\folder-mod\files\Data\a.lua", "a");
        let got = import(&dirs, &t.path(r"src\folder-mod"), false).unwrap();
        assert_eq!((got.id.as_str(), got.replaced), ("folder-mod", false));
        assert_eq!(t.read(r"smm\mods\folder-mod\files\Data\a.lua"), "a");
        assert!(t.path(r"src\folder-mod\mod.json").exists(), "source left alone");

        let zip = t.path("zipped.zip");
        write_zip(&zip, &[
            ("Zipped Mod/mod.json", r#"{"id":"zipped","name":"Zipped","version":"2.0"}"#),
            ("Zipped Mod/files/Survival/b.lua", "b"),
        ]);
        assert_eq!(peek(&zip).unwrap().manifest.version, "2.0");
        assert!(!t.path(r"smm\mods\zipped").exists(), "peek installs nothing");
        import(&dirs, &zip, false).unwrap();
        assert_eq!(t.read(r"smm\mods\zipped\files\Survival\b.lua"), "b");
        assert!(std::fs::read_dir(dirs.mods()).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with(".import")));
    }

    #[test]
    fn asks_before_replacing_and_rejects_junk() {
        let t = TestDir::new("import-replace");
        let dirs = Dirs { root: t.path("smm") };
        t.write(r"v1\mod.json", r#"{"id":"m","name":"M","version":"1"}"#);
        t.write(r"v2\mod.json", r#"{"id":"m","name":"M","version":"2"}"#);
        import(&dirs, &t.path("v1"), false).unwrap();
        assert!(import(&dirs, &t.path("v2"), false).unwrap_err().to_string().contains("already installed"));
        assert!(import(&dirs, &t.path("v2"), true).unwrap().replaced);
        assert!(t.read(r"smm\mods\m\mod.json").contains("\"2\""));

        // A replaced mod keeps the feed it was installed from (#48).
        t.write(r"smm\mods\m\source.json", r#"{"feed":"https://example.com/m/smm.json"}"#);
        t.write(r"v3\mod.json", r#"{"id":"m","name":"M","version":"3"}"#);
        import(&dirs, &t.path("v3"), true).unwrap();
        assert!(t.read(r"smm\mods\m\mod.json").contains("\"3\""));
        assert_eq!(t.read(r"smm\mods\m\source.json"), r#"{"feed":"https://example.com/m/smm.json"}"#);

        t.write(r"empty\readme.txt", "no mod here");
        assert!(import(&dirs, &t.path("empty"), false).unwrap_err().to_string().contains("No mod.json"));
        let evil = t.path("evil.zip");
        write_zip(&evil, &[("mod.json", r#"{"id":"evil","name":"E"}"#), ("../../outside.txt", "x")]);
        import(&dirs, &evil, false).unwrap();
        assert!(!t.path("outside.txt").exists(), "zip paths can't escape");
    }

    #[test]
    fn delete_removes_the_mod_everywhere() {
        let t = TestDir::new("delete");
        let dirs = Dirs { root: t.path("smm") };
        t.write(r"smm\mods\m\mod.json", r#"{"id":"m","name":"M"}"#);
        let mut p = Profile::new("P").unwrap();
        p.add("m");
        p.add("other");
        p.save(&dirs.profiles()).unwrap();
        delete(&dirs, "m").unwrap();
        assert!(!t.path(r"smm\mods\m").exists());
        assert_eq!(Profile::load(&dirs.profiles(), "P").unwrap().mods, ["other"]);
        assert!(delete(&dirs, "..").is_err());
    }
}
