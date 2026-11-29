//! SMM: Scrap Mechanic Mod Manager.
//!
//! Enables and disables mods without ever changing the real game files: each
//! profile is launched from a hardlinked mirror of the game folder with the
//! mod files in place of the originals.
//!
//! Without arguments it opens the window; with arguments it's a command-line
//! tool (see `cli.rs`).

#![windows_subsystem = "windows"]

mod cli;
mod dirs;
mod game;
mod icon;
mod instance;
mod launch;
mod mods;
mod profile;
#[cfg(test)]
mod testdir;
mod vdf;

use eframe::egui;

const SIZE: i32 = 64;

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
    if let Err(e) = window() {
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

fn window() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Scrap Mechanic Mod Manager")
            .with_inner_size([900.0, 600.0])
            .with_icon(egui::IconData {
                rgba: icon::rgba(SIZE, icon::ORANGE),
                width: SIZE as u32,
                height: SIZE as u32,
            }),
        ..Default::default()
    };
    eframe::run_native(
        "Scrap Mechanic Mod Manager",
        options,
        Box::new(|_cc| Ok(Box::new(App))),
    )
}

struct App;

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Scrap Mechanic Mod Manager");
            ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
            ui.label("Use the command line for now: smm status, smm mods, smm launch <profile>.");
        });
    }
}
