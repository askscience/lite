//! Pictures made of drawing commands (WMF, EMF and LibreOffice's SVM), written again as
//! SVG so that they draw at any size. What a command asks for and SVG cannot do is left
//! out; a file that is cut short shows what it has.

use std::fmt::Write as _;
use std::io::Read as _;

use lite_ui::tiny_skia::Pixmap;

/// No picture needs more text than this.
const MOST: usize = 24 << 20;

type Rgb = [u8; 3];

/// The picture as SVG, with its size in points; None when it is none of these files.
pub fn to_svg(b: &[u8]) -> Option<String> {
    read(b, false).map(Pic::done)
}

/// Its size in points, without drawing it.
pub fn size(b: &[u8]) -> Option<(f64, f64)> {
    read(b, true).map(|p| p.size)
}

fn read(b: &[u8], head: bool) -> Option<Pic> {
    if b.starts_with(&[0x1f, 0x8b]) {
        // .wmz and .emz
        let mut v = Vec::new();
        flate2::read::GzDecoder::new(b).take(64 << 20).read_to_end(&mut v).ok()?;
        return if v.starts_with(&[0x1f, 0x8b]) { None } else { read(&v, head) };
    }
    if b.starts_with(b"VCLMTF") {
        svm(b, head)
    } else if u32_at(b, 0) == Some(1) && b.get(40..44) == Some(b" EMF") {
        emf(b, head)
    } else if u32_at(b, 0) == Some(0x9ac6_cdd7) || matches!(b.get(..6), Some([1 | 2, 0, 9, 0, 0, 1 | 3])) {
        wmf(b, head)
    } else {
        None
    }
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i.checked_add(2)?)?.try_into().ok()?))
}
fn i16_at(b: &[u8], i: usize) -> Option<f64> {
    u16_at(b, i).map(|v| f64::from(v as i16))
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i.checked_add(4)?)?.try_into().ok()?))
}
fn i32_at(b: &[u8], i: usize) -> Option<f64> {
    u32_at(b, i).map(|v| f64::from(v as i32))
}
fn f32_at(b: &[u8], i: usize) -> Option<f64> {
    u32_at(b, i).map(|v| f64::from(f32::from_bits(v))).filter(|v| v.is_finite())
}

// ---------- What is drawn ----------

#[derive(Clone, Debug, PartialEq)]
struct Pen {
    color: Rgb,
    width: f64,
    /// Dashes in widths of the line.
    dash: &'static [f64],
    cap: &'static str,
    join: &'static str,
}

const SOLID: Pen = Pen { color: [0; 3], width: 0.0, dash: &[], cap: "round", join: "round" };

#[derive(Clone, Debug)]
struct Face {
    /// The height of its letters, in the units of the drawing.
    size: f64,
    name: String,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    /// Degrees against the clock.
    turn: f64,
    symbol: bool,
}

impl Default for Face {
    fn default() -> Face {
        Face { size: 12.0, name: "Arial".into(), bold: false, italic: false, underline: false, strike: false, turn: 0.0, symbol: false }
    }
}

struct Pic {
    out: String,
    view: [f64; 4],
    /// Its size in points.
    size: (f64, f64),
    /// The clip the open group has.
    open: Option<usize>,
    clips: usize,
}

fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// A number short enough.
fn n(v: f64) -> String {
    let s = format!("{:.2}", if v.is_finite() { v.clamp(-1e9, 1e9) } else { 0.0 });
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if (c as u32) < 32 => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn base64(b: &[u8]) -> String {
    use ::base64::Engine as _;
    ::base64::engine::general_purpose::STANDARD.encode(b)
}

/// How a picture goes over what is there.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mix {
    Over,
    And,
    Or,
    Xor,
    None,
}

fn rop(code: u32) -> Mix {
    match code >> 16 & 0xff {
        0xaa => Mix::None,
        0x88 | 0xc0 => Mix::And,
        0xee | 0xbb => Mix::Or,
        0x66 | 0x5a => Mix::Xor,
        _ => Mix::Over,
    }
}

impl Mix {
    fn style(self) -> &'static str {
        match self {
            Mix::And => " style=\"mix-blend-mode:multiply\"",
            Mix::Or => " style=\"mix-blend-mode:screen\"",
            Mix::Xor => " style=\"mix-blend-mode:difference\"",
            _ => "",
        }
    }
}

impl Pic {
    fn new(view: [f64; 4], size: (f64, f64)) -> Option<Pic> {
        let good = view.iter().all(|v| v.is_finite()) && view[2] > 0.0 && view[3] > 0.0 && size.0 > 0.0 && size.1 > 0.0;
        good.then(|| Pic { out: String::new(), view, size: (size.0.min(1e5), size.1.min(1e5)), open: None, clips: 0 })
    }

    fn full(&self) -> bool {
        self.out.len() > MOST
    }

    /// Goes into the group of a clip.
    fn under(&mut self, clip: Option<usize>) {
        if self.open == clip {
            return;
        }
        if self.open.is_some() {
            self.out.push_str("</g>");
        }
        if let Some(c) = clip {
            let _ = write!(self.out, "<g clip-path=\"url(#c{c})\">");
        }
        self.open = clip;
    }

    /// A clip of the path `d` inside of `within`.
    fn clip(&mut self, d: &str, even: bool, within: Option<usize>) -> Option<usize> {
        self.under(None);
        self.clips += 1;
        let c = self.clips;
        let by = within.map_or(String::new(), |w| format!(" clip-path=\"url(#c{w})\""));
        let rule = if even { " clip-rule=\"evenodd\"" } else { "" };
        let _ = write!(self.out, "<clipPath id=\"c{c}\"{by}><path d=\"{}\"{rule}/></clipPath>", if d.is_empty() { "M0 0" } else { d });
        Some(c)
    }

    fn path(&mut self, d: &str, fill: Option<(Rgb, f64)>, pen: Option<&Pen>, even: bool, mix: Mix) {
        if d.is_empty() || (fill.is_none() && pen.is_none()) || mix == Mix::None || self.full() {
            return;
        }
        let _ = write!(self.out, "<path d=\"{d}\" fill=\"{}\"", fill.map_or("none".into(), |f| hex(f.0)));
        if let Some(f) = fill {
            if f.1 < 0.999 {
                let _ = write!(self.out, " fill-opacity=\"{}\"", n(f.1));
            }
            if even {
                self.out.push_str(" fill-rule=\"evenodd\"");
            }
        }
        if let Some(p) = pen {
            // The thinnest line there is still shows.
            let w = p.width.max(self.view[2].max(self.view[3]) / 1200.0);
            let _ = write!(self.out, " stroke=\"{}\" stroke-width=\"{}\" stroke-linecap=\"{}\" stroke-linejoin=\"{}\"", hex(p.color), n(w), p.cap, p.join);
            if !p.dash.is_empty() {
                let _ = write!(self.out, " stroke-dasharray=\"{}\"", p.dash.iter().map(|d| n(d * w)).collect::<Vec<_>>().join(" "));
            }
        }
        let _ = write!(self.out, "{}/>", mix.style());
    }

    /// Letters from `at` on their line; `dx` are their advances. `side`: 0 starts there,
    /// 1 is centered on it, 2 ends there.
    fn text(&mut self, at: (f64, f64), s: &str, f: &Face, color: Rgb, dx: &[f64], side: u8) {
        if s.trim().is_empty() || self.full() || f.size <= 0.0 {
            return;
        }
        let whole: f64 = dx.iter().sum();
        let mut x = String::new();
        let list = dx.len() >= s.chars().count() && whole > 0.0;
        if list {
            let mut now = at.0 - match side { 1 => whole / 2.0, 2 => whole, _ => 0.0 };
            for d in dx.iter().take(s.chars().count()) {
                let _ = write!(x, "{}{}", if x.is_empty() { "" } else { " " }, n(now));
                now += d;
            }
        } else {
            x = n(at.0);
        }
        let l = f.name.to_ascii_lowercase();
        let general = if l.contains("courier") || l.contains("mono") { "monospace" } else if l.contains("times") || l.contains("serif") && !l.contains("sans") || l.contains("roman") || l.contains("georgia") || l.contains("cambria") || f.symbol { "serif" } else { "sans-serif" };
        let _ = write!(self.out, "<text xml:space=\"preserve\" x=\"{x}\" y=\"{}\" font-family=\"'{}', {general}\" font-size=\"{}\" fill=\"{}\"", n(at.1), escape(&f.name.replace(['\'', ','], " ")), n(f.size), hex(color));
        for (on, a) in [(f.bold, " font-weight=\"bold\""), (f.italic, " font-style=\"italic\""), (!list && side == 1, " text-anchor=\"middle\""), (!list && side == 2, " text-anchor=\"end\"")] {
            if on {
                self.out.push_str(a);
            }
        }
        if f.underline || f.strike {
            let _ = write!(self.out, " text-decoration=\"{}\"", if f.underline && f.strike { "underline line-through" } else if f.underline { "underline" } else { "line-through" });
        }
        if f.turn != 0.0 {
            let _ = write!(self.out, " transform=\"rotate({} {} {})\"", n(-f.turn), n(at.0), n(at.1));
        }
        let _ = write!(self.out, ">{}</text>", escape(s));
    }

    /// A picture over the box from `a` to `b`, mirrored when they are the wrong way round.
    fn image(&mut self, a: (f64, f64), b: (f64, f64), p: &Dib, mix: Mix) {
        let (w, h) = (b.0 - a.0, b.1 - a.1);
        if mix == Mix::None || w == 0.0 || h == 0.0 || self.full() {
            return;
        }
        let Some(png) = p.png() else { return };
        let _ = write!(self.out, "<image preserveAspectRatio=\"none\" width=\"{}\" height=\"{}\" transform=\"translate({} {}) scale({} {})\"{} xlink:href=\"data:image/png;base64,{}\"/>", n(w.abs()), n(h.abs()), n(a.0), n(a.1), if w < 0.0 { -1 } else { 1 }, if h < 0.0 { -1 } else { 1 }, mix.style(), base64(&png));
    }

    fn done(mut self) -> String {
        self.under(None);
        let v = self.view;
        format!("<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{}pt\" height=\"{}pt\" viewBox=\"{} {} {} {}\" preserveAspectRatio=\"none\">{}</svg>", n(self.size.0), n(self.size.1), n(v[0]), n(v[1]), n(v[2]), n(v[3]), self.out)
    }
}

fn poly(d: &mut String, p: &[(f64, f64)], close: bool) {
    for (i, q) in p.iter().enumerate() {
        let _ = write!(d, "{}{} {}", if i == 0 { "M" } else { "L" }, n(q.0), n(q.1));
    }
    if close && !p.is_empty() {
        d.push('Z');
    }
}

