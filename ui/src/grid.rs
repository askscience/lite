//! A virtualized cell grid (LiteAura's Calc grid): column letters and row numbers,
//! frozen rows and columns, a selection, edges to drag, scrolling both ways at a
//! zoom. The grid holds sizes and places only; the app paints the cells that show
//! through a closure. Rows and columns count from 0.
//!
//! Panes are painted back to front with an opaque ground, then the headers, so a
//! cell cut by an edge needs no layer of its own.

use std::ops::Range;

use resvg::tiny_skia::Color;

use crate::access::{self, Info, Role};
use crate::canvas::{fill_rect, fill_rrect, Canvas};
use crate::color::{fade, over};
use crate::scroll::Scroll;
use crate::text::{Text, Weight};
use crate::{inside, theme, R};

/// The headers, before the zoom.
const HEAD_W: f32 = 44.0;
const HEAD_H: f32 = 24.0;
/// How close to an edge between two headers the pointer grabs it.
const GRAB: f32 = 4.0;
/// How close to the selection's corner.
const HANDLE: f32 = 7.0;

/// Cells of one size, side by side.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    first: usize,
    at: f64,
    size: f64,
}

/// Cells in line: where each starts. Kept as runs of one size, so a sheet of a million
/// rows costs what is special in it; far down single precision would not do.
#[derive(Clone, Default)]
pub struct Axis {
    len: usize,
    end: f64,
    runs: Vec<Run>,
}

impl Axis {
    /// `n` cells of `size`, but for those in `other` (number and size, in order); a hidden
    /// one is 0.
    pub fn new(n: usize, size: f32, other: impl IntoIterator<Item = (usize, f32)>) -> Axis {
        let mut a = Axis::default();
        for (i, s) in other {
            if i < a.len || i >= n {
                continue;
            }
            a.add(i - a.len, size);
            a.add(1, s);
        }
        a.add(n - a.len, size);
        a
    }

    fn add(&mut self, n: usize, size: f32) {
        let size = f64::from(size.max(0.0));
        if n > 0 && self.runs.last().is_none_or(|r| r.size != size) {
            self.runs.push(Run { first: self.len, at: self.end, size });
        }
        self.len += n;
        self.end += size * n as f64;
    }

    /// The same with cell `i` of another size.
    pub fn resized(&self, i: usize, size: f32) -> Axis {
        let mut a = Axis::default();
        for (k, r) in self.runs.iter().enumerate() {
            let next = self.runs.get(k + 1).map_or(self.len, |n| n.first);
            if (r.first..next).contains(&i) {
                a.add(i - r.first, r.size as f32);
                a.add(1, size);
                a.add(next - i - 1, r.size as f32);
            } else {
                a.add(next - r.first, r.size as f32);
            }
        }
        a
    }

    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn start(&self, i: usize) -> f64 {
        if i >= self.len {
            return self.end;
        }
        self.run(i).map_or(0.0, |r| r.at + r.size * (i - r.first) as f64)
    }
    fn run(&self, i: usize) -> Option<&Run> {
        self.runs[..self.runs.partition_point(|r| r.first <= i)].last()
    }
    pub fn size(&self, i: usize) -> f32 {
        if i < self.len { self.run(i).map_or(0.0, |r| r.size as f32) } else { 0.0 }
    }
    pub fn end(&self) -> f64 {
        self.end
    }
    /// Every cell is as large as the others.
    pub fn even(&self) -> bool {
        self.runs.len() < 2
    }
    /// The cell at `x` (the last one that is not hidden when several start there).
    pub fn at(&self, x: f64) -> usize {
        let k = self.runs.partition_point(|r| r.at <= x).saturating_sub(1);
        let Some(r) = self.runs.get(k) else { return 0 };
        let next = self.runs.get(k + 1).map_or(self.len, |n| n.first);
        let n = if r.size > 0.0 { ((x - r.at) / r.size).max(0.0) as usize } else { next - r.first - 1 };
        (r.first + n).min(next - 1)
    }
}

/// A block of cells, both ends in it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Block {
    pub r0: usize,
    pub c0: usize,
    pub r1: usize,
    pub c1: usize,
}

