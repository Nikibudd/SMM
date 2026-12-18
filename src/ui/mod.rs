//! The SMM window, laid out like the Modrinth app and styled like Scrap
//! Mechanic's menus (`skin.rs`):
//!
//! - a sidebar with PROFILES and LIBRARY and the game / Steam status;
//! - Profiles: a card per profile with PLAY (`profiles.rs`);
//! - a profile: its mods (switch on/off, reorder, remove, add) and settings;
//! - Library: the installed mods, import (button or drag and drop), add to
//!   profiles, delete (`library.rs`).

mod library;
mod mod_settings;
mod profiles;
mod skin;

use crate::dirs::Dirs;
use crate::game::{self, Game};
use crate::mods::{self, Mod};
use crate::profile::{self, Profile};
use crate::remote;
use crate::update::{self, Applied};
use crate::{depends, icon, instance};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CornerRadius, CursorIcon, Frame, Margin, Rect, RichText, Sense, Stroke,
    TextureHandle, TextureOptions, Ui, UiBuilder,
};
use serde::{Deserialize, Serialize};
use skin::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const ICON_SIZE: i32 = 64;
const DEFAULT_PROFILE: &str = "Default";
const SIDEBAR_W: f32 = 220.0;

pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(if crate::dirs::RELEASE { "Scrap Mechanic Mod Manager" } else { "Scrap Mechanic Mod Manager (dev)" })
            .with_inner_size([1200.0, 760.0])
            .with_min_inner_size([900.0, 560.0])
            .with_drag_and_drop(true)
            .with_icon(egui::IconData {
                rgba: icon::rgba(ICON_SIZE, icon::ORANGE),
                width: ICON_SIZE as u32,
                height: ICON_SIZE as u32,
            }),
        ..Default::default()
    };
    eframe::run_native("Scrap Mechanic Mod Manager", options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))))
}

/// Window settings kept between runs, in `settings.json`.
#[derive(Default, Serialize, Deserialize)]
struct Settings {
    /// The profile page that was open, if any.
    #[serde(default)]
    profile: Option<String>,
}

#[derive(Clone, PartialEq)]
enum Page {
    Profiles,
    Profile(String),
    /// `Some(profile)`: picking mods to add to that profile.
    Library(Option<String>),
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Content,
    Settings,
}

enum Dialog {
    NewProfile(String),
    DeleteProfile(String),
    RebuildProfile(String),
    DeleteMod(String),
    /// An import whose mod id is already installed (`download`: it came
    /// from a link, so install it with its feed and delete the zip after).
    Replace { path: PathBuf, id: String, name: String, download: Option<remote::Download> },
    /// Paste a mod's link: a feed or a zip (#7).
    AddUrl(String),
    /// A downloaded mod brings native code the installed version didn't have.
    NativeCode { download: remote::Download, name: String, files: Vec<String>, replace: bool },
    /// Pick the profiles a mod is in.
    AddToProfiles(String),
    /// Switching off (or removing) a mod that switched-on mods need.
    NeededBy { profile: String, id: String, by: Vec<String>, remove: bool },
    /// A newer SMM is available: update now (#9).
    Update,
    /// First start after an update: the version we came from.
    Updated(String),
    /// Files in the real game install changed while the game ran (#3).
    InstallChanged(crate::guard::Report),
}

enum Task {
    Progress(String),
    Done(Result<String, String>),
}

struct Toast {
    text: String,
    error: bool,
    at: Instant,
}

pub struct App {
    dirs: Dirs,
    skin: Skin,
    game: Result<Game, String>,
    mods: Vec<Mod>,
    mods_error: Option<String>,
    /// Per mod id: game files it replaces that a game update changed
    /// (`baseline`), checked on reload.
    update_changes: HashMap<String, Vec<PathBuf>>,
    profiles: Vec<Profile>,
    page: Page,
    tab: Tab,
    /// Library: the mod whose details are shown.
    selected_mod: Option<String>,
    search: String,
    /// Profile page: index in the load order of the mod being dragged.
    dragging: Option<usize>,
    rename: String,
    /// Profile settings tab: the mod settings search, the mods whose
    /// settings are open, the mods whose "Advanced settings" are open, and a
    /// mod to scroll to once (the gear on its row).
    settings_search: String,
    settings_open: std::collections::BTreeSet<String>,
    advanced_open: std::collections::BTreeSet<String>,
    settings_scroll: Option<String>,
    dialog: Option<Dialog>,
    /// The profile being launched, and the launch's messages.
    task: Option<(String, Receiver<Task>)>,
    progress: String,
    /// PLAY was pressed but mods it needs are downloading first: launch
    /// this profile once they're in (`poll`).
    launch_after: Option<String>,
    toast: Option<Toast>,
    steam_running: bool,
    game_running: bool,
    last_poll: Instant,
    icons: HashMap<String, Option<TextureHandle>>,
    /// UPDATE NOW was pressed: install as soon as the download is ready.
    applying_update: bool,
    /// The mod being downloaded (ADD FROM URL, or a mod's UPDATE).
    mod_download: Option<ModDownload>,
    /// Downloads waiting their turn: (link, id of the mod it updates).
    mod_queue: Vec<(String, Option<String>)>,
    /// Newer versions named by installed mods' feeds, by mod id.
    mod_updates: HashMap<String, remote::Feed>,
    /// A feed check under way: per mod, its result.
    mod_updates_rx: Option<Receiver<Vec<(String, Result<Option<remote::Feed>, String>)>>>,
    last_mod_check: Instant,
    /// CHECK FOR UPDATES was clicked at this time: once SMM's check and the
    /// mods' feed check are both done, a toast says what they found.
    check_report: Option<std::time::SystemTime>,
    /// Wakes the window from worker threads.
    repaint: egui::Context,
}

/// A mod download under way.
struct ModDownload {
    /// What's shown while it runs (the mod's name or the link).
    what: String,
    /// The installed mod it updates, if it's an update.
    update_of: Option<String>,
    rx: Receiver<Result<remote::Download, String>>,
}

/// How often the feeds of mods installed from a link are checked.
const MOD_CHECK_EVERY: Duration = Duration::from_secs(60);