/// An arc of the ellipse in the box `l t r b`, from the ray to `s` to the ray to `e`,
/// against the clock when `left`. `how`: 0 an arc, 1 a chord, 2 a pie.
#[allow(clippy::too_many_arguments)]
fn arc(b: [f64; 4], s: (f64, f64), e: (f64, f64), left: bool, how: u8, mut map: impl FnMut(f64, f64) -> (f64, f64)) -> Vec<(f64, f64)> {
    let (cx, cy, rx, ry) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0, (b[2] - b[0]).abs() / 2.0, (b[3] - b[1]).abs() / 2.0);
    if rx == 0.0 || ry == 0.0 {
        return Vec::new();
    }
    let at = |p: (f64, f64)| ((p.1 - cy) / ry).atan2((p.0 - cx) / rx);
    let (from, to) = (at(s), at(e));
    let mut turn = to - from;
    if left && turn >= 0.0 {
        turn -= std::f64::consts::TAU;
    } else if !left && turn <= 0.0 {
        turn += std::f64::consts::TAU;
    }
    let mut out: Vec<(f64, f64)> = (0..=48)
        .map(|i| {
            let a = from + turn * f64::from(i) / 48.0;
            map(cx + rx * a.cos(), cy + ry * a.sin())
        })
        .collect();
    if how == 2 {
        out.push(map(cx, cy));
    }
    out
}

/// The outline of a box with round corners, as points.
fn rounded(b: [f64; 4], rx: f64, ry: f64, mut map: impl FnMut(f64, f64) -> (f64, f64)) -> Vec<(f64, f64)> {
    let (l, t, r, w) = (b[0].min(b[2]), b[1].min(b[3]), b[0].max(b[2]), b[1].max(b[3]));
    let (rx, ry) = (rx.abs().min((r - l) / 2.0), ry.abs().min((w - t) / 2.0));
    let mut out = Vec::new();
    for (cx, cy, a) in [(r - rx, t + ry, -90.0f64), (r - rx, w - ry, 0.0), (l + rx, w - ry, 90.0), (l + rx, t + ry, 180.0)] {
        for i in 0..=12 {
            let a = (a + 7.5 * f64::from(i)).to_radians();
            out.push(map(cx + rx * a.cos(), cy + ry * a.sin()));
        }
    }
    out
}

// ---------- Pictures of dots ----------

struct Dib {
    w: usize,
    h: usize,
    /// Four bytes a dot: red, green, blue, how much it covers.
    px: Vec<u8>,
}

impl Dib {
    /// Reads the head at `b` and the dots at `bits` (after the palette when None).
    fn read(b: &[u8], bits: Option<&[u8]>) -> Option<Dib> {
        let head = u32_at(b, 0)? as usize;
        let (w, h, depth, how, used, old);
        if head == 12 {
            (w, h, depth, how, used, old) = (f64::from(u16_at(b, 4)?), i16_at(b, 6)?, u16_at(b, 10)?, 0, 0, true);
        } else {
            (w, h, depth, how, used, old) = (i32_at(b, 4)?, i32_at(b, 8)?, u16_at(b, 14)?, u32_at(b, 16)?, u32_at(b, 32)? as usize, false);
        }
        let (down, w, h) = (h < 0.0, w as usize, h.abs() as usize);
        if w == 0 || h == 0 || w.checked_mul(h)? > 64 << 20 || !(12..=4096).contains(&head) {
            return None;
        }
        let colors = if depth <= 8 { if used == 0 || used > 256 { 1usize << depth } else { used } } else { 0 };
        let one = if old { 3 } else { 4 };
        let masks: [u32; 3] = if how == 3 && !old { [u32_at(b, 40)?, u32_at(b, 44)?, u32_at(b, 48)?] } else if depth == 16 { [0x7c00, 0x3e0, 0x1f] } else { [0xff_0000, 0xff00, 0xff] };
        let table = head + if how == 3 && head == 40 { 12 } else { 0 };
        let palette: Vec<Rgb> = (0..colors).filter_map(|i| b.get(table + i * one..table + i * one + 3).map(|c| [c[2], c[1], c[0]])).collect();
        let bits = match bits {
            Some(b) => b,
            None => b.get(table + colors * one..)?,
        };
        if how == 4 || how == 5 {
            // A whole .jpg or .png.
            let i = image::load_from_memory(bits).ok()?.to_rgba8();
            return Some(Dib { w: i.width() as usize, h: i.height() as usize, px: i.into_raw() });
        }
        let row = (w * usize::from(depth)).div_ceil(32) * 4;
        let rows: std::borrow::Cow<[u8]> = if how == 1 || how == 2 { packed(bits, w, h, how == 2, row).into() } else { bits.into() };
        let mut px = vec![0u8; w * h * 4];
        let color = |i: u8| palette.get(usize::from(i)).copied().unwrap_or([0; 3]);
        let part = |v: u32, m: u32| if m == 0 { 0 } else { ((u64::from(v & m) >> m.trailing_zeros()) * 255 / (u64::from(m) >> m.trailing_zeros())) as u8 };
        for y in 0..h {
            let from = if down { y } else { h - 1 - y } * row;
            let Some(line) = rows.get(from..) else { continue };
            for x in 0..w {
                let c = match depth {
                    1 => line.get(x / 8).map(|v| color(v >> (7 - x % 8) & 1)),
                    4 => line.get(x / 2).map(|v| color(if x % 2 == 0 { v >> 4 } else { v & 15 })),
                    8 => line.get(x).map(|v| color(*v)),
                    16 => u16_at(line, x * 2).map(|v| [0, 1, 2].map(|k| part(u32::from(v), masks[k]))),
                    24 => line.get(x * 3..x * 3 + 3).map(|v| [v[2], v[1], v[0]]),
                    32 => u32_at(line, x * 4).map(|v| [0, 1, 2].map(|k| part(v, masks[k]))),
                    _ => return None,
                };
                if let Some(c) = c {
                    let at = (y * w + x) * 4;
                    px[at..at + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
                }
            }
        }
        Some(Dib { w, h, px })
    }

    fn part(&self, x: f64, y: f64, w: f64, h: f64) -> Option<Dib> {
        let (x, y) = (x.max(0.0) as usize, y.max(0.0) as usize);
        let (w, h) = ((w.abs() as usize).min(self.w.checked_sub(x)?), (h.abs() as usize).min(self.h.checked_sub(y)?));
        if w == 0 || h == 0 {
            return None;
        }
        let px = (y..y + h).flat_map(|r| self.px[(r * self.w + x) * 4..(r * self.w + x + w) * 4].iter().copied()).collect();
        Some(Dib { w, h, px })
    }

    fn mean(&self) -> Rgb {
        let k = (self.px.len() / 4).max(1);
        [0, 1, 2].map(|i| (self.px.iter().skip(i).step_by(4).map(|v| *v as usize).sum::<usize>() / k) as u8)
    }

    fn png(&self) -> Option<Vec<u8>> {
        let mut pm = Pixmap::new(self.w as u32, self.h as u32)?;
        for (d, s) in pm.data_mut().chunks_exact_mut(4).zip(self.px.chunks_exact(4)) {
            let a = u32::from(s[3]);
            for i in 0..3 {
                d[i] = (u32::from(s[i]) * a / 255) as u8;
            }
            d[3] = s[3];
        }
        pm.encode_png().ok()
    }
}

/// Runs of the same dot, written out.
fn packed(b: &[u8], w: usize, h: usize, four: bool, row: usize) -> Vec<u8> {
    let mut out = vec![0u8; row * h];
    let (mut x, mut y, mut i) = (0usize, 0usize, 0usize);
    let mut put = |x: usize, y: usize, v: u8| {
        if x < w && y < h {
            if four {
                let c = &mut out[y * row + x / 2];
                *c = if x % 2 == 0 { *c & 15 | v << 4 } else { *c & 240 | v & 15 };
            } else {
                out[y * row + x] = v;
            }
        }
    };
    while let (Some(&a), Some(&v)) = (b.get(i), b.get(i + 1)) {
        i += 2;
        match (a, v) {
            (0, 0) => (x, y) = (0, y + 1),
            (0, 1) => break,
            (0, 2) => {
                x += usize::from(*b.get(i).unwrap_or(&0));
                y += usize::from(*b.get(i + 1).unwrap_or(&0));
                i += 2;
            }
            (0, k) => {
                let k = usize::from(k);
                for j in 0..k {
                    let v = *b.get(i + if four { j / 2 } else { j }).unwrap_or(&0);
                    put(x, y, if !four { v } else if j % 2 == 0 { v >> 4 } else { v & 15 });
                    x += 1;
                }
                let bytes = if four { k.div_ceil(2) } else { k };
                i += bytes + bytes % 2;
            }
            (k, v) => {
                for j in 0..usize::from(k) {
                    put(x, y, if !four { v } else if j % 2 == 0 { v >> 4 } else { v & 15 });
                    x += 1;
                }
            }
        }
        if y >= h {
            break;
        }
    }
    out
}

// ---------- Windows ----------

#[derive(Clone, Debug)]
enum Tool {
    Pen(Option<Pen>),
    Brush(Option<(Rgb, f64)>),
    Font(Face),
    Other,
}

#[derive(Clone)]
struct Dc {
    pen: Option<Pen>,
    brush: Option<(Rgb, f64)>,
    face: Face,
    ink: Rgb,
    ground: Rgb,
    align: u32,
    even: bool,
    at: (f64, f64),
    /// From the drawing's units to the window's, then to the page's.
    world: [f64; 6],
    from: [f64; 4],
    to: [f64; 4],
    clip: Option<usize>,
    left: bool,
}

impl Dc {
    fn new(from: [f64; 4], to: [f64; 4]) -> Dc {
        Dc { pen: Some(SOLID), brush: Some(([255; 3], 1.0)), face: Face::default(), ink: [0; 3], ground: [255; 3], align: 0, even: true, at: (0.0, 0.0), world: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], from, to, clip: None, left: true }
    }
    fn map(&self, x: f64, y: f64) -> (f64, f64) {
        let m = self.world;
        let (x, y) = (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        let k = |e: f64, w: f64| if w != 0.0 { e / w } else { 1.0 };
        ((x - self.from[0]) * k(self.to[2], self.from[2]) + self.to[0], (y - self.from[1]) * k(self.to[3], self.from[3]) + self.to[1])
    }
    /// How much larger a length gets.
    fn scale(&self) -> f64 {
        let (o, x, y) = (self.map(0.0, 0.0), self.map(1.0, 0.0), self.map(0.0, 1.0));
        ((x.0 - o.0) * (y.1 - o.1) - (x.1 - o.1) * (y.0 - o.0)).abs().sqrt()
    }
    fn tall(&self) -> f64 {
        let (o, y) = (self.map(0.0, 0.0), self.map(0.0, 1.0));
        (y.0 - o.0).hypot(y.1 - o.1)
    }
    fn wide(&self) -> f64 {
        let (o, x) = (self.map(0.0, 0.0), self.map(1.0, 0.0));
        (x.0 - o.0).hypot(x.1 - o.1)
    }
    fn pick(&mut self, t: &Tool) {
        match t {
            Tool::Pen(p) => self.pen.clone_from(p),
            Tool::Brush(b) => self.brush = *b,
            Tool::Font(f) => self.face = f.clone(),
            Tool::Other => {}
        }
    }
    fn corners(&self, b: [f64; 4]) -> Vec<(f64, f64)> {
        vec![self.map(b[0], b[1]), self.map(b[2], b[1]), self.map(b[2], b[3]), self.map(b[0], b[3])]
    }
}

struct Gdi {
    pic: Pic,
    dc: Dc,
    kept: Vec<Dc>,
    tools: Vec<Option<Tool>>,
    /// The path between its beginning and its end, when one is being made.
    path: Option<String>,
    made: String,
}

/// The dashes, ends and corners of a pen's style.
fn pen_of(style: u32, width: f64, color: Rgb) -> Option<Pen> {
    let dash: &'static [f64] = match style & 15 {
        5 => return None,
        1 => &[3.0, 1.0],
        2 => &[1.0, 1.0],
        3 => &[3.0, 1.0, 1.0, 1.0],
        4 => &[3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        _ => &[],
    };
    let cap = match style >> 8 & 15 { 1 => "square", 2 => "butt", _ => "round" };
    let join = match style >> 12 & 15 { 1 => "bevel", 2 => "miter", _ => "round" };
    // Between round ends dashes would grow together.
    Some(Pen { color, width: width.abs(), dash, cap: if dash.is_empty() { cap } else { "butt" }, join })
}

fn brush_of(style: u32, color: Rgb) -> Option<(Rgb, f64)> {
    match style {
        1 => None,
        // Lines over the ground read as a lighter tone.
        2 => Some((color, 0.35)),
        _ => Some((color, 1.0)),
    }
}

fn rgb(v: u32) -> Rgb {
    [v as u8, (v >> 8) as u8, (v >> 16) as u8]
}

impl Gdi {
    fn new(pic: Pic, dc: Dc) -> Gdi {
        Gdi { pic, dc, kept: Vec::new(), tools: Vec::new(), path: None, made: String::new() }
    }