impl Block {
    pub fn of(a: (usize, usize), b: (usize, usize)) -> Block {
        Block { r0: a.0.min(b.0), c0: a.1.min(b.1), r1: a.0.max(b.0), c1: a.1.max(b.1) }
    }
    pub fn contains(&self, r: usize, c: usize) -> bool {
        (self.r0..=self.r1).contains(&r) && (self.c0..=self.c1).contains(&c)
    }
    /// Whether the two have a cell in common.
    pub fn meets(&self, o: &Block) -> bool {
        self.r0 <= o.r1 && o.r0 <= self.r1 && self.c0 <= o.c1 && o.c0 <= self.c1
    }
    pub fn is_cell(&self) -> bool {
        self.r0 == self.r1 && self.c0 == self.c1
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Cell(usize, usize),
    Col(usize),
    Row(usize),
    Corner,
    /// The right edge of a column, the bottom edge of a row: a drag resizes it.
    ColEdge(usize),
    RowEdge(usize),
}

#[derive(Default)]
pub struct Grid {
    pub cols: Axis,
    pub rows: Axis,
    /// Frozen rows and columns.
    pub frozen: (usize, usize),
    pub zoom: f32,
    /// The selection has a corner to drag, to fill the cells next to it.
    pub handle: bool,
    /// The cells such a drag would fill, outlined.
    pub target: Option<Block>,
    /// Cells shown as one: the first of each holds what shows.
    pub merged: Vec<Block>,
    /// The first column is on the right, and the others follow to the left.
    pub leftward: bool,
    /// No lines between the cells.
    pub plain: bool,
    /// No headers with the names of the columns and rows.
    pub bare: bool,
    /// Its bars stand elsewhere.
    pub barless: bool,
    view: R,
    x: Scroll,
    y: Scroll,
    /// What of the wheel was less than a row ([`Grid::scroll_rows`]).
    owed: f32,
}

/// The colors of the sheet, which follow the theme.
pub struct Colors {
    pub ground: Color,
    pub ink: Color,
    pub muted: Color,
    pub line: Color,
    pub head: Color,
    pub accent: Color,
}

impl Colors {
    pub fn current() -> Colors {
        let th = theme::current();
        let ink = th.color("palette.text");
        let p = th.color("palette.panel");
        let ground = Color::from_rgba(p.red(), p.green(), p.blue(), 1.0).unwrap_or(p);
        Colors { ground, ink, muted: th.color("palette.muted"), line: over(ground, fade(ink, 0.13)), head: over(ground, fade(ink, 0.05)), accent: th.color("palette.accent") }
    }
}

impl Grid {
    pub fn new() -> Grid {
        Grid { zoom: 1.0, ..Grid::default() }
    }

    /// Places the grid; call it again when sizes, zoom or frozen cells change.
    pub fn layout(&mut self, view: R) {
        self.view = view;
        let z = self.zoom;
        let (fx, fy) = self.frozen_size();
        // Room after the last cell, so its edge can be dragged.
        self.x.layout((self.cols.end() * f64::from(z)) as f32 - fx + 60.0, (view.2 - self.heads().0 - fx).max(1.0));
        self.y.layout((self.rows.end() * f64::from(z)) as f32 - fy + 60.0, (view.3 - self.heads().1 - fy).max(1.0));
    }

    pub fn view(&self) -> R {
        self.view
    }

    fn frozen_size(&self) -> (f32, f32) {
        ((self.cols.start(self.frozen.1) * f64::from(self.zoom)) as f32, (self.rows.start(self.frozen.0) * f64::from(self.zoom)) as f32)
    }

    /// The width of the headers of the rows and the height of those of the columns, on screen.
    pub fn heads(&self) -> (f32, f32) {
        if self.bare { (0.0, 0.0) } else { (HEAD_W * self.zoom, HEAD_H * self.zoom) }
    }

    /// Where the cells begin on screen.
    fn origin(&self) -> (f32, f32) {
        (self.view.0 + self.heads().0.round(), self.view.1 + self.heads().1.round())
    }

    fn col_x(&self, c: usize) -> f32 {
        let x = self.cols.start(c) * f64::from(self.zoom);
        self.origin().0 + if c < self.frozen.1 { x } else { x - f64::from(self.x.offset()) } as f32
    }

    fn row_y(&self, r: usize) -> f32 {
        let y = self.rows.start(r) * f64::from(self.zoom);
        self.origin().1 + if r < self.frozen.0 { y } else { y - f64::from(self.y.offset()) } as f32
    }

    /// Where a rectangle is on a sheet that runs to the left: everything here is reckoned to
    /// the right, and turned as it goes to the screen or comes from it.
    pub fn turned(&self, r: R) -> R {
        if self.leftward { (2.0 * self.view.0 + self.view.2 - r.0 - r.2, r.1, r.2, r.3) } else { r }
    }

    /// A cell on screen, scrolled or not.
    pub fn cell(&self, r: usize, c: usize) -> R {
        self.turned(self.rightward(r, c))
    }

