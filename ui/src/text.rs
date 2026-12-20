//! Text with fontdue: glyphs are rasterized once per (font, char, size) and blended
//! straight into the canvas with integer math; advance widths are cached too.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use fontdue::{Font, FontSettings, Metrics};
use resvg::tiny_skia::Color;

use crate::canvas::Canvas;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Weight {
    Regular,
    Medium,
    // Only with Text::rich(); otherwise they draw as Regular or Medium.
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

struct Glyph {
    m: Metrics,
    bmp: Vec<u8>,
}

pub struct Text {
    regular: Font,
    medium: Font,
    italic: Option<Font>,
    medium_italic: Option<Font>,
    mono: Option<Font>,
    mono_bold: Option<Font>,
    /// Used for characters the chosen font lacks (arrows, boxes, math signs).
    fallback: Option<Font>,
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

fn load_path(path: &str) -> Option<Font> {
    let data = std::fs::read(path).ok()?;
    Font::from_bytes(data, FontSettings::default()).ok()
}

fn load_any(paths: &[&str]) -> Option<Font> {
    paths.iter().find_map(|p| load_path(p))
}

/// Where Roboto lives on Alpine, Debian and Arch; `AURA_UI_FONT_DIR` comes first.
const FONT_DIRS: &[&str] = &[
    "/usr/share/fonts/roboto",
    "/usr/share/fonts/truetype/roboto/unhinted/RobotoTTF",
    "/usr/share/fonts/truetype/roboto/unhinted",
    "/usr/share/fonts/TTF",
];

fn load(names: &[&str]) -> Option<Font> {
    let custom = std::env::var("AURA_UI_FONT_DIR").ok();
    for dir in custom.as_deref().into_iter().chain(FONT_DIRS.iter().copied()) {
        for name in names {
            if let Ok(data) = std::fs::read(format!("{dir}/{name}")) {
                if let Ok(f) = Font::from_bytes(data, FontSettings::default()) {
                    return Some(f);
                }
            }
        }
    }
    for path in ["/usr/share/fonts/dejavu/DejaVuSans.ttf", "/usr/share/fonts/TTF/DejaVuSans.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"] {
        if let Ok(data) = std::fs::read(path) {
            if let Ok(f) = Font::from_bytes(data, FontSettings::default()) {
                return Some(f);
            }
        }
    }
    None
}

impl Text {
    fn with(regular: Font, medium: Font) -> Text {
        Text {
            regular,
            medium,
            italic: None,
            medium_italic: None,
            mono: None,
            mono_bold: None,
            fallback: None,
            cache: FxMap::default(),
            advances: RefCell::new(FxMap::default()),
        }
    }

    pub fn new() -> Text {
        let regular = load(&["Roboto-Regular.ttf"]).expect("no usable font (install font-roboto or font-dejavu)");
        let medium = load(&["Roboto-Medium.ttf"]).unwrap_or_else(|| load(&["Roboto-Regular.ttf"]).unwrap());
        Text::with(regular, medium)
    }

    /// Text with italic, monospace and a fallback font, for rich text (Markdown).
    pub fn rich() -> Text {
        let mut t = Text::new();
        t.italic = load(&["Roboto-Italic.ttf"]);
        t.medium_italic = load(&["Roboto-MediumItalic.ttf", "Roboto-BoldItalic.ttf"]);
        t.mono = load_any(&["/usr/share/fonts/dejavu/DejaVuSansMono.ttf", "/usr/share/fonts/TTF/DejaVuSansMono.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"]);
        t.mono_bold = load_any(&["/usr/share/fonts/dejavu/DejaVuSansMono-Bold.ttf", "/usr/share/fonts/TTF/DejaVuSansMono-Bold.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf"]);
        t.fallback = load_any(&["/usr/share/fonts/dejavu/DejaVuSans.ttf", "/usr/share/fonts/TTF/DejaVuSans.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"]);
        t
    }

    fn primary(&self, w: Weight) -> &Font {
        match w {
            Weight::Regular => &self.regular,
            Weight::Medium => &self.medium,
            Weight::Italic => self.italic.as_ref().unwrap_or(&self.regular),
            Weight::MediumItalic => self.medium_italic.as_ref().unwrap_or(&self.medium),
            Weight::Mono => self.mono.as_ref().unwrap_or(&self.regular),
            Weight::MonoBold => self.mono_bold.as_ref().or(self.mono.as_ref()).unwrap_or(&self.medium),
        }
    }

    /// The font that draws `c` in weight `w`: the weight's own, or the fallback.
    fn font_for(&self, w: Weight, c: char) -> &Font {
        let f = self.primary(w);
        if !c.is_ascii() && f.lookup_glyph_index(c) == 0 && !c.is_whitespace() {
            if let Some(fb) = self.fallback.as_ref().filter(|fb| fb.lookup_glyph_index(c) != 0) {
                return fb;
            }
        }
        f
    }

    /// Advance width of one character.
    #[inline]
    pub fn advance(&self, c: char, size: f32, w: Weight) -> f32 {
        let key = (w, c, skey(size));
        if let Some(a) = self.advances.borrow().get(&key) {
            return *a;
        }
        let a = self.font_for(w, c).metrics(c, size).advance_width;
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
        // A line outside the clip only advances the pen.
        if !cv.visible(x - size, y - size * 1.3, f32::MAX / 4.0, size * 1.8) {
            return x + self.width(s, size, w);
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
                let (m, bmp) = self.font_for(w, ch).rasterize(ch, size);
                self.cache.insert(key, Glyph { m, bmp });
            }
            let g = &self.cache[&key];
            let m = &g.m;
            let advance = m.advance_width;
            if m.width == 0 || m.height == 0 {
                pen += advance;
                continue;
            }
            let gx = (pen + m.xmin as f32).round() as i32 - ox;
            let gy = (y - m.height as f32 - m.ymin as f32).round() as i32 - oy;
            let gw = m.width as i32;
            let c0 = (-gx).max(0);
            let c1 = (pw - gx).min(gw);
            let r0 = (-gy).max(0);
            let r1 = (ph - gy).min(m.height as i32);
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
