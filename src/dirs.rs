//! SMM's data folder: `%LOCALAPPDATA%\SMM` (or `SMM_HOME`).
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

impl Dirs {
    pub fn from_env() -> Result<Self> {
        if let Some(home) = std::env::var_os("SMM_HOME") {
            return Ok(Dirs { root: PathBuf::from(home) });
        }
        let local = std::env::var_os("LOCALAPPDATA").ok_or_else(|| anyhow!("LOCALAPPDATA isn't set"))?;
        Ok(Dirs { root: Path::new(&local).join("SMM") })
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