    fn rightward(&self, r: usize, c: usize) -> R {
        let (x, y) = (self.col_x(c).round(), self.row_y(r).round());
        let (x1, y1) = (self.edge(self.col_x(c), self.cols.size(c)), self.edge(self.row_y(r), self.rows.size(r)));
        (x, y, x1 - x, y1 - y)
    }

    fn edge(&self, at: f32, size: f32) -> f32 {
        (at + size * self.zoom).round()
    }

    /// The merged cells (r, c) is one of.
    pub fn merged_at(&self, r: usize, c: usize) -> Option<Block> {
        self.merged.iter().find(|m| m.contains(r, c)).copied()
    }

    /// The cell that holds what shows at (r, c).
    pub fn holder(&self, r: usize, c: usize) -> (usize, usize) {
        self.merged_at(r, c).map_or((r, c), |m| (m.r0, m.c0))
    }

    /// A cell on screen, with those merged with it.
    pub fn whole(&self, r: usize, c: usize) -> R {
        self.merged_at(r, c).map_or_else(|| self.cell(r, c), |m| self.block(m))
    }

    /// `b` with the rest of the merged cells it cuts.
    pub fn spread(&self, mut b: Block) -> Block {
        loop {
            let was = b;
            for m in self.merged.iter().filter(|m| m.meets(&was)) {
                b = Block { r0: b.r0.min(m.r0), c0: b.c0.min(m.c0), r1: b.r1.max(m.r1), c1: b.c1.max(m.c1) };
            }
            if b == was {
                return b;
            }
        }
    }

    pub fn block(&self, b: Block) -> R {
        self.turned(self.block_rightward(b))
    }

    fn block_rightward(&self, b: Block) -> R {
        let (p, q) = (self.rightward(b.r0, b.c0), self.rightward(b.r1, b.c1));
        (p.0, p.1, q.0 + q.2 - p.0, q.1 + q.3 - p.1)
    }

    /// The part of `b` on screen, headers and frozen cells aside, to repaint it.
    pub fn shown(&self, b: Block) -> Option<R> {
        let r = self.block(b);
        crate::pages::cut((r.0 - 5.0, r.1 - 5.0, r.2 + 10.0, r.3 + 10.0), self.view)
    }

    /// Whether (x, y) is on the corner of `sel` that fills cells when dragged.
    pub fn on_handle(&self, sel: Block, x: f32, y: f32) -> bool {
        if !self.handle {
            return false;
        }
        let ((ox, oy), (fx, fy)) = (self.origin(), self.frozen_size());
        let x = self.turned((x, 0.0, 0.0, 0.0)).0;
        let r = self.block_rightward(if sel.is_cell() { self.merged_at(sel.r0, sel.c0).unwrap_or(sel) } else { sel });
        let (hx, hy) = (r.0 + r.2 - 1.0, r.1 + r.3 - 1.0);
        // Not when it is under the headers or the frozen cells.
        let free = (sel.c1 < self.frozen.1 || hx >= ox + fx) && (sel.r1 < self.frozen.0 || hy >= oy + fy) && hx > ox && hy > oy;
        free && (x - hx).abs() <= HANDLE && (y - hy).abs() <= HANDLE
    }

    /// A place on the sheet (unzoomed pixels) on screen, for what floats over it.
    pub fn place(&self, r: usize, c: usize, w: f32, h: f32) -> R {
        let (x, y) = (self.col_x(c), self.row_y(r));
        self.turned((x.round(), y.round(), (w * self.zoom).round(), (h * self.zoom).round()))
    }

    /// A place `at` from where the cells begin, scrolled by `off`, on the sheet.
    fn sheet_at(&self, at: f32, off: f32) -> f64 {
        (f64::from(at) + f64::from(off)) / f64::from(self.zoom)
    }

    /// The scrolled cells in view.
    pub fn visible(&self) -> (Range<usize>, Range<usize>) {
        let (fx, fy) = self.frozen_size();
        let z = self.zoom;
        let (x, y) = (self.sheet_at(fx, self.x.offset()), self.sheet_at(fy, self.y.offset()));
        let w = f64::from((self.view.2 - self.heads().0 - fx).max(0.0) / z);
        let h = f64::from((self.view.3 - self.heads().1 - fy).max(0.0) / z);
        let c = self.cols.at(x).max(self.frozen.1)..(self.cols.at(x + w) + 1).min(self.cols.len());
        let r = self.rows.at(y).max(self.frozen.0)..(self.rows.at(y + h) + 1).min(self.rows.len());
        (r, c)
    }

