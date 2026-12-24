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
    /// The color it has because of the ground under it, when the file names none.
    pub auto: Option<Rgba>,
}

impl Chars {
    /// Whether its color goes with the ground.
    pub fn is_auto(&self) -> bool {
        self.auto == Some(self.color)
    }

    /// Takes the color that reads on `ground`, if it goes with it.
    pub fn stand_on(&mut self, ground: Rgba, d: &Design) {
        if self.is_auto() && ground[3] > 100 {
            self.color = d.colors[usize::from(!light(ground))];
            self.auto = Some(self.color);
        }
    }
}

impl Default for Chars {
    fn default() -> Self {
        Chars { size: 18.0, bold: false, italic: false, underline: false, strike: false, color: [0, 0, 0, 255], face: Face::Sans, font: String::new(), narrow: 1.0, raise: 0.0, caps: 0, back: None, spacing: 0.0, link: false, auto: None }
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
    /// What such a text is (`slidenum`, `datetime`, `slidecount`, `slidename`), or where a
    /// link leads as the file says it: only a change of format asks for it.
    pub to: Option<Arc<str>>,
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
    /// `at`, or the end of the field it is inside of (the start with `down`).
    fn whole(&self, at: usize, down: bool) -> usize {
        let mut n = 0;
        for r in &self.runs {
            let end = n + r.text.len();
            if r.field && n < at && at < end {
                return if down { n } else { end };
            }
            n = end;
        }
        at
    }
    /// Cuts so that a run starts at `at`: its place in the list. A field that is cut is
    /// text from then on.
    fn cut(&mut self, at: usize) -> usize {
        let mut n = 0;
        for i in 0..self.runs.len() {
            if n >= at {
                return i;
            }
            let len = self.runs[i].text.len();
            if at < n + len {
                let mut b = self.runs[i].clone();
                let mut k = at - n;
                while !b.text.is_char_boundary(k) {
                    k -= 1;
                }
                if b.field {
                    (b.field, b.src, b.to) = (false, NEW, None);
                    self.runs[i] = b.clone();
                }
                b.text = self.runs[i].text.split_off(k);
                self.runs.insert(i + 1, b);
                return i + 1;
            }
            n += len;
        }
        self.runs.len()
    }
    /// Joins neighbours that came apart from one run and look the same.
    fn tidy(&mut self) {
        self.runs.retain(|r| r.field || !r.text.is_empty());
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
            // What takes the place of the end of a paragraph goes on with its last run.
            let here = if a < b { (i + 1).min(self.paras[p].len()) } else { i };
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
                self.paras[at].runs.push(Run { text: line.into(), look: look.clone(), src, ..Run::default() });
            }
        }
        if self.paras[at].runs.is_empty() && rest.is_empty() {
            // Nothing is left to follow the link with.
            if !look.link {
                self.paras[at].end = look;
            }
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
                let (from, to) = (p.whole(from - at, true), p.whole(to - at, false));
                let i = p.cut(from);
                let j = p.cut(to);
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
    /// What the file's table style gives a cell by its place.
    pub style: Option<Arc<TableStyle>>,
}

/// What a table style says of the cells of one kind.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TablePart {
    pub bold: Option<bool>,
    pub color: Option<Rgba>,
    pub fill: Option<Paint>,
    /// Left, right, top, bottom, between rows, between columns.
    pub sides: [Option<Option<Line>>; 6],
}

/// A table style and which of its parts the table asks for.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TableStyle {
    /// First row, last row, first column, last column, rows in bands, columns in bands.
    pub on: [bool; 6],
    /// The whole table; odd and even bands of rows, of columns; first and last column;
    /// last and first row. The later ones win.
    pub parts: [TablePart; 9],
    pub color: Rgba,
}

/// What a cell has from the table's style.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct CellLook {
    pub bold: bool,
    pub color: Rgba,
    pub fill: Paint,
    pub edges: [Option<Line>; 4],
}