impl App {
    fn new(ctx: &egui::Context) -> App {
        let dirs = Dirs::from_env().unwrap_or(Dirs { root: PathBuf::from("SMM") });
        // Game copies of profiles deleted while SMM was closing.
        profile::purge_deleted_in_background(&dirs);
        let game = game::find().map_err(|e| format!("{e:#}"));
        let skin = Skin::load(ctx, game.as_ref().ok().map(|g| g.dir.as_path()));
        ctx.all_styles_mut(|style| {
            style.visuals = egui::Visuals::dark();
            style.visuals.selection.bg_fill = SELECTED;
            style.visuals.selection.stroke = Stroke::new(1.0, ACCENT);
            style.visuals.extreme_bg_color = FOOTER;
            style.visuals.widgets.inactive.bg_fill = ROW;
            style.visuals.widgets.inactive.weak_bg_fill = ROW;
            style.visuals.widgets.hovered.weak_bg_fill = ROW_HOVER;
            style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
            style.visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
            style.visuals.window_fill = HEADER;
            style.visuals.window_stroke = Stroke::new(1.0, Color32::from_white_alpha(20));
            style.visuals.panel_fill = Color32::TRANSPARENT;
            style.visuals.override_text_color = Some(TEXT);
            style.spacing.button_padding = vec2(10.0, 6.0);
        });

        let mut app = App {
            dirs,
            skin,
            game,
            mods: Vec::new(),
            mods_error: None,
            update_changes: HashMap::new(),
            profiles: Vec::new(),
            page: Page::Profiles,
            tab: Tab::Content,
            selected_mod: None,
            search: String::new(),
            dragging: None,
            rename: String::new(),
            settings_search: String::new(),
            settings_open: Default::default(),
            advanced_open: Default::default(),
            settings_scroll: None,
            dialog: None,
            task: None,
            progress: String::new(),
            launch_after: None,
            toast: None,
            steam_running: false,
            game_running: false,
            last_poll: Instant::now() - Duration::from_secs(10),
            icons: HashMap::new(),
            applying_update: false,
            mod_download: None,
            mod_queue: Vec::new(),
            mod_updates: HashMap::new(),
            mod_updates_rx: None,
            last_mod_check: Instant::now(),
            check_report: None,
            repaint: ctx.clone(),
        };
        app.reload();
        app.check_mod_updates();
        let repaint = ctx.clone();
        update::init(move || repaint.request_repaint());
        if let Some(previous) = update::note_version(&app.dirs.root) {
            app.dialog = Some(Dialog::Updated(previous));
        }
        let open = std::fs::read_to_string(app.dirs.root.join("settings.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Settings>(&t).ok())
            .and_then(|s| s.profile);
        if let Some(name) = open.filter(|n| app.profile(n).is_some()) {
            app.open_profile(&name);
        }
        app
    }

    /// Re-reads mods and profiles from disk.
    fn reload(&mut self) {
        match mods::list(&self.dirs.mods()) {
            Ok(m) => {
                self.mods = m;
                self.mods_error = None;
            }
            Err(e) => self.mods_error = Some(format!("{e:#}")),
        }
        self.update_changes.clear();
        if let Ok(game) = &self.game {
            for m in &self.mods {
                match crate::baseline::changed_files(game, m) {
                    Ok(files) if !files.is_empty() => {
                        self.update_changes.insert(m.id().to_owned(), files);
                    }
                    _ => {}
                }
            }
        }
        self.icons.clear();
        if profile::list(&self.dirs.profiles()).unwrap_or_default().is_empty() {
            if let Ok(p) = Profile::new(DEFAULT_PROFILE) {
                let _ = p.save(&self.dirs.profiles());
            }
        }
        self.profiles = profile::list(&self.dirs.profiles())
            .unwrap_or_default()
            .iter()
            .filter_map(|n| Profile::load(&self.dirs.profiles(), n).ok())
            .collect();
        // A page for a profile that no longer exists goes back to the list.
        if let Page::Profile(name) | Page::Library(Some(name)) = &self.page {
            if self.profile(name).is_none() {
                self.page = Page::Profiles;
            }
        }
    }

    fn profile(&self, name: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.name == name)
    }

    /// Changes a profile and saves it.
    fn edit_profile(&mut self, name: &str, f: impl FnOnce(&mut Profile)) {
        let dir = self.dirs.profiles();
        let mut error = None;
        if let Some(p) = self.profiles.iter_mut().find(|p| p.name == name) {
            f(p);
            if let Err(e) = p.save(&dir) {
                error = Some(format!("Couldn't save the profile: {e:#}"));
            }
        }
        if let Some(e) = error {
            self.toast(e, true);
        }
    }

    fn open_profile(&mut self, name: &str) {
        self.page = Page::Profile(name.to_owned());
        self.tab = Tab::Content;
        self.search.clear();
        self.settings_search.clear();
        self.settings_open.clear();
        self.advanced_open.clear();
        self.rename = name.to_owned();
        self.save_settings();
    }

    fn go(&mut self, page: Page) {
        if page != self.page {
            self.search.clear();
        }
        self.page = page;
        self.save_settings();
    }

    fn save_settings(&self) {
        let profile = match &self.page {
            Page::Profile(n) => Some(n.clone()),
            _ => None,
        };
        if let Ok(text) = serde_json::to_string_pretty(&Settings { profile }) {
            let _ = std::fs::create_dir_all(&self.dirs.root);
            let _ = std::fs::write(self.dirs.root.join("settings.json"), text);
        }
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toast = Some(Toast { text: text.into(), error, at: Instant::now() });
    }

    fn mod_by_id(&self, id: &str) -> Option<&Mod> {
        self.mods.iter().find(|m| m.id() == id)
    }

    /// How many profiles contain the mod.
    fn used_in(&self, id: &str) -> usize {
        self.profiles.iter().filter(|p| p.contains(id)).count()
    }

    /// The mod's `icon.png`, or SMM's gear.
    fn mod_icon(&mut self, ctx: &egui::Context, m: &Mod) -> Option<TextureHandle> {
        if !self.icons.contains_key(m.id()) {
            let tex = std::fs::read(m.dir.join("icon.png"))
                .ok()
                .and_then(|b| decode_png(&b))
                .map(|img| ctx.load_texture(format!("mod-icon-{}", m.id()), img, TextureOptions::LINEAR));
            self.icons.insert(m.id().to_owned(), tex);
        }
        self.icons.get(m.id()).cloned().flatten().or_else(|| self.skin.icon_mods.clone())
    }

    fn busy(&self) -> bool {
        self.task.is_some()
    }

    fn can_launch(&self) -> bool {
        self.game.is_ok() && !self.busy() && !self.game_running && self.launch_after.is_none()
    }

    /// Mods the profile's switched-on mods need: switches on the installed
    /// ones and downloads the missing or too old ones. Returns whether
    /// downloads were started.
    fn meet_needs(&mut self, name: &str, fetch: bool) -> bool {
        let mods = self.mods.clone();
        let mut on = Vec::new();
        if self.profile(name).is_some_and(|p| !depends::problems(p, &mods).is_empty()) {
            self.edit_profile(name, |p| on = depends::switch_on_needed(p, &mods));
        }
        let fetch = if fetch { self.profile(name).map(|p| depends::profile_fetch(p, &mods)).unwrap_or_default() } else { Vec::new() };
        for f in &fetch {
            self.download_mod(f.url.clone(), f.update.then(|| f.id.clone()));
        }
        let names = |ids: Vec<&String>| ids.iter().map(|id| depends::name(&mods, id)).collect::<Vec<_>>().join(", ");
        let mut msg = Vec::new();
        if !on.is_empty() {
            msg.push(format!("Switched on {}", names(on.iter().collect())));
        }
        if !fetch.is_empty() {
            msg.push(format!("Installing {}", names(fetch.iter().map(|f| &f.id).collect())));
        }
        if !msg.is_empty() {
            self.toast(format!("{}: other mods in \"{name}\" need {}", msg.join(". "), if on.len() + fetch.len() == 1 { "it" } else { "them" }), false);
        }
        !fetch.is_empty()
    }

    /// PLAY: first what the mods need, then `launch_now`.
    fn launch(&mut self, ctx: &egui::Context, name: &str) {
        if self.meet_needs(name, true) {
            self.launch_after = Some(name.to_owned());
            return;
        }
        self.launch_now(ctx, name);
    }

    fn launch_now(&mut self, ctx: &egui::Context, name: &str) {
        // mods that were just downloaded for it
        self.meet_needs(name, false);
        self.refresh_game();
        let Ok(game) = self.game.clone() else { return };
        let Some(profile) = self.profile(name).cloned() else { return };
        let (tx, rx) = mpsc::channel();
        let dirs = self.dirs.clone();
        let mods = self.mods.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let send = |t: Task| {
                let _ = tx.send(t);
                ctx.request_repaint();
            };
            let result = (|| -> anyhow::Result<String> {
                if game::process_running("ScrapMechanic.exe") {
                    anyhow::bail!("Scrap Mechanic is already running. Close it first.");
                }
                if !game::process_running("steam.exe") {
                    anyhow::bail!("Start Steam first: the game needs it.");
                }
                if !instance::missing_cache_files(&game, &dirs)?.is_empty() {
                    send(Task::Progress("COPYING GAME CACHE...".into()));
                } else {
                    send(Task::Progress("PREPARING...".into()));
                }
                let report = instance::build(&game, &dirs, &profile, &mods)?;
                send(Task::Progress("STARTING...".into()));
                let slots = crate::images::slot_specs(mods.iter().filter(|m| profile.is_enabled(m.id())));
                crate::launch::start(&dirs, &game, &profile.name, &slots)?;
                if let Ok(mut p) = Profile::load(&dirs.profiles(), &profile.name) {
                    p.last_played = Some(now_secs());
                    let _ = p.save(&dirs.profiles());
                }
                let mut msg = format!("Started Scrap Mechanic with \"{}\"", profile.name);
                if report.bundle_reset && report.overrides + report.patched > 0 {
                    msg.push_str(". Mods changed, so loading takes a bit longer this time");
                }
                if !report.conflicts.is_empty() {
                    msg.push_str(&format!(" ({} conflicting files)", report.conflicts.len()));
                }
                Ok(msg)
            })();
            send(Task::Done(result.map_err(|e| format!("{e:#}"))));
        });
        self.task = Some((name.to_owned(), rx));
        self.progress = "PREPARING...".into();
    }

    fn poll(&mut self) {
        let mut done = None;
        if let Some((_, rx)) = &self.task {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    Task::Progress(p) => self.progress = p,
                    Task::Done(r) => {
                        done = Some(r);
                        break;
                    }
                }
            }
        }
        if let Some(r) = done {
            self.task = None;
            match r {
                Ok(m) => self.toast(m, false),
                Err(e) => self.toast(e, true),
            }
            self.reload();
            self.last_poll = Instant::now() - Duration::from_secs(10);
        }
        if let Some(dl) = &self.mod_download {
            if let Ok(r) = dl.rx.try_recv() {
                let update_of = dl.update_of.clone();
                self.mod_download = None;
                match r {
                    Ok(d) => self.import_download(d, update_of),
                    Err(e) => self.toast(e, true),
                }
            }
        }
        // Next queued download, once nothing is asking the user anything.
        if self.mod_download.is_none() && self.dialog.is_none() && !self.mod_queue.is_empty() {
            let (url, update_of) = self.mod_queue.remove(0);
            self.start_mod_download(url, update_of);
        }
        // PLAY waited for needed mods: they're in (or failed: then the
        // build says what's missing).
        if self.mod_download.is_none() && self.dialog.is_none() && self.mod_queue.is_empty() {
            if let Some(name) = self.launch_after.take() {
                let ctx = self.repaint.clone();
                self.launch_now(&ctx, &name);
            }
        }
        if let Some(rx) = &self.mod_updates_rx {
            if let Ok(results) = rx.try_recv() {
                self.mod_updates_rx = None;
                for (id, r) in results {
                    match r {
                        // Still newer than what's installed now (it may have
                        // been updated while the check ran).
                        Ok(Some(feed))
                            if self.mod_by_id(&id).is_some_and(|m| remote::newer(&feed.version, &m.manifest.version)) =>
                        {
                            self.mod_updates.insert(id, feed);
                        }
                        Ok(_) => {
                            self.mod_updates.remove(&id);
                        }
                        Err(_) => {} // offline: keep what we knew
                    }
                }
            }
        }
        if self.last_poll.elapsed() > Duration::from_secs(2) {
            self.steam_running = game::process_running("steam.exe");
            self.game_running = game::process_running("ScrapMechanic.exe");
            self.last_poll = Instant::now();
            if !self.busy() {
                self.refresh_game();
            }
            // `smm watch` checked the real install after the game closed
            if self.dialog.is_none() && !self.game_running {
                if let Some(r) = crate::guard::report(&self.dirs) {
                    self.dialog = Some(Dialog::InstallChanged(r));
                }
            }
        }
    }

    /// Finds the game again: Steam may have updated it (a new build id)
    /// since SMM started (#64).
    fn refresh_game(&mut self) {
        let found = game::find().map_err(|e| format!("{e:#}"));
        let changed = match (&found, &self.game) {
            (Ok(a), Ok(b)) => a.build_id != b.build_id || a.dir != b.dir,
            (Ok(_), Err(_)) | (Err(_), Ok(_)) => true,
            (Err(_), Err(_)) => false,
        };
        if changed {
            self.game = found;
            // the game files mods replace may have changed (`baseline`)
            self.reload();
        }
    }

    /// Imports a zip or folder; asks first when it would replace a mod.
    fn import(&mut self, path: PathBuf) {
        match crate::library::peek(&path) {
            Ok(m) if self.mod_by_id(m.id()).is_some() => {
                self.dialog = Some(Dialog::Replace { path, id: m.manifest.id.clone(), name: m.manifest.name.clone(), download: None });
            }
            Ok(_) => self.finish_import(&path, false),
            Err(e) => self.toast(format!("Couldn't import {}: {e:#}", file_name(&path)), true),
        }
    }

    fn finish_import(&mut self, path: &std::path::Path, replace: bool) {
        match crate::library::import(&self.dirs, path, replace) {
            Ok(got) => {
                self.reload();
                self.toast(format!("{} {}", if got.replaced { "Updated" } else { "Installed" }, got.name), false);
                self.selected_mod = Some(got.id);
            }
            Err(e) => self.toast(format!("Couldn't import {}: {e:#}", file_name(path)), true),
        }
    }

    /// Downloads a mod from a link in the background (`update_of`: the id
    /// of the installed mod this updates); `poll` imports it when it's done.
    /// Queued behind a running download, if any.
    fn download_mod(&mut self, url: String, update_of: Option<String>) {
        if self.is_updating(update_of.as_deref()) || self.mod_queue.iter().any(|(u, _)| *u == url) {
            return;
        }
        if self.mod_download.is_some() {
            self.mod_queue.push((url, update_of));
        } else {
            self.start_mod_download(url, update_of);
        }
    }

    fn start_mod_download(&mut self, url: String, update_of: Option<String>) {
        let (tx, rx) = mpsc::channel();
        let ctx = self.repaint.clone();
        let what = update_of.as_deref().and_then(|id| self.mod_by_id(id)).map_or_else(|| url.clone(), |m| m.manifest.name.clone());
        std::thread::spawn(move || {
            let _ = tx.send(remote::download(&url).map_err(|e| format!("{e:#}")));
            ctx.request_repaint();
        });
        self.mod_download = Some(ModDownload { what, update_of, rx });
    }

    /// Downloads and installs the newer version of an installed mod.
    fn update_mod(&mut self, id: &str) {
        if let Some(url) = self.mod_by_id(id).and_then(remote::feed_of) {
            self.download_mod(url, Some(id.to_owned()));
        }
    }

    /// Whether an update of that mod is downloading or queued.
    fn is_updating(&self, id: Option<&str>) -> bool {
        let Some(id) = id else { return false };
        self.mod_download.as_ref().is_some_and(|d| d.update_of.as_deref() == Some(id))
            || self.mod_queue.iter().any(|(_, u)| u.as_deref() == Some(id))
    }

    /// Checks the feeds of the mods installed from one, in the background.
    /// On start, REFRESH and every minute (MOD_CHECK_EVERY).
    fn check_mod_updates(&mut self) {
        self.last_mod_check = Instant::now();
        let installed: Vec<String> = self.mods.iter().map(|m| m.manifest.id.clone()).collect();
        self.mod_updates.retain(|id, _| installed.contains(id));
        if self.mod_updates_rx.is_some() {
            return; // the last check is still running
        }
        let mods: Vec<Mod> = self.mods.iter().filter(|m| remote::feed_of(m).is_some()).cloned().collect();
        if mods.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = self.repaint.clone();
        std::thread::spawn(move || {
            let results: Vec<(String, Result<Option<remote::Feed>, String>)> = mods.iter().map(|m| (m.manifest.id.clone(), remote::check(m).map_err(|e| format!("{e:#}")))).collect();
            let _ = tx.send(results);
            ctx.request_repaint();
        });
        self.mod_updates_rx = Some(rx);
    }

    /// A finished download: checks it, asks where needed, installs it.
    fn import_download(&mut self, d: remote::Download, update_of: Option<String>) {
        let m = match remote::peek(&d) {
            Ok(m) => m,
            Err(e) => {
                d.discard();
                self.toast(format!("Couldn't install it: {e:#}"), true);
                return;
            }
        };
        if let Some(id) = &update_of {
            if id != m.id() {
                d.discard();
                self.toast(format!("The update for {id} contains a different mod ({})", m.id()), true);
                return;
            }
        }
        let old = self.mod_by_id(m.id()).cloned();
        let new_native: Vec<String> = m
            .native
            .iter()
            .filter(|f| old.as_ref().is_none_or(|o| !o.native.contains(f)))
            .map(|f| f.display().to_string())
            .collect();
        let replace = old.is_some();
        if !new_native.is_empty() {
            self.dialog = Some(Dialog::NativeCode { download: d, name: m.manifest.name.clone(), files: new_native, replace });
        } else if replace && update_of.is_none() {
            self.dialog = Some(Dialog::Replace { path: d.zip.clone(), id: m.manifest.id.clone(), name: m.manifest.name.clone(), download: Some(d) });
        } else {
            self.finish_download(&d, replace);
        }
    }

    fn finish_download(&mut self, d: &remote::Download, replace: bool) {
        match remote::install(&self.dirs, d, replace) {
            Ok(got) => {
                self.mod_updates.remove(&got.id);
                self.reload();
                // what it needs and isn't installed (or is too old)
                let fetch = self.mod_by_id(&got.id).map(|m| depends::to_fetch(&m.manifest.depends, &self.mods)).unwrap_or_default();
                for f in &fetch {
                    self.download_mod(f.url.clone(), f.update.then(|| f.id.clone()));
                }
                let from = if !fetch.is_empty() {
                    let names: Vec<String> = fetch.iter().map(|f| depends::name(&self.mods, &f.id)).collect();
                    format!(", installing {} too: it needs {}", names.join(", "), if names.len() == 1 { "it" } else { "them" })
                } else if d.feed.is_some() {
                    ": SMM will offer its updates".to_owned()
                } else {
                    String::new()
                };
                self.toast(format!("{} {}{from}", if got.replaced { "Updated" } else { "Installed" }, got.name), false);
                self.selected_mod = Some(got.id);
            }
            Err(e) => self.toast(format!("Couldn't install it: {e:#}"), true),
        }
    }

    fn pick_and_import(&mut self, folder: bool) {
        let dialog = rfd::FileDialog::new().set_title(if folder { "Import a mod folder" } else { "Import a mod zip" });
        let picked = if folder { dialog.pick_folder() } else { dialog.add_filter("Mod (.zip)", &["zip"]).pick_file() };
        if let Some(path) = picked {
            self.import(path);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.poll();
        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(Duration::from_secs(2));
        self.install_update_when_ready(&ctx);
        self.report_update_check();
        if self.last_mod_check.elapsed() >= MOD_CHECK_EVERY {
            self.check_mod_updates();
        }

        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        for path in dropped {
            self.import(path);
        }

        egui::CentralPanel::default().frame(Frame::NONE).show(ui, |ui| {
            let full = ui.max_rect();
            paint_background(ui, &self.skin, full);

            let side = Rect::from_min_size(full.min, vec2(SIDEBAR_W, full.height()));
            ui.painter().rect_filled(side, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(0x16, 0x18, 0x1B, 235));
            self.sidebar(&mut ui.new_child(UiBuilder::new().max_rect(side.shrink2(vec2(16.0, 20.0)))));

            let backing = Rect::from_min_max(pos2(side.right(), full.top()), full.max);
            ui.painter().rect_filled(backing, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(0x12, 0x14, 0x17, 200));
            let content = Rect::from_min_max(pos2(side.right() + 28.0, full.top() + 24.0), full.max - vec2(28.0, 24.0));
            let mut c = ui.new_child(UiBuilder::new().max_rect(content));
            match self.page.clone() {
                Page::Profiles => self.profiles_page(&mut c, &ctx),
                Page::Profile(name) => self.profile_page(&mut c, &ctx, &name),
                Page::Library(target) => self.library_page(&mut c, &ctx, target.as_deref()),
            }
        });

        // Files dragged over the window.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let rect = ctx.content_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop")));
            painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(170));
            painter.rect_stroke(rect.shrink(40.0), CornerRadius::same(RADIUS), Stroke::new(3.0, ACCENT), egui::StrokeKind::Inside);
            let galley = painter.layout_job(spaced("DROP TO IMPORT MODS", 30.0, 3.0, ACCENT));
            painter.galley(rect.center() - galley.size() / 2.0, galley, ACCENT);
        }

        self.dialogs(&ctx);
        self.toast_area(&ctx);
    }
}

