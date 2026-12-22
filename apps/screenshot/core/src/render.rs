//! Annotations: the model the window and the assistant edit, and the
//! rasteriser every export (copy, save, thumbnail) goes through.
//!
//! A shot keeps its original pixels untouched; its edit is a list of items
//! drawn in order over them, then an optional crop. Coordinates are always
//! pixels of the original shot (top-left origin), whatever the crop.
//!
//! | kind        | geometry                         | look                                  |
//! |-------------|----------------------------------|---------------------------------------|
//! | `arrow`     | `x1, y1` (tail) → `x2, y2` (tip) | line `size` wide, filled head         |
//! | `rect`      | `x, y, w, h`                     | outline `size` wide                   |
//! | `highlight` | `points` (freehand) or `x,y,w,h` | marker, multiplied over the picture   |
//! | `pen`       | `points: [[x, y], ...]`          | freehand line `size` wide             |
//! | `text`      | `x, y` (top-left), `text`        | bold text `size` px tall              |
//! | `blur`      | `x, y, w, h`                     | pixelated in `block` px squares       |
//!
//! The editor (lite-screenshot's `editor.rs`) shows the picture this code
//! renders; only the item being drawn is previewed as a vector shape, with
//! the same arrow head proportions.

use std::sync::OnceLock;

use image::{Rgba, RgbaImage};
use rusttype::{point, Font, Scale};
use serde_json::{json, Map, Value};

use crate::Rect;

pub const KINDS: &[&str] = &["arrow", "rect", "highlight", "pen", "text", "blur"];
/// Most items one shot keeps.
pub const MAX_ITEMS: usize = 500;
/// Most points one freehand line keeps.
pub const MAX_POINTS: usize = 4000;
pub const MAX_TEXT: usize = 500;
pub const DEFAULT_COLOR: &str = "#e5484d";
pub const HIGHLIGHT_COLOR: &str = "#ffd60a";

/// Arrow head length for a line `size` wide (the window uses the same rule).
pub fn arrow_head(size: f64) -> (f64, f64) {
    let len = (size * 4.0).max(14.0);
    (len, len * 0.9)
}

/// The default pixelate block for an area.
pub fn default_block(w: f64, h: f64) -> f64 {
    (w.min(h) / 6.0).round().clamp(6.0, 24.0)
}

/* ── Validation ─────────────────────────────────────────────── */

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite())
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// `#rrggbb` (or a few names) to a colour; `None` for anything else.
pub fn parse_color(s: &str) -> Option<[u8; 3]> {
    let s = s.trim();
    let named = match s.to_ascii_lowercase().as_str() {
        "red" => Some("#e5484d"),
        "orange" => Some("#f76b15"),
        "yellow" => Some("#ffd60a"),
        "green" => Some("#30a46c"),
        "blue" => Some("#3e63dd"),
        "purple" => Some("#8e4ec6"),
        "pink" => Some("#d6409f"),
        "black" => Some("#111111"),
        "white" => Some("#ffffff"),
        "gray" | "grey" => Some("#8b8d98"),
        _ => None,
    };
    let hex = named.unwrap_or(s).strip_prefix('#')?;
    let hex = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect::<String>(),
        6 => hex.to_string(),
        _ => return None,
    };
    let p = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([p(0)?, p(2)?, p(4)?])
}

fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn points_of(v: &Value) -> Result<Vec<[f64; 2]>, String> {
    let arr = v.get("points").and_then(|p| p.as_array()).ok_or("points required: [[x, y], ...]")?;
    let mut out = Vec::with_capacity(arr.len().min(MAX_POINTS));
    for p in arr.iter().take(MAX_POINTS) {
        let xy = match p {
            Value::Array(a) if a.len() >= 2 => (a[0].as_f64(), a[1].as_f64()),
            Value::Object(_) => (num(p, "x"), num(p, "y")),
            _ => (None, None),
        };
        if let (Some(x), Some(y)) = xy {
            if x.is_finite() && y.is_finite() {
                out.push([round1(x), round1(y)]);
            }
        }
    }
    if out.is_empty() {
        return Err("points must hold at least one [x, y]".into());
    }
    Ok(out)
}