    /// How many rows fit, for Page Down.
    pub fn page_rows(&self) -> usize {
        self.visible().0.len().saturating_sub(2).max(1)
    }

    pub fn at(&self, x: f32, y: f32) -> Option<Hit> {
        if !inside(self.view, x, y) || self.cols.is_empty() || self.rows.is_empty() {
            return None;
        }
        let x = self.turned((x, 0.0, 0.0, 0.0)).0;
        let (ox, oy) = self.origin();
        let (fx, fy) = self.frozen_size();
        let z = self.zoom;
        let sx = self.sheet_at(x - ox, if x - ox < fx { 0.0 } else { self.x.offset() });
        let sy = self.sheet_at(y - oy, if y - oy < fy { 0.0 } else { self.y.offset() });
        let (c, r) = (self.cols.at(sx), self.rows.at(sy));
        let grab = f64::from(GRAB / z);
        match (x < ox, y < oy) {
            (true, true) => Some(Hit::Corner),
            (false, true) => {
                if sx > self.cols.end() + grab {
                    return None;
                }
                if self.cols.start(c + 1) - sx < grab {
                    return Some(Hit::ColEdge(c));
                }
                if c > 0 && sx - self.cols.start(c) < grab {
                    return Some(Hit::ColEdge(c - 1));
                }
                Some(Hit::Col(c))
            }
            (true, false) => {
                if sy > self.rows.end() + grab {
                    return None;
                }
                if self.rows.start(r + 1) - sy < grab {
                    return Some(Hit::RowEdge(r));
                }
                if r > 0 && sy - self.rows.start(r) < grab {
                    return Some(Hit::RowEdge(r - 1));
                }
                Some(Hit::Row(r))
            }
            _ => (sx <= self.cols.end() && sy <= self.rows.end()).then(|| {
                let (r, c) = self.holder(r, c);
                Hit::Cell(r, c)
            }),
        }
    }

    /// The nearest cell, for a drag past the edges.
    pub fn nearest(&self, x: f32, y: f32) -> (usize, usize) {
        let (ox, oy) = self.origin();
        let v = self.view;
        let x = self.turned((x, 0.0, 0.0, 0.0)).0;
        let (x, y) = (x.clamp(ox, (v.0 + v.2 - 1.0).max(ox)), y.clamp(oy, (v.1 + v.3 - 1.0).max(oy)));
        let (fx, fy) = self.frozen_size();
        let sx = self.sheet_at(x - ox, if x - ox < fx { 0.0 } else { self.x.offset() });
        let sy = self.sheet_at(y - oy, if y - oy < fy { 0.0 } else { self.y.offset() });
        (self.rows.at(sy), self.cols.at(sx))
    }

    pub fn scroll_by(&mut self, dx: f32, dy: f32) -> bool {
        let a = dx != 0.0 && self.x.by(dx);
        let b = dy != 0.0 && self.y.by(dy);
        a || b
    }

    /// The wheel over a table without headers: it always stands on a whole row, and what is
    /// less than a row is kept for the next time.
    pub fn scroll_rows(&mut self, dx: f32, dy: f32) -> bool {
        let (z, (_, fy)) = (f64::from(self.zoom), self.frozen_size());
        let from = self.y.target();
        let want = (from + self.owed + dy).max(0.0);
        let top = |r: usize| (self.rows.start(r) * z) as f32 - fy;
        let r = self.rows.at(f64::from(want + fy) / z);
        let to = if r + 1 < self.rows.len() && top(r + 1) - want < want - top(r) { top(r + 1) } else { top(r) };
        self.owed = want - to;
        let a = dx != 0.0 && self.x.by(dx);
        let b = to != from && self.y.by(to - from);
        a || b
    }

    /// Where the last whole row in view ends, when one is cut after it.
    pub fn cut(&self) -> Option<f32> {
        let low = self.view.1 + self.view.3;
        let rows = self.visible().0;
        rows.rev().take(3).map(|r| self.cell(r, 0)).filter(|c| c.1 + c.3 > low + 0.5 && c.1 < low && c.1 > self.view.1 + 1.0).map(|c| c.1).reduce(f32::min)
    }

    pub fn offset(&self) -> (f32, f32) {
        (self.x.offset(), self.y.offset())
    }

    pub fn jump(&mut self, x: f32, y: f32) {
        self.x.jump(x);
        self.y.jump(y);
    }