    fn pen(&self) -> Option<Pen> {
        self.dc.pen.as_ref().map(|p| Pen { width: p.width * self.dc.scale(), ..p.clone() })
    }

    /// Draws a path, or adds it to the one being made.
    fn draw(&mut self, d: String, fill: bool, line: bool) {
        if let Some(p) = &mut self.path {
            if p.len() < MOST {
                p.push_str(&d);
            }
            return;
        }
        self.pic.under(self.dc.clip);
        let pen = self.pen().filter(|_| line);
        self.pic.path(&d, self.dc.brush.filter(|_| fill), pen.as_ref(), self.dc.even, Mix::Over);
    }

    fn line_to(&mut self, p: &[(f64, f64)], curve: bool) {
        let m: Vec<_> = p.iter().map(|p| self.dc.map(p.0, p.1)).collect();
        let mut d = String::new();
        // A path that is being made goes on.
        if self.path.as_ref().is_none_or(|p| p.is_empty() || p.ends_with('Z')) {
            let a = self.dc.map(self.dc.at.0, self.dc.at.1);
            let _ = write!(d, "M{} {}", n(a.0), n(a.1));
        }
        if curve {
            for c in m.chunks_exact(3) {
                let _ = write!(d, "C{} {} {} {} {} {}", n(c[0].0), n(c[0].1), n(c[1].0), n(c[1].1), n(c[2].0), n(c[2].1));
            }
        } else {
            for c in &m {
                let _ = write!(d, "L{} {}", n(c.0), n(c.1));
            }
        }
        if let Some(l) = p.last() {
            self.dc.at = *l;
        }
        self.draw(d, false, true);
    }

    fn curves(&mut self, p: &[(f64, f64)]) {
        let m: Vec<_> = p.iter().map(|p| self.dc.map(p.0, p.1)).collect();
        let Some(a) = m.first() else { return };
        let mut d = format!("M{} {}", n(a.0), n(a.1));
        for c in m[1..].chunks_exact(3) {
            let _ = write!(d, "C{} {} {} {} {} {}", n(c[0].0), n(c[0].1), n(c[1].0), n(c[1].1), n(c[2].0), n(c[2].1));
        }
        self.draw(d, false, true);
    }

    fn polygons(&mut self, list: &[Vec<(f64, f64)>], close: bool) {
        let mut d = String::new();
        for p in list {
            let m: Vec<_> = p.iter().map(|p| self.dc.map(p.0, p.1)).collect();
            poly(&mut d, &m, close);
        }
        self.draw(d, close, true);
    }

    fn ellipse(&mut self, b: [f64; 4]) {
        let dc = self.dc.clone();
        let p = arc(b, (b[2], (b[1] + b[3]) / 2.0), (b[2], (b[1] + b[3]) / 2.0), true, 1, |x, y| dc.map(x, y));
        let mut d = String::new();
        poly(&mut d, &p, true);
        self.draw(d, true, true);
    }

    fn arcs(&mut self, b: [f64; 4], s: (f64, f64), e: (f64, f64), how: u8) {
        let dc = self.dc.clone();
        let p = arc(b, s, e, dc.left, how, |x, y| dc.map(x, y));
        let mut d = String::new();
        poly(&mut d, &p, how > 0);
        self.draw(d, how > 0, true);
    }

    fn round(&mut self, b: [f64; 4], w: f64, h: f64) {
        let dc = self.dc.clone();
        let mut d = String::new();
        poly(&mut d, &rounded(b, w / 2.0, h / 2.0, |x, y| dc.map(x, y)), true);
        self.draw(d, true, true);
    }

    fn rect(&mut self, b: [f64; 4]) {
        let mut d = String::new();
        poly(&mut d, &self.dc.corners(b), true);
        self.draw(d, true, true);
    }

    /// Fills a box with the brush, or with black or white.
    fn pat(&mut self, code: u32, x: f64, y: f64, w: f64, h: f64) {
        let fill = match code >> 16 & 0xff {
            0x00 => Some(([0; 3], 1.0)),
            0xff => Some(([255; 3], 1.0)),
            0xaa => None,
            _ => self.dc.brush,
        };
        let mix = if matches!(code >> 16 & 0xff, 0 | 0xff) { Mix::Over } else { rop(code) };
        let mut d = String::new();
        poly(&mut d, &self.dc.corners([x, y, x + w, y + h]), true);
        self.pic.under(self.dc.clip);
        self.pic.path(&d, fill, None, false, mix);
    }

    fn image(&mut self, b: [f64; 4], p: &Dib, mix: Mix) {
        self.pic.under(self.dc.clip);
        let (a, z) = (self.dc.map(b[0], b[1]), self.dc.map(b[0] + b[2], b[1] + b[3]));
        self.pic.image(a, z, p, mix);
    }

    fn clip_box(&mut self, b: [f64; 4], page: bool, within: bool) {
        let p = if page { vec![(b[0], b[1]), (b[2], b[1]), (b[2], b[3]), (b[0], b[3])] } else { self.dc.corners(b) };
        let v = self.pic.view;
        let edge = |f: fn(f64, f64) -> f64, k: fn(&(f64, f64)) -> f64, s: f64| p.iter().map(k).fold(s, f);
        let all = edge(f64::min, |p| p.0, f64::MAX) <= v[0] + 1.0 && edge(f64::min, |p| p.1, f64::MAX) <= v[1] + 1.0 && edge(f64::max, |p| p.0, f64::MIN) >= v[0] + v[2] - 1.0 && edge(f64::max, |p| p.1, f64::MIN) >= v[1] + v[3] - 1.0;
        let old = self.dc.clip.filter(|_| within);
        if all {
            // All of the page.
            self.dc.clip = old;
            return;
        }
        let mut d = String::new();
        poly(&mut d, &p, true);
        self.dc.clip = self.pic.clip(&d, false, old);
    }

    /// `at` in the drawing's units.
    fn text(&mut self, at: (f64, f64), s: &str, dx: &[f64]) {
        let dc = &self.dc;
        let at = if dc.align & 1 != 0 { dc.at } else { at };
        let size = dc.face.size * dc.tall();
        let mut p = dc.map(at.0, at.1);
        // Where the line of the letters is under the point, along their own upright.
        let down = match dc.align & 0x18 { 0x18 => 0.0, 8 => -0.21 * size, _ => 0.91 * size };
        // The page may turn the letters too.
        let (o, x) = (dc.map(0.0, 0.0), dc.map(1.0, 0.0));
        let lean = if dc.world[1].abs() > 1e-6 || dc.world[2].abs() > 1e-6 { -(x.1 - o.1).atan2(x.0 - o.0).to_degrees() } else { 0.0 };
        let turn = dc.face.turn + lean;
        let r = turn.to_radians();
        p = (p.0 + down * r.sin(), p.1 + down * r.cos());
        let side = match dc.align & 6 { 6 => 1, 2 => 2, _ => 0 };
        let wide = dc.wide();
        let dx: Vec<f64> = dx.iter().map(|d| d * wide).collect();
        let face = Face { size, turn, ..dc.face.clone() };
        let ink = dc.ink;
        let clip = dc.clip;
        if self.path.is_some() {
            return;
        }
        self.pic.under(clip);
        self.pic.text(p, s, &face, ink, &dx, side);
        if self.dc.align & 1 != 0 {
            self.dc.at.0 += dx.iter().sum::<f64>() / wide.max(1e-9);
        }
    }

