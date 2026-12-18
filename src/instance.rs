//! Building a profile's instance: a mirror of the game folder made of
//! hardlinks, with the enabled mods' files in place of the originals.
//!
//! Rules that keep the real install safe (see README):
//! - Nothing is ever written inside the game folder ([`Guard`]).
//! - A hardlinked file is never written to: it is deleted and replaced by a
//!   new file, so the original keeps its data.
//! - `Cache` is a real folder whose big subfolders (Shaders, Textures, ...)
//!   are junctions to SMM's own complete copy of the game's Cache (the game
//!   writes into it, and starting it with an incomplete Cache makes Steam
//!   "repair" the real install). `Cache\Bundle` is copied per instance: its
//!   `core_data.cbo` holds the source of every Lua script and text file, and
//!   the game uses that instead of the files on disk (#11). So when the mod
//!   files change, the instance's `core_data.cbo` is deleted and the game
//!   rebuilds it from the mirror on the next start.
//! - `Logs` is an empty real folder.

use crate::dirs::Dirs;
use crate::game::{Game, EXE};
use crate::mods::Mod;
use crate::profile::Profile;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

/// Top-level game folders that are not hardlinked.
const UNLINKED: [&str; 2] = ["Cache", "Logs"];
/// Remembers how an instance was built, in the instance folder.
const STATE_FILE: &str = ".smm-instance.json";
/// The build id the shared cache was copied from, in the cache folder.
const CACHE_BUILD_FILE: &str = ".smm-build";
/// Lets the exe start outside the Steam folder without a relaunch via Steam.
const STEAM_APPID_FILE: &str = r"Release\steam_appid.txt";
/// Cache subfolders copied into each instance instead of shared.
const PER_INSTANCE_CACHE: [&str; 1] = ["Bundle"];
/// The bundle with the source of every Lua script and text file.
const RAW_BUNDLE: &str = r"Bundle\core_data.cbo";
/// Bumped when the instance layout changes; older instances are rebuilt.
const LAYOUT: u32 = 2;

#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    layout: u32,
    game_dir: PathBuf,
    build_id: String,
    /// Files replaced by mods: path relative to the game folder -> mod id.
    overrides: BTreeMap<PathBuf, String>,
    /// What the mod files were when the instance was last built (path, mod,
    /// size, mtime); a change means the cached bundle is stale.
    #[serde(default)]
    fingerprint: Vec<String>,
}

/// Which mod provides each changed file.
#[derive(Debug, Default)]
pub struct Plan {
    /// Path relative to the game folder -> (mod id, source file).
    pub files: BTreeMap<PathBuf, (String, PathBuf)>,
    /// Files changed by more than one mod -> all of them, in load order
    /// (the last one wins).
    pub conflicts: BTreeMap<PathBuf, Vec<String>>,
    /// Patched files -> (mod id, patch file) in load order (see `patch`).
    pub patches: BTreeMap<PathBuf, Vec<(String, PathBuf)>>,
    /// Files SMM writes itself -> (mod id, contents): mod settings.
    pub generated: BTreeMap<PathBuf, (String, String)>,
}

pub fn plan(profile: &Profile, mods: &[Mod]) -> Result<Plan> {
    let mut plan = Plan::default();
    for id in &profile.enabled() {
        let m = mods
            .iter()
            .find(|m| m.id() == id)
            .ok_or_else(|| anyhow!("Profile {:?} enables {id:?}, which isn't installed", profile.name))?;
        for rel in m.files()? {
            let source = m.files_dir().join(&rel);
            if let Some((previous, _)) = plan.files.insert(rel.clone(), (id.clone(), source)) {
                plan.conflicts.entry(rel).or_insert_with(|| vec![previous]).push(id.clone());
            }
        }
        for (target, rel) in m.patches()? {
            plan.patches.entry(target).or_default().push((id.clone(), m.patches_dir().join(rel)));
        }
        if !m.manifest.settings.is_empty() {
            let values = crate::settings::resolve(&m.manifest.settings, profile.settings.get(id));
            plan.generated.insert(crate::settings::file(id), (id.clone(), crate::settings::render(&values)));
        }
    }
    Ok(plan)
}

/// For a mod's download without SMM: applies the mod's patches to the
/// installed game's files (on top of its own whole files, if it has any)
/// and writes the results to `<mod>\standalone\`, replacing what was there.
/// Returns the files written, relative to `standalone`.
pub fn bake(game: &Game, m: &Mod) -> Result<Vec<PathBuf>> {
    let mut plan = Plan::default();
    for rel in m.files()? {
        let source = m.files_dir().join(&rel);
        plan.files.insert(rel, (m.id().to_string(), source));
    }
    for (target, rel) in m.patches()? {
        plan.patches.entry(target).or_default().push((m.id().to_string(), m.patches_dir().join(rel)));
    }
    let mut patched = apply_patches(game, &plan)?;
    if !m.manifest.settings.is_empty() {
        let values = crate::settings::resolve(&m.manifest.settings, None);
        patched.insert(crate::settings::file(m.id()), (m.id().to_string(), crate::settings::render(&values)));
    }
    let out = m.dir.join("standalone");
    Guard::new(game).check(&std::path::absolute(&out)?)?;
    remove_tree(&out)?;
    for (rel, (_, text)) in &patched {
        let path = out.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, text).with_context(|| format!("Couldn't write {}", path.display()))?;
    }
    Ok(patched.into_keys().collect())
}

