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
    /// DejaVu Sans, which has the math signs, scripts and Greek letters.
    Math,
    /// A serif face for long reading (Noto Serif, else DejaVu Serif): regular,
    /// bold, italic and bold italic. A system without one draws Roboto.
    Serif,
    SerifBold,
    SerifItalic,
    SerifBoldItalic,
}

impl Weight {
    /// The face that stands for a document's font: one with serifs, one for code, or the
    /// plain one.
    pub fn of(font: &str, bold: bool, italic: bool) -> Weight {
        let n = font.to_ascii_lowercase();
        let has = |v: &[&str]| v.iter().any(|w| n.contains(w));
        if has(&["courier", "consolas", "mono", "menlo", "lucida console", "source code"]) {
            return if bold { Weight::MonoBold } else { Weight::Mono };
        }
        let serif = !n.contains("sans") && has(&["times", "georgia", "garamond", "cambria", "serif", "palatino", "bookman", "century school", "baskerville", "constantia", "rockwell", "bodoni", "roman"]);
        match (serif, bold, italic) {
            (true, true, true) => Weight::SerifBoldItalic,
            (true, true, _) => Weight::SerifBold,
            (true, _, true) => Weight::SerifItalic,
            (true, ..) => Weight::Serif,
            (_, true, true) => Weight::MediumItalic,
            (_, true, _) => Weight::Medium,
            (_, _, true) => Weight::Italic,
            _ => Weight::Regular,
        }
    }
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

/// Weight, character, size in quarter device pixels, and smoothing.
type Key = (Weight, char, u32, Aa);

/// How glyph edges are smoothed (`style.text_antialias`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Aa {
    /// One coverage value per pixel: right on every screen.
    Gray,
    /// One coverage value per subpixel (LCD panels with red, green, blue
    /// stripes from the left; `Bgr` the other way round).
    Rgb,
    Bgr,
}

impl Aa {
    fn current() -> Aa {
        match crate::theme::text_antialias() {
            1 => Aa::Rgb,
            2 => Aa::Bgr,
            _ => Aa::Gray,
        }
    }
}

/// Below this size (device pixels) the x-height of each glyph is snapped to
/// the pixel grid: the tops of lowercase letters fall on a pixel edge instead
/// of smearing over two rows (what light hinting does).
const SNAP_BELOW: f32 = 28.0;

/// `LITE_UI_TEXT_PLAIN=1`: coverage as rasterized, no grid snapping (to compare).
fn plain() -> bool {
    static P: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *P.get_or_init(|| std::env::var_os("LITE_UI_TEXT_PLAIN").is_some())
}

