//! DLL mods: native mods that hook the game once they're loaded into it
//! (FastPhysics, SM-BetterPaintTool, …). A mod ships them as
//! `files\Release\DLLModules\<name>.dll`, the folder SM-DLL-Injector and the
//! SM Mod Loader load from, so those mods work unchanged. Instead of a loader
//! DLL in the game folder, SMM loads them itself: `smm watch`, which runs
//! next to the game, waits until the game has started up and then has the
//! game load each DLL (`LoadLibraryW` on a thread in the game's process).
//! The game started any other way (Steam, the exe) runs without them.

use std::path::{Path, PathBuf};

/// Where DLL mods go in an instance (and in a mod's `files`).
pub const FOLDER: &str = r"Release\DLLModules";
/// How long to wait for the game to finish starting up before loading.
const STARTUP_WAIT_MS: u32 = 60_000;

/// The DLLs in the instance's DLL folder, sorted by name (the load order).
pub fn find(instance: &Path) -> Vec<PathBuf> {
    let mut dlls: Vec<PathBuf> = std::fs::read_dir(instance.join(FOLDER))
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")))
                .collect()
        })
        .unwrap_or_default();
    dlls.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    dlls
}

/// Loads the instance's DLL mods into the game (process `pid`), logging to
/// `Logs\smm-dll.log`. Does nothing without DLL mods.
pub fn load_mods(instance: &Path, pid: u32) {
    let dlls = find(instance);
    if dlls.is_empty() {
        return;
    }
    let log = |line: String| {
        use std::io::Write;
        let dir = instance.join("Logs");
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("smm-dll.log")) {
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let _ = writeln!(f, "[{secs}] {line}");
        }
    };
    log(format!("loading {} DLL mod(s) into the game (pid {pid})", dlls.len()));
    match load_into(pid, &dlls) {
        Ok(results) => {
            for (dll, result) in dlls.iter().zip(results) {
                let name = dll.file_name().unwrap_or_default().to_string_lossy();
                match result {
                    Ok(()) => log(format!("loaded {name}")),
                    Err(e) => log(format!("couldn't load {name}: {e:#}")),
                }
            }
        }
        Err(e) => log(format!("couldn't load DLL mods: {e:#}")),
    }
}