/// The patched files' new contents: path -> (mod ids, text). Fails with a
/// clear message when a patch doesn't fit.
pub fn apply_patches(game: &Game, plan: &Plan) -> Result<BTreeMap<PathBuf, (String, String)>> {
    let mut out = BTreeMap::new();
    for (rel, list) in &plan.patches {
        // The file as the game or the mod replacing it has it.
        let (base, mut changed_by) = match plan.files.get(rel) {
            Some((id, source)) => (source.clone(), vec![id.clone()]),
            None => (game.dir.join(rel), Vec::new()),
        };
        if !base.is_file() {
            bail!("Mod {} patches {}, which the game doesn't have", list[0].0, rel.display());
        }
        let bytes = std::fs::read(&base).with_context(|| format!("Couldn't read {}", base.display()))?;
        let mut text = String::from_utf8(bytes).map_err(|_| anyhow!("{} isn't text, so it can't be patched", rel.display()))?;
        for (id, path) in list {
            let patch = crate::patch::Patch::load(path)?;
            text = patch.apply(&text).map_err(|why| {
                let hint = if changed_by.is_empty() {
                    format!("Maybe a game update changed that file: look for a newer version of {id}.")
                } else {
                    format!(
                        "{} changed this file first: switch one of them off or change the load order.",
                        changed_by.join(", ")
                    )
                };
                anyhow!("The patch from {id} for {} doesn't fit: {why}. {hint}", rel.display())
            })?;
            changed_by.push(id.clone());
        }
        let ids = list.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>().join(", ");
        out.insert(rel.clone(), (ids, text));
    }
    Ok(out)
}

#[derive(Debug, Default)]
pub struct Report {
    /// Whether the whole mirror was (re)built.
    pub full: bool,
    pub linked: usize,
    pub overrides: usize,
    /// Files changed by patches.
    pub patched: usize,
    pub cache_copied: usize,
    /// Game files copied instead of linked (see `guard`).
    pub copied: usize,
    /// Whether the instance's raw bundle was reset, so the next start reads
    /// all scripts and text from the files (slower once).
    pub bundle_reset: bool,
    pub conflicts: BTreeMap<PathBuf, Vec<String>>,
}

/// Refuses writes inside the game folder.
pub struct Guard {
    game: String,
}

fn normalized(path: &Path) -> String {
    let mut s = path.to_string_lossy().replace('/', "\\").to_lowercase();
    if !s.ends_with('\\') {
        s.push('\\');
    }
    s
}

impl Guard {
    pub fn new(game: &Game) -> Guard {
        Guard { game: normalized(&game.dir) }
    }

    pub fn check(&self, path: &Path) -> Result<()> {
        if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
            bail!("Refusing to write to {}: not a plain absolute path", path.display());
        }
        if normalized(path).starts_with(&self.game) {
            bail!("Refusing to write inside the game folder: {}", path.display());
        }
        Ok(())
    }
}

/// Hardlinks only work within one drive.
fn same_volume(a: &Path, b: &Path) -> Result<()> {
    let prefix = |p: &Path| match p.components().next() {
        Some(Component::Prefix(prefix)) => Some(prefix.as_os_str().to_string_lossy().to_lowercase()),
        _ => None,
    };
    match (prefix(a), prefix(b)) {
        (Some(x), Some(y)) if x == y => Ok(()),
        _ => bail!(
            "SMM's data folder ({}) must be on the same drive as the game ({})",
            b.display(),
            a.display()
        ),
    }
}

/// Builds (or updates) the instance for `profile`.
pub fn build(game: &Game, dirs: &Dirs, profile: &Profile, mods: &[Mod]) -> Result<Report> {
    crate::depends::check(profile, mods)?;
    let guard = Guard::new(game);
    guard.check(&dirs.root)?;
    same_volume(&game.dir, &dirs.root)?;
    let mut plan = plan(profile, mods)?;
    // DLL mods: SMM's loader and the original runtime DLL (see `dll`).
    crate::dll::add_loader(&mut plan, game, &dirs.root)?;
    // Before anything changes: a patch that doesn't fit keeps the last build.
    let patched = apply_patches(game, &plan)?;
    let mut report = Report { cache_copied: sync_cache(game, dirs, &guard)?, ..Default::default() };

    let inst = dirs.instance(&profile.name);
    guard.check(&inst)?;
    let old = read_state(&inst).filter(|s| {
        s.layout == LAYOUT && s.game_dir == game.dir && s.build_id == game.build_id && inst.join(EXE).is_file()
    });
    let mut overrides: BTreeMap<PathBuf, String> =
        plan.files.iter().map(|(rel, (id, _))| (rel.clone(), id.clone())).collect();
    overrides.extend(patched.iter().map(|(rel, (ids, _))| (rel.clone(), ids.clone())));
    overrides.extend(plan.generated.iter().map(|(rel, (id, _))| (rel.clone(), id.clone())));
    let mut fingerprint = fingerprint(&plan)?;
    // Settings files: their contents (they have no source file to stat).
    fingerprint.extend(plan.generated.iter().map(|(rel, (id, text))| format!("{}|{id}|settings|{:016x}", rel.display(), fnv(text))));
    let old_fingerprint = old.as_ref().map(|s| s.fingerprint.clone());

    match old {
        None => {
            report.full = true;
            if inst.exists() {
                set_aside_saves(game, dirs, &profile.name)?;
                remove_tree(&inst)?;
            }
            report.linked = mirror(&game.dir, &inst, &guard)?;
            make_instance_cache(&inst.join("Cache"), &dirs.cache())?;
            std::fs::create_dir_all(inst.join("Logs"))?;
            put_back_saves(dirs, &profile.name)?;
        }
        Some(old) => {
            // Until this build finishes, every file it may touch counts as
            // changed (and the bundle as stale), so an interrupted build is
            // undone by the next one.
            let mut pending = overrides.clone();
            pending.extend(old.overrides.clone());
            write_state(&inst, game, &pending, &["pending".into()])?;
            for rel in old.overrides.keys() {
                restore(game, &inst, rel, &guard)?;
            }
        }
    }

    // Game files once written through a hardlink (`guard`): real copies.
    for rel in crate::guard::copied(dirs) {
        let original = game.dir.join(&rel);
        if overrides.contains_key(&rel) || !original.is_file() {
            continue;
        }
        replace_with(&inst.join(&rel), &guard, |p| {
            std::fs::copy(&original, p).with_context(|| format!("Couldn't copy {}", original.display()))?;
            Ok(())
        })?;
        report.copied += 1;
    }
    replace_with(&inst.join(STEAM_APPID_FILE), &guard, |p| Ok(std::fs::write(p, crate::game::APP_ID)?))?;
    for (rel, (_, source)) in &plan.files {
        replace_with(&inst.join(rel), &guard, |p| {
            std::fs::copy(source, p).with_context(|| format!("Couldn't copy {}", source.display()))?;
            Ok(())
        })?;
    }
    for (rel, (_, text)) in patched.iter().chain(&plan.generated) {
        replace_with(&inst.join(rel), &guard, |p| {
            std::fs::write(p, text).with_context(|| format!("Couldn't write {}", p.display()))
        })?;
    }
    if old_fingerprint.as_ref() != Some(&fingerprint) {
        reset_raw_bundle(&inst.join("Cache"), &dirs.cache(), overrides.is_empty(), &guard)?;
        report.bundle_reset = true;
    }
    report.overrides = plan.files.len();
    report.patched = patched.len();
    report.conflicts = plan.conflicts;
    write_state(&inst, game, &overrides, &fingerprint)?;
    Ok(report)
}