/// A rasterized glyph: coverage bytes, placed relative to the pen and baseline.
/// Subpixel glyphs hold three bytes per pixel (red, green, blue coverage).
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
    /// The x-height in font units (the top of `x`); 0 when the face has no `x`.
    xh: f32,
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
        let xh = font.outline(font.glyph_id('x')).map_or(0.0, |o| o.bounds.max.y.max(0.0));
        Some(Face { font, k, xh })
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

    /// The glyph's scale at `size`: the em size, with the vertical scale nudged
    /// (by at most a few percent) so that the x-height is a whole number of
    /// pixels at small sizes. Widths are untouched, so layout does not change.
    fn snapped(&self, size: f32) -> PxScale {
        let scale = self.scale(size);
        if size >= SNAP_BELOW || self.xh <= 0.0 || plain() {
            return scale;
        }
        let xh = self.xh * scale.y / self.font.height_unscaled();
        let target = xh.round().max(1.0);
        PxScale { x: scale.x, y: scale.y * target / xh }
    }

    fn raster(&self, c: char, size: f32, aa: Aa) -> Glyph {
        let scale = self.snapped(size);
        let id = self.font.glyph_id(c);
        let advance = self.font.as_scaled(self.scale(size)).h_advance(id);
        let empty = Glyph { left: 0, top: 0, width: 0, height: 0, advance, bmp: Vec::new() };
        if aa != Aa::Gray {
            return self.raster_lcd(id, scale, advance, aa == Aa::Bgr).unwrap_or(empty);
        }
        let Some(og) = self.font.outline_glyph(id.with_scale_and_position(scale, point(0.0, 0.0))) else {
            return empty;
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

    /// A subpixel glyph: drawn three times as wide, filtered across subpixels
    /// (FreeType's default LCD filter, which keeps color fringes faint), then
    /// three samples per pixel.
    fn raster_lcd(&self, id: ab_glyph::GlyphId, scale: PxScale, advance: f32, bgr: bool) -> Option<Glyph> {
        let wide = PxScale { x: scale.x * 3.0, y: scale.y };
        let og = self.font.outline_glyph(id.with_scale_and_position(wide, point(0.0, 0.0)))?;
        let b = og.px_bounds();
        let (sw, height) = (b.width() as i32, b.height() as i32);
        if sw <= 0 || height <= 0 {
            return None;
        }
        // Samples start on a whole pixel: pad on the left to a multiple of 3,
        // and 2 samples on each side for the filter.
        let lead = (b.min.x as i32).rem_euclid(3);
        let left = (b.min.x as i32 - lead).div_euclid(3) - 1;
        let width = (lead + sw + 2).div_euclid(3) + 2 + 1;
        let row = (width * 3) as usize;
        let mut raw = vec![0u8; row * height as usize];
        let off = 3 + lead;
        og.draw(|x, y, cov| {
            if let Some(px) = raw.get_mut(y as usize * row + (x as i32 + off) as usize) {
                *px = (cov * 255.0 + 0.5).min(255.0) as u8;
            }
        });
        const F: [u32; 5] = [8, 77, 86, 77, 8];
        let mut bmp = vec![0u8; raw.len()];
        for y in 0..height as usize {
            let src = &raw[y * row..(y + 1) * row];
            let dst = &mut bmp[y * row..(y + 1) * row];
            for i in 0..row {
                let mut acc = 0;
                for (k, f) in F.iter().enumerate() {
                    let j = i as i64 + k as i64 - 2;
                    if j >= 0 && (j as usize) < row {
                        acc += src[j as usize] as u32 * f;
                    }
                }
                dst[i] = (acc >> 8).min(255) as u8;
            }
            if bgr {
                for px in dst.chunks_exact_mut(3) {
                    px.swap(0, 2);
                }
            }
        }
        Some(Glyph { left, top: b.min.y as i32, width, height, advance, bmp })
    }
}

/// Coverage curves (256 bytes each) by text lightness: light text on a dark
/// ground loses weight when coverage is blended as is in sRGB (edge pixels come
/// out too dark), so its coverage is lifted towards what linear-light blending
/// gives; dark text gets a small lift only (full correction would thin it).
/// Small sizes get a little more (stem darkening), which keeps 1 px stems solid.
struct Curves {
    tables: [[u8; 256]; CURVES],
}

const CURVES: usize = 8;

impl Curves {
    fn new() -> Curves {
        let mut tables = [[0u8; 256]; CURVES];
        for (n, t) in tables.iter_mut().enumerate() {
            // Exponent from 1.0 (no change) to 1.0 + (CURVES-1) * 0.12.
            let g = 1.0 + n as f32 * 0.12;
            for (i, v) in t.iter_mut().enumerate() {
                *v = ((i as f32 / 255.0).powf(1.0 / g) * 255.0 + 0.5) as u8;
            }
        }
        Curves { tables }
    }

    /// The curve for text of `color` at `size` device pixels.
    fn pick(&self, color: Color, size: f32) -> &[u8; 256] {
        if plain() {
            return &self.tables[0];
        }
        // sRGB luma of the text color: 0 dark, 1 light.
        let l = 0.2126 * color.red() + 0.7152 * color.green() + 0.0722 * color.blue();
        let mut n = l * 4.0 + 0.5;
        if size < 15.0 {
            n += 1.0;
        }
        &self.tables[(n as usize).min(CURVES - 1)]
    }
}

/// Where Roboto lives on Alpine, Debian, Arch and Fedora; `LITE_UI_FONT_DIR` comes first.
const FONT_DIRS: &[&str] = &[
    "/usr/share/fonts/roboto",
    "/usr/share/fonts/truetype/roboto/unhinted/RobotoTTF",
    "/usr/share/fonts/truetype/roboto/unhinted",
    "/usr/share/fonts/TTF",
    "/usr/share/fonts/google-roboto",
];

/// Where DejaVu lives on Alpine, Arch, Debian and Fedora (one folder per family there).
const DEJAVU_DIRS: &[&str] = &[
    "/usr/share/fonts/dejavu",
    "/usr/share/fonts/TTF",
    "/usr/share/fonts/truetype/dejavu",
    "/usr/share/fonts/dejavu-sans-fonts",
    "/usr/share/fonts/dejavu-sans-mono-fonts",
];

/// Where a serif face is looked for: Noto (Alpine, Debian, Arch), then DejaVu.
const SERIF_DIRS: &[&str] = &[
    "/usr/share/fonts/noto",
    "/usr/share/fonts/truetype/noto",
    "/usr/share/fonts/opentype/noto",
    "/usr/share/fonts/dejavu",
    "/usr/share/fonts/TTF",
    "/usr/share/fonts/truetype/dejavu",
    "/usr/share/fonts/dejavu-serif-fonts",
];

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
    serif: OnceCell<Option<Face>>,
    serif_bold: OnceCell<Option<Face>>,
    serif_italic: OnceCell<Option<Face>>,
    serif_bold_italic: OnceCell<Option<Face>>,
}

