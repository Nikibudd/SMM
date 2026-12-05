//! Finding the Scrap Mechanic install through Steam's own files, and
//! checking which processes are running.

use crate::vdf;
use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};

/// Scrap Mechanic's Steam app id.
pub const APP_ID: &str = "387990";
/// The game's exe, relative to the install folder.
pub const EXE: &str = r"Release\ScrapMechanic.exe";

#[derive(Debug, Clone, PartialEq)]
pub struct Game {
    /// The install folder, e.g. `...\steamapps\common\Scrap Mechanic`.
    pub dir: PathBuf,
    /// Steam's build id of the installed version; changes with every update.
    pub build_id: String,
}

/// Finds the game through the Steam install in the registry.
pub fn find() -> Result<Game> {
    let steam = steam_dir().ok_or_else(|| anyhow!("Couldn't find Steam (no SteamPath in the registry)"))?;
    find_in(&steam)
}

/// Finds the game in the Steam libraries listed by the Steam install at `steam`.
pub fn find_in(steam: &Path) -> Result<Game> {
    let list = steam.join(r"steamapps\libraryfolders.vdf");
    let text = std::fs::read_to_string(&list).with_context(|| format!("Couldn't read {}", list.display()))?;
    let root = vdf::parse(&text).map_err(|e| anyhow!("{}: {e}", list.display()))?;
    let mut libraries = vec![steam.to_path_buf()];
    if let Some(folders) = vdf::get(&root, "libraryfolders").and_then(|v| v.as_obj()) {
        for (_, folder) in folders {
            if let Some(path) = folder.as_obj().and_then(|f| vdf::get(f, "path")).and_then(|p| p.as_str()) {
                libraries.push(PathBuf::from(path));
            }
        }
    }
    for library in &libraries {
        let manifest = library.join(format!(r"steamapps\appmanifest_{APP_ID}.acf"));
        let Ok(text) = std::fs::read_to_string(&manifest) else { continue };
        let root = vdf::parse(&text).map_err(|e| anyhow!("{}: {e}", manifest.display()))?;
        let state = vdf::get(&root, "AppState")
            .and_then(|v| v.as_obj())
            .ok_or_else(|| anyhow!("{}: no AppState", manifest.display()))?;
        let field = |key| vdf::get(state, key).and_then(|v| v.as_str()).map(str::to_owned);
        let install = field("installdir").ok_or_else(|| anyhow!("{}: no installdir", manifest.display()))?;
        let dir = library.join(r"steamapps\common").join(install);
        if !dir.join(EXE).is_file() {
            bail!("Scrap Mechanic is listed in {} but {} is missing", library.display(), dir.join(EXE).display());
        }
        return Ok(Game { dir: true_case(&dir), build_id: field("buildid").unwrap_or_default() });
    }
    bail!("Scrap Mechanic isn't installed in any Steam library")
}

/// The path with the casing it has on disk (Steam stores it lower-case).
fn true_case(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(p) => {
            let s = p.to_string_lossy();
            PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
        }
        Err(_) => path.to_path_buf(),
    }
}

#[cfg(windows)]
fn steam_dir() -> Option<PathBuf> {
    use windows::core::w;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Valve\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let chars = (len as usize / 2).saturating_sub(1); // drop the terminating 0
    let path = String::from_utf16_lossy(&buf[..chars.min(buf.len())]);
    Some(PathBuf::from(path.replace('/', "\\")))
}

#[cfg(not(windows))]
fn steam_dir() -> Option<PathBuf> {
    None
}

/// Whether a process with this exe name (e.g. `steam.exe`) is running.
#[cfg(windows)]
pub fn process_running(exe: &str) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };

    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        let mut ok = Process32FirstW(snap, &mut entry).is_ok();
        while ok {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(exe) {
                found = true;
                break;
            }
            ok = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
        found
    }
}

#[cfg(not(windows))]
pub fn process_running(_exe: &str) -> bool {
    false
}

/// Whether the process with this id is still running.
#[cfg(windows)]
pub fn pid_running(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut code = 0u32;
        let running = GetExitCodeProcess(handle, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
        let _ = CloseHandle(handle);
        running
    }
}

#[cfg(not(windows))]
pub fn pid_running(_pid: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    #[test]
    fn finds_the_game_in_a_second_library() {
        let t = TestDir::new("find-game");
        let steam = t.path("Steam");
        let lib = t.path("Library");
        let vdf = format!(
            "\"libraryfolders\"\n{{\n \"0\" {{ \"path\" \"{}\" }}\n \"1\" {{ \"path\" \"{}\" }}\n}}\n",
            steam.display().to_string().replace('\\', "\\\\"),
            lib.display().to_string().replace('\\', "\\\\"),
        );
        t.write(r"Steam\steamapps\libraryfolders.vdf", &vdf);
        t.write(
            r"Library\steamapps\appmanifest_387990.acf",
            "\"AppState\"\n{\n \"appid\" \"387990\"\n \"installdir\" \"Scrap Mechanic\"\n \"buildid\" \"26702088\"\n}\n",
        );
        t.write(r"Library\steamapps\common\Scrap Mechanic\Release\ScrapMechanic.exe", "");

        let game = find_in(&steam).unwrap();
        // Compared in the on-disk form: CI's temp folder is a short 8.3 path.
        assert_eq!(game.dir, true_case(&lib.join(r"steamapps\common\Scrap Mechanic")));
        assert_eq!(game.build_id, "26702088");
    }

    #[test]
    fn true_case_fixes_casing_and_drops_the_verbatim_prefix() {
        let t = TestDir::new("case");
        t.write(r"Some Folder\file.txt", "");
        let lower = PathBuf::from(t.path("some folder").to_string_lossy().to_lowercase());
        let fixed = true_case(&lower);
        assert!(fixed.ends_with("Some Folder"), "{}", fixed.display());
        assert!(!fixed.to_string_lossy().starts_with(r"\\?\"));
        assert!(fixed.is_dir());
    }

    #[test]
    fn reports_a_missing_game() {
        let t = TestDir::new("no-game");
        t.write(r"Steam\steamapps\libraryfolders.vdf", "\"libraryfolders\" { }");
        let err = find_in(&t.path("Steam")).unwrap_err().to_string();
        assert!(err.contains("isn't installed"), "{err}");
    }

    #[test]
    #[ignore = "needs the real Steam install"]
    fn live_find() {
        let game = find().unwrap();
        println!("{game:?}, steam running: {}", process_running("steam.exe"));
    }
}