    /// Scrolls until the cell shows whole.
    pub fn reveal(&mut self, r: usize, c: usize) -> bool {
        let (fx, fy) = self.frozen_size();
        let z = self.zoom;
        let mut moved = false;
        if c >= self.frozen.1 {
            let x = (self.cols.start(c) * f64::from(z)) as f32 - fx;
            moved |= self.x.reveal_page(x, x + self.cols.size(c) * z);
        }
        if r >= self.frozen.0 {
            let y = (self.rows.start(r) * f64::from(z)) as f32 - fy;
            moved |= self.y.reveal_page(y, y + self.rows.size(r) * z);
        }
        moved
    }

    pub fn running(&self) -> bool {
        self.x.running() || self.y.running()
    }

    /// The part that goes up and down, with the headers of its rows.
    fn pane(&self) -> R {
        let v = self.view;
        // With the line under what is above it: a row that ends there draws on it too.
        let y = self.origin().1 + self.frozen_size().1.ceil() - 1.0;
        (v.0, y, v.2, (v.1 + v.3 - y).max(0.0))
    }

    /// Repaints after a scroll, moving the pixels that are there where it went up or down
    /// ([`crate::app::Cx::mark_scroll`]). `sideways`: it goes to the side as well, by an
    /// event. Call it with every tick too.
    pub fn mark_scrolled<A: crate::app::App>(&self, cx: &mut crate::app::Cx<A>, id: crate::app::Id, sideways: bool) {
        if sideways || self.x.running() {
            cx.mark_area(id, self.view);
        } else {
            cx.mark_scroll(id, self.pane(), &self.y);
        }
    }

    /// Paints the grid: `cell` each visible cell (its ground is there already), then
    /// `over` what floats on the scrolled cells (charts), the selection `sel` with
    /// its active cell, the headers.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, k: &Colors, sel: Block, active: (usize, usize), mut cell: impl FnMut(&mut Canvas, &mut Text, usize, usize, R), over_cells: impl FnOnce(&mut Canvas, &mut Text), name: impl Fn(usize) -> String) {
        let v = self.view;
        if !cv.visible(v.0, v.1, v.2, v.3) {
            return;
        }
        access::add(cv, v, || Info::new(Role::Area, ""));
        // Cells have the sizes of the document and its zoom, not the interface's.
        let _page = theme::unscaled();
        let (rows, cols) = self.visible();
        let (fr, fc) = self.frozen;
        let mut over_cells = Some(over_cells);
        let panes = [(rows.clone(), cols.clone()), (0..fr, cols.clone()), (rows.clone(), 0..fc), (0..fr, 0..fc)];
        let (ox, oy) = self.origin();
        let (fx, fy) = self.frozen_size();
        for (i, (rs, cs)) in panes.iter().enumerate() {
            if i > 0 && (rs.is_empty() || cs.is_empty()) {
                continue;
            }
            let area = match i {
                0 => v,
                1 => (ox, oy, v.0 + v.2 - ox, fy),
                2 => (ox, oy, fx, v.1 + v.3 - oy),
                _ => (ox, oy, fx, fy),
            };
            let rule = |cv: &mut Canvas, x: f32, y: f32, w: f32, h: f32| {
                let r = self.turned((x, y, w, h));
                if !self.plain {
                    fill_rect(cv, r.0, r.1, r.2, r.3, k.line);
                }
            };
            let ground = self.turned(area);
            fill_rect(cv, ground.0, ground.1, ground.2, ground.3, k.ground);
            let end = self.rightward(rs.end.max(1) - 1, cs.end.max(1) - 1);
            let (x1, y1) = (end.0 + end.2, end.1 + end.3);
            for r in rs.clone() {
                let y = self.cell(r, cs.start);
                if y.3 <= 0.0 {
                    continue;
                }
                rule(cv, area.0, y.1 + y.3 - 1.0, (x1 - area.0).max(0.0), 1.0);
            }
            for c in cs.clone() {
                let x = self.rightward(rs.start, c);
                if x.2 > 0.0 {
                    rule(cv, x.0 + x.2 - 1.0, area.1, 1.0, (y1 - area.1).max(0.0));
                }
            }
            let here = Block { r0: rs.start, c0: cs.start, r1: rs.end.max(1) - 1, c1: cs.end.max(1) - 1 };
            let merged: Vec<Block> = self.merged.iter().filter(|m| m.meets(&here)).copied().collect();
            for r in rs.clone() {
                let y = self.cell(r, cs.start);
                if y.3 <= 0.0 || !cv.visible(v.0, y.1 - 1.0, v.2, y.3 + 2.0) {
                    continue;
                }
                for c in cs.clone() {
                    let q = self.cell(r, c);
                    if q.2 > 0.0 && !merged.iter().any(|m| m.contains(r, c)) {
                        cell(cv, text, r, c, q);
                    }
                }
            }
            for m in merged {
                let q = self.block(m);
                if q.2 > 0.0 && q.3 > 0.0 && cv.visible(q.0, q.1, q.2, q.3) {
                    fill_rect(cv, q.0, q.1, q.2 - 1.0, q.3 - 1.0, k.ground);
                    cell(cv, text, m.r0, m.c0, q);
                }
            }
            if i == 0 {
                self.selection(cv, k, sel, active);
                if let Some(f) = over_cells.take() {
                    f(cv, text);
                }
            } else if sel.r0 < fr || sel.c0 < fc {
                self.selection(cv, k, sel, active);
            }
        }
        if fr > 0 {
            let r = self.turned((ox, oy + fy.round() - 1.0, v.0 + v.2 - ox, 1.0));
            fill_rect(cv, r.0, r.1, r.2, r.3, fade(k.ink, 0.35));
        }
        if fc > 0 {
            let r = self.turned((ox + fx.round() - 1.0, oy, 1.0, v.1 + v.3 - oy));
            fill_rect(cv, r.0, r.1, r.2, r.3, fade(k.ink, 0.35));
        }
        if !self.bare {
            self.headers(cv, text, k, sel, (rows, cols), name);
        }
        self.bars(cv);
    }