fn box_of(v: &Value) -> Result<[f64; 4], String> {
    let (x, y) = (num(v, "x").ok_or("x required")?, num(v, "y").ok_or("y required")?);
    let w = num(v, "w").or_else(|| num(v, "width")).ok_or("w required")?;
    let h = num(v, "h").or_else(|| num(v, "height")).ok_or("h required")?;
    // A box dragged up or left arrives with a negative size.
    let (x, w) = if w < 0.0 { (x + w, -w) } else { (x, w) };
    let (y, h) = if h < 0.0 { (y + h, -h) } else { (y, h) };
    if w < 1.0 || h < 1.0 {
        return Err("the box is empty (w and h must be at least 1)".into());
    }
    Ok([round1(x), round1(y), round1(w), round1(h)])
}

/// Check and complete one item: known kind, numbers present, colour and size
/// defaulted, text and points capped. Unknown keys are dropped.
pub fn normalize(item: &Value) -> Result<Value, String> {
    let kind = item
        .get("kind")
        .or_else(|| item.get("type"))
        .and_then(|k| k.as_str())
        .map(|k| k.trim().to_ascii_lowercase())
        .ok_or("kind required (arrow, rect, highlight, pen, text, blur)")?;
    let kind = match kind.as_str() {
        "box" | "rectangle" | "square" => "rect".to_string(),
        "marker" | "highlighter" => "highlight".to_string(),
        "line" | "draw" | "freehand" => "pen".to_string(),
        "pixelate" | "redact" => "blur".to_string(),
        "label" => "text".to_string(),
        _ => kind,
    };
    if !KINDS.contains(&kind.as_str()) {
        return Err(format!("unknown kind \"{kind}\" (arrow, rect, highlight, pen, text, blur)"));
    }
    let default_color = if kind == "highlight" { HIGHLIGHT_COLOR } else { DEFAULT_COLOR };
    let color = item
        .get("color")
        .and_then(|c| c.as_str())
        .and_then(parse_color)
        .unwrap_or_else(|| parse_color(default_color).unwrap());
    let mut out = Map::new();
    out.insert("kind".into(), json!(kind));
    if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
        out.insert("id".into(), json!(id.chars().take(40).collect::<String>()));
    }
    let size = |def: f64, max: f64| num(item, "size").or_else(|| num(item, "width_px")).unwrap_or(def).clamp(1.0, max);
    match kind.as_str() {
        "arrow" => {
            for k in ["x1", "y1", "x2", "y2"] {
                out.insert(k.into(), json!(round1(num(item, k).ok_or_else(|| format!("{k} required"))?)));
            }
            out.insert("color".into(), json!(hex(color)));
            out.insert("size".into(), json!(round1(size(6.0, 80.0))));
        }
        "rect" => {
            let b = box_of(item)?;
            out.extend([("x".into(), json!(b[0])), ("y".into(), json!(b[1])), ("w".into(), json!(b[2])), ("h".into(), json!(b[3]))]);
            out.insert("color".into(), json!(hex(color)));
            out.insert("size".into(), json!(round1(size(5.0, 80.0))));
        }
        "highlight" => {
            if item.get("points").is_some() {
                out.insert("points".into(), json!(points_of(item)?));
                out.insert("size".into(), json!(round1(size(22.0, 200.0))));
            } else {
                let b = box_of(item)?;
                out.extend([("x".into(), json!(b[0])), ("y".into(), json!(b[1])), ("w".into(), json!(b[2])), ("h".into(), json!(b[3]))]);
            }
            out.insert("color".into(), json!(hex(color)));
        }
        "pen" => {
            out.insert("points".into(), json!(points_of(item)?));
            out.insert("color".into(), json!(hex(color)));
            out.insert("size".into(), json!(round1(size(5.0, 80.0))));
        }
        "text" => {
            let text: String = item
                .get("text")
                .and_then(|t| t.as_str())
                .map(|t| t.chars().take(MAX_TEXT).collect())
                .unwrap_or_default();
            if text.trim().is_empty() {
                return Err("text required".into());
            }
            out.insert("x".into(), json!(round1(num(item, "x").ok_or("x required")?)));
            out.insert("y".into(), json!(round1(num(item, "y").ok_or("y required")?)));
            out.insert("text".into(), json!(text));
            out.insert("color".into(), json!(hex(color)));
            out.insert("size".into(), json!(round1(size(28.0, 400.0).max(6.0))));
        }
        "blur" => {
            let b = box_of(item)?;
            out.extend([("x".into(), json!(b[0])), ("y".into(), json!(b[1])), ("w".into(), json!(b[2])), ("h".into(), json!(b[3]))]);
            let block = num(item, "block").unwrap_or_else(|| default_block(b[2], b[3])).clamp(2.0, 128.0).round();
            out.insert("block".into(), json!(block));
        }
        _ => unreachable!(),
    }
    Ok(Value::Object(out))
}

