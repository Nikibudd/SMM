//! The Library page: installed mods as cards, import, details, and adding
//! mods to profiles.

use super::profiles::link;
use super::skin::*;
use super::{App, Dialog};
use crate::mods::Mod;
use eframe::egui::{
    self, pos2, vec2, Align, Color32, CornerRadius, CursorIcon, Layout, Rect, RichText, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, UiBuilder,
};

const CARD_MIN_W: f32 = 250.0;
const CARD_H: f32 = 168.0;
const GAP: f32 = 16.0;
const DETAILS_W: f32 = 340.0;

impl App {
    pub(super) fn library_page(&mut self, ui: &mut Ui, ctx: &egui::Context, target: Option<&str>) {
        if let Some(t) = target {
            if link(ui, &format!("‹  BACK TO {}", t.to_uppercase())).clicked() {
                self.open_profile(t);
                return;
            }
            ui.add_space(6.0);
        }
        ui.horizontal(|ui| {
            ui.label(spaced("LIBRARY", 30.0, 3.0, TEXT));
            ui.add_space(10.0);
            ui.label(RichText::new(format!("{} mods", self.mods.len())).color(MUTED).size(14.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if secondary_button(ui, &self.skin, "REFRESH", vec2(110.0, 38.0), true).clicked() {
                    self.reload();
                    self.check_mod_updates();
                }
                if secondary_button(ui, &self.skin, "OPEN FOLDER", vec2(140.0, 38.0), true).clicked() {
                    let _ = std::fs::create_dir_all(self.dirs.mods());
                    let _ = std::process::Command::new("explorer").arg(self.dirs.mods()).spawn();
                }
                if secondary_button(ui, &self.skin, "IMPORT FOLDER", vec2(160.0, 38.0), true).clicked() {
                    self.pick_and_import(true);
                }
                if secondary_button(ui, &self.skin, "ADD FROM URL", vec2(160.0, 38.0), true).clicked() {
                    self.dialog = Some(Dialog::AddUrl(String::new()));
                }
                if gold_button(ui, &self.skin, "IMPORT ZIP", vec2(160.0, 44.0), true).clicked() {
                    self.pick_and_import(false);
                }
            });
        });
        if let Some(t) = target {
            ui.add_space(10.0);
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
            ui.painter().rect_filled(rect, CornerRadius::same(10), SELECTED);
            ui.painter().rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.0, ACCENT), StrokeKind::Inside);
            let g = ui.painter().layout_job(spaced(&format!("ADDING MODS TO {}", t.to_uppercase()), 14.0, 2.0, ACCENT));
            ui.painter().galley(pos2(rect.left() + 18.0, rect.center().y - g.size().y / 2.0), g, ACCENT);
            let done = Rect::from_min_max(pos2(rect.right() - 120.0, rect.top() + 6.0), pos2(rect.right() - 8.0, rect.bottom() - 6.0));
            let mut d = ui.new_child(UiBuilder::new().max_rect(done));
            if secondary_button(&mut d, &self.skin, "DONE", done.size(), true).clicked() {
                self.open_profile(t);
                return;
            }
        } else {
            ui.label(RichText::new("Mods you've imported. Drop a mod's zip or folder onto the window to add it.").color(MUTED).size(14.0));
        }
        if let Some(dl) = &self.mod_download {
            ui.add_space(4.0);
            let queued = if self.mod_queue.is_empty() { String::new() } else { format!("  (+{} waiting)", self.mod_queue.len()) };
            ui.label(RichText::new(format!("Downloading {}...{queued}", dl.what)).color(ACCENT).size(13.5));
        }
        // Installed mods with a newer version in their feed.
        let mut outdated: Vec<String> = self.mod_updates.keys().filter(|id| self.mod_by_id(id).is_some()).cloned().collect();
        outdated.sort();
        if !outdated.is_empty() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let n = outdated.len();
                ui.label(RichText::new(format!("{n} mod{} can be updated", if n == 1 { "" } else { "s" })).color(ACCENT).size(14.0));
                ui.add_space(10.0);
                let all_busy = outdated.iter().all(|id| self.is_updating(Some(id.as_str())));
                let label = if all_busy { "UPDATING..." } else if n == 1 { "UPDATE" } else { "UPDATE ALL" };
                if gold_button(ui, &self.skin, label, vec2(150.0, 32.0), !all_busy).clicked() {
                    for id in &outdated {
                        self.update_mod(id);
                    }
                }
            });
        }
        ui.add_space(12.0);
        let mut search = std::mem::take(&mut self.search);
        search_box(ui, &mut search, "Search mods", 320.0);
        self.search = search;
        ui.add_space(14.0);

        if let Some(e) = self.mods_error.clone() {
            ui.label(RichText::new(e).color(DANGER));
            return;
        }
        if self.mods.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(spaced("NO MODS YET", 18.0, 2.0, MUTED));
                ui.add_space(6.0);
                ui.label(RichText::new("Press IMPORT ZIP, or drop a mod's zip or folder onto this window.").color(MUTED));
                ui.label(RichText::new("A mod is a folder with a mod.json and a files folder laid out like the game folder.").color(DIM).size(13.0));
            });
            return;
        }

        let query = self.search.trim().to_lowercase();
        let shown: Vec<Mod> = self
            .mods
            .iter()
            .filter(|m| {
                query.is_empty()
                    || m.manifest.name.to_lowercase().contains(&query)
                    || m.id().to_lowercase().contains(&query)
                    || m.manifest.author.to_lowercase().contains(&query)
                    || m.manifest.description.to_lowercase().contains(&query)
            })
            .cloned()
            .collect();
        let selected = self.selected_mod.clone().and_then(|id| self.mod_by_id(&id).cloned());

        let area = ui.available_rect_before_wrap();
        let grid_rect = if selected.is_some() {
            Rect::from_min_max(area.min, pos2(area.right() - DETAILS_W - 18.0, area.bottom()))
        } else {
            area
        };
        let mut g = ui.new_child(UiBuilder::new().max_rect(grid_rect));
        let width = grid_rect.width();
        let cols = ((width + GAP) / (CARD_MIN_W + GAP)).floor().max(1.0) as usize;
        let card_w = (width - GAP * (cols - 1) as f32) / cols as f32;
        ScrollArea::vertical().auto_shrink([false, false]).show(&mut g, |ui| {
            if shown.is_empty() {
                ui.label(RichText::new("No mods match your search.").color(MUTED));
            }
            for row in shown.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for m in row {
                        self.mod_card(ui, ctx, m, card_w, target);
                    }
                });
                ui.add_space(GAP);
            }
        });

        if let Some(m) = selected {
            let rect = Rect::from_min_max(pos2(area.right() - DETAILS_W, area.top()), area.max);
            self.mod_details(&mut ui.new_child(UiBuilder::new().max_rect(rect)), ctx, &m, rect);
        }
    }

    fn mod_card(&mut self, ui: &mut Ui, ctx: &egui::Context, m: &Mod, w: f32, target: Option<&str>) {
        let (rect, resp) = ui.allocate_exact_size(vec2(w, CARD_H), Sense::click());
        let selected = self.selected_mod.as_deref() == Some(m.id());
        let hot = resp.hovered();
        ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), if selected { SELECTED } else { PANEL });
        if selected || hot {
            ui.painter().rect_stroke(rect, CornerRadius::same(RADIUS), Stroke::new(1.5, ACCENT), StrokeKind::Inside);
        }

        let icon = Rect::from_min_size(rect.min + vec2(16.0, 16.0), vec2(52.0, 52.0));
        ui.painter().rect_filled(icon, CornerRadius::same(10), HEADER);
        if let Some(tex) = self.mod_icon(ctx, m) {
            ui.painter().image(tex.id(), icon.shrink(4.0), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        let tx = icon.right() + 14.0;
        let name = fitted(ui, &m.manifest.name.to_uppercase(), 15.0, 1.0, TEXT, rect.right() - tx - 14.0);
        ui.painter().galley(pos2(tx, icon.top() + 4.0), name, TEXT);
        let mut bits = vec![];
        if !m.manifest.author.is_empty() {
            bits.push(format!("by {}", m.manifest.author));
        }
        if !m.manifest.version.is_empty() {
            bits.push(format!("v{}", m.manifest.version));
        }
        let meta = ui.painter().layout_no_wrap(bits.join("  ·  "), egui::FontId::proportional(12.5), MUTED);
        let meta_w = meta.size().x;
        ui.painter().galley(pos2(tx, icon.top() + 28.0), meta, MUTED);
        if !m.native.is_empty() {
            // Native code runs with the user's rights: say so on the card.
            let tag = ui.painter().layout_no_wrap("NATIVE CODE".into(), egui::FontId::proportional(11.0), ACCENT);
            let x = if meta_w > 0.0 { tx + meta_w + 10.0 } else { tx };
            let pill = Rect::from_min_size(pos2(x, icon.top() + 27.0), tag.size() + vec2(12.0, 4.0));
            if pill.right() < rect.right() - 12.0 {
                ui.painter().rect_stroke(pill, CornerRadius::same(4), Stroke::new(1.0, ACCENT), StrokeKind::Inside);
                ui.painter().galley(pill.min + vec2(6.0, 2.0), tag, ACCENT);
            }
        }

        let desc = if m.manifest.description.is_empty() { "No description." } else { &m.manifest.description };
        let galley = ui.painter().layout(desc.to_owned(), egui::FontId::proportional(13.0), MUTED, w - 32.0);
        let clip = Rect::from_min_size(pos2(rect.left() + 16.0, icon.bottom() + 10.0), vec2(w - 32.0, 34.0));
        ui.painter().with_clip_rect(clip).galley(clip.min, galley, MUTED);

        let used = self.used_in(m.id());
        let (foot, color) = match self.mod_updates.get(m.id()) {
            Some(feed) => (format!("Update: v{}", feed.version), ACCENT),
            None => (format!("In {used} profile{}", if used == 1 { "" } else { "s" }), DIM),
        };
        let f = ui.painter().layout_no_wrap(foot, egui::FontId::proportional(12.0), color);
        ui.painter().galley(pos2(rect.left() + 16.0, rect.bottom() - 30.0), f, color);

        let button = Rect::from_min_max(pos2(rect.right() - 150.0, rect.bottom() - 46.0), pos2(rect.right() - 12.0, rect.bottom() - 12.0));
        let mut b = ui.new_child(UiBuilder::new().max_rect(button));
        match target {
            Some(t) => {
                let inside = self.profile(t).is_some_and(|p| p.contains(m.id()));
                if inside {
                    if secondary_button(&mut b, &self.skin, "ADDED", button.size(), true).on_hover_text("Click to take it out again").clicked() {
                        let id = m.id().to_owned();
                        self.edit_profile(t, |p| {
                            p.remove(&id);
                        });
                    }
                } else if gold_button(&mut b, &self.skin, "ADD", button.size(), true).clicked() {
                    let id = m.id().to_owned();
                    self.edit_profile(t, |p| {
                        p.add(&id);
                    });
                    self.toast(format!("Added {} to \"{t}\"", m.manifest.name), false);
                    self.meet_needs(t, true);
                }
            }
            None => {
                if secondary_button(&mut b, &self.skin, "ADD TO PROFILE", button.size(), true).clicked() {
                    self.dialog = Some(Dialog::AddToProfiles(m.id().to_owned()));
                }
            }
        }

        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.selected_mod = if selected { None } else { Some(m.id().to_owned()) };
        }
    }

    fn mod_details(&mut self, ui: &mut Ui, ctx: &egui::Context, m: &Mod, rect: Rect) {
        ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), DETAILS);
        let inner = rect.shrink(20.0);
        let mut c = ui.new_child(UiBuilder::new().max_rect(inner));
        c.horizontal(|ui| {
            if let Some(tex) = self.mod_icon(ctx, m) {
                ui.image((tex.id(), vec2(56.0, 56.0)));
            }
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if icon_button(ui, Glyph::Close, "Close").clicked() {
                    self.selected_mod = None;
                }
            });
        });
        c.add_space(10.0);
        c.label(spaced(&m.manifest.name.to_uppercase(), 19.0, 1.5, TEXT));
        c.add_space(8.0);
        let bottom_h = 150.0;
        let scroll_h = (c.available_height() - bottom_h).max(60.0);
        ScrollArea::vertical().max_height(scroll_h).auto_shrink([false, true]).show(&mut c, |ui| {
            if let Some(feed) = self.mod_updates.get(m.id()).cloned() {
                ui.label(spaced("UPDATE AVAILABLE", 13.0, 2.0, ACCENT));
                ui.label(
                    RichText::new(format!("Version {} (you have {})", feed.version, if m.manifest.version.is_empty() { "?" } else { &m.manifest.version }))
                        .color(TEXT)
                        .size(13.5),
                );
                if !feed.notes.trim().is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(feed.notes.trim()).color(MUTED).size(13.0));
                }
                ui.add_space(8.0);
                let w = ui.available_width();
                let updating = self.is_updating(Some(m.id()));
                let label = if updating { "UPDATING...".to_string() } else { format!("UPDATE TO {}", feed.version) };
                if gold_button(ui, &self.skin, &label, vec2(w, 40.0), !updating).clicked() {
                    self.update_mod(m.id());
                }
                ui.add_space(14.0);
            }
            row(ui, "VERSION", if m.manifest.version.is_empty() { "-" } else { &m.manifest.version });
            row(ui, "AUTHOR", if m.manifest.author.is_empty() { "-" } else { &m.manifest.author });
            row(ui, "ID", m.id());
            if let Some(url) = crate::remote::feed_of(m) {
                ui.label(spaced("UPDATES FROM", 12.0, 1.5, MUTED));
                ui.label(RichText::new(url).color(MUTED).size(12.5));
                ui.add_space(4.0);
            }
            if let Some(build) = &m.manifest.game_build {
                row(ui, "MADE FOR BUILD", build);
                if let Ok(g) = &self.game {
                    if &g.build_id != build {
                        ui.label(RichText::new(format!("You have build {}: it may not work the same.", g.build_id)).color(ACCENT).size(13.0));
                    }
                }
            }
            if let Some(files) = self.update_changes.get(m.id()) {
                ui.add_space(4.0);
                ui.label(RichText::new(update_changes_text(files)).color(ACCENT).size(13.0));
            }
            if !m.manifest.description.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new(&m.manifest.description).color(TEXT).size(14.0));
            }
            if !m.manifest.depends.is_empty() {
                ui.add_space(12.0);
                ui.label(spaced("NEEDS", 13.0, 2.0, MUTED));
                for d in &m.manifest.depends {
                    let (state, colour) = match crate::depends::installed_need(d, &self.mods) {
                        None => ("installed".to_owned(), MUTED),
                        Some(crate::depends::Need::TooOld(have)) => (format!("you have {have}: updated on PLAY"), ACCENT),
                        Some(_) if d.url.is_empty() => ("not installed".to_owned(), DANGER),
                        Some(_) => ("not installed: installed on PLAY".to_owned(), ACCENT),
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(crate::depends::label(d, &self.mods)).color(TEXT).size(13.5));
                        ui.label(RichText::new(state).color(colour).size(12.5));
                    });
                }
            }
            if !m.native.is_empty() {
                ui.add_space(12.0);
                ui.label(spaced("NATIVE CODE", 13.0, 2.0, ACCENT));
                ui.label(
                    RichText::new(
                        "This mod contains programs or DLLs. Unlike Lua mods they aren't sandboxed: they run with your rights                          on this PC, so only use them from authors you trust. A game update can break them.",
                    )
                    .color(TEXT)
                    .size(13.5),
                );
                for f in &m.native {
                    ui.label(RichText::new(f.display().to_string()).color(MUTED).size(12.5));
                }
            }
            let profiles: Vec<String> = self.profiles.iter().filter(|p| p.contains(m.id())).map(|p| p.name.clone()).collect();
            ui.add_space(12.0);
            ui.label(spaced("IN PROFILES", 13.0, 2.0, MUTED));
            ui.label(RichText::new(if profiles.is_empty() { "None yet".into() } else { profiles.join(", ") }).color(TEXT).size(13.5));
            let files = m.files().unwrap_or_default();
            ui.add_space(12.0);
            ui.label(spaced(&format!("CHANGED FILES ({})", files.len()), 13.0, 2.0, MUTED));
            for f in files.iter().take(30) {
                ui.label(RichText::new(f.display().to_string()).color(MUTED).size(12.5));
            }
            if files.len() > 30 {
                ui.label(RichText::new(format!("and {} more", files.len() - 30)).color(MUTED).size(12.5));
            }
        });

        let bar = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 136.0), inner.max);
        let mut b = ui.new_child(UiBuilder::new().max_rect(bar));
        let w = bar.width();
        if gold_button(&mut b, &self.skin, "ADD TO PROFILE", vec2(w, 48.0), true).clicked() {
            self.dialog = Some(Dialog::AddToProfiles(m.id().to_owned()));
        }
        b.add_space(8.0);
        b.horizontal(|ui| {
            if secondary_button(ui, &self.skin, "OPEN FOLDER", vec2((w - 8.0) / 2.0, 38.0), true).clicked() {
                let _ = std::process::Command::new("explorer").arg(&m.dir).spawn();
            }
            if danger_button(ui, "DELETE", vec2((w - 8.0) / 2.0, 38.0)).clicked() {
                self.dialog = Some(Dialog::DeleteMod(m.id().to_owned()));
            }
        });
    }
}

fn row(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(spaced(label, 12.0, 1.5, MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value).color(ACCENT).size(13.5));
        });
    });
    ui.add_space(4.0);
}

/// What a game update changed under a mod (see `baseline`).
pub(super) fn update_changes_text(files: &[std::path::PathBuf]) -> String {
    let list: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
    format!(
        "A game update changed {} this mod replaces. The mod still uses its older {}, which undoes the update there until the mod is updated:\n{}",
        if files.len() == 1 { "a file" } else { "files" },
        if files.len() == 1 { "copy" } else { "copies" },
        list.join("\n")
    )
}