    fn restore(&mut self, n: f64) {
        let k = if n < 0.0 { self.kept.len().checked_sub(-n as usize) } else { (n as usize).checked_sub(1) };
        if let Some(k) = k.filter(|k| *k < self.kept.len()) {
            self.dc = self.kept[k].clone();
            self.kept.truncate(k);
        }
    }
}

/// A place of the font Symbol as the letter it shows.
fn symbol(c: char) -> char {
    const LOW: &str = " !∀#∃%&∋()∗+,−./0123456789:;<=>?≅ΑΒΧΔΕΦΓΗΙϑΚΛΜΝΟΠΘΡΣΤΥςΩΞΨΖ[∴]⊥_‾αβχδεφγηιϕκλμνοπθρστυϖωξψζ{|}∼";
    const HIGH: &str = "€ϒ′≤⁄∞ƒ♣♦♥♠↔←↑→↓°±″≥×∝∂•÷≠≡≈…⏐⎯↵ℵℑℜ℘⊗⊕∅∩∪⊃⊇⊄⊂⊆∈∉∠∇®©™∏√⋅¬∧∨⇔⇐⇑⇒⇓◊〈®©™∑⎛⎜⎝⎡⎢⎣⎧⎨⎩⎪€〉∫⌠⎮⌡⎞⎟⎠⎤⎥⎦⎫⎬⎭";
    let k = c as u32 & 0xff;
    if (c as u32) > 0xff && !(0xf000..=0xf0ff).contains(&(c as u32)) {
        return c;
    }
    match k {
        0x20..=0x7e => LOW.chars().nth(k as usize - 0x20),
        0xa0..=0xfe => HIGH.chars().nth(k as usize - 0xa0),
        _ => None,
    }
    .unwrap_or(c)
}

/// Bytes of a western code page.
fn western(b: &[u8]) -> String {
    const C1: [u16; 32] = [0x20ac, 0x81, 0x201a, 0x192, 0x201e, 0x2026, 0x2020, 0x2021, 0x2c6, 0x2030, 0x160, 0x2039, 0x152, 0x8d, 0x17d, 0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014, 0x2dc, 0x2122, 0x161, 0x203a, 0x153, 0x9d, 0x17e, 0x178];
    b.iter().map(|c| if (0x80..0xa0).contains(c) { char::from_u32(u32::from(C1[usize::from(*c) - 0x80])).unwrap_or(' ') } else { *c as char }).collect()
}

/// The words of a font's record that EMF and WMF share.
fn face(height: f64, turn: f64, weight: f64, b: [u8; 4], name: String) -> Face {
    let symbolic = b[3] == 2 && (name.to_ascii_lowercase().contains("symbol") || name.is_empty());
    // A height above zero counts the room over and under the letters too.
    let size = if height < 0.0 { -height } else if height == 0.0 { 12.0 } else { height / 1.15 };
    Face { size, name: if symbolic { "Times New Roman".into() } else if name.is_empty() { "Arial".into() } else { name }, bold: weight >= 600.0, italic: b[0] != 0, underline: b[1] != 0, strike: b[2] != 0, turn: turn / 10.0, symbol: symbolic }
}

// ---------- WMF ----------

fn wmf(b: &[u8], head: bool) -> Option<Pic> {
    let mut at = 0;
    let mut given = None;
    if u32_at(b, 0) == Some(0x9ac6_cdd7) {
        let v = [i16_at(b, 6)?, i16_at(b, 8)?, i16_at(b, 10)?, i16_at(b, 12)?];
        let inch = f64::from(u16_at(b, 14)?.max(1));
        given = Some(([v[0].min(v[2]), v[1].min(v[3]), (v[2] - v[0]).abs(), (v[3] - v[1]).abs()], inch));
        at = 22;
    }
    let list = {
        let mut list = Vec::new();
        let mut i = at + usize::from(u16_at(b, at + 2)?) * 2;
        while let (Some(size), Some(what)) = (u32_at(b, i), u16_at(b, i + 4)) {
            let len = (size as usize).checked_mul(2)?;
            if len < 6 || what == 0 {
                break;
            }
            let end = i.checked_add(len)?;
            list.push((what, b.get(i + 6..end.min(b.len()))?));
            if end >= b.len() {
                break;
            }
            i = end;
        }
        list
    };
    // Without a head of its own the first window is the page.
    let first = |w: u16| list.iter().find(|r| r.0 == w).and_then(|r| Some((i16_at(r.1, 2)?, i16_at(r.1, 0)?)));
    let (org, ext) = (first(0x20b), first(0x20c).filter(|e| e.0 != 0.0 && e.1 != 0.0));
    let (view, inch) = match given {
        Some((v, i)) if v[2] > 0.0 && v[3] > 0.0 => (v, i),
        _ => {
            let e = ext?;
            let o = org.unwrap_or((0.0, 0.0));
            // As large as such a drawing is on a common page, whatever its units.
            ([o.0, o.1, e.0.abs(), e.1.abs()], e.0.abs().max(e.1.abs()) / 6.0)
        }
    };
    let pic = Pic::new([0.0, 0.0, view[2], view[3]], (view[2] / inch * 72.0, view[3] / inch * 72.0))?;
    if head {
        return Some(pic);
    }
    let e = ext.unwrap_or((view[2], view[3]));
    let o = org.unwrap_or((view[0], view[1]));
    let mut g = Gdi::new(pic, Dc::new([o.0, o.1, e.0, e.1], [0.0, 0.0, view[2], view[3]]));
    for (what, r) in list {
        if g.pic.full() {
            break;
        }
        let _ = wmf_one(&mut g, what, r);
    }
    Some(g.pic)
}

fn wmf_one(g: &mut Gdi, what: u16, r: &[u8]) -> Option<()> {
    let v = |i: usize| i16_at(r, i * 2);
    let points = |from: usize, n: usize| (0..n).map_while(|i| Some((i16_at(r, from + i * 4)?, i16_at(r, from + i * 4 + 2)?))).collect::<Vec<_>>();
    // Boxes are written bottom, right, top, left.
    let area = |i: usize| Some([v(i + 3)?, v(i + 2)?, v(i + 1)?, v(i)?]);
    let mut add = None;
    match what {
        0x20b => (g.dc.from[0], g.dc.from[1]) = (v(1)?, v(0)?),
        0x20c => {
            let (w, h) = (v(1)?, v(0)?);
            if w != 0.0 && h != 0.0 {
                (g.dc.from[2], g.dc.from[3]) = (w, h);
                // Up is down when the heights count that way; the page stays upright.
                (g.dc.to[2], g.dc.to[3]) = (g.pic.view[2], g.pic.view[3]);
            }
        }
        0x20f => (g.dc.from[0], g.dc.from[1]) = (g.dc.from[0] + v(1)?, g.dc.from[1] + v(0)?),
        0x106 => g.dc.even = v(0)? != 2.0,
        0x12e => g.dc.align = u32::from(u16_at(r, 0)?),
        0x201 => g.dc.ground = rgb(u32_at(r, 0)?),
        0x209 => g.dc.ink = rgb(u32_at(r, 0)?),
        0x213 => {
            let p = (v(1)?, v(0)?);
            g.line_to(&[p], false);
        }
        0x214 => g.dc.at = (v(1)?, v(0)?),
        0x324 | 0x325 => {
            let p = points(2, usize::from(u16_at(r, 0)?));
            g.polygons(&[p], what == 0x324);
        }
        0x538 => {
            let k = usize::from(u16_at(r, 0)?);
            let mut from = 2 + k * 2;
            let mut list = Vec::new();
            for i in 0..k {
                let n = usize::from(u16_at(r, 2 + i * 2)?);
                list.push(points(from, n));
                from += n * 4;
            }
            g.polygons(&list, true);
        }
        0x41b => g.rect(area(0)?),
        0x418 => g.ellipse(area(0)?),
        0x61c => {
            let b = area(2)?;
            g.round(b, v(1)?, v(0)?);
        }
        0x817 | 0x81a | 0x830 => {
            let b = area(4)?;
            g.arcs(b, (v(3)?, v(2)?), (v(1)?, v(0)?), match what { 0x817 => 0, 0x81a => 2, _ => 1 });
        }
        0x521 => {
            let n = usize::from(u16_at(r, 0)?);
            let s = western(r.get(2..2 + n)?);
            let i = 2 + n + n % 2;
            wmf_text(g, (i16_at(r, i + 2)?, i16_at(r, i)?), s, &[]);
        }
        0xa32 => {
            let (n, how) = (usize::from(u16_at(r, 4)?), u16_at(r, 6)?);
            let mut i = 8;
            if how & 6 != 0 {
                let b = [i16_at(r, 8)?, i16_at(r, 10)?, i16_at(r, 12)?, i16_at(r, 14)?];
                if how & 2 != 0 {
                    ground(g, b);
                }
                i = 16;
            }
            let s = western(r.get(i..i + n)?);
            i += n + n % 2;
            let dx: Vec<f64> = (0..n).map_while(|k| i16_at(r, i + k * 2)).collect();
            wmf_text(g, (v(1)?, v(0)?), s, &dx);
        }
        0x2fa => add = Some(Tool::Pen(pen_of(u32::from(u16_at(r, 0)?), v(1)?, rgb(u32_at(r, 6)?)))),
        0x2fc => add = Some(Tool::Brush(brush_of(u32::from(u16_at(r, 0)?), rgb(u32_at(r, 2)?)))),
        0x2fb => {
            let name = r.get(18..).unwrap_or_default();
            let name = western(name.split(|c| *c == 0).next().unwrap_or_default());
            add = Some(Tool::Font(face(v(0)?, v(2)?, v(4)?, r.get(10..14)?.try_into().ok()?, name)));
        }
        0x142 => add = Some(Tool::Brush(Some((Dib::read(r.get(4..)?, None).map_or([128; 3], |d| d.mean()), 1.0)))),
        0xf7 | 0x1f9 | 0x6ff => add = Some(Tool::Other),
        0x12d => {
            if let Some(Some(t)) = g.tools.get(usize::from(u16_at(r, 0)?)) {
                let t = t.clone();
                g.dc.pick(&t);
            }
        }
        0x1f0 => {
            if let Some(t) = g.tools.get_mut(usize::from(u16_at(r, 0)?)) {
                *t = None;
            }
        }
        0x1e => g.kept.push(g.dc.clone()),
        0x127 => g.restore(v(0)?),
        0x416 => {
            let b = area(0)?;
            g.clip_box(b, false, true);
        }
        0x12c => g.dc.clip = None,
        0x41f => {
            let (c, p) = (rgb(u32_at(r, 0)?), (v(3)?, v(2)?));
            dot(g, p, c);
        }
        0x61d => g.pat(u32_at(r, 0)?, v(5)?, v(4)?, v(3)?, v(2)?),
        0xf43 | 0xb41 | 0x940 => {
            let (sy, sx, h, w, y, x, sh, sw, from);
            match what {
                0x940 => (sy, sx, h, w, y, x, sh, sw, from) = (v(2)?, v(3)?, v(4)?, v(5)?, v(6)?, v(7)?, v(4)?, v(5)?, 16),
                0xb41 => (sh, sw, sy, sx, h, w, y, x, from) = (v(2)?, v(3)?, v(4)?, v(5)?, v(6)?, v(7)?, v(8)?, v(9)?, 20),
                _ => (sh, sw, sy, sx, h, w, y, x, from) = (v(3)?, v(4)?, v(5)?, v(6)?, v(7)?, v(8)?, v(9)?, v(10)?, 22),
            }
            let code = u32_at(r, 0)?;
            match r.get(from..).and_then(|b| Dib::read(b, None)) {
                Some(d) => {
                    let whole = sx == 0.0 && sy == 0.0 && sw.abs() as usize >= d.w && sh.abs() as usize >= d.h;
                    let cut = if whole { None } else { d.part(sx, if what == 0xf43 { d.h as f64 - sy - sh.abs() } else { sy }, sw, sh) };
                    g.image([x, y, w, h], cut.as_ref().unwrap_or(&d), rop(code));
                }
                None => g.pat(code, x, y, w, h),
            }
        }
        _ => {}
    }
    if let Some(t) = add {
        match g.tools.iter().position(Option::is_none) {
            Some(i) => g.tools[i] = Some(t),
            None if g.tools.len() < 65_536 => g.tools.push(Some(t)),
            None => {}
        }
    }
    Some(())
}

fn wmf_text(g: &mut Gdi, at: (f64, f64), s: String, dx: &[f64]) {
    let s = if g.dc.face.symbol { s.chars().map(symbol).collect() } else { s };
    g.text(at, &s, dx);
}

/// The box behind text, in the ground's color.
fn ground(g: &mut Gdi, b: [f64; 4]) {
    let mut d = String::new();
    poly(&mut d, &g.dc.corners(b), true);
    g.pic.under(g.dc.clip);
    g.pic.path(&d, Some((g.dc.ground, 1.0)), None, false, Mix::Over);
}

fn dot(g: &mut Gdi, p: (f64, f64), c: Rgb) {
    let mut d = String::new();
    poly(&mut d, &g.dc.corners([p.0, p.1, p.0 + 1.0, p.1 + 1.0]), true);
    g.pic.under(g.dc.clip);
    g.pic.path(&d, Some((c, 1.0)), None, false, Mix::Over);
}

// ---------- EMF ----------

fn emf(b: &[u8], head: bool) -> Option<Pic> {
    let v = |i: usize| i32_at(b, i);
    // The frame is in hundredths of a millimeter, the page in dots of the device.
    let (frame, dots, mm) = ([v(24)?, v(28)?, v(32)?, v(36)?], (v(72)?, v(76)?), (v(80)?, v(84)?));
    let k = |d: f64, m: f64| if d > 0.0 && m > 0.0 { d / m / 100.0 } else { 0.0378 };
    let k = (k(dots.0, mm.0), k(dots.1, mm.1));
    let (mut w, mut h) = ((frame[2] - frame[0]).abs(), (frame[3] - frame[1]).abs());
    let mut view = [frame[0].min(frame[2]) * k.0, frame[1].min(frame[3]) * k.1, w * k.0, h * k.1];
    if w == 0.0 || h == 0.0 {
        let b = [v(8)?, v(12)?, v(16)?, v(20)?];
        view = [b[0], b[1], (b[2] - b[0]).max(1.0), (b[3] - b[1]).max(1.0)];
        (w, h) = (view[2] / k.0, view[3] / k.1);
    }
    let pic = Pic::new(view, (w / 2540.0 * 72.0, h / 2540.0 * 72.0))?;
    if head {
        return Some(pic);
    }
    let mut g = Gdi::new(pic, Dc::new([0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 1.0, 1.0]));
    // How many units a millimeter has, for the modes that fix it.
    let fixed = (k.0 * 100.0, k.1 * 100.0);
    let mut i = 0;
    while let (Some(what), Some(size)) = (u32_at(b, i), u32_at(b, i + 4)) {
        let size = size as usize;
        if size < 8 || what == 14 || g.pic.full() {
            break;
        }
        let Some(r) = b.get(i..(i.checked_add(size)?).min(b.len())) else { break };
        let _ = emf_one(&mut g, what, r, fixed);
        i += size;
    }
    Some(g.pic)
}

fn emf_one(g: &mut Gdi, what: u32, r: &[u8], fixed: (f64, f64)) -> Option<()> {
    let v = |i: usize| i32_at(r, i);
    let area = |i: usize| Some([v(i)?, v(i + 4)?, v(i + 8)?, v(i + 12)?]);
    let short = (85..=91).contains(&what);
    let one = if short { 4 } else { 8 };
    let points = |from: usize, n: usize| -> Vec<(f64, f64)> { (0..n).map_while(|k| { let i = from + k * one; if short { Some((i16_at(r, i)?, i16_at(r, i + 2)?)) } else { Some((v(i)?, v(i + 4)?)) } }).collect() };
    let count = |i: usize| u32_at(r, i).map(|n| n as usize);
    match what {
        2 | 85 => {
            let p = points(28, count(24)?);
            g.curves(&p);
        }
        3 | 86 | 4 | 87 => {
            let p = points(28, count(24)?);
            g.polygons(&[p], matches!(what, 3 | 86));
        }
        5 | 88 | 6 | 89 => {
            let p = points(28, count(24)?);
            g.line_to(&p, matches!(what, 5 | 88));
        }
        7 | 90 | 8 | 91 => {
            let k = count(24)?;
            let mut from = 32 + k.checked_mul(4)?;
            let mut list = Vec::new();
            for i in 0..k {
                let n = count(32 + i * 4)?;
                list.push(points(from, n));
                from = from.checked_add(n.checked_mul(one)?)?;
            }
            g.polygons(&list, matches!(what, 8 | 91));
        }
        9 => (g.dc.from[2], g.dc.from[3]) = (v(8)?, v(12)?),
        10 => (g.dc.from[0], g.dc.from[1]) = (v(8)?, v(12)?),
        11 => (g.dc.to[2], g.dc.to[3]) = (v(8)?, v(12)?),
        12 => (g.dc.to[0], g.dc.to[1]) = (v(8)?, v(12)?),
        31 | 32 => {
            let k = [v(8)? / v(12)?.max(1.0), v(16)? / v(20)?.max(1.0)];
            let e = if what == 31 { &mut g.dc.to } else { &mut g.dc.from };
            (e[2], e[3]) = (e[2] * k[0], e[3] * k[1]);
        }
        17 => {
            // Tenths and hundredths of a millimeter, of an inch, points; up is up in all.
            let unit = match u32_at(r, 8)? { 2 => 0.1, 3 => 0.01, 4 => 0.254, 5 => 0.0254, 6 => 25.4 / 1440.0, 1 => 0.0, _ => return Some(()) };
            if unit == 0.0 {
                (g.dc.from[2], g.dc.from[3], g.dc.to[2], g.dc.to[3]) = (1.0, 1.0, 1.0, 1.0);
            } else {
                (g.dc.from[2], g.dc.from[3], g.dc.to[2], g.dc.to[3]) = (1.0, 1.0, unit * fixed.0, -unit * fixed.1);
            }
        }
        15 => dot(g, (v(8)?, v(12)?), rgb(u32_at(r, 16)?)),
        19 => g.dc.even = u32_at(r, 8)? != 2,
        22 => g.dc.align = u32_at(r, 8)?,
        24 => g.dc.ink = rgb(u32_at(r, 8)?),
        25 => g.dc.ground = rgb(u32_at(r, 8)?),
        27 => {
            g.dc.at = (v(8)?, v(12)?);
            if g.path.is_some() {
                let p = g.dc.map(g.dc.at.0, g.dc.at.1);
                g.draw(format!("M{} {}", n(p.0), n(p.1)), false, false);
            }
        }
        30 => {
            let b = area(8)?;
            g.clip_box(b, false, true);
        }
        33 => g.kept.push(g.dc.clone()),
        34 => g.restore(v(8)?),
        35 | 36 => {
            let mut m = [0.0; 6];
            for (i, m) in m.iter_mut().enumerate() {
                *m = f32_at(r, 8 + i * 4)?;
            }
            let w = g.dc.world;
            let by = |a: [f64; 6], b: [f64; 6]| [a[0] * b[0] + a[1] * b[2], a[0] * b[1] + a[1] * b[3], a[2] * b[0] + a[3] * b[2], a[2] * b[1] + a[3] * b[3], a[4] * b[0] + a[5] * b[2] + b[4], a[4] * b[1] + a[5] * b[3] + b[5]];
            g.dc.world = match if what == 35 { 4 } else { u32_at(r, 32)? } { 1 => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 2 => by(m, w), 3 => by(w, m), _ => m };
        }
        37 => {
            let id = u32_at(r, 8)?;
            let t = if id & 0x8000_0000 != 0 {
                match id & 0xff {
                    0 => Tool::Brush(Some(([255; 3], 1.0))),
                    1 => Tool::Brush(Some(([192; 3], 1.0))),
                    2 => Tool::Brush(Some(([128; 3], 1.0))),
                    3 => Tool::Brush(Some(([64; 3], 1.0))),
                    4 => Tool::Brush(Some(([0; 3], 1.0))),
                    5 => Tool::Brush(None),
                    6 => Tool::Pen(Some(Pen { color: [255; 3], ..SOLID })),
                    7 => Tool::Pen(Some(SOLID)),
                    8 => Tool::Pen(None),
                    10..=17 => Tool::Font(Face::default()),
                    _ => return None,
                }
            } else {
                g.tools.get(id as usize)?.clone()?
            };
            g.dc.pick(&t);
        }
        40 => {
            if let Some(t) = g.tools.get_mut(u32_at(r, 8)? as usize) {
                *t = None;
            }
        }
        38 | 39 | 82 | 93 | 94 | 95 => {
            let id = u32_at(r, 8)? as usize;
            let t = match what {
                38 => Tool::Pen(pen_of(u32_at(r, 12)?, v(16)?, rgb(u32_at(r, 24)?))),
                39 => Tool::Brush(brush_of(u32_at(r, 12)?, rgb(u32_at(r, 16)?))),
                95 => Tool::Pen(pen_of(u32_at(r, 28)?, v(32)?, rgb(u32_at(r, 40)?))),
                82 => {
                    let name: Vec<u16> = (0..32).map_while(|k| u16_at(r, 40 + k * 2)).take_while(|c| *c != 0).collect();
                    Tool::Font(face(v(12)?, v(20)?, v(28)?, r.get(32..36)?.try_into().ok()?, String::from_utf16_lossy(&name)))
                }
                _ => {
                    let (at, len) = (count(24)?, count(28)?);
                    let bits = r.get(at..at.checked_add(len)?);
                    Tool::Brush(Some((r.get(count(16)?..).and_then(|b| Dib::read(b, bits)).map_or([128; 3], |d| d.mean()), 1.0)))
                }
            };
            if id < 65_536 {
                if g.tools.len() <= id {
                    g.tools.resize(id + 1, None);
                }
                g.tools[id] = Some(t);
            }
        }
        42 => g.ellipse(area(8)?),
        43 => g.rect(area(8)?),
        44 => {
            let b = area(8)?;
            g.round(b, v(24)?, v(28)?);
        }
        45 | 46 | 47 | 55 => {
            let b = area(8)?;
            g.arcs(b, (v(24)?, v(28)?), (v(32)?, v(36)?), match what { 46 => 1, 47 => 2, _ => 0 });
        }
        57 => g.dc.left = u32_at(r, 8)? != 2,
        54 => {
            let p = (v(8)?, v(12)?);
            g.line_to(&[p], false);
        }
        59 => g.path = Some(String::new()),
        60 => g.made = g.path.take()?,
        61 => {
            if let Some(p) = g.path.as_mut().filter(|p| !p.is_empty()) {
                p.push('Z');
            }
        }
        62..=64 => {
            let d = std::mem::take(&mut g.made);
            g.draw(d, what != 64, what != 62);
        }
        67 => {
            let (d, old) = (std::mem::take(&mut g.made), g.dc.clip.filter(|_| u32_at(r, 8) == Some(1)));
            g.dc.clip = g.pic.clip(&d, g.dc.even, old);
        }
        68 => g.path = None,
        75 => {
            let (len, mode) = (count(8)?, u32_at(r, 12)?);
            if len == 0 {
                g.dc.clip = None;
                return Some(());
            }
            let k = count(24)?;
            let mut d = String::new();
            for i in 0..k.min(4096) {
                let Some(b) = area(48 + i * 16) else { break };
                poly(&mut d, &[(b[0], b[1]), (b[2], b[1]), (b[2], b[3]), (b[0], b[3])], true);
            }
            let old = g.dc.clip.filter(|_| mode == 1);
            if k == 1 {
                let b = area(48)?;
                g.clip_box(b, true, mode == 1);
            } else {
                g.dc.clip = g.pic.clip(&d, false, old);
            }
        }
        76 | 77 | 114 => {
            let (x, y, w, h, code) = (v(24)?, v(28)?, v(32)?, v(36)?, u32_at(r, 40)?);
            let (head, len, bits, much) = (count(84)?, count(88)?, count(92)?, count(96)?);
            if len == 0 {
                g.pat(code, x, y, w, h);
                return Some(());
            }
            let d = Dib::read(r.get(head..head.checked_add(len)?)?, Some(r.get(bits..bits.checked_add(much)?)?))?;
            let (sx, sy) = (v(44)?, v(48)?);
            let (sw, sh) = if what == 76 { (w, h) } else { (v(100)?, v(104)?) };
            let whole = sx == 0.0 && sy == 0.0 && sw.abs() as usize >= d.w && sh.abs() as usize >= d.h;
            let cut = if whole { None } else { d.part(sx, sy, sw, sh) };
            g.image([x, y, w, h], cut.as_ref().unwrap_or(&d), if what == 114 { Mix::Over } else { rop(code) });
        }
        80 | 81 => {
            let (x, y, sx, sy, sw, sh) = (v(24)?, v(28)?, v(32)?, v(36)?, v(40)?, v(44)?);
            let (head, len, bits, much) = (count(48)?, count(52)?, count(56)?, count(60)?);
            let (code, w, h) = if what == 81 { (u32_at(r, 68)?, v(72)?, v(76)?) } else { (0xcc_0020, sw, sh) };
            let d = Dib::read(r.get(head..head.checked_add(len)?)?, Some(r.get(bits..bits.checked_add(much)?)?))?;
            let whole = sx == 0.0 && sy == 0.0 && sw.abs() as usize >= d.w && sh.abs() as usize >= d.h;
            let cut = if whole { None } else { d.part(sx, d.h as f64 - sy - sh.abs(), sw, sh) };
            g.image([x, y, w, h], cut.as_ref().unwrap_or(&d), rop(code));
        }
        83 | 84 => {
            let (n, at, how) = (count(44)?, count(48)?, u32_at(r, 52)?);
            if how & 2 != 0 {
                let b = area(56)?;
                ground(g, b);
            }
            let s = if what == 84 {
                String::from_utf16_lossy(&(0..n).map_while(|i| u16_at(r, at + i * 2)).collect::<Vec<_>>())
            } else {
                western(r.get(at..at.checked_add(n)?)?)
            };
            // Places in the font instead of letters cannot be read.
            if how & 0x10 != 0 {
                return None;
            }
            let from = count(72)?;
            let step = if how & 0x2000 != 0 { 8 } else { 4 };
            let dx: Vec<f64> = if from > 0 { (0..n).map_while(|i| v(from + i * step)).collect() } else { Vec::new() };
            let s: String = if g.dc.face.symbol { s.chars().map(symbol).collect() } else { s };
            g.text((v(36)?, v(40)?), &s, &dx);
        }
        118 => {
            let (k, m, mode) = (count(24)?, count(28)?, u32_at(r, 32)?);
            let corner = |i: usize| { let a = 36 + i * 16; Some(((v(a)?, v(a + 4)?), [u16_at(r, a + 8)?, u16_at(r, a + 10)?, u16_at(r, a + 12)?].map(|c| (c >> 8) as u8))) };
            let from = 36 + k.checked_mul(16)?;
            for i in 0..m.min(4096) {
                if mode == 2 {
                    let t = [0, 4, 8].map(|o| count(from + i * 12 + o).and_then(corner));
                    if let [Some(a), Some(b), Some(c)] = t {
                        let p: Vec<_> = [a, b, c].iter().map(|q| g.dc.map(q.0 .0, q.0 .1)).collect();
                        let mean = [0, 1, 2].map(|j| ((u32::from(a.1[j]) + u32::from(b.1[j]) + u32::from(c.1[j])) / 3) as u8);
                        let mut d = String::new();
                        poly(&mut d, &p, true);
                        g.pic.under(g.dc.clip);
                        g.pic.path(&d, Some((mean, 1.0)), None, false, Mix::Over);
                    }
                    continue;
                }
                let (Some(a), Some(b)) = (count(from + i * 8).and_then(corner), count(from + i * 8 + 4).and_then(corner)) else { break };
                for s in 0..32 {
                    let (t0, t1) = (f64::from(s) / 32.0, f64::from(s + 1) / 32.0);
                    let c = [0, 1, 2].map(|j| (f64::from(a.1[j]) + (f64::from(b.1[j]) - f64::from(a.1[j])) * (t0 + t1) / 2.0) as u8);
                    let on = |p: f64, q: f64, t: f64| p + (q - p) * t;
                    let q = if mode == 0 { [on(a.0 .0, b.0 .0, t0), a.0 .1, on(a.0 .0, b.0 .0, t1), b.0 .1] } else { [a.0 .0, on(a.0 .1, b.0 .1, t0), b.0 .0, on(a.0 .1, b.0 .1, t1)] };
                    let mut d = String::new();
                    poly(&mut d, &g.dc.corners(q), true);
                    g.pic.under(g.dc.clip);
                    g.pic.path(&d, Some((c, 1.0)), None, false, Mix::Over);
                }
            }
        }
        _ => {}
    }
    Some(())
}

// ---------- SVM ----------

struct In<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> In<'a> {
    fn u8(&mut self) -> Option<u8> {
        self.i += 1;
        self.b.get(self.i - 1).copied()
    }
    fn u16(&mut self) -> Option<u16> {
        self.i += 2;
        u16_at(self.b, self.i - 2)
    }
    fn u32(&mut self) -> Option<u32> {
        self.i += 4;
        u32_at(self.b, self.i - 4)
    }
    fn i32(&mut self) -> Option<f64> {
        self.u32().map(|v| f64::from(v as i32))
    }
    fn point(&mut self) -> Option<(f64, f64)> {
        Some((self.i32()?, self.i32()?))
    }
    fn area(&mut self) -> Option<[f64; 4]> {
        Some([self.i32()?, self.i32()?, self.i32()?, self.i32()?])
    }
    /// A part with its version and length: the version, and where it ends.
    fn part(&mut self) -> Option<(u16, usize)> {
        let (v, n) = (self.u16()?, self.u32()? as usize);
        let end = self.i.checked_add(n)?;
        (end <= self.b.len()).then_some((v, end))
    }
    fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = usize::from(self.u16()?);
        self.i += n;
        self.b.get(self.i - n..self.i)
    }
    fn wide(&mut self) -> Option<String> {
        let n = usize::from(self.u16()?);
        let v: Vec<u16> = (0..n).map_while(|_| self.u16()).collect();
        Some(String::from_utf16_lossy(&v))
    }
    fn points(&mut self) -> Option<Vec<(f64, f64)>> {
        let n = usize::from(self.u16()?);
        let v: Vec<_> = (0..n).map_while(|_| self.point()).collect();
        (v.len() == n).then_some(v)
    }
    fn color(&mut self) -> Option<Rgb> {
        let c = self.u16()?;
        if c & 0x8000 == 0 {
            // One of the names of old times.
            const OLD: [Rgb; 16] = [[0, 0, 0], [0, 0, 128], [0, 128, 0], [0, 128, 128], [128, 0, 0], [128, 0, 128], [128, 128, 0], [128, 128, 128], [192, 192, 192], [0, 0, 255], [0, 255, 0], [0, 255, 255], [255, 0, 0], [255, 0, 255], [255, 255, 0], [255, 255, 255]];
            return Some(OLD.get(usize::from(c)).copied().unwrap_or_default());
        }
        Some([(self.u16()? >> 8) as u8, (self.u16()? >> 8) as u8, (self.u16()? >> 8) as u8])
    }
    fn dib(&mut self) -> Option<Dib> {
        let start = self.i;
        if self.b.get(start..start + 2)? != b"BM" {
            return None;
        }
        let bits = u32_at(self.b, start + 10)? as usize;
        let head = self.b.get(start + 14..)?;
        let (size, w, h, depth, how, much) = (u32_at(head, 0)? as usize, i32_at(head, 4)?.abs() as usize, i32_at(head, 8)?.abs() as usize, usize::from(u16_at(head, 14)?), u32_at(head, 16)?, u32_at(head, 20)? as usize);
        let from = start.checked_add(bits)?;
        // LibreOffice's own packing: 'S' 'D' 0 1.
        if how == 0x0100_4453 {
            let used = u32_at(head, 32)? as usize;
            let colors = if depth <= 8 { if used == 0 || used > 256 { 1 << depth } else { used } } else { 0 };
            let table = colors * 4;
            let p = 14 + size + start;
            let (coded, plain, real) = (u32_at(self.b, p)? as usize, u32_at(self.b, p + 4)? as usize, u32_at(self.b, p + 8)?);
            if plain > 256 << 20 {
                return None;
            }
            let mut v = Vec::new();
            flate2::read::ZlibDecoder::new(self.b.get(p + 12..p.checked_add(12 + coded)?)?).take(plain as u64).read_to_end(&mut v).ok()?;
            self.i = p + 12 + coded;
            let mut b = head.get(..size)?.to_vec();
            b[16..20].copy_from_slice(&real.to_le_bytes());
            b.extend_from_slice(v.get(..table)?);
            return Dib::read(&b, Some(v.get(table..)?));
        }
        let len = if how == 0 { (w * depth).div_ceil(32) * 4 * h } else { much };
        self.i = from.checked_add(len)?;
        Dib::read(head.get(..bits.checked_sub(14)?)?, Some(self.b.get(from..self.i)?))
    }
    /// A picture with what it lets through.
    fn dib_ex(&mut self) -> Option<Dib> {
        let mut d = self.dib()?;
        let (a, b) = (u32_at(self.b, self.i), u32_at(self.b, self.i + 4));
        if a != Some(0x2509_1962) || b != Some(0xacb2_0201) {
            return Some(d);
        }
        self.i += 8;
        match self.u8()? {
            1 => {
                let c = self.color()?;
                d.px.chunks_exact_mut(4).filter(|p| p[..3] == c).for_each(|p| p[3] = 0);
            }
            2 => {
                let m = self.dib()?;
                for y in 0..d.h {
                    for x in 0..d.w {
                        let at = (y * m.h / d.h * m.w + x * m.w / d.w) * 4;
                        d.px[(y * d.w + x) * 4 + 3] = 255 - m.px[at];
                    }
                }
            }
            _ => {}
        }
        Some(d)
    }
}