    fn selection(&self, cv: &mut Canvas, k: &Colors, sel: Block, active: (usize, usize)) {
        let r = if sel.is_cell() { self.whole(sel.r0, sel.c0) } else { self.block(sel) };
        let whole = self.whole(active.0, active.1);
        let line = |cv: &mut Canvas, r: R, w: f32| {
            fill_rect(cv, r.0 - 1.0, r.1 - 1.0, r.2 + 1.0, w, k.accent);
            fill_rect(cv, r.0 - 1.0, r.1 + r.3 - w, r.2 + 1.0, w, k.accent);
            fill_rect(cv, r.0 - 1.0, r.1 - 1.0, w, r.3 + 1.0, k.accent);
            fill_rect(cv, r.0 + r.2 - w, r.1 - 1.0, w, r.3 + 1.0, k.accent);
        };
        if !sel.is_cell() {
            // The tint, but not on the active cell.
            let a = whole;
            let c = fade(k.accent, 0.14);
            fill_rect(cv, r.0, r.1, r.2, a.1 - r.1, c);
            fill_rect(cv, r.0, a.1 + a.3, r.2, r.1 + r.3 - a.1 - a.3, c);
            fill_rect(cv, r.0, a.1, a.0 - r.0, a.3, c);
            fill_rect(cv, a.0 + a.2, a.1, r.0 + r.2 - a.0 - a.2, a.3, c);
            line(cv, r, 1.0);
        }
        line(cv, whole, 2.0);
        if let Some(t) = self.target {
            line(cv, self.block(t), 2.0);
        } else if self.handle {
            let (x, y) = (if self.leftward { r.0 } else { r.0 + r.2 - 1.0 }, r.1 + r.3 - 1.0);
            fill_rect(cv, x - 4.0, y - 4.0, 8.0, 8.0, k.ground);
            fill_rect(cv, x - 3.0, y - 3.0, 6.0, 6.0, k.accent);
        }
    }