impl TableStyle {
    /// Cell `r`, `c` of `rows` and `cols`, over `span` rows and columns.
    pub fn look(&self, (r, c): (usize, usize), (rows, cols): (usize, usize), span: (usize, usize)) -> CellLook {
        let [fr, lr, fc, lc, br, bc] = self.on;
        let (fr0, fc0) = (usize::from(fr), usize::from(fc));
        let (fr, lr, fc, lc) = (fr && r == 0, lr && r + 1 == rows, fc && c == 0, lc && c + 1 == cols);
        let band = |i: usize| 1 + i % 2;
        let mut out = CellLook { color: self.color, ..CellLook::default() };
        let parts = [Some(0), (br && !fr).then(|| band(r - fr0)), (bc && !fc).then(|| 2 + band(c - fc0)), fc.then_some(5), lc.then_some(6), lr.then_some(7), fr.then_some(8)];
        for k in parts.into_iter().flatten() {
            let p = &self.parts[k];
            out.bold = p.bold.unwrap_or(out.bold);
            out.color = p.color.unwrap_or(out.color);
            if let Some(f) = &p.fill {
                out.fill = f.clone();
            }
            let inner = |edge: bool, side: usize, between: usize| if edge || k != 0 { side } else { between };
            let sides = [inner(c == 0, 0, 5), inner(c + span.1.max(1) >= cols, 1, 5), inner(r == 0, 2, 4), inner(r + span.0.max(1) >= rows, 3, 4)];
            for (e, side) in out.edges.iter_mut().zip(sides) {
                if let Some(l) = &p.sides[side] {
                    e.clone_from(l);
                }
            }
        }
        out
    }
}

impl Cell {
    /// The cell at another place of the table: what it has from the style is what the
    /// style gives there.
    pub fn restyled(&mut self, was: &CellLook, now: &CellLook) {
        if was == now {
            return;
        }
        if self.fill == was.fill {
            self.fill = now.fill.clone();
        }
        for (k, e) in self.edges.iter_mut().enumerate() {
            if *e == was.edges[k] {
                e.clone_from(&now.edges[k]);
            }
        }
        for p in &mut self.body.paras {
            for c in p.runs.iter_mut().map(|r| &mut r.look).chain([&mut p.end]) {
                if c.bold == was.bold {
                    c.bold = now.bold;
                }
                if c.color == was.color {
                    c.color = now.color;
                }
            }
        }
    }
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
    /// It goes by the second axis of numbers.
    pub second: bool,
    /// No numbers stand by it, where others have some ([`Chart::says`]).
    pub mute: bool,
    /// The points of a scatter chart have a line through them.
    pub joined: bool,
}

/// A chart by the values its file keeps for showing it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Chart {
    /// `bar`, `column`, `line`, `area`, `pie`, `doughnut`, `scatter`, `radar`.
    pub kind: String,
    pub title: String,
    pub names: Vec<String>,
    pub series: Vec<Series>,
    pub stacked: bool,
    /// Each as its part of the whole.
    pub shares: bool,
    pub legend: bool,
    /// The title of the axis of the names.
    pub across: String,
    /// The axis of the numbers, and the second one at the other side.
    pub up: [Axis; 2],
    /// Where the axis along a scatter chart begins and ends, when that is set.
    pub along: (Option<f64>, Option<f64>),
    /// The names run against their axis: from the right, or on bars from the top down.
    pub reversed: bool,
    /// What stands by the bars, points and slices: `value`, `percent` or nothing.
    pub says: String,
}

/// An axis of numbers: its title, and where it begins and ends when that is set.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Axis {
    pub title: String,
    pub ends: (Option<f64>, Option<f64>),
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
    /// A line with open ends, which its format does not fill.
    pub open: bool,
    pub fill: Paint,
    pub line: Option<Line>,
    pub shadow: Option<Shadow>,
    pub body: Option<Body>,
    /// The text is what is drawn, bent into a form: `path` is the outline of the shape (the
    /// text in the color of its fill), else one of the text warps of a .pptx.
    pub warp: String,
    /// Cut off left, top, right and bottom of a picture, and its opacity.
    pub crop: [f32; 4],
    pub alpha: f32,
    pub table: Option<Table>,
    pub chart: Option<Chart>,
    /// What it is when it can only be moved and taken off: `chart`, `diagram`, `object`,
    /// `media`, `picture`, or `nothing` where the file has no picture for it.
    pub fixed: String,
    /// What such an object shows (a diagram's shapes), in page units from its corner.
    pub parts: Vec<Element>,
    /// The width of the object they were read with.
    pub parts_w: Option<f32>,
    /// What an empty placeholder asks for.
    pub hint: bool,
    /// Where a click on it leads, as the file says it.
    pub to: Option<Arc<str>>,
    /// The film or sound it plays, or the file it holds: a part of the file, a folder of
    /// it, or an address. One that begins with `../` lies beside the file.
    pub media: Option<Arc<str>>,
}

/// A remark somebody left on a slide.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Comment {
    pub author: String,
    pub date: String,
    pub text: String,
    pub x: f64,
    pub y: f64,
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
    /// What each click brings in: objects by `src`, with a paragraph or the whole. On a
    /// slide that is not in the file: by their place on it.
    pub builds: Vec<Vec<(usize, Option<usize>)>>,
    /// All that moves, where the file says more than what comes in.
    pub timing: Option<Arc<Timing>>,
    /// How it comes in and goes on in a show, where the file says it.
    pub change: Option<Arc<Change>>,
    /// The master's places for the footer, the date and the number that show here, with
    /// what they say (an .odp turns them on slide by slide).
    pub foot: [Option<String>; 3],
    pub comments: Vec<Comment>,
    /// Objects somebody hid: nobody sees them, but they are there.
    pub unseen: Vec<Element>,
}

