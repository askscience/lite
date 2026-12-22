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
pub const HEAD_W: f32 = 44.0;
pub const HEAD_H: f32 = 24.0;
/// How close to an edge between two headers the pointer grabs it.
const GRAB: f32 = 4.0;

/// Cells in line: where each starts.
#[derive(Clone, Default)]
pub struct Axis {
    pos: Vec<f32>,
}

impl Axis {
    /// `n` cells of `size(i)`; a hidden one is 0.
    pub fn new(n: usize, size: impl Fn(usize) -> f32) -> Axis {
        let mut pos = Vec::with_capacity(n + 1);
        let mut at = 0.0;
        pos.push(at);
        for i in 0..n {
            at += size(i).max(0.0);
            pos.push(at);
        }
        Axis { pos }
    }
    pub fn len(&self) -> usize {
        self.pos.len().saturating_sub(1)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn start(&self, i: usize) -> f32 {
        self.pos.get(i.min(self.len())).copied().unwrap_or(0.0)
    }
    pub fn size(&self, i: usize) -> f32 {
        self.start(i + 1) - self.start(i)
    }
    pub fn end(&self) -> f32 {
        self.pos.last().copied().unwrap_or(0.0)
    }
    /// The cell at `x` (the last one that is not hidden when several start there).
    pub fn at(&self, x: f32) -> usize {
        self.pos.partition_point(|p| *p <= x).saturating_sub(1).min(self.len().saturating_sub(1))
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
    view: R,
    x: Scroll,
    y: Scroll,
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
        self.x.layout(self.cols.end() * z - fx + 60.0, (view.2 - HEAD_W * z - fx).max(1.0));
        self.y.layout(self.rows.end() * z - fy + 60.0, (view.3 - HEAD_H * z - fy).max(1.0));
    }

    pub fn view(&self) -> R {
        self.view
    }

    fn frozen_size(&self) -> (f32, f32) {
        (self.cols.start(self.frozen.1) * self.zoom, self.rows.start(self.frozen.0) * self.zoom)
    }

    /// Where the cells begin on screen.
    fn origin(&self) -> (f32, f32) {
        (self.view.0 + (HEAD_W * self.zoom).round(), self.view.1 + (HEAD_H * self.zoom).round())
    }

    fn col_x(&self, c: usize) -> f32 {
        let x = self.origin().0 + self.cols.start(c) * self.zoom;
        if c < self.frozen.1 { x } else { x - self.x.offset() }
    }

    fn row_y(&self, r: usize) -> f32 {
        let y = self.origin().1 + self.rows.start(r) * self.zoom;
        if r < self.frozen.0 { y } else { y - self.y.offset() }
    }

    /// A cell on screen, scrolled or not.
    pub fn cell(&self, r: usize, c: usize) -> R {
        let (x, y) = (self.col_x(c).round(), self.row_y(r).round());
        let (x1, y1) = (self.edge(self.col_x(c), self.cols.size(c)), self.edge(self.row_y(r), self.rows.size(r)));
        (x, y, x1 - x, y1 - y)
    }

    fn edge(&self, at: f32, size: f32) -> f32 {
        (at + size * self.zoom).round()
    }

    pub fn block(&self, b: Block) -> R {
        let (p, q) = (self.cell(b.r0, b.c0), self.cell(b.r1, b.c1));
        (p.0, p.1, q.0 + q.2 - p.0, q.1 + q.3 - p.1)
    }

    /// The part of `b` on screen, headers and frozen cells aside, to repaint it.
    pub fn shown(&self, b: Block) -> Option<R> {
        let r = self.block(b);
        crate::pages::cut((r.0 - 3.0, r.1 - 3.0, r.2 + 6.0, r.3 + 6.0), self.view)
    }

    /// A place on the sheet (unzoomed pixels) on screen, for what floats over it.
    pub fn place(&self, r: usize, c: usize, w: f32, h: f32) -> R {
        let (x, y) = (self.col_x(c), self.row_y(r));
        (x.round(), y.round(), (w * self.zoom).round(), (h * self.zoom).round())
    }

    /// The scrolled cells in view.
    pub fn visible(&self) -> (Range<usize>, Range<usize>) {
        let (fx, fy) = self.frozen_size();
        let z = self.zoom;
        let (x, y) = ((fx + self.x.offset()) / z, (fy + self.y.offset()) / z);
        let w = (self.view.2 - HEAD_W * z - fx).max(0.0) / z;
        let h = (self.view.3 - HEAD_H * z - fy).max(0.0) / z;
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
        let (ox, oy) = self.origin();
        let (fx, fy) = self.frozen_size();
        let z = self.zoom;
        let sx = if x - ox < fx { x - ox } else { x - ox + self.x.offset() } / z;
        let sy = if y - oy < fy { y - oy } else { y - oy + self.y.offset() } / z;
        let (c, r) = (self.cols.at(sx), self.rows.at(sy));
        let grab = GRAB / z;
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
            _ => (sx <= self.cols.end() && sy <= self.rows.end()).then_some(Hit::Cell(r, c)),
        }
    }