#[derive(Clone)]
struct Vcl {
    line: Option<Rgb>,
    fill: Option<Rgb>,
    ink: Rgb,
    face: Face,
    align: u16,
    /// The origin and the scale of its units, to hundredths of a millimeter.
    org: (f64, f64),
    k: (f64, f64),
    clip: Option<usize>,
    xor: bool,
}

impl Vcl {
    fn map(&self, p: (f64, f64)) -> (f64, f64) {
        ((p.0 + self.org.0) * self.k.0, (p.1 + self.org.1) * self.k.1)
    }
    fn all(&self, p: &[(f64, f64)]) -> Vec<(f64, f64)> {
        p.iter().map(|p| self.map(*p)).collect()
    }
    fn mode(&mut self, m: &mut In) -> Option<()> {
        let (_, end) = m.part()?;
        // Relative to the units before (12), else a unit of its own.
        let unit = match m.u16()? { 0 => 1.0, 1 => 10.0, 2 => 100.0, 3 => 1000.0, 4 => 2.54, 5 => 25.4, 6 => 254.0, 7 => 2540.0, 8 => 2540.0 / 72.0, 9 => 2540.0 / 1440.0, 10 => 2540.0 / 96.0, 13 => 0.0, _ => 2540.0 / 96.0 };
        let o = m.point()?;
        let mut part = || { let (a, b) = (m.i32()?, m.i32()?); Some(if b != 0.0 && a != 0.0 { a / b } else { 1.0 }) };
        let s = (part()?, part()?);
        if unit == 0.0 {
            self.org = (self.org.0 / s.0 + o.0, self.org.1 / s.1 + o.1);
            self.k = (self.k.0 * s.0, self.k.1 * s.1);
        } else {
            (self.org, self.k) = (o, (unit * s.0, unit * s.1));
        }
        m.i = end;
        Some(())
    }
}

