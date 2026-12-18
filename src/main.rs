//! SMM: Scrap Mechanic Mod Manager.
//!
//! Enables and disables mods without ever changing the real game files: each
//! profile is launched from a hardlinked mirror of the game folder with the
//! mod files in place of the originals.
//!
//! Without arguments it opens the window (`ui`); with arguments it's a
//! command-line tool (`cli`).

#![windows_subsystem = "windows"]

mod baseline;
mod cli;
mod depends;
mod dirs;
mod dll;
mod game;
mod guard;
mod http;
mod icon;
mod images;
mod instance;
mod launch;
mod library;
mod mods;
mod patch;
mod profile;
mod remote;
mod settings;
#[cfg(test)]
mod testdir;
mod ui;
mod update;
mod vdf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        attach_console();
        if let Err(e) = cli::run(&args) {
            eprintln!("{e:#}");
            std::process::exit(1);
        }
        return;
    }
    if let Err(e) = ui::run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

/// The exe is a GUI app, so it has no console of its own: borrow the one it
/// was started from, so command-line output shows up there.
fn attach_console() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}
