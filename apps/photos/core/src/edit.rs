//! Basic photo edits, kept as a recipe and never written into the photo.
//!
//! LiteAura's Photos opened a photo in its editor (the former Image plugin):
//! a document with dials, looks, crop, text and drawings, kept in the
//! database with an undo history, and "Save a copy" wrote the result to
//! Pictures. Lite keeps the part a photo library needs, with the same
//! rules: the eight dials with LiteAura's names, ranges and maths
//! (`DIAL_ORDER`: brightness, contrast, exposure, vibrance, saturation,
//! blur, sharpen, vignette), quarter turns, flips, a crop with LiteAura's
//! ratios, undo and redo. The recipe is stored per photo
//! (`photos_edits`), so an edit can be picked up again, and the original
//! file is never changed: "Save a copy" renders the full picture and writes
//! a new file next to it, which the library then indexes.
//!
//! Rendering works on RGBA in memory. Geometry first (turns, flips, crop),
//! then the tone: brightness, contrast and exposure are all per-channel
//! curves, so they fold into one 256-entry table and cost one lookup per
//! channel; vibrance and saturation go through HSL like LiteAura's; blur and
//! sharpen use three box passes (a close Gaussian) whose radius scales with
//! the picture, so a preview at screen size looks like the saved file.

use image::{imageops, RgbaImage};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::as_text;

/// LiteAura's dials, in the order they apply.
pub const DIAL_ORDER: [&str; 8] = ["brightness", "contrast", "exposure", "vibrance", "saturation", "blur", "sharpen", "vignette"];

/// Each dial's range and step (LiteAura's `ADJUST_DIALS`).
pub const DIAL_RANGE: [(f32, f32, f32); 8] = [(-100.0, 100.0, 1.0), (-100.0, 100.0, 1.0), (-2.0, 2.0, 0.05), (-100.0, 100.0, 1.0), (-100.0, 100.0, 1.0), (0.0, 20.0, 1.0), (0.0, 200.0, 5.0), (0.0, 100.0, 1.0)];

/// LiteAura's crop ratios: free, the original's, then fixed ones.
pub const RATIOS: [(&str, f32); 7] = [("free", 0.0), ("original", -1.0), ("1:1", 1.0), ("4:3", 4.0 / 3.0), ("3:2", 1.5), ("16:9", 16.0 / 9.0), ("9:16", 9.0 / 16.0)];

/// A crop box in fractions of the turned picture.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Crop {
    pub const FULL: Crop = Crop { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };

    pub fn is_full(&self) -> bool {
        self.x <= 0.0005 && self.y <= 0.0005 && self.w >= 0.9995 && self.h >= 0.9995
    }

    /// Kept inside the picture, at least 2 % a side.
    pub fn clamped(self) -> Crop {
        let w = self.w.clamp(0.02, 1.0);
        let h = self.h.clamp(0.02, 1.0);
        Crop { x: self.x.clamp(0.0, 1.0 - w), y: self.y.clamp(0.0, 1.0 - h), w, h }
    }

    /// The pixel box in a `w` x `h` picture.
    pub fn pixels(&self, w: u32, h: u32) -> (u32, u32, u32, u32) {
        let c = self.clamped();
        let x = (c.x * w as f32).round() as u32;
        let y = (c.y * h as f32).round() as u32;
        let cw = ((c.w * w as f32).round() as u32).clamp(1, w.saturating_sub(x).max(1));
        let ch = ((c.h * h as f32).round() as u32).clamp(1, h.saturating_sub(y).max(1));
        (x.min(w - 1), y.min(h - 1), cw, ch)
    }

    /// The largest box of `ratio` (width over height, in pixels of a
    /// `w` x `h` picture) centred in the picture.
    pub fn centred(ratio: f32, w: u32, h: u32) -> Crop {
        if ratio <= 0.0 || w == 0 || h == 0 {
            return Crop::FULL;
        }
        let pic = w as f32 / h as f32;
        let (cw, ch) = if ratio > pic { (1.0, pic / ratio) } else { (ratio / pic, 1.0) };
        Crop { x: (1.0 - cw) / 2.0, y: (1.0 - ch) / 2.0, w: cw, h: ch }
    }
}

/// What the user did to one photo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Recipe {
    /// Quarter turns clockwise (0 to 3).
    pub turns: u8,
    pub flip_h: bool,
    pub flip_v: bool,
    /// In fractions of the picture after turns and flips.
    pub crop: Crop,
    /// The values of [`DIAL_ORDER`].
    pub dials: [f32; 8],
}

