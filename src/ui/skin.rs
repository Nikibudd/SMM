//! Scrap Mechanic's look: colours from the game's layouts, and fonts,
//! button textures, icons and background art loaded at runtime from the
//! user's own game install (never shipped with SMM; they're Axolot's).
//! Anything missing falls back to egui's font and flat shapes in the same
//! colours.

use eframe::egui::{
    self, pos2, text::LayoutJob, vec2, Color32, ColorImage, CornerRadius, CursorIcon, FontData, FontDefinitions,
    FontFamily, FontId, Painter, Rect, Response, Sense, Stroke, StrokeKind, TextFormat, TextureHandle,
    TextureOptions, Ui, Vec2,
};
use std::path::Path;
use std::sync::Arc;

pub const ACCENT: Color32 = Color32::from_rgb(0xFF, 0xD0, 0x46);
pub const TEXT: Color32 = Color32::from_rgb(0xFC, 0xFC, 0xFC);
pub const MUTED: Color32 = Color32::from_rgb(0x91, 0x91, 0x91);
pub const DIM: Color32 = Color32::from_rgb(0x5C, 0x5C, 0x5C);
pub const PANEL: Color32 = Color32::from_rgb(0x29, 0x2A, 0x2C);
pub const HEADER: Color32 = Color32::from_rgb(0x21, 0x24, 0x29);
pub const ROW: Color32 = Color32::from_rgb(0x22, 0x22, 0x25);
pub const ROW_HOVER: Color32 = Color32::from_rgb(0x2D, 0x2E, 0x32);
pub const SELECTED: Color32 = Color32::from_rgb(0x4B, 0x44, 0x2C);
pub const FOOTER: Color32 = Color32::from_rgb(0x1F, 0x1F, 0x22);
pub const DETAILS: Color32 = Color32::from_rgb(0x29, 0x33, 0x37);
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x2B, 0x24, 0x12);
pub const DANGER: Color32 = Color32::from_rgb(0xF0, 0x6A, 0x5A);

pub const RADIUS: u8 = 14;

/// Where the game keeps its 1080p GUI textures.
const RES: &str = r"Data\Gui\Resolutions\1920x1080";

pub struct Skin {
    pub game_fonts: bool,
    styled: Option<TextureHandle>,
    secondary: Option<TextureHandle>,
    /// SMM's gear (the game's IconMods is the Steam logo).
    pub icon_mods: Option<TextureHandle>,
    check_off: Option<TextureHandle>,
    check_on: Option<TextureHandle>,
    pub background: Option<TextureHandle>,
}

impl Skin {
    pub fn load(ctx: &egui::Context, game_dir: Option<&Path>) -> Skin {
        let mut fonts = FontDefinitions::default();
        let mut game_fonts = false;
        if let Some(dir) = game_dir {
            let f = dir.join(r"Data\Gui\Fonts");
            if let (Ok(semi), Ok(medium)) =
                (std::fs::read(f.join("Shentox_SemiBold.otf")), std::fs::read(f.join("Shentox_Medium.otf")))
            {
                fonts.font_data.insert("sm-semibold".into(), Arc::new(FontData::from_owned(semi)));
                fonts.font_data.insert("sm-medium".into(), Arc::new(FontData::from_owned(medium)));
                if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
                    list.insert(0, "sm-medium".into());
                }
                game_fonts = true;
            }
        }
        let mut header = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
        if game_fonts {
            header.insert(0, "sm-semibold".into());
        }
        fonts.families.insert(FontFamily::Name("header".into()), header);
        ctx.set_fonts(fonts);

