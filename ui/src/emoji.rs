//! Characters as people see them, and the colour pictures of emoji.
//!
//! One picture can be written with several characters: a family is four people
//! and three joiners, a flag is two letters, a hand carries its skin tone. A
//! *piece* is what the eye takes for one character; the cursor steps over it,
//! Backspace deletes it and the drawing gives it one picture. [`pieces`],
//! [`next`] and [`prev`] split a text that way, with no font needed.
//!
//! The pictures come from the system's emoji font (Noto Color Emoji), opened by
//! the first emoji a program measures or draws. Bitmap fonts (CBDT, sbix) and
//! layered ones (COLR) both work. A program that shows no emoji reads nothing
//! and keeps nothing; a system without the font draws what the text fonts have.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use resvg::tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, GradientStop, LinearGradient, Mask, Paint, PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode, Transform,
};
use rustybuzz::ttf_parser::{self, colr, GlyphId, OutlineBuilder, RasterImageFormat, RgbaColor};

use crate::text::FxMap;

const JOINER: char = '\u{200d}';
const TEXT_STYLE: char = '\u{fe0e}';
const EMOJI_STYLE: char = '\u{fe0f}';
const KEYCAP: char = '\u{20e3}';

/// Characters that belong to the one before them: accents and vowel signs, style
/// selectors, skin tones, the letters of subdivision flags.
fn extends(c: char) -> bool {
    let c = c as u32;
    if c < 0x300 {
        return false;
    }
    matches!(c,
        0x300..=0x36f | 0x483..=0x489 | 0x591..=0x5bd | 0x5bf | 0x5c1..=0x5c2 | 0x5c4..=0x5c5 | 0x5c7
        | 0x610..=0x61a | 0x64b..=0x65f | 0x670 | 0x6d6..=0x6dc | 0x6df..=0x6e4 | 0x6e7..=0x6e8 | 0x6ea..=0x6ed
        | 0x93a..=0x93c | 0x93e..=0x94f | 0x951..=0x957 | 0x962..=0x963
        | 0xe31 | 0xe34..=0xe3a | 0xe47..=0xe4e
        | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x20d0..=0x20ff
        | 0x3099..=0x309a | 0xfe00..=0xfe0f | 0xfe20..=0xfe2f
        | 0x1f3fb..=0x1f3ff | 0xe0020..=0xe007f | 0xe0100..=0xe01ef)
}

/// One of the 26 letters flags are written with, two by two.
pub fn flag_letter(c: char) -> bool {
    ('\u{1f1e6}'..='\u{1f1ff}').contains(&c)
}

/// One of the five skin tones, which colour the hand or face before them.
pub fn skin_tone(c: char) -> bool {
    ('\u{1f3fb}'..='\u{1f3ff}').contains(&c)
}

/// Whether `c` can be part of a joined picture.
fn pictograph(c: char) -> bool {
    let c = c as u32;
    matches!(c, 0xa9 | 0xae | 0x203c | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x21aa | 0x231a..=0x23ff | 0x24c2 | 0x25aa..=0x25fe
        | 0x2600..=0x27bf | 0x2934..=0x2935 | 0x2b05..=0x2b55 | 0x3030 | 0x303d | 0x3297 | 0x3299 | 0x1f000..=0x1faff)
}