/// How a slide comes in and goes on in a show, in the words of .odp files.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Change {
    /// The kind and how it goes; none: the slide is just there.
    pub kind: String,
    pub sub: String,
    /// A closer name for it that not every program knows.
    pub own: String,
    pub back: bool,
    pub color: String,
    /// How long it takes.
    pub secs: f64,
    /// After how many seconds the next slide comes by itself.
    pub after: Option<f64>,
    /// A click does not go on.
    pub held: bool,
    /// The part (or address) of its sound, and whether that starts again at its end.
    pub sound: Option<String>,
    pub looped: bool,
    /// It ends the sound there is.
    pub quiet: bool,
    /// The file says more than there are words for here.
    pub lost: bool,
}

/// What moves on a slide in a show, as a tree of times.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Timing {
    pub root: Act,
    /// The file says more than [`Act`] has words for.
    pub lost: bool,
}

/// One time of the tree: a row or a bundle of others, or something that changes. In the
/// words of .odp files, without the prefix of the name.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Act {
    pub name: String,
    /// All but what it acts on.
    pub attrs: Vec<(String, String)>,
    /// What it acts on.
    pub on: Vec<Aim>,
    /// The object it waits for: `@` stands for it in `smil:begin`.
    pub from: Vec<Aim>,
    pub kids: Vec<Act>,
}

impl Act {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|a| a.0 == name).map(|a| a.1.as_str())
    }

    pub fn set(&mut self, name: &str, value: impl Into<String>) {
        match self.attrs.iter_mut().find(|a| a.0 == name) {
            Some(a) => a.1 = value.into(),
            None => self.attrs.push((name.into(), value.into())),
        }
    }

    pub fn unset(&mut self, name: &str) {
        self.attrs.retain(|a| a.0 != name);
    }
}

/// An object of a slide, counted as in [`SlideMore::builds`], or one of its paragraphs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Aim {
    pub what: usize,
    pub para: Option<usize>,
    /// It is a whole group: `what` is its [`More::unit`].
    pub group: bool,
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
    /// The fonts of titles and of text, by name.
    pub fonts: [String; 2],
    /// The slide numbers start here.
    pub first: i64,
}

pub fn hex(c: Rgba) -> String {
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
    if was.fill != e.fill && !m.open {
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
        let color = rgba(&e.color).unwrap_or_else(|| if m.fill.color().is_some_and(|c| u32::from(c[0]) * 299 + u32::from(c[1]) * 587 + u32::from(c[2]) * 114 > 150_000) { [0, 0, 0, 255] } else { [255, 255, 255, 255] });
        let end = Chars { size: if e.size > 0.0 { e.size as f32 } else { 18.0 }, color, ..Chars::default() };
        let mut b = Body { paras: vec![Para { align: 1, end, ..Para::default() }], valign: 1, ..Body::default() };
        b.retext(&e.text);
        m.body = Some(b);
    }
    if let Some(t) = &mut m.table {
        t.resize(e.rows.len(), e.rows.first().map_or(1, Vec::len));
        let mut under = Vec::new();
        for (r, (row, texts)) in t.cells.iter_mut().zip(&e.rows).enumerate() {
            for (k, (c, s)) in row.iter_mut().zip(texts).enumerate() {
                if c.covered {
                    // Nobody would see it there: it goes to the cell that lies over it.
                    if !s.is_empty() && c.body.text() != *s {
                        under.push((r, k, s));
                    }
                    continue;
                }
                c.body.retext(s);
                c.body.all(&chars);
            }
        }
        for (r, c, s) in under {
            let Some((r, c)) = t.over(r, c) else { continue };
            let b = &mut t.cells[r][c].body;
            let old = b.text();
            b.retext(&if old.is_empty() { s.clone() } else { format!("{old}\n{s}") });
            b.all(&chars);
        }
    }
    e.more = Some(Arc::new(m));
    plain(e);
}

/// A color of a plain object as this deck has it: its theme's own for the names.
pub fn color_in(d: &Design, name: &str) -> Option<Rgba> {
    Some(match name {
        "none" | "" => return None,
        "accent" => d.colors[4],
        "light" | "onDark" => d.colors[1],
        "auto" | "ink" | "body" => d.colors[0],
        "darkA" | "darkB" => d.colors[2],
        h => rgba(h)?,
    })
}

