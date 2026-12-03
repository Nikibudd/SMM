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
//! The game only sees files that existed when it started, so an image made
//! during a session shows from the next start on.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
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
}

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
                Ok(png) => written.push(png),
                Err(e) => {
                    let _ = std::fs::write(path.with_extension("error.txt"), format!("{e:#}\n"));
                }
            }
        }
    }
    written
}

/// Converts the requests of every instance in `instances`.
pub fn convert_all(instances: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(instances) else { return Vec::new() };
    entries.flatten().filter(|e| e.path().is_dir()).flat_map(|e| convert_instance(&e.path())).collect()
}

/// Converts new requests in the background every 2 seconds for as long as
/// SMM runs, so the game gets its images while it's running.
pub fn watch(instances: PathBuf) {
    std::thread::spawn(move || loop {
        convert_all(&instances);
        std::thread::sleep(std::time::Duration::from_secs(2));
    });
}

fn is_request(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    name.ends_with(".json") && !name.ends_with(".done.json")
}

/// Whether the request was converted after it last changed.
fn is_done(request: &Path) -> bool {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    match (modified(request), modified(&request.with_extension("done.json"))) {
        (Some(req), Some(done)) => done >= req,
        _ => false,
    }
}

/// Converts one request into a PNG next to it, then marks it done.
pub fn convert(request: &Path) -> Result<PathBuf> {
    let out_dir = request.parent().expect("a request is in a folder");
    let text = std::fs::read_to_string(request).with_context(|| format!("Couldn't read {}", request.display()))?;
    let req: Request = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .with_context(|| format!("{} isn't an image request", request.display()))?;
    let pixels = decode(&req)?;
    let (width, height, pixels) = upscale(req.width, req.height, pixels, req.scale);

    let png = out_dir.join(&req.output);
    let tmp = out_dir.join(format!("{}.tmp", req.output));
    write_png(&tmp, width, height, &pixels).with_context(|| format!("Couldn't write {}", png.display()))?;
    std::fs::rename(&tmp, &png).with_context(|| format!("Couldn't write {}", png.display()))?;

    let done = serde_json::json!({ "output": req.output });
    std::fs::write(request.with_extension("done.json"), serde_json::to_string_pretty(&done)?)?;
    let _ = std::fs::remove_file(request.with_extension("error.txt"));
    Ok(png)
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
    if req.encoding != "rgb444-b64" {
        bail!("unknown encoding {:?} (expected \"rgb444-b64\")", req.encoding);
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
        t.write(r"inst\Survival\SmmImages\junk.json", "{ not json");

        assert!(convert_instance(&t.path("inst")).is_empty());
        assert!(t.read(r"inst\Survival\SmmImages\escape.error.txt").contains("plain .png file name"));
        assert!(t.read(r"inst\Survival\SmmImages\short.error.txt").contains("row 0 has 2 characters"));
        assert!(t.read(r"inst\Survival\SmmImages\junk.error.txt").contains("isn't an image request"));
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

    #[test]
    fn done_and_error_files_are_not_requests() {
        assert!(is_request(Path::new("map.json")));
        assert!(!is_request(Path::new("map.done.json")));
        assert!(!is_request(Path::new("map.error.txt")));
        assert!(!is_request(Path::new("map.png")));
    }
}