impl Default for Recipe {
    fn default() -> Recipe {
        Recipe { turns: 0, flip_h: false, flip_v: false, crop: Crop::FULL, dials: [0.0; 8] }
    }
}

impl Recipe {
    pub fn is_identity(&self) -> bool {
        *self == Recipe::default()
    }

    pub fn dial(&self, key: &str) -> f32 {
        DIAL_ORDER.iter().position(|k| *k == key).map(|i| self.dials[i]).unwrap_or(0.0)
    }

    /// Sets a dial (clamped to its range); false for an unknown key.
    pub fn set_dial(&mut self, key: &str, v: f32) -> bool {
        match DIAL_ORDER.iter().position(|k| *k == key) {
            Some(i) => {
                let (lo, hi, _) = DIAL_RANGE[i];
                self.dials[i] = if v.is_finite() { v.clamp(lo, hi) } else { 0.0 };
                true
            }
            None => false,
        }
    }

    /// A quarter turn (positive: clockwise). The crop turns with the picture.
    pub fn turn(&mut self, quarters: i32) {
        for _ in 0..quarters.rem_euclid(4) {
            let c = self.crop;
            self.crop = Crop { x: 1.0 - c.y - c.h, y: c.x, w: c.h, h: c.w };
            // A flip before a turn reads as the other flip after it.
            std::mem::swap(&mut self.flip_h, &mut self.flip_v);
            self.turns = (self.turns + 1) % 4;
        }
    }

    pub fn flip(&mut self, horizontal: bool) {
        if horizontal {
            self.flip_h = !self.flip_h;
            self.crop.x = 1.0 - self.crop.x - self.crop.w;
        } else {
            self.flip_v = !self.flip_v;
            self.crop.y = 1.0 - self.crop.y - self.crop.h;
        }
    }

    /// The size of the result for a `w` x `h` source.
    pub fn out_size(&self, w: u32, h: u32) -> (u32, u32) {
        let (tw, th) = if self.turns % 2 == 1 { (h, w) } else { (w, h) };
        let (_, _, cw, ch) = self.crop.pixels(tw, th);
        (cw, ch)
    }

    /// The edit as the assistant reads it (`image_get`).
    pub fn json(&self) -> Json {
        let mut adjust = serde_json::Map::new();
        for (i, k) in DIAL_ORDER.iter().enumerate() {
            if self.dials[i].abs() > 1e-6 {
                adjust.insert((*k).to_string(), json!(self.dials[i]));
            }
        }
        json!({
            "rotate": self.turns as u32 * 90,
            "flip_h": self.flip_h,
            "flip_v": self.flip_v,
            "crop": if self.crop.is_full() { Json::Null } else { json!(self.crop) },
            "adjust": adjust,
        })
    }
}

/// Turns, flips and the crop.
pub fn geometry(img: RgbaImage, r: &Recipe) -> RgbaImage {
    let mut img = match r.turns % 4 {
        1 => imageops::rotate90(&img),
        2 => imageops::rotate180(&img),
        3 => imageops::rotate270(&img),
        _ => img,
    };
    if r.flip_h {
        imageops::flip_horizontal_in_place(&mut img);
    }
    if r.flip_v {
        imageops::flip_vertical_in_place(&mut img);
    }
    if r.crop.is_full() {
        return img;
    }
    let (x, y, w, h) = r.crop.pixels(img.width(), img.height());
    imageops::crop_imm(&img, x, y, w, h).to_image()
}

/// The whole recipe. `scale` is the picture's size against the original
/// (a screen preview of a 4000 px photo at 1000 px is 0.25): blur radii
/// follow it.
pub fn render(img: RgbaImage, r: &Recipe, scale: f32) -> RgbaImage {
    let mut img = geometry(img, r);
    tone(&mut img, &r.dials, scale);
    img
}

