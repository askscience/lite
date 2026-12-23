//! What a deck of another program holds beyond the plain slide model: shapes with their
//! outline, colors, lines and turns, text in runs, tables cell by cell, and the design
//! its slides stand on.
//!
//! The plain fields of an [`Element`] stay what the window, the menus and the assistant
//! change. [`settle`] carries such a change into the rich part, so a word typed into a
//! paragraph takes the looks around it and everything else stays as it was. Each part
//! remembers where in the file it comes from (`src`): a save changes only that.

use std::sync::Arc;

use crate::geometry::{Cmd, Enhanced, Outline, Shape};
use crate::model::Element;

/// Not from the file.
pub const NEW: usize = usize::MAX;

pub type Rgba = [u8; 4];

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Paint {
    #[default]
    None,
    Solid(Rgba),
    /// Stops from 0 to 1; the angle in degrees clockwise from left to right.
    Linear(Vec<(f32, Rgba)>, f32),
    /// From the middle outwards.
    Radial(Vec<(f32, Rgba)>),
    /// A picture of the deck, stretched or repeated, with its opacity.
    Picture { id: String, tile: Option<(f32, f32)>, alpha: f32, crop: [f32; 4] },
}

impl Paint {
    /// One color for it: the first of a gradient.
    pub fn color(&self) -> Option<Rgba> {
        match self {
            Paint::Solid(c) => Some(*c),
            Paint::Linear(s, _) | Paint::Radial(s) => s.first().map(|s| s.1),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Tip {
    #[default]
    None,
    Triangle,
    Stealth,
    Diamond,
    Oval,
    Open,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub color: Rgba,
    pub width: f32,
    /// Dashes and gaps, times the width.
    pub dash: Vec<f32>,
    pub round: bool,
    /// At the start and at the end: the kind, its width and length times the line's.
    pub head: (Tip, f32, f32),
    pub tail: (Tip, f32, f32),
}

impl Default for Line {
    fn default() -> Self {
        Line { color: [0, 0, 0, 255], width: 1.0, dash: Vec::new(), round: false, head: (Tip::None, 3.0, 3.0), tail: (Tip::None, 3.0, 3.0) }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shadow {
    pub color: Rgba,
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Geo {
    #[default]
    Rect,
    Preset(String, Vec<(String, f64)>),
    /// Free forms, worked out for the size the file gives them.
    Paths(Shape, f32, f32),
    Enhanced(Arc<Enhanced>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Face {
    #[default]
    Sans,
    Serif,
    Mono,
}

/// The looks of a run. Sizes are in page units.
#[derive(Clone, Debug, PartialEq)]
pub struct Chars {
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Rgba,
    pub face: Face,
    /// The name of the font, and how wide it runs against ours.
    pub font: String,
    pub narrow: f32,
    /// Raised or lowered by this much of the size.
    pub raise: f32,
    /// 1 all capitals, 2 small ones.
    pub caps: u8,
    pub back: Option<Rgba>,
    pub spacing: f32,
    pub link: bool,
}

impl Default for Chars {
    fn default() -> Self {
        Chars { size: 18.0, bold: false, italic: false, underline: false, strike: false, color: [0, 0, 0, 255], face: Face::Sans, font: String::new(), narrow: 1.0, raise: 0.0, caps: 0, back: None, spacing: 0.0, link: false }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Run {
    /// Its text; [`BREAK`] is a line break inside the paragraph.
    pub text: String,
    pub look: Chars,
    /// The run of the file it comes from, counted through the whole body.
    pub src: usize,
    /// Text the program works out (a slide number, a date).
    pub field: bool,
}

/// A line break inside a paragraph.
pub const BREAK: char = '\u{b}';

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Space {
    /// Times the line height or the size.
    Times(f32),
    Exact(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Text(String),
    /// Counts from `start` in this style (`arabicPeriod`, ...).
    Count(String, u32),
    Picture(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bullet {
    pub mark: Mark,
    pub color: Option<Rgba>,
    /// Times the size of the text, or below zero a size of its own.
    pub size: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Para {
    pub runs: Vec<Run>,
    /// The looks of the paragraph's end: what is typed into an empty one.
    pub end: Chars,
    /// 0 left, 1 center, 2 right, 3 both.
    pub align: u8,
    pub level: u8,
    pub left: f32,
    pub right: f32,
    /// The first line, from `left`.
    pub first: f32,
    pub line: Space,
    pub before: Space,
    pub after: Space,
    pub bullet: Option<Bullet>,
    /// The paragraph of the file it comes from.
    pub src: usize,
}

impl Default for Para {
    fn default() -> Self {
        Para { runs: Vec::new(), end: Chars::default(), align: 0, level: 0, left: 0.0, right: 0.0, first: 0.0, line: Space::Times(1.0), before: Space::Times(0.0), after: Space::Times(0.0), bullet: None, src: NEW }
    }
}

impl Para {
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }
    pub fn len(&self) -> usize {
        self.runs.iter().map(|r| r.text.len()).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The looks at byte `at`: those before it, as typing goes on.
    pub fn look_at(&self, at: usize) -> &Chars {
        let mut n = 0;
        for r in &self.runs {
            n += r.text.len();
            if at <= n && !r.text.is_empty() {
                return &r.look;
            }
        }
        self.runs.iter().rev().find(|r| !r.text.is_empty()).map_or(&self.end, |r| &r.look)
    }
    /// Cuts so that a run starts at `at`: its place in the list.
    fn cut(&mut self, at: usize) -> usize {
        let mut n = 0;
        for i in 0..self.runs.len() {
            if n >= at {
                return i;
            }
            let len = self.runs[i].text.len();
            if at < n + len {
                let mut b = self.runs[i].clone();
                b.text = self.runs[i].text.split_off(at - n);
                self.runs.insert(i + 1, b);
                return i + 1;
            }
            n += len;
        }
        self.runs.len()
    }
    /// Joins neighbours that came apart from one run and look the same.
    fn tidy(&mut self) {
        self.runs.retain(|r| !r.text.is_empty());
        let mut i = 1;
        while i < self.runs.len() {
            if self.runs[i].src == self.runs[i - 1].src && self.runs[i].look == self.runs[i - 1].look && !self.runs[i].field {
                let t = self.runs.remove(i).text;
                self.runs[i - 1].text.push_str(&t);
            } else {
                i += 1;
            }
        }
    }
}

/// How the text and its box go together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Fit {
    #[default]
    None,
    /// The text shrinks.
    Shrink,
    /// The box grows.
    Grow,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Body {
    pub paras: Vec<Para>,
    /// Left, top, right, bottom.
    pub inset: [f32; 4],
    /// 0 top, 1 middle, 2 bottom.
    pub valign: u8,
    pub wrap: bool,
    /// Quarter turns clockwise.
    pub turn: u8,
    pub fit: Fit,
    /// What the file says its text shrank to, and by how much its lines came closer.
    pub scale: f32,
    pub closer: f32,
    pub columns: u8,
    pub gap: f32,
}

impl Default for Body {
    fn default() -> Self {
        Body { paras: vec![Para::default()], inset: [4.8, 2.4, 4.8, 2.4], valign: 0, wrap: true, turn: 0, fit: Fit::None, scale: 1.0, closer: 0.0, columns: 1, gap: 0.0 }
    }
}

impl Body {
    pub fn text(&self) -> String {
        self.paras.iter().map(Para::text).collect::<Vec<_>>().join("\n")
    }

    /// The paragraph and the place in it of byte `at` of [`Body::text`].
    pub fn find(&self, at: usize) -> (usize, usize) {
        let mut at = at;
        for (i, p) in self.paras.iter().enumerate() {
            let n = p.len();
            if at <= n || i + 1 == self.paras.len() {
                return (i, at.min(n));
            }
            at -= n + 1;
        }
        (0, 0)
    }

    pub fn look_at(&self, at: usize) -> Chars {
        let (p, i) = self.find(at);
        self.paras.get(p).map_or_else(Chars::default, |p| p.look_at(i).clone())
    }

    /// Makes the text `new`: only the stretch that differs is replaced, in the looks it
    /// stands in.
    pub fn retext(&mut self, new: &str) {
        let old = self.text();
        if old == new {
            return;
        }
        let mut a = old.bytes().zip(new.bytes()).take_while(|(x, y)| x == y).count();
        while !old.is_char_boundary(a) || !new.is_char_boundary(a) {
            a -= 1;
        }
        let most = old.len().min(new.len()) - a;
        let mut z = old.bytes().rev().zip(new.bytes().rev()).take(most).take_while(|(x, y)| x == y).count();
        while !old.is_char_boundary(old.len() - z) || !new.is_char_boundary(new.len() - z) {
            z -= 1;
        }
        self.replace(a, old.len() - z, &new[a..new.len() - z]);
    }

    /// Puts `s` in place of the bytes `a..b` of [`Body::text`].
    pub fn replace(&mut self, a: usize, b: usize, s: &str) {
        if self.paras.is_empty() {
            self.paras.push(Para::default());
        }
        let ((p, i), (q, j)) = (self.find(a), self.find(b.max(a)));
        // What is put over a whole run keeps that run's looks, not those before it.
        let look = if a < b { self.paras[p].look_at((i + 1).min(self.paras[p].len())).clone() } else { self.paras[p].look_at(i).clone() };
        let src = {
            let mut n = 0;
            let here = if a < b { i + 1 } else { i };
            self.paras[p].runs.iter().find(|r| { n += r.text.len(); here <= n && !r.text.is_empty() }).filter(|r| !r.field).map_or(NEW, |r| r.src)
        };
        let k = self.paras[q].cut(j);
        let rest: Vec<Run> = self.paras[q].runs.drain(k..).collect();
        let k = self.paras[p].cut(i);
        self.paras[p].runs.truncate(k);
        if q > p {
            self.paras.drain(p + 1..=q);
        }
        let mut at = p;
        for (n, line) in s.split('\n').enumerate() {
            if n > 0 {
                // A new paragraph is like the one it is made in.
                let mut next = Para { runs: Vec::new(), ..self.paras[at].clone() };
                next.end = look.clone();
                at += 1;
                self.paras.insert(at, next);
            }
            if !line.is_empty() {
                self.paras[at].runs.push(Run { text: line.into(), look: look.clone(), src, field: false });
            }
        }
        if self.paras[at].runs.is_empty() && rest.is_empty() {
            self.paras[at].end = look;
        }
        self.paras[at].runs.extend(rest);
        for x in &mut self.paras[p..=at] {
            x.tidy();
        }
    }

    /// Changes the looks of the bytes `a..b`; of an empty paragraph those of its end.
    pub fn restyle(&mut self, a: usize, b: usize, f: &dyn Fn(&mut Chars)) {
        let mut at = 0;
        for p in &mut self.paras {
            let n = p.len();
            let (from, to) = (a.max(at), b.min(at + n));
            if from < to {
                let i = p.cut(from - at);
                let j = p.cut(to - at);
                p.runs[i..j].iter_mut().for_each(|r| f(&mut r.look));
                p.tidy();
            }
            if a <= at + n && b > at + n || n == 0 && a <= at && b >= at {
                f(&mut p.end);
            }
            at += n + 1;
        }
    }

    /// The paragraphs the bytes `a..b` touch.
    pub fn paras_in(&mut self, a: usize, b: usize) -> &mut [Para] {
        let (p, q) = (self.find(a).0, self.find(b).0);
        let n = self.paras.len();
        &mut self.paras[p.min(n)..(q + 1).min(n)]
    }

    pub fn all(&mut self, f: &dyn Fn(&mut Chars)) {
        for p in &mut self.paras {
            f(&mut p.end);
            p.runs.iter_mut().for_each(|r| f(&mut r.look));
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Cell {
    pub body: Body,
    pub fill: Paint,
    /// Left, right, top, bottom.
    pub edges: [Option<Line>; 4],
    pub cols: usize,
    pub rows: usize,
    /// Under another cell that spans it.
    pub covered: bool,
    pub src: usize,
    /// The cell of the file a new one was made like.
    pub like: usize,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Table {
    /// Widths, and heights as the file gives them (text may need more).
    pub cols: Vec<(f32, usize)>,
    pub rows: Vec<(f32, usize)>,
    /// Row by row.
    pub cells: Vec<Vec<Cell>>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Series {
    pub name: String,
    pub values: Vec<Option<f64>>,
    /// The places along of a scatter chart.
    pub xs: Vec<f64>,
    pub color: Option<Rgba>,
    /// `bar`, `line`, `area`, `pie`, `scatter` when a chart mixes them.
    pub kind: String,
}

/// A chart by the values its file keeps for showing it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Chart {
    /// `bar`, `column`, `line`, `area`, `pie`, `doughnut`, `scatter`.
    pub kind: String,
    pub title: String,
    pub names: Vec<String>,
    pub series: Vec<Series>,
    pub stacked: bool,
    pub legend: bool,
}

/// What an object of another program's slide has beyond the plain fields.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct More {
    /// The element of the slide's part it comes from, and that slide in the file.
    pub src: usize,
    pub slide: usize,
    /// The object of the slide that holds it: its group's outermost, or itself.
    pub unit: usize,
    /// The placeholder it fills: its type and index.
    pub holder: Option<(String, String)>,
    /// The file gives no place of its own: it follows the layout.
    pub follows: bool,
    /// Degrees clockwise, and mirrored across and down.
    pub angle: f32,
    pub flip: (bool, bool),
    /// From the places the file gives (inside groups too) to the page, as a matrix.
    pub group: Option<[f64; 6]>,
    pub geo: Geo,
    pub fill: Paint,
    pub line: Option<Line>,
    pub shadow: Option<Shadow>,
    pub body: Option<Body>,
    /// Cut off left, top, right and bottom of a picture, and its opacity.
    pub crop: [f32; 4],
    pub alpha: f32,
    pub table: Option<Table>,
    pub chart: Option<Chart>,
    /// What it is when it can only be moved and taken off: `chart`, `diagram`, `object`,
    /// `media`, `picture`.
    pub fixed: String,
    /// What such an object shows (a diagram's shapes), in page units from its corner.
    pub parts: Vec<Element>,
    /// The width of the object they were read with.
    pub parts_w: Option<f32>,
    /// What an empty placeholder asks for.
    pub hint: bool,
}

/// What a slide of another program's deck stands on.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct SlideMore {
    /// The slide of the file it comes from.
    pub src: usize,
    /// Its layout: an entry of the deck's list.
    pub look: usize,
    /// The slide's own ground, over the layout's.
    pub ground: Option<Paint>,
    /// Whether the layout's and the master's objects show.
    pub shapes: bool,
    pub hidden: bool,
    /// What each click brings in: objects by `src`, with a paragraph or the whole.
    pub builds: Vec<Vec<(usize, Option<usize>)>>,
}

/// A layout of the file with its master: what is under every slide that uses it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Look {
    pub name: String,
    pub part: String,
    pub ground: Paint,
    /// The objects of master and layout that show on the slides.
    pub shapes: Vec<Element>,
    /// The empty boxes a new slide gets.
    pub holders: Vec<Element>,
}

/// A deck of another program: what does not change with a slide.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Design {
    pub looks: Vec<Look>,
    /// The height of the page when it is 640 wide.
    pub height: f64,
    /// Page units per unit of the file (EMU, hundredths of a millimeter).
    pub unit: f64,
    /// Page units per point.
    pub point: f64,
    /// dk1, lt1, dk2, lt2, accent1 to accent6, hlink, folHlink.
    pub colors: [Rgba; 12],
    /// The slide numbers start here.
    pub first: i64,
}

fn hex(c: Rgba) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// `#rrggbb` as a color.
pub fn rgba(s: &str) -> Option<Rgba> {
    let h = s.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii())?;
    let v = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([v(0)?, v(2)?, v(4)?, 255])
}

const ALIGN: [&str; 4] = ["left", "center", "right", "justify"];
const VALIGN: [&str; 3] = ["top", "middle", "bottom"];

/// The plain fields that say what `e.more` holds, as the menus and the assistant see it.
pub fn plain(e: &mut Element) {
    let Some(m) = e.more.clone() else { return };
    e.fill = m.fill.color().map_or_else(|| "none".into(), hex);
    match &m.line {
        Some(l) => (e.stroke, e.stroke_width) = (hex(l.color), f64::from(l.width)),
        None => (e.stroke, e.stroke_width) = ("none".into(), 2.0),
    }
    e.text = m.body.as_ref().map(Body::text).unwrap_or_default();
    if let Some(b) = &m.body {
        let p = b.paras.first();
        let c = p.map(|p| p.look_at(0).clone()).unwrap_or_default();
        (e.size, e.bold, e.italic, e.color) = (f64::from(c.size), c.bold, c.italic, hex(c.color));
        e.align = ALIGN[usize::from(p.map_or(0, |p| p.align)).min(3)].into();
        e.valign = VALIGN[usize::from(b.valign).min(2)].into();
    }
    if let Some(t) = &m.table {
        e.rows = t.cells.iter().map(|r| r.iter().map(|c| c.body.text()).collect()).collect();
        let c = t.cells.first().and_then(|r| r.first()).map(|c| c.body.look_at(0)).unwrap_or_default();
        e.size = f64::from(c.size);
    }
}

/// Carries what was changed in the plain fields of `e` into its rich part.
pub fn settle(e: &mut Element) {
    let Some(more) = &e.more else { return };
    let mut was = e.clone();
    plain(&mut was);
    let same = was.text == e.text && was.rows == e.rows && was.fill == e.fill && was.stroke == e.stroke && was.stroke_width == e.stroke_width && was.size == e.size && was.bold == e.bold && was.italic == e.italic && was.color == e.color && was.align == e.align && was.valign == e.valign;
    if same {
        return;
    }
    let mut m = More::clone(more);
    if was.fill != e.fill {
        m.fill = rgba(&e.fill).map_or(Paint::None, Paint::Solid);
    }
    if was.stroke != e.stroke || (was.stroke_width != e.stroke_width && m.line.is_some()) {
        m.line = rgba(&e.stroke).map(|c| Line { color: c, width: e.stroke_width as f32, ..m.line.take().unwrap_or_default() });
    }
    let chars = |c: &mut Chars| {
        if was.size != e.size {
            // The first run takes the size asked for, the others keep their proportion.
            c.size = (c.size * (e.size / was.size.max(0.1)) as f32).max(1.0);
        }
        if was.bold != e.bold {
            c.bold = e.bold;
        }
        if was.italic != e.italic {
            c.italic = e.italic;
        }
        if let Some(n) = rgba(&e.color).filter(|_| was.color != e.color) {
            c.color = n;
        }
    };
    if let Some(b) = &mut m.body {
        b.retext(&e.text);
        b.all(&chars);
        if was.align != e.align {
            let a = ALIGN.iter().position(|a| *a == e.align).unwrap_or(0) as u8;
            b.paras.iter_mut().for_each(|p| p.align = a);
        }
        if was.valign != e.valign {
            b.valign = VALIGN.iter().position(|a| *a == e.valign).unwrap_or(0) as u8;
        }
    } else if !e.text.is_empty() && m.fixed.is_empty() && m.table.is_none() && e.kind == "shape" {
        // A shape that had no text.
        let color = rgba(&e.color).unwrap_or_else(|| if m.fill.color().is_some_and(|c| light(c)) { [0, 0, 0, 255] } else { [255, 255, 255, 255] });
        let end = Chars { size: if e.size > 0.0 { e.size as f32 } else { 18.0 }, color, ..Chars::default() };
        let mut b = Body { paras: vec![Para { align: 1, end, ..Para::default() }], valign: 1, ..Body::default() };
        b.retext(&e.text);
        m.body = Some(b);
    }
    if let Some(t) = &mut m.table {
        t.resize(e.rows.len(), e.rows.first().map_or(1, Vec::len));
        for (row, texts) in t.cells.iter_mut().zip(&e.rows) {
            for (c, s) in row.iter_mut().zip(texts) {
                c.body.retext(s);
                c.body.all(&chars);
            }
        }
    }
    e.more = Some(Arc::new(m));
    plain(e);
}

/// Whether dark text reads better on it.
pub fn light(c: Rgba) -> bool {
    u32::from(c[0]) * 299 + u32::from(c[1]) * 587 + u32::from(c[2]) * 114 > 150_000
}

impl Table {
    /// Adds or takes rows and columns at the end; new ones look like the last.
    fn resize(&mut self, rows: usize, cols: usize) {
        let (rows, cols) = (rows.max(1), cols.max(1));
        let bare = |c: &Cell| {
            let mut c = Cell { src: NEW, like: if c.src == NEW { c.like } else { c.src }, cols: 1, rows: 1, covered: false, ..c.clone() };
            c.body.replace(0, c.body.text().len(), "");
            c
        };
        self.cells.truncate(rows);
        self.rows.truncate(rows);
        while self.cells.len() < rows {
            let Some(last) = self.cells.last() else { return };
            let new = last.iter().map(bare).collect();
            self.cells.push(new);
            let h = self.rows.last().map_or(20.0, |r| r.0);
            self.rows.push((h, NEW));
        }
        self.cols.truncate(cols);
        while self.cols.len() < cols {
            let w = self.cols.last().map_or(80.0, |c| c.0);
            self.cols.push((w, NEW));
        }
        for r in &mut self.cells {
            r.truncate(cols);
            while r.len() < cols {
                let Some(c) = r.last().map(bare) else { break };
                r.push(c);
            }
        }
        // Spans do not reach past the end.
        let n = self.cells.len();
        for (i, r) in self.cells.iter_mut().enumerate() {
            let k = r.len();
            for (j, c) in r.iter_mut().enumerate() {
                (c.cols, c.rows) = (c.cols.clamp(1, k - j), c.rows.clamp(1, n - i));
            }
        }
    }
}

/// Scales a worked-out free form to the size it has now.
pub fn stretched(s: &Shape, from: (f32, f32), to: (f32, f32)) -> Shape {
    let k = (if from.0 > 0.0 { to.0 / from.0 } else { 1.0 }, if from.1 > 0.0 { to.1 / from.1 } else { 1.0 });
    let map = |c: &Cmd| match *c {
        Cmd::M(x, y) => Cmd::M(x * k.0, y * k.1),
        Cmd::L(x, y) => Cmd::L(x * k.0, y * k.1),
        Cmd::C(a, b, c, d, x, y) => Cmd::C(a * k.0, b * k.1, c * k.0, d * k.1, x * k.0, y * k.1),
        Cmd::Z => Cmd::Z,
    };
    Shape { paths: s.paths.iter().map(|p| Outline { cmds: p.cmds.iter().map(map).collect(), ..p.clone() }).collect(), text: s.text.map(|t| [t[0] * k.0, t[1] * k.1, t[2] * k.0, t[3] * k.1]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(paras: &[&[(&str, bool)]]) -> Body {
        let mut n = 0;
        let paras = paras.iter().enumerate().map(|(i, p)| Para {
            runs: p.iter().map(|(t, bold)| { n += 1; Run { text: t.to_string(), look: Chars { bold: *bold, ..Chars::default() }, src: n - 1, field: false } }).collect(),
            src: i,
            ..Para::default()
        }).collect();
        Body { paras, ..Body::default() }
    }

    fn runs(b: &Body) -> Vec<Vec<(String, bool, usize)>> {
        b.paras.iter().map(|p| p.runs.iter().map(|r| (r.text.clone(), r.look.bold, r.src)).collect()).collect()
    }

    fn s(t: &str, b: bool, n: usize) -> (String, bool, usize) {
        (t.into(), b, n)
    }

    #[test]
    fn typing_takes_the_looks_around_it() {
        let mut b = body(&[&[("One ", false), ("two", true), (" three", false)], &[("Four", false)]]);
        b.retext("One twos three\nFour");
        assert_eq!(runs(&b)[0], [s("One ", false, 0), s("twos", true, 1), s(" three", false, 2)]);
        // Over a whole run: its looks stay.
        b.retext("One 2 three\nFour");
        assert_eq!(runs(&b)[0][1], s("2", true, 1));
        // Paragraphs join and part.
        b.retext("One 2 threeFour");
        assert_eq!(runs(&b), [vec![s("One ", false, 0), s("2", true, 1), s(" three", false, 2), s("Four", false, 3)]]);
        b.retext("One 2\n three\nFour");
        assert_eq!(b.paras.len(), 3);
        assert_eq!((b.paras[1].src, runs(&b)[1].clone()), (0, vec![s(" three", false, 2)]));
        b.retext("");
        assert_eq!((b.paras.len(), b.text().as_str()), (1, ""));
        b.retext("\u{e8}\u{e9}");
        b.retext("\u{e8}\u{ea}");
        assert_eq!(b.text(), "\u{e8}\u{ea}");
    }

    #[test]
    fn looks_change_in_a_stretch() {
        let mut b = body(&[&[("One two", false)], &[], &[("Three", false)]]);
        b.restyle(4, 10, &|c| c.bold = true);
        assert_eq!(runs(&b), [vec![s("One ", false, 0), s("two", true, 0)], vec![], vec![s("T", true, 1), s("hree", false, 1)]]);
        assert!(b.paras[1].end.bold && !b.paras[2].end.bold);
        b.restyle(4, 10, &|c| c.bold = false);
        assert_eq!(runs(&b)[0], [s("One two", false, 0)]);
    }

    #[test]
    fn plain_changes_reach_the_rich_part() {
        let more = More { body: Some(body(&[&[("One ", false), ("two", true)]])), fill: Paint::Linear(vec![(0.0, [1, 2, 3, 255])], 0.0), ..More::default() };
        let mut e = Element { kind: "text".into(), more: Some(Arc::new(more)), ..Element::default() };
        plain(&mut e);
        assert_eq!((e.text.as_str(), e.fill.as_str(), e.size), ("One two", "#010203", 18.0));
        let before = e.clone();
        settle(&mut e);
        assert_eq!(e, before);
        e.size = 36.0;
        settle(&mut e);
        let m = e.more.clone().unwrap();
        assert!(matches!(m.fill, Paint::Linear(..)), "a change of size leaves the gradient");
        assert!(m.body.as_ref().unwrap().paras[0].runs.iter().all(|r| r.look.size == 36.0));
        e.fill = "none".into();
        settle(&mut e);
        assert_eq!(e.more.unwrap().fill, Paint::None);
    }

    #[test]
    fn tables_grow_like_their_last_row() {
        let cell = |t: &str| Cell { body: body(&[&[(t, true)]]), cols: 1, rows: 1, ..Cell::default() };
        let t = Table { cols: vec![(50.0, 0), (50.0, 1)], rows: vec![(20.0, 0)], cells: vec![vec![cell("a"), cell("b")]] };
        let mut e = Element { kind: "table".into(), more: Some(Arc::new(More { table: Some(t), ..More::default() })), ..Element::default() };
        plain(&mut e);
        e.rows.push(vec!["c".into(), String::new()]);
        settle(&mut e);
        let m = e.more.unwrap();
        let t = m.table.as_ref().unwrap();
        assert_eq!((t.rows.len(), t.rows[1].1, t.cells[1][0].body.text().as_str(), t.cells[1][0].body.look_at(0).bold), (2, NEW, "c", true));
    }
}