fn svm(b: &[u8], head: bool) -> Option<Pic> {
    let mut m = In { b, i: 0 };
    let mut v = Vcl { line: Some([0; 3]), fill: Some([255; 3]), ink: [0; 3], face: Face::default(), align: 0, org: (0.0, 0.0), k: (1.0, 1.0), clip: None, xor: false };
    let (size, count) = svm_head(&mut m, &mut v)?;
    let (w, h) = ((size.0 * v.k.0).abs(), (size.1 * v.k.1).abs());
    let mut pic = Pic::new([0.0, 0.0, w, h], (w / 2540.0 * 72.0, h / 2540.0 * 72.0))?;
    if !head {
        svm_all(&mut m, &mut v, &mut pic, count, 0);
    }
    Some(pic)
}

fn svm_head(m: &mut In, v: &mut Vcl) -> Option<((f64, f64), u32)> {
    if m.b.get(m.i..m.i + 6)? != b"VCLMTF" {
        return None;
    }
    m.i += 6;
    m.part()?;
    m.u32()?;
    v.mode(m)?;
    Some((m.point()?, m.u32()?))
}

fn svm_all(m: &mut In, v: &mut Vcl, pic: &mut Pic, count: u32, deep: u32) -> Option<()> {
    let mut kept = Vec::new();
    for _ in 0..count {
        let what = m.u16()?;
        if what == 0 {
            continue;
        }
        let (version, end) = m.part()?;
        if pic.full() {
            return None;
        }
        let _ = svm_one(m, v, pic, &mut kept, what, version, deep);
        m.i = end;
    }
    Some(())
}

