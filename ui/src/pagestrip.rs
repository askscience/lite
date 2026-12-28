//! A strip of page thumbnails: the rail of LiteAura's PDF window (and of any
//! paged document). Down a side bar, or across the top of a narrow window.
//!
//! The app gives the page sizes (any unit: only the shape counts), the area
//! and the box a thumbnail fits in; [`PageStrip`] lays the thumbnails out with
//! their labels under them, scrolls (gliding), says which are visible (so the
//! app renders only those), marks the active page, and drags a page to a new
//! place ([`PageStrip::begin_drag`], [`PageStrip::drag_to`],
//! [`PageStrip::end_drag`]). Pictures come from the app's closure, which draws
//! a placeholder until its thumbnail is made.

use std::ops::Range;

use resvg::tiny_skia::Color;

use crate::access::{self, Info, Role};
use crate::canvas::{self, clipped, fill_rect, Canvas};
use crate::color::fade;
use crate::geom::{inside, R};
use crate::scroll::Scroll;
use crate::text::{Text, Weight};
use crate::{theme, widgets};

/// The label's height under a thumbnail, and the space between items.
pub const LABEL_H: f32 = 18.0;
pub const GAP: f32 = 10.0;
/// A thumbnail is at most this many times as long as it is wide.
const MAX_RATIO: f32 = 1.6;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Drag {
    from: usize,
    to: usize,
    moved: bool,
}

#[derive(Debug, Default)]
pub struct PageStrip {
    /// Across the top (a narrow window) instead of down the side.
    pub horizontal: bool,
    /// The thumbnail box: its width down a side bar, its height across.
    pub thumb: f32,
    sizes: Vec<(f32, f32)>,
    labels: Vec<String>,
    /// Pictures in content coordinates (along the strip from 0).
    items: Vec<R>,
    length: f32,
    view: R,
    scroll: Scroll,
    pub active: usize,
    drag: Option<Drag>,
}

impl PageStrip {
    pub fn new(thumb: f32) -> PageStrip {
        PageStrip { thumb, ..PageStrip::default() }
    }

    /// The pages' sizes and labels (`labels` may be empty: the page numbers).
    pub fn set_pages(&mut self, sizes: Vec<(f32, f32)>, labels: Vec<String>) {
        // A page came or went under a drag: the page it holds is no longer the same one.
        if sizes.len() != self.sizes.len() {
            self.drag = None;
        }
        self.sizes = sizes;
        self.labels = labels;
        self.layout();
    }

    pub fn set_view(&mut self, r: R, horizontal: bool) {
        self.view = r;
        self.horizontal = horizontal;
        self.layout();
    }

    pub fn view(&self) -> R {
        self.view
    }

    pub fn len(&self) -> usize {
        self.sizes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sizes.is_empty()
    }

    fn layout(&mut self) {
        self.items.clear();
        let t = self.thumb.max(8.0);
        let mut at = GAP;
        for &(w, h) in &self.sizes {
            let (w, h) = (w.max(1.0), h.max(1.0));
            if self.horizontal {
                let pw = (t * w / h).clamp(t / MAX_RATIO, t * MAX_RATIO).round();
                self.items.push((at, GAP / 2.0, pw, t));
                at += pw + GAP;
            } else {
                let ph = (t * h / w).clamp(t / MAX_RATIO, t * MAX_RATIO).round();
                self.items.push((0.0, at, t, ph));
                at += ph + LABEL_H + GAP;
            }
        }
        self.length = at;
        let view_len = if self.horizontal { self.view.2 } else { self.view.3 };
        self.scroll.layout(self.length, view_len);
    }

    /// The picture box of page `i` on screen.
    pub fn picture(&self, i: usize) -> Option<R> {
        let r = *self.items.get(i)?;
        let off = self.scroll.offset();
        Some(if self.horizontal {
            (self.view.0 + r.0 - off, self.view.1 + r.1, r.2, r.3)
        } else {
            (self.view.0 + ((self.view.2 - r.2) / 2.0).round(), self.view.1 + r.1 - off, r.2, r.3)
        })
    }

    /// Picture and label of page `i` on screen: what a pointer hits.
    pub fn slot(&self, i: usize) -> Option<R> {
        let p = self.picture(i)?;
        Some(if self.horizontal {
            (p.0 - GAP / 2.0, self.view.1, p.2 + GAP, self.view.3)
        } else {
            (self.view.0 + 4.0, p.1 - GAP / 2.0, self.view.2 - 8.0, p.3 + LABEL_H + GAP)
        })
    }

