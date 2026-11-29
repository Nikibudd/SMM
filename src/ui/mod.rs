//! The SMM window, styled like Scrap Mechanic's own menus (see `skin.rs`):
//! the installed mods with on/off checkmarks and drag-to-reorder load order,
//! a profile picker, details and conflicts for the selected mod, and the
//! big Launch button.

mod skin;

use crate::dirs::Dirs;
use crate::game::{self, Game};
use crate::mods::{self, Mod};
use crate::profile::{self, Profile};
use crate::{icon, instance};
use eframe::egui::{
    self, pos2, vec2, Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Rect, RichText, ScrollArea,
    Sense, Stroke, StrokeKind, Ui, UiBuilder,
};
use serde::{Deserialize, Serialize};
use skin::*;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const ICON_SIZE: i32 = 64;
const ROW_HEIGHT: f32 = 52.0;
const DEFAULT_PROFILE: &str = "Default";

pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Scrap Mechanic Mod Manager")
            .with_inner_size([1100.0, 700.0])
            .with_min_inner_size([820.0, 520.0])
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
    profile: Option<String>,
}

enum Task {
    Progress(String),
    Done(Result<String, String>),
}

struct App {
    dirs: Dirs,
    skin: Skin,
    game: Result<Game, String>,
    mods: Vec<Mod>,
    mods_error: Option<String>,
    profiles: Vec<String>,
    profile: Profile,
    selected: Option<String>,
    /// Index in the load order of the mod being dragged.
    dragging: Option<usize>,
    new_profile: Option<String>,
    task: Option<Receiver<Task>>,
    status: Option<(String, bool)>,
    steam_running: bool,
    game_running: bool,
    last_poll: Instant,
}

