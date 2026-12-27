//! Text with ab_glyph: fonts are mapped from disk and parsed lazily, so a font
//! costs its file pages (shared by every process that maps it) and nothing per
//! glyph until the glyph is drawn. Each face loads on first use. Glyphs are
//! rasterized once per (weight, char, size) and blended straight into the canvas
//! with integer math; advance widths are cached too.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use ab_glyph::{point, Font as _, FontRef, PxScale, ScaleFont as _, VariableFont as _};
use resvg::tiny_skia::Color;

use crate::canvas::Canvas;
use crate::emoji::{self, Font as Emoji, Pic};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Weight {
    Regular,
    Medium,
    /// Roboto Light: a clock's figures, a large number.
    Light,
    /// Roboto Bold: titles ([`TITLE_SPACING`]) and the name of what is shown.
    Bold,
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

impl Glyph {
    /// A character that only steers its neighbours.
    fn nothing() -> Glyph {
        Glyph { left: 0, top: 0, width: 0, height: 0, advance: 0.0, bmp: Vec::new() }
    }
}

/// One font file, mapped read-only and parsed on demand.
pub(crate) struct Face {
    font: FontRef<'static>,
    /// From an em size in pixels to ab_glyph's scale (ascent minus descent).
    k: f32,
    /// The x-height in font units (the top of `x`); 0 when the face has no `x`.
    xh: f32,
}

impl Face {
    fn open(path: &str) -> Option<Face> {
        Face::from_data(crate::fonts::map(path.as_ref())?, 0)
    }

    /// The face `index` of a font file.
    pub(crate) fn from_data(data: &'static [u8], index: u32) -> Option<Face> {
        let mut font = FontRef::try_from_slice_and_index(data, index).ok()?;
        // One file for every weight: the thinnest is what it opens with.
        font.set_variation(b"wght", 400.0);
        let k = font.height_unscaled() / font.units_per_em()?;
        let xh = font.outline(font.glyph_id('x')).map_or(0.0, |o| o.bounds.max.y.max(0.0));
        Some(Face { font, k, xh })
    }

    fn scale(&self, size: f32) -> PxScale {
        PxScale::from(size * self.k)
    }

    /// Whether the font file `data` has a glyph for `c`.
    pub(crate) fn holds(data: &[u8], index: u32, c: char) -> bool {
        FontRef::try_from_slice_and_index(data, index).is_ok_and(|f| {
            let g = f.glyph_id(c);
            // Some files list characters they have only an empty shape for.
            g.0 != 0 && f.outline(g).is_some()
        })
    }

    pub(crate) fn has(&self, c: char) -> bool {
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
    light: OnceCell<Option<Face>>,
    bold: OnceCell<Option<Face>>,
    italic: OnceCell<Option<Face>>,
    medium_italic: OnceCell<Option<Face>>,
    mono: OnceCell<Option<Face>>,
    mono_bold: OnceCell<Option<Face>>,
    /// The system's other fonts, for scripts none of these has.
    chain: crate::fonts::Chain,
    /// For characters the chosen face lacks (arrows, boxes, math signs).
    fallback: OnceCell<Option<Face>>,
    serif: OnceCell<Option<Face>>,
    serif_bold: OnceCell<Option<Face>>,
    serif_italic: OnceCell<Option<Face>>,
    serif_bold_italic: OnceCell<Option<Face>>,
}

pub struct Text {
    faces: Faces,
    /// The colour pictures, looked for when the first emoji shows up.
    emoji: OnceCell<Option<Box<Emoji>>>,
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
        Text { faces: Faces::default(), emoji: OnceCell::new(), cache: FxMap::default(), advances: RefCell::new(FxMap::default()), curves: OnceCell::new() }
    }

    /// Whether there is a font to write with: drawing panics without one. For a program
    /// that must not find out halfway (lite-lock).
    pub fn usable() -> bool {
        open_in(FONT_DIRS, &["Roboto-Regular.ttf"]).or_else(|| open_in(DEJAVU_DIRS, &["DejaVuSans.ttf"])).is_some()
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
            Weight::Light => f.light.get_or_init(|| open_in(FONT_DIRS, &["Roboto-Light.ttf"])),
            Weight::Bold => f.bold.get_or_init(|| open_in(FONT_DIRS, &["Roboto-Bold.ttf"])),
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
            (None, Weight::Light | Weight::Italic | Weight::Mono | Weight::Math | Weight::Serif) => self.regular(),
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
            if let Some(other) = self.faces.chain.find(c) {
                return other;
            }
        }
        f
    }

    fn emoji(&self) -> Option<&Emoji> {
        self.emoji.get_or_init(|| Emoji::system().map(Box::new)).as_deref()
    }

    /// Whether the piece `s` is drawn as a colour picture: it asks for one, or no
    /// text font has it.
    fn pictured(&self, s: &str, w: Weight) -> bool {
        emoji::coloured(s) || (emoji::plain(s) && s.chars().next().is_some_and(|c| !self.face_for(w, c).has(c)))
    }

    /// The width of one piece of text (see [`crate::emoji`]): a letter with its
    /// accents, or a whole emoji however many characters it is written with.
    pub fn piece(&self, s: &str, size: f32, w: Weight) -> f32 {
        if s.len() == 1 {
            return self.advance(s.as_bytes()[0] as char, size, w);
        }
        if self.pictured(s, w) {
            if let Some(a) = self.emoji().and_then(|e| e.width(s, crate::theme::text_size(size))) {
                return a;
            }
        }
        s.chars().map(|c| self.advance(c, size, w)).sum()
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
        let a = if emoji::silent(c) { 0.0 } else { self.face_for(w, c).advance(c, size) };
        self.advances.borrow_mut().insert(key, a);
        a
    }

    pub fn width(&self, s: &str, size: f32, w: Weight) -> f32 {
        if emoji::any(s) {
            return emoji::pieces(s).map(|p| self.piece(p.1, size, w)).sum();
        }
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
        self.draw_spaced(cv, s, x, y, size, w, 0.0, color)
    }

    /// [`Text::draw`] with `em` of the size more (or less) after every letter, as CSS
    /// `letter-spacing` does: [`TITLE_SPACING`] for large titles. Measure it with
    /// [`Spaced`].
    #[allow(clippy::too_many_arguments)]
    pub fn draw_spaced(&mut self, cv: &mut Canvas, s: &str, x: f32, y: f32, size: f32, w: Weight, em: f32, color: Color) -> f32 {
        crate::access::word(cv, s, x, y, size);
        // The user's text size (style.text_scale). Larger text grows from the middle of
        // its lowercase letters, not up from the baseline: it stays centred in a button
        // or a row that placed it for its own size.
        let unscaled = size;
        let size = crate::theme::text_size(size);
        let y = y + (size - unscaled) * 0.36;
        crate::trace::text(cv, s, (x, y, || Spaced(&*self, em).width(s, unscaled, w)), size, w, color);
        // A line outside the clip only advances the pen.
        if !cv.visible(x - size, y - size * 1.3, f32::MAX / 4.0, size * 1.8) {
            return x + Spaced(&*self, em).width(s, unscaled, w);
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
        let base_y = crate::geom::px(y * k) as i32;
        let ink = Ink { size: dsize, sk, aa, w, y: base_y, origin: (ox, oy), area: (pw, ph), clip_right, spacing: em * dsize, rgba: (cr, cg, cb, ca), curve };
        let pen = x * k;
        let pen = if emoji::any(s) { self.pieces(cv, s, pen, &ink) } else { self.glyphs(cv, s, pen, &ink) };
        pen / k
    }

    /// Lays the characters of `s` one after the other; returns where the pen ends,
    /// in device pixels.
    fn glyphs(&mut self, cv: &mut Canvas, s: &str, mut pen: f32, ink: &Ink) -> f32 {
        let ((ox, oy), (pw, ph)) = (ink.origin, ink.area);
        for ch in s.chars() {
            if pen > ink.clip_right {
                // Past the right edge of the clip: nothing more to draw.
                break;
            }
            let key = (ink.w, ch, ink.sk, ink.aa);
            if !self.cache.contains_key(&key) {
                let g = if emoji::silent(ch) { Glyph::nothing() } else { self.face_for(ink.w, ch).raster(ch, ink.size, ink.aa) };
                self.cache.insert(key, g);
            }
            let g = &self.cache[&key];
            let advance = g.advance;
            if g.width == 0 || g.height == 0 {
                pen += advance + ink.spacing;
                continue;
            }
            let gx = pen.round() as i32 + g.left - ox;
            let gy = ink.y + g.top - oy;
            let c0 = (-gx).max(0);
            let c1 = (pw - gx).min(g.width);
            let r0 = (-gy).max(0);
            let r1 = (ph - gy).min(g.height);
            if c0 < c1 && r0 < r1 {
                let data = cv.data_mut();
                if ink.aa == Aa::Gray {
                    blend_gray(data, g, (gx, gy, pw), (c0, c1, r0, r1), ink.rgba, &ink.curve);
                } else {
                    blend_lcd(data, g, (gx, gy, pw), (c0, c1, r0, r1), ink.rgba, &ink.curve);
                }
            }
            pen += advance + ink.spacing;
        }
        pen
    }

    /// The same for a text with emoji in it: piece by piece.
    fn pieces(&mut self, cv: &mut Canvas, s: &str, mut pen: f32, ink: &Ink) -> f32 {
        for (_, p) in emoji::pieces(s) {
            if pen > ink.clip_right {
                break;
            }
            let drawn = if self.pictured(p, ink.w) {
                self.emoji().and_then(|e| e.draw(p, ink.size, |x, pic| blend_pic(cv, pic, (pen + x).round() as i32, ink)))
            } else {
                None
            };
            pen = match drawn {
                Some(advance) => pen + advance + ink.spacing,
                None => self.glyphs(cv, p, pen, ink),
            };
        }
        pen
    }
}

/// What every glyph of one line of text shares, in device pixels.
struct Ink {
    size: f32,
    sk: u32,
    aa: Aa,
    w: Weight,
    /// The baseline.
    y: i32,
    origin: (i32, i32),
    area: (i32, i32),
    clip_right: f32,
    /// Room after every letter.
    spacing: f32,
    /// The color, premultiplied.
    rgba: (u32, u32, u32, u32),
    curve: [u8; 256],
}

/// Lays a colour picture, as faint as the text's color is transparent.
fn blend_pic(cv: &mut Canvas, p: &Pic, x: i32, ink: &Ink) {
    let (gx, gy) = (x + p.left - ink.origin.0, ink.y + p.top - ink.origin.1);
    let (pw, ph) = ink.area;
    let (c0, c1) = ((-gx).max(0), (pw - gx).min(p.width));
    let (r0, r1) = ((-gy).max(0), (ph - gy).min(p.height));
    if c0 >= c1 {
        return;
    }
    let a = ink.rgba.3;
    let data = cv.data_mut();
    for row in r0..r1 {
        let src = &p.px[((row * p.width + c0) * 4) as usize..((row * p.width + c1) * 4) as usize];
        let at = (((gy + row) * pw + gx + c0) * 4) as usize;
        let dst = &mut data[at..at + src.len()];
        for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            let inv = 255 - mul255(s[3] as u32, a);
            for i in 0..4 {
                d[i] = (mul255(s[i] as u32, a) + mul255(d[i] as u32, inv)).min(255) as u8;
            }
        }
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

    /// The width of one piece of text (see [`crate::emoji::pieces`]).
    fn piece(&self, s: &str, size: f32, w: Weight) -> f32 {
        s.chars().map(|c| self.adv(c, size, w)).sum()
    }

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

    fn piece(&self, s: &str, size: f32, w: Weight) -> f32 {
        Text::piece(self, s, size, w)
    }

    fn width(&self, s: &str, size: f32, w: Weight) -> f32 {
        Text::width(self, s, size, w)
    }
}

/// The letter spacing (in ems) of a page's title and of a smaller heading, and of the
/// figures of a large clock.
pub const TITLE_SPACING: f32 = -0.02;
pub const HEADING_SPACING: f32 = -0.01;
pub const FIGURE_SPACING: f32 = -0.045;

/// Measures text drawn with [`Text::draw_spaced`]: what measures it plain, and the ems
/// after each letter.
pub struct Spaced<'a, M: Metrics>(pub &'a M, pub f32);