    /// The pages whose slots show.
    pub fn visible(&self) -> Range<usize> {
        let off = self.scroll.offset();
        let len = if self.horizontal { self.view.2 } else { self.view.3 };
        let start_of = |r: &R| if self.horizontal { r.0 + r.2 + GAP } else { r.1 + r.3 + LABEL_H + GAP };
        let first = self.items.partition_point(|r| start_of(r) < off);
        let mut end = first;
        while end < self.items.len() {
            let s = if self.horizontal { self.items[end].0 } else { self.items[end].1 };
            if s > off + len {
                break;
            }
            end += 1;
        }
        first..end
    }

    /// The page under a screen point.
    pub fn at(&self, x: f32, y: f32) -> Option<usize> {
        if !inside(self.view, x, y) {
            return None;
        }
        self.visible().find(|&i| self.slot(i).is_some_and(|r| inside(r, x, y)))
    }

    pub fn scroll_by(&mut self, d: f32) -> bool {
        self.scroll.by(d)
    }

    /// Scrolls the least needed to show page `i`.
    pub fn reveal(&mut self, i: usize) -> bool {
        let Some(r) = self.items.get(i) else { return false };
        if self.horizontal {
            self.scroll.reveal(r.0 - GAP, r.0 + r.2 + GAP)
        } else {
            self.scroll.reveal(r.1 - GAP, r.1 + r.3 + LABEL_H + GAP)
        }
    }

    pub fn running(&self) -> bool {
        self.scroll.running()
    }

    /// Repaints after a scroll, moving the pixels that are there when the strip is a column
    /// ([`crate::app::Cx::mark_scroll`]). Call it after [`PageStrip::scroll_by`] and with
    /// every tick.
    pub fn mark_scrolled<A: crate::app::App>(&self, cx: &mut crate::app::Cx<A>, id: crate::app::Id) {
        if !self.horizontal && self.drag.is_none() {
            cx.mark_scroll(id, self.view, &self.scroll);
        } else if self.running() {
            cx.mark_area(id, self.view);
        }
    }

    /// A press on page `i`: a drag may start from it.
    pub fn begin_drag(&mut self, i: usize) {
        if i < self.sizes.len() {
            self.drag = Some(Drag { from: i, to: i, moved: false });
        }
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some_and(|d| d.moved)
    }

    /// The pointer moved while pressed: where the page would go. True when the
    /// drop place changed (repaint the strip).
    pub fn drag_to(&mut self, x: f32, y: f32) -> bool {
        let Some(mut d) = self.drag else { return false };
        let along = if self.horizontal { x - self.view.0 } else { y - self.view.1 } + self.scroll.offset();
        // The insertion slot: before the first item whose middle is past the pointer.
        let mid = |r: &R| if self.horizontal { r.0 + r.2 / 2.0 } else { r.1 + r.3 / 2.0 };
        let slot = self.items.partition_point(|r| mid(r) < along);
        let to = if slot > d.from { slot - 1 } else { slot };
        let changed = to != d.to || !d.moved;
        d.moved |= to != d.from;
        d.to = to;
        self.drag = Some(d);
        changed && d.moved
    }

    /// The press ended: `(from, to)` when the page was moved (`to` is its place
    /// in the new order).
    pub fn end_drag(&mut self) -> Option<(usize, usize)> {
        let d = self.drag.take()?;
        (d.moved && d.to != d.from).then_some((d.from, d.to))
    }

    pub fn cancel_drag(&mut self) {
        self.drag = None;
    }