/// A line's own style: None for no line.
fn svm_line(m: &mut In, v: &Vcl) -> Option<Option<Pen>> {
    let (version, end) = m.part()?;
    let (style, width) = (m.u16()?, m.i32()?);
    let mut pen = Pen { color: v.line.unwrap_or_default(), width: width * v.k.0.abs(), dash: if style == 2 { &[3.0, 2.0] } else { &[] }, cap: "butt", join: "round" };
    if version >= 4 {
        // Past the dashes and the kind of corners.
        m.i += 18;
        pen.cap = match m.u16() { Some(1) => "round", Some(2) => "square", _ => "butt" };
    }
    m.i = end;
    Some((style != 0 && v.line.is_some()).then_some(pen))
}

/// A line of points with handles among them (flag 2).
fn svm_curve(d: &mut String, p: &[(f64, f64)], flags: &[u8], close: bool) {
    let mut i = 0;
    while i < p.len() {
        if i > 0 && flags.get(i) == Some(&2) && i + 1 < p.len() {
            let e = p.get(i + 2).or(p.first()).copied().unwrap_or(p[i]);
            let _ = write!(d, "C{} {} {} {} {} {}", n(p[i].0), n(p[i].1), n(p[i + 1].0), n(p[i + 1].1), n(e.0), n(e.1));
            i += 3;
            continue;
        }
        let _ = write!(d, "{}{} {}", if i == 0 { "M" } else { "L" }, n(p[i].0), n(p[i].1));
        i += 1;
    }
    if close {
        d.push('Z');
    }
}

/// Polygons, with those that have curves in a second list of the later versions.
fn svm_polygons(m: &mut In, v: &Vcl, more: bool) -> Option<String> {
    let k = usize::from(m.u16()?);
    let mut list = Vec::new();
    for _ in 0..k {
        list.push((m.points()?, Vec::new()));
    }
    if more {
        for _ in 0..m.u16()? {
            let at = usize::from(m.u16()?);
            let (_, end) = m.part()?;
            let p = m.points()?;
            let flags = if m.u8()? != 0 { m.b.get(m.i..m.i + p.len())?.to_vec() } else { Vec::new() };
            m.i = end;
            *list.get_mut(at)? = (p, flags);
        }
    }
    let mut d = String::new();
    for (p, f) in list.iter().filter(|p| !p.0.is_empty()) {
        svm_curve(&mut d, &v.all(p), f, true);
    }
    Some(d)
}