/// The dials only (on a picture already cut).
pub fn tone(img: &mut RgbaImage, d: &[f32; 8], scale: f32) {
    let (bright, contrast, exposure, vibrance, saturation, blur, sharpen, vignette) = (d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]);
    if bright != 0.0 || contrast != 0.0 || exposure != 0.0 {
        let lut = curve(bright, contrast, exposure);
        for px in img.as_mut().as_chunks_mut::<4>().0 {
            px[0] = lut[px[0] as usize];
            px[1] = lut[px[1] as usize];
            px[2] = lut[px[2] as usize];
        }
    }
    if vibrance != 0.0 || saturation != 0.0 {
        colour(img, vibrance, saturation);
    }
    if blur >= 0.5 {
        let r = (blur * scale).round().max(1.0) as u32;
        box_blur(img, r);
    }
    if sharpen >= 0.5 {
        let r = scale.round().max(1.0) as u32;
        let mut soft = img.clone();
        box_blur(&mut soft, r);
        let amount = (sharpen / 100.0).clamp(0.0, 5.0);
        for (p, s) in img.as_mut().as_chunks_mut::<4>().0.iter_mut().zip(soft.as_raw().as_chunks::<4>().0.iter()) {
            for c in 0..3 {
                let v = p[c] as f32 + (p[c] as f32 - s[c] as f32) * amount;
                p[c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    if vignette >= 0.5 {
        vignetting(img, vignette);
    }
}

/// Brightness, contrast and exposure as one curve (LiteAura's order and
/// maths: photon's brightness add and contrast factor, then the exposure
/// multiply).
pub fn curve(bright: f32, contrast: f32, exposure: f32) -> [u8; 256] {
    let b = bright.clamp(-255.0, 255.0).round();
    let c = contrast.clamp(-255.0, 255.0);
    let factor = (259.0 * (c + 255.0)) / (255.0 * (259.0 - c));
    let gain = 2f32.powf(exposure.clamp(-3.0, 3.0));
    let mut lut = [0u8; 256];
    for (i, v) in lut.iter_mut().enumerate() {
        let x = (i as f32 + b).clamp(0.0, 255.0);
        let x = if c != 0.0 { (factor * (x - 128.0) + 128.0).clamp(0.0, 255.0) } else { x };
        let x = (x * gain).clamp(0.0, 255.0);
        *v = x.round() as u8;
    }
    lut
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s <= 1e-6 {
        return (l, l, l);
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let f = |mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0))
}

/// Vibrance then saturation, in HSL (LiteAura's `vibrance` and
/// `hue_saturation`).
fn colour(img: &mut RgbaImage, vibrance: f32, saturation: f32) {
    let vib = vibrance.clamp(-100.0, 100.0) / 100.0;
    let sat = saturation.clamp(-100.0, 100.0);
    let sf = if sat >= 0.0 { 1.0 + sat / 50.0 } else { 1.0 + sat / 100.0 };
    for px in img.as_mut().as_chunks_mut::<4>().0 {
        let (h, mut s, l) = rgb_to_hsl(px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0);
        if s < 1e-6 {
            continue;
        }
        if vib != 0.0 {
            s = (s * (1.0 + vib * (1.0 - s))).clamp(0.0, 1.0);
        }
        s = (s * sf).clamp(0.0, 1.0);
        let (r, g, b) = hsl_to_rgb(h, s, l);
        px[0] = (r * 255.0).round().clamp(0.0, 255.0) as u8;
        px[1] = (g * 255.0).round().clamp(0.0, 255.0) as u8;
        px[2] = (b * 255.0).round().clamp(0.0, 255.0) as u8;
    }
}

/// Three box blurs of radius `r` each way (close to a Gaussian of sigma r).
pub fn box_blur(img: &mut RgbaImage, r: u32) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w < 3 || h < 3 || r == 0 {
        return;
    }
    let r = (r as usize).min(w.max(h));
    let mut tmp = vec![0u8; w * h * 4];
    for _ in 0..3 {
        pass(img.as_mut(), &mut tmp, w, h, r, true);
        pass(&tmp, img.as_mut(), w, h, r, false);
    }
}

fn pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, horizontal: bool) {
    let (n, lines) = if horizontal { (w, h) } else { (h, w) };
    let at = |line: usize, i: usize| if horizontal { (line * w + i) * 4 } else { (i * w + line) * 4 };
    let span = (2 * r + 1) as u32;
    for line in 0..lines {
        let mut sum = [0u32; 4];
        for k in 0..=2 * r {
            let i = k.saturating_sub(r).min(n - 1);
            let p = at(line, i);
            for c in 0..4 {
                sum[c] += src[p + c] as u32;
            }
        }
        for i in 0..n {
            let p = at(line, i);
            for c in 0..4 {
                dst[p + c] = ((sum[c] + span / 2) / span) as u8;
            }
            let out = at(line, i.saturating_sub(r));
            let inn = at(line, (i + r + 1).min(n - 1));
            for c in 0..4 {
                sum[c] = sum[c] + src[inn + c] as u32 - src[out + c] as u32;
            }
        }
    }
}

