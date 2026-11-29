//! Starting Scrap Mechanic from a built instance.

use crate::dirs::Dirs;
use crate::game::{Game, EXE};
use crate::instance;
use anyhow::{bail, Context, Result};

/// Starts the game from the profile's instance. Refuses when the shared
/// cache is incomplete: the game would then tell Steam its install is
/// corrupt, and Steam's repair reverts hand-edited game files.
pub fn start(dirs: &Dirs, game: &Game, profile: &str) -> Result<()> {
    let missing = instance::missing_cache_files(game, dirs)?;
    if !missing.is_empty() {
        bail!("SMM's copy of the game's Cache is missing {} files; build the profile again", missing.len());
    }
    let exe = dirs.instance(profile).join(EXE);
    if !exe.is_file() {
        bail!("Profile {profile:?} isn't built yet");
    }
    let dir = exe.parent().expect("exe has a folder");
    std::process::Command::new(&exe)
        .current_dir(dir)
        .spawn()
        .with_context(|| format!("Couldn't start {}", exe.display()))?;
    Ok(())
}