    fn headers(&self, cv: &mut Canvas, text: &mut Text, k: &Colors, sel: Block, (rows, cols): (Range<usize>, Range<usize>), name: impl Fn(usize) -> String) {
        let v = self.view;
        let (ox, oy) = self.origin();
        let size = (11.5 * self.zoom).clamp(9.0, 18.0);
        let fill = |cv: &mut Canvas, x: f32, y: f32, w: f32, h: f32, c: Color| {
            let r = self.turned((x, y, w, h));
            fill_rect(cv, r.0, r.1, r.2, r.3, c);
        };
        let on = over(k.head, fade(k.accent, 0.22));
        if cv.visible(v.0, v.1, v.2, oy - v.1) {
            fill(cv, v.0, v.1, v.2, oy - v.1, k.head);
            for part in [cols, 0..self.frozen.1] {
                for c in part {
                    let q = self.rightward(0, c);
                    if q.2 <= 0.0 || q.0 + q.2 < ox {
                        continue;
                    }
                    let picked = (sel.c0..=sel.c1).contains(&c);
                    fill(cv, q.0, v.1, q.2, oy - v.1, if picked { on } else { k.head });
                    fill(cv, q.0 + q.2 - 1.0, v.1, 1.0, oy - v.1, k.line);
                    text.draw_center(cv, &name(c), self.turned(q).0 + q.2 / 2.0, (v.1 + (oy - v.1) / 2.0 + size * 0.36).round(), size, Weight::Regular, if picked { k.ink } else { k.muted });
                }
            }
            fill(cv, v.0, oy - 1.0, v.2, 1.0, k.line);
        }
        let side = self.turned((v.0, v.1, ox - v.0, v.3));
        if cv.visible(side.0, side.1, side.2, side.3) {
            fill(cv, v.0, oy, ox - v.0, v.1 + v.3 - oy, k.head);
            for part in [rows, 0..self.frozen.0] {
                for r in part {
                    let q = self.rightward(r, 0);
                    if q.3 <= 0.0 || q.1 + q.3 < oy {
                        continue;
                    }
                    let picked = (sel.r0..=sel.r1).contains(&r);
                    fill(cv, v.0, q.1, ox - v.0, q.3, if picked { on } else { k.head });
                    fill(cv, v.0, q.1 + q.3 - 1.0, ox - v.0, 1.0, k.line);
                    let mut buf = [0u8; 8];
                    let s = digits(r + 1, &mut buf);
                    text.draw_center(cv, s, side.0 + side.2 / 2.0, (q.1 + q.3 / 2.0 + size * 0.36).round(), size, Weight::Regular, if picked { k.ink } else { k.muted });
                }
            }
            fill(cv, ox - 1.0, v.1, 1.0, v.3, k.line);
        }
        // The corner over both.
        fill(cv, v.0, v.1, ox - v.0 - 1.0, oy - v.1 - 1.0, k.head);
    }

    fn bars(&self, cv: &mut Canvas) {
        let v = self.view;
        let pane = self.pane();
        self.y.pane(cv, pane);
        if self.barless {
            return;
        }
        crate::slide::fixed(cv, (pane.0, pane.1, pane.2, 1.0), false);
        self.y.paint_bar(cv, (v.0, self.origin().1, v.2, v.1 + v.3 - self.origin().1));
        let (ox, _) = self.origin();
        let room = v.0 + v.2 - ox;
        let whole = (self.cols.end() * f64::from(self.zoom)) as f32 + 60.0;
        if whole > room && self.x.scrolls() {
            let w = (room * room / whole).max(28.0);
            let at = ox + (room - w) * (self.x.offset() / (whole - room).max(1.0)).clamp(0.0, 1.0);
            let at = self.turned((at, 0.0, w, 0.0)).0;
            crate::slide::fixed(cv, (v.0, v.1 + v.3 - 5.0, v.2, 5.0), false);
            fill_rrect(cv, at, v.1 + v.3 - 5.0, w, 3.0, 1.5, fade(theme::current().color("palette.text"), 0.28));
        }
    }
}