/// Characters shown as a colour picture unless the text asks otherwise. The older
/// signs (a sun, a heart, an arrow) stay in the text's own face and colour.
fn colourful(c: char) -> bool {
    let c = c as u32;
    if c < 0x231a {
        return false;
    }
    if c >= 0x1f000 {
        return matches!(c, 0x1f004 | 0x1f0cf | 0x1f18e | 0x1f191..=0x1f19a | 0x1f1e6..=0x1f1ff | 0x1f201 | 0x1f21a | 0x1f22f
            | 0x1f232..=0x1f236 | 0x1f238..=0x1f23a | 0x1f250..=0x1f251 | 0x1f300..=0x1f64f | 0x1f680..=0x1f6ff
            | 0x1f7e0..=0x1f7eb | 0x1f7f0 | 0x1f900..=0x1f9ff | 0x1fa70..=0x1faff);
    }
    matches!(c, 0x231a..=0x231b | 0x23e9..=0x23ec | 0x23f0 | 0x23f3 | 0x25fd..=0x25fe | 0x2614..=0x2615 | 0x2648..=0x2653
        | 0x267f | 0x2693 | 0x26a1 | 0x26aa..=0x26ab | 0x26bd..=0x26be | 0x26c4..=0x26c5 | 0x26ce | 0x26d4 | 0x26ea
        | 0x26f2..=0x26f3 | 0x26f5 | 0x26fa | 0x26fd | 0x2705 | 0x270a..=0x270b | 0x2728 | 0x274c | 0x274e
        | 0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27b0 | 0x27bf | 0x2b1b..=0x2b1c | 0x2b50 | 0x2b55)
}

/// Characters that only steer the others: never drawn, not even as a box.
pub(crate) fn silent(c: char) -> bool {
    matches!(c as u32, 0xad | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2064 | 0x2066..=0x2069 | 0xfe00..=0xfe0f | 0xfeff | 0xe0001..=0xe01ef)
}

/// Whether `s` may hold a colour picture. Almost every text says no after one
/// look at its bytes, and is then drawn character by character.
#[inline]
pub(crate) fn any(s: &str) -> bool {
    // The first byte of everything from U+2000 on; keycaps and styles are there too.
    s.as_bytes().iter().any(|b| *b >= 0xe2) && s.chars().any(|c| c == EMOJI_STYLE || c == KEYCAP || colourful(c))
}

/// Whether the piece `s` asks to be drawn in the text's own face (U+FE0E).
pub(crate) fn plain(s: &str) -> bool {
    s.chars().nth(1) == Some(TEXT_STYLE)
}

/// Whether the piece `s` asks for a colour picture.
pub(crate) fn coloured(s: &str) -> bool {
    let mut it = s.chars();
    let Some(c) = it.next() else { return false };
    match it.next() {
        Some(TEXT_STYLE) => false,
        Some(EMOJI_STYLE) => pictograph(c) || s.contains(KEYCAP),
        Some('\u{1f3fb}'..='\u{1f3ff}') => pictograph(c),
        // The usual accent on a letter, or a joiner in a script that uses it.
        Some(KEYCAP) => c.is_ascii_digit() || c == '#' || c == '*',
        _ => colourful(c),
    }
}

/// Where the piece that starts at byte `i` of `s` ends.
pub fn next(s: &str, i: usize) -> usize {
    let mut it = s[i..].chars();
    let Some(first) = it.next() else { return s.len() };
    let mut end = i + first.len_utf8();
    // Plain letters, the usual case.
    if s.as_bytes().get(end).is_none_or(u8::is_ascii) {
        return end;
    }
    let mut last = first;
    if flag_letter(first) && s[end..].chars().next().is_some_and(flag_letter) {
        end += first.len_utf8();
    }
    let mut joined = pictograph(first);
    loop {
        let mut rest = s[end..].chars();
        match rest.next() {
            Some(c) if extends(c) => {
                end += c.len_utf8();
                last = c;
            }
            Some(JOINER) => {
                end += JOINER.len_utf8();
                last = JOINER;
            }
            Some(c) if last == JOINER && joined && pictograph(c) => {
                end += c.len_utf8();
                last = c;
                joined = true;
            }
            _ => return end,
        }
    }
}

/// Where the piece that ends at byte `i` of `s` starts.
pub fn prev(s: &str, i: usize) -> usize {
    let mut it = s[..i].char_indices().rev();
    let Some((mut at, mut c)) = it.next() else { return 0 };
    if c.is_ascii() {
        return at;
    }
    // Back to a character that surely starts a piece, then forward again.
    for (j, b) in it {
        if !(extends(c) || c == JOINER || b == JOINER || (flag_letter(c) && flag_letter(b))) {
            break;
        }
        (at, c) = (j, b);
    }
    loop {
        let n = next(s, at);
        if n >= i {
            return at;
        }
        at = n;
    }
}

