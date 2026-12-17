//! Images for mods: game scripts can only write JSON (`sm.json.save`), so a
//! mod that needs a picture made at runtime (like a map of the world it just
//! generated) saves an image request, and SMM turns it into a PNG the game
//! can show while it runs.
//!
//! A request is a `.json` file in a `SmmImages` folder at the top of a
//! content folder of an instance (`Survival\SmmImages`, `Data\SmmImages`, ...):
//!
//! ```json
//! { "smm_image": 1, "output": "minimap_123.png", "width": 2, "height": 1,
//!   "encoding": "rgb444-b64", "rows": ["//AA"] }
//! ```
//!
//! `rows` run top to bottom; with `rgb444-b64` every pixel is 2 base64
//! characters holding 4 bits each of red, green and blue. An optional
//! `"scale": n` (1 to 8) writes every pixel as an n x n block, so the game's
//! texture filtering only softens the block edges and a zoomed-in image stays
//! crisp instead of blurry. SMM writes the PNG
//! next to the request (the game loads it by its full path, e.g. the texture
//! `$SURVIVAL_DATA/SmmImages/<output>`), then `<request>.done.json` so
//! scripts can tell it's ready. A request it can't convert gets a
//! `<request>.error.txt` instead.
//!
//! The game only loads textures from files that existed when it started,
//! so a plain request's image shows from the next start on. A request with
//! `"slot": true` can be shown in the same session: at launch SMM puts
//! placeholder PNGs into `SmmImages\slots` (`slot_4608x3584_0.png`, ...), and
//! the game reads a texture's pixels only when it first draws it, but takes
//! its size from the file at start. So slots come in the sizes mods ask for
//! (`image_slots` in mod.json); SMM puts the finished image into a free slot,
//! resized (nearest neighbour) if no free slot has its size, and then writes
//! `<request>.ready.json` (a new file: `sm.json.open` caches files it has
//! read, but sees new ones), e.g. `{ "slot": "slots/slot_4608x3584_0.png",
//! "width": 4608, "height": 3584 }`. A slot the game has drawn keeps its
//! texture for the session, so every slot is used once per session, and a
//! request gets one slot per session.
//!
//! For multiplayer, `"b64": true` also writes `<request>.b64.json`: the image
//! (unscaled) as a PNG in base64 chunks, `{ "width", "height", "chunks" }`,
//! which a script can read and send to other players, about 8x smaller than
//! the rows. Their scripts hand it to their SMM as a request with
//! `"encoding": "png-b64"` and the chunks as `rows`.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Folder name that holds requests and their PNGs.
pub const FOLDER: &str = "SmmImages";
const MAX_SIZE: u32 = 8192;
const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

#[derive(Deserialize)]
struct Request {
    #[serde(deserialize_with = "whole_number")]
    smm_image: u32,
    output: String,
    #[serde(deserialize_with = "whole_number")]
    width: u32,
    #[serde(deserialize_with = "whole_number")]
    height: u32,
    encoding: String,
    rows: Vec<String>,
    #[serde(default = "one", deserialize_with = "whole_number")]
    scale: u32,
    /// Also show it in this session, through a slot.
    #[serde(default)]
    slot: bool,
    /// Also write the PNG as base64 (`<request>.b64.json`).
    #[serde(default)]
    b64: bool,
}

/// Characters per chunk in a `.b64.json` (one network message's worth).
const B64_CHUNK: usize = 16384;

/// Slots of one size, per `SmmImages` folder (`image_slots` in mod.json).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotSpec {
    pub count: u32,
    pub width: u32,
    pub height: u32,
}

/// Slots every instance gets, for mods that don't say.
const DEFAULT_SLOTS: SlotSpec = SlotSpec { count: 8, width: 1024, height: 1024 };
/// The most slots per size.
const MAX_SLOTS: u32 = 64;
const SLOTS: &str = "slots";

fn one() -> u32 {
    1
}

/// Lua numbers are floats, so `sm.json.save` writes `896` as `896.0`.
fn whole_number<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<u32, D::Error> {
    let v = f64::deserialize(d)?;
    if v.fract() != 0.0 || !(0.0..=u32::MAX as f64).contains(&v) {
        return Err(serde::de::Error::custom(format!("expected a whole number, got {v}")));
    }
    Ok(v as u32)
}

