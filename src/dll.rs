//! DLL mods: native mods that hook the game once they're loaded into it
//! (FastPhysics, SM-BetterPaintTool, …). A mod ships them as
//! `files\Release\DLLModules\<name>.dll`, the folder SM-DLL-Injector and the
//! SM Mod Loader load from, so those mods work unchanged.
//!
//! The game loads them itself: in a profile with DLL mods, SMM puts its own
//! small loader (`loader/smm_loader.c`, built by `build.rs`) into the game
//! copy as `Release\vcruntime140_1.dll`, a runtime DLL the game loads at
//! start, with the game's own copy next to it as `vcruntime140_1_orig.dll`
//! (the loader forwards everything there). The loader then loads every DLL
//! in `Release\DLLModules`, in name order, and logs to `Logs\smm-dll.log`.
//! SMM never touches the game's process: loading code into it from outside
//! (0.4.0) got SMM removed by Windows Defender (#37).

use crate::game::Game;
use crate::instance::Plan;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// Where DLL mods go in an instance (and in a mod's `files`).
pub const FOLDER: &str = r"Release\DLLModules";
/// The runtime DLL the loader stands in for, and where the original goes.
pub const PROXY: &str = r"Release\vcruntime140_1.dll";
pub const ORIGINAL: &str = r"Release\vcruntime140_1_orig.dll";
/// Marks the loader's files in a plan (as their "mod").
pub const LOADER_ID: &str = "smm (DLL mod loader)";

#[cfg(windows)]
const LOADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/smm_loader.dll"));
#[cfg(not(windows))]
const LOADER: &[u8] = &[];

/// Whether the plan puts any DLL into the DLL mods folder.
pub fn has_dll_mods(plan: &Plan) -> bool {
    plan.files.keys().any(|rel| {
        rel.parent().is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(FOLDER))
            && rel.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll"))
    })
}

/// Adds the loader to a plan with DLL mods: SMM's loader as the proxy and
/// the game's own runtime DLL as the original. Nothing when the plan has no
/// DLL mods, or a mod brings its own `vcruntime140_1.dll` (a loader of its
/// own, like the SM Mod Loader). The loader is written to `smm_dir\loader`
/// first, only when it changed, so the plan's fingerprint stays the same.
pub fn add_loader(plan: &mut Plan, game: &Game, smm_dir: &Path) -> Result<()> {
    let proxy = PathBuf::from(PROXY);
    if !has_dll_mods(plan) || plan.files.contains_key(&proxy) || LOADER.is_empty() {
        return Ok(());
    }
    let dir = smm_dir.join("loader");
    std::fs::create_dir_all(&dir)?;
    let loader = dir.join("vcruntime140_1.dll");
    if std::fs::read(&loader).ok().as_deref() != Some(LOADER) {
        std::fs::write(&loader, LOADER).with_context(|| format!("Couldn't write {}", loader.display()))?;
    }
    plan.files.insert(proxy, (LOADER_ID.into(), loader));
    plan.files.insert(PathBuf::from(ORIGINAL), (LOADER_ID.into(), game.dir.join(PROXY)));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(t: &crate::testdir::TestDir) -> Game {
        t.write(r"game\Release\vcruntime140_1.dll", "original runtime");
        Game { dir: t.path("game"), build_id: "1".into() }
    }

    #[test]
    #[cfg(windows)]
    fn a_dll_mod_gets_the_loader() {
        let t = crate::testdir::TestDir::new("dll-loader");
        let g = game(&t);
        let mut plan = Plan::default();
        plan.files.insert(PathBuf::from(r"Release\DLLModules\Fast.dll"), ("fast".into(), t.path("fast.dll")));
        plan.files.insert(PathBuf::from(r"Release\DLLModules\Fast.ini"), ("fast".into(), t.path("fast.ini")));
        add_loader(&mut plan, &g, &t.path("smm")).unwrap();
        let (id, loader) = plan.files[&PathBuf::from(PROXY)].clone();
        assert_eq!(id, LOADER_ID);
        assert_eq!(std::fs::read(&loader).unwrap(), LOADER);
        assert_eq!(&LOADER[..2], b"MZ", "a Windows DLL");
        assert_eq!(plan.files[&PathBuf::from(ORIGINAL)].1, g.dir.join(PROXY));
        // Written once: a second build leaves it (and its time) alone.
        let before = std::fs::metadata(&loader).unwrap().modified().unwrap();
        add_loader(&mut plan, &g, &t.path("smm")).unwrap();
        assert_eq!(std::fs::metadata(&loader).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn no_dll_mods_no_loader() {
        let t = crate::testdir::TestDir::new("dll-noloader");
        let g = game(&t);
        let mut plan = Plan::default();
        plan.files.insert(PathBuf::from(r"Survival\Scripts\a.lua"), ("lua".into(), t.path("a.lua")));
        // A DLL elsewhere isn't a DLL mod.
        plan.files.insert(PathBuf::from(r"Release\other.dll"), ("x".into(), t.path("o.dll")));
        add_loader(&mut plan, &g, &t.path("smm")).unwrap();
        assert_eq!(plan.files.len(), 2);
    }

    #[test]
    fn a_mods_own_loader_wins() {
        let t = crate::testdir::TestDir::new("dll-ownloader");
        let g = game(&t);
        let mut plan = Plan::default();
        plan.files.insert(PathBuf::from(r"Release\DLLModules\Fast.dll"), ("fast".into(), t.path("fast.dll")));
        plan.files.insert(PathBuf::from(PROXY), ("smmodloader".into(), t.path("loader.dll")));
        add_loader(&mut plan, &g, &t.path("smm")).unwrap();
        assert_eq!(plan.files[&PathBuf::from(PROXY)].0, "smmodloader");
        assert!(!plan.files.contains_key(&PathBuf::from(ORIGINAL)));
    }
}