/// The pieces of `s`, each with the byte it starts at.
///
/// ```
/// let family = "a👩‍👩‍👧é";
/// assert_eq!(lite_ui::emoji::pieces(family).count(), 3);
/// ```
pub fn pieces(s: &str) -> impl Iterator<Item = (usize, &str)> + '_ {
    let mut i = 0;
    std::iter::from_fn(move || {
        if i >= s.len() {
            return None;
        }
        let a = i;
        i = next(s, a);
        Some((a, &s[a..i]))
    })
}

/// The start of the piece byte `i` falls in (`i` itself on a boundary).
pub fn floor(s: &str, i: usize) -> usize {
    let mut at = 0;
    for (a, p) in pieces(s) {
        if a + p.len() > i {
            return a.min(i);
        }
        at = a + p.len();
    }
    at
}

/// Where the emoji font lives on Debian, Alpine, Arch and Fedora.
const FILES: &[&str] = &[
    "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
    "/usr/share/fonts/noto/NotoColorEmoji.ttf",
    "/usr/share/fonts/google-noto-color-emoji-fonts/Noto-COLRv1.ttf",
    "/usr/share/fonts/google-noto-emoji/NotoColorEmoji.ttf",
    "/usr/share/fonts/noto-emoji/NotoColorEmoji.ttf",
    "/usr/share/fonts/TTF/NotoColorEmoji.ttf",
];

/// Pictures kept, in bytes: some 1500 at the size of a line of text.
const KEEP: usize = 2 << 20;

/// A picture: premultiplied pixels, placed from the pen and the baseline.
pub(crate) struct Pic {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub px: Vec<u8>,
}

/// The glyphs of one piece, each with where it starts, and its whole width, in
/// font units. `None` when the font has no picture for it.
type Shape = Option<Rc<(Vec<(GlyphId, f32)>, f32)>>;

/// The emoji font.
pub(crate) struct Font {
    face: rustybuzz::Face<'static>,
    em: f32,
    shapes: RefCell<HashMap<Box<str>, Shape>>,
    pics: RefCell<FxMap<(u32, u32), Option<Rc<Pic>>>>,
    kept: Cell<usize>,
}

impl Font {
    /// The system's emoji font, if there is one.
    pub fn system() -> Option<Font> {
        if let Ok(dir) = std::env::var("LITE_UI_FONT_DIR") {
            if let Some(f) = ["NotoColorEmoji.ttf", "Noto-COLRv1.ttf"].iter().find_map(|n| Font::open(&format!("{dir}/{n}"))) {
                return Some(f);
            }
        }
        FILES.iter().find_map(|p| Font::open(p)).or_else(|| {
            crate::fonts::files().iter().filter_map(|p| p.to_str()).filter(|p| p.contains("Emoji") || p.contains("COLRv1")).find_map(Font::open)
        })
    }

    pub fn open(path: &str) -> Option<Font> {
        let data = crate::fonts::map(path.as_ref())?;
        let face = rustybuzz::Face::from_slice(data, 0)?;
        let t = face.tables();
        if t.cbdt.is_none() && t.colr.is_none() && t.sbix.is_none() {
            return None;
        }
        let em = face.units_per_em() as f32;
        Some(Font { face, em, shapes: RefCell::default(), pics: RefCell::default(), kept: Cell::new(0) })
    }

    fn shape(&self, s: &str) -> Shape {
        if let Some(got) = self.shapes.borrow().get(s) {
            return got.clone();
        }
        let mut buf = rustybuzz::UnicodeBuffer::new();
        buf.push_str(s);
        buf.set_direction(rustybuzz::Direction::LeftToRight);
        let out = rustybuzz::shape(&self.face, &[], buf);
        let mut pen = 0.0;
        let mut parts = Vec::new();
        for (g, p) in out.glyph_infos().iter().zip(out.glyph_positions()) {
            if p.x_advance > 0 {
                parts.push((GlyphId(g.glyph_id as u16), pen + p.x_offset as f32));
            }
            pen += p.x_advance as f32;
        }
        let ok = !parts.is_empty() && parts.iter().all(|p| p.0 .0 != 0);
        let shape: Shape = ok.then(|| Rc::new((parts, pen)));
        let mut shapes = self.shapes.borrow_mut();
        if shapes.len() >= 2048 {
            shapes.clear();
        }
        shapes.insert(s.into(), shape.clone());
        shape
    }