        let res = game_dir.map(|d| d.join(RES));
        let tex = |rel: &str, blurred: bool| -> Option<TextureHandle> {
            let bytes = std::fs::read(res.as_ref()?.join(rel)).ok()?;
            let mut image = decode_png(&bytes)?;
            if blurred {
                image = blur(&image);
            }
            Some(ctx.load_texture(rel, image, TextureOptions::LINEAR))
        };
        Skin {
            game_fonts,
            styled: tex(r"Buttons\gui_button_styled.png", false),
            secondary: tex(r"Buttons\gui_button_secondary.png", false),
            // SMM's own gear: the game's IconMods.png is the Steam logo.
            icon_mods: Some(ctx.load_texture(
                "smm-icon",
                ColorImage::from_rgba_unmultiplied([64, 64], &crate::icon::rgba(64, crate::icon::ORANGE)),
                TextureOptions::LINEAR,
            )),
            check_off: tex(r"Icons\IconCheckmarkDefault.png", false),
            check_on: tex(r"Icons\IconCheckmarkSelected.png", false),
            background: tex("gui_loadingscreen_survival.png", true),
        }
    }
}

/// A PNG as RGBA.
pub fn decode_png(bytes: &[u8]) -> Option<ColorImage> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let px = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => px.chunks_exact(2).flat_map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    let size = [info.width as usize, info.height as usize];
    (rgba.len() == size[0] * size[1] * 4).then(|| ColorImage::from_rgba_unmultiplied(size, &rgba))
}

/// Shrinks the image 8x with box averaging and smooths it; drawn stretched
/// with linear filtering, that gives the menu's blurred background.
fn blur(image: &ColorImage) -> ColorImage {
    const F: usize = 8;
    let [w, h] = image.size;
    let (sw, sh) = ((w / F).max(1), (h / F).max(1));
    let mut px = vec![[0f32; 3]; sw * sh];
    for y in 0..sh {
        for x in 0..sw {
            let mut sum = [0f32; 3];
            for dy in 0..F {
                for dx in 0..F {
                    let c = image.pixels[((y * F + dy).min(h - 1)) * w + (x * F + dx).min(w - 1)];
                    sum[0] += c.r() as f32;
                    sum[1] += c.g() as f32;
                    sum[2] += c.b() as f32;
                }
            }
            px[y * sw + x] = sum.map(|s| s / (F * F) as f32);
        }
    }
    for _ in 0..3 {
        let src = px.clone();
        for y in 0..sh {
            for x in 0..sw {
                let mut sum = [0f32; 3];
                let mut n = 0.0;
                for (ox, oy) in [(-1i32, -1i32), (0, -1), (1, -1), (-1, 0), (0, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
                    let (nx, ny) = (x as i32 + ox, y as i32 + oy);
                    if nx >= 0 && ny >= 0 && (nx as usize) < sw && (ny as usize) < sh {
                        let c = src[ny as usize * sw + nx as usize];
                        sum[0] += c[0];
                        sum[1] += c[1];
                        sum[2] += c[2];
                        n += 1.0;
                    }
                }
                px[y * sw + x] = sum.map(|s| s / n);
            }
        }
    }
    let pixels = px.iter().map(|c| Color32::from_rgb(c[0] as u8, c[1] as u8, c[2] as u8)).collect();
    ColorImage { size: [sw, sh], pixels, ..ColorImage::default() }
}

/// Draws a cell of a skin texture stretched over `rect`, keeping its
/// `corner` (in texture pixels) unstretched, like MyGUI's SubSkins.
fn nine_slice(painter: &Painter, tex: &TextureHandle, rect: Rect, cell: Rect, corner: Vec2, tint: Color32) {
    let [tw, th] = tex.size().map(|s| s as f32);
    let k = (rect.width() / (2.0 * corner.x).max(1.0)).min(rect.height() / (2.0 * corner.y).max(1.0)).min(1.0);
    let (cx, cy) = (corner.x * k, corner.y * k);
    let sx = [rect.left(), rect.left() + cx, rect.right() - cx, rect.right()];
    let sy = [rect.top(), rect.top() + cy, rect.bottom() - cy, rect.bottom()];
    let mut ux = [cell.left(), cell.left() + corner.x, cell.right() - corner.x, cell.right()];
    let mut uy = [cell.top(), cell.top() + corner.y, cell.bottom() - corner.y, cell.bottom()];
    // A zero-width middle stretches the single pixel column at the seam.
    if ux[2] - ux[1] < 1.0 {
        ux[1] -= 0.5;
        ux[2] = ux[1] + 1.0;
    }
    if corner.y > 0.0 && uy[2] - uy[1] < 1.0 {
        uy[1] -= 0.5;
        uy[2] = uy[1] + 1.0;
    }
    for row in 0..3 {
        for col in 0..3 {
            let screen = Rect::from_min_max(pos2(sx[col], sy[row]), pos2(sx[col + 1], sy[row + 1]));
            if screen.width() <= 0.0 || screen.height() <= 0.0 {
                continue;
            }
            let uv = Rect::from_min_max(
                pos2(ux[col] / tw, uy[row] / th),
                pos2(ux[col + 1] / tw, uy[row + 1] / th),
            );
            painter.image(tex.id(), screen, uv, tint);
        }
    }
}

/// Text in the game's header style: SemiBold, spaced out.
pub fn spaced(text: &str, size: f32, spacing: f32, color: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.append(
        text,
        0.0,
        TextFormat {
            font_id: FontId::new(size, FontFamily::Name("header".into())),
            color,
            extra_letter_spacing: spacing,
            ..Default::default()
        },
    );
    job
}

fn paint_centered(ui: &Ui, rect: Rect, job: LayoutJob) {
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, TEXT);
}