/// A gradient in the box around `d`, cut by it.
fn svm_gradient(m: &mut In, v: &Vcl, pic: &mut Pic, d: &str) -> Option<()> {
    let (_, end) = m.part()?;
    let style = m.u16()?;
    let (a, b) = (m.color()?, m.color()?);
    let (angle, border) = (f64::from(m.u16()?) / 10.0, f64::from(m.u16()?) / 100.0);
    let (ox, oy) = (f64::from(m.u16()?), f64::from(m.u16()?));
    let (ia, ib) = (f64::from(m.u16()?) / 100.0, f64::from(m.u16()?) / 100.0);
    m.i = end;
    let dim = |c: Rgb, k: f64| c.map(|v| (f64::from(v) * k).min(255.0) as u8);
    let (a, b) = (hex(dim(a, ia)), hex(dim(b, ib)));
    pic.under(v.clip);
    pic.clips += 1;
    let id = pic.clips;
    let _ = match style {
        0 | 1 => {
            // From the top down, then turned against the clock.
            let r = angle.to_radians();
            let (dx, dy) = (r.sin() / 2.0, r.cos() / 2.0);
            let stops = if style == 1 { format!("<stop offset=\"0\" stop-color=\"{a}\"/><stop offset=\".5\" stop-color=\"{b}\"/><stop offset=\"1\" stop-color=\"{a}\"/>") } else { format!("<stop offset=\"{}\" stop-color=\"{a}\"/><stop offset=\"1\" stop-color=\"{b}\"/>", n(border)) };
            write!(pic.out, "<linearGradient id=\"c{id}\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">{stops}</linearGradient>", n(0.5 - dx), n(0.5 - dy), n(0.5 + dx), n(0.5 + dy))
        }
        _ => write!(pic.out, "<radialGradient id=\"c{id}\" cx=\"{}\" cy=\"{}\" r=\".71\"><stop offset=\"0\" stop-color=\"{b}\"/><stop offset=\"{}\" stop-color=\"{a}\"/></radialGradient>", n(ox / 100.0), n(oy / 100.0), n(1.0 - border)),
    };
    let _ = write!(pic.out, "<path d=\"{d}\" fill=\"url(#c{id})\" fill-rule=\"evenodd\"/>");
    Some(())
}

fn svm_region(m: &mut In, v: &Vcl) -> Option<Option<String>> {
    let (version, end) = m.part()?;
    m.u16()?;
    let kind = m.u16()?;
    let mut d = String::new();
    if kind >= 2 {
        let mut y = (0.0, 0.0);
        while m.i < end {
            match m.u16()? {
                0 => y = (m.i32()?, m.i32()? + 1.0),
                1 => {
                    let (l, r) = (m.i32()?, m.i32()? + 1.0);
                    poly(&mut d, &v.all(&[(l, y.0), (r, y.0), (r, y.1), (l, y.1)]), true);
                }
                _ => break,
            }
        }
        if version >= 2 && m.u8()? != 0 {
            m.part()?;
            if let Some(p) = svm_polygons(m, v, false) {
                d = p;
            }
        }
    }
    m.i = end;
    // No region at all shows everything.
    Some((kind != 0).then_some(d))
}

#[allow(clippy::too_many_lines)]
fn svm_one(m: &mut In, v: &mut Vcl, pic: &mut Pic, kept: &mut Vec<Vcl>, what: u16, version: u16, deep: u32) -> Option<()> {
    let fill = v.fill.map(|c| (c, 1.0));
    let thin = v.line.map(|color| Pen { color, ..SOLID });
    let mix = if v.xor { Mix::Xor } else { Mix::Over };
    let paint = |pic: &mut Pic, d: &str, fill: Option<(Rgb, f64)>, pen: Option<&Pen>| {
        pic.under(v.clip);
        pic.path(d, fill, pen, true, mix);
    };
    let square = |v: &Vcl, b: [f64; 4]| {
        let mut d = String::new();
        poly(&mut d, &v.all(&[(b[0], b[1]), (b[2], b[1]), (b[2], b[3]), (b[0], b[3])]), true);
        d
    };
    match what {
        102 => {
            let p = [m.point()?, m.point()?];
            let pen = if version >= 2 { svm_line(m, v)? } else { thin };
            let mut d = String::new();
            poly(&mut d, &v.all(&p), false);
            paint(pic, &d, None, pen.as_ref());
        }
        103 => paint(pic, &square(v, m.area()?), fill, thin.as_ref()),
        104 => {
            let (b, x, y) = (m.area()?, m.i32()?, m.i32()?);
            let mut d = String::new();
            poly(&mut d, &rounded(b, x, y, |x, y| v.map((x, y))), true);
            paint(pic, &d, fill, thin.as_ref());
        }
        105..=108 => {
            let b = m.area()?;
            let (s, e) = if what == 105 { ((b[2], (b[1] + b[3]) / 2.0), (b[2], (b[1] + b[3]) / 2.0)) } else { (m.point()?, m.point()?) };
            let how = match what { 106 => 0, 107 => 2, _ => 1 };
            let mut d = String::new();
            poly(&mut d, &arc(b, s, e, true, how, |x, y| v.map((x, y))), how > 0);
            paint(pic, &d, fill.filter(|_| how > 0), thin.as_ref());
        }
        109 | 110 => {
            let mut p = m.points()?;
            let mut pen = thin;
            if what == 109 && version >= 2 {
                pen = svm_line(m, v)?;
            }
            let mut flags = Vec::new();
            if version >= if what == 109 { 3 } else { 2 } && m.u8()? != 0 {
                let (_, _) = m.part()?;
                p = m.points()?;
                if m.u8()? != 0 {
                    flags = m.b.get(m.i..m.i + p.len())?.to_vec();
                }
            }
            let mut d = String::new();
            svm_curve(&mut d, &v.all(&p), &flags, what == 110);
            paint(pic, &d, fill.filter(|_| what == 110), pen.as_ref());
        }
        111 => {
            let d = svm_polygons(m, v, version >= 2)?;
            paint(pic, &d, fill, thin.as_ref());
        }
        112..=114 => {
            let at = m.point()?;
            let mut s = western(m.bytes()?);
            let width = if what == 114 { m.u32()? } else { 0 };
            let (i, len) = (usize::from(m.u16()?), usize::from(m.u16()?));
            let mut dx = Vec::new();
            if what == 113 {
                let k = m.u32()? as usize;
                let (mut last, list): (f64, Vec<f64>) = (0.0, (0..k).map_while(|_| m.i32()).collect());
                for x in list {
                    dx.push((x - last) * v.k.0.abs());
                    last = x;
                }
            }
            if version >= 2 {
                if let Some(w) = m.wide() {
                    s = w;
                }
            }
            let s: String = s.chars().skip(i).take(len).collect();
            let count = s.chars().count();
            if width > 0 && count > 0 {
                dx = vec![f64::from(width) * v.k.0.abs() / count as f64; count];
            }
            dx.resize(if dx.is_empty() { 0 } else { count }, 0.0);
            let size = v.face.size * v.k.1.abs();
            let r = v.face.turn.to_radians();
            let down = match v.align { 0 => 0.9 * size, 2 => -0.21 * size, _ => 0.0 };
            let p = v.map(at);
            let s: String = if v.face.symbol { s.chars().map(symbol).collect() } else { s };
            pic.under(v.clip);
            pic.text((p.0 + down * r.sin(), p.1 + down * r.cos()), &s, &Face { size, ..v.face.clone() }, v.ink, &dx, 0);
        }
        115 => {
            let (b, s) = (m.area()?, western(m.bytes()?));
            let style = m.u16()?;
            let s = if version >= 2 { m.wide().unwrap_or(s) } else { s };
            let size = v.face.size * v.k.1.abs();
            let (p, q) = (v.map((b[0], b[1])), v.map((b[2], b[3])));
            let (x, side) = if style & 4 != 0 { ((p.0 + q.0) / 2.0, 1) } else if style & 8 != 0 { (q.0, 2) } else { (p.0, 0) };
            pic.under(v.clip);
            pic.text((x, p.1 + 0.9 * size), &s, &Face { size, ..v.face.clone() }, v.ink, &[], side);
        }
        116..=121 => {
            let d = if what >= 119 { m.dib_ex()? } else { m.dib()? };
            let at = m.point()?;
            let size = if matches!(what, 116 | 119) { (d.w as f64 * 2540.0 / 96.0 / v.k.0, d.h as f64 * 2540.0 / 96.0 / v.k.1) } else { m.point()? };
            let cut = if matches!(what, 118 | 121) { let (p, s) = (m.point()?, m.point()?); d.part(p.0, p.1, s.0, s.1) } else { None };
            pic.under(v.clip);
            pic.image(v.map(at), v.map((at.0 + size.0, at.1 + size.1)), cut.as_ref().unwrap_or(&d), mix);
        }
        125 => {
            let b = m.area()?;
            let d = square(v, b);
            svm_gradient(m, v, pic, &d)?;
        }
        148 => {
            let d = svm_polygons(m, v, false)?;
            svm_gradient(m, v, pic, &d)?;
        }
        126 => {
            let d = svm_polygons(m, v, false)?;
            paint(pic, &d, Some(([128; 3], 0.35)), None);
        }
        128 => {
            let r = svm_region(m, v)?;
            v.clip = if m.u8()? != 0 { r.and_then(|d| pic.clip(&d, true, None)) } else { None };
        }
        129 => {
            let b = m.area()?;
            let d = square(v, [b[0], b[1], b[2] + 1.0, b[3] + 1.0]);
            v.clip = pic.clip(&d, false, v.clip);
        }
        130 => {
            if let Some(d) = svm_region(m, v)? {
                v.clip = pic.clip(&d, true, v.clip);
            }
        }
        132..=134 => {
            let c = m.u32()?;
            let c = [(c >> 16) as u8, (c >> 8) as u8, c as u8];
            if what == 134 {
                v.ink = c;
                return Some(());
            }
            let c = Some(c).filter(|_| m.u8() != Some(0));
            if what == 132 { v.line = c } else { v.fill = c }
        }
        136 => v.align = m.u16()?,
        137 => v.mode(m)?,
        138 => {
            let (_, _) = m.part()?;
            let name = western(m.bytes()?);
            m.bytes()?;
            let size = m.point()?;
            let (set, _family, _pitch) = (m.u16()?, m.u16()?, m.u16()?);
            let (weight, under, strike, italic) = (m.u16()?, m.u16()?, m.u16()?, m.u16()?);
            m.u16()?;
            m.u16()?;
            let turn = f64::from(m.u16()? as i16) / 10.0;
            let name = name.split(';').next().unwrap_or_default().to_string();
            let low = name.to_ascii_lowercase();
            let signs = set == 10 && low == "symbol";
            v.face = Face { size: size.1.abs(), name: if signs { "Times New Roman".into() } else { name }, bold: weight >= 7, italic: italic == 1 || italic == 2, underline: under != 0 && under != 0xffff, strike: strike != 0 && strike != 0xffff, turn, symbol: signs };
        }
        139 => kept.push(v.clone()),
        140 => {
            if let Some(k) = kept.pop() {
                *v = k;
            }
        }
        141 => v.xor = matches!(m.u16()?, 1 | 4),
        142 => {
            let d = svm_polygons(m, v, false)?;
            let part = f64::from(m.u16()?.min(100)) / 100.0;
            paint(pic, &d, fill.map(|f| (f.0, 1.0 - part)), thin.as_ref());
        }
        147 if deep < 4 => {
            // A drawing of its own, stretched over a box.
            let mut own = Vcl { clip: v.clip, ..v.clone() };
            let (size, count) = svm_head(m, &mut own)?;
            let mut there = In { b: m.b, i: m.i };
            // The box comes after it: the actions are passed first.
            for _ in 0..count {
                if m.u16()? != 0 {
                    let (_, end) = m.part()?;
                    m.i = end;
                }
            }
            let (at, to) = (v.map(m.point()?), m.point()?);
            let k = (to.0 * v.k.0 / (size.0 * own.k.0), to.1 * v.k.1 / (size.1 * own.k.1));
            if !k.0.is_finite() || !k.1.is_finite() {
                return None;
            }
            own.k = (own.k.0 * k.0, own.k.1 * k.1);
            own.org = (at.0 / own.k.0 + 0.0, at.1 / own.k.1 + 0.0);
            let mut unused = Vec::new();
            for _ in 0..count {
                let what = there.u16()?;
                if what == 0 {
                    continue;
                }
                let (version, end) = there.part()?;
                // Its units are the ones it was given above.
                if what != 137 {
                    let _ = svm_one(&mut there, &mut own, pic, &mut unused, what, version, deep + 1);
                }
                there.i = end;
            }
        }
        _ => {}
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(what: u16, v: &[i16]) -> Vec<u8> {
        let mut b = ((v.len() + 3) as u32).to_le_bytes().to_vec();
        b.extend(what.to_le_bytes());
        v.iter().for_each(|v| b.extend(v.to_le_bytes()));
        b
    }

    fn small_wmf() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(0x9ac6_cdd7u32.to_le_bytes());
        for v in [0i16, 0, 0, 1440, 720, 1440, 0, 0, 0] {
            b.extend(v.to_le_bytes());
        }
        for v in [1i16, 9, 0x300, 0, 0, 2, 0, 0, 0] {
            b.extend(v.to_le_bytes());
        }
        b.extend(rec(0x20b, &[0, 0]));
        b.extend(rec(0x20c, &[720, 1440]));
        b.extend(rec(0x2fc, &[0, 0x00ff, 0, 0]));
        b.extend(rec(0x12d, &[0]));
        b.extend(rec(0x41b, &[360, 720, 0, 0]));
        b.extend(rec(0x521, &[2, 0x4241, 300, 100]));
        b.extend(rec(0, &[]));
        b
    }

    #[test]
    fn a_wmf_is_drawn() {
        let s = to_svg(&small_wmf()).unwrap();
        assert!(s.contains("viewBox=\"0 0 1440 720\"") && s.contains("width=\"72pt\" height=\"36pt\""), "{s}");
        assert!(s.contains("<path d=\"M0 0L720 0L720 360L0 360Z\" fill=\"#ff0000\""), "{s}");
        assert!(s.contains(">AB</text>"), "{s}");
        // Cut anywhere it still ends.
        let b = small_wmf();
        for i in 0..b.len() {
            let _ = to_svg(&b[..i]);
        }
    }

    #[test]
    fn an_emf_is_drawn() {
        let mut b = Vec::new();
        let mut put = |what: u32, v: &[i32]| {
            b.extend(what.to_le_bytes());
            b.extend((v.len() as u32 * 4 + 8).to_le_bytes());
            v.iter().for_each(|v| b.extend(v.to_le_bytes()));
        };
        // 10 by 5 centimeters on a device of 10 dots a millimeter.
        put(1, &[0, 0, 1000, 500, 0, 0, 10_000, 5000, i32::from_le_bytes(*b" EMF"), 0x10000, 0, 0, 0, 0, 0, 0, 2000, 2000, 200, 200]);
        put(39, &[1, 0, 0x0000_ff00, 0]);
        put(37, &[1]);
        put(59, &[]);
        put(27, &[10, 10]);
        put(54, &[100, 10]);
        put(54, &[100, 60]);
        put(61, &[]);
        put(60, &[]);
        put(62, &[0, 0, 0, 0]);
        put(14, &[0, 0, 20]);
        let s = to_svg(&b).unwrap();
        assert!(s.contains("viewBox=\"0 0 1000 500\""), "{s}");
        assert!(s.contains("<path d=\"M10 10L100 10L100 60Z\" fill=\"#00ff00\" fill-rule=\"evenodd\"/>"), "{s}");
        for i in 0..b.len() {
            let _ = to_svg(&b[..i]);
        }
    }

    #[test]
    fn dots_of_every_depth() {
        let mut b = 40u32.to_le_bytes().to_vec();
        for v in [2i32, 2] {
            b.extend(v.to_le_bytes());
        }
        b.extend([1u8, 0, 1, 0]);
        b.extend([0u8; 24]);
        b.extend([0, 0, 255, 0, 255, 255, 255, 0]);
        b.extend([0x40, 0, 0, 0, 0x80, 0, 0, 0]);
        let d = Dib::read(&b, None).unwrap();
        // Rows go from the bottom up.
        assert_eq!(d.px.chunks(4).map(|p| p[1]).collect::<Vec<_>>(), [255, 0, 0, 255]);
        assert_eq!(packed(&[3, 7, 0, 0, 0, 3, 1, 2, 3, 0, 0, 1], 3, 2, false, 4), [7, 7, 7, 0, 1, 2, 3, 0]);
        assert_eq!(symbol('a'), 'α');
        assert_eq!(symbol('\u{f0b3}'), '≥');
    }
}