    /// The width of the piece `s` at `size` pixels per em; `None` when the font
    /// has no picture for it.
    pub fn width(&self, s: &str, size: f32) -> Option<f32> {
        self.shape(s).map(|p| p.1 * size / self.em)
    }

    /// Calls `put` with each picture of the piece `s` and its place, in pixels
    /// from the pen; returns the width.
    pub fn draw(&self, s: &str, size: f32, mut put: impl FnMut(f32, &Pic)) -> Option<f32> {
        let shape = self.shape(s)?;
        for &(g, x) in &shape.0 {
            if let Some(pic) = self.pic(g, size) {
                put(x * size / self.em, &pic);
            }
        }
        Some(shape.1 * size / self.em)
    }

    fn pic(&self, g: GlyphId, size: f32) -> Option<Rc<Pic>> {
        let key = (g.0 as u32, (size * 4.0).round() as u32);
        if let Some(p) = self.pics.borrow().get(&key) {
            return p.clone();
        }
        let pic = self.bitmap(g, size).or_else(|| layers(&self.face, g, size, self.em)).map(Rc::new);
        let bytes = pic.as_ref().map_or(0, |p| p.px.len());
        let mut pics = self.pics.borrow_mut();
        if self.kept.get() + bytes > KEEP {
            pics.clear();
            self.kept.set(0);
        }
        self.kept.set(self.kept.get() + bytes);
        pics.insert(key, pic.clone());
        pic
    }

    /// A picture kept in the font as a PNG, brought to `size`.
    fn bitmap(&self, g: GlyphId, size: f32) -> Option<Pic> {
        let img = self.face.glyph_raster_image(g, size.ceil().min(u16::MAX as f32) as u16)?;
        if img.format != RasterImageFormat::PNG || img.pixels_per_em == 0 {
            return None;
        }
        let src = Pixmap::decode_png(img.data).ok()?;
        let k = size / img.pixels_per_em as f32;
        let (w, h) = ((src.width() as f32 * k).round().max(1.0), (src.height() as f32 * k).round().max(1.0));
        let (w, h) = (w as u32, h as u32);
        let px = if w < src.width() && h < src.height() {
            shrink(&src, w, h)
        } else {
            let mut out = Pixmap::new(w, h)?;
            let ts = Transform::from_scale(w as f32 / src.width() as f32, h as f32 / src.height() as f32);
            out.draw_pixmap(0, 0, src.as_ref(), &PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() }, ts, None);
            out.take()
        };
        let top = -((img.y as f32 + src.height() as f32) * k).round() as i32;
        Some(Pic { left: (img.x as f32 * k).round() as i32, top, width: w as i32, height: h as i32, px })
    }
}