impl App {
    fn sidebar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if let Some(tex) = &self.skin.icon_mods {
                ui.image((tex.id(), vec2(34.0, 34.0)));
            }
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(spaced("SMM", 22.0, 4.0, TEXT));
                    if !crate::dirs::RELEASE {
                        ui.label(spaced("DEV", 13.0, 2.0, ACCENT)).on_hover_text(format!(
                            "A development build: its own data in {}, never updates itself. Your installed SMM isn't touched.",
                            self.dirs.root.display()
                        ));
                    }
                });
                ui.label(RichText::new("Scrap Mechanic Mod Manager").color(MUTED).size(11.0));
            });
        });
        ui.add_space(28.0);

        let on_profiles = matches!(self.page, Page::Profiles | Page::Profile(_));
        if nav_item(ui, "PROFILES", self.profiles.len(), on_profiles).clicked() {
            self.go(Page::Profiles);
        }
        if let Page::Profile(name) = self.page.clone() {
            sub_nav_item(ui, &name);
        }
        ui.add_space(4.0);
        let on_library = matches!(self.page, Page::Library(_));
        if nav_item(ui, "LIBRARY", self.mods.len(), on_library).clicked() {
            self.go(Page::Library(None));
        }

        let bottom = ui.max_rect();
        let status = Rect::from_min_max(pos2(bottom.left(), bottom.bottom() - 200.0), bottom.max);
        let mut s = ui.new_child(UiBuilder::new().max_rect(status).layout(egui::Layout::bottom_up(Align::Min)));
        if crate::dirs::RELEASE {
            s.label(RichText::new(format!("SMM {}", env!("CARGO_PKG_VERSION"))).color(DIM).size(11.0));
        } else {
            s.label(RichText::new(format!("Dev build · data in {}", self.dirs.root.display())).color(DIM).size(11.0));
        }
        self.update_line(&mut s);
        if !self.skin.game_fonts {
            s.label(RichText::new("Game fonts not found: plain look").color(DIM).size(11.0));
        }
        s.add_space(10.0);
        if let Ok(g) = &self.game {
            s.label(RichText::new(g.dir.display().to_string()).color(DIM).size(10.5));
            s.add_space(2.0);
        }
        status_line(&mut s, if self.game_running { "Game running" } else { "Game closed" }, self.game_running, true);
        status_line(&mut s, if self.steam_running { "Steam running" } else { "Steam not running" }, self.steam_running, false);
        match &self.game {
            Ok(g) => status_line(&mut s, &format!("Game build {}", g.build_id), true, false),
            Err(_) => status_line(&mut s, "Game not found", false, false),
        };
    }

    /// Sidebar, above the version: the update state (bottom-up layout, so
    /// the first item is the lowest).
    fn update_line(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        match update::status().state {
            update::State::Available(m) => {
                let w = ui.available_width();
                if gold_button(ui, &self.skin, &format!("UPDATE TO {}", m.version), vec2(w, 36.0), true).clicked() {
                    self.dialog = Some(Dialog::Update);
                }
            }
            update::State::Downloading { done, total, .. } => {
                let pct = if total > 0 { done * 100 / total } else { 0 };
                ui.label(RichText::new(format!("Downloading update {pct}%")).color(ACCENT).size(12.0));
            }
            update::State::Ready { .. } => {
                ui.label(RichText::new("Installing update...").color(ACCENT).size(12.0));
            }
            update::State::Failed { manifest: Some(_), .. } => {
                if profiles::link(ui, "UPDATE FAILED: RETRY").clicked() {
                    self.dialog = Some(Dialog::Update);
                }
            }
            update::State::Checking => {
                ui.label(RichText::new("Checking for updates...").color(DIM).size(11.0));
            }
            state => {
                let smm = match state {
                    update::State::UpToDate => "SMM is up to date",
                    update::State::Failed { .. } => "The last SMM check failed",
                    _ => "Checks for a new SMM version",
                };
                if profiles::link(ui, "CHECK FOR UPDATES").on_hover_text(format!("{smm}. Also checks your mods for updates.")).clicked() {
                    self.check_report = Some(std::time::SystemTime::now());
                    update::check_now();
                    self.check_mod_updates();
                }
            }
        }
    }

    /// After CHECK FOR UPDATES: once SMM's check has finished (or an update
    /// is already downloading) and no mod feed check is running, says what
    /// both found. (A new SMM version also shows as the UPDATE TO button.)
    fn report_update_check(&mut self) {
        let Some(asked) = self.check_report else { return };
        let status = update::status();
        let smm = match &status.state {
            update::State::Checking => return,
            update::State::Downloading { .. } | update::State::Ready { .. } => "An SMM update is on its way.".to_owned(),
            _ if !status.last_checked.is_some_and(|t| t >= asked) => return,
            update::State::Available(m) => format!("SMM {} is available.", m.version),
            update::State::Failed { .. } => "Couldn't check for an SMM update.".to_owned(),
            _ if !crate::dirs::RELEASE => "Dev build: SMM itself isn't updated.".to_owned(),
            _ => "SMM is up to date.".to_owned(),
        };
        if self.mod_updates_rx.is_some() {
            return;
        }
        self.check_report = None;
        let n = self.mod_updates.keys().filter(|id| self.mod_by_id(id).is_some()).count();
        let mods = match n {
            0 => "Your mods are up to date.".to_owned(),
            1 => "1 mod can be updated (Library).".to_owned(),
            n => format!("{n} mods can be updated (Library)."),
        };
        let failed = matches!(status.state, update::State::Failed { .. });
        self.toast(format!("{smm} {mods}"), failed);
    }

    /// After UPDATE NOW: once the download is verified, hand over to it and
    /// close (not while a launch is being prepared).
    fn install_update_when_ready(&mut self, ctx: &egui::Context) {
        if !self.applying_update || self.busy() {
            return;
        }
        match update::status().state {
            update::State::Ready { .. } => {
                self.applying_update = false;
                match update::apply() {
                    Ok(Applied::Installer) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                    Ok(Applied::Replaced) => {
                        let _ = std::process::Command::new(update::exe_path()).spawn();
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    Err(e) => self.toast(format!("Couldn't install the update: {e:#}"), true),
                }
            }
            update::State::Failed { .. } => self.applying_update = false,
            _ => {}
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog.take() else { return };
        let mut keep = true;
        let mut next: Option<Dialog> = None;
        let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Modal::new(egui::Id::unique("smm-dialog"))
            .backdrop_color(Color32::from_black_alpha(170))
            .frame(Frame::new().fill(HEADER).corner_radius(CornerRadius::same(RADIUS)).inner_margin(Margin::same(26)))
            .show(ctx, |ui| {
                ui.set_width(420.0);
                match &dialog {
                    Dialog::NewProfile(name) => {
                        let mut name = name.clone();
                        ui.label(spaced("NEW PROFILE", 20.0, 2.0, TEXT));
                        ui.add_space(14.0);
                        let edit = ui.add(
                            egui::TextEdit::singleline(&mut name)
                                .desired_width(f32::INFINITY)
                                .hint_text("Profile name")
                                .margin(vec2(10.0, 8.0)),
                        );
                        edit.request_focus();
                        ui.add_space(18.0);
                        let (ok, cancel) = dialog_buttons(ui, &self.skin, "CREATE", false);
                        if cancel || esc {
                            keep = false;
                        } else if ok || enter {
                            let name = name.trim().to_owned();
                            match Profile::new(&name) {
                                Ok(_) if self.profile(&name).is_some() => {
                                    self.toast(format!("A profile named \"{name}\" already exists"), true)
                                }
                                Ok(p) => {
                                    let _ = p.save(&self.dirs.profiles());
                                    self.reload();
                                    self.open_profile(&name);
                                    keep = false;
                                }
                                Err(e) => self.toast(format!("{e:#}"), true),
                            }
                        }
                        if keep {
                            next = Some(Dialog::NewProfile(name));
                        }
                    }
                    Dialog::DeleteProfile(name) => {
                        ui.label(spaced("DELETE PROFILE?", 20.0, 2.0, TEXT));
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(format!(
                                "\"{name}\" and its game copy will be deleted. Your mods stay in the library, and your saves aren't touched."
                            ))
                            .color(MUTED)
                            .size(14.0),
                        );
                        ui.add_space(18.0);
                        let (ok, cancel) = dialog_buttons(ui, &self.skin, "DELETE", true);
                        if ok || enter {
                            match profile::delete(&self.dirs, name) {
                                Ok(()) => {
                                    profile::purge_deleted_in_background(&self.dirs);
                                    self.toast(format!("Deleted profile \"{name}\""), false);
                                }
                                Err(e) => self.toast(format!("{e:#}"), true),
                            }
                            self.page = Page::Profiles;
                            self.save_settings();
                            self.reload();
                            keep = false;
                        } else if cancel || esc {
                            keep = false;
                        }
                    }
                    Dialog::RebuildProfile(name) => {
                        ui.label(spaced("REBUILD GAME COPY?", 20.0, 2.0, TEXT));
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(format!(
                                "The game copy of \"{name}\" is deleted and built again on the next launch. What mods saved in it (like map images) is kept. Use this if the game misbehaves with this profile."
                            ))
                            .color(MUTED)
                            .size(14.0),
                        );
                        ui.add_space(18.0);
                        let (ok, cancel) = dialog_buttons(ui, &self.skin, "REBUILD", false);
                        if ok || enter {
                            let removed = match &self.game {
                                Ok(game) => instance::remove_keeping_saves(game, &self.dirs, name),
                                Err(_) => instance::remove_tree(&self.dirs.instance(name)),
                            };
                            match removed {
                                Ok(()) => self.toast("Game copy removed; it's rebuilt on the next launch", false),
                                Err(e) => self.toast(format!("{e:#}"), true),
                            }
                            keep = false;
                        } else if cancel || esc {
                            keep = false;
                        }
                    }
                    Dialog::DeleteMod(id) => {
                        let name = self.mod_by_id(id).map(|m| m.manifest.name.clone()).unwrap_or_else(|| id.clone());
                        let used = self.used_in(id);
                        ui.label(spaced("DELETE MOD?", 20.0, 2.0, TEXT));
                        ui.add_space(12.0);
                        let extra = if used > 0 {
                            format!(" It's also removed from {used} profile{}.", if used == 1 { "" } else { "s" })
                        } else {
                            String::new()
                        };
                        ui.label(RichText::new(format!("\"{name}\" will be deleted from the library.{extra}")).color(MUTED).size(14.0));
                        ui.add_space(18.0);
                        let (ok, cancel) = dialog_buttons(ui, &self.skin, "DELETE", true);
                        if ok || enter {
                            match crate::library::delete(&self.dirs, id) {
                                Ok(()) => self.toast(format!("Deleted {name}"), false),
                                Err(e) => self.toast(format!("{e:#}"), true),
                            }
                            self.selected_mod = None;
                            self.reload();
                            keep = false;
                        } else if cancel || esc {
                            keep = false;
                        }
                    }
                    Dialog::Replace { path, id, name, download } => {
                        ui.label(spaced("REPLACE MOD?", 20.0, 2.0, TEXT));
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(format!(
                                "\"{name}\" ({id}) is already installed. Replace it with {}?",
                                if download.is_some() { "the downloaded one".to_string() } else { format!("the one from {}", file_name(path)) }
                            ))
                            .color(MUTED)
                            .size(14.0),
                        );
                        ui.add_space(18.0);
                        let (ok, cancel) = dialog_buttons(ui, &self.skin, "REPLACE", false);
                        if ok || enter {
                            match download {
                                Some(d) => self.finish_download(&d.clone(), true),
                                None => self.finish_import(&path.clone(), true),
                            }
                            keep = false;
                        } else if cancel || esc {
                            if let Some(d) = download {
                                d.discard();
                            }
                            keep = false;
                        }
                    }
                    Dialog::AddUrl(url) => {
                        let mut url = url.clone();
                        ui.label(spaced("ADD FROM URL", 20.0, 2.0, TEXT));
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(
                                "Paste a mod's link. A mod feed (often smm.json) installs the mod and SMM offers its updates; a link to a .zip installs it once.",
                            )
                            .color(MUTED)
                            .size(13.5),
                        );
                        ui.add_space(12.0);
                        let edit = ui.add(
                            egui::TextEdit::singleline(&mut url)
                                .desired_width(f32::INFINITY)
                                .hint_text("https://...")
                                .margin(vec2(10.0, 8.0)),
                        );
                        edit.request_focus();
                        ui.add_space(18.0);
                        let (ok, cancel) = dialog_buttons(ui, &self.skin, "ADD", false);
                        if cancel || esc {
                            keep = false;
                        } else if ok || enter {
                            let link = url.trim().to_owned();
                            match remote::check_url(&link) {
                                Ok(()) => {
                                    self.download_mod(link, None);
                                    keep = false;
                                }
                                Err(e) => self.toast(format!("{e:#}"), true),
                            }
                        }
                        if keep {
                            next = Some(Dialog::AddUrl(url));
                        }
                    }
                    Dialog::NativeCode { download, name, files, replace } => {
                        ui.label(spaced("NATIVE CODE", 20.0, 2.0, ACCENT));
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(format!(
                                "\"{name}\" {} programs or DLLs. Unlike Lua mods they aren't sandboxed: they run with your rights on this PC. Only install it if you trust where it comes from.",
                                if *replace { "now brings new" } else { "contains" }
                            ))
                            .color(TEXT)
                            .size(14.0),
                        );
                        ui.add_space(8.0);
                        for f in files.iter().take(12) {
                            ui.label(RichText::new(f).color(MUTED).size(12.5));
                        }
                        if files.len() > 12 {
                            ui.label(RichText::new(format!("and {} more", files.len() - 12)).color(MUTED).size(12.5));
                        }
                        ui.add_space(18.0);
                        let (ok, cancel) = dialog_buttons(ui, &self.skin, "INSTALL", true);
                        if ok {
                            self.finish_download(&download.clone(), *replace);
                            keep = false;
                        } else if cancel || esc {
                            download.discard();
                            keep = false;
                        }
                    }
                    Dialog::Update => {
                        ui.label(spaced("UPDATE SMM", 20.0, 2.0, TEXT));
                        ui.add_space(12.0);
                        let state = update::status().state;
                        match &state {
                            update::State::Available(m) | update::State::Failed { manifest: Some(m), .. } => {
                                ui.label(
                                    RichText::new(format!("SMM {} is available. You have {}.", m.version, update::CURRENT))
                                        .color(TEXT)
                                        .size(14.0),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(if update::is_installed() {
                                        "SMM closes and installs the update. Open it again from the Start menu after a few seconds. Your profiles, mods and saves stay as they are."
                                    } else {
                                        "SMM closes, updates and opens again. Your profiles, mods and saves stay as they are."
                                    })
                                        .color(MUTED)
                                        .size(13.5),
                                );
                                if let update::State::Failed { error, .. } = &state {
                                    ui.add_space(8.0);
                                    ui.label(RichText::new(format!("Last try failed: {error}")).color(DANGER).size(13.0));
                                }
                                ui.add_space(10.0);
                                if profiles::link(ui, "WHAT'S NEW").clicked() {
                                    let url = if m.notes_url.is_empty() { update::notes_url(&m.version) } else { m.notes_url.clone() };
                                    open_url(&url);
                                }
                                if self.busy() {
                                    ui.add_space(8.0);
                                    ui.label(RichText::new("Wait until the game has started.").color(MUTED).size(13.0));
                                }
                                ui.add_space(18.0);
                                let (ok, cancel) = dialog_buttons(ui, &self.skin, "UPDATE NOW", false);
                                if (ok || enter) && !self.busy() {
                                    update::start_download();
                                    self.applying_update = true;
                                } else if cancel || esc {
                                    keep = false;
                                }
                            }
                            update::State::Downloading { manifest, done, total } => {
                                ui.label(RichText::new(format!("Downloading SMM {}...", manifest.version)).color(TEXT).size(14.0));
                                ui.add_space(10.0);
                                let share = if *total > 0 { *done as f32 / *total as f32 } else { 0.0 };
                                ui.add(egui::ProgressBar::new(share).show_percentage());
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(if update::is_installed() {
                                        "Then SMM closes to install it: open it again from the Start menu."
                                    } else {
                                        "SMM restarts by itself when it's done."
                                    })
                                    .color(MUTED)
                                    .size(13.0),
                                );
                            }
                            update::State::Ready { .. } => {
                                ui.label(RichText::new("Installing...").color(TEXT).size(14.0));
                            }
                            _ => {
                                ui.label(RichText::new("No update is waiting right now.").color(MUTED).size(14.0));
                                ui.add_space(18.0);
                                let (ok, cancel) = dialog_buttons(ui, &self.skin, "OK", false);
                                if ok || cancel || enter || esc {
                                    keep = false;
                                }
                            }
                        }
                        if keep {
                            next = Some(Dialog::Update);
                        }
                    }
                    Dialog::Updated(previous) => {
                        ui.label(spaced("SMM UPDATED", 20.0, 2.0, TEXT));
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(format!("SMM is now version {} (was {previous}).", update::CURRENT)).color(TEXT).size(14.0),
                        );
                        ui.add_space(10.0);
                        if profiles::link(ui, "WHAT'S NEW").clicked() {
                            open_url(&update::notes_url(update::CURRENT));
                        }
                        ui.add_space(18.0);
                        let w = ui.available_width();
                        if gold_button(ui, &self.skin, "OK", vec2(w.min(140.0), 44.0), true).clicked() || enter || esc {
                            keep = false;
                        }
                    }
                    Dialog::InstallChanged(r) => {
                        ui.label(spaced("GAME INSTALL CHANGED", 20.0, 2.0, TEXT));
                        ui.add_space(12.0);
                        let n = r.files.len();
                        ui.label(
                            RichText::new(format!(
                                "While {} ran, {} in the real game install changed. Profiles link to these files, so something wrote through a link into Steam's copy.",
                                r.profile,
                                if n == 1 { "1 file".to_owned() } else { format!("{n} files") }
                            ))
                            .color(TEXT)
                            .size(14.0),
                        );
                        ui.add_space(8.0);
                        for f in r.files.iter().take(8) {
                            ui.label(RichText::new(f.display().to_string()).color(MUTED).size(13.0).monospace());
                        }
                        if n > 8 {
                            ui.label(RichText::new(format!("and {} more", n - 8)).color(MUTED).size(13.0));
                        }
                        ui.add_space(8.0);
                        ui.label(RichText::new(crate::guard::REPAIR).color(MUTED).size(13.0));
                        ui.add_space(18.0);
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            if gold_button(ui, &self.skin, "OK", vec2(120.0, 44.0), true).clicked() || enter || esc {
                                keep = false;
                            }
                            ui.add_space(8.0);
                            if secondary_button(ui, &self.skin, "VERIFY IN STEAM", vec2(190.0, 40.0), true).clicked() {
                                let _ = std::process::Command::new("explorer").arg("steam://validate/387990").spawn();
                                keep = false;
                            }
                        });
                        if !keep {
                            crate::guard::dismiss(&self.dirs);
                        }
                    }
                    Dialog::NeededBy { profile, id, by, remove } => {
                        let names: Vec<String> = by.iter().map(|b| depends::name(&self.mods, b)).collect();
                        let this = depends::name(&self.mods, id);
                        ui.label(spaced("NEEDED BY OTHER MODS", 20.0, 2.0, TEXT));
                        ui.add_space(12.0);
                        let (verb, them) = if names.len() == 1 { ("needs", "it") } else { ("need", "them") };
                        ui.label(
                            RichText::new(format!(
                                "{} {verb} {this}. {} {this} and switch {them} off too?",
                                names.join(", "),
                                if *remove { "Remove" } else { "Switch off" }
                            ))
                            .color(MUTED)
                            .size(14.0),
                        );
                        ui.add_space(18.0);
                        let (ok, cancel) = dialog_buttons(ui, &self.skin, if *remove { "REMOVE" } else { "SWITCH OFF" }, true);
                        if ok || enter {
                            let (id, by, remove) = (id.clone(), by.clone(), *remove);
                            self.edit_profile(profile, |p| {
                                for b in &by {
                                    p.set_enabled(b, false);
                                }
                                if remove {
                                    p.remove(&id);
                                } else {
                                    p.set_enabled(&id, false);
                                }
                            });
                            keep = false;
                        } else if cancel || esc {
                            keep = false;
                        }
                    }
                    Dialog::AddToProfiles(id) => {
                        let name = self.mod_by_id(id).map(|m| m.manifest.name.clone()).unwrap_or_else(|| id.clone());
                        ui.label(spaced("ADD TO PROFILES", 20.0, 2.0, TEXT));
                        ui.add_space(6.0);
                        ui.label(RichText::new(&name).color(MUTED).size(14.0));
                        ui.add_space(14.0);
                        let names: Vec<String> = self.profiles.iter().map(|p| p.name.clone()).collect();
                        for p in names {
                            let inside = self.profile(&p).is_some_and(|x| x.contains(id));
                            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
                            let fill = if resp.hovered() { ROW_HOVER } else { ROW };
                            ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
                            let check = Rect::from_center_size(pos2(rect.left() + 24.0, rect.center().y), vec2(22.0, 22.0));
                            paint_check(ui, &self.skin, check, inside, resp.hovered());
                            let g = ui.painter().layout_job(spaced(&p.to_uppercase(), 14.0, 1.0, TEXT));
                            ui.painter().galley(pos2(rect.left() + 48.0, rect.center().y - g.size().y / 2.0), g, TEXT);
                            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                let id = id.clone();
                                self.edit_profile(&p, |prof| {
                                    if inside {
                                        prof.remove(&id);
                                    } else {
                                        prof.add(&id);
                                    }
                                });
                                if !inside {
                                    self.meet_needs(&p, true);
                                }
                            }
                            ui.add_space(4.0);
                        }
                        ui.add_space(14.0);
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            if secondary_button(ui, &self.skin, "DONE", vec2(110.0, 38.0), true).clicked() || esc || enter {
                                keep = false;
                            }
                        });
                    }
                }
            });
        if keep {
            self.dialog = Some(next.unwrap_or(dialog));
        }
    }

    fn toast_area(&mut self, ctx: &egui::Context) {
        let Some(t) = &self.toast else { return };
        let life = if t.error { 9.0 } else { 5.0 };
        if t.at.elapsed().as_secs_f32() > life {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        let (text, error) = (t.text.clone(), t.error);
        let width = (ctx.content_rect().width() * 0.45).max(320.0);
        egui::Area::new(egui::Id::unique("smm-toast"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-24.0, -22.0))
            .show(ctx, |ui| {
                Frame::new()
                    .fill(HEADER)
                    .stroke(Stroke::new(1.5, if error { DANGER } else { ACCENT }))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.set_max_width(width);
                        ui.label(RichText::new(text).color(if error { DANGER } else { TEXT }).size(14.0));
                    });
            });
    }
}