/// One line per mod file and patch: path, mod, size and modification time.
fn fingerprint(plan: &Plan) -> Result<Vec<String>> {
    let patches = plan.patches.iter().flat_map(|(rel, list)| list.iter().map(move |(id, p)| (rel, (id, p))));
    plan.files
        .iter()
        .map(|(rel, (id, source))| (rel, (id, source)))
        .chain(patches)
        .map(|(rel, (id, source))| {
            let meta = std::fs::metadata(source).with_context(|| format!("Couldn't read {}", source.display()))?;
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            Ok(format!("{}|{id}|{}|{mtime}", rel.display(), meta.len()))
        })
        .collect()
}

/// FNV-1a: a stable hash for the fingerprint.
fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// Makes the instance's `core_data.cbo` match its files: the vanilla one
/// when no mod files are in place, otherwise none, so the game reads the
/// scripts and text from the mirror and writes a new one.
fn reset_raw_bundle(cache: &Path, shared: &Path, vanilla: bool, guard: &Guard) -> Result<()> {
    let bundle = cache.join(RAW_BUNDLE);
    guard.check(&bundle)?;
    if std::fs::symlink_metadata(&bundle).is_ok() {
        std::fs::remove_file(&bundle).with_context(|| format!("Couldn't remove {}", bundle.display()))?;
    }
    let original = shared.join(RAW_BUNDLE);
    if vanilla && original.is_file() {
        std::fs::copy(&original, &bundle)?;
    }
    Ok(())
}

/// Creates an instance's `Cache`: a real folder with `PER_INSTANCE_CACHE`
/// copied from the shared cache and every other subfolder a junction to it.
/// Where junctions can't be made (Wine has no `mklink /J`), the subfolder is
/// built from hardlinks to the shared files instead: still no extra disk
/// space, and `remove_tree` only removes the links.
fn make_instance_cache(cache: &Path, shared: &Path) -> Result<()> {
    std::fs::create_dir_all(cache)?;
    for entry in std::fs::read_dir(shared)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let target = cache.join(&name);
        if PER_INSTANCE_CACHE.iter().any(|p| name.eq_ignore_ascii_case(p)) {
            copy_tree(&entry.path(), &target)?;
        } else if let Err(junction_err) = link_dir(&target, &entry.path()) {
            remove_tree(&target)?;
            mirror_entry(&entry.path(), &target).with_context(|| {
                format!("Couldn't link {} (junction failed: {junction_err:#})", target.display())
            })?;
        }
    }
    Ok(())
}

pub fn copy_tree(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target).with_context(|| format!("Couldn't copy {}", entry.path().display()))?;
        }
    }
    Ok(())
}