/// `src` brought down to `w` by `h`: each pixel is the mean of all it covers, so
/// that a large picture stays smooth in a line of text.
fn shrink(src: &Pixmap, w: u32, h: u32) -> Vec<u8> {
    /// For each output pixel: the first input pixel and the share of each.
    fn spans(from: u32, to: u32) -> Vec<(usize, Vec<f32>)> {
        let k = from as f32 / to as f32;
        (0..to)
            .map(|i| {
                let (a, b) = (i as f32 * k, ((i + 1) as f32 * k).min(from as f32));
                let first = a as u32;
                let last = (b.ceil() as u32).clamp(first + 1, from);
                (first as usize, (first..last).map(|p| ((p + 1) as f32).min(b) - (p as f32).max(a)).map(|v| v.max(0.0) / k).collect())
            })
            .collect()
    }
    let (cols, rows) = (spans(src.width(), w), spans(src.height(), h));
    let sw = src.width() as usize;
    let data = src.data();
    // Rows of the source narrowed to `w`, kept only as long as they are needed.
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    let mut acc = vec![0f32; w as usize * 4];
    for (y0, ys) in &rows {
        acc.fill(0.0);
        for (dy, fy) in ys.iter().enumerate() {
            let line = &data[(y0 + dy) * sw * 4..(y0 + dy + 1) * sw * 4];
            for ((x0, xs), sum) in cols.iter().zip(acc.chunks_exact_mut(4)) {
                for (px, fx) in line[x0 * 4..].chunks_exact(4).zip(xs) {
                    let f = fx * fy;
                    for c in 0..4 {
                        sum[c] += px[c] as f32 * f;
                    }
                }
            }
        }
        out.extend(acc.iter().map(|v| (v + 0.5).min(255.0) as u8));
    }
    out
}

/// A picture the font describes as painted shapes (COLR).
fn layers<'a>(face: &'a ttf_parser::Face<'a>, g: GlyphId, size: f32, em: f32) -> Option<Pic> {
    if !face.is_color_glyph(g) {
        return None;
    }
    let k = size / em;
    let adv = face.glyph_hor_advance(g)? as f32 * k;
    // Room around the letter box; what stays empty is cut off below.
    let (pad, up, down) = ((size * 0.15).ceil(), (size * 1.2).ceil(), (size * 0.45).ceil());
    let (w, h) = ((adv + pad * 2.0).ceil() as u32, (up + down) as u32);
    let mut p = Painter {
        face,
        ts: vec![Transform::from_row(k, 0.0, 0.0, -k, pad, up)],
        shape: None,
        clips: Vec::new(),
        planes: vec![(Pixmap::new(w, h)?, BlendMode::SourceOver)],
    };
    face.paint_color_glyph(g, 0, RgbaColor::new(0, 0, 0, 255), &mut p)?;
    while p.planes.len() > 1 {
        colr::Painter::pop_layer(&mut p);
    }
    let pm = p.planes.pop()?.0;
    let filled = |x: u32, y: u32| pm.data()[((y * w + x) * 4 + 3) as usize] != 0;
    let y0 = (0..h).find(|y| (0..w).any(|x| filled(x, *y)))?;
    let y1 = (0..h).rev().find(|y| (0..w).any(|x| filled(x, *y)))? + 1;
    let x0 = (0..w).find(|x| (y0..y1).any(|y| filled(*x, y)))?;
    let x1 = (0..w).rev().find(|x| (y0..y1).any(|y| filled(*x, y)))? + 1;
    let px = (y0..y1).flat_map(|y| pm.data()[((y * w + x0) * 4) as usize..((y * w + x1) * 4) as usize].iter().copied()).collect();
    Some(Pic { left: x0 as i32 - pad as i32, top: y0 as i32 - up as i32, width: (x1 - x0) as i32, height: (y1 - y0) as i32, px })
}

/// Draws the paint instructions of a COLR glyph.
struct Painter<'a> {
    face: &'a ttf_parser::Face<'a>,
    /// From font units to pixels, the innermost last.
    ts: Vec<Transform>,
    /// The outline just chosen, in pixels (`Some(None)` for an empty one); taken
    /// once it became a clip, and then paint fills the clip.
    shape: Option<Option<resvg::tiny_skia::Path>>,
    clips: Vec<Option<Mask>>,
    planes: Vec<(Pixmap, BlendMode)>,
}

struct Outline(PathBuilder);

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y)
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y)
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.quad_to(a, b, x, y)
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.cubic_to(a, b, c, d, x, y)
    }
    fn close(&mut self) {
        self.0.close()
    }
}

fn rgba(c: RgbaColor) -> Color {
    Color::from_rgba8(c.red, c.green, c.blue, c.alpha)
}

fn spread(e: colr::GradientExtend) -> SpreadMode {
    match e {
        colr::GradientExtend::Pad => SpreadMode::Pad,
        colr::GradientExtend::Repeat => SpreadMode::Repeat,
        colr::GradientExtend::Reflect => SpreadMode::Reflect,
    }
}

