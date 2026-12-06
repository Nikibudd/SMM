//! Starting Scrap Mechanic from a built instance.

use crate::dirs::Dirs;
use crate::game::{Game, EXE};
use crate::images::{self, SlotSpec};
use crate::instance;
use anyhow::{bail, Context, Result};

/// Starts the game from the profile's instance, with fresh image slots
/// (see `images`), and next to it `smm watch`, which makes the mods'
/// images while the game runs. Refuses when the shared cache is incomplete:
/// the game would then tell Steam its install is corrupt, and Steam's repair
/// reverts hand-edited game files.
pub fn start(dirs: &Dirs, game: &Game, profile: &str, slots: &[SlotSpec]) -> Result<()> {
    let missing = instance::missing_cache_files(game, dirs)?;
    if !missing.is_empty() {
        bail!("SMM's copy of the game's Cache is missing {} files; build the profile again", missing.len());
    }
    let inst = dirs.instance(profile);
    let exe = inst.join(EXE);
    if !exe.is_file() {
        bail!("Profile {profile:?} isn't built yet");
    }
    images::prepare_slots(&inst, slots)?;
    // Requests left from the last session become PNGs the game sees at start.
    images::convert_instance(&inst);

    let dir = exe.parent().expect("exe has a folder");
    let child = std::process::Command::new(&exe)
        .current_dir(dir)
        .spawn()
        .with_context(|| format!("Couldn't start {}", exe.display()))?;
    let me = std::env::current_exe().context("Couldn't find smm.exe")?;
    std::process::Command::new(me)
        .args(["watch", profile, &child.id().to_string()])
        // Not the caller's console: `smm launch` would wait for it.
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("Started the game, but not SMM's image watcher")?;
    Ok(())
}
