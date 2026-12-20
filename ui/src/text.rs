//! Text with ab_glyph: fonts are mapped from disk and parsed lazily, so a font
//! costs its file pages (shared by every process that maps it) and nothing per
//! glyph until the glyph is drawn. Each face loads on first use. Glyphs are
//! rasterized once per (weight, char, size) and blended straight into the canvas
//! with integer math; advance widths are cached too.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use ab_glyph::{point, Font as _, FontRef, PxScale, ScaleFont as _};
use resvg::tiny_skia::Color;

use crate::canvas::Canvas;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Weight {
    Regular,
    Medium,
    Italic,
    MediumItalic,
    Mono,
    MonoBold,
}

/// A fast hasher for small keys (FxHash): glyph lookups happen for every character
/// of every frame, where SipHash costs more than the lookup itself.
#[derive(Default)]
pub struct Fx(u64);

impl Hasher for Fx {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.add(b as u64);
        }
    }
    #[inline]
    fn write_u8(&mut self, n: u8) {
        self.add(n as u64)
    }
    #[inline]
    fn write_u32(&mut self, n: u32) {
        self.add(n as u64)
    }
    #[inline]
    fn write_u64(&mut self, n: u64) {
        self.add(n)
    }
    #[inline]
    fn write_usize(&mut self, n: usize) {
        self.add(n as u64)
    }
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