/// A new plain object as one of this deck's.
pub fn adopt(e: Element, d: &Design) -> Element {
    if e.more.is_some() {
        return e;
    }
    let mut e = e;
    // A deck may name no font.
    let font = d.fonts.get(1).filter(|f| !f.is_empty()).cloned().unwrap_or_else(|| "Arial".into());
    let line = e.kind == "shape" && (e.shape == "line" || e.shape == "arrow");
    let end = |size: f64, color: &str| Chars { size: if size > 0.0 { size as f32 } else { 18.0 }, bold: e.bold, italic: e.italic, color: color_in(d, color).unwrap_or(d.colors[0]), font: font.clone(), ..Chars::default() };
    let point = d.point as f32;
    let place = |v: &str, all: [&str; 3]| all.iter().position(|a| *a == v).unwrap_or(0) as u8;
    let inset = [7.2 * point, 3.6 * point, 7.2 * point, 3.6 * point];
    let mut m = More { src: NEW, slide: NEW, unit: NEW, alpha: 1.0, fill: color_in(d, &e.fill).map_or(Paint::None, Paint::Solid), ..More::default() };
    match e.kind.as_str() {
        "table" => {
            let (rows, cols) = (e.rows.len().max(1), e.rows.first().map_or(1, Vec::len).max(1));
            let edge = Line { color: d.colors[0], width: point, ..Line::default() };
            let mut cells = Vec::new();
            for (r, row) in e.rows.iter().enumerate() {
                cells.push(row.iter().map(|t| {
                    let head = r == 0 && e.header;
                    let mut look = end(e.size, if head { "light" } else { "auto" });
                    look.bold |= head;
                    let mut body = Body { paras: vec![Para { end: look, ..Para::default() }], inset, valign: 1, ..Body::default() };
                    body.retext(t);
                    let edges = [Some(edge.clone()), Some(edge.clone()), Some(edge.clone()), Some(edge.clone())];
                    Cell { body, fill: if head { Paint::Solid(d.colors[4]) } else { Paint::None }, edges, cols: 1, rows: 1, src: NEW, like: NEW, covered: false }
                }).collect());
            }
            m.fill = Paint::None;
            m.table = Some(Table { cols: vec![((e.w / cols as f64) as f32, NEW); cols], rows: vec![((e.h / rows as f64) as f32, NEW); rows], cells, style: None });
        }
        "image" => m.fill = Paint::None,
        _ if line => {
            m.geo = Geo::Preset(if e.shape == "arrow" { "straightConnector1" } else { "line" }.into(), Vec::new());
            m.fill = Paint::None;
            let tail = if e.shape == "arrow" { (Tip::Triangle, 3.0, 3.0) } else { (Tip::None, 3.0, 3.0) };
            m.line = Some(Line { color: color_in(d, &e.stroke).unwrap_or(d.colors[4]), width: e.stroke_width as f32, tail, ..Line::default() });
        }
        k => {
            if e.shape == "ellipse" {
                m.geo = Geo::Preset("ellipse".into(), Vec::new());
            }
            m.line = color_in(d, &e.stroke).filter(|_| k == "shape").map(|c| Line { color: c, width: e.stroke_width as f32, ..Line::default() });
            let text = k == "text";
            let look = end(e.size, if e.color.is_empty() { if text { "auto" } else { "light" } } else { &e.color });
            let (align, valign) = if text { (place(&e.align, ["left", "center", "right"]), place(&e.valign, ["top", "middle", "bottom"])) } else { (1, 1) };
            let mut body = Body { paras: vec![Para { end: look, align, ..Para::default() }], inset, valign, fit: if text { Fit::Grow } else { Fit::None }, ..Body::default() };
            body.retext(&e.text);
            m.body = Some(body);
        }
    }
    e.more = Some(Arc::new(m));
    e.behind = false;
    plain(&mut e);
    e
}

/// Moves object `i` one place up or down, with the group it is in: its new place.
pub fn order(v: &mut Vec<Element>, i: usize, up: bool) -> usize {
    // Neighbours of one group are one block.
    let key = |e: &Element| e.more.as_ref().filter(|m| m.src != NEW).map(|m| (m.slide, m.unit));
    let block = |v: &[Element], i: usize| {
        let k = key(&v[i]);
        let (mut a, mut b) = (i, i + 1);
        while k.is_some() && a > 0 && key(&v[a - 1]) == k {
            a -= 1;
        }
        while k.is_some() && b < v.len() && key(&v[b]) == k {
            b += 1;
        }
        (a, b)
    };
    if i >= v.len() {
        return i;
    }
    let (a, b) = block(v, i);
    if up && b < v.len() {
        let (_, c) = block(v, b);
        v[a..c].rotate_left(b - a);
        return i + c - b;
    }
    if !up && a > 0 {
        let (c, _) = block(v, a - 1);
        v[c..b].rotate_right(b - a);
        return i - (a - c);
    }
    i
}

