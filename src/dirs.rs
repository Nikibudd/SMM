//! SMM's data folder: `%LOCALAPPDATA%\SMM` for release builds,
//! `%LOCALAPPDATA%\SMM-dev` for every other build (#58), or `SMM_HOME`.
//!
//! ```text
//! mods\<id>\mod.json, files\...   installed mods
//! profiles\<name>.json            enabled mods per profile, in load order
//! instances\<name>\               hardlinked game mirror per profile
//! cache\                          the game's Cache folder, shared by all instances
//! ```

use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Dirs {
    pub root: PathBuf,
}

/// Whether this is a release build: the release workflow (build.yml with a
/// version) sets `SMM_RELEASE=1` at compile time. Every other build is a dev
/// build, with its own data folder and no self-update, so developing SMM
/// never changes the installed one.
pub const RELEASE: bool = match option_env!("SMM_RELEASE") {
    Some(v) => v.len() == 1 && v.as_bytes()[0] == b'1',
    None => false,
};

impl Dirs {
    pub fn from_env() -> Result<Self> {
        if let Some(home) = std::env::var_os("SMM_HOME") {
            return Ok(Dirs { root: PathBuf::from(home) });
        }
        let local = std::env::var_os("LOCALAPPDATA").ok_or_else(|| anyhow!("LOCALAPPDATA isn't set"))?;
        let main = Path::new(&local).join("SMM");
        if RELEASE {
            return Ok(Dirs { root: main });
        }
        let dev = Dirs { root: Path::new(&local).join("SMM-dev") };
        if !dev.root.exists() {
            seed_dev(&dev, &Dirs { root: main })?;
        }
        Ok(dev)
    }

    pub fn mods(&self) -> PathBuf {
        self.root.join("mods")
    }

    pub fn profiles(&self) -> PathBuf {
        self.root.join("profiles")
    }

    pub fn instances(&self) -> PathBuf {
        self.root.join("instances")
    }

    pub fn instance(&self, profile: &str) -> PathBuf {
        self.instances().join(profile)
    }

    pub fn cache(&self) -> PathBuf {
        self.root.join("cache")
    }
}

/// A dev build's first start: a copy of the installed SMM's library and
/// profiles (small), and its game Cache copy linked instead of copied (5 GB).
/// If the game updates, the dev build replaces the link with its own copy
/// (`instance::sync_cache` removes only the link), so the installed SMM's
/// cache is never emptied by a dev build.
fn seed_dev(dev: &Dirs, main: &Dirs) -> Result<()> {
    let tmp = dev.root.with_extension("seeding");
    let _ = crate::instance::remove_tree(&tmp);
    std::fs::create_dir_all(&tmp)?;
    for sub in ["mods", "profiles"] {
        let src = main.root.join(sub);
        if src.is_dir() {
            crate::instance::copy_tree(&src, &tmp.join(sub))?;
        }
    }
    if main.cache().is_dir() {
        // Without the link the first build copies the Cache itself.
        let _ = crate::instance::link_dir(&tmp.join("cache"), &main.cache());
    }
    std::fs::rename(&tmp, &dev.root)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    #[test]
    fn a_dev_data_folder_starts_as_a_copy_with_the_cache_linked() {
        let t = TestDir::new("dev-seed");
        t.write(r"SMM\mods\a\mod.json", "{}");
        t.write(r"SMM\profiles\P.json", "{}");
        t.write(r"SMM\cache\Shaders\x.sbc", "shader");
        t.write(r"SMM\instances\P\big.bin", "not copied");
        let (main, dev) = (Dirs { root: t.path("SMM") }, Dirs { root: t.path("SMM-dev") });
        seed_dev(&dev, &main).unwrap();
        assert_eq!(t.read(r"SMM-dev\mods\a\mod.json"), "{}");
        assert_eq!(t.read(r"SMM-dev\profiles\P.json"), "{}");
        assert!(!t.path(r"SMM-dev\instances").exists());
        assert_eq!(t.read(r"SMM-dev\cache\Shaders\x.sbc"), "shader");
        assert!(std::fs::symlink_metadata(t.path(r"SMM-dev\cache")).unwrap().file_type().is_symlink(), "linked, not copied");
        // Changing the dev copy leaves the installed SMM's alone.
        t.write(r"SMM-dev\profiles\P.json", "changed");
        assert_eq!(t.read(r"SMM\profiles\P.json"), "{}");
        crate::instance::remove_tree(&dev.root).unwrap();
        assert_eq!(t.read(r"SMM\cache\Shaders\x.sbc"), "shader", "removing the dev folder keeps the shared cache");
    }
}
