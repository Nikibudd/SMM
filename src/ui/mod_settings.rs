//! Mod settings (#18) in a profile's SETTINGS tab: a collapsible block per
//! switched-on mod with settings, drawn from the mod's `settings` in
//! mod.json (values stored in the profile, see `settings`), and a search
//! over mods and settings.

use super::skin::*;
use super::App;
use crate::mods::Mod;
use crate::profile::Profile;
use crate::settings::{Kind, Setting};
use eframe::egui::{self, pos2, vec2, Align, CornerRadius, CursorIcon, Layout, RichText, Sense, Stroke, Ui};
use serde_json::Value;

const ROW_H: f32 = 58.0;
const HEADER_H: f32 = 50.0;

/// Whether a setting matches a (lowercase) search.
fn hit(s: &Setting, q: &str) -> bool {
    [s.title(), &s.key, &s.description, s.section.as_deref().unwrap_or("")].iter().any(|t| t.to_lowercase().contains(q))
}

impl App {
    pub(super) fn mod_settings_section(&mut self, ui: &mut Ui, p: &Profile) {
        let mods: Vec<Mod> = p
            .enabled()
            .iter()
            .filter_map(|id| self.mod_by_id(id))
            .filter(|m| !m.manifest.settings.is_empty())
            .cloned()
            .collect();
        if mods.is_empty() {
            return;
        }
        super::profiles::section(ui, "MOD SETTINGS");
        ui.horizontal(|ui| {
            let mut search = std::mem::take(&mut self.settings_search);
            search_box(ui, &mut search, "Search mods and settings", 320.0);
            self.settings_search = search;
            let when = if self.game_running { "Changes apply the next time you start the game." } else { "Changes apply when you press PLAY." };
            ui.label(RichText::new(format!("   Only switched-on mods are listed. {when}")).color(MUTED).size(13.5));
        });
        ui.add_space(10.0);

        let query = self.settings_search.trim().to_lowercase();
        let searching = !query.is_empty();
        // (mod id, key, value, default), or a mod to reset
        let mut change: Option<(String, String, Value, Value)> = None;
        let mut reset: Option<String> = None;
        let mut shown = 0;
        for m in &mods {
            let id = m.id().to_owned();
            let specs = &m.manifest.settings;
            let name_hit = !searching || m.manifest.name.to_lowercase().contains(&query) || id.contains(&query);
            let matching: Vec<&Setting> = specs.iter().filter(|s| name_hit || hit(s, &query)).collect();
            if matching.is_empty() {
                continue;
            }
            shown += 1;
            let stored = p.settings.get(&id).cloned().unwrap_or_default();
            let values = crate::settings::resolve(specs, Some(&stored));
            let changed = specs.iter().filter(|s| values[&s.key] != s.default).count();
            let open = searching || self.settings_open.contains(&id);

            let (toggle, wants_reset, rect) = mod_header(ui, &self.skin, &m.manifest.name, changed, open, searching);
            if self.settings_scroll.as_deref() == Some(id.as_str()) {
                ui.scroll_to_rect(rect, Some(Align::TOP));
                self.settings_scroll = None;
            }
            if toggle {
                if open {
                    self.settings_open.remove(&id);
                } else {
                    self.settings_open.insert(id.clone());
                }
            }
            if wants_reset {
                reset = Some(id.clone());
            }
            if open {
                ui.add_space(6.0);
                let basic: Vec<&Setting> = matching.iter().copied().filter(|s| !s.advanced).collect();
                let advanced: Vec<&Setting> = matching.iter().copied().filter(|s| s.advanced).collect();
                let mut c = None;
                ui.indent(("mod-settings", &id), |ui| {
                    rows(ui, &self.skin, &basic, &values, &mut c);
                    if !advanced.is_empty() {
                        let adv_open = searching || self.advanced_open.contains(&id);
                        let n = advanced.iter().filter(|s| values[&s.key] != s.default).count();
                        let title = if n > 0 { format!("ADVANCED SETTINGS  ({n} changed)") } else { "ADVANCED SETTINGS".into() };
                        ui.add_space(if basic.is_empty() { 2.0 } else { 8.0 });
                        if chevron_header(ui, &title, adv_open).clicked() && !searching {
                            if adv_open {
                                self.advanced_open.remove(&id);
                            } else {
                                self.advanced_open.insert(id.clone());
                            }
                        }
                        if adv_open {
                            ui.add_space(6.0);
                            rows(ui, &self.skin, &advanced, &values, &mut c);
                        }
                    }
                });
                if let Some((key, value, default)) = c {
                    change = Some((id.clone(), key, value, default));
                }
            }
            ui.add_space(8.0);
        }
        if shown == 0 {
            ui.label(RichText::new(format!("No mod or setting matches \"{}\".", self.settings_search.trim())).color(MUTED));
        }
        let name = p.name.clone();
        if let Some((id, key, value, default)) = change {
            self.edit_profile(&name, |p| p.set_setting(&id, &key, value, &default));
        }
        if let Some(id) = reset {
            self.edit_profile(&name, |p| p.reset_settings(&id));
        }
    }
}