impl App {
    fn new(ctx: &egui::Context) -> App {
        let dirs = Dirs::from_env().unwrap_or(Dirs { root: PathBuf::from("SMM") });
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
            style.visuals.window_fill = HEADER;
            style.visuals.panel_fill = Color32::TRANSPARENT;
            style.visuals.override_text_color = Some(TEXT);
        });

        let mut app = App {
            dirs,
            skin,
            game,
            mods: Vec::new(),
            mods_error: None,
            profiles: Vec::new(),
            profile: Profile::default(),
            selected: None,
            dragging: None,
            new_profile: None,
            task: None,
            status: None,
            steam_running: false,
            game_running: false,
            last_poll: Instant::now() - Duration::from_secs(10),
        };
        app.reload();
        app
    }

    fn settings_path(&self) -> PathBuf {
        self.dirs.root.join("settings.json")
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
        self.profiles = profile::list(&self.dirs.profiles()).unwrap_or_default();
        if self.profiles.is_empty() {
            if let Ok(p) = Profile::new(DEFAULT_PROFILE) {
                let _ = p.save(&self.dirs.profiles());
                self.profiles.push(p.name);
            }
        }
        let wanted = std::fs::read_to_string(self.settings_path())
            .ok()
            .and_then(|t| serde_json::from_str::<Settings>(&t).ok())
            .and_then(|s| s.profile)
            .filter(|p| self.profiles.contains(p))
            .unwrap_or_else(|| self.profiles[0].clone());
        self.switch_profile(&wanted);
    }

    fn switch_profile(&mut self, name: &str) {
        if let Ok(p) = Profile::load(&self.dirs.profiles(), name) {
            self.profile = p;
            let settings = Settings { profile: Some(name.to_owned()) };
            if let Ok(text) = serde_json::to_string_pretty(&settings) {
                let _ = std::fs::create_dir_all(&self.dirs.root);
                let _ = std::fs::write(self.settings_path(), text);
            }
        }
    }

    fn save_profile(&mut self) {
        if let Err(e) = self.profile.save(&self.dirs.profiles()) {
            self.status = Some((format!("Couldn't save the profile: {e:#}"), true));
        }
    }

    fn busy(&self) -> bool {
        self.task.is_some()
    }

    /// Enabled mods in load order, then the others by name.
    fn ordered_mods(&self) -> Vec<(usize, Option<usize>)> {
        let mut out: Vec<(usize, Option<usize>)> = Vec::new();
        for (pos, id) in self.profile.mods.iter().enumerate() {
            if let Some(i) = self.mods.iter().position(|m| m.id() == id) {
                out.push((i, Some(pos)));
            }
        }
        let mut rest: Vec<usize> =
            (0..self.mods.len()).filter(|&i| !self.profile.mods.iter().any(|id| id == self.mods[i].id())).collect();
        rest.sort_by_key(|&i| self.mods[i].manifest.name.to_lowercase());
        out.extend(rest.into_iter().map(|i| (i, None)));
        out
    }

    fn conflicts(&self) -> BTreeMap<PathBuf, Vec<String>> {
        instance::plan(&self.profile, &self.mods).map(|p| p.conflicts).unwrap_or_default()
    }

    fn launch(&mut self, ctx: &egui::Context) {
        let Ok(game) = self.game.clone() else { return };
        let (tx, rx) = mpsc::channel();
        let dirs = self.dirs.clone();
        let profile = self.profile.clone();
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
                    send(Task::Progress("BUILDING...".into()));
                }
                let report = instance::build(&game, &dirs, &profile, &mods)?;
                send(Task::Progress("STARTING...".into()));
                crate::launch::start(&dirs, &game, &profile.name)?;
                let mut msg = format!("Started Scrap Mechanic with profile \"{}\"", profile.name);
                if report.bundle_reset && report.overrides > 0 {
                    msg.push_str(". Mods changed, so loading takes a bit longer this time.");
                }
                Ok(msg)
            })();
            send(Task::Done(result.map_err(|e| format!("{e:#}"))));
        });
        self.task = Some(rx);
        self.status = Some(("Preparing...".into(), false));
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.task {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    Task::Progress(p) => self.status = Some((p, false)),
                    Task::Done(r) => {
                        self.status = Some(match r {
                            Ok(m) => (m, false),
                            Err(e) => (e, true),
                        });
                        self.task = None;
                        self.last_poll = Instant::now() - Duration::from_secs(10);
                        break;
                    }
                }
            }
        }
        if self.last_poll.elapsed() > Duration::from_secs(2) {
            self.steam_running = game::process_running("steam.exe");
            self.game_running = game::process_running("ScrapMechanic.exe");
            self.last_poll = Instant::now();
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.poll();
        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(Duration::from_secs(2));
        egui::CentralPanel::default().frame(Frame::NONE).show(ui, |ui| {
            let full = ui.max_rect();
            paint_background(ui, &self.skin, full);
            let area = full.shrink2(vec2(28.0, 22.0));

            let top = Rect::from_min_size(area.min, vec2(area.width(), 44.0));
            self.top_bar(&mut ui.new_child(UiBuilder::new().max_rect(top)));

            let status_h = 30.0;
            let body = Rect::from_min_max(pos2(area.left(), top.bottom() + 14.0), pos2(area.right(), area.bottom() - status_h - 8.0));
            let details_w = (body.width() * 0.34).clamp(280.0, 380.0);
            let list_rect = Rect::from_min_max(body.min, pos2(body.right() - details_w - 16.0, body.bottom()));
            let details_rect = Rect::from_min_max(pos2(list_rect.right() + 16.0, body.top()), body.max);
            self.mods_panel(&mut ui.new_child(UiBuilder::new().max_rect(list_rect)), list_rect);
            self.details_panel(&mut ui.new_child(UiBuilder::new().max_rect(details_rect)), details_rect, &ctx);

            let status = Rect::from_min_max(pos2(area.left(), area.bottom() - status_h), area.max);
            self.status_bar(&mut ui.new_child(UiBuilder::new().max_rect(status)));
        });
    }
}