/// A table drawn another size: its rows grow with it.
pub fn stretch_rows(e: &mut Element, by: f64) {
    let Some(m) = &mut e.more else { return };
    if m.table.is_none() || !by.is_finite() || by <= 0.0 {
        return;
    }
    if let Some(t) = &mut Arc::make_mut(m).table {
        t.rows.iter_mut().for_each(|r| r.0 *= by as f32);
    }
}

/// Puts row or column `at` in a table (before the one there), or takes it off.
pub fn table_edit(e: &mut Element, column: bool, at: usize, add: bool) {
    let Some(m) = &mut e.more else { return };
    let Some(t) = &mut Arc::make_mut(m).table else { return };
    if add {
        t.insert(column, at);
        if column {
            // The others make room.
            let k = t.cols.len() as f32;
            t.cols.iter_mut().for_each(|c| c.0 *= (k - 1.0) / k);
        }
    } else {
        t.remove(column, at);
    }
    plain(e);
}

/// Moves a slide to another layout: what stood where the old one put it follows.
pub fn relook(s: &mut crate::model::DeckSlide, d: &Design, to: usize) {
    let (Some(look), Some(more)) = (d.looks.get(to), s.more.clone()) else { return };
    if more.look == to {
        return;
    }
    let of = |e: &Element| e.more.as_ref().and_then(|m| m.holder.clone());
    let general = |k: &str| match k {
        "ctrTitle" => "title".to_string(),
        "subTitle" | "obj" | "tbl" | "chart" | "pic" | "dgm" | "media" | "clipArt" => "body".to_string(),
        k => k.to_string(),
    };
    let on = more.ground.as_ref().unwrap_or(&look.ground).color();
    let mut holders = look.holders.clone();
    for b in holders.iter_mut().filter_map(|h| Arc::make_mut(h.more.as_mut()?).body.as_mut()) {
        if let Some(on) = on {
            b.all(&|c| c.stand_on(on, d));
        }
    }
    let mut free: Vec<&Element> = holders.iter().collect();
    s.elements.retain_mut(|e| {
        let Some((kind, idx)) = of(e) else { return true };
        let find = |f: &dyn Fn(&(String, String)) -> bool| free.iter().position(|h| of(h).is_some_and(|h| f(&h)));
        let at = find(&|h| h.1 == idx && general(&h.0) == general(&kind)).or_else(|| find(&|h| general(&h.0) == general(&kind)));
        let Some(m) = &mut e.more else { return true };
        let empty = m.hint && m.body.as_ref().is_none_or(|b| b.text().is_empty());
        match at {
            Some(k) => {
                let h = free.remove(k);
                if empty {
                    let id = std::mem::take(&mut e.id);
                    *e = Element { id, ..h.clone() };
                } else if m.follows {
                    (e.x, e.y, e.w, e.h) = (h.x, h.y, h.w, h.h);
                }
                true
            }
            None => {
                // Nothing to follow there: it stays where it is.
                Arc::make_mut(m).follows = false;
                !empty
            }
        }
    });
    for h in free {
        s.elements.push(Element { id: crate::model::new_element_id(), ..h.clone() });
    }
    s.more = Some(Arc::new(SlideMore { look: to, ..SlideMore::clone(&more) }));
}

/// Above this the ground is light: the automatic color is the dark one.
const LIGHT: u32 = 61_000;

/// Whether dark text is the automatic one on it.
pub fn light(c: Rgba) -> bool {
    u32::from(c[0]) * 299 + u32::from(c[1]) * 587 + u32::from(c[2]) * 114 > LIGHT
}

impl Table {
    fn bare(c: &Cell) -> Cell {
        let mut c = Cell { src: NEW, like: if c.src == NEW { c.like } else { c.src }, cols: 1, rows: 1, covered: false, ..c.clone() };
        let n = c.body.text().len();
        c.body.replace(0, n, "");
        c
    }

    /// What the style gives every cell now.
    pub fn looks(&self) -> Vec<Vec<CellLook>> {
        let Some(s) = &self.style else { return Vec::new() };
        self.cells.iter().enumerate().map(|(r, row)| row.iter().enumerate().map(|(c, q)| s.look((r, c), (self.cells.len(), row.len()), (q.rows, q.cols))).collect()).collect()
    }

    /// After rows or columns came or went: `from` is the place in `was` a cell comes from.
    fn restyle(&mut self, was: &[Vec<CellLook>], from: impl Fn(usize, usize) -> (usize, usize)) {
        let now = self.looks();
        for (r, row) in now.iter().enumerate() {
            for (c, look) in row.iter().enumerate() {
                let (i, j) = from(r, c);
                if let Some(old) = was.get(i).and_then(|w| w.get(j)) {
                    self.cells[r][c].restyled(old, look);
                }
            }
        }
    }