/// LiteAura's vignette (size 30, roundness 0).
fn vignetting(img: &mut RgbaImage, amount: f32) {
    let (w, h) = (img.width(), img.height());
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let strength = amount / 100.0;
    let size = 0.3f32;
    for (x, y, px) in img.enumerate_pixels_mut() {
        let dx = (x as f32 - cx) / cx.max(1.0);
        let dy = (y as f32 - cy) / cy.max(1.0);
        let d = (dx * dx + dy * dy).sqrt();
        let t = ((d - size) / (1.0 - size)).clamp(0.0, 1.0);
        let f = (1.0 - strength * t.powi(4)).clamp(0.0, 1.0);
        for c in 0..3 {
            px[c] = (px[c] as f32 * f).round() as u8;
        }
    }
}

/* ── Store ───────────────────────────────────────────────────── */

pub const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS photos_edits (
    user_id TEXT NOT NULL,
    item_id INTEGER NOT NULL,
    recipe TEXT NOT NULL,
    updated_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (user_id, item_id)
)";

/// The saved recipe of a photo, if any.
pub fn load(db: &Db, uid: &str, id: i64) -> Option<Recipe> {
    let rows = db.query("SELECT recipe FROM photos_edits WHERE user_id = ?1 AND item_id = ?2", &[Value::text(uid), Value::Int(id)]).ok()?;
    serde_json::from_str(&as_text(&rows.first()?[0])).ok()
}

/// Keeps a recipe (an identity recipe removes the row).
pub fn save(db: &Db, uid: &str, id: i64, r: &Recipe) -> Result<(), AppError> {
    if r.is_identity() {
        db.execute("DELETE FROM photos_edits WHERE user_id = ?1 AND item_id = ?2", &[Value::text(uid), Value::Int(id)])?;
        return Ok(());
    }
    let text = serde_json::to_string(r).map_err(|e| AppError::Internal(e.to_string()))?;
    db.execute(
        "INSERT INTO photos_edits (user_id, item_id, recipe, updated_at) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(user_id, item_id) DO UPDATE SET recipe = excluded.recipe, updated_at = excluded.updated_at",
        &[Value::text(uid), Value::Int(id), Value::text(text), Value::Int(crate::library::now_secs())],
    )?;
    Ok(())
}

/// Photos with a saved recipe, newest first: (item id, updated_at).
pub fn list(db: &Db, uid: &str) -> Result<Vec<(i64, i64)>, AppError> {
    Ok(db
        .query("SELECT item_id, updated_at FROM photos_edits WHERE user_id = ?1 ORDER BY updated_at DESC", &[Value::text(uid)])?
        .iter()
        .map(|r| (lite_compat::util::as_int(&r[0]), lite_compat::util::as_int(&r[1])))
        .collect())
}

/// The name of an edited copy: `<stem> (edited).<ext>` with the format's
/// extension (JPEG unless the source had transparency to keep).
pub fn copy_name(name: &str, png: bool) -> String {
    let stem = std::path::Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "photo".into());
    format!("{stem} (edited).{}", if png { "png" } else { "jpg" })
}