    /// The nearest cell, for a drag past the edges.
    pub fn nearest(&self, x: f32, y: f32) -> (usize, usize) {
        let (ox, oy) = self.origin();
        let v = self.view;
        let (x, y) = (x.clamp(ox, v.0 + v.2 - 1.0), y.clamp(oy, v.1 + v.3 - 1.0));
        let (fx, fy) = self.frozen_size();
        let sx = if x - ox < fx { x - ox } else { x - ox + self.x.offset() } / self.zoom;
        let sy = if y - oy < fy { y - oy } else { y - oy + self.y.offset() } / self.zoom;
        (self.rows.at(sy), self.cols.at(sx))
    }

    pub fn scroll_by(&mut self, dx: f32, dy: f32) -> bool {
        let a = dx != 0.0 && self.x.by(dx);
        let b = dy != 0.0 && self.y.by(dy);
        a || b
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
            let x = self.cols.start(c) * z - fx;
            moved |= self.x.reveal(x, x + self.cols.size(c) * z);
        }
        if r >= self.frozen.0 {
            let y = self.rows.start(r) * z - fy;
            moved |= self.y.reveal(y, y + self.rows.size(r) * z);
        }
        moved
    }

    pub fn running(&self) -> bool {
        self.x.running() || self.y.running()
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
            fill_rect(cv, area.0, area.1, area.2, area.3, k.ground);
            let end = self.cell(rs.end.max(1) - 1, cs.end.max(1) - 1);
            let (x1, y1) = (end.0 + end.2, end.1 + end.3);
            for r in rs.clone() {
                let y = self.cell(r, cs.start);
                if y.3 <= 0.0 {
                    continue;
                }
                fill_rect(cv, area.0, y.1 + y.3 - 1.0, (x1 - area.0).max(0.0), 1.0, k.line);
            }
            for c in cs.clone() {
                let x = self.cell(rs.start, c);
                if x.2 > 0.0 {
                    fill_rect(cv, x.0 + x.2 - 1.0, area.1, 1.0, (y1 - area.1).max(0.0), k.line);
                }
            }
            for r in rs.clone() {
                let y = self.cell(r, cs.start);
                if y.3 <= 0.0 || !cv.visible(v.0, y.1 - 1.0, v.2, y.3 + 2.0) {
                    continue;
                }
                for c in cs.clone() {
                    let q = self.cell(r, c);
                    if q.2 > 0.0 {
                        cell(cv, text, r, c, q);
                    }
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
            fill_rect(cv, ox, oy + fy.round() - 1.0, v.0 + v.2 - ox, 1.0, fade(k.ink, 0.35));
        }
        if fc > 0 {
            fill_rect(cv, ox + fx.round() - 1.0, oy, 1.0, v.1 + v.3 - oy, fade(k.ink, 0.35));
        }
        self.headers(cv, text, k, sel, (rows, cols), name);
        self.bars(cv);
    }

    fn selection(&self, cv: &mut Canvas, k: &Colors, sel: Block, active: (usize, usize)) {
        let r = self.block(sel);
        let line = |cv: &mut Canvas, r: R, w: f32| {
            fill_rect(cv, r.0 - 1.0, r.1 - 1.0, r.2 + 1.0, w, k.accent);
            fill_rect(cv, r.0 - 1.0, r.1 + r.3 - w, r.2 + 1.0, w, k.accent);
            fill_rect(cv, r.0 - 1.0, r.1 - 1.0, w, r.3 + 1.0, k.accent);
            fill_rect(cv, r.0 + r.2 - w, r.1 - 1.0, w, r.3 + 1.0, k.accent);
        };
        if !sel.is_cell() {
            // The tint, but not on the active cell.
            let a = self.cell(active.0, active.1);
            let c = fade(k.accent, 0.14);
            fill_rect(cv, r.0, r.1, r.2, a.1 - r.1, c);
            fill_rect(cv, r.0, a.1 + a.3, r.2, r.1 + r.3 - a.1 - a.3, c);
            fill_rect(cv, r.0, a.1, a.0 - r.0, a.3, c);
            fill_rect(cv, a.0 + a.2, a.1, r.0 + r.2 - a.0 - a.2, a.3, c);
            line(cv, r, 1.0);
        }
        line(cv, self.cell(active.0, active.1), 2.0);
    }

    fn headers(&self, cv: &mut Canvas, text: &mut Text, k: &Colors, sel: Block, (rows, cols): (Range<usize>, Range<usize>), name: impl Fn(usize) -> String) {
        let v = self.view;
        let (ox, oy) = self.origin();
        let size = (11.5 * self.zoom).clamp(9.0, 18.0);
        let on = over(k.head, fade(k.accent, 0.22));
        if cv.visible(v.0, v.1, v.2, oy - v.1) {
            fill_rect(cv, v.0, v.1, v.2, oy - v.1, k.head);
            for part in [cols, 0..self.frozen.1] {
                for c in part {
                    let q = self.cell(0, c);
                    if q.2 <= 0.0 || q.0 + q.2 < ox {
                        continue;
                    }
                    let picked = (sel.c0..=sel.c1).contains(&c);
                    fill_rect(cv, q.0, v.1, q.2, oy - v.1, if picked { on } else { k.head });
                    fill_rect(cv, q.0 + q.2 - 1.0, v.1, 1.0, oy - v.1, k.line);
                    text.draw_center(cv, &name(c), q.0 + q.2 / 2.0, (v.1 + (oy - v.1) / 2.0 + size * 0.36).round(), size, Weight::Regular, if picked { k.ink } else { k.muted });
                }
            }
            fill_rect(cv, v.0, oy - 1.0, v.2, 1.0, k.line);
        }
        if cv.visible(v.0, v.1, ox - v.0, v.3) {
            fill_rect(cv, v.0, oy, ox - v.0, v.1 + v.3 - oy, k.head);
            for part in [rows, 0..self.frozen.0] {
                for r in part {
                    let q = self.cell(r, 0);
                    if q.3 <= 0.0 || q.1 + q.3 < oy {
                        continue;
                    }
                    let picked = (sel.r0..=sel.r1).contains(&r);
                    fill_rect(cv, v.0, q.1, ox - v.0, q.3, if picked { on } else { k.head });
                    fill_rect(cv, v.0, q.1 + q.3 - 1.0, ox - v.0, 1.0, k.line);
                    let mut buf = [0u8; 8];
                    let s = digits(r + 1, &mut buf);
                    text.draw_center(cv, s, v.0 + (ox - v.0) / 2.0, (q.1 + q.3 / 2.0 + size * 0.36).round(), size, Weight::Regular, if picked { k.ink } else { k.muted });
                }
            }
            fill_rect(cv, ox - 1.0, v.1, 1.0, v.3, k.line);
        }
        // The corner over both.
        fill_rect(cv, v.0, v.1, ox - v.0 - 1.0, oy - v.1 - 1.0, k.head);
    }

    fn bars(&self, cv: &mut Canvas) {
        let v = self.view;
        self.y.paint_bar(cv, (v.0, self.origin().1, v.2, v.1 + v.3 - self.origin().1));
        let (ox, _) = self.origin();
        let room = v.0 + v.2 - ox;
        let whole = self.cols.end() * self.zoom + 60.0;
        if whole > room && self.x.scrolls() {
            let w = (room * room / whole).max(28.0);
            let at = ox + (room - w) * (self.x.offset() / (whole - room).max(1.0)).clamp(0.0, 1.0);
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
        g.cols = Axis::new(26, |c| if c == 1 { 200.0 } else { 100.0 });
        g.rows = Axis::new(1000, |r| if r == 2 { 0.0 } else { 20.0 });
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
    fn numbers_without_a_string() {
        let mut b = [0; 8];
        assert_eq!(digits(10_000, &mut b), "10000");
        assert_eq!(digits(7, &mut b), "7");
    }
}