impl<M: Metrics> Metrics for Spaced<'_, M> {
    fn adv(&self, c: char, size: f32, w: Weight) -> f32 {
        self.0.adv(c, size, w) + self.1 * crate::theme::text_size(size)
    }

    fn piece(&self, s: &str, size: f32, w: Weight) -> f32 {
        self.0.piece(s, size, w) + self.1 * crate::theme::text_size(size)
    }

    fn width(&self, s: &str, size: f32, w: Weight) -> f32 {
        self.0.width(s, size, w) + emoji::pieces(s).count() as f32 * self.1 * crate::theme::text_size(size)
    }
}

/// The baseline of a line of text of `size` in a box `h` tall from `top`, where a
/// browser puts it.
pub fn baseline(top: f32, h: f32, size: f32) -> f32 {
    // Larger text (`style.text_scale`) grows from its middle: see [`Text::draw_spaced`].
    // Roboto's ascent and descent, in whole pixels.
    let (up, down) = ((size * 0.927_734).round(), (size * 0.244_141).round());
    // The room over the letters of a line is whole pixels too; the line itself stands in
    // the middle of a taller box.
    let line = h.min(crate::theme::line(size * 1.45));
    crate::geom::px(top + (h - line) / 2.0 + ((line - up - down) / 2.0).floor() + up)
}