/// The stops in order, moved into 0..1, and where 0 and 1 were before.
fn line_up(stops: impl Iterator<Item = colr::ColorStop>) -> (Vec<(f32, Color)>, f32, f32) {
    let mut v: Vec<(f32, Color)> = stops.map(|s| (s.stop_offset, rgba(s.color))).collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (a, b) = (v.first().map_or(0.0, |s| s.0), v.last().map_or(1.0, |s| s.0));
    if b - a <= f32::EPSILON {
        return (v, 0.0, 1.0);
    }
    v.iter_mut().for_each(|s| s.0 = (s.0 - a) / (b - a));
    (v, a, b)
}

impl<'a> Painter<'a> {
    fn now(&self) -> Transform {
        self.ts.last().copied().unwrap_or_default()
    }

    fn shader(&self, paint: colr::Paint<'a>) -> Option<Shader<'static>> {
        let coords = self.face.variation_coordinates();
        let stops = |v: Vec<(f32, Color)>| v.into_iter().map(|(p, c)| GradientStop::new(p, c)).collect::<Vec<_>>();
        let flat = |v: &[(f32, Color)]| v.last().map(|s| Shader::SolidColor(s.1));
        match paint {
            colr::Paint::Solid(c) => Some(Shader::SolidColor(rgba(c))),
            colr::Paint::LinearGradient(g) => {
                let (v, a, b) = line_up(g.stops(0, coords));
                // The colours change along the line that is square to p0-p2.
                let (dx, dy) = (g.x1 - g.x0, g.y1 - g.y0);
                let (px, py) = (g.y2 - g.y0, g.x0 - g.x2);
                let len = px * px + py * py;
                let (dx, dy) = if len > 0.0 {
                    let t = (dx * px + dy * py) / len;
                    (px * t, py * t)
                } else {
                    (dx, dy)
                };
                let at = |t: f32| Point::from_xy(g.x0 + dx * t, g.y0 + dy * t);
                let solid = flat(&v);
                LinearGradient::new(at(a), at(b), stops(v), spread(g.extend), self.now()).or(solid)
            }
            colr::Paint::RadialGradient(g) => {
                let (mut v, a, b) = line_up(g.stops(0, coords));
                let at = |t: f32| (g.x0 + (g.x1 - g.x0) * t, g.y0 + (g.y1 - g.y0) * t, (g.r0 + (g.r1 - g.r0) * t).max(0.0));
                let ((x0, y0, r0), (x1, y1, r1)) = (at(a), at(b));
                // The inner circle becomes a point: its colour fills it.
                if r0 > 0.0 && r1 > r0 {
                    v.iter_mut().for_each(|s| s.0 = (r0 + s.0 * (r1 - r0)) / r1);
                }
                let solid = flat(&v);
                RadialGradient::new(Point::from_xy(x0, y0), Point::from_xy(x1, y1), r1, stops(v), spread(g.extend), self.now()).or(solid)
            }
            // Rare, and too fine to see at these sizes: its middle colour.
            colr::Paint::SweepGradient(g) => {
                let v = line_up(g.stops(0, coords)).0;
                v.get(v.len() / 2).map(|s| Shader::SolidColor(s.1))
            }
        }
    }

    fn clip(&mut self, path: Option<resvg::tiny_skia::Path>) {
        let (w, h) = (self.planes[0].0.width(), self.planes[0].0.height());
        let mask = match (self.clips.last().and_then(|m| m.as_ref()), path) {
            // An outline with nothing in it lets nothing through.
            (_, None) => Mask::new(w, h),
            (Some(m), Some(p)) => {
                let mut m = m.clone();
                m.intersect_path(&p, FillRule::Winding, true, Transform::identity());
                Some(m)
            }
            (None, Some(p)) => Mask::new(w, h).map(|mut m| {
                m.fill_path(&p, FillRule::Winding, true, Transform::identity());
                m
            }),
        };
        self.clips.push(mask);
    }
}

impl<'a> colr::Painter<'a> for Painter<'a> {
    fn outline_glyph(&mut self, g: GlyphId) {
        let mut b = Outline(PathBuilder::new());
        let ok = self.face.outline_glyph(g, &mut b).is_some();
        self.shape = Some(if ok { b.0.finish().and_then(|p| p.transform(self.now())) } else { None });
    }