pub struct Text {
    faces: Faces,
    cache: FxMap<Key, Glyph>,
    advances: RefCell<FxMap<(Weight, char, u32), f32>>,
    curves: OnceCell<Curves>,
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
        Text { faces: Faces::default(), cache: FxMap::default(), advances: RefCell::new(FxMap::default()), curves: OnceCell::new() }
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
            // The same face as the fallback: loaded once for both.
            Weight::Math => f.fallback.get_or_init(|| open_in(DEJAVU_DIRS, &["DejaVuSans.ttf"])),
            Weight::Serif => f.serif.get_or_init(|| open_in(SERIF_DIRS, &["NotoSerif-Regular.ttf", "DejaVuSerif.ttf"])),
            Weight::SerifBold => f.serif_bold.get_or_init(|| open_in(SERIF_DIRS, &["NotoSerif-Bold.ttf", "DejaVuSerif-Bold.ttf"])),
            Weight::SerifItalic => f.serif_italic.get_or_init(|| open_in(SERIF_DIRS, &["NotoSerif-Italic.ttf", "DejaVuSerif-Italic.ttf"])),
            Weight::SerifBoldItalic => f.serif_bold_italic.get_or_init(|| open_in(SERIF_DIRS, &["NotoSerif-BoldItalic.ttf", "DejaVuSerif-BoldItalic.ttf"])),
        };
        match (got, w) {
            (Some(face), _) => face,
            (None, Weight::Italic | Weight::Mono | Weight::Math | Weight::Serif) => self.regular(),
            (None, Weight::MonoBold) => self.face(Weight::Mono),
            // A missing serif italic keeps the emphasis in Roboto's italic.
            (None, Weight::SerifItalic) => self.face(Weight::Italic),
            (None, Weight::SerifBoldItalic) => self.face(Weight::MediumItalic),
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
        // The user's text size (style.text_scale).
        let size = crate::theme::text_size(size);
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

    /// Cuts `s` with an ellipsis so that it fits in `max` pixels. Allocates: a paint
    /// that runs often draws with [`Text::draw_fit`] instead.
    pub fn fit(&self, s: &str, size: f32, w: Weight, max: f32) -> String {
        match self.cut(s, size, w, max) {
            None => s.to_string(),
            Some(i) => {
                let mut out = String::with_capacity(i + 3);
                out.push_str(&s[..i]);
                out.push('…');
                out
            }
        }
    }

    /// Where `s` must be cut so that it and an ellipsis fit in `max` pixels: `None`
    /// when the whole of `s` fits.
    pub fn cut(&self, s: &str, size: f32, w: Weight, max: f32) -> Option<usize> {
        cut_with(self, s, size, w, max)
    }

    /// Draws `s` at (x, baseline y), cut with an ellipsis to fit `max`, with no
    /// allocation. Returns the end x.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_fit(&mut self, cv: &mut Canvas, s: &str, x: f32, y: f32, size: f32, w: Weight, color: Color, max: f32) -> f32 {
        match self.cut(s, size, w, max) {
            None => self.draw(cv, s, x, y, size, w, color),
            Some(i) => {
                let end = self.draw(cv, &s[..i], x, y, size, w, color);
                self.draw(cv, "…", end, y, size, w, color)
            }
        }
    }

    /// Draws `s` with its right edge at `right`. Returns its left x.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_right(&mut self, cv: &mut Canvas, s: &str, right: f32, y: f32, size: f32, w: Weight, color: Color) -> f32 {
        let x = (right - self.width(s, size, w)).round();
        self.draw(cv, s, x, y, size, w, color);
        x
    }

    /// Draws `s` centered on `cx`. Returns its left x.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_center(&mut self, cv: &mut Canvas, s: &str, cx: f32, y: f32, size: f32, w: Weight, color: Color) -> f32 {
        let x = (cx - self.width(s, size, w) / 2.0).round();
        self.draw(cv, s, x, y, size, w, color);
        x
    }

    /// Word wrap: see [`wrap`].
    pub fn wrap(&self, s: &str, size: f32, w: Weight, max: f32, out: &mut Vec<(usize, usize)>) {
        wrap(self, s, size, w, max, out)
    }

    /// Draws `s` with its baseline at `y`, starting at `x`. Returns the end x.
    ///
    /// Glyphs are drawn at the canvas's device resolution, each on a whole
    /// device pixel, with the baseline on a pixel edge; their coverage goes
    /// through a contrast curve picked by the text's lightness and size.
    pub fn draw(&mut self, cv: &mut Canvas, s: &str, x: f32, y: f32, size: f32, w: Weight, color: Color) -> f32 {
        // The user's text size (style.text_scale). Larger text grows from the middle of
        // its lowercase letters, not up from the baseline: it stays centred in a button
        // or a row that placed it for its own size.
        let unscaled = size;
        let size = crate::theme::text_size(size);
        let y = y + (size - unscaled) * 0.36;
        // A line outside the clip only advances the pen.
        if !cv.visible(x - size, y - size * 1.3, f32::MAX / 4.0, size * 1.8) {
            return x + self.width(s, unscaled, w);
        }
        let k = cv.scale();
        let dsize = size * k;
        let sk = skey(dsize);
        let aa = Aa::current();
        let (ox, oy) = cv.origin();
        let (pw, ph) = (cv.raw_width() as i32, cv.raw_height() as i32);
        let clip_right = (ox + pw) as f32;
        // Premultiplied color, 0..=255.
        let c = color.premultiply().to_color_u8();
        let (cr, cg, cb, ca) = (c.red() as u32, c.green() as u32, c.blue() as u32, c.alpha() as u32);
        let curve = *self.curves.get_or_init(Curves::new).pick(color, dsize);
        let base_y = (y * k).round() as i32;
        let mut pen = x * k;
        for ch in s.chars() {
            if pen > clip_right {
                // Past the right edge of the clip: nothing more to draw.
                break;
            }
            let key = (w, ch, sk, aa);
            if !self.cache.contains_key(&key) {
                let g = self.face_for(w, ch).raster(ch, dsize, aa);
                self.cache.insert(key, g);
            }
            let g = &self.cache[&key];
            let advance = g.advance;
            if g.width == 0 || g.height == 0 {
                pen += advance;
                continue;
            }
            let gx = pen.round() as i32 + g.left - ox;
            let gy = base_y + g.top - oy;
            let gw = g.width;
            let c0 = (-gx).max(0);
            let c1 = (pw - gx).min(gw);
            let r0 = (-gy).max(0);
            let r1 = (ph - gy).min(g.height);
            if c0 < c1 && r0 < r1 {
                let data = cv.data_mut();
                if aa == Aa::Gray {
                    blend_gray(data, g, (gx, gy, pw), (c0, c1, r0, r1), (cr, cg, cb, ca), &curve);
                } else {
                    blend_lcd(data, g, (gx, gy, pw), (c0, c1, r0, r1), (cr, cg, cb, ca), &curve);
                }
            }
            pen += advance;
        }
        pen / k
    }
}