/// Normalise a whole list (fails on the first bad item, naming it).
pub fn normalize_all(items: &[Value]) -> Result<Vec<Value>, String> {
    if items.len() > MAX_ITEMS {
        return Err(format!("too many annotations (at most {MAX_ITEMS})"));
    }
    items
        .iter()
        .enumerate()
        .map(|(i, it)| normalize(it).map_err(|e| format!("annotation {}: {e}", i + 1)))
        .collect()
}

/// A crop rectangle clipped to a `w × h` picture; `None` when it covers the
/// whole picture or nothing.
pub fn clip_crop(crop: Option<Rect>, w: u32, h: u32) -> Option<Rect> {
    let c = crop?.intersect(&Rect::new(0, 0, w, h));
    if c.is_empty() || (c.x == 0 && c.y == 0 && c.w == w && c.h == h) {
        None
    } else {
        Some(c)
    }
}

/* ── Rasteriser ─────────────────────────────────────────────── */

/// Coverage of one item over its bounding box.
struct Mask {
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    a: Vec<f32>,
}

impl Mask {
    /// A mask over `[x0, y0, x1, y1)` clipped to the picture; `None` when empty.
    fn new(b: [f64; 4], iw: u32, ih: u32) -> Option<Mask> {
        let x0 = (b[0].floor() as i64).clamp(0, iw as i64) as i32;
        let y0 = (b[1].floor() as i64).clamp(0, ih as i64) as i32;
        let x1 = (b[2].ceil() as i64).clamp(0, iw as i64) as i32;
        let y1 = (b[3].ceil() as i64).clamp(0, ih as i64) as i32;
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (w, h) = (x1 - x0, y1 - y0);
        Some(Mask { x0, y0, w, h, a: vec![0.0; (w * h) as usize] })
    }

    fn put(&mut self, x: i32, y: i32, v: f32) {
        let (lx, ly) = (x - self.x0, y - self.y0);
        if lx < 0 || ly < 0 || lx >= self.w || ly >= self.h {
            return;
        }
        let i = (ly * self.w + lx) as usize;
        if v > self.a[i] {
            self.a[i] = v.min(1.0);
        }
    }