/// A sidebar entry.
fn nav_item(ui: &mut Ui, text: &str, count: usize, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    if active || resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(8), if active { SELECTED } else { ROW_HOVER });
    }
    if active {
        let bar = Rect::from_min_size(rect.min + vec2(0.0, 8.0), vec2(4.0, rect.height() - 16.0));
        ui.painter().rect_filled(bar, CornerRadius::same(2), ACCENT);
    }
    let color = if active { ACCENT } else { TEXT };
    let g = ui.painter().layout_job(spaced(text, 15.0, 2.0, color));
    ui.painter().galley(pos2(rect.left() + 16.0, rect.center().y - g.size().y / 2.0), g, color);
    let n = ui.painter().layout_no_wrap(count.to_string(), egui::FontId::proportional(13.0), MUTED);
    ui.painter().galley(pos2(rect.right() - 14.0 - n.size().x, rect.center().y - n.size().y / 2.0), n, MUTED);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn sub_nav_item(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let x = rect.left() + 18.0;
    ui.painter().line_segment([pos2(x, rect.top()), pos2(x, rect.center().y)], Stroke::new(1.5, DIM));
    ui.painter().line_segment([pos2(x, rect.center().y), pos2(x + 10.0, rect.center().y)], Stroke::new(1.5, DIM));
    let g = ui.painter().layout_job(spaced(&truncate(&text.to_uppercase(), 18), 12.0, 1.0, TEXT));
    ui.painter().galley(pos2(x + 16.0, rect.center().y - g.size().y / 2.0), g, TEXT);
}