    /// Paints the visible thumbnails: `picture(cv, i, r)` draws page `i` in `r`
    /// (a placeholder until it is made); `hover(i)` is its hover from 0 to 1.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, hover: impl Fn(usize) -> f32, mut picture: impl FnMut(&mut Canvas, usize, R)) {
        let th = theme::current();
        let (accent, muted, edge) = (th.color("palette.accent"), th.color("palette.muted"), th.color("control.separator"));
        clipped(cv, self.view, |cv| {
            for i in self.visible() {
                let (Some(p), Some(s)) = (self.picture(i), self.slot(i)) else { continue };
                let h = hover(i);
                let active = i == self.active;
                access::add(cv, s, || Info::new(Role::Row, &(i + 1).to_string()).on(active));
                widgets::highlight(cv, s, crate::data::row_radius(), 0.06, h);
                if active {
                    canvas::fill_rrect(cv, p.0 - 3.0, p.1 - 3.0, p.2 + 6.0, p.3 + 6.0, 4.0, accent);
                } else {
                    fill_rect(cv, p.0 - 1.0, p.1 - 1.0, p.2 + 2.0, p.3 + 2.0, edge);
                }
                fill_rect(cv, p.0, p.1, p.2, p.3, Color::WHITE);
                picture(cv, i, p);
                if !self.horizontal {
                    let label = self.labels.get(i).cloned().unwrap_or_else(|| (i + 1).to_string());
                    let color = if active { accent } else { muted };
                    text.draw_center(cv, &label, p.0 + p.2 / 2.0, p.1 + p.3 + 14.0, 11.5, if active { Weight::Medium } else { Weight::Regular }, color);
                }
            }
            if let Some(d) = self.drag.filter(|d| d.moved) {
                // The drop line: before page `to` (or after it, moving down).
                let after = d.to > d.from;
                if let Some(p) = self.picture(d.to) {
                    if self.horizontal {
                        let x = if after { p.0 + p.2 + GAP / 2.0 } else { p.0 - GAP / 2.0 };
                        fill_rect(cv, x - 1.5, p.1, 3.0, p.3, accent);
                    } else {
                        let y = if after { p.1 + p.3 + LABEL_H + GAP / 2.0 } else { p.1 - GAP / 2.0 };
                        fill_rect(cv, self.view.0 + 8.0, y - 1.5, self.view.2 - 16.0, 3.0, accent);
                    }
                }
                if let Some(p) = self.picture(d.from) {
                    fill_rect(cv, p.0, p.1, p.2, p.3, fade(muted, 0.25));
                }
            }
            if !self.horizontal {
                self.scroll.pane(cv, self.view);
                self.scroll.paint_bar(cv, self.view);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(n: usize) -> PageStrip {
        let mut s = PageStrip::new(100.0);
        s.set_view((0.0, 0.0, 140.0, 400.0), false);
        s.set_pages(vec![(612.0, 792.0); n], Vec::new());
        s
    }

    #[test]
    fn lays_out_down_and_finds_pages() {
        let s = strip(300);
        let p = s.picture(0).unwrap();
        assert_eq!((p.0, p.1, p.2, p.3), (20.0, 10.0, 100.0, 129.0));
        assert_eq!(s.visible(), 0..3);
        assert_eq!(s.at(70.0, 50.0), Some(0));
        assert_eq!(s.at(70.0, 170.0), Some(1));
    }

    #[test]
    fn across_the_top() {
        let mut s = strip(10);
        s.thumb = 60.0;
        s.set_view((0.0, 0.0, 400.0, 70.0), true);
        let p = s.picture(1).unwrap();
        assert_eq!(p.3, 60.0);
        assert!(p.0 > s.picture(0).unwrap().0);
        assert_eq!(s.at(p.0 + 5.0, 30.0), Some(1));
    }

    #[test]
    fn drags_a_page_to_a_new_place() {
        let mut s = strip(5);
        s.begin_drag(0);
        let p2 = s.picture(2).unwrap();
        assert!(s.drag_to(70.0, p2.1 + p2.3 - 5.0));
        assert!(s.dragging());
        assert_eq!(s.end_drag(), Some((0, 2)));
        // A click without a move is no drag.
        s.begin_drag(3);
        assert_eq!(s.end_drag(), None);
        // Up to the top.
        s.begin_drag(4);
        s.drag_to(70.0, 2.0);
        assert_eq!(s.end_drag(), Some((4, 0)));
    }

    #[test]
    fn a_drag_ends_when_its_page_may_be_gone() {
        let mut s = strip(3);
        s.drag = Some(Drag { from: 2, to: 1, moved: true });
        s.set_pages(vec![(612.0, 792.0); 3], Vec::new());
        assert!(s.drag.is_some(), "the same pages, drawn again");
        s.set_pages(vec![(612.0, 792.0); 2], Vec::new());
        assert!(s.drag.is_none());
    }
}