/// Encodes the result: PNG when `png`, else JPEG at `quality`.
pub fn encode(img: &RgbaImage, png: bool, quality: u8) -> Result<Vec<u8>, AppError> {
    let mut out = std::io::Cursor::new(Vec::new());
    if png {
        img.write_to(&mut out, image::ImageOutputFormat::Png).map_err(|e| AppError::Internal(e.to_string()))?;
    } else {
        let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(10, 100))
            .encode(rgb.as_raw(), rgb.width(), rgb.height(), image::ColorType::Rgb8)
            .map_err(|e| AppError::Internal(e.to_string()))?;
    }
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pic(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 255 / w.max(1)) as u8, (y * 255 / h.max(1)) as u8, 120, 255]))
    }

    #[test]
    fn the_identity_changes_nothing() {
        let img = pic(40, 30);
        assert_eq!(render(img.clone(), &Recipe::default(), 1.0), img);
        assert!(Recipe::default().is_identity());
    }

    #[test]
    fn turns_flips_and_crops_follow_the_picture() {
        let mut r = Recipe { crop: Crop { x: 0.0, y: 0.0, w: 0.5, h: 1.0 }, ..Recipe::default() };
        r.turn(1);
        // The left half, turned clockwise, is the top half.
        assert_eq!(r.crop, Crop { x: 0.0, y: 0.0, w: 1.0, h: 0.5 });
        assert_eq!(r.out_size(40, 30), (30, 20));
        let out = render(pic(40, 30), &r, 1.0);
        assert_eq!((out.width(), out.height()), (30, 20));
        r.turn(3);
        assert_eq!(r.turns, 0);
        assert_eq!(r.crop, Crop { x: 0.0, y: 0.0, w: 0.5, h: 1.0 });
        r.flip(true);
        assert_eq!(r.crop.x, 0.5);
        let out = render(pic(40, 30), &r, 1.0);
        // Still the left half of the photo, mirrored: column 19 comes first.
        assert_eq!(out.get_pixel(0, 0)[0], pic(40, 30).get_pixel(19, 0)[0]);
    }

    #[test]
    fn ratios_centre_the_largest_box() {
        let c = Crop::centred(1.0, 400, 200);
        assert!((c.w - 0.5).abs() < 1e-6 && (c.h - 1.0).abs() < 1e-6 && (c.x - 0.25).abs() < 1e-6);
        assert_eq!(c.pixels(400, 200), (100, 0, 200, 200));
        assert_eq!(Crop::centred(0.0, 400, 200), Crop::FULL);
    }

    #[test]
    fn dials_follow_liteauras_maths() {
        let lut = curve(20.0, 0.0, 0.0);
        assert_eq!((lut[0], lut[100], lut[250]), (20, 120, 255));
        let lut = curve(0.0, 0.0, 1.0);
        assert_eq!((lut[50], lut[200]), (100, 255));
        let lut = curve(0.0, 50.0, 0.0);
        assert!(lut[64] < 64 && lut[192] > 192 && lut[128] == 128);
        let mut grey = RgbaImage::from_pixel(4, 4, image::Rgba([100, 100, 100, 255]));
        tone(&mut grey, &[0.0, 0.0, 0.0, 80.0, 80.0, 0.0, 0.0, 0.0], 1.0);
        assert_eq!(grey.get_pixel(1, 1).0, [100, 100, 100, 255], "greys keep no colour");
        let mut red = RgbaImage::from_pixel(4, 4, image::Rgba([180, 90, 90, 255]));
        tone(&mut red, &[0.0, 0.0, 0.0, 0.0, -100.0, 0.0, 0.0, 0.0], 1.0);
        let p = red.get_pixel(0, 0).0;
        assert_eq!(p[0], p[1], "saturation -100 is grey");
        let mut r = Recipe::default();
        assert!(r.set_dial("exposure", 9.0));
        assert_eq!(r.dial("exposure"), 2.0);
        assert!(!r.set_dial("look", 1.0));
    }

    #[test]
    fn blur_sharpen_and_vignette_stay_in_range() {
        let mut img = pic(64, 48);
        tone(&mut img, &[0.0, 0.0, 0.0, 0.0, 0.0, 4.0, 0.0, 60.0], 1.0);
        let corner = img.get_pixel(0, 0)[2];
        let middle = img.get_pixel(32, 24)[2];
        assert!(corner < middle, "the vignette darkens the corners");
        let mut flat = RgbaImage::from_pixel(16, 16, image::Rgba([90, 90, 90, 255]));
        tone(&mut flat, &[0.0, 0.0, 0.0, 0.0, 0.0, 3.0, 150.0, 0.0], 1.0);
        assert_eq!(flat.get_pixel(8, 8).0, [90, 90, 90, 255], "a flat picture stays flat");
    }

    #[test]
    fn recipes_are_stored_per_photo() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::library::test_db::open(dir.path());
        db.execute(SCHEMA, &[]).unwrap();
        assert!(load(&db, "u", 3).is_none());
        let mut r = Recipe::default();
        r.set_dial("contrast", 20.0);
        r.turn(1);
        save(&db, "u", 3, &r).unwrap();
        assert_eq!(load(&db, "u", 3), Some(r));
        assert_eq!(list(&db, "u").unwrap().len(), 1);
        save(&db, "u", 3, &Recipe::default()).unwrap();
        assert!(load(&db, "u", 3).is_none());
        assert_eq!(copy_name("IMG_1.JPG", false), "IMG_1 (edited).jpg");
        assert_eq!(copy_name("logo.png", true), "logo (edited).png");
    }
}