/// Lays a grayscale glyph: src-over of the color scaled by the curved coverage.
#[inline]
fn blend_gray(data: &mut [u8], g: &Glyph, (gx, gy, pw): (i32, i32, i32), (c0, c1, r0, r1): (i32, i32, i32, i32), (cr, cg, cb, ca): (u32, u32, u32, u32), curve: &[u8; 256]) {
    let gw = g.width;
    for row in r0..r1 {
        let src = &g.bmp[(row * gw) as usize..((row + 1) * gw) as usize];
        let base = ((gy + row) * pw + gx) * 4;
        for col in c0..c1 {
            let raw = src[col as usize];
            if raw == 0 {
                continue;
            }
            let cov = curve[raw as usize] as u32;
            let i = (base + col * 4) as usize;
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

/// Lays a subpixel glyph: each channel blends with its own coverage.
#[inline]
fn blend_lcd(data: &mut [u8], g: &Glyph, (gx, gy, pw): (i32, i32, i32), (c0, c1, r0, r1): (i32, i32, i32, i32), (cr, cg, cb, ca): (u32, u32, u32, u32), curve: &[u8; 256]) {
    let row_len = (g.width * 3) as usize;
    for row in r0..r1 {
        let src = &g.bmp[row as usize * row_len..(row as usize + 1) * row_len];
        let base = ((gy + row) * pw + gx) * 4;
        for col in c0..c1 {
            let s3 = &src[col as usize * 3..col as usize * 3 + 3];
            if s3 == [0, 0, 0] {
                continue;
            }
            let cov = [curve[s3[0] as usize] as u32, curve[s3[1] as usize] as u32, curve[s3[2] as usize] as u32];
            let i = (base + col * 4) as usize;
            let px = &mut data[i..i + 4];
            for (k, cc) in [cr, cg, cb].into_iter().enumerate() {
                let sa = mul255(ca, cov[k]);
                px[k] = (mul255(cc, cov[k]) + mul255(px[k] as u32, 255 - sa)).min(255) as u8;
            }
            let m = cov[0].max(cov[1]).max(cov[2]);
            let sa = mul255(ca, m);
            px[3] = (sa + mul255(px[3] as u32, 255 - sa)).min(255) as u8;
        }
    }
}

impl Default for Text {
    fn default() -> Self {
        Text::new()
    }
}

/// Measures characters. [`Text`] is the one used for drawing; layout code that
/// takes `&impl Metrics` can be tested with a fixed width.
pub trait Metrics {
    /// The advance width of `c`.
    fn adv(&self, c: char, size: f32, w: Weight) -> f32;

    /// The width of `s`.
    fn width(&self, s: &str, size: f32, w: Weight) -> f32 {
        s.chars().map(|c| self.adv(c, size, w)).sum()
    }
}

impl Metrics for Text {
    #[inline]
    fn adv(&self, c: char, size: f32, w: Weight) -> f32 {
        self.advance(c, size, w)
    }

    fn width(&self, s: &str, size: f32, w: Weight) -> f32 {
        Text::width(self, s, size, w)
    }
}

/// Where `s` must be cut so that it and an ellipsis fit in `max`: `None` when the
/// whole of `s` fits.
pub fn cut_with(m: &impl Metrics, s: &str, size: f32, w: Weight, max: f32) -> Option<usize> {
    if m.width(s, size, w) <= max {
        return None;
    }
    let ell = m.adv('…', size, w);
    let mut acc = 0.0;
    for (i, c) in s.char_indices() {
        let a = m.adv(c, size, w);
        if acc + a + ell > max {
            return Some(i);
        }
        acc += a;
    }
    Some(s.len())
}

/// Splits `s` into lines no wider than `max`, as byte ranges into `s`, written to
/// `out` (cleared first, its buffer kept, so a layout done again allocates
/// nothing). Lines break at spaces; a word longer than a line stays whole. A
/// newline ends a line, and an empty line between two newlines is kept as an
/// empty range.
///
/// ```
/// use lite_ui::text::{wrap, Metrics, Weight};
/// struct Fixed;
/// impl Metrics for Fixed {
///     fn adv(&self, _: char, _: f32, _: Weight) -> f32 { 10.0 }
/// }
/// let mut lines = Vec::new();
/// wrap(&Fixed, "one two three", 14.0, Weight::Regular, 75.0, &mut lines);
/// assert_eq!(lines, [(0, 7), (8, 13)]);
/// ```
pub fn wrap(m: &impl Metrics, s: &str, size: f32, w: Weight, max: f32, out: &mut Vec<(usize, usize)>) {
    out.clear();
    if s.is_empty() {
        return;
    }
    let space = m.adv(' ', size, w);
    let paragraphs = s.contains('\n');
    let mut base = 0;
    for para in s.split('\n') {
        // The line being filled: its range and width.
        let mut line: Option<(usize, usize, f32)> = None;
        let mut pos = base;
        for word in para.split(' ') {
            let start = pos;
            let end = start + word.len();
            pos = end + 1;
            if word.is_empty() {
                continue;
            }
            let ww = m.width(word, size, w);
            line = match line {
                Some((a, _, lw)) if lw + space + ww <= max => Some((a, end, lw + space + ww)),
                Some((a, b, _)) => {
                    out.push((a, b));
                    Some((start, end, ww))
                }
                None => Some((start, end, ww)),
            };
        }
        match line {
            Some((a, b, _)) => out.push((a, b)),
            None if paragraphs => out.push((base, base)),
            None => {}
        }
        base += para.len() + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character is 10 px wide.
    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _: char, _: f32, _: Weight) -> f32 {
            10.0
        }
    }

    fn lines(s: &str, max: f32) -> Vec<&str> {
        let mut out = Vec::new();
        wrap(&Fixed, s, 10.0, Weight::Regular, max, &mut out);
        out.iter().map(|&(a, b)| &s[a..b]).collect()
    }

    #[test]
    fn wraps_at_spaces() {
        assert_eq!(lines("one two three", 75.0), ["one two", "three"]);
        assert_eq!(lines("one two three", 200.0), ["one two three"]);
        // A word longer than a line stays whole.
        assert_eq!(lines("a verylongword b", 50.0), ["a", "verylongword", "b"]);
        assert!(lines("", 50.0).is_empty());
        assert!(lines("   ", 50.0).is_empty());
    }

    #[test]
    fn wraps_paragraphs() {
        assert_eq!(lines("one\n\ntwo three", 50.0), ["one", "", "two", "three"]);
        assert_eq!(lines("è già\nqui", 200.0), ["è già", "qui"]);
    }

    #[test]
    fn wrap_reuses_its_buffer() {
        let mut out = Vec::with_capacity(8);
        let cap = out.capacity();
        wrap(&Fixed, "a b c d", 10.0, Weight::Regular, 10.0, &mut out);
        assert_eq!(out.len(), 4);
        assert_eq!(out.capacity(), cap);
    }

    #[test]
    fn cuts_with_room_for_the_ellipsis() {
        assert_eq!(cut_with(&Fixed, "abcdef", 10.0, Weight::Regular, 60.0), None);
        // 45 px: three characters and the ellipsis would take 40.
        assert_eq!(cut_with(&Fixed, "abcdef", 10.0, Weight::Regular, 45.0), Some(3));
        assert_eq!(cut_with(&Fixed, "èèèè", 10.0, Weight::Regular, 25.0), Some('è'.len_utf8()));
    }
}