fn read_state(inst: &Path) -> Option<State> {
    let text = std::fs::read_to_string(inst.join(STATE_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_state(inst: &Path, game: &Game, overrides: &BTreeMap<PathBuf, String>, fingerprint: &[String]) -> Result<()> {
    let state = State {
        layout: LAYOUT,
        game_dir: game.dir.clone(),
        build_id: game.build_id.clone(),
        overrides: overrides.clone(),
        fingerprint: fingerprint.to_vec(),
    };
    let path = inst.join(STATE_FILE);
    let tmp = inst.join(format!("{STATE_FILE}.tmp"));
    std::fs::write(&tmp, serde_json::to_string_pretty(&state)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

fn is_unlinked_top(name: &std::ffi::OsStr) -> bool {
    UNLINKED.iter().any(|u| name.eq_ignore_ascii_case(u))
}

/// Hardlinks every game file into `dst`, except the `UNLINKED` folders.
fn mirror(src: &Path, dst: &Path, guard: &Guard) -> Result<usize> {
    guard.check(dst)?;
    std::fs::create_dir_all(dst)?;
    let mut count = 0;
    for entry in std::fs::read_dir(src).with_context(|| format!("Couldn't read {}", src.display()))? {
        let entry = entry?;
        if is_unlinked_top(&entry.file_name()) {
            continue;
        }
        count += mirror_entry(&entry.path(), &dst.join(entry.file_name()))?;
    }
    Ok(count)
}

fn mirror_entry(src: &Path, dst: &Path) -> Result<usize> {
    let kind = std::fs::symlink_metadata(src)?.file_type();
    if kind.is_dir() {
        std::fs::create_dir_all(dst)?;
        let mut count = 0;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            count += mirror_entry(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(count)
    } else if kind.is_file() {
        std::fs::hard_link(src, dst).with_context(|| format!("Couldn't hardlink {}", src.display()))?;
        Ok(1)
    } else {
        Ok(0) // links inside the game folder: none expected, skip them
    }
}

/// Deletes whatever is at `path` (never writing through a hardlink) and
/// lets `write` create a new file there.
fn replace_with(path: &Path, guard: &Guard, write: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    guard.check(path)?;
    if std::fs::symlink_metadata(path).is_ok() {
        std::fs::remove_file(path).with_context(|| format!("Couldn't remove {}", path.display()))?;
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    write(path)
}

/// Puts the game's own file back (as a hardlink), or removes a file the
/// game doesn't have.
fn restore(game: &Game, inst: &Path, rel: &Path, guard: &Guard) -> Result<()> {
    let target = inst.join(rel);
    guard.check(&target)?;
    if std::fs::symlink_metadata(&target).is_ok() {
        std::fs::remove_file(&target).with_context(|| format!("Couldn't remove {}", target.display()))?;
    }
    let original = game.dir.join(rel);
    if original.is_file() {
        std::fs::hard_link(&original, &target).with_context(|| format!("Couldn't hardlink {}", original.display()))?;
    }
    Ok(())
}

/// Makes SMM's shared cache a complete copy of the game's `Cache`: copies
/// every file it doesn't have yet (files the game rewrote are kept). After
/// a game update the copy starts over. Returns the number of files copied.
fn sync_cache(game: &Game, dirs: &Dirs, guard: &Guard) -> Result<usize> {
    let cache = dirs.cache();
    guard.check(&cache)?;
    let marker = cache.join(CACHE_BUILD_FILE);
    if let Ok(build) = std::fs::read_to_string(&marker) {
        if build != game.build_id {
            remove_tree(&cache)?;
        }
    }
    std::fs::create_dir_all(&cache)?;
    let mut copied = 0;
    for rel in missing_cache_files(game, dirs)? {
        let dst = cache.join(&rel);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(game.dir.join("Cache").join(&rel), &dst)
            .with_context(|| format!("Couldn't copy Cache\\{}", rel.display()))?;
        copied += 1;
    }
    std::fs::write(&marker, &game.build_id)?;
    Ok(copied)
}

/// Files in the game's `Cache` that SMM's shared cache doesn't have.
pub fn missing_cache_files(game: &Game, dirs: &Dirs) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let src = game.dir.join("Cache");
    if src.is_dir() {
        collect_files(&src, Path::new(""), &mut files)?;
    }
    let cache = dirs.cache();
    files.retain(|rel| !cache.join(rel).is_file());
    Ok(files)
}

fn collect_files(dir: &Path, rel: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let rel = rel.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect_files(&entry.path(), &rel, out)?;
        } else if kind.is_file() {
            out.push(rel);
        }
    }
    Ok(())
}

/// Creates a directory junction at `link` pointing to `target`.
pub fn link_dir(link: &Path, target: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let output = std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .context("Couldn't run mklink")?;
        if !output.status.success() {
            bail!(
                "Couldn't link {} to {}: {}",
                link.display(),
                target.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(target, link)?;
        Ok(())
    }
}

/// Where a full rebuild keeps what mods saved in a game copy (#63).
pub fn kept_dir(dirs: &Dirs, profile: &str) -> PathBuf {
    dirs.instances().join(format!(".kept-{profile}"))
}

/// Files that mods (or the game) wrote into the game copy while playing,
/// like a map mod's images or a mod's saved data: not the game's own files,
/// not the mod files SMM put there, not SMM's own. Relative paths.
fn saved_files(game: &Game, inst: &Path) -> Result<Vec<PathBuf>> {
    fn walk(game: &Game, inst: &Path, rel: &Path, managed: &BTreeSet<PathBuf>, out: &mut Vec<PathBuf>) -> Result<()> {
        for entry in std::fs::read_dir(inst.join(rel))? {
            let entry = entry?;
            let name = entry.file_name();
            let r = rel.join(&name);
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                continue; // junctions (the shared cache)
            }
            if rel.as_os_str().is_empty() && (UNLINKED.iter().any(|u| name.eq_ignore_ascii_case(u)) || name == STATE_FILE) {
                continue;
            }
            if kind.is_dir() {
                walk(game, inst, &r, managed, out)?;
            } else if !managed.contains(&r) && r != Path::new(STEAM_APPID_FILE) && !game.dir.join(&r).exists() {
                out.push(r);
            }
        }
        Ok(())
    }
    let managed: BTreeSet<PathBuf> = read_state(inst).map(|s| s.overrides.into_keys().collect()).unwrap_or_default();
    let mut out = Vec::new();
    if inst.is_dir() {
        walk(game, inst, Path::new(""), &managed, &mut out)?;
    }
    Ok(out)
}

/// Moves what mods saved in the profile's game copy (`saved_files`) to
/// `kept_dir`, before the copy is deleted; `put_back_saves` returns it.
fn set_aside_saves(game: &Game, dirs: &Dirs, profile: &str) -> Result<()> {
    let inst = dirs.instance(profile);
    let kept = kept_dir(dirs, profile);
    for rel in saved_files(game, &inst)? {
        let to = kept.join(&rel);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if to.exists() {
            std::fs::remove_file(&to)?; // left by an interrupted build: this one is newer
        }
        std::fs::rename(inst.join(&rel), &to).with_context(|| format!("Couldn't keep {}", rel.display()))?;
    }
    Ok(())
}

/// Moves the files `set_aside_saves` kept back into the rebuilt game copy
/// (not over a file it has now: a game or mod file of that name wins).
fn put_back_saves(dirs: &Dirs, profile: &str) -> Result<()> {
    fn walk(kept: &Path, inst: &Path, rel: &Path) -> Result<()> {
        for entry in std::fs::read_dir(kept.join(rel))? {
            let entry = entry?;
            let r = rel.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                walk(kept, inst, &r)?;
            } else if !inst.join(&r).exists() {
                if let Some(parent) = inst.join(&r).parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::rename(kept.join(&r), inst.join(&r)).with_context(|| format!("Couldn't put back {}", r.display()))?;
            }
        }
        Ok(())
    }
    let kept = kept_dir(dirs, profile);
    if kept.is_dir() {
        walk(&kept, &dirs.instance(profile), Path::new(""))?;
        remove_tree(&kept)?;
    }
    Ok(())
}

/// REBUILD: deletes the profile's game copy (the next build makes a new
/// one), keeping what mods saved in it for that build.
pub fn remove_keeping_saves(game: &Game, dirs: &Dirs, profile: &str) -> Result<()> {
    set_aside_saves(game, dirs, profile)?;
    remove_tree(&dirs.instance(profile))
}

/// Deletes a folder tree without following links: a junction (like an
/// instance's `Cache`) is removed, its target is left alone.
pub fn remove_tree(path: &Path) -> Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    if meta.file_type().is_symlink() {
        return std::fs::remove_dir(path).or_else(|_| std::fs::remove_file(path)).map_err(Into::into);
    }
    if !meta.is_dir() {
        return std::fs::remove_file(path).map_err(Into::into);
    }
    for entry in std::fs::read_dir(path)? {
        remove_tree(&entry?.path())?;
    }
    std::fs::remove_dir(path).with_context(|| format!("Couldn't remove {}", path.display()))
}

/// Whether two paths are the same file (hardlinks of each other).
#[cfg_attr(not(test), allow(dead_code))] // used by the install guard (#3)
#[cfg(windows)]
pub fn same_file(a: &Path, b: &Path) -> Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};

    let id = |p: &Path| -> Result<(u32, u32, u32)> {
        let file = std::fs::File::open(p).with_context(|| format!("Couldn't open {}", p.display()))?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info)? };
        Ok((info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow))
    };
    Ok(id(a)? == id(b)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    /// A fake game, a mods folder and SMM dirs in one test folder.
    fn setup(t: &TestDir) -> (Game, Dirs) {
        t.write(r"game\Release\ScrapMechanic.exe", "exe");
        t.write(r"game\Data\Scripts\MenuGame.lua", "vanilla menu");
        t.write(r"game\Survival\Scripts\game\SurvivalGame.lua", "vanilla survival");
        t.write(r"game\Cache\Shaders\shaders.sbc", "shaders");
        t.write(r"game\Cache\Bundle\core_data.cbo", "raw bundle");
        t.write(r"game\Cache\Bundle\core_physics.cbo", "physics");
        t.write(r"game\Logs\game-old.log", "old log");
        t.write(r"smm\mods\day\mod.json", r#"{"id":"day","name":"Day"}"#);
        t.write(r"smm\mods\day\files\Data\Scripts\MenuGame.lua", "day menu");
        t.write(r"smm\mods\extra\mod.json", r#"{"id":"extra","name":"Extra"}"#);
        t.write(r"smm\mods\extra\files\Data\Scripts\MenuGame.lua", "extra menu");
        t.write(r"smm\mods\extra\files\Survival\Scripts\new.lua", "new file");
        let game = Game { dir: t.path("game"), build_id: "100".into() };
        (game, Dirs { root: t.path("smm") })
    }

    fn profile(mods: &[&str]) -> Profile {
        Profile { name: "test".into(), mods: mods.iter().map(|m| m.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn builds_a_mirror_with_mod_files() {
        let t = TestDir::new("build");
        let (game, dirs) = setup(&t);
        let mods = crate::mods::list(&dirs.mods()).unwrap();

        let report = build(&game, &dirs, &profile(&["day"]), &mods).unwrap();
        assert!(report.full);
        assert_eq!(report.linked, 3);
        assert_eq!(report.cache_copied, 3);
        assert!(report.bundle_reset);

        let inst = dirs.instance("test");
        assert_eq!(t.read(r"smm\instances\test\Data\Scripts\MenuGame.lua"), "day menu");
        assert_eq!(t.read(r"game\Data\Scripts\MenuGame.lua"), "vanilla menu", "original untouched");
        assert!(same_file(&inst.join(EXE), &game.dir.join(EXE)).unwrap(), "exe is a hardlink");
        assert!(!same_file(&inst.join(r"Data\Scripts\MenuGame.lua"), &game.dir.join(r"Data\Scripts\MenuGame.lua")).unwrap());
        assert_eq!(t.read(r"smm\instances\test\Release\steam_appid.txt"), "387990");
        let is_link = |rel: &str| std::fs::symlink_metadata(inst.join(rel)).unwrap().file_type().is_symlink();
        assert!(!is_link("Cache"), "Cache is a real folder");
        let shares = |rel: &str| same_file(&inst.join(r"Cache").join(rel), &dirs.cache().join(rel)).unwrap();
        assert!(
            is_link(r"Cache\Shaders") || shares(r"Shaders\shaders.sbc"),
            "big cache folders are shared (a junction, or hardlinks where junctions can't be made)"
        );
        assert_eq!(t.read(r"smm\instances\test\Cache\Shaders\shaders.sbc"), "shaders");
        assert!(!is_link(r"Cache\Bundle"), "Bundle is per instance");
        assert_eq!(t.read(r"smm\instances\test\Cache\Bundle\core_physics.cbo"), "physics");
        assert!(!inst.join(r"Cache\Bundle\core_data.cbo").exists(), "stale raw bundle removed");
        assert_eq!(t.read(r"smm\cache\Bundle\core_data.cbo"), "raw bundle", "shared one kept");
        assert!(inst.join("Logs").is_dir());
        assert!(!inst.join(r"Logs\game-old.log").exists(), "Logs isn't mirrored");
        assert!(missing_cache_files(&game, &dirs).unwrap().is_empty());
    }

    #[test]
    fn the_raw_bundle_follows_the_mod_files() {
        let t = TestDir::new("bundle");
        let (game, dirs) = setup(&t);
        let mods = crate::mods::list(&dirs.mods()).unwrap();
        let bundle = dirs.instance("test").join(r"Cache\Bundle\core_data.cbo");

        // No mods: the vanilla bundle.
        build(&game, &dirs, &profile(&[]), &mods).unwrap();
        assert_eq!(std::fs::read_to_string(&bundle).unwrap(), "raw bundle");

        // Mods enabled: gone, then the game writes its own; unchanged mods keep it.
        assert!(build(&game, &dirs, &profile(&["day"]), &mods).unwrap().bundle_reset);
        assert!(!bundle.exists());
        std::fs::write(&bundle, "built by the game").unwrap();
        assert!(!build(&game, &dirs, &profile(&["day"]), &mods).unwrap().bundle_reset);
        assert_eq!(std::fs::read_to_string(&bundle).unwrap(), "built by the game");

        // An edited mod file makes it stale again.
        std::thread::sleep(std::time::Duration::from_millis(20));
        t.write(r"smm\mods\day\files\Data\Scripts\MenuGame.lua", "day menu v2");
        assert!(build(&game, &dirs, &profile(&["day"]), &mods).unwrap().bundle_reset);
        assert!(!bundle.exists());

        // Back to no mods: the vanilla bundle again.
        build(&game, &dirs, &profile(&[]), &mods).unwrap();
        assert_eq!(std::fs::read_to_string(&bundle).unwrap(), "raw bundle");
    }

    #[test]
    fn old_instances_with_a_cache_junction_are_rebuilt() {
        let t = TestDir::new("layout");
        let (game, dirs) = setup(&t);
        let mods = crate::mods::list(&dirs.mods()).unwrap();
        build(&game, &dirs, &profile(&["day"]), &mods).unwrap();
        let state = dirs.instance("test").join(STATE_FILE);
        let text = std::fs::read_to_string(&state).unwrap().replace("\"layout\": 2", "\"layout\": 1");
        std::fs::write(&state, text).unwrap();
        assert!(build(&game, &dirs, &profile(&["day"]), &mods).unwrap().full);
        assert_eq!(t.read(r"smm\cache\Shaders\shaders.sbc"), "shaders", "shared cache survived the rebuild");
    }

    #[test]
    fn a_full_rebuild_keeps_what_mods_saved() {
        let t = TestDir::new("saves");
        let (game, dirs) = setup(&t);
        let mods = crate::mods::list(&dirs.mods()).unwrap();
        build(&game, &dirs, &profile(&["extra"]), &mods).unwrap();
        t.write(r"smm\instances\test\Survival\SmmImages\map_0.png", "my map");
        t.write(r"smm\instances\test\Survival\SmmController\limits.json", "{}");
        t.write(r"smm\instances\test\Logs\game-1.log", "log");

        // A game update: a full rebuild.
        let game = Game { build_id: "101".into(), ..game };
        assert!(build(&game, &dirs, &profile(&["day"]), &mods).unwrap().full);
        assert_eq!(t.read(r"smm\instances\test\Survival\SmmImages\map_0.png"), "my map");
        assert_eq!(t.read(r"smm\instances\test\Survival\SmmController\limits.json"), "{}");
        assert!(!dirs.instance("test").join(r"Survival\Scripts\new.lua").exists(), "a mod file isn't kept");
        assert!(!kept_dir(&dirs, "test").exists());

        // REBUILD: kept until the next build.
        remove_keeping_saves(&game, &dirs, "test").unwrap();
        assert!(!dirs.instance("test").exists());
        assert_eq!(t.read(r"smm\instances\.kept-test\Survival\SmmImages\map_0.png"), "my map");
        build(&game, &dirs, &profile(&["day"]), &mods).unwrap();
        assert_eq!(t.read(r"smm\instances\test\Survival\SmmImages\map_0.png"), "my map");
        assert_eq!(t.read(r"game\Data\Scripts\MenuGame.lua"), "vanilla menu", "original untouched");
    }

    #[test]
    fn files_once_written_through_a_link_are_copied() {
        let t = TestDir::new("copied");
        let (game, dirs) = setup(&t);
        let mods = crate::mods::list(&dirs.mods()).unwrap();
        let inst = dirs.instance("test");
        let survival = r"Survival\Scripts\game\SurvivalGame.lua";
        let menu = r"Data\Scripts\MenuGame.lua";
        build(&game, &dirs, &profile(&[]), &mods).unwrap();
        assert!(same_file(&inst.join(survival), &game.dir.join(survival)).unwrap());

        // `guard` found both changed after a session; one a mod replaces.
        t.write(r"smm\copy-instead.json", r#"["Survival\\Scripts\\game\\SurvivalGame.lua", "Data\\Scripts\\MenuGame.lua", "..\\outside.txt"]"#);
        let report = build(&game, &dirs, &profile(&["day"]), &mods).unwrap();
        assert_eq!(report.copied, 1, "the mod's file stays the mod's");
        assert!(!same_file(&inst.join(survival), &game.dir.join(survival)).unwrap(), "a copy, not a link");
        assert_eq!(t.read(r"smm\instances\test\Survival\Scripts\game\SurvivalGame.lua"), "vanilla survival");
        assert_eq!(t.read(r"smm\instances\test\Data\Scripts\MenuGame.lua"), "day menu");

        // Switching the mod off: the original comes back as a copy too.
        build(&game, &dirs, &profile(&[]), &mods).unwrap();
        assert!(!same_file(&inst.join(menu), &game.dir.join(menu)).unwrap());
        assert_eq!(t.read(r"smm\instances\test\Data\Scripts\MenuGame.lua"), "vanilla menu");
        assert!(!t.path(r"smm\instances\outside.txt").exists());
    }

    #[test]
    fn switching_mods_restores_the_originals() {
        let t = TestDir::new("switch");
        let (game, dirs) = setup(&t);
        let mods = crate::mods::list(&dirs.mods()).unwrap();
        let inst = dirs.instance("test");
        let menu = r"Data\Scripts\MenuGame.lua";

        build(&game, &dirs, &profile(&["day", "extra"]), &mods).unwrap();
        assert_eq!(t.read(r"smm\instances\test\Data\Scripts\MenuGame.lua"), "extra menu", "later mod wins");
        assert!(inst.join(r"Survival\Scripts\new.lua").is_file());

        let report = build(&game, &dirs, &profile(&["day"]), &mods).unwrap();
        assert!(!report.full, "incremental");
        assert_eq!(t.read(r"smm\instances\test\Data\Scripts\MenuGame.lua"), "day menu");
        assert!(!inst.join(r"Survival\Scripts\new.lua").exists(), "file from a disabled mod is gone");

        build(&game, &dirs, &profile(&[]), &mods).unwrap();
        assert!(same_file(&inst.join(menu), &game.dir.join(menu)).unwrap(), "hardlink back");
        assert_eq!(t.read(r"game\Data\Scripts\MenuGame.lua"), "vanilla menu");
    }

    #[test]
    fn switched_off_mods_are_not_applied() {
        let t = TestDir::new("switched-off");
        let (game, dirs) = setup(&t);
        let mods = crate::mods::list(&dirs.mods()).unwrap();
        let mut p = profile(&["day", "extra"]);
        p.set_enabled("extra", false);
        build(&game, &dirs, &p, &mods).unwrap();
        assert_eq!(t.read(r"smm\instances\test\Data\Scripts\MenuGame.lua"), "day menu");
        assert!(!dirs.instance("test").join(r"Survival\Scripts\new.lua").exists());
    }

    #[test]
    fn reports_conflicts() {
        let t = TestDir::new("conflicts");
        let (_, dirs) = setup(&t);
        let mods = crate::mods::list(&dirs.mods()).unwrap();
        let p = plan(&profile(&["day", "extra"]), &mods).unwrap();
        assert_eq!(p.conflicts[Path::new(r"Data\Scripts\MenuGame.lua")], ["day", "extra"]);
        assert_eq!(p.files[Path::new(r"Data\Scripts\MenuGame.lua")].0, "extra");
        assert!(plan(&profile(&["missing"]), &mods).unwrap_err().to_string().contains("isn't installed"));
    }

    #[test]
    fn patches_stack_on_the_game_file_and_on_whole_file_mods() {
        let t = TestDir::new("patches");
        let (game, dirs) = setup(&t);
        t.write(r"game\Survival\Scripts\game\SurvivalGame.lua", "local a = 1\r\nfunction f()\r\nend\r\n");
        let append = |id: &str, line: &str| {
            t.write(&format!(r"smm\mods\{id}\mod.json"), &format!(r#"{{"id":"{id}","name":"{id}"}}"#));
            t.write(
                &format!(r"smm\mods\{id}\patches\Survival\Scripts\game\SurvivalGame.lua.patch.json"),
                &format!(r#"{{ "edits": [ {{ "append": "{line}" }} ] }}"#),
            );
        };
        append("keys", "keys()");
        append("cmds", "cmds()");
        let survival = r"smm\instances\test\Survival\Scripts\game\SurvivalGame.lua";
        let mods = crate::mods::list(&dirs.mods()).unwrap();

        let report = build(&game, &dirs, &profile(&["keys", "cmds"]), &mods).unwrap();
        assert_eq!(report.patched, 1);
        assert!(report.bundle_reset);
        assert_eq!(t.read(survival), "local a = 1\r\nfunction f()\r\nend\r\nkeys()\r\ncmds()\r\n");
        assert_eq!(t.read(r"game\Survival\Scripts\game\SurvivalGame.lua"), "local a = 1\r\nfunction f()\r\nend\r\n");

        // On top of a mod that replaces the whole file.
        t.write(r"smm\mods\whole\mod.json", r#"{"id":"whole","name":"Whole"}"#);
        t.write(r"smm\mods\whole\files\Survival\Scripts\game\SurvivalGame.lua", "local a = 2\r\n");
        let mods = crate::mods::list(&dirs.mods()).unwrap();
        build(&game, &dirs, &profile(&["cmds", "whole"]), &mods).unwrap();
        assert_eq!(t.read(survival), "local a = 2\r\ncmds()\r\n");

        // Switched off: the game's file again.
        build(&game, &dirs, &profile(&[]), &mods).unwrap();
        let rel = r"Survival\Scripts\game\SurvivalGame.lua";
        assert!(same_file(&dirs.instance("test").join(rel), &game.dir.join(rel)).unwrap());
    }

    #[test]
    fn a_patch_that_doesnt_fit_stops_the_build_and_keeps_the_last_one() {
        let t = TestDir::new("patch-conflict");
        let (game, dirs) = setup(&t);
        t.write(r"game\Survival\Scripts\game\SurvivalGame.lua", "local a = 1\n");
        for (id, find, to) in [("first", "local a = 1", "local a = 2"), ("second", "local a = 1", "local a = 3")] {
            t.write(&format!(r"smm\mods\{id}\mod.json"), &format!(r#"{{"id":"{id}","name":"{id}"}}"#));
            t.write(
                &format!(r"smm\mods\{id}\patches\Survival\Scripts\game\SurvivalGame.lua.patch.json"),
                &format!(r#"{{ "edits": [ {{ "find": "{find}", "replace": "{to}" }} ] }}"#),
            );
        }
        let mods = crate::mods::list(&dirs.mods()).unwrap();
        build(&game, &dirs, &profile(&["first"]), &mods).unwrap();
        let survival = r"smm\instances\test\Survival\Scripts\game\SurvivalGame.lua";
        assert_eq!(t.read(survival), "local a = 2\n");

        let err = build(&game, &dirs, &profile(&["first", "second"]), &mods).unwrap_err().to_string();
        assert!(err.contains("The patch from second"), "{err}");
        assert!(err.contains("first changed this file first"), "{err}");
        assert_eq!(t.read(survival), "local a = 2\n", "last build kept");

        // Alone it fits; a game update that changed the lines is named as the likely cause.
        build(&game, &dirs, &profile(&["second"]), &mods).unwrap();
        assert_eq!(t.read(survival), "local a = 3\n");
        t.write(r"game\Survival\Scripts\game\SurvivalGame.lua", "local b = 1\n");
        let err = build(&game, &dirs, &profile(&["second"]), &mods).unwrap_err().to_string();
        assert!(err.contains("game update"), "{err}");
    }

    #[test]
    fn writes_mod_settings_per_profile() {
        let t = TestDir::new("settings");
        let (game, dirs) = setup(&t);
        t.write(
            r"smm\mods\cmds\mod.json",
            r#"{"id":"cmds","name":"Cmds","settings":[
                {"key":"cheats","type":"toggle","default":false},
                {"key":"radius","type":"number","default":50,"min":10,"max":200}]}"#,
        );
        let mods = crate::mods::list(&dirs.mods()).unwrap();
        let file = r"smm\instances\test\Survival\SmmSettings\cmds.json";
        let read = |t: &TestDir| serde_json::from_str::<serde_json::Value>(&t.read(file)).unwrap();

        let mut p = profile(&["cmds"]);
        build(&game, &dirs, &p, &mods).unwrap();
        assert_eq!(read(&t), serde_json::json!({ "cheats": false, "radius": 50 }));

        // A changed setting: the file and the bundle follow.
        let bundle = dirs.instance("test").join(r"Cache\Bundle\core_data.cbo");
        std::fs::write(&bundle, "built by the game").unwrap();
        p.set_setting("cmds", "cheats", serde_json::json!(true), &serde_json::json!(false));
        assert!(build(&game, &dirs, &p, &mods).unwrap().bundle_reset);
        assert_eq!(read(&t), serde_json::json!({ "cheats": true, "radius": 50 }));
        std::fs::write(&bundle, "built by the game").unwrap();
        assert!(!build(&game, &dirs, &p, &mods).unwrap().bundle_reset, "unchanged settings keep the bundle");

        // Back to the default: nothing stored; mod switched off: file gone.
        p.set_setting("cmds", "cheats", serde_json::json!(false), &serde_json::json!(false));
        assert!(p.settings.is_empty());
        p.set_enabled("cmds", false);
        build(&game, &dirs, &p, &mods).unwrap();
        assert!(!t.path(file).exists());

        // The download without SMM gets the defaults.
        let m = mods.iter().find(|m| m.id() == "cmds").unwrap();
        bake(&game, m).unwrap();
        let baked: serde_json::Value = serde_json::from_str(&t.read(r"smm\mods\cmds\standalone\Survival\SmmSettings\cmds.json")).unwrap();
        assert_eq!(baked, serde_json::json!({ "cheats": false, "radius": 50 }));
    }

    #[test]
    fn bakes_a_mods_patches_for_its_download_without_smm() {
        let t = TestDir::new("bake");
        let (game, _) = setup(&t);
        t.write(r"m\mod.json", r#"{"id":"m","name":"M"}"#);
        t.write(r"m\patches\Survival\Scripts\game\SurvivalGame.lua.patch.json", r#"{ "edits": [ { "append": "m()" } ] }"#);
        t.write(r"m\files\Data\Scripts\MenuGame.lua", "own menu");
        t.write(r"m\patches\Data\Scripts\MenuGame.lua.patch.json", r#"{ "edits": [ { "find": "own", "replace": "patched" } ] }"#);
        t.write(r"m\standalone\stale.lua", "old");
        let m = Mod::load(&t.path("m")).unwrap();
        let files = bake(&game, &m).unwrap();
        assert_eq!(files, [PathBuf::from(r"Data\Scripts\MenuGame.lua"), PathBuf::from(r"Survival\Scripts\game\SurvivalGame.lua")]);
        assert_eq!(t.read(r"m\standalone\Survival\Scripts\game\SurvivalGame.lua"), "vanilla survival\nm()\n");
        assert_eq!(t.read(r"m\standalone\Data\Scripts\MenuGame.lua"), "patched menu", "on top of its own file");
        assert!(!t.path(r"m\standalone\stale.lua").exists());
    }

    #[test]
    fn a_game_update_rebuilds_everything() {
        let t = TestDir::new("update");
        let (mut game, dirs) = setup(&t);
        let mods = crate::mods::list(&dirs.mods()).unwrap();
        build(&game, &dirs, &profile(&["day"]), &mods).unwrap();
        // The game rewrote a cache file; an update brings a new one.
        t.write(r"smm\cache\Bundle\core.cbo", "rewritten by the game");
        t.write(r"game\Cache\Bundle\core.cbo", "new bundle");
        t.write(r"game\Data\new.json", "new data");
        game.build_id = "101".into();

        let report = build(&game, &dirs, &profile(&["day"]), &mods).unwrap();
        assert!(report.full);
        assert_eq!(t.read(r"smm\cache\Bundle\core.cbo"), "new bundle", "cache copied again");
        assert_eq!(t.read(r"smm\instances\test\Data\new.json"), "new data");
        assert_eq!(t.read(r"smm\instances\test\Data\Scripts\MenuGame.lua"), "day menu");
    }

    #[test]
    fn never_writes_inside_the_game_folder() {
        let t = TestDir::new("guard");
        let (game, _) = setup(&t);
        let guard = Guard::new(&game);
        assert!(guard.check(&game.dir.join(r"Data\x.lua")).is_err());
        assert!(guard.check(&t.path(r"GAME\Data")).is_err(), "case-insensitive");
        assert!(guard.check(&t.path(r"smm\..\game\Data")).is_err());
        assert!(guard.check(&t.path(r"game-other\x")).is_ok());

        let inside = Dirs { root: game.dir.join("smm") };
        let err = build(&game, &inside, &profile(&[]), &[]).unwrap_err().to_string();
        assert!(err.contains("inside the game folder"), "{err}");
    }

    #[test]
    fn remove_tree_leaves_junction_targets_alone() {
        let t = TestDir::new("remove");
        t.write(r"target\keep.txt", "keep");
        t.write(r"tree\file.txt", "x");
        link_dir(&t.path(r"tree\Cache"), &t.path("target")).unwrap();
        remove_tree(&t.path("tree")).unwrap();
        assert!(!t.path("tree").exists());
        assert_eq!(t.read(r"target\keep.txt"), "keep");
    }

    #[test]
    fn same_volume_check() {
        assert!(same_volume(Path::new(r"C:\Games\SM"), Path::new(r"c:\Users\x\SMM")).is_ok());
        assert!(same_volume(Path::new(r"C:\Games\SM"), Path::new(r"D:\SMM")).is_err());
    }
}