    /// A segment with round caps, `r` = half the width.
    fn capsule(&mut self, a: [f64; 2], b: [f64; 2], r: f64) {
        let pad = r + 1.0;
        let xs = (a[0].min(b[0]) - pad).floor() as i32;
        let xe = (a[0].max(b[0]) + pad).ceil() as i32;
        let ys = (a[1].min(b[1]) - pad).floor() as i32;
        let ye = (a[1].max(b[1]) + pad).ceil() as i32;
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dy * dy;
        for y in ys.max(self.y0)..ye.min(self.y0 + self.h) {
            for x in xs.max(self.x0)..xe.min(self.x0 + self.w) {
                let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                let t = if len2 > 0.0 { (((px - a[0]) * dx + (py - a[1]) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let (cx, cy) = (a[0] + t * dx - px, a[1] + t * dy - py);
                let d = (cx * cx + cy * cy).sqrt();
                let cov = (r + 0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.put(x, y, cov as f32);
                }
            }
        }
    }

    /// A filled triangle with anti-aliased edges.
    fn triangle(&mut self, p: [[f64; 2]; 3]) {
        let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]);
        if area.abs() < 1e-6 {
            return;
        }
        let sign = area.signum();
        let xs = p.iter().map(|q| q[0]).fold(f64::MAX, f64::min).floor() as i32 - 1;
        let xe = p.iter().map(|q| q[0]).fold(f64::MIN, f64::max).ceil() as i32 + 1;
        let ys = p.iter().map(|q| q[1]).fold(f64::MAX, f64::min).floor() as i32 - 1;
        let ye = p.iter().map(|q| q[1]).fold(f64::MIN, f64::max).ceil() as i32 + 1;
        for y in ys.max(self.y0)..ye.min(self.y0 + self.h) {
            for x in xs.max(self.x0)..xe.min(self.x0 + self.w) {
                let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                let mut m = f64::MAX;
                for i in 0..3 {
                    let (a, b) = (p[i], p[(i + 1) % 3]);
                    let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
                    let len = (ex * ex + ey * ey).sqrt().max(1e-9);
                    // Signed distance, positive inside.
                    let d = sign * (ex * (py - a[1]) - ey * (px - a[0])) / len;
                    m = m.min(d);
                }
                let cov = (m + 0.5).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.put(x, y, cov as f32);
                }
            }
        }
    }