/// A mod's bar: chevron, name, "n changed", RESET. Returns (clicked to
/// open or close, RESET clicked, its rect).
fn mod_header(ui: &mut Ui, skin: &Skin, name: &str, changed: usize, open: bool, searching: bool) -> (bool, bool, egui::Rect) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::click());
    let hot = resp.hovered() && !searching;
    ui.painter().rect_filled(rect, CornerRadius::same(8), if hot { ROW_HOVER } else { PANEL });
    let color = if hot { ACCENT } else { TEXT };
    let c = pos2(rect.left() + 20.0, rect.center().y);
    let stroke = Stroke::new(2.0, if searching { DIM } else { color });
    let pts = if open {
        [c + vec2(-5.0, -2.5), c + vec2(0.0, 2.5), c + vec2(5.0, -2.5)]
    } else {
        [c + vec2(-2.5, -5.0), c + vec2(2.5, 0.0), c + vec2(-2.5, 5.0)]
    };
    ui.painter().line_segment([pts[0], pts[1]], stroke);
    ui.painter().line_segment([pts[1], pts[2]], stroke);
    let g = ui.painter().layout_job(spaced(&name.to_uppercase(), 16.0, 1.5, color));
    let gw = g.size().x;
    ui.painter().galley(pos2(rect.left() + 40.0, rect.center().y - g.size().y / 2.0), g, color);
    if changed > 0 {
        let t = ui.painter().layout_no_wrap(format!("{changed} changed"), egui::FontId::proportional(13.0), ACCENT);
        ui.painter().galley(pos2(rect.left() + 56.0 + gw, rect.center().y - t.size().y / 2.0), t, ACCENT);
    }
    let right = egui::Rect::from_min_max(pos2(rect.right() - 200.0, rect.top()), pos2(rect.right() - 12.0, rect.bottom()));
    let mut r = ui.new_child(egui::UiBuilder::new().max_rect(right).layout(Layout::right_to_left(Align::Center)));
    let reset = secondary_button(&mut r, skin, "RESET", vec2(96.0, 32.0), changed > 0).on_hover_text("Back to the mod's defaults").clicked();
    let resp = resp.on_hover_cursor(if searching { CursorIcon::Default } else { CursorIcon::PointingHand });
    (resp.clicked() && !searching && !reset, reset && changed > 0, rect)
}

/// One row per setting: title and description on the left, the control on
/// the right; `section` headings between runs.
fn rows(ui: &mut Ui, skin: &Skin, specs: &[&Setting], values: &serde_json::Map<String, Value>, change: &mut Option<(String, Value, Value)>) {
    let mut section: Option<&str> = None;
    for s in specs {
        if s.section.is_some() && s.section.as_deref() != section {
            section = s.section.as_deref();
            ui.add_space(10.0);
            ui.label(spaced(&section.unwrap_or("").to_uppercase(), 13.0, 2.0, ACCENT));
            ui.add_space(6.0);
        }
        let value = values.get(&s.key).cloned().unwrap_or(Value::Null);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(8), ROW);
        let changed = value != s.default;
        let title_color = if changed { ACCENT } else { TEXT };
        let left = rect.left() + 16.0;
        let max_w = (rect.width() - 400.0).max(120.0);
        let t = fitted(ui, &s.title().to_uppercase(), 14.0, 1.0, title_color, max_w);
        let text_y = if s.description.is_empty() { rect.center().y - t.size().y / 2.0 } else { rect.center().y - 17.0 };
        ui.painter().galley(pos2(left, text_y), t, title_color);
        if !s.description.is_empty() {
            let d = ui.painter().layout(s.description.clone(), egui::FontId::proportional(13.0), MUTED, max_w);
            ui.painter().galley(pos2(left, rect.center().y + 2.0), d, MUTED);
        }

        let right = egui::Rect::from_min_max(pos2(rect.right() - 380.0, rect.top()), pos2(rect.right() - 16.0, rect.bottom()));
        let mut r = ui.new_child(egui::UiBuilder::new().max_rect(right).layout(Layout::right_to_left(Align::Center)));
        r.push_id(&s.key, |r| {
            if let Some(v) = control(r, skin, s, &value) {
                *change = Some((s.key.clone(), v, s.default.clone()));
            }
        });
        ui.add_space(6.0);
    }
}