fn status_line(ui: &mut Ui, text: &str, good: bool, neutral_when_bad: bool) {
    ui.horizontal(|ui| {
        let (dot, _) = ui.allocate_exact_size(vec2(10.0, 16.0), Sense::hover());
        let color = if good {
            Color32::from_rgb(0x6C, 0xD6, 0x7A)
        } else if neutral_when_bad {
            DIM
        } else {
            DANGER
        };
        ui.painter().circle_filled(dot.center(), 4.0, color);
        ui.label(RichText::new(text).color(if good || neutral_when_bad { MUTED } else { DANGER }).size(12.5));
    });
}

/// Confirm / Cancel row for dialogs; returns (confirm, cancel).
/// Opens a web page in the default browser.
fn open_url(url: &str) {
    if url.starts_with("https://") {
        let _ = std::process::Command::new("explorer").arg(url).spawn();
    }
}

fn dialog_buttons(ui: &mut Ui, skin: &Skin, ok: &str, danger: bool) -> (bool, bool) {
    let mut res = (false, false);
    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
        let ok_clicked = if danger {
            danger_button(ui, ok, vec2(130.0, 40.0)).clicked()
        } else {
            gold_button(ui, skin, ok, vec2(140.0, 44.0), true).clicked()
        };
        ui.add_space(8.0);
        let cancel = secondary_button(ui, skin, "CANCEL", vec2(120.0, 40.0), true).clicked();
        res = (ok_clicked, cancel);
    });
    res
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.display().to_string())
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        format!("{}...", s.chars().take(max.saturating_sub(3)).collect::<String>())
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// "just now", "5 min ago", "3 h ago", "yesterday", "2 days ago".
fn ago(secs: u64) -> String {
    let d = now_secs().saturating_sub(secs);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86_399 => format!("{} h ago", d / 3600),
        86_400..=172_799 => "yesterday".into(),
        _ => format!("{} days ago", d / 86_400),
    }
}