/// Converts every new or changed request in the instance. Returns the PNGs
/// written; a request that fails gets an `.error.txt` and doesn't stop the rest.
pub fn convert_instance(instance: &Path) -> Vec<PathBuf> {
    let mut written = Vec::new();
    let Ok(entries) = std::fs::read_dir(instance) else { return written };
    for entry in entries.flatten() {
        let dir = entry.path().join(FOLDER);
        let Ok(requests) = std::fs::read_dir(&dir) else { continue };
        for request in requests.flatten() {
            let path = request.path();
            if !is_request(&path) || is_done(&path) {
                continue;
            }
            match convert(&path) {
                Ok(Some(png)) => written.push(png),
                Ok(None) => {}
                Err(e) => {
                    let _ = std::fs::write(path.with_extension("error.txt"), format!("{e:#}\n"));
                }
            }
        }
    }
    written
}

/// Converts the instance's new requests every second while the game process
/// `pid` runs (`smm watch`, started next to the game), and logs to
/// `Logs\smm-images.log`.
pub fn watch_game(instance: &Path, pid: u32) {
    let log = |line: String| {
        use std::io::Write;
        let dir = instance.join("Logs");
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("smm-images.log")) {
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let _ = writeln!(f, "[{secs}] {line}");
        }
    };
    log(format!("watching for image requests while the game (pid {pid}) runs"));
    while crate::game::pid_running(pid) {
        for png in convert_instance(instance) {
            log(format!("wrote {}", png.display()));
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    log("the game has closed".into());
}

fn is_request(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    name.ends_with(".json")
        && !name.ends_with(".done.json")
        && !name.ends_with(".ready.json")
        && !name.ends_with(".b64.json")
}

/// Whether the request was converted after it last changed.
fn is_done(request: &Path) -> bool {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    match (modified(request), modified(&request.with_extension("done.json"))) {
        (Some(req), Some(done)) => done >= req,
        _ => false,
    }
}

/// Converts one request into a PNG next to it, then marks it done. Returns
/// `None` for a JSON file that isn't meant for SMM (no `smm_image`), e.g. a
/// mod's own settings in the folder.
pub fn convert(request: &Path) -> Result<Option<PathBuf>> {
    let out_dir = request.parent().expect("a request is in a folder");
    let text = std::fs::read_to_string(request).with_context(|| format!("Couldn't read {}", request.display()))?;
    if !text.contains("smm_image") {
        return Ok(None);
    }
    let req: Request = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .with_context(|| format!("{} isn't an image request", request.display()))?;
    let pixels = decode(&req)?;
    if req.b64 {
        write_b64(&request.with_extension("b64.json"), req.width, req.height, &pixels)?;
    }
    let (width, height, pixels) = upscale(req.width, req.height, pixels, req.scale);

    let png = out_dir.join(&req.output);
    let tmp = out_dir.join(format!("{}.tmp", req.output));
    write_png(&tmp, width, height, &pixels).with_context(|| format!("Couldn't write {}", png.display()))?;
    std::fs::rename(&tmp, &png).with_context(|| format!("Couldn't write {}", png.display()))?;

    let done = serde_json::json!({ "output": req.output });
    std::fs::write(request.with_extension("done.json"), serde_json::to_string_pretty(&done)?)?;
    let _ = std::fs::remove_file(request.with_extension("error.txt"));
    if req.slot {
        fill_slot(request, width, height, &pixels)?;
    }
    Ok(Some(png))
}

/// Puts the image into a free slot and writes `<request>.ready.json`. A
/// request that already has one this session keeps it: the game has cached
/// that file, so a second one couldn't be seen anyway.
fn fill_slot(request: &Path, width: u32, height: u32, rgb: &[u8]) -> Result<()> {
    let ready = request.with_extension("ready.json");
    if ready.exists() {
        return Ok(());
    }
    let dir = request.parent().expect("a request is in a folder");
    let used = used_slots(dir);
    let free: Vec<(String, u32, u32)> = std::fs::read_dir(dir.join(SLOTS))
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    let (w, h) = slot_size(&name)?;
                    Some((format!("{SLOTS}/{name}"), w, h))
                })
                .filter(|(slot, _, _)| !used.contains(slot))
                .collect()
        })
        .unwrap_or_default();
    let area = |w: u32, h: u32| w as u64 * h as u64;
    // Its own size, else the smallest that holds it, else the biggest.
    let pick = free
        .iter()
        .find(|(_, w, h)| (*w, *h) == (width, height))
        .or_else(|| free.iter().filter(|(_, w, h)| *w >= width && *h >= height).min_by_key(|(_, w, h)| area(*w, *h)))
        .or_else(|| free.iter().max_by_key(|(_, w, h)| area(*w, *h)));
    let Some((slot, sw, sh)) = pick.cloned() else {
        bail!("no free image slot in {} (a mod asks for slots with \"image_slots\" in its mod.json)", dir.display());
    };
    let target = dir.join(&slot);
    let tmp = target.with_extension("png.tmp");
    let pixels = if (sw, sh) == (width, height) { rgb.to_vec() } else { resize(width, height, rgb, sw, sh) };
    write_png(&tmp, sw, sh, &pixels).with_context(|| format!("Couldn't write {}", target.display()))?;
    std::fs::rename(&tmp, &target).with_context(|| format!("Couldn't write {}", target.display()))?;
    let info = serde_json::json!({ "slot": slot, "width": width, "height": height });
    write_new(&ready, &serde_json::to_string_pretty(&info)?)
}

