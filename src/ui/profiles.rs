//! The Profiles page (a card per profile) and a profile's own page.

use super::skin::*;
use super::{ago, App, Dialog, Page, Tab};
use crate::{depends, instance};
use crate::profile::{self, Profile};
use eframe::egui::{
    self, pos2, vec2, Align, CornerRadius, CursorIcon, Layout, Rect, RichText, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, UiBuilder,
};
use std::collections::BTreeSet;

const CARD_MIN_W: f32 = 270.0;
const CARD_H: f32 = 200.0;
const GAP: f32 = 18.0;
const ROW_H: f32 = 62.0;

impl App {
    pub(super) fn profiles_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label(spaced("PROFILES", 30.0, 3.0, TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if gold_button(ui, &self.skin, "NEW PROFILE", vec2(190.0, 48.0), true).clicked() {
                    self.dialog = Some(Dialog::NewProfile(String::new()));
                }
            });
        });
        ui.label(RichText::new("Each profile is its own set of mods. Playing one never changes your real game files.").color(MUTED).size(14.0));
        ui.add_space(18.0);

        let width = ui.available_width();
        let cols = ((width + GAP) / (CARD_MIN_W + GAP)).floor().max(1.0) as usize;
        let card_w = (width - GAP * (cols - 1) as f32) / cols as f32;
        let names: Vec<String> = self.profiles.iter().map(|p| p.name.clone()).collect();
        let count = names.len() + 1; // + the "new profile" card
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for row in 0..count.div_ceil(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for col in 0..cols {
                        let i = row * cols + col;
                        if i < names.len() {
                            self.profile_card(ui, ctx, &names[i], card_w);
                        } else if i == names.len() {
                            self.new_profile_card(ui, card_w);
                        }
                    }
                });
                ui.add_space(GAP);
            }
        });
    }

    fn profile_card(&mut self, ui: &mut Ui, ctx: &egui::Context, name: &str, w: f32) {
        let Some(p) = self.profile(name).cloned() else { return };
        let (rect, resp) = ui.allocate_exact_size(vec2(w, CARD_H), Sense::click());
        let hot = resp.hovered();
        ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), PANEL);
        let head = Rect::from_min_size(rect.min, vec2(w, 74.0));
        ui.painter().rect_filled(head, CornerRadius { nw: RADIUS, ne: RADIUS, sw: 0, se: 0 }, HEADER);
        if hot {
            ui.painter().rect_stroke(rect, CornerRadius::same(RADIUS), Stroke::new(1.5, ACCENT), StrokeKind::Inside);
        }

        let title = fitted(ui, &p.name.to_uppercase(), 19.0, 1.5, TEXT, w - 36.0);
        ui.painter().galley(pos2(rect.left() + 18.0, rect.top() + 16.0), title, TEXT);
        let enabled = p.enabled().len();
        let off = p.mods.len() - enabled;
        let mut meta = format!("{enabled} mod{}", if enabled == 1 { "" } else { "s" });
        if off > 0 {
            meta.push_str(&format!(" · {off} off"));
        }
        let played = p.last_played.map_or("Never played".to_owned(), |t| format!("Played {}", ago(t)));
        let m = ui.painter().layout_no_wrap(format!("{meta}   ·   {played}"), egui::FontId::proportional(13.0), MUTED);
        ui.painter().galley(pos2(rect.left() + 18.0, rect.top() + 46.0), m, MUTED);

        let names: Vec<String> = p
            .enabled()
            .iter()
            .map(|id| self.mod_by_id(id).map(|m| m.manifest.name.clone()).unwrap_or_else(|| id.clone()))
            .collect();
        let list = if names.is_empty() { "No mods: plays the normal game".to_owned() } else { names.join(", ") };
        let galley = ui.painter().layout(list, egui::FontId::proportional(13.5), MUTED, w - 36.0);
        let clip = Rect::from_min_size(pos2(rect.left() + 18.0, head.bottom() + 12.0), vec2(w - 36.0, 38.0));
        ui.painter().with_clip_rect(clip).galley(clip.min, galley, MUTED);

        // PLAY and the settings button.
        let bar = Rect::from_min_max(pos2(rect.left() + 16.0, rect.bottom() - 60.0), pos2(rect.right() - 16.0, rect.bottom() - 14.0));
        let mut b = ui.new_child(UiBuilder::new().max_rect(bar).layout(Layout::left_to_right(Align::Center)));
        let launching = self.task.as_ref().is_some_and(|(n, _)| n == name);
        let label = if launching {
            self.progress.clone()
        } else if self.launch_after.as_deref() == Some(name) {
            "INSTALLING MODS...".into()
        } else {
            "PLAY".into()
        };
        if gold_button(&mut b, &self.skin, &label, vec2(bar.width() - 44.0, bar.height()), self.can_launch()).clicked() {
            self.launch(ctx, name);
        }
        b.add_space(6.0);
        if icon_button(&mut b, Glyph::Dots, "Profile settings").clicked() {
            self.open_profile(name);
            self.tab = Tab::Settings;
        }

        let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
        resp.context_menu(|ui| {
            if ui.button("Open").clicked() {
                self.open_profile(name);
                ui.close();
            }
            if ui.button("Duplicate").clicked() {
                self.duplicate_profile(name);
                ui.close();
            }
            if ui.button("Delete").clicked() {
                self.dialog = Some(Dialog::DeleteProfile(name.to_owned()));
                ui.close();
            }
        });
        if resp.clicked() {
            self.open_profile(name);
        }
    }

    fn new_profile_card(&mut self, ui: &mut Ui, w: f32) {
        let (rect, resp) = ui.allocate_exact_size(vec2(w, CARD_H), Sense::click());
        let hot = resp.hovered();
        ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), egui::Color32::from_black_alpha(if hot { 90 } else { 60 }));
        ui.painter().rect_stroke(rect, CornerRadius::same(RADIUS), Stroke::new(1.5, if hot { ACCENT } else { DIM }), StrokeKind::Inside);
        let color = if hot { ACCENT } else { MUTED };
        let plus = ui.painter().layout_no_wrap("+".into(), egui::FontId::proportional(40.0), color);
        ui.painter().galley(rect.center() - vec2(plus.size().x / 2.0, plus.size().y + 2.0), plus, color);
        let g = ui.painter().layout_job(spaced("NEW PROFILE", 15.0, 2.0, color));
        ui.painter().galley(pos2(rect.center().x - g.size().x / 2.0, rect.center().y + 6.0), g, color);
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.dialog = Some(Dialog::NewProfile(String::new()));
        }
    }

    fn duplicate_profile(&mut self, name: &str) {
        let new = profile::free_name(&self.dirs, &format!("Copy of {name}"));
        match profile::duplicate(&self.dirs, name, &new) {
            Ok(()) => {
                self.reload();
                self.toast(format!("Created \"{new}\""), false);
            }
            Err(e) => self.toast(format!("{e:#}"), true),
        }
    }

    pub(super) fn profile_page(&mut self, ui: &mut Ui, ctx: &egui::Context, name: &str) {
        let Some(p) = self.profile(name).cloned() else {
            self.go(Page::Profiles);
            return;
        };
        let conflicts = instance::plan(&p, &self.mods).map(|pl| pl.conflicts).unwrap_or_default();

        if link(ui, "‹  ALL PROFILES").clicked() {
            self.go(Page::Profiles);
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(spaced(&p.name.to_uppercase(), 30.0, 2.5, TEXT));
                ui.add_space(4.0);
                let enabled = p.enabled().len();
                let mut meta = format!("{enabled} of {} mods on", p.mods.len());
                if !conflicts.is_empty() {
                    meta.push_str(&format!("   ·   {} conflicting files", conflicts.len()));
                }
                meta.push_str(&format!("   ·   {}", p.last_played.map_or("never played".into(), |t| format!("played {}", ago(t)))));
                ui.label(RichText::new(meta).color(MUTED).size(14.0));
                // Mods in this profile with a newer version in their feed.
                let outdated: Vec<String> = p.mods.iter().filter(|id| self.mod_updates.contains_key(*id)).cloned().collect();
                if !outdated.is_empty() {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let n = outdated.len();
                        ui.label(
                            RichText::new(format!("{n} mod{} can be updated", if n == 1 { "" } else { "s" }))
                                .color(ACCENT)
                                .size(14.0),
                        );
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
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let launching = self.task.as_ref().is_some_and(|(n, _)| n == name);
                let label = if launching {
                    self.progress.clone()
                } else if self.launch_after.as_deref() == Some(name) {
                    "INSTALLING MODS...".into()
                } else if self.game_running {
                    "GAME RUNNING".into()
                } else {
                    "PLAY".into()
                };
                if gold_button(ui, &self.skin, &label, vec2(240.0, 60.0), self.can_launch()).clicked() {
                    self.launch(ctx, name);
                }
            });
        });
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 20.0;
            if tab(ui, "CONTENT", self.tab == Tab::Content).clicked() {
                self.tab = Tab::Content;
            }
            if tab(ui, "SETTINGS", self.tab == Tab::Settings).clicked() {
                self.tab = Tab::Settings;
                self.rename = name.to_owned();
            }
        });
        let r = ui.available_rect_before_wrap();
        ui.painter().line_segment([pos2(r.left(), r.top()), pos2(r.right(), r.top())], Stroke::new(1.0, egui::Color32::from_white_alpha(25)));
        ui.add_space(14.0);

        match self.tab {
            Tab::Content => self.profile_content(ui, ctx, &p, &conflicts),
            Tab::Settings => self.profile_settings(ui, &p),
        }
    }

    fn profile_content(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        p: &Profile,
        conflicts: &std::collections::BTreeMap<std::path::PathBuf, Vec<String>>,
    ) {
        ui.horizontal(|ui| {
            let mut search = std::mem::take(&mut self.search);
            search_box(ui, &mut search, "Search this profile's mods", 300.0);
            self.search = search;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if gold_button(ui, &self.skin, "ADD MODS", vec2(170.0, 44.0), true).clicked() {
                    self.go(Page::Library(Some(p.name.clone())));
                }
            });
        });
        ui.add_space(12.0);

        if p.mods.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(spaced("NO MODS IN THIS PROFILE", 18.0, 2.0, MUTED));
                ui.add_space(6.0);
                ui.label(RichText::new("Add mods from your library. Without mods, PLAY starts the normal game.").color(MUTED));
            });
            return;
        }

        let conflicted: BTreeSet<&String> = conflicts.values().flatten().collect();
        let problems = depends::problems(p, &self.mods);
        let query = self.search.trim().to_lowercase();
        let filtering = !query.is_empty();
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let released = ui.input(|i| i.pointer.any_released());
        let mut rows: Vec<Rect> = Vec::new();
        let mut action: Option<(String, Action)> = None;
        let mut drop: Option<(usize, usize)> = None;

        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (pos, id) in p.mods.iter().enumerate() {
                let m = self.mod_by_id(id).cloned();
                let title = m.as_ref().map_or_else(|| id.clone(), |m| m.manifest.name.clone());
                if filtering && !title.to_lowercase().contains(&query) && !id.to_lowercase().contains(&query) {
                    continue;
                }
                let on = p.is_enabled(id);
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
                rows.push(rect);
                let fill = if self.dragging == Some(pos) { SELECTED } else if resp.hovered() { ROW_HOVER } else { ROW };
                ui.painter().rect_filled(rect, CornerRadius::same(8), fill);

                let mut x = rect.left() + 10.0;
                if !filtering {
                    let handle = Rect::from_min_size(pos2(x, rect.top()), vec2(24.0, rect.height()));
                    let h = ui.interact(handle, ui.scope_id().with(("drag", id)), Sense::drag()).on_hover_cursor(CursorIcon::Grab);
                    if h.drag_started() {
                        self.dragging = Some(pos);
                    }
                    let c = if h.hovered() || self.dragging == Some(pos) { ACCENT } else { DIM };
                    for k in 0..3 {
                        let y = rect.center().y - 6.0 + k as f32 * 6.0;
                        ui.painter().line_segment([pos2(x + 4.0, y), pos2(x + 18.0, y)], Stroke::new(2.0, c));
                    }
                }
                let n = ui.painter().layout_no_wrap(format!("{}", pos + 1), egui::FontId::proportional(12.0), MUTED);
                ui.painter().galley(pos2(x + 28.0, rect.center().y - n.size().y / 2.0), n, MUTED);
                x += 50.0;

                let icon_rect = Rect::from_min_size(pos2(x, rect.center().y - 20.0), vec2(40.0, 40.0));
                if let Some(m) = &m {
                    if let Some(tex) = self.mod_icon(ctx, m) {
                        let tint = if on { egui::Color32::WHITE } else { egui::Color32::from_white_alpha(90) };
                        ui.painter().image(tex.id(), icon_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint);
                    }
                }
                x += 54.0;

                let name_color = if m.is_none() { DANGER } else if on { TEXT } else { MUTED };
                let shown = if m.is_none() { format!("{} (NOT INSTALLED)", id.to_uppercase()) } else { title.to_uppercase() };
                let g = ui.painter().layout_job(spaced(&shown, 15.0, 1.0, name_color));
                ui.painter().galley(pos2(x, rect.center().y - 17.0), g, name_color);
                if let Some(m) = &m {
                    let mut bits = vec![];
                    if !m.manifest.version.is_empty() {
                        bits.push(format!("v{}", m.manifest.version));
                    }
                    if !m.manifest.author.is_empty() {
                        bits.push(format!("by {}", m.manifest.author));
                    }
                    if !on {
                        bits.push("off".into());
                    }
                    if let Some(feed) = self.mod_updates.get(id) {
                        bits.push(format!("v{} available", feed.version));
                    }
                    if !m.manifest.depends.is_empty() {
                        let needs: Vec<String> = m.manifest.depends.iter().map(|d| depends::name(&self.mods, &d.id)).collect();
                        bits.push(format!("needs {}", needs.join(", ")));
                    }
                    let s = ui.painter().layout_no_wrap(bits.join("  ·  "), egui::FontId::proportional(13.0), MUTED);
                    ui.painter().galley(pos2(x, rect.center().y + 3.0), s, MUTED);
                }

                // Right side: conflict marker, update, switch, remove.
                let right = Rect::from_min_max(pos2(rect.right() - 330.0, rect.top()), pos2(rect.right() - 10.0, rect.bottom()));
                let mut r = ui.new_child(UiBuilder::new().max_rect(right).layout(Layout::right_to_left(Align::Center)));
                if icon_button(&mut r, Glyph::Close, "Remove from this profile").clicked() {
                    action = Some((id.clone(), Action::Remove));
                }
                if m.as_ref().is_some_and(|m| !m.manifest.settings.is_empty()) {
                    r.add_space(4.0);
                    if icon_button(&mut r, Glyph::Gear, "Settings").clicked() {
                        action = Some((id.clone(), Action::Settings));
                    }
                }
                r.add_space(8.0);
                if m.is_some() && switch(&mut r, on).on_hover_text(if on { "Switch off" } else { "Switch on" }).clicked() {
                    action = Some((id.clone(), Action::Toggle(!on)));
                }
                if let Some(feed) = self.mod_updates.get(id).cloned() {
                    r.add_space(12.0);
                    let updating = self.is_updating(Some(id.as_str()));
                    let label = if updating { "UPDATING..." } else { "UPDATE" };
                    if gold_button(&mut r, &self.skin, label, vec2(110.0, 32.0), !updating)
                        .on_hover_text(format!("Version {} is available", feed.version))
                        .clicked()
                    {
                        action = Some((id.clone(), Action::Update));
                    }
                }
                if let Some(files) = self.update_changes.get(id).filter(|_| on) {
                    r.add_space(10.0);
                    let (w, wr) = r.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                    r.painter().circle_filled(w.center(), 11.0, DANGER);
                    let g = r.painter().layout_no_wrap("!".into(), egui::FontId::proportional(14.0), TEXT);
                    r.painter().galley(w.center() - g.size() / 2.0, g, TEXT);
                    wr.on_hover_text(super::library::update_changes_text(files));
                }
                let mine: Vec<String> = problems.iter().filter(|x| x.by == *id).map(|x| depends::describe(x, &self.mods)).collect();
                if on && !mine.is_empty() {
                    r.add_space(10.0);
                    let (w, wr) = r.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                    r.painter().circle_filled(w.center(), 11.0, DANGER);
                    let g = r.painter().layout_no_wrap("!".into(), egui::FontId::proportional(14.0), TEXT);
                    r.painter().galley(w.center() - g.size() / 2.0, g, TEXT);
                    wr.on_hover_text(format!("{}.\nPLAY installs or switches on what it can.", mine.join(".\n")));
                }
                if on && conflicted.contains(id) {
                    r.add_space(10.0);
                    let (w, wr) = r.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                    r.painter().circle_filled(w.center(), 11.0, ACCENT);
                    let g = r.painter().layout_no_wrap("!".into(), egui::FontId::proportional(14.0), ON_ACCENT);
                    r.painter().galley(w.center() - g.size() / 2.0, g, ON_ACCENT);
                    let files: Vec<String> = conflicts
                        .iter()
                        .filter(|(_, ids)| ids.contains(id))
                        .map(|(f, ids)| format!("{} ({} wins)", f.display(), ids.last().map(String::as_str).unwrap_or("")))
                        .collect();
                    wr.on_hover_text(format!("Changes the same files as another mod:\n{}", files.join("\n")));
                }
                ui.add_space(6.0);
            }

            if let (Some(from), Some(pt)) = (self.dragging, pointer) {
                if !rows.is_empty() {
                    let to = rows.iter().position(|r| pt.y < r.center().y).unwrap_or(rows.len());
                    let y = if to < rows.len() { rows[to].top() - 3.0 } else { rows[rows.len() - 1].bottom() + 3.0 };
                    ui.painter().line_segment([pos2(rows[0].left(), y), pos2(rows[0].right(), y)], Stroke::new(3.0, ACCENT));
                    if released {
                        drop = Some((from, to));
                    }
                }
            }
        });
        ui.add_space(4.0);

        if released {
            self.dragging = None;
        }
        let name = p.name.clone();
        if let Some((from, to)) = drop {
            let to = if to > from { to - 1 } else { to };
            if to != from {
                self.edit_profile(&name, |p| p.reorder(from, to));
            }
        }
        // switching off / removing a mod that switched-on mods need: ask
        if let Some((id, Action::Remove | Action::Toggle(false))) = &action {
            let by = depends::needed_by(p, &self.mods, id);
            if !by.is_empty() && p.is_enabled(id) {
                let remove = matches!(action, Some((_, Action::Remove)));
                self.dialog = Some(super::Dialog::NeededBy { profile: name.clone(), id: id.clone(), by, remove });
                action = None;
            }
        }
        match action {
            Some((id, Action::Remove)) => self.edit_profile(&name, |p| {
                p.remove(&id);
            }),
            Some((id, Action::Toggle(on))) => {
                self.edit_profile(&name, |p| p.set_enabled(&id, on));
                if on {
                    self.meet_needs(&name, true);
                }
            }
            Some((id, Action::Update)) => self.update_mod(&id),
            Some((id, Action::Settings)) => {
                self.tab = Tab::Settings;
                self.rename = name.clone();
                self.settings_search.clear();
                self.settings_open.insert(id.clone());
                self.settings_scroll = Some(id);
            }
            None => {}
        }
        if !p.mods.is_empty() {
            ui.label(RichText::new("Load order: when two mods change the same file, the lower one wins.").color(DIM).size(12.5));
        }
    }

    fn profile_settings(&mut self, ui: &mut Ui, p: &Profile) {
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            self.mod_settings_section(ui, p);
            self.profile_own_settings(ui, p);
            ui.add_space(12.0);
        });
    }

    fn profile_own_settings(&mut self, ui: &mut Ui, p: &Profile) {
        let name = p.name.clone();
        section(ui, "NAME");
        ui.horizontal(|ui| {
            let mut rename = std::mem::take(&mut self.rename);
            let edit = ui.add(egui::TextEdit::singleline(&mut rename).desired_width(320.0).margin(vec2(12.0, 9.0)));
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            self.rename = rename;
            let changed = self.rename.trim() != name;
            if (secondary_button(ui, &self.skin, "RENAME", vec2(120.0, 38.0), changed && !self.busy()).clicked() || (enter && changed))
                && !self.busy()
            {
                let new = self.rename.trim().to_owned();
                match profile::rename(&self.dirs, &name, &new) {
                    Ok(()) => {
                        self.reload();
                        self.open_profile(&new);
                        self.tab = Tab::Settings;
                        self.toast(format!("Renamed to \"{new}\""), false);
                    }
                    Err(e) => self.toast(format!("{e:#}"), true),
                }
            }
        });

        section(ui, "GAME COPY");
        ui.label(
            RichText::new(format!(
                "SMM plays this profile from its own copy of the game, made of links to your real game files plus the mod files. It lives in {}",
                self.dirs.instance(&name).display()
            ))
            .color(MUTED)
            .size(13.5),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let inst = self.dirs.instance(&name);
            if secondary_button(ui, &self.skin, "OPEN FOLDER", vec2(150.0, 38.0), inst.exists()).clicked() {
                let _ = std::process::Command::new("explorer").arg(&inst).spawn();
            }
            if secondary_button(ui, &self.skin, "REBUILD", vec2(130.0, 38.0), inst.exists() && !self.busy() && !self.game_running).clicked() {
                self.dialog = Some(Dialog::RebuildProfile(name.clone()));
            }
        });

        section(ui, "DUPLICATE");
        ui.label(RichText::new("Make a new profile with the same mods, to try changes without touching this one.").color(MUTED).size(13.5));
        ui.add_space(8.0);
        if secondary_button(ui, &self.skin, "DUPLICATE", vec2(150.0, 38.0), true).clicked() {
            self.duplicate_profile(&name);
        }

        section(ui, "DELETE");
        ui.label(RichText::new("Deletes the profile and its game copy. Mods stay in your library; saves aren't touched.").color(MUTED).size(13.5));
        ui.add_space(8.0);
        if danger_button(ui, "DELETE PROFILE", vec2(190.0, 40.0)).clicked() && !self.busy() {
            self.dialog = Some(Dialog::DeleteProfile(name));
        }
    }
}

enum Action {
    Remove,
    Toggle(bool),
    Update,
    Settings,
}

/// A plain text link.
pub(super) fn link(ui: &mut Ui, text: &str) -> egui::Response {
    let galley = ui.painter().layout_job(spaced(text, 13.0, 1.5, MUTED));
    let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::click());
    let color = if resp.hovered() { ACCENT } else { MUTED };
    ui.painter().galley(rect.min, galley, color);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

pub(super) fn section(ui: &mut Ui, title: &str) {
    ui.add_space(18.0);
    ui.label(spaced(title, 14.0, 2.0, ACCENT));
    ui.add_space(6.0);
}