    fn insert(&mut self, column: bool, at: usize) {
        let was = self.looks();
        self.widen(column, at);
        let n = if column { self.cols.len() } else { self.rows.len() };
        let at = at.min(n.saturating_sub(1));
        let back = |n: usize| if n < at { n } else { n.saturating_sub(1) };
        self.restyle(&was, |r, c| if column { (r, back(c)) } else { (back(r), c) });
    }

    fn remove(&mut self, column: bool, at: usize) {
        let (was, n) = (self.looks(), self.cols.len() + self.rows.len());
        self.narrow(column, at);
        if self.cols.len() + self.rows.len() < n {
            let on = |n: usize| if n < at { n } else { n + 1 };
            self.restyle(&was, |r, c| if column { (r, on(c)) } else { (on(r), c) });
        }
    }

    fn resize(&mut self, rows: usize, cols: usize) {
        let was = self.looks();
        self.cut(rows, cols);
        self.restyle(&was, |r, c| (r.min(was.len().saturating_sub(1)), c.min(was.first().map_or(0, |w| w.len().saturating_sub(1)))));
    }

    fn widen(&mut self, column: bool, at: usize) {
        let from = |n: usize| at.saturating_sub(1).min(n.saturating_sub(1));
        if column {
            let Some(w) = self.cols.get(from(self.cols.len())).map(|c| c.0) else { return };
            let at = at.min(self.cols.len());
            self.cols.insert(at, (w, NEW));
            for r in 0..self.cells.len() {
                let Some(like) = self.cells[r].get(at.saturating_sub(1)) else { continue };
                let mut c = Self::bare(like);
                // In the middle of a wide cell the new one belongs to it.
                if let Some((i, j)) = self.over(r, at).filter(|o| o.1 < at && at > 0 && o.1 + self.cells[o.0][o.1].cols > at) {
                    c.covered = true;
                    if i == r {
                        self.cells[i][j].cols += 1;
                    }
                }
                self.cells[r].insert(at, c);
            }
        } else {
            let Some(h) = self.rows.get(from(self.rows.len())).map(|r| r.0) else { return };
            let at = at.min(self.rows.len());
            let mut row: Vec<Cell> = self.cells[from(self.cells.len())].iter().map(Self::bare).collect();
            for (c, q) in row.iter_mut().enumerate() {
                if let Some((i, j)) = self.over(at, c).filter(|o| o.0 < at && o.0 + self.cells[o.0][o.1].rows > at) {
                    q.covered = true;
                    if j == c {
                        self.cells[i][j].rows += 1;
                    }
                }
            }
            self.rows.insert(at, (h, NEW));
            self.cells.insert(at, row);
        }
    }

    /// The cell that lies over the place `r`, `c`.
    pub fn over(&self, r: usize, c: usize) -> Option<(usize, usize)> {
        for i in (0..=r.min(self.cells.len().checked_sub(1)?)).rev() {
            for j in (0..=c.min(self.cells[i].len().checked_sub(1)?)).rev() {
                let q = &self.cells[i][j];
                if !q.covered && i + q.rows.max(1) > r && j + q.cols.max(1) > c {
                    return Some((i, j));
                }
            }
        }
        None
    }

    fn narrow(&mut self, column: bool, at: usize) {
        if (column && (self.cols.len() < 2 || at >= self.cols.len())) || (!column && (self.rows.len() < 2 || at >= self.rows.len())) {
            return;
        }
        // Wide cells lose a part; one that begins here goes on in the next place.
        let mut done = Vec::new();
        let n = if column { self.cells.len() } else { self.cols.len() };
        for k in 0..n {
            let (r, c) = if column { (k, at) } else { (at, k) };
            let Some(o) = self.over(r, c).filter(|o| !done.contains(o)) else { continue };
            done.push(o);
            let q = self.cells[o.0][o.1].clone();
            let span = if column { q.cols } else { q.rows };
            if span < 2 {
                continue;
            }
            let less = |q: &mut Cell| if column { q.cols -= 1 } else { q.rows -= 1 };
            let before = if column { o.1 } else { o.0 };
            if before < at {
                less(&mut self.cells[o.0][o.1]);
                continue;
            }
            let next = if column { (o.0, o.1 + 1) } else { (o.0 + 1, o.1) };
            if let Some(p) = self.cells.get_mut(next.0).and_then(|r| r.get_mut(next.1)) {
                let mut q = q;
                less(&mut q);
                (p.covered, p.cols, p.rows, p.body, p.fill) = (false, q.cols, q.rows, q.body, q.fill);
                (p.src, p.like) = (NEW, q.src);
            }
        }
        if column {
            let gone = self.cols.remove(at).0;
            let sum: f32 = self.cols.iter().map(|c| c.0).sum();
            if sum > 0.0 {
                self.cols.iter_mut().for_each(|c| c.0 *= (sum + gone) / sum);
            }
            self.cells.iter_mut().filter(|r| at < r.len()).for_each(|r| drop(r.remove(at)));
        } else {
            self.rows.remove(at);
            self.cells.remove(at);
        }
    }