/// The big gold button (the game's StyledButtonLarge, e.g. PLAY).
pub fn gold_button(ui: &mut Ui, skin: &Skin, text: &str, size: Vec2, enabled: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let hot = enabled && (resp.hovered() || resp.is_pointer_button_down_on());
    if let Some(tex) = &skin.styled {
        let col = if !enabled { 0.0 } else if hot { 60.0 } else { 30.0 };
        nine_slice(ui.painter(), tex, rect, Rect::from_min_size(pos2(col, 0.0), vec2(30.0, 69.0)), vec2(12.0, 0.0), Color32::WHITE);
    } else {
        let fill = if !enabled { DIM } else if hot { Color32::from_rgb(0xFF, 0xDE, 0x7A) } else { ACCENT };
        ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
    }
    let color = if enabled { ON_ACCENT } else { MUTED };
    paint_centered(ui, rect, spaced(text, size.y * 0.42, 2.0, color));
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// An outlined button (the game's SecondaryButton, e.g. DELETE).
pub fn secondary_button(ui: &mut Ui, skin: &Skin, text: &str, size: Vec2, enabled: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let pressed = enabled && resp.is_pointer_button_down_on();
    let hot = enabled && resp.hovered();
    if let Some(tex) = &skin.secondary {
        let col = if pressed { 48.0 } else if hot { 24.0 } else { 0.0 };
        let tint = if enabled { Color32::WHITE } else { Color32::from_white_alpha(90) };
        nine_slice(ui.painter(), tex, rect, Rect::from_min_size(pos2(col, 0.0), vec2(24.0, 42.0)), vec2(12.0, 12.0), tint);
    } else {
        let stroke = if pressed || hot { ACCENT } else { MUTED };
        ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.5, stroke), StrokeKind::Inside);
    }
    let color = if enabled { TEXT } else { DIM };
    paint_centered(ui, rect, spaced(text, (size.y * 0.36).min(15.0), 1.0, color));
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// The game's checkmark box.
pub fn paint_check(ui: &Ui, skin: &Skin, rect: Rect, on: bool, hot: bool) {
    let tex = if on { &skin.check_on } else { &skin.check_off };
    if let Some(tex) = tex {
        let tint = if hot && !on { Color32::from_rgb(0xFF, 0xF0, 0xC0) } else { Color32::WHITE };
        ui.painter().image(tex.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint);
    } else {
        let stroke = if on || hot { ACCENT } else { MUTED };
        ui.painter().rect_stroke(rect, CornerRadius::same(5), Stroke::new(2.0, stroke), StrokeKind::Inside);
        if on {
            ui.painter().rect_filled(rect.shrink(5.0), CornerRadius::same(2), ACCENT);
        }
    }
}

/// Paints the blurred background art (cover-fitted) with a dark veil.
pub fn paint_background(ui: &Ui, skin: &Skin, rect: Rect) {
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(0x14, 0x17, 0x1A));
    if let Some(tex) = &skin.background {
        let [w, h] = tex.size().map(|s| s as f32);
        let scale = (rect.width() / w).max(rect.height() / h);
        let shown = vec2(rect.width() / (w * scale), rect.height() / (h * scale));
        let uv = Rect::from_center_size(pos2(0.5, 0.5), shown);
        painter.image(tex.id(), rect, uv, Color32::WHITE);
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(110));
    }
}