impl Fx {
    #[inline]
    fn add(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

pub type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

type Key = (Weight, char, u32);

/// A rasterized glyph: coverage bytes, placed relative to the pen and baseline.
struct Glyph {
    /// Left edge from the pen, pixels.
    left: i32,
    /// Top edge from the baseline (negative is above), pixels.
    top: i32,
    width: i32,
    height: i32,
    advance: f32,
    bmp: Vec<u8>,
}

/// One font file, mapped read-only and parsed on demand.
struct Face {
    font: FontRef<'static>,
    /// From an em size in pixels to ab_glyph's scale (ascent minus descent).
    k: f32,
}

impl Face {
    fn open(path: &str) -> Option<Face> {
        let file = std::fs::File::open(path).ok()?;
        // SAFETY: font files are replaced by renaming (package updates), never
        // rewritten in place, so the mapping stays valid. It lives as long as the
        // process: a handful of faces, loaded once.
        let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
        let map: &'static memmap2::Mmap = Box::leak(Box::new(map));
        let font = FontRef::try_from_slice(&map[..]).ok()?;
        let k = font.height_unscaled() / font.units_per_em()?;
        Some(Face { font, k })
    }

    fn scale(&self, size: f32) -> PxScale {
        PxScale::from(size * self.k)
    }

    fn has(&self, c: char) -> bool {
        self.font.glyph_id(c).0 != 0
    }

    fn advance(&self, c: char, size: f32) -> f32 {
        self.font.as_scaled(self.scale(size)).h_advance(self.font.glyph_id(c))
    }

    fn raster(&self, c: char, size: f32) -> Glyph {
        let scale = self.scale(size);
        let id = self.font.glyph_id(c);
        let advance = self.font.as_scaled(scale).h_advance(id);
        let Some(og) = self.font.outline_glyph(id.with_scale_and_position(scale, point(0.0, 0.0))) else {
            return Glyph { left: 0, top: 0, width: 0, height: 0, advance, bmp: Vec::new() };
        };
        let b = og.px_bounds();
        let (width, height) = (b.width() as i32, b.height() as i32);
        let mut bmp = vec![0u8; (width * height).max(0) as usize];
        og.draw(|x, y, cov| {
            if let Some(px) = bmp.get_mut((y as i32 * width + x as i32) as usize) {
                *px = (cov * 255.0 + 0.5).min(255.0) as u8;
            }
        });
        Glyph { left: b.min.x as i32, top: b.min.y as i32, width, height, advance, bmp }
    }
}

/// Where Roboto lives on Alpine, Debian and Arch; `LITE_UI_FONT_DIR` comes first.
const FONT_DIRS: &[&str] = &[
    "/usr/share/fonts/roboto",
    "/usr/share/fonts/truetype/roboto/unhinted/RobotoTTF",
    "/usr/share/fonts/truetype/roboto/unhinted",
    "/usr/share/fonts/TTF",
];

/// Where DejaVu lives on Alpine, Arch and Debian.
const DEJAVU_DIRS: &[&str] = &["/usr/share/fonts/dejavu", "/usr/share/fonts/TTF", "/usr/share/fonts/truetype/dejavu"];

fn open_in(dirs: &[&str], names: &[&str]) -> Option<Face> {
    let custom = std::env::var("LITE_UI_FONT_DIR").ok();
    for dir in custom.as_deref().into_iter().chain(dirs.iter().copied()) {
        for name in names {
            if let Some(f) = Face::open(&format!("{dir}/{name}")) {
                return Some(f);
            }
        }
    }
    None
}

/// The faces, each opened the first time it is needed.
#[derive(Default)]
struct Faces {
    regular: OnceCell<Option<Face>>,
    medium: OnceCell<Option<Face>>,
    italic: OnceCell<Option<Face>>,
    medium_italic: OnceCell<Option<Face>>,
    mono: OnceCell<Option<Face>>,
    mono_bold: OnceCell<Option<Face>>,
    /// For characters the chosen face lacks (arrows, boxes, math signs).
    fallback: OnceCell<Option<Face>>,
}

pub struct Text {
    faces: Faces,
    cache: FxMap<Key, Glyph>,
    advances: RefCell<FxMap<Key, f32>>,
}

/// Size key: quarter pixels.
#[inline]
fn skey(size: f32) -> u32 {
    (size * 4.0).round() as u32
}

/// x * y / 255, rounded, for bytes.
#[inline(always)]
fn mul255(x: u32, y: u32) -> u32 {
    let t = x * y + 128;
    (t + (t >> 8)) >> 8
}

impl Text {
    /// Text drawing. Nothing is read from disk until the first character is measured.
    pub fn new() -> Text {
        Text { faces: Faces::default(), cache: FxMap::default(), advances: RefCell::new(FxMap::default()) }
    }

    /// Same as [`Text::new`]: every weight loads on demand. Kept for callers that
    /// draw Markdown, to say so.
    pub fn rich() -> Text {
        Text::new()
    }

    fn regular(&self) -> &Face {
        self.faces
            .regular
            .get_or_init(|| open_in(FONT_DIRS, &["Roboto-Regular.ttf"]).or_else(|| open_in(DEJAVU_DIRS, &["DejaVuSans.ttf"])))
            .as_ref()
            .expect("no usable font (install font-roboto or font-dejavu)")
    }

    fn medium(&self) -> &Face {
        let f = self.faces.medium.get_or_init(|| open_in(FONT_DIRS, &["Roboto-Medium.ttf"]).or_else(|| open_in(DEJAVU_DIRS, &["DejaVuSans-Bold.ttf"])));
        f.as_ref().unwrap_or_else(|| self.regular())
    }

    fn face(&self, w: Weight) -> &Face {
        let f = &self.faces;
        let got = match w {
            Weight::Regular => return self.regular(),
            Weight::Medium => return self.medium(),
            Weight::Italic => f.italic.get_or_init(|| open_in(FONT_DIRS, &["Roboto-Italic.ttf"])),
            Weight::MediumItalic => f.medium_italic.get_or_init(|| open_in(FONT_DIRS, &["Roboto-MediumItalic.ttf", "Roboto-BoldItalic.ttf"])),
            Weight::Mono => f.mono.get_or_init(|| open_in(DEJAVU_DIRS, &["DejaVuSansMono.ttf"])),
            Weight::MonoBold => f.mono_bold.get_or_init(|| open_in(DEJAVU_DIRS, &["DejaVuSansMono-Bold.ttf"])),
        };
        match (got, w) {
            (Some(face), _) => face,
            (None, Weight::Italic | Weight::Mono) => self.regular(),
            (None, Weight::MonoBold) => self.face(Weight::Mono),
            (None, _) => self.medium(),
        }
    }

    /// The face that draws `c` in weight `w`: the weight's own, or the fallback.
    fn face_for(&self, w: Weight, c: char) -> &Face {
        let f = self.face(w);
        if !c.is_ascii() && !c.is_whitespace() && !f.has(c) {
            let fb = self.faces.fallback.get_or_init(|| open_in(DEJAVU_DIRS, &["DejaVuSans.ttf"]));
            if let Some(fb) = fb.as_ref().filter(|fb| fb.has(c)) {
                return fb;
            }
        }
        f
    }

    /// Advance width of one character.
    #[inline]
    pub fn advance(&self, c: char, size: f32, w: Weight) -> f32 {
        // Sizes are scaled by the theme's style.text_scale.
        let size = size * crate::theme::text_scale();
        let key = (w, c, skey(size));
        if let Some(a) = self.advances.borrow().get(&key) {
            return *a;
        }
        let a = self.face_for(w, c).advance(c, size);
        self.advances.borrow_mut().insert(key, a);
        a
    }

    pub fn width(&self, s: &str, size: f32, w: Weight) -> f32 {
        s.chars().map(|c| self.advance(c, size, w)).sum()
    }

    /// Cuts `s` with an ellipsis so that it fits in `max` pixels.
    pub fn fit(&self, s: &str, size: f32, w: Weight, max: f32) -> String {
        if self.width(s, size, w) <= max {
            return s.to_string();
        }
        let ell = self.advance('…', size, w);
        let mut out = String::new();
        let mut acc = 0.0;
        for c in s.chars() {
            let a = self.advance(c, size, w);
            if acc + a + ell > max {
                break;
            }
            acc += a;
            out.push(c);
        }
        out.push('…');
        out
    }

    /// Draws `s` with its baseline at `y`, starting at `x`. Returns the end x.
    pub fn draw(&mut self, cv: &mut Canvas, s: &str, x: f32, y: f32, size: f32, w: Weight, color: Color) -> f32 {
        // Sizes are scaled by the theme's style.text_scale.
        let unscaled = size;
        let size = size * crate::theme::text_scale();
        // A line outside the clip only advances the pen.
        if !cv.visible(x - size, y - size * 1.3, f32::MAX / 4.0, size * 1.8) {
            return x + self.width(s, unscaled, w);
        }
        let sk = skey(size);
        let (ox, oy) = cv.origin();
        let (pw, ph) = (cv.raw_width() as i32, cv.raw_height() as i32);
        let clip_right = (ox + pw) as f32;
        // Premultiplied color, 0..=255.
        let c = color.premultiply().to_color_u8();
        let (cr, cg, cb, ca) = (c.red() as u32, c.green() as u32, c.blue() as u32, c.alpha() as u32);
        let mut pen = x;
        for ch in s.chars() {
            if pen > clip_right {
                // Past the right edge of the clip: nothing more to draw.
                break;
            }
            let key = (w, ch, sk);
            if !self.cache.contains_key(&key) {
                let g = self.face_for(w, ch).raster(ch, size);
                self.cache.insert(key, g);
            }
            let g = &self.cache[&key];
            let advance = g.advance;
            if g.width == 0 || g.height == 0 {
                pen += advance;
                continue;
            }
            let gx = pen.round() as i32 + g.left - ox;
            let gy = y.round() as i32 + g.top - oy;
            let gw = g.width;
            let c0 = (-gx).max(0);
            let c1 = (pw - gx).min(gw);
            let r0 = (-gy).max(0);
            let r1 = (ph - gy).min(g.height);
            if c0 < c1 && r0 < r1 {
                let data = cv.data_mut();
                for row in r0..r1 {
                    let src = &g.bmp[(row * gw) as usize..((row + 1) * gw) as usize];
                    let base = (((gy + row) * pw + gx) * 4) as usize;
                    for col in c0..c1 {
                        let cov = src[col as usize] as u32;
                        if cov == 0 {
                            continue;
                        }
                        let i = base + (col * 4) as usize;
                        let px = &mut data[i..i + 4];
                        if cov == 255 && ca == 255 {
                            px[0] = cr as u8;
                            px[1] = cg as u8;
                            px[2] = cb as u8;
                            px[3] = 255;
                            continue;
                        }
                        // src-over with premultiplied source scaled by coverage.
                        let sa = mul255(ca, cov);
                        let inv = 255 - sa;
                        px[0] = (mul255(cr, cov) + mul255(px[0] as u32, inv)).min(255) as u8;
                        px[1] = (mul255(cg, cov) + mul255(px[1] as u32, inv)).min(255) as u8;
                        px[2] = (mul255(cb, cov) + mul255(px[2] as u32, inv)).min(255) as u8;
                        px[3] = (sa + mul255(px[3] as u32, inv)).min(255) as u8;
                    }
                }
            }
            pen += advance;
        }
        pen
    }
}

impl Default for Text {
    fn default() -> Self {
        Text::new()
    }
}