    /// Adds or takes rows and columns at the end; new ones look like the last.
    fn cut(&mut self, rows: usize, cols: usize) {
        let (rows, cols) = (rows.max(1), cols.max(1));
        let bare = Self::bare;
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
            runs: p.iter().map(|(t, bold)| { n += 1; Run { text: t.to_string(), look: Chars { bold: *bold, ..Chars::default() }, src: n - 1, ..Run::default() } }).collect(),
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
    fn a_field_is_whole_or_text() {
        let mut b = body(&[&[("by ", false), ("Ann Lee", false), (".", false)]]);
        b.paras[0].runs[1].field = true;
        b.restyle(0, 6, &|c| c.bold = true);
        let v: Vec<(&str, bool, bool)> = b.paras[0].runs.iter().map(|r| (r.text.as_str(), r.look.bold, r.field)).collect();
        assert_eq!(v, [("by ", true, false), ("Ann Lee", true, true), (".", false, false)]);
        b.replace(6, 7, "\u{2022}");
        assert_eq!(b.text(), "by Ann\u{2022}Lee.");
        assert!(b.paras[0].runs.iter().all(|r| !r.field));
        // Never inside of a letter.
        b.restyle(7, 8, &|c| c.italic = true);
        assert_eq!(b.text(), "by Ann\u{2022}Lee.");
    }

    #[test]
    fn cells_have_the_style_of_their_place() {
        let mut st = TableStyle { on: [true, false, false, false, true, false], ..TableStyle::default() };
        let fill = |v: u8| Paint::Solid([v; 4]);
        st.parts[0].fill = Some(fill(1));
        st.parts[1].fill = Some(fill(2));
        (st.parts[8].fill, st.parts[8].bold) = (Some(fill(3)), Some(true));
        let line = Line { width: 2.0, ..Line::default() };
        st.parts[0].sides[4] = Some(Some(line.clone()));
        let cell = |f: Paint, b: bool| Cell { cols: 1, rows: 1, fill: f, body: body(&[&[("x", b)]]), ..Cell::default() };
        let mut t = Table { cols: vec![(50.0, 0)], rows: vec![(20.0, 0); 3], cells: vec![vec![cell(fill(3), true)], vec![cell(fill(2), false)], vec![cell(fill(9), true)]], style: Some(Arc::new(st)) };
        for (r, l) in t.looks().into_iter().enumerate() {
            t.cells[r][0].edges = l[0].edges.clone();
        }
        assert_eq!((t.cells[0][0].edges[3].as_ref(), t.cells[2][0].edges[3].as_ref()), (Some(&line), None));
        t.insert(false, 1);
        let look = |t: &Table| t.cells.iter().map(|r| (r[0].fill.clone(), r[0].body.paras[0].runs.first().map_or(r[0].body.paras[0].end.bold, |c| c.look.bold))).collect::<Vec<_>>();
        // The new row is no head; the bands move on; what a cell has of its own stays.
        assert_eq!(look(&t), [(fill(3), true), (fill(2), false), (fill(1), false), (fill(9), true)]);
        assert_eq!(t.cells[1][0].edges[2], Some(line));
        t.remove(false, 0);
        assert_eq!(look(&t), [(fill(3), true), (fill(2), false), (fill(9), true)]);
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
    fn rows_and_columns_come_and_go() {
        let cell = |t: &str| Cell { body: body(&[&[(t, false)]]), cols: 1, rows: 1, ..Cell::default() };
        let mut wide = cell("a");
        wide.cols = 2;
        let under = Cell { covered: true, ..cell("") };
        let mut t = Table { cols: vec![(50.0, 0); 3], rows: vec![(20.0, 0); 2], cells: vec![vec![wide, under, cell("c")], vec![cell("d"), cell("e"), cell("f")]], style: None };
        t.insert(true, 1);
        assert_eq!((t.cells[0][0].cols, t.cells[0][1].covered, t.cells[1][1].covered, t.cells[1].len()), (3, true, false, 4));
        t.remove(true, 1);
        assert_eq!((t.cells[0][0].cols, t.cells[0].len()), (2, 3));
        t.remove(true, 0);
        assert_eq!((t.cells[0][0].body.text(), t.cells[0][0].cols, t.cells[0][0].covered, t.cells[1][0].body.text()), ("a".into(), 1, false, "e".into()));
        t.insert(false, 1);
        assert_eq!((t.cells.len(), t.cells[1][0].body.text(), t.cells[2][0].body.text()), (3, String::new(), "e".into()));
        t.remove(false, 0);
        assert_eq!((t.rows.len(), t.cells[1][1].body.text()), (2, "f".into()));
    }

    #[test]
    fn new_objects_take_the_colors_of_the_deck() {
        let mut d = Design { point: 1.0, fonts: ["T".into(), "B".into()], ..Design::default() };
        d.colors[4] = [9, 8, 7, 255];
        let e = crate::model::canonical_element(Element { kind: "shape".into(), shape: "arrow".into(), ..Element::default() }).unwrap();
        let e = adopt(e, &d);
        let m = e.more.as_ref().unwrap();
        assert_eq!((m.line.as_ref().unwrap().color, m.line.as_ref().unwrap().tail.0, m.src), ([9, 8, 7, 255], Tip::Triangle, NEW));
        let e = crate::model::canonical_element(Element { kind: "table".into(), rows: vec![vec!["a".into(), "b".into()], vec!["c".into(), "d".into()]], ..Element::default() }).unwrap();
        let e = adopt(e, &d);
        assert_eq!((e.rows[1][1].as_str(), e.more.as_ref().unwrap().table.as_ref().unwrap().cells[0][0].fill.clone()), ("d", Paint::Solid([9, 8, 7, 255])));
    }

    #[test]
    fn another_layout_takes_the_text_along() {
        use crate::model::DeckSlide;
        let holder = |k: &str, i: &str, x: f64, t: &str| {
            let b = Body { paras: vec![Para { runs: if t.is_empty() { vec![] } else { vec![Run { text: t.into(), ..Run::default() }] }, ..Para::default() }], ..Body::default() };
            let mut e = Element { kind: "text".into(), x, w: 10.0, h: 10.0, more: Some(Arc::new(More { holder: Some((k.into(), i.into())), follows: true, hint: t.is_empty(), body: Some(b), ..More::default() })), ..Element::default() };
            plain(&mut e);
            e
        };
        let looks = vec![Look { holders: vec![holder("title", "0", 0.0, ""), holder("body", "1", 0.0, ""), holder("body", "2", 5.0, "")], ..Look::default() }, Look { holders: vec![holder("ctrTitle", "0", 7.0, ""), holder("subTitle", "1", 9.0, "")], ..Look::default() }];
        let d = Design { looks, ..Design::default() };
        let mut s = DeckSlide { more: Some(Arc::new(SlideMore::default())), elements: vec![holder("title", "0", 0.0, "Hi"), holder("body", "1", 0.0, ""), holder("body", "2", 5.0, "Two")], ..DeckSlide::blank() };
        relook(&mut s, &d, 1);
        let got: Vec<(f64, &str)> = s.elements.iter().map(|e| (e.x, e.text.as_str())).collect();
        assert_eq!(got, [(7.0, "Hi"), (9.0, ""), (5.0, "Two")]);
        assert_eq!(s.more.unwrap().look, 1);
    }

    #[test]
    fn tables_grow_like_their_last_row() {
        let cell = |t: &str| Cell { body: body(&[&[(t, true)]]), cols: 1, rows: 1, ..Cell::default() };
        let t = Table { cols: vec![(50.0, 0), (50.0, 1)], rows: vec![(20.0, 0)], cells: vec![vec![cell("a"), cell("b")]], style: None };
        let mut e = Element { kind: "table".into(), more: Some(Arc::new(More { table: Some(t), ..More::default() })), ..Element::default() };
        plain(&mut e);
        e.rows.push(vec!["c".into(), String::new()]);
        settle(&mut e);
        let m = e.more.unwrap();
        let t = m.table.as_ref().unwrap();
        assert_eq!((t.rows.len(), t.rows[1].1, t.cells[1][0].body.text().as_str(), t.cells[1][0].body.look_at(0).bold), (2, NEW, "c", true));
    }

    #[test]
    fn text_for_a_covered_cell_is_seen() {
        let cell = |t: &str| Cell { body: body(&[&[(t, false)]]), cols: 1, rows: 1, ..Cell::default() };
        let row = vec![Cell { cols: 2, ..cell("a") }, Cell { covered: true, ..cell("") }, cell("c")];
        let t = Table { cols: vec![(50.0, 0); 3], rows: vec![(20.0, 0)], cells: vec![row], style: None };
        let mut e = Element { kind: "table".into(), more: Some(Arc::new(More { table: Some(t), ..More::default() })), ..Element::default() };
        plain(&mut e);
        e.rows[0][1] = "b".into();
        settle(&mut e);
        assert_eq!(e.rows, [["a\nb", "", "c"]]);
    }
}