/// `slot_4608x3584_0.png` -> (4608, 3584).
fn slot_size(name: &str) -> Option<(u32, u32)> {
    let rest = name.strip_prefix("slot_")?.strip_suffix(".png")?;
    let (size, _index) = rest.split_once('_')?;
    let (w, h) = size.split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// Nearest-neighbour resize of RGB pixels.
fn resize(width: u32, height: u32, rgb: &[u8], to_w: u32, to_h: u32) -> Vec<u8> {
    let (w, h, tw, th) = (width as usize, height as usize, to_w as usize, to_h as usize);
    let mut out = Vec::with_capacity(tw * th * 3);
    for y in 0..th {
        let row = &rgb[(y * h / th) * w * 3..][..w * 3];
        for x in 0..tw {
            out.extend_from_slice(&row[(x * w / tw) * 3..][..3]);
        }
    }
    out
}

/// The slots named by this session's `.ready.json` files.
fn used_slots(dir: &Path) -> std::collections::HashSet<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Default::default() };
    entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".ready.json"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .filter_map(|v| v["slot"].as_str().map(str::to_string))
        .collect()
}

/// Writes a file the game may be polling for in one go, so it never reads
/// half of it (and caches that).
fn write_new(path: &Path, text: &str) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).with_context(|| format!("Couldn't write {}", path.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("Couldn't write {}", path.display()))?;
    Ok(())
}

/// The slots to make per `SmmImages` folder for these (enabled) mods: the
/// default ones plus what each mod asks for, per size.
pub fn slot_specs<'a>(mods: impl IntoIterator<Item = &'a crate::mods::Mod>) -> Vec<SlotSpec> {
    let mut specs: Vec<SlotSpec> = vec![DEFAULT_SLOTS];
    for spec in mods.into_iter().flat_map(|m| m.manifest.image_slots.iter()) {
        if spec.width == 0 || spec.height == 0 || spec.width > MAX_SIZE || spec.height > MAX_SIZE {
            continue;
        }
        match specs.iter_mut().find(|s| (s.width, s.height) == (spec.width, spec.height)) {
            Some(s) => s.count += spec.count,
            None => specs.push(spec.clone()),
        }
    }
    for s in &mut specs {
        s.count = s.count.min(MAX_SLOTS);
    }
    specs
}