fn digits(mut n: usize, buf: &mut [u8; 8]) -> &str {
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 || i == 0 {
            break;
        }
    }
    std::str::from_utf8(&buf[i..]).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Grid {
        let mut g = Grid::new();
        g.cols = Axis::new(26, 100.0, [(1, 200.0)]);
        g.rows = Axis::new(1000, 20.0, [(2, 0.0)]);
        g.layout((0.0, 0.0, 544.0, 224.0));
        g
    }

    #[test]
    fn only_what_shows() {
        let mut g = grid();
        assert_eq!(g.visible(), (0..12, 0..5));
        assert_eq!(g.at(60.0, 30.0), Some(Hit::Cell(0, 0)));
        assert_eq!(g.at(60.0, 70.0), Some(Hit::Cell(3, 0)), "the hidden row is never hit");
        assert_eq!(g.at(10.0, 10.0), Some(Hit::Corner));
        assert_eq!(g.at(143.0, 10.0), Some(Hit::ColEdge(0)));
        assert_eq!(g.at(146.0, 10.0), Some(Hit::ColEdge(0)));
        assert_eq!(g.at(200.0, 10.0), Some(Hit::Col(1)));
        assert_eq!(g.at(10.0, 34.0), Some(Hit::Row(0)));
        g.jump(0.0, 2000.0);
        assert_eq!(g.at(60.0, 30.0), Some(Hit::Cell(101, 0)));
        assert_eq!(g.cell(101, 0).1, 24.0);
    }

    #[test]
    fn a_sheet_that_runs_to_the_left() {
        let mut g = grid();
        let q = g.cell(3, 1);
        g.leftward = true;
        assert_eq!(g.cell(3, 1), (544.0 - q.0 - q.2, q.1, q.2, q.3));
        assert_eq!(g.at(544.0 - 60.0, 30.0), Some(Hit::Cell(0, 0)));
        assert_eq!(g.at(544.0 - 10.0, 34.0), Some(Hit::Row(0)));
        assert_eq!(g.at(544.0 - 145.0, 10.0), Some(Hit::ColEdge(0)));
        assert_eq!(g.nearest(0.0, 30.0), (0, 3));
        let b = g.block(Block::of((0, 0), (0, 1)));
        assert_eq!((b.0, b.2), (544.0 - 344.0, 300.0));
        g.handle = true;
        assert!(g.on_handle(Block::of((0, 0), (0, 1)), 201.0, 43.0));
    }

    #[test]
    fn merged_cells_are_one() {
        let mut g = grid();
        g.merged = vec![Block::of((3, 1), (4, 2)), Block::of((4, 3), (6, 3))];
        assert_eq!(g.at(400.0, 90.0), Some(Hit::Cell(3, 1)));
        assert_eq!(g.whole(4, 2), g.block(Block::of((3, 1), (4, 2))));
        assert_eq!(g.holder(5, 0), (5, 0));
        assert_eq!(g.spread(Block::of((3, 0), (3, 1))), Block::of((3, 0), (4, 2)));
        assert_eq!(g.spread(Block::of((4, 0), (4, 3))), Block::of((3, 0), (6, 3)));
    }

    #[test]
    fn the_corner_of_a_selection() {
        let mut g = grid();
        let sel = Block::of((0, 0), (3, 1));
        assert!(!g.on_handle(sel, 343.0, 83.0), "only where cells can be filled");
        g.handle = true;
        assert!(g.on_handle(sel, 343.0, 83.0) && !g.on_handle(sel, 330.0, 83.0));
        g.frozen = (1, 0);
        g.layout((0.0, 0.0, 544.0, 224.0));
        g.jump(0.0, 40.0);
        assert!(!g.on_handle(sel, 343.0, 43.0), "it went under the frozen row");
    }

    #[test]
    fn a_million_rows_cost_what_is_special() {
        let a = Axis::new(1_048_576, 30.0, [(3, 50.0), (4, 0.0), (5, 0.0), (900_000, 7.0)]);
        assert_eq!((a.runs.len(), a.len()), (6, 1_048_576));
        assert_eq!((a.start(3), a.start(4), a.start(6), a.size(5), a.size(6)), (90.0, 140.0, 140.0, 0.0, 30.0));
        assert_eq!((a.at(0.0), a.at(89.9), a.at(90.0), a.at(140.0), a.at(171.0)), (0, 2, 3, 6, 7));
        assert_eq!(a.at(a.start(1_048_575) + 29.0), 1_048_575);
        assert_eq!(a.at(a.end() + 500.0), 1_048_575);
        let b = a.resized(900_000, 30.0).resized(4, 30.0);
        assert_eq!((b.size(4), b.size(5), b.start(7), b.runs.len()), (30.0, 0.0, 200.0, 5));
        assert_eq!(Axis::new(0, 30.0, []).at(5.0), 0);
    }

    #[test]
    fn frozen_cells_stay() {
        let mut g = grid();
        g.frozen = (1, 1);
        g.layout((0.0, 0.0, 544.0, 224.0));
        g.jump(300.0, 400.0);
        assert_eq!(g.cell(0, 0), (44.0, 24.0, 100.0, 20.0));
        assert_eq!(g.at(60.0, 30.0), Some(Hit::Cell(0, 0)));
        let (r, c) = g.visible();
        assert!(r.start > 1 && c.start > 1);
        assert!(g.reveal(500, 20));
        assert!(!g.reveal(0, 0), "a frozen cell always shows");
    }

    #[test]
    fn a_sheet_without_headers_begins_at_the_corner() {
        let mut g = grid();
        g.bare = true;
        g.layout((10.0, 0.0, 544.0, 224.0));
        assert_eq!(g.cell(0, 0), (10.0, 0.0, 100.0, 20.0));
        assert_eq!(g.at(12.0, 2.0), Some(Hit::Cell(0, 0)));
        assert_eq!(g.at(30.0, 19.0), Some(Hit::Cell(0, 0)), "no edge to drag");
    }

    #[test]
    fn numbers_without_a_string() {
        let mut b = [0; 8];
        assert_eq!(digits(10_000, &mut b), "10000");
        assert_eq!(digits(7, &mut b), "7");
    }

    #[test]
    fn a_drag_in_a_view_lower_than_the_headers() {
        let mut g = grid();
        for v in [(0.0, 0.0, 544.0, 10.0), (0.0, 0.0, 10.0, 224.0), (0.0, 0.0, 0.0, 0.0)] {
            g.layout(v);
            g.nearest(60.0, 300.0);
        }
    }
}