/// The control for one setting; `Some` with the new value when it changed.
fn control(ui: &mut Ui, skin: &Skin, s: &Setting, value: &Value) -> Option<Value> {
    match s.kind {
        Kind::Toggle => {
            let on = value.as_bool().unwrap_or(false);
            switch(ui, on).clicked().then(|| Value::Bool(!on))
        }
        Kind::Choice => {
            let current = value.as_str().unwrap_or("");
            if s.options.len() <= 4 {
                // A row of buttons, the chosen one gold (right to left: reversed).
                let mut picked = None;
                for o in s.options.iter().rev() {
                    let w = (o.label().chars().count() as f32 * 9.0 + 34.0).max(70.0);
                    let resp = if o.value() == current {
                        gold_button(ui, skin, &o.label().to_uppercase(), vec2(w, 32.0), true)
                    } else {
                        secondary_button(ui, skin, &o.label().to_uppercase(), vec2(w, 32.0), true)
                    };
                    if resp.clicked() && o.value() != current {
                        picked = Some(Value::String(o.value().to_owned()));
                    }
                }
                picked
            } else {
                let mut chosen = current.to_owned();
                let label = s.options.iter().find(|o| o.value() == current).map_or(current, |o| o.label());
                egui::ComboBox::from_id_salt("choice").selected_text(label).width(220.0).show_ui(ui, |ui| {
                    for o in &s.options {
                        ui.selectable_value(&mut chosen, o.value().to_owned(), o.label());
                    }
                });
                (chosen != current).then(|| Value::String(chosen))
            }
        }
        Kind::Number => {
            let mut n = value.as_f64().unwrap_or(0.0);
            let before = n;
            let resp = match (s.min, s.max) {
                (Some(min), Some(max)) if max > min => slider(ui, &mut n, min, max),
                _ => {
                    let mut drag = egui::DragValue::new(&mut n).speed(s.step.unwrap_or(1.0));
                    if let Some(min) = s.min {
                        drag = drag.range(min..=f64::MAX);
                    }
                    if let Some(max) = s.max {
                        drag = drag.range(f64::MIN..=max);
                    }
                    ui.add(drag)
                }
            };
            (resp.changed() && n != before).then(|| s.accept(&crate::settings::number(n))).flatten().filter(|v| v != value)
        }
        Kind::Text => {
            let mut text = value.as_str().unwrap_or("").to_owned();
            let resp = ui.add(egui::TextEdit::singleline(&mut text).desired_width(300.0).margin(vec2(10.0, 7.0)));
            let stroke = if resp.has_focus() { ACCENT } else if resp.hovered() { MUTED } else { DIM };
            ui.painter().rect_stroke(resp.rect, CornerRadius::same(6), Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
            resp.changed().then(|| Value::String(text))
        }
    }
}

/// A slider in SMM's style: a track filled in gold up to the value, a knob,
/// and the value on the right. Drag or click on the track.
fn slider(ui: &mut Ui, n: &mut f64, min: f64, max: f64) -> egui::Response {
    let fmt = |v: f64| if v.fract() == 0.0 { format!("{v:.0}") } else { format!("{v:.2}") };
    let (label_rect, _) = ui.allocate_exact_size(vec2(56.0, 24.0), Sense::hover());
    let (rect, mut resp) = ui.allocate_exact_size(vec2(220.0, 24.0), Sense::click_and_drag());
    let track = egui::Rect::from_center_size(rect.center(), vec2(rect.width() - 16.0, 6.0));
    if let Some(pos) = resp.interact_pointer_pos() {
        let t = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0) as f64;
        let v = min + t * (max - min);
        if v != *n {
            *n = v;
            resp.mark_changed();
        }
    }
    let t = ((*n - min) / (max - min)).clamp(0.0, 1.0) as f32;
    let x = track.left() + t * track.width();
    let hot = resp.hovered() || resp.dragged();
    ui.painter().rect_filled(track, CornerRadius::same(3), egui::Color32::from_rgb(0x3A, 0x3B, 0x3F));
    ui.painter().rect_filled(egui::Rect::from_min_max(track.min, pos2(x, track.bottom())), CornerRadius::same(3), ACCENT);
    ui.painter().circle_filled(pos2(x, track.center().y), if hot { 9.0 } else { 8.0 }, if hot { TEXT } else { ACCENT });
    let g = ui.painter().layout_no_wrap(fmt(*n), egui::FontId::proportional(15.0), TEXT);
    ui.painter().galley(pos2(label_rect.right() - g.size().x, label_rect.center().y - g.size().y / 2.0), g, TEXT);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// "› ADVANCED SETTINGS": the chevron and the text both open and close it.
fn chevron_header(ui: &mut Ui, title: &str, open: bool) -> egui::Response {
    let galley = ui.painter().layout_job(spaced(title, 14.0, 2.0, MUTED));
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 26.0, galley.size().y.max(18.0)), Sense::click());
    let color = if resp.hovered() { ACCENT } else { MUTED };
    let c = pos2(rect.left() + 7.0, rect.center().y);
    let stroke = Stroke::new(2.0, color);
    let pts = if open {
        [c + vec2(-5.0, -2.5), c + vec2(0.0, 2.5), c + vec2(5.0, -2.5)]
    } else {
        [c + vec2(-2.5, -5.0), c + vec2(2.5, 0.0), c + vec2(-2.5, 5.0)]
    };
    ui.painter().line_segment([pts[0], pts[1]], stroke);
    ui.painter().line_segment([pts[1], pts[2]], stroke);
    ui.painter().galley(pos2(rect.left() + 22.0, rect.center().y - galley.size().y / 2.0), galley, color);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}