/// [`wrap`] with lines about as long as each other: as many as `max` needs, none
/// left with a word alone (a title in two lines).
pub fn wrap_balanced(m: &impl Metrics, s: &str, size: f32, w: Weight, max: f32, out: &mut Vec<(usize, usize)>) {
    wrap(m, s, size, w, max, out);
    let n = out.len();
    if !(2..=4).contains(&n) || s.contains('\n') {
        return;
    }
    let (mut lo, mut hi) = (max / n as f32 * 0.5, max);
    for _ in 0..10 {
        let mid = (lo + hi) / 2.0;
        wrap(m, s, size, w, mid, out);
        // A word wider than the line counts as not fitting.
        if out.len() > n || out.iter().any(|&(a, b)| m.width(&s[a..b], size, w) > mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    wrap(m, s, size, w, hi, out);
}

/// Where `s` must be cut so that it and an ellipsis fit in `max`: `None` when the
/// whole of `s` fits.
pub fn cut_with(m: &impl Metrics, s: &str, size: f32, w: Weight, max: f32) -> Option<usize> {
    // A little more than asked: a box made from the same width, plus and minus its
    // padding, may come out a rounding error narrower.
    if m.width(s, size, w) <= max + 0.05 {
        return None;
    }
    let ell = m.adv('…', size, w);
    let mut acc = 0.0;
    for (i, c) in emoji::pieces(s) {
        let a = m.piece(c, size, w);
        if acc + a + ell > max {
            return Some(i);
        }
        acc += a;
    }
    Some(s.len())
}

/// A character of a script that breaks its lines anywhere: ideographs and kana.
fn breaks_anywhere(c: char) -> bool {
    matches!(c as u32, 0x3000..=0x30ff | 0x31f0..=0x31ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0xff01..=0xff60 | 0x20000..=0x3ffff)
}

/// How far into `s` a line must not be broken: to the next place between two
/// ideographs, with a comma or a closing bracket kept on the line before.
fn unbroken(s: &str) -> usize {
    const NOT_FIRST: &str = "、。，．・：；？！）］｝」』】〉》〕ーぁぃぅぇぉっゃゅょァィゥェォッャュョ々…ゝゞ\u{ff61}";
    const NOT_LAST: &str = "（［｛「『【〈《〔";
    let mut last = '\0';
    for (i, p) in emoji::pieces(s) {
        let c = p.chars().next().unwrap_or(' ');
        if i > 0 && (breaks_anywhere(last) || breaks_anywhere(c)) && !NOT_FIRST.contains(c) && !NOT_LAST.contains(last) {
            return i;
        }
        last = c;
    }
    s.len()
}

/// Splits `s` into lines no wider than `max`, as byte ranges into `s`, written to
/// `out` (cleared first, its buffer kept, so a layout done again allocates
/// nothing). Lines break at spaces, and between
/// ideographs; a word longer than a line stays whole. A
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
            // Chinese and Japanese are written without spaces: such a word comes in parts.
            let parts = word.bytes().any(|b| b >= 0xe3);
            let mut at = start;
            while at < end {
                let to = if parts { at + unbroken(&s[at..end]) } else { end };
                let gap = if at == start { space } else { 0.0 };
                let ww = m.width(&s[at..to], size, w);
                line = match line {
                    Some((a, _, lw)) if lw + gap + ww <= max => Some((a, to, lw + gap + ww)),
                    Some((a, b, _)) => {
                        out.push((a, b));
                        Some((at, to, ww))
                    }
                    None => Some((at, to, ww)),
                };
                at = to;
            }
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
    fn a_title_in_two_lines_is_balanced() {
        let mut out = Vec::new();
        let s = "one two three four five six";
        wrap_balanced(&Fixed, s, 10.0, Weight::Bold, 220.0, &mut out);
        let got: Vec<&str> = out.iter().map(|&(a, b)| &s[a..b]).collect();
        assert_eq!(got, ["one two three", "four five six"]);
        wrap_balanced(&Fixed, "one two", 10.0, Weight::Bold, 220.0, &mut out);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn spacing_counts_every_letter() {
        assert_eq!(Spaced(&Fixed, -0.1).width("abcd", 10.0, Weight::Bold), 36.0);
        assert_eq!(baseline(0.0, 18.125, 12.5), 13.0);
    }

    #[test]
    fn wraps_between_ideographs() {
        assert_eq!(lines("日本語のテキスト。", 40.0), ["日本語の", "テキス", "ト。"]);
        assert_eq!(lines("one 「日本」 two", 50.0), ["one", "「日本」", "two"]);
        assert_eq!(lines("한국어 텍스트", 40.0), ["한국어", "텍스트"]);
    }

    #[test]
    fn an_emoji_is_never_cut() {
        let s = "ab👩‍👩‍👧cd";
        let at = cut_with(&Fixed, s, 10.0, Weight::Regular, 45.0).unwrap();
        assert_eq!(&s[..at], "ab");
        assert_eq!(emoji::pieces("👩‍👩‍👧").count(), 1);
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