#[cfg(windows)]
fn load_into(pid: u32, dlls: &[PathBuf]) -> anyhow::Result<Vec<anyhow::Result<()>>> {
    use anyhow::{bail, Context};
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{s, w};
    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::Win32::System::Memory::{VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE};
    use windows::Win32::System::Threading::{
        CreateRemoteThread, GetExitCodeThread, OpenProcess, WaitForInputIdle, WaitForSingleObject, PROCESS_CREATE_THREAD,
        PROCESS_QUERY_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
    };

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    unsafe {
        let access = PROCESS_CREATE_THREAD
            | PROCESS_QUERY_INFORMATION
            | PROCESS_VM_OPERATION
            | PROCESS_VM_READ
            | PROCESS_VM_WRITE
            | PROCESS_SYNCHRONIZE;
        let process = Handle(OpenProcess(access, false, pid).context("couldn't open the game's process")?);
        // A thread started before the game's own startup is done can stall
        // it; once its window takes input, loading is safe (and still long
        // before any world, physics or script runs).
        let _ = WaitForInputIdle(process.0, STARTUP_WAIT_MS);
        if !crate::game::pid_running(pid) {
            bail!("the game closed before its DLL mods were loaded");
        }
        // kernel32 is at the same address in every process of a boot.
        let kernel32 = GetModuleHandleW(w!("kernel32.dll")).context("no kernel32")?;
        let load_library = GetProcAddress(kernel32, s!("LoadLibraryW")).context("no LoadLibraryW")?;

        let mut results = Vec::new();
        for dll in dlls {
            results.push((|| -> anyhow::Result<()> {
                let path: Vec<u16> = dll.as_os_str().encode_wide().chain([0]).collect();
                let size = path.len() * 2;
                let remote = VirtualAllocEx(process.0, None, size, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
                if remote.is_null() {
                    bail!("couldn't allocate memory in the game");
                }
                let result = (|| -> anyhow::Result<()> {
                    WriteProcessMemory(process.0, remote, path.as_ptr().cast(), size, None).context("couldn't write the path")?;
                    let thread = Handle(
                        CreateRemoteThread(process.0, None, 0, Some(std::mem::transmute(load_library)), Some(remote), 0, None)
                            .context("couldn't start a thread in the game")?,
                    );
                    if WaitForSingleObject(thread.0, 30_000) != WAIT_OBJECT_0 {
                        bail!("the DLL didn't finish loading within 30 s");
                    }
                    // The thread's exit code is LoadLibraryW's result (cut to
                    // 32 bits): 0 means it failed.
                    let mut code = 0u32;
                    GetExitCodeThread(thread.0, &mut code).context("no result")?;
                    if code == 0 {
                        bail!("the game couldn't load it (a missing dependency, or not a 64-bit DLL?)");
                    }
                    Ok(())
                })();
                let _ = VirtualFreeEx(process.0, remote, 0, MEM_RELEASE);
                result
            })());
        }
        Ok(results)
    }
}

#[cfg(not(windows))]
fn load_into(_pid: u32, _dlls: &[PathBuf]) -> anyhow::Result<Vec<anyhow::Result<()>>> {
    anyhow::bail!("DLL mods only load on Windows")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    #[test]
    fn finds_dlls_in_name_order() {
        let t = TestDir::new("dll-find");
        t.write(r"inst\Release\DLLModules\b.dll", "");
        t.write(r"inst\Release\DLLModules\A.DLL", "");
        t.write(r"inst\Release\DLLModules\A.ini", "");
        t.write(r"inst\Release\DLLModules\sub\c.dll", "");
        let names: Vec<String> =
            find(&t.path("inst")).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["A.DLL", "b.dll"]);
    }

    #[test]
    fn no_folder_no_dlls() {
        let t = TestDir::new("dll-none");
        assert!(find(&t.path("inst")).is_empty());
        // And nothing is logged for a profile without DLL mods.
        load_mods(&t.path("inst"), 0);
        assert!(!t.path(r"inst\Logs\smm-dll.log").exists());
    }

    /// Loads a system DLL into Character Map (a small GUI program) and
    /// checks it's there. Opens a window, so it only runs when asked:
    /// `cargo test -- --ignored loads_into_a_running_program`.
    #[test]
    #[cfg(windows)]
    #[ignore]
    fn loads_into_a_running_program() {
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W, TH32CS_SNAPMODULE,
        };
        let t = TestDir::new("dll-load");
        t.write(r"inst\Release\DLLModules\notes.txt", "");
        std::fs::copy(r"C:\Windows\System32\dbghelp.dll", t.path(r"inst\Release\DLLModules\smmtest.dll")).unwrap();
        let mut child = std::process::Command::new(r"C:\Windows\System32\charmap.exe").spawn().unwrap();
        load_mods(&t.path("inst"), child.id());
        let mut found = false;
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, child.id()).unwrap();
            let mut entry = MODULEENTRY32W { dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32, ..Default::default() };
            let mut ok = Module32FirstW(snap, &mut entry).is_ok();
            while ok {
                let name = String::from_utf16_lossy(&entry.szModule);
                found |= name.trim_end_matches('\0').eq_ignore_ascii_case("smmtest.dll");
                ok = Module32NextW(snap, &mut entry).is_ok();
            }
        }
        let _ = child.kill();
        let log = std::fs::read_to_string(t.path(r"inst\Logs\smm-dll.log")).unwrap();
        assert!(found && log.contains("loaded smmtest.dll"), "{log}");
    }

    #[test]
    #[cfg(windows)]
    fn a_closed_game_is_reported() {
        let t = TestDir::new("dll-closed");
        t.write(r"inst\Release\DLLModules\a.dll", "");
        // A process id that doesn't exist (ids are multiples of 4).
        load_mods(&t.path("inst"), 3);
        let log = std::fs::read_to_string(t.path(r"inst\Logs\smm-dll.log")).unwrap();
        assert!(log.contains("couldn't load DLL mods"), "{log}");
    }
}