/// A red button for destructive actions.
pub fn danger_button(ui: &mut Ui, text: &str, size: Vec2) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hot = resp.hovered() || resp.is_pointer_button_down_on();
    let fill = if hot { DANGER } else { Color32::from_rgb(0x8E, 0x34, 0x2B) };
    ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
    paint_centered(ui, rect, spaced(text, (size.y * 0.36).min(15.0), 1.0, TEXT));
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// An on/off switch (for a mod inside a profile).
pub fn switch(ui: &mut Ui, on: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(44.0, 24.0), Sense::click());
    let hot = resp.hovered();
    let track = if on { ACCENT } else if hot { DIM } else { Color32::from_rgb(0x3A, 0x3B, 0x3F) };
    ui.painter().rect_filled(rect, CornerRadius::same(12), track);
    let x = if on { rect.right() - 12.0 } else { rect.left() + 12.0 };
    ui.painter().circle_filled(pos2(x, rect.center().y), 8.0, if on { ON_ACCENT } else { TEXT });
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A search field with a hint.
pub fn search_box(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    ui.add(egui::TextEdit::singleline(text).desired_width(width).hint_text(hint).margin(vec2(12.0, 9.0)))
}

/// A page tab with an accent underline when active.
pub fn tab(ui: &mut Ui, text: &str, active: bool) -> Response {
    let job = spaced(text, 15.0, 2.0, if active { ACCENT } else { MUTED });
    let galley = ui.painter().layout_job(job);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + vec2(8.0, 18.0), Sense::click());
    let color = if active { ACCENT } else if resp.hovered() { TEXT } else { MUTED };
    ui.painter().galley(pos2(rect.left() + 4.0, rect.top() + 4.0), galley, color);
    if active {
        let bar = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 3.0), rect.right_bottom());
        ui.painter().rect_filled(bar, CornerRadius::same(1), ACCENT);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Small icons drawn with shapes (the game's font has no symbol glyphs).
#[derive(Clone, Copy)]
pub enum Glyph {
    Close,
    Dots,
    Gear,
}

/// A small square icon button.
pub fn icon_button(ui: &mut Ui, glyph: Glyph, tip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(6), ROW_HOVER);
    }
    let color = if resp.hovered() { TEXT } else { MUTED };
    let c = rect.center();
    match glyph {
        Glyph::Close => {
            let s = 6.0;
            let stroke = Stroke::new(2.0, color);
            ui.painter().line_segment([c + vec2(-s, -s), c + vec2(s, s)], stroke);
            ui.painter().line_segment([c + vec2(-s, s), c + vec2(s, -s)], stroke);
        }
        Glyph::Dots => {
            for dx in [-7.0, 0.0, 7.0] {
                ui.painter().circle_filled(c + vec2(dx, 0.0), 2.2, color);
            }
        }
        Glyph::Gear => {
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::TAU / 8.0;
                let d = vec2(a.cos(), a.sin());
                ui.painter().line_segment([c + d * 5.0, c + d * 9.0], Stroke::new(3.0, color));
            }
            ui.painter().circle_stroke(c, 5.5, Stroke::new(2.5, color));
        }
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip)
}

/// Header-style text shortened with "..." until it fits `max_w`.
pub fn fitted(ui: &Ui, text: &str, size: f32, spacing: f32, color: Color32, max_w: f32) -> std::sync::Arc<egui::Galley> {
    let mut galley = ui.painter().layout_job(spaced(text, size, spacing, color));
    let chars: Vec<char> = text.chars().collect();
    let mut n = chars.len();
    while galley.size().x > max_w && n > 1 {
        n -= 1;
        let short: String = chars[..n].iter().collect::<String>().trim_end().to_owned() + "...";
        galley = ui.painter().layout_job(spaced(&short, size, spacing, color));
    }
    galley
}