/// Before a game start: fresh placeholder slots in every `SmmImages` folder
/// of the instance, and no `.ready.json` from the last session.
pub fn prepare_slots(instance: &Path, specs: &[SlotSpec]) -> Result<()> {
    let Ok(entries) = std::fs::read_dir(instance) else { return Ok(()) };
    let mut placeholders: Vec<Vec<u8>> = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path().join(FOLDER);
        let Ok(files) = std::fs::read_dir(&dir) else { continue };
        for file in files.flatten() {
            if file.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".ready.json") {
                std::fs::remove_file(file.path()).with_context(|| format!("Couldn't remove {}", file.path().display()))?;
            }
        }
        let slots = dir.join(SLOTS);
        if slots.is_dir() {
            std::fs::remove_dir_all(&slots).with_context(|| format!("Couldn't clear {}", slots.display()))?;
        }
        std::fs::create_dir_all(&slots)?;
        for (k, spec) in specs.iter().enumerate() {
            if placeholders.len() <= k {
                // Plain grey: a few KB even when big.
                let tmp = slots.join("placeholder.tmp");
                let n = spec.width as usize * spec.height as usize * 3;
                write_png(&tmp, spec.width, spec.height, &vec![128u8; n])?;
                placeholders.push(std::fs::read(&tmp)?);
                std::fs::remove_file(&tmp)?;
            }
            for i in 0..spec.count {
                let name = format!("slot_{}x{}_{i}.png", spec.width, spec.height);
                std::fs::write(slots.join(name), &placeholders[k])?;
            }
        }
    }
    Ok(())
}

/// The request's pixels as RGB bytes, top row first.
fn decode(req: &Request) -> Result<Vec<u8>> {
    if req.smm_image != 1 {
        bail!("unknown image request version {}", req.smm_image);
    }
    let name_ok = !req.output.is_empty()
        && req.output.to_ascii_lowercase().ends_with(".png")
        && !req.output.contains(['/', '\\', ':'])
        && !req.output.starts_with('.');
    if !name_ok {
        bail!("output must be a plain .png file name, got {:?}", req.output);
    }
    if req.width == 0 || req.height == 0 || req.width > MAX_SIZE || req.height > MAX_SIZE {
        bail!("image size {}x{} must be 1..={MAX_SIZE} on each side", req.width, req.height);
    }
    if !(1..=8).contains(&req.scale) {
        bail!("scale must be 1..=8, got {}", req.scale);
    }
    if req.width * req.scale > MAX_SIZE || req.height * req.scale > MAX_SIZE {
        bail!(
            "image size {}x{} at scale {} is over {MAX_SIZE} on a side",
            req.width,
            req.height,
            req.scale
        );
    }
    match req.encoding.as_str() {
        "rgb444-b64" => {}
        "png-b64" => return decode_png_b64(req),
        other => bail!("unknown encoding {other:?} (expected \"rgb444-b64\" or \"png-b64\")"),
    }
    if req.rows.len() != req.height as usize {
        bail!("{} rows for a height of {}", req.rows.len(), req.height);
    }
    let mut index = [255u8; 256];
    for (i, &c) in B64.iter().enumerate() {
        index[c as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(req.width as usize * req.height as usize * 3);
    for (y, row) in req.rows.iter().enumerate() {
        let row = row.as_bytes();
        if row.len() != req.width as usize * 2 {
            bail!("row {y} has {} characters, expected {}", row.len(), req.width * 2);
        }
        for pair in row.chunks_exact(2) {
            let (hi, lo) = (index[pair[0] as usize], index[pair[1] as usize]);
            if hi == 255 || lo == 255 {
                bail!("row {y} has a character outside base64");
            }
            // hi = r(4) g(2 high bits), lo = g(2 low bits) b(4)
            let r = hi >> 2;
            let g = ((hi & 3) << 2) | (lo >> 4);
            let b = lo & 15;
            out.extend([r * 17, g * 17, b * 17]);
        }
    }
    Ok(out)
}

/// A `png-b64` request: `rows` are base64 chunks of one PNG of the request's size.
fn decode_png_b64(req: &Request) -> Result<Vec<u8>> {
    let bytes = base64_decode(&req.rows.concat()).context("the rows aren't base64")?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().context("the rows aren't a PNG")?;
    let mut buf = vec![0; reader.output_buffer_size().context("the PNG is too big")?];
    let info = reader.next_frame(&mut buf).context("the rows aren't a PNG")?;
    if (info.width, info.height) != (req.width, req.height) {
        bail!("the PNG is {}x{}, not {}x{}", info.width, info.height, req.width, req.height);
    }
    buf.truncate(info.buffer_size());
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => bail!("unexpected palette PNG"),
    };
    Ok(buf
        .chunks_exact(channels)
        .flat_map(|px| if channels < 3 { [px[0], px[0], px[0]] } else { [px[0], px[1], px[2]] })
        .collect())
}

/// The image as a PNG in base64 chunks, for scripts to send to other players.
fn write_b64(path: &Path, width: u32, height: u32, rgb: &[u8]) -> Result<()> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::High);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(rgb)?;
        writer.finish()?;
    }
    let text = base64_encode(&bytes);
    // Base64 is ASCII, so byte chunks are whole characters.
    let chunks: Vec<&str> = text.as_bytes().chunks(B64_CHUNK).map(|c| std::str::from_utf8(c).unwrap()).collect();
    let json = serde_json::json!({ "width": width, "height": height, "chunks": chunks });
    write_new(path, &json.to_string())
}

fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(B64[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn base64_decode(text: &str) -> Result<Vec<u8>> {
    let mut index = [255u8; 256];
    for (i, &c) in B64.iter().enumerate() {
        index[c as usize] = i as u8;
    }
    let text = text.trim_end_matches('=').as_bytes();
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for &c in text {
        let v = index[c as usize];
        if v == 255 {
            bail!("{:?} isn't a base64 character", c as char);
        }
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

/// Repeats every RGB pixel as a `scale` x `scale` block (nearest neighbour).
fn upscale(width: u32, height: u32, rgb: Vec<u8>, scale: u32) -> (u32, u32, Vec<u8>) {
    if scale == 1 {
        return (width, height, rgb);
    }
    let (w, s) = (width as usize, scale as usize);
    let mut out = Vec::with_capacity(rgb.len() * s * s);
    for row in rgb.chunks_exact(w * 3) {
        let wide: Vec<u8> = row.chunks_exact(3).flat_map(|px| px.iter().copied().cycle().take(3 * s)).collect();
        for _ in 0..s {
            out.extend_from_slice(&wide);
        }
    }
    (width * scale, height * scale, out)
}

fn write_png(path: &Path, width: u32, height: u32, rgb: &[u8]) -> Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgb)?;
    writer.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    fn request(output: &str, width: u32, rows: &[&str]) -> String {
        serde_json::json!({
            "smm_image": 1, "output": output, "width": width, "height": rows.len(),
            "encoding": "rgb444-b64", "rows": rows,
        })
        .to_string()
    }

    fn read_png(path: &Path) -> (u32, u32, Vec<u8>) {
        let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        buf.truncate(info.buffer_size());
        (info.width, info.height, buf)
    }

    #[test]
    fn converts_a_request_into_a_png_next_to_it() {
        let t = TestDir::new("images-convert");
        // "//" = r15 g15 b15 (white), "AA" = black, "8A" = r15 g0 b0, "AP" = b15.
        t.write(r"inst\Survival\SmmImages\map.json", &request("map.png", 2, &["//AA", "8AAP"]));

        let written = convert_instance(&t.path("inst"));
        let png = t.path(r"inst\Survival\SmmImages\map.png");
        assert_eq!(written, vec![png.clone()]);
        let (w, h, px) = read_png(&png);
        assert_eq!((w, h), (2, 2));
        assert_eq!(px, vec![255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 0, 255]);

        let done: serde_json::Value = serde_json::from_str(&t.read(r"inst\Survival\SmmImages\map.done.json")).unwrap();
        assert_eq!(done["output"], "map.png");

        // Up to date: nothing to do the second time.
        assert!(convert_instance(&t.path("inst")).is_empty());
    }

    #[test]
    fn a_changed_request_is_converted_again() {
        let t = TestDir::new("images-again");
        let req = t.write(r"inst\Survival\SmmImages\map.json", &request("map.png", 1, &["AA"]));
        assert_eq!(convert_instance(&t.path("inst")).len(), 1);
        // A request newer than its .done.json counts as changed.
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options().write(true).open(&req).unwrap().set_modified(later).unwrap();
        assert_eq!(convert_instance(&t.path("inst")).len(), 1);
    }

    #[test]
    fn bad_requests_get_an_error_file() {
        let t = TestDir::new("images-bad");
        t.write(r"inst\Survival\SmmImages\escape.json", &request(r"..\..\evil.png", 1, &["AA"]));
        t.write(r"inst\Survival\SmmImages\short.json", &request("short.png", 2, &["AA"]));
        t.write(r"inst\Survival\SmmImages\junk.json", "{ not json, smm_image");
        t.write(r"inst\Survival\SmmImages\settings.json", r#"{ "zoom": 2 }"#);

        assert!(convert_instance(&t.path("inst")).is_empty());
        assert!(t.read(r"inst\Survival\SmmImages\escape.error.txt").contains("plain .png file name"));
        assert!(t.read(r"inst\Survival\SmmImages\short.error.txt").contains("row 0 has 2 characters"));
        assert!(t.read(r"inst\Survival\SmmImages\junk.error.txt").contains("isn't an image request"));
        assert!(!t.path(r"inst\Survival\SmmImages\settings.error.txt").exists());
        assert!(!t.path("evil.png").exists());
        assert!(!t.path(r"inst\Survival\SmmImages\short.png").exists());
    }

    #[test]
    fn accepts_numbers_written_as_floats() {
        // What sm.json.save writes: every number is a float.
        let t = TestDir::new("images-floats");
        t.write(
            r"inst\Survival\SmmImages\lua.json",
            r#"{ "encoding" : "rgb444-b64", "height" : 1.0, "output" : "lua.png", "rows" : [ "//" ], "smm_image" : 1.0, "width" : 1.0 }"#,
        );
        assert_eq!(convert_instance(&t.path("inst")).len(), 1);
        t.write(
            r"inst\Survival\SmmImages\half.json",
            r#"{ "encoding" : "rgb444-b64", "height" : 1.5, "output" : "half.png", "rows" : [ "//" ], "smm_image" : 1, "width" : 1 }"#,
        );
        assert!(convert_instance(&t.path("inst")).is_empty());
        assert!(t.read(r"inst\Survival\SmmImages\half.error.txt").contains("whole number"));
    }

    #[test]
    fn scale_writes_blocks_of_pixels() {
        let t = TestDir::new("images-scale");
        let mut req: serde_json::Value = serde_json::from_str(&request("big.png", 2, &["8AAP"])).unwrap();
        req["scale"] = serde_json::json!(3.0);
        t.write(r"inst\Survival\SmmImages\big.json", &req.to_string());

        assert_eq!(convert_instance(&t.path("inst")).len(), 1);
        let (w, h, px) = read_png(&t.path(r"inst\Survival\SmmImages\big.png"));
        assert_eq!((w, h), (6, 3));
        let red = [255, 0, 0];
        let blue = [0, 0, 255];
        let row: Vec<u8> = [red, red, red, blue, blue, blue].concat();
        assert_eq!(px, [row.clone(), row.clone(), row].concat());
    }

    #[test]
    fn scale_is_limited() {
        let t = TestDir::new("images-scale-limit");
        let mut req: serde_json::Value = serde_json::from_str(&request("x.png", 1, &["AA"])).unwrap();
        req["scale"] = serde_json::json!(9);
        t.write(r"inst\Survival\SmmImages\nine.json", &req.to_string());
        req["scale"] = serde_json::json!(8);
        req["width"] = serde_json::json!(1100);
        req["rows"] = serde_json::json!(["AA".repeat(1100)]);
        t.write(r"inst\Survival\SmmImages\wide.json", &req.to_string());

        assert!(convert_instance(&t.path("inst")).is_empty());
        assert!(t.read(r"inst\Survival\SmmImages\nine.error.txt").contains("scale must be 1..=8"));
        assert!(t.read(r"inst\Survival\SmmImages\wide.error.txt").contains("over 8192"));
    }

    fn slot_request(output: &str, width: u32, rows: &[&str]) -> String {
        let mut req: serde_json::Value = serde_json::from_str(&request(output, width, rows)).unwrap();
        req["slot"] = serde_json::json!(true);
        req.to_string()
    }

    fn ready(t: &TestDir, name: &str) -> serde_json::Value {
        serde_json::from_str(&t.read(&format!(r"inst\Survival\SmmImages\{name}.ready.json"))).unwrap()
    }

    #[test]
    fn a_slot_request_fills_a_free_slot_once_per_session() {
        let t = TestDir::new("images-slots");
        let inst = t.path("inst");
        let images = t.path(r"inst\Survival\SmmImages");
        t.write(r"inst\Survival\SmmImages\README.txt", "mod file");
        prepare_slots(&inst, &[SlotSpec { count: 2, width: 2, height: 1 }]).unwrap();
        assert_eq!(read_png(&images.join(r"slots\slot_2x1_1.png")).0, 2);

        t.write(r"inst\Survival\SmmImages\a.json", &slot_request("a.png", 2, &["//AA"]));
        t.write(r"inst\Survival\SmmImages\b.json", &slot_request("b.png", 2, &["AA//"]));
        t.write(r"inst\Survival\SmmImages\c.json", &slot_request("c.png", 2, &["AAAA"]));
        convert_instance(&inst);

        let (a, b) = (ready(&t, "a"), ready(&t, "b"));
        assert_ne!(a["slot"], b["slot"]);
        assert_eq!((a["width"].as_u64(), a["height"].as_u64()), (Some(2), Some(1)));
        let (_, _, px) = read_png(&images.join(a["slot"].as_str().unwrap()));
        assert_eq!(px, vec![255, 255, 255, 0, 0, 0]);
        // Two slots, three requests: the third gets an error, but its PNG is
        // still made for the next start.
        assert!(t.read(r"inst\Survival\SmmImages\c.error.txt").contains("no free image slot"));
        assert!(t.path(r"inst\Survival\SmmImages\c.png").is_file());

        // A changed request is converted again but keeps its slot.
        let first = t.read(r"inst\Survival\SmmImages\a.ready.json");
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        let path = t.path(r"inst\Survival\SmmImages\a.json");
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
        assert_eq!(convert_instance(&inst).len(), 1);
        assert_eq!(t.read(r"inst\Survival\SmmImages\a.ready.json"), first);

        // The next launch: fresh placeholders, no ready files, mod files kept.
        prepare_slots(&inst, &[SlotSpec { count: 2, width: 2, height: 1 }]).unwrap();
        assert!(!t.path(r"inst\Survival\SmmImages\a.ready.json").exists());
        assert_eq!(read_png(&images.join(a["slot"].as_str().unwrap())).2, vec![128; 6]);
        assert!(t.path(r"inst\Survival\SmmImages\README.txt").is_file());
        // Content folders without SmmImages get nothing.
        assert!(!t.path(r"inst\Data\SmmImages").exists());
    }

    #[test]
    fn a_slot_of_another_size_gets_the_image_resized() {
        let t = TestDir::new("images-slot-sizes");
        let inst = t.path("inst");
        let images = t.path(r"inst\Survival\SmmImages");
        t.write(r"inst\Survival\SmmImages\README.txt", "mod file");
        let specs = [SlotSpec { count: 1, width: 8, height: 8 }, SlotSpec { count: 1, width: 4, height: 2 }];
        prepare_slots(&inst, &specs).unwrap();
        // 2x1 fits both; the smaller one is picked, and the image doubled.
        t.write(r"inst\Survival\SmmImages\a.json", &slot_request("a.png", 2, &["//AA"]));
        convert_instance(&inst);
        let a = ready(&t, "a");
        assert_eq!(a["slot"], "slots/slot_4x2_0.png");
        let (w, h, px) = read_png(&images.join("slots/slot_4x2_0.png"));
        assert_eq!((w, h), (4, 2));
        let row: Vec<u8> = [[255u8; 6].as_slice(), &[0u8; 6]].concat();
        assert_eq!(px, [row.clone(), row].concat());
    }

    #[test]
    fn base64_round_trips() {
        for bytes in [&b""[..], b"f", b"fo", b"foo", b"foob", b"\xff\x00\x80"] {
            assert_eq!(base64_decode(&base64_encode(bytes)).unwrap(), bytes);
        }
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert!(base64_decode("a*b").is_err());
    }

    #[test]
    fn a_png_travels_as_base64_and_back() {
        // The host's request asks for base64; another player's SMM gets the
        // chunks as a png-b64 request and makes the same image.
        let t = TestDir::new("images-b64");
        let mut req: serde_json::Value = serde_json::from_str(&request("a.png", 2, &["//AA", "8AAP"])).unwrap();
        req["b64"] = serde_json::json!(true);
        req["scale"] = serde_json::json!(2);
        t.write(r"host\Survival\SmmImages\a.json", &req.to_string());
        convert_instance(&t.path("host"));
        let b64: serde_json::Value = serde_json::from_str(&t.read(r"host\Survival\SmmImages\a.b64.json")).unwrap();
        assert_eq!((b64["width"].as_u64(), b64["height"].as_u64()), (Some(2), Some(2)));
        // The .b64.json is output, not a request.
        convert_instance(&t.path("host"));
        assert!(!t.path(r"host\Survival\SmmImages\a.b64.error.txt").exists());

        let friend = serde_json::json!({
            "smm_image": 1, "output": "a.png", "width": 2, "height": 2, "scale": 2,
            "encoding": "png-b64", "rows": b64["chunks"],
        });
        t.write(r"friend\Survival\SmmImages\a.json", &friend.to_string());
        convert_instance(&t.path("friend"));
        assert_eq!(
            read_png(&t.path(r"friend\Survival\SmmImages\a.png")),
            read_png(&t.path(r"host\Survival\SmmImages\a.png"))
        );

        // Big images come in several chunks.
        let rows: Vec<String> = (0..64).map(|y| (0..256).map(|x| ["//", "AA", "8A", "AP"][(x * 7 + y * 3) % 4]).collect()).collect();
        let mut req: serde_json::Value = serde_json::from_str(&request("big.png", 256, &[])).unwrap();
        req["rows"] = serde_json::json!(rows);
        req["height"] = serde_json::json!(64);
        req["b64"] = serde_json::json!(true);
        t.write(r"host\Survival\SmmImages\big.json", &req.to_string());
        convert_instance(&t.path("host"));
        let b64: serde_json::Value = serde_json::from_str(&t.read(r"host\Survival\SmmImages\big.b64.json")).unwrap();
        let chunks = b64["chunks"].as_array().unwrap();
        assert!(chunks.iter().all(|c| c.as_str().unwrap().len() <= B64_CHUNK));

        // A wrong size or junk is an error.
        let mut bad = friend.clone();
        bad["width"] = serde_json::json!(3);
        t.write(r"friend\Survival\SmmImages\bad.json", &bad.to_string());
        bad["width"] = serde_json::json!(2);
        bad["rows"] = serde_json::json!(["AAAA"]);
        t.write(r"friend\Survival\SmmImages\junk.json", &bad.to_string());
        convert_instance(&t.path("friend"));
        assert!(t.read(r"friend\Survival\SmmImages\bad.error.txt").contains("not 3x2"));
        assert!(t.read(r"friend\Survival\SmmImages\junk.error.txt").contains("aren't a PNG"));
    }

    #[test]
    fn slot_specs_add_up_per_size() {
        let m = |slots: Vec<SlotSpec>| crate::mods::Mod {
            manifest: crate::mods::Manifest {
                id: "m".into(),
                name: "m".into(),
                version: String::new(),
                author: String::new(),
                description: String::new(),
                game_build: None,
                image_slots: slots,
                settings: Vec::new(),
                depends: Vec::new(),
            },
            dir: PathBuf::new(),
            native: Vec::new(),
        };
        let a = m(vec![SlotSpec { count: 2, width: 4608, height: 3584 }]);
        let b = m(vec![SlotSpec { count: 100, width: 4608, height: 3584 }, SlotSpec { count: 1, width: 9000, height: 1 }]);
        let specs = slot_specs([&a, &b]);
        assert_eq!(specs, vec![DEFAULT_SLOTS, SlotSpec { count: MAX_SLOTS, width: 4608, height: 3584 }]);
    }

    #[test]
    fn done_and_error_files_are_not_requests() {
        assert!(is_request(Path::new("map.json")));
        assert!(!is_request(Path::new("map.done.json")));
        assert!(!is_request(Path::new("map.ready.json")));
        assert!(!is_request(Path::new("map.b64.json")));
        assert_eq!(slot_size("slot_4608x3584_12.png"), Some((4608, 3584)));
        assert_eq!(slot_size("placeholder.tmp"), None);
        assert!(!is_request(Path::new("map.error.txt")));
        assert!(!is_request(Path::new("map.png")));
    }
}