impl App {
    fn top_bar(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            ui.label(spaced("SCRAP MECHANIC", 26.0, 3.0, TEXT));
            ui.add_space(10.0);
            ui.label(spaced("MOD MANAGER", 26.0, 3.0, ACCENT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                chip(ui, if self.steam_running { "STEAM RUNNING" } else { "STEAM NOT RUNNING" }, self.steam_running);
                ui.add_space(8.0);
                match &self.game {
                    Ok(g) => chip(ui, &format!("GAME BUILD {}", g.build_id), true),
                    Err(_) => chip(ui, "GAME NOT FOUND", false),
                }
                if self.game_running {
                    ui.add_space(8.0);
                    chip(ui, "GAME RUNNING", true);
                }
            });
        });
    }

    fn mods_panel(&mut self, ui: &mut Ui, rect: Rect) {
        let r = CornerRadius::same(RADIUS);
        ui.painter().rect_filled(rect, r, PANEL);
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), 64.0));
        ui.painter().rect_filled(header, CornerRadius { nw: RADIUS, ne: RADIUS, sw: 0, se: 0 }, HEADER);
        let footer = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 70.0), rect.max);
        ui.painter().rect_filled(footer, CornerRadius { nw: 0, ne: 0, sw: RADIUS, se: RADIUS }, FOOTER);

        // Header: icon + MODS, counts, refresh.
        let mut h = ui.new_child(UiBuilder::new().max_rect(header.shrink2(vec2(22.0, 0.0))));
        h.horizontal_centered(|ui| {
            if let Some(tex) = &self.skin.icon_mods {
                ui.image((tex.id(), vec2(26.0, 26.0)));
                ui.add_space(6.0);
            }
            ui.label(spaced("MODS", 22.0, 3.0, TEXT));
            ui.add_space(10.0);
            let enabled = self.profile.mods.len();
            ui.label(RichText::new(format!("{enabled} of {} enabled", self.mods.len())).color(MUTED).size(14.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if secondary_button(ui, &self.skin, "REFRESH", vec2(110.0, 34.0), !self.busy()).clicked() {
                    self.reload();
                }
                if secondary_button(ui, &self.skin, "OPEN FOLDER", vec2(140.0, 34.0), true).clicked() {
                    let _ = std::fs::create_dir_all(self.dirs.mods());
                    let _ = std::process::Command::new("explorer").arg(self.dirs.mods()).spawn();
                }
            });
        });

        // The list.
        let list = Rect::from_min_max(pos2(rect.left() + 16.0, header.bottom() + 12.0), pos2(rect.right() - 16.0, footer.top() - 10.0));
        let mut l = ui.new_child(UiBuilder::new().max_rect(list));
        if let Some(e) = &self.mods_error {
            l.label(RichText::new(e).color(DANGER));
        } else if self.mods.is_empty() {
            l.add_space(20.0);
            l.vertical_centered(|ui| {
                ui.label(spaced("NO MODS YET", 18.0, 2.0, MUTED));
                ui.add_space(6.0);
                ui.label(RichText::new(format!("Put mods in {}", self.dirs.mods().display())).color(MUTED));
            });
        } else {
            self.mod_rows(&mut l);
        }

        // Footer: profile picker.
        let mut f = ui.new_child(UiBuilder::new().max_rect(footer.shrink2(vec2(18.0, 0.0))));
        f.horizontal_centered(|ui| self.profile_bar(ui));
    }

    fn mod_rows(&mut self, ui: &mut Ui) {
        let rows = self.ordered_mods();
        let conflicts = self.conflicts();
        let conflicted: Vec<&String> = conflicts.values().flatten().collect();
        let mut toggle: Option<String> = None;
        let mut drop_at: Option<(usize, usize)> = None;
        let mut row_rects: Vec<(Rect, Option<usize>)> = Vec::new();
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let released = ui.input(|i| i.pointer.any_released());

        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (i, pos) in &rows {
                let m = &self.mods[*i];
                let id = m.id().to_owned();
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
                row_rects.push((rect, *pos));
                let selected = self.selected.as_deref() == Some(id.as_str());
                let enabled = pos.is_some();
                let fill = if selected { SELECTED } else if resp.hovered() { ROW_HOVER } else { ROW };
                ui.painter().rect_filled(rect, CornerRadius::same(4), fill);
                if selected {
                    ui.painter().rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.5, ACCENT), StrokeKind::Inside);
                }

                // Drag handle (enabled mods only: they have a load order).
                let mut x = rect.left() + 10.0;
                if let Some(p) = pos {
                    let handle = Rect::from_min_size(pos2(x, rect.top()), vec2(22.0, rect.height()));
                    let h = ui.interact(handle, ui.scope_id().with(("drag", &id)), Sense::drag()).on_hover_cursor(CursorIcon::Grab);
                    if h.drag_started() {
                        self.dragging = Some(*p);
                    }
                    let c = if h.hovered() || self.dragging == Some(*p) { ACCENT } else { DIM };
                    for k in 0..3 {
                        let y = rect.center().y - 6.0 + k as f32 * 6.0;
                        ui.painter().line_segment([pos2(x + 4.0, y), pos2(x + 18.0, y)], Stroke::new(2.0, c));
                    }
                    let n = ui.painter().layout_no_wrap(format!("{}", p + 1), egui::FontId::proportional(12.0), MUTED);
                    ui.painter().galley(pos2(x + 26.0, rect.center().y - n.size().y / 2.0), n, MUTED);
                }
                x += 48.0;

                // Checkmark.
                let check = Rect::from_center_size(pos2(x + 12.0, rect.center().y), vec2(24.0, 24.0));
                let c = ui.interact(check.expand(6.0), ui.scope_id().with(("check", &id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                paint_check(ui, &self.skin, check, enabled, c.hovered());
                if c.clicked() {
                    toggle = Some(id.clone());
                }
                x += 40.0;

                // Name, version/author, conflict marker.
                let name_color = if selected { ACCENT } else if enabled { TEXT } else { MUTED };
                let name = ui.painter().layout_job(spaced(&m.manifest.name.to_uppercase(), 15.0, 1.0, name_color));
                ui.painter().galley(pos2(x, rect.center().y - name.size().y / 2.0), name, name_color);
                let mut right = vec![];
                if !m.manifest.version.is_empty() {
                    right.push(format!("v{}", m.manifest.version));
                }
                if !m.manifest.author.is_empty() {
                    right.push(m.manifest.author.clone());
                }
                let meta = ui.painter().layout_no_wrap(right.join("  ·  "), egui::FontId::proportional(13.0), MUTED);
                let mut mx = rect.right() - 16.0 - meta.size().x;
                ui.painter().galley(pos2(mx, rect.center().y - meta.size().y / 2.0), meta, MUTED);
                if enabled && conflicted.contains(&&id) {
                    mx -= 30.0;
                    let warn = Rect::from_center_size(pos2(mx + 10.0, rect.center().y), vec2(20.0, 20.0));
                    ui.painter().circle_filled(warn.center(), 10.0, ACCENT);
                    let g = ui.painter().layout_no_wrap("!".into(), egui::FontId::proportional(14.0), ON_ACCENT);
                    ui.painter().galley(warn.center() - g.size() / 2.0, g, ON_ACCENT);
                }

                if resp.clicked() {
                    self.selected = Some(id.clone());
                }
                ui.add_space(6.0);
            }

            // Drop indicator and drop.
            if let (Some(from), Some(p)) = (self.dragging, pointer) {
                let enabled_rects: Vec<Rect> = row_rects.iter().filter(|(_, pos)| pos.is_some()).map(|(r, _)| *r).collect();
                if !enabled_rects.is_empty() {
                    let to = enabled_rects.iter().position(|r| p.y < r.center().y).unwrap_or(enabled_rects.len());
                    let y = if to < enabled_rects.len() { enabled_rects[to].top() - 3.0 } else { enabled_rects[enabled_rects.len() - 1].bottom() + 3.0 };
                    let r = enabled_rects[0];
                    ui.painter().line_segment([pos2(r.left(), y), pos2(r.right(), y)], Stroke::new(3.0, ACCENT));
                    if released {
                        drop_at = Some((from, to));
                    }
                }
            }
        });

        if released {
            self.dragging = None;
        }
        if let Some((from, to)) = drop_at {
            if from < self.profile.mods.len() {
                let id = self.profile.mods.remove(from);
                let to = if to > from { to - 1 } else { to }.min(self.profile.mods.len());
                if to != from {
                    self.status = Some((format!("Moved {id} to position {}", to + 1), false));
                }
                self.profile.mods.insert(to, id);
                self.save_profile();
            }
        }
        if let Some(id) = toggle {
            if !self.profile.enable(&id) {
                self.profile.disable(&id);
            }
            self.save_profile();
        }
    }

    fn profile_bar(&mut self, ui: &mut Ui) {
        ui.label(spaced("PROFILE", 14.0, 2.0, MUTED));
        ui.add_space(8.0);
        if let Some(name) = &mut self.new_profile {
            let edit = ui.add(egui::TextEdit::singleline(name).desired_width(200.0).hint_text("Profile name"));
            edit.request_focus();
            let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
            let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
            let create = secondary_button(ui, &self.skin, "CREATE", vec2(100.0, 36.0), true).clicked() || enter;
            if secondary_button(ui, &self.skin, "CANCEL", vec2(100.0, 36.0), true).clicked() || esc {
                self.new_profile = None;
            } else if create {
                let name = name.trim().to_owned();
                match Profile::new(&name) {
                    Ok(_) if self.profiles.contains(&name) => self.status = Some((format!("A profile named \"{name}\" already exists"), true)),
                    Ok(p) => {
                        let _ = p.save(&self.dirs.profiles());
                        self.profiles = profile::list(&self.dirs.profiles()).unwrap_or_default();
                        self.switch_profile(&name);
                        self.new_profile = None;
                    }
                    Err(e) => self.status = Some((format!("{e:#}"), true)),
                }
            }
            return;
        }
        let mut pick: Option<String> = None;
        egui::ComboBox::from_id_salt("profile")
            .selected_text(RichText::new(&self.profile.name).size(15.0))
            .width(220.0)
            .show_ui(ui, |ui| {
                for p in &self.profiles {
                    if ui.selectable_label(*p == self.profile.name, p).clicked() {
                        pick = Some(p.clone());
                    }
                }
            });
        if let Some(p) = pick {
            self.switch_profile(&p);
        }
        ui.add_space(8.0);
        if secondary_button(ui, &self.skin, "NEW PROFILE", vec2(150.0, 36.0), !self.busy()).clicked() {
            self.new_profile = Some(String::new());
        }
    }

    fn details_panel(&mut self, ui: &mut Ui, rect: Rect, ctx: &egui::Context) {
        ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), DETAILS);
        let button_h = 64.0;
        let launch_rect = Rect::from_min_max(pos2(rect.left() + 18.0, rect.bottom() - button_h - 18.0), pos2(rect.right() - 18.0, rect.bottom() - 18.0));
        let content = Rect::from_min_max(rect.min + vec2(22.0, 22.0), pos2(rect.right() - 22.0, launch_rect.top() - 12.0));
        let mut c = ui.new_child(UiBuilder::new().max_rect(content));
        ScrollArea::vertical().auto_shrink([false, false]).show(&mut c, |ui| {
            let selected = self.selected.as_ref().and_then(|id| self.mods.iter().find(|m| m.id() == id)).cloned();
            match selected {
                Some(m) => self.mod_details(ui, &m),
                None => self.profile_details(ui),
            }
        });

        let mut b = ui.new_child(UiBuilder::new().max_rect(launch_rect));
        let label = if let (Some(_), Some((s, _))) = (&self.task, &self.status) {
            s.clone()
        } else if self.game_running {
            "GAME RUNNING".into()
        } else {
            "LAUNCH".into()
        };
        let can = self.game.is_ok() && !self.busy() && !self.game_running;
        if gold_button(&mut b, &self.skin, &label, launch_rect.size(), can).clicked() {
            self.launch(ctx);
        }
    }

    fn mod_details(&mut self, ui: &mut Ui, m: &Mod) {
        ui.label(spaced(&m.manifest.name.to_uppercase(), 20.0, 1.5, TEXT));
        ui.add_space(10.0);
        detail_row(ui, "VERSION", if m.manifest.version.is_empty() { "-" } else { &m.manifest.version });
        detail_row(ui, "AUTHOR", if m.manifest.author.is_empty() { "-" } else { &m.manifest.author });
        let files = m.files().unwrap_or_default();
        detail_row(ui, "FILES", &files.len().to_string());
        if let (Some(built_for), Ok(g)) = (&m.manifest.game_build, &self.game) {
            if built_for != &g.build_id {
                ui.add_space(4.0);
                ui.label(RichText::new(format!("Made for game build {built_for}, you have {}", g.build_id)).color(ACCENT));
            }
        }
        if !m.manifest.description.is_empty() {
            ui.add_space(12.0);
            ui.label(RichText::new(&m.manifest.description).color(TEXT).size(14.0));
        }
        let conflicts = self.conflicts();
        let mine: Vec<(&PathBuf, &Vec<String>)> = conflicts.iter().filter(|(_, ids)| ids.iter().any(|i| i == m.id())).collect();
        if !mine.is_empty() {
            ui.add_space(14.0);
            ui.label(spaced("CONFLICTS", 14.0, 2.0, ACCENT));
            for (path, ids) in mine {
                let winner = ids.last().map(String::as_str).unwrap_or("");
                ui.label(RichText::new(format!("{}\n  changed by {}; {winner} wins", path.display(), ids.join(", "))).color(MUTED).size(13.0));
            }
        }
        ui.add_space(14.0);
        ui.label(spaced("CHANGED FILES", 14.0, 2.0, MUTED));
        for f in files.iter().take(12) {
            ui.label(RichText::new(f.display().to_string()).color(MUTED).size(13.0));
        }
        if files.len() > 12 {
            ui.label(RichText::new(format!("and {} more", files.len() - 12)).color(MUTED).size(13.0));
        }
    }

    fn profile_details(&mut self, ui: &mut Ui) {
        ui.label(spaced(&self.profile.name.to_uppercase(), 20.0, 1.5, TEXT));
        ui.add_space(10.0);
        detail_row(ui, "ENABLED MODS", &self.profile.mods.len().to_string());
        let conflicts = self.conflicts();
        detail_row(ui, "CONFLICTS", &conflicts.len().to_string());
        ui.add_space(12.0);
        if self.profile.mods.is_empty() {
            ui.label(RichText::new("No mods enabled: launching plays the normal game.").color(MUTED).size(14.0));
        } else {
            ui.label(RichText::new("Load order: when two mods change the same file, the lower one wins. Drag the handles to reorder.").color(MUTED).size(14.0));
        }
        if !conflicts.is_empty() {
            ui.add_space(14.0);
            ui.label(spaced("CONFLICTS", 14.0, 2.0, ACCENT));
            for (path, ids) in &conflicts {
                let winner = ids.last().map(String::as_str).unwrap_or("");
                ui.label(RichText::new(format!("{}\n  {}; {winner} wins", path.display(), ids.join(", "))).color(MUTED).size(13.0));
            }
        }
        ui.add_space(14.0);
        ui.label(RichText::new("Select a mod for its details.").color(MUTED).size(13.0));
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            match (&self.status, &self.game) {
                (Some((msg, err)), _) => {
                    ui.label(RichText::new(msg).color(if *err { DANGER } else { TEXT }).size(14.0));
                }
                (None, Ok(g)) => {
                    ui.label(RichText::new(format!("Game: {}", g.dir.display())).color(MUTED).size(13.0));
                }
                (None, Err(e)) => {
                    ui.label(RichText::new(e).color(DANGER).size(14.0));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("SMM {}", env!("CARGO_PKG_VERSION"))).color(DIM).size(12.0));
                if !self.skin.game_fonts {
                    ui.add_space(10.0);
                    ui.label(RichText::new("game fonts not found").color(DIM).size(12.0));
                }
            });
        });
    }
}

fn chip(ui: &mut Ui, text: &str, good: bool) {
    let job = spaced(text, 12.0, 1.5, if good { TEXT } else { DANGER });
    let galley = ui.painter().layout_job(job);
    let size = galley.size() + vec2(24.0, 14.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same((size.y / 2.0) as u8), Color32::from_rgba_unmultiplied(0x43, 0x56, 0x5C, 220));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, TEXT);
}

fn detail_row(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(spaced(label, 12.0, 1.5, MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value).color(ACCENT).size(14.0));
        });
    });
    let r = ui.available_rect_before_wrap();
    ui.painter().line_segment([pos2(r.left(), r.top() + 2.0), pos2(r.right(), r.top() + 2.0)], Stroke::new(1.0, Color32::from_white_alpha(18)));
    ui.add_space(6.0);
}