    /// Every pixel whose centre is inside the box.
    fn fill_box(&mut self, b: [f64; 4]) {
        for y in self.y0..self.y0 + self.h {
            for x in self.x0..self.x0 + self.w {
                let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                if px >= b[0] && px <= b[0] + b[2] && py >= b[1] && py <= b[1] + b[3] {
                    self.put(x, y, 1.0);
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Blend {
    Over,
    Multiply,
}

fn composite(img: &mut RgbaImage, m: &Mask, c: [u8; 3], blend: Blend) {
    for ly in 0..m.h {
        for lx in 0..m.w {
            let a = m.a[(ly * m.w + lx) as usize];
            if a <= 0.0 {
                continue;
            }
            let p = img.get_pixel_mut((m.x0 + lx) as u32, (m.y0 + ly) as u32);
            for (dst, &col) in p.0.iter_mut().zip(c.iter()) {
                let s = *dst as f32;
                let t = match blend {
                    Blend::Over => col as f32,
                    Blend::Multiply => s * col as f32 / 255.0,
                };
                *dst = (s + (t - s) * a).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

fn f(v: &Value, k: &str) -> f64 {
    num(v, k).unwrap_or(0.0)
}

fn color_of(v: &Value) -> [u8; 3] {
    v.get("color").and_then(|c| c.as_str()).and_then(parse_color).unwrap_or([229, 72, 77])
}

fn item_points(v: &Value) -> Vec<[f64; 2]> {
    v.get("points")
        .and_then(|p| p.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|p| Some([p.get(0)?.as_f64()?, p.get(1)?.as_f64()?]))
                .collect()
        })
        .unwrap_or_default()
}

fn polyline_mask(img: &RgbaImage, pts: &[[f64; 2]], width: f64) -> Option<Mask> {
    let r = width / 2.0;
    let (mut b0, mut b1, mut b2, mut b3) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in pts {
        b0 = b0.min(p[0]);
        b1 = b1.min(p[1]);
        b2 = b2.max(p[0]);
        b3 = b3.max(p[1]);
    }
    let mut m = Mask::new([b0 - r - 1.0, b1 - r - 1.0, b2 + r + 1.0, b3 + r + 1.0], img.width(), img.height())?;
    if pts.len() == 1 {
        m.capsule(pts[0], pts[0], r);
    }
    for w in pts.windows(2) {
        m.capsule(w[0], w[1], r);
    }
    Some(m)
}

/// The tip, the two head corners and where the shaft stops, for an arrow.
pub fn arrow_geometry(x1: f64, y1: f64, x2: f64, y2: f64, size: f64) -> ([f64; 2], [[f64; 2]; 3]) {
    let (dx, dy) = (x2 - x1, y2 - y1);
    let len = (dx * dx + dy * dy).sqrt().max(1e-9);
    let (ux, uy) = (dx / len, dy / len);
    let (hl, hw) = arrow_head(size);
    let hl = hl.min(len);
    let base = [x2 - ux * hl, y2 - uy * hl];
    let (nx, ny) = (-uy * hw / 2.0, ux * hw / 2.0);
    // The shaft stops inside the head so their edges meet without a seam.
    let shaft_end = [x2 - ux * hl * 0.6, y2 - uy * hl * 0.6];
    (shaft_end, [[x2, y2], [base[0] + nx, base[1] + ny], [base[0] - nx, base[1] - ny]])
}

fn draw_arrow(img: &mut RgbaImage, v: &Value) {
    let (x1, y1, x2, y2, size) = (f(v, "x1"), f(v, "y1"), f(v, "x2"), f(v, "y2"), f(v, "size").max(1.0));
    let (shaft_end, head) = arrow_geometry(x1, y1, x2, y2, size);
    let (hl, _) = arrow_head(size);
    let pad = hl + size;
    let Some(mut m) = Mask::new(
        [x1.min(x2) - pad, y1.min(y2) - pad, x1.max(x2) + pad, y1.max(y2) + pad],
        img.width(),
        img.height(),
    ) else {
        return;
    };
    m.capsule([x1, y1], shaft_end, size / 2.0);
    m.triangle(head);
    composite(img, &m, color_of(v), Blend::Over);
}

fn draw_rect(img: &mut RgbaImage, v: &Value) {
    let (x, y, w, h, size) = (f(v, "x"), f(v, "y"), f(v, "w"), f(v, "h"), f(v, "size").max(1.0));
    let r = size / 2.0;
    let Some(mut m) = Mask::new([x - r - 1.0, y - r - 1.0, x + w + r + 1.0, y + h + r + 1.0], img.width(), img.height()) else {
        return;
    };
    let c = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    for i in 0..4 {
        m.capsule(c[i], c[(i + 1) % 4], r);
    }
    composite(img, &m, color_of(v), Blend::Over);
}

fn draw_highlight(img: &mut RgbaImage, v: &Value) {
    let c = color_of(v);
    if v.get("points").is_some() {
        if let Some(m) = polyline_mask(img, &item_points(v), f(v, "size").max(1.0)) {
            composite(img, &m, c, Blend::Multiply);
        }
        return;
    }
    let b = [f(v, "x"), f(v, "y"), f(v, "w"), f(v, "h")];
    if let Some(mut m) = Mask::new([b[0], b[1], b[0] + b[2], b[1] + b[3]], img.width(), img.height()) {
        m.fill_box(b);
        composite(img, &m, c, Blend::Multiply);
    }
}

fn draw_pen(img: &mut RgbaImage, v: &Value) {
    if let Some(m) = polyline_mask(img, &item_points(v), f(v, "size").max(1.0)) {
        composite(img, &m, color_of(v), Blend::Over);
    }
}

/// Pixelate: each `block` square (aligned on the item's corner) becomes its
/// average colour.
fn draw_blur(img: &mut RgbaImage, v: &Value) {
    let (x, y, w, h) = (f(v, "x"), f(v, "y"), f(v, "w"), f(v, "h"));
    let block = num(v, "block").unwrap_or_else(|| default_block(w, h)).max(2.0) as i64;
    let (iw, ih) = (img.width() as i64, img.height() as i64);
    let (x0, y0) = (x.round() as i64, y.round() as i64);
    let (x1, y1) = ((x + w).round() as i64, (y + h).round() as i64);
    let mut by = y0;
    while by < y1 {
        let mut bx = x0;
        while bx < x1 {
            let (sx, sy) = (bx.max(0), by.max(0));
            let (ex, ey) = ((bx + block).min(x1).min(iw), (by + block).min(y1).min(ih));
            if ex > sx && ey > sy {
                let mut sum = [0u64; 3];
                let n = ((ex - sx) * (ey - sy)) as u64;
                for py in sy..ey {
                    for px in sx..ex {
                        let p = img.get_pixel(px as u32, py as u32);
                        for (acc, &v) in sum.iter_mut().zip(p.0.iter()) {
                            *acc += v as u64;
                        }
                    }
                }
                let avg = Rgba([(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, 255]);
                for py in sy..ey {
                    for px in sx..ex {
                        img.put_pixel(px as u32, py as u32, avg);
                    }
                }
            }
            bx += block;
        }
        by += block;
    }
}

/* ── Text ───────────────────────────────────────────────────── */

const FONT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
    "/usr/share/fonts/noto/NotoSans-Bold.ttf",
    "/usr/share/fonts/truetype/roboto/unhinted/RobotoTTF/Roboto-Bold.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
];

fn find_any_ttf(dir: &std::path::Path, depth: usize) -> Option<std::path::PathBuf> {
    if depth > 5 {
        return None;
    }
    let mut dirs = Vec::new();
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            dirs.push(p);
        } else if p.extension().and_then(|x| x.to_str()).map(|x| x.eq_ignore_ascii_case("ttf")).unwrap_or(false) {
            return Some(p);
        }
    }
    dirs.into_iter().find_map(|d| find_any_ttf(&d, depth + 1))
}

/// The bold sans face text annotations use (loaded once).
pub fn font() -> Option<&'static Font<'static>> {
    static FONT: OnceLock<Option<Font<'static>>> = OnceLock::new();
    FONT.get_or_init(|| {
        let mut paths: Vec<std::path::PathBuf> = Vec::new();
        if let Some(p) = std::env::var_os("LITE_SCREENSHOT_FONT") {
            paths.push(p.into());
        }
        paths.extend(FONT_CANDIDATES.iter().map(std::path::PathBuf::from));
        let any = find_any_ttf(std::path::Path::new("/usr/share/fonts"), 0);
        paths.extend(any);
        paths
            .into_iter()
            .find_map(|p| std::fs::read(p).ok().and_then(Font::try_from_vec))
    })
    .as_ref()
}

/// Width and height of a text item's box (for hit-testing and the agent).
pub fn text_box(v: &Value) -> (f64, f64) {
    let size = f(v, "size").max(1.0);
    let text = v.get("text").and_then(|t| t.as_str()).unwrap_or("");
    let lines: Vec<&str> = text.split('\n').collect();
    let Some(font) = font() else {
        let w = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) as f64 * size * 0.6;
        return (w, size * 1.2 * lines.len() as f64);
    };
    let scale = Scale::uniform(size as f32);
    let vm = font.v_metrics(scale);
    let line_h = (vm.ascent - vm.descent + vm.line_gap) as f64;
    let w = lines
        .iter()
        .map(|l| {
            font.layout(l, scale, point(0.0, 0.0))
                .last()
                .map(|g| (g.position().x + g.unpositioned().h_metrics().advance_width) as f64)
                .unwrap_or(0.0)
        })
        .fold(0.0, f64::max);
    (w, line_h * lines.len() as f64)
}

fn draw_text(img: &mut RgbaImage, v: &Value) -> bool {
    let Some(font) = font() else { return false };
    let (x, y, size) = (f(v, "x"), f(v, "y"), f(v, "size").max(1.0));
    let text = v.get("text").and_then(|t| t.as_str()).unwrap_or("");
    let (bw, bh) = text_box(v);
    let Some(mut m) = Mask::new([x - 2.0, y - 2.0, x + bw + 4.0, y + bh + 4.0], img.width(), img.height()) else {
        return true;
    };
    let scale = Scale::uniform(size as f32);
    let vm = font.v_metrics(scale);
    let line_h = vm.ascent - vm.descent + vm.line_gap;
    for (i, line) in text.split('\n').enumerate() {
        let base = point(x as f32, y as f32 + vm.ascent + line_h * i as f32);
        for g in font.layout(line, scale, base) {
            if let Some(bb) = g.pixel_bounding_box() {
                g.draw(|gx, gy, cov| m.put(bb.min.x + gx as i32, bb.min.y + gy as i32, cov));
            }
        }
    }
    composite(img, &m, color_of(v), Blend::Over);
    true
}

/// What rendering skipped (a text item with no font installed).
#[derive(Debug, Default)]
pub struct Report {
    pub skipped_text: usize,
}

/// Draw `items` over a copy of `original`, then crop.
pub fn render(original: &RgbaImage, items: &[Value], crop: Option<Rect>) -> (RgbaImage, Report) {
    let mut img = original.clone();
    let mut report = Report::default();
    for it in items {
        match it.get("kind").and_then(|k| k.as_str()) {
            Some("arrow") => draw_arrow(&mut img, it),
            Some("rect") => draw_rect(&mut img, it),
            Some("highlight") => draw_highlight(&mut img, it),
            Some("pen") => draw_pen(&mut img, it),
            Some("blur") => draw_blur(&mut img, it),
            Some("text") if !draw_text(&mut img, it) => report.skipped_text += 1,
            _ => {}
        }
    }
    if let Some(c) = clip_crop(crop, img.width(), img.height()) {
        img = image::imageops::crop_imm(&img, c.x as u32, c.y as u32, c.w, c.h).to_image();
    }
    (img, report)
}

/// A one-line English description of an item, for the model.
pub fn describe(v: &Value) -> String {
    let c = v.get("color").and_then(|c| c.as_str()).unwrap_or("");
    match v.get("kind").and_then(|k| k.as_str()).unwrap_or("") {
        "arrow" => format!("arrow {c} from ({}, {}) to ({}, {})", f(v, "x1"), f(v, "y1"), f(v, "x2"), f(v, "y2")),
        "rect" => format!("box {c} at ({}, {}) {}x{}", f(v, "x"), f(v, "y"), f(v, "w"), f(v, "h")),
        "highlight" if v.get("points").is_some() => format!("highlighter stroke {c}, {} points", item_points(v).len()),
        "highlight" => format!("highlight {c} at ({}, {}) {}x{}", f(v, "x"), f(v, "y"), f(v, "w"), f(v, "h")),
        "pen" => format!("pen line {c}, {} points", item_points(v).len()),
        "text" => format!("text {c} at ({}, {}): \"{}\"", f(v, "x"), f(v, "y"), v.get("text").and_then(|t| t.as_str()).unwrap_or("")),
        "blur" => format!("pixelated area at ({}, {}) {}x{}", f(v, "x"), f(v, "y"), f(v, "w"), f(v, "h")),
        k => k.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn white(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba([255, 255, 255, 255]))
    }

    #[test]
    fn normalize_fills_defaults_and_aliases() {
        let v = normalize(&json!({ "kind": "box", "x": 10, "y": 10, "w": -5, "h": 8 })).unwrap();
        assert_eq!(v["kind"], "rect");
        assert_eq!(v["x"], 5.0);
        assert_eq!(v["w"], 5.0);
        assert_eq!(v["color"], DEFAULT_COLOR);
        let v = normalize(&json!({ "type": "marker", "x": 0, "y": 0, "w": 9, "h": 9 })).unwrap();
        assert_eq!(v["color"], HIGHLIGHT_COLOR);
        let v = normalize(&json!({ "kind": "pixelate", "x": 0, "y": 0, "w": 60, "h": 120 })).unwrap();
        assert_eq!(v["block"], 10.0);
        assert!(normalize(&json!({ "kind": "text", "x": 1, "y": 1, "text": "  " })).is_err());
        assert!(normalize(&json!({ "kind": "circle" })).is_err());
        assert!(normalize(&json!({ "kind": "arrow", "x1": 0 })).is_err());
    }

    #[test]
    fn colors_parse() {
        assert_eq!(parse_color("#fff"), Some([255, 255, 255]));
        assert_eq!(parse_color("blue"), Some([62, 99, 221]));
        assert_eq!(parse_color("nope"), None);
    }

    #[test]
    fn rect_outline_paints_the_edge_not_the_middle() {
        let img = white(40, 40);
        let it = normalize(&json!({ "kind": "rect", "x": 5, "y": 5, "w": 30, "h": 30, "color": "#000000", "size": 2 })).unwrap();
        let (out, _) = render(&img, &[it], None);
        assert_eq!(out.get_pixel(5, 20).0[0], 0);
        assert_eq!(out.get_pixel(20, 20).0[0], 255);
    }

    #[test]
    fn arrow_tip_is_painted() {
        let img = white(100, 40);
        let it = normalize(&json!({ "kind": "arrow", "x1": 5, "y1": 20, "x2": 90, "y2": 20, "color": "#000000", "size": 4 })).unwrap();
        let (out, _) = render(&img, &[it], None);
        assert!(out.get_pixel(85, 20).0[0] < 40);
        assert!(out.get_pixel(30, 20).0[0] < 40);
        assert_eq!(out.get_pixel(30, 2).0[0], 255);
    }

    #[test]
    fn highlight_multiplies() {
        let mut img = white(20, 20);
        img.put_pixel(10, 10, Rgba([0, 0, 0, 255]));
        let it = normalize(&json!({ "kind": "highlight", "x": 0, "y": 0, "w": 20, "h": 20, "color": "#ffff00" })).unwrap();
        let (out, _) = render(&img, &[it], None);
        assert_eq!(out.get_pixel(2, 2).0, [255, 255, 0, 255]);
        // Dark text under a highlighter stays dark.
        assert_eq!(out.get_pixel(10, 10).0, [0, 0, 0, 255]);
    }

    #[test]
    fn blur_averages_blocks() {
        let mut img = white(8, 8);
        for y in 0..4 {
            for x in 0..4 {
                if (x + y) % 2 == 0 {
                    img.put_pixel(x, y, Rgba([0, 0, 0, 255]));
                }
            }
        }
        let it = normalize(&json!({ "kind": "blur", "x": 0, "y": 0, "w": 4, "h": 4, "block": 4 })).unwrap();
        let (out, _) = render(&img, &[it], None);
        assert_eq!(out.get_pixel(0, 0).0[0], 127);
        assert_eq!(out.get_pixel(3, 3).0[0], 127);
        assert_eq!(out.get_pixel(6, 6).0[0], 255);
    }

    #[test]
    fn crop_is_applied_last() {
        let img = white(50, 40);
        let (out, _) = render(&img, &[], Some(Rect::new(10, 5, 100, 10)));
        assert_eq!((out.width(), out.height()), (40, 10));
        assert!(clip_crop(Some(Rect::new(0, 0, 50, 40)), 50, 40).is_none());
    }

    #[test]
    fn text_draws_when_a_font_exists() {
        let img = white(200, 60);
        let it = normalize(&json!({ "kind": "text", "x": 4, "y": 4, "text": "Hello", "color": "#000000", "size": 30 })).unwrap();
        let (out, rep) = render(&img, &[it], None);
        if font().is_some() {
            assert_eq!(rep.skipped_text, 0);
            assert!(out.pixels().any(|p| p.0[0] < 50));
            let (w, h) = text_box(&normalize(&json!({ "kind": "text", "x": 0, "y": 0, "text": "Hello", "size": 30 })).unwrap());
            assert!(w > 40.0 && h > 25.0);
        } else {
            assert_eq!(rep.skipped_text, 1);
        }
    }
}