    fn paint(&mut self, paint: colr::Paint<'a>) {
        let Some(shader) = self.shader(paint) else { return };
        let paint = Paint { shader, anti_alias: true, ..Paint::default() };
        let mask = self.clips.last().and_then(|m| m.as_ref());
        let Some((pm, _)) = self.planes.last_mut() else { return };
        match self.shape.take() {
            Some(Some(p)) => pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), mask),
            Some(None) => {}
            None => {
                if let Some(all) = Rect::from_xywh(0.0, 0.0, pm.width() as f32, pm.height() as f32) {
                    pm.fill_rect(all, &paint, Transform::identity(), mask);
                }
            }
        }
    }

    fn push_clip(&mut self) {
        let p = self.shape.take().flatten();
        self.clip(p);
    }

    fn push_clip_box(&mut self, b: colr::ClipBox) {
        let p = Rect::from_ltrb(b.x_min, b.y_min, b.x_max, b.y_max).and_then(|r| PathBuilder::from_rect(r).transform(self.now()));
        self.clip(p);
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn push_layer(&mut self, mode: colr::CompositeMode) {
        use colr::CompositeMode as C;
        let mode = match mode {
            C::Clear => BlendMode::Clear,
            C::Source => BlendMode::Source,
            C::Destination => BlendMode::Destination,
            C::SourceOver => BlendMode::SourceOver,
            C::DestinationOver => BlendMode::DestinationOver,
            C::SourceIn => BlendMode::SourceIn,
            C::DestinationIn => BlendMode::DestinationIn,
            C::SourceOut => BlendMode::SourceOut,
            C::DestinationOut => BlendMode::DestinationOut,
            C::SourceAtop => BlendMode::SourceAtop,
            C::DestinationAtop => BlendMode::DestinationAtop,
            C::Xor => BlendMode::Xor,
            C::Plus => BlendMode::Plus,
            C::Screen => BlendMode::Screen,
            C::Overlay => BlendMode::Overlay,
            C::Darken => BlendMode::Darken,
            C::Lighten => BlendMode::Lighten,
            C::ColorDodge => BlendMode::ColorDodge,
            C::ColorBurn => BlendMode::ColorBurn,
            C::HardLight => BlendMode::HardLight,
            C::SoftLight => BlendMode::SoftLight,
            C::Difference => BlendMode::Difference,
            C::Exclusion => BlendMode::Exclusion,
            C::Multiply => BlendMode::Multiply,
            C::Hue => BlendMode::Hue,
            C::Saturation => BlendMode::Saturation,
            C::Color => BlendMode::Color,
            C::Luminosity => BlendMode::Luminosity,
        };
        let (w, h) = (self.planes[0].0.width(), self.planes[0].0.height());
        if let Some(pm) = Pixmap::new(w, h) {
            self.planes.push((pm, mode));
        }
    }

    fn pop_layer(&mut self) {
        if self.planes.len() < 2 {
            return;
        }
        if let (Some((top, mode)), Some((below, _))) = (self.planes.pop(), self.planes.last_mut()) {
            below.draw_pixmap(0, 0, top.as_ref(), &PixmapPaint { blend_mode: mode, ..PixmapPaint::default() }, Transform::identity(), None);
        }
    }

    fn push_transform(&mut self, t: ttf_parser::Transform) {
        let now = self.now().pre_concat(Transform::from_row(t.a, t.b, t.c, t.d, t.e, t.f));
        self.ts.push(now);
    }

    fn pop_transform(&mut self) {
        if self.ts.len() > 1 {
            self.ts.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAMILY: &str = "👩‍👩‍👧";
    const TONE: &str = "👍🏽";
    const ITALY: &str = "🇮🇹";
    const SCOTLAND: &str = "🏴\u{e0067}\u{e0062}\u{e0073}\u{e0063}\u{e0074}\u{e007f}";
    const HEART_FIRE: &str = "❤️‍🔥";
    const KEY1: &str = "1️⃣";

    #[test]
    fn one_picture_is_one_piece() {
        for s in [FAMILY, TONE, ITALY, SCOTLAND, HEART_FIRE, KEY1, "👨🏿‍💻", "é", "e\u{301}", "☀️", "a", "中"] {
            let text = format!("x{s}y{s}{s}");
            let got: Vec<&str> = pieces(&text).map(|p| p.1).collect();
            assert_eq!(got, ["x", s, "y", s, s], "{s}");
            // Back over the same boundaries.
            let mut at = text.len();
            let mut back = Vec::new();
            while at > 0 {
                let a = prev(&text, at);
                back.push(&text[a..at]);
                at = a;
            }
            back.reverse();
            assert_eq!(back, got, "{s}");
        }
    }

    #[test]
    fn flags_go_two_by_two() {
        let three = "🇮🇹🇫🇷🇩🇪";
        assert_eq!(pieces(three).count(), 3);
        assert_eq!(&three[prev(three, three.len())..], "🇩🇪");
        // A letter left alone is a piece of its own.
        assert_eq!(pieces("🇮🇹🇫").count(), 2);
    }

    #[test]
    fn a_joiner_only_joins_pictures() {
        // Persian writes a joiner between letters.
        assert_eq!(pieces("a\u{200d}b").count(), 2);
        assert_eq!(floor(FAMILY, 5), 0);
        assert_eq!(floor("abc", 2), 2);
        assert_eq!(floor("abc", 3), 3);
    }

    #[test]
    fn text_signs_keep_the_text_colour() {
        for s in ["☀", "→", "✓", "❤", "©", "1", "☀\u{fe0e}", "⌚\u{fe0e}", "…", "中"] {
            assert!(!coloured(s), "{s}");
        }
        for s in ["☀️", "⌚", "😀", FAMILY, TONE, ITALY, KEY1, HEART_FIRE, "⛹🏽"] {
            assert!(coloured(s) && any(s), "{s}");
        }
        assert!(!any("Plain words, è and ñ… → ok"));
    }

    #[test]
    fn shrinking_keeps_the_mean() {
        let mut p = Pixmap::new(100, 90).unwrap();
        p.fill(Color::from_rgba8(200, 100, 50, 255));
        let px = shrink(&p, 13, 17);
        assert_eq!(px.len(), 13 * 17 * 4);
        assert!(px.chunks(4).all(|c| c == [200, 100, 50, 255]));
    }

    /// The pictures themselves, where the font is installed.
    #[test]
    fn the_font_draws_each_as_one_picture() {
        let Some(f) = Font::system() else { return };
        let one = f.width("😀", 20.0).unwrap();
        for s in ["😀", FAMILY, TONE, ITALY, SCOTLAND, HEART_FIRE, KEY1, "👨🏿‍💻", "☀️"] {
            assert!((f.width(s, 20.0).unwrap() - one).abs() < 0.5, "{s}");
            let mut n = 0;
            let mut hues = 0;
            f.draw(s, 20.0, |_, p| {
                n += 1;
                assert!(p.width > 8 && p.height > 8 && p.top < -8, "{s}");
                assert_eq!(p.px.len(), (p.width * p.height * 4) as usize);
                hues += p.px.chunks(4).filter(|c| c[3] > 200 && c[0].abs_diff(c[2]) > 40).count();
            });
            assert_eq!(n, 1, "{s}");
            // Not all are: a newer font draws every family as the same grey sign.
            assert!(hues > 10 || ![TONE, ITALY, HEART_FIRE, "😀"].contains(&s), "{s} has colours");
        }
        assert!(f.width("中", 20.0).is_none());
        assert!(f.kept.get() > 0 && f.kept.get() < KEEP);
    }
}
