//! A list that scrolls moves the pixels it already has.
//!
//! A page that scrolls by a few rows shows almost the same picture, higher or lower.
//! Painting it again is what a scroll costs on a slow machine, so the rows are moved
//! inside the back buffer and only what came into view is painted, with what stays in
//! place over the page: the top of the window, the scrollbar.
//!
//! The page says while it is painted where it scrolls and how far it is
//! ([`crate::scroll::Scroll::pane`]), and asks for the next step with
//! [`crate::app::Cx::mark_scroll`]. A step that cannot be moved (another page, a menu
//! over it, a picture of the wallpaper under it, more than most of the view at once) is painted whole as before, so an app has nothing to decide.
//! `LITE_UI_CHECK_SCROLL=1` paints every moved frame whole as well and says whether it is
//! the same; with a folder instead of 1 the pictures that differ are kept there.

use crate::canvas::Canvas;
use crate::geom::{IRect, R};
use crate::motion::near;

/// A part of the surface that scrolls, as it was painted (surface pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pane {
    pub view: R,
    pub offset: f32,
}

/// Something painted over a pane that does not move with it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fixed {
    pub r: R,
    /// Nothing of the page shows through it: it stays as it is.
    pub solid: bool,
}

/// Says that `r` stays where it is while the page under it scrolls. `solid`: the page
/// does not show through it.
pub fn fixed(cv: &Canvas, r: R, solid: bool) {
    crate::motion::fixed(Fixed { r: cv.on_surface(r).0, solid });
}

/// Whether `r` lies in what stays, one part of it or several below each other.
pub(crate) fn covered(fixed: &[Fixed], r: R) -> bool {
    let mut y = r.1;
    while y < r.1 + r.3 {
        let under = |f: &&Fixed| f.r.0 - 1.0 <= r.0 && f.r.0 + f.r.2 + 1.0 >= r.0 + r.2 && f.r.1 - 1.0 <= y;
        let end = fixed.iter().filter(under).map(|f| f.r.1 + f.r.3 + 1.0).fold(y, f32::max);
        if end <= y + 1.0 {
            return end >= r.1 + r.3;
        }
        y = end;
    }
    true
}

/// What a scroll asks for: its part of the surface at `offset`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mark {
    /// Which scroll it is.
    pub who: usize,
    pub view: R,
    pub offset: f32,
    pub running: bool,
    /// The surface rows (logical) inside the card's round corners.
    pub rows: (f32, f32),
    /// Its pixels can be moved at all.
    pub moves: bool,
}

/// The marks since the last frame, and those that no paint can satisfy: a scroll at rest
/// whose view shows another one (two panes of a narrow window have the same rectangle) gets
/// one whole paint and is not heard again until it goes elsewhere, or is the one that shows.
#[derive(Default)]
pub(crate) struct Marks {
    asked: Vec<Mark>,
    /// Taken for the frame that is painted now, those at rest.
    taken: Vec<Mark>,
    stuck: Vec<Mark>,
}

impl Marks {
    pub fn is_empty(&self) -> bool {
        self.asked.is_empty()
    }

    /// `m` is asked for; `pane` is its view as it was painted last.
    pub fn ask(&mut self, m: Mark, pane: Option<Pane>) {
        let same = |o: &Mark| o.who == m.who && near(o.view, m.view);
        self.asked.retain(|o| !same(o));
        self.stuck.retain(|o| !same(o) || o.offset == m.offset);
        // At rest there is nothing to do, once its last step is on the surface.
        let done = pane.is_none_or(|p| p.offset == m.offset) || self.stuck.iter().any(same);
        if m.running || !done {
            self.asked.push(m);
        }
    }

    /// What the next frame is to show. Two scrolls that want one view at two places cannot
    /// both have it: neither moves.
    pub fn take(&mut self) -> Vec<Mark> {
        let asked = std::mem::take(&mut self.asked);
        self.taken = asked.iter().filter(|m| !m.running).copied().collect();
        let mut out: Vec<Mark> = Vec::with_capacity(asked.len());
        for m in asked {
            match out.iter_mut().find(|o| near(o.view, m.view)) {
                Some(o) => o.moves &= m.moves && o.offset == m.offset,
                None => out.push(m),
            }
        }
        out
    }

    /// After the paint: `pane` says what shows now.
    pub fn settle(&mut self, pane: impl Fn(R) -> Option<Pane>) {
        self.stuck.append(&mut self.taken);
        self.stuck.retain(|m| pane(m.view).is_some_and(|p| p.offset != m.offset));
        let over = self.stuck.len().saturating_sub(64);
        self.stuck.drain(..over);
    }
}

/// A step of a pane: what moves, and by how much.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Step {
    /// The rows that move, before and after together.
    pub area: IRect,
    /// Device pixels up (down when negative).
    pub up: i32,
    /// What has to be painted after it.
    pub paint: Vec<IRect>,
}

/// The step that brings `pane` to `offset`, or `None` when it must be painted whole.
/// `rows`: the surface rows (logical) inside the card's round corners. `damage`: what
/// has to be painted anyway, as it lay between the last picture and the new one.
pub(crate) fn step(pane: Pane, offset: f32, s: f32, size: (u32, u32), rows: (f32, f32), fixed: &[Fixed], damage: &[IRect]) -> Option<Step> {
    let v = pane.view;
    let whole = |v: f32| (v - v.round()).abs() < 1e-3;
    let up = (offset - pane.offset) * s;
    if !whole(up) {
        return None;
    }
    let up = up.round() as i32;
    let dev = |r: R| IRect::cover((r.0 * s, r.1 * s, r.2 * s, r.3 * s), size.0, size.1);
    let view = dev(v)?;
    // The rows that can move: whole ones, between what lies across the pane.
    let mut top = ((v.1.max(rows.0)) * s).ceil().max(0.0) as i32;
    let mut bottom = (((v.1 + v.3).min(rows.1)) * s).floor().min(size.1 as f32) as i32;
    // The rows of the pane that show at all.
    let (mut first, mut last) = (view.y as i32, (view.y + view.h) as i32);
    let mut paint = Vec::new();
    let mut over = Vec::new();
    for f in fixed {
        let Some(c) = dev(f.r).and_then(|c| cut(c, view)) else { continue };
        let (y0, y1) = (c.y as i32, (c.y + c.h) as i32);
        if c.w < view.w {
            over.push(c);
            continue;
        }
        if !f.solid {
            paint.push(c);
        }
        if y0 <= first {
            (top, first) = (top.max(y1), first.max(y1));
        } else if y1 >= last {
            (bottom, last) = (bottom.min(y0), last.min(y0));
        } else {
            return None;
        }
    }
    // What lies over the page as a whole hides what is still under it too: a bar on a tone.
    // A row that it covers in part does not count.
    for f in fixed.iter().filter(|f| f.solid && f.r.0 * s <= view.x as f32 + 1.0 && (f.r.0 + f.r.2) * s >= (view.x + view.w) as f32 - 1.0) {
        let (y0, y1) = ((f.r.1 * s - 1e-3).ceil().max(0.0) as u32, ((f.r.1 + f.r.3) * s + 1e-3).floor().max(0.0) as u32);
        for p in &mut paint {
            let end = p.y + p.h;
            if y0 <= p.y && y1 > p.y {
                (p.y, p.h) = (y1.min(end), end - y1.min(end));
            } else if y1 >= end && y0 < end {
                p.h = y0 - p.y;
            }
        }
    }
    paint.retain(|p| p.h > 0);
    // Moving little of it saves nothing.
    if bottom - top < 32 || up.abs() * 10 > (bottom - top) * 7 {
        return None;
    }
    // A column at the edge that the view covers in part has something of what is beside it.
    let left = u32::from(!whole(v.0 * s));
    let right = u32::from(!whole((v.0 + v.2) * s) && view.x + view.w < size.0);
    if view.w < 32 + left + right {
        return None;
    }
    if left > 0 {
        over.push(IRect { w: 1, ..view });
    }
    if right > 0 {
        over.push(IRect { x: view.x + view.w - 1, w: 1, ..view });
    }
    let area = IRect { x: view.x + left, y: top as u32, w: view.w - left - right, h: (bottom - top) as u32 };
    let mut add = |y0: i32, y1: i32| {
        if y1 > y0 {
            paint.push(IRect { x: view.x, y: y0 as u32, w: view.w, h: (y1 - y0) as u32 });
        }
    };
    if up != 0 {
        // What came in, with the rows beside the ones that moved.
        add(first, top + (-up).max(0));
        add(bottom - up.max(0), last);
    }
    for c in over {
        // Where it is, and where its pixels went.
        let y0 = (c.y as i32 - up.abs()).max(view.y as i32);
        let y1 = ((c.y + c.h) as i32 + up.abs()).min((view.y + view.h) as i32);
        paint.push(IRect { x: c.x, y: y0 as u32, w: c.w, h: (y1 - y0) as u32 });
    }
    for d in damage {
        let Some(c) = cut(*d, view) else { continue };
        if c.area() * 10 > area.area() * 6 {
            return None;
        }
        // Marked where it was at some moment since the last picture.
        let y0 = (c.y as i32 - up.abs()).max(view.y as i32);
        let y1 = ((c.y + c.h) as i32 + up.abs()).min((view.y + view.h) as i32);
        paint.push(IRect { x: c.x, y: y0 as u32, w: c.w, h: (y1 - y0) as u32 });
    }
    Some(Step { area, up, paint })
}

/// Moves the rows of `area` in `back` (RGBA, `stride` bytes a row) up by `up`.
pub(crate) fn shift(back: &mut [u8], stride: usize, area: IRect, up: i32) {
    let (x, w) = (area.x as usize * 4, area.w as usize * 4);
    let (y0, y1) = (area.y as usize, (area.y + area.h) as usize);
    let n = up.unsigned_abs() as usize;
    if n == 0 || n >= y1 - y0 {
        return;
    }
    if w == stride {
        let (from, to) = if up > 0 { (y0 + n, y0) } else { (y0, y0 + n) };
        back.copy_within(from * stride..(from + y1 - y0 - n) * stride, to * stride);
        return;
    }
    let mut row = |from: usize, to: usize| back.copy_within(from * stride + x..from * stride + x + w, to * stride + x);
    if up > 0 {
        (y0..y1 - n).for_each(|y| row(y + n, y));
    } else {
        (y0 + n..y1).rev().for_each(|y| row(y - n, y));
    }
}

fn cut(a: IRect, b: IRect) -> Option<IRect> {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = ((a.x + a.w).min(b.x + b.w), (a.y + a.h).min(b.y + b.h));
    (x1 > x0 && y1 > y0).then(|| IRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

/// Whether every moved frame is painted whole as well, to compare.
pub(crate) fn check() -> bool {
    static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *C.get_or_init(|| std::env::var_os("LITE_UI_CHECK_SCROLL").is_some_and(|v| !v.is_empty() && v != "0"))
}

/// Writes both pictures, as many as fit in numbers up to 40, when
/// `LITE_UI_CHECK_SCROLL` names a folder.
pub(crate) fn keep(moved: &[u8], whole: &[u8], (w, h): (u32, u32)) {
    thread_local!(static N: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
    let Some(dir) = std::env::var_os("LITE_UI_CHECK_SCROLL").map(std::path::PathBuf::from).filter(|d| d.is_absolute() && d.is_dir()) else { return };
    let n = N.with(|n| n.replace(n.get() + 1));
    if n >= 40 {
        return;
    }
    for (what, px) in [("moved", moved), ("whole", whole)] {
        let png = resvg::tiny_skia::PixmapRef::from_bytes(px, w, h).and_then(|p| p.to_owned().encode_png().ok());
        if let Some(png) = png {
            let _ = std::fs::write(dir.join(format!("{n:02}-{what}.png")), png);
        }
    }
}

/// How two pictures `w` wide differ: how many pixels, the area they are in, and the most
/// a channel differs by.
pub(crate) fn differ(a: &[u8], b: &[u8], w: u32) -> Option<(usize, IRect, u8)> {
    let mut out: Option<(usize, IRect, u8)> = None;
    for (i, (a, b)) in a.chunks_exact(4).zip(b.chunks_exact(4)).enumerate().filter(|(_, (a, b))| a != b) {
        let p = IRect { x: i as u32 % w, y: i as u32 / w, w: 1, h: 1 };
        let most = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
        out = Some(out.map_or((1, p, most), |(n, r, m)| (n + 1, r.union(p), m.max(most))));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{clipped, fill_rect, fill_rrect};
    use crate::scroll::Scroll;
    use crate::text::{Text, Weight};
    use crate::{media, theme};
    use resvg::tiny_skia::{Color, PixmapMut};

    const W: u32 = 420;
    const H: u32 = 360;

    fn page(cv: &mut Canvas, text: &mut Text, scroll: &Scroll, bar: bool) {
        let th = theme::current();
        let view = (0.0, 0.0, W as f32, 300.0);
        cv.fill(th.color("palette.panel"));
        scroll.pane(cv, view);
        clipped(cv, view, |cv| {
            let y = -scroll.offset();
            crate::head::tone_down(cv, (0.0, y, W as f32, 280.0));
            fill_rrect(cv, 30.0, y + 60.5, 90.0, 90.0, 12.0, th.color("palette.accent"));
            media::heading(cv, text, 140.0, y + 100.0, "A long page", 200.0);
            for i in 0..40 {
                let y = y + 180.0 + i as f32 * 33.5;
                crate::canvas::fill_circle(cv, 401.3, y + 12.42, 11.0, th.color("palette.accent"));
                fill_rrect(cv, 10.0, y, 380.0, 30.0, 9.0, crate::color::fade(th.color("palette.text"), 0.03 + 0.02 * (i % 3) as f32));
                text.draw(cv, &format!("Row number {i}"), 24.5, y + 20.0, 13.5, Weight::Medium, th.color("palette.text"));
            }
        });
        scroll.paint_bar(cv, view);
        let top = (0.0, 0.0, W as f32, 54.0);
        fixed(cv, top, bar);
        if bar {
            fill_rect(cv, top.0, top.1, top.2, top.3, th.color("palette.tone"));
        }
        fill_rrect(cv, 20.0, 12.0, 120.0, 30.0, 15.0, crate::color::fade(Color::WHITE, 0.4));
    }

    fn full(text: &mut Text, scroll: &Scroll, bar: bool, stage: &mut crate::motion::Stage) -> Vec<u8> {
        let mut px = vec![0; (W * H * 4) as usize];
        stage.begin();
        crate::motion::enter(stage);
        page(&mut Canvas::scaled(PixmapMut::from_bytes(&mut px, W, H).unwrap(), 0, 0, W, H, 1.0), text, scroll, bar);
        crate::motion::leave(stage);
        px
    }

    #[test]
    fn moved_pixels_are_those_of_a_whole_paint() {
        let mut text = Text::new();
        for bar in [false, true] {
            let mut scroll = Scroll::default();
            scroll.layout(1600.0, 300.0);
            let mut stage = crate::motion::Stage::default();
            let mut back = full(&mut text, &scroll, bar, &mut stage);
            for to in [7.0, 60.0, 61.0, 180.0, 150.0, 320.0, 170.0, 3.0, 0.0, 0.0] {
                scroll.jump(to);
                let pane = stage.pane((0.0, 0.0, W as f32, 300.0)).expect("the page said that it scrolls");
                let over = stage.fixed_over(pane.view).expect("nothing lies over it");
                let step = step(pane, scroll.offset(), 1.0, (W, H), (18.0, H as f32 - 18.0), &over, &[]).expect("a step that can move");
                shift(&mut back, W as usize * 4, step.area, step.up);
                assert!(step.paint.iter().map(|d| d.area()).sum::<u64>() < (W * 300) as u64, "{step:?}");
                for d in &step.paint {
                    let mut px = vec![0; d.area() as usize * 4];
                    page(&mut Canvas::scaled(PixmapMut::from_bytes(&mut px, d.w, d.h).unwrap(), d.x, d.y, W, H, 1.0), &mut text, &scroll, bar);
                    for y in 0..d.h as usize {
                        let (n, o) = (d.w as usize * 4, ((d.y as usize + y) * W as usize + d.x as usize) * 4);
                        back[o..o + n].copy_from_slice(&px[y * n..(y + 1) * n]);
                    }
                }
                let new = full(&mut text, &scroll, bar, &mut stage);
                assert_eq!(differ(&back, &new, W), None, "to {to}, bar {bar}, {step:?}");
            }
        }
    }

    /// Ticks and paints until nothing is asked for, `shows` being the pane that is painted:
    /// how many frames that took, and how many of them could move.
    fn frames(marks: &mut Marks, scrolls: &[Scroll], shows: usize, shown: &mut Pane, mut tick: impl FnMut(usize) -> Option<f32>) -> (usize, usize) {
        let (mut painted, mut moved) = (0, 0);
        for turn in 0..100 {
            let glide = tick(turn);
            for (i, s) in scrolls.iter().enumerate() {
                let (offset, running) = if i == shows { (glide.unwrap_or(shown.offset), glide.is_some()) } else { (s.offset(), false) };
                marks.ask(Mark { who: i, view: shown.view, offset, running, rows: (0.0, 300.0), moves: true }, Some(*shown));
            }
            if marks.is_empty() {
                return (painted, moved);
            }
            for m in marks.take() {
                moved += usize::from(m.moves);
            }
            painted += 1;
            shown.offset = glide.unwrap_or(shown.offset);
            marks.settle(|_| Some(*shown));
        }
        panic!("paints without end");
    }

    #[test]
    fn two_panes_in_one_place_come_to_rest() {
        let mut scrolls = [Scroll::default(), Scroll::default()];
        for (s, at) in scrolls.iter_mut().zip([40.0, 90.0]) {
            s.layout(1600.0, 300.0);
            s.jump(at);
        }
        let (mut marks, mut shown) = (Marks::default(), Pane { view: (0.0, 54.0, 390.0, 300.0), offset: 40.0 });
        assert_eq!(frames(&mut marks, &scrolls, 0, &mut shown, |_| None).0, 1, "one whole paint, then rest");
        assert_eq!(frames(&mut marks, &scrolls, 0, &mut shown, |_| None).0, 0);
        // The one that shows glides ten steps: the other one does not hold it back.
        assert_eq!(frames(&mut marks, &scrolls, 0, &mut shown, |t| (t < 10).then(|| 50.0 + t as f32)), (10, 10));
        // The hidden one goes elsewhere, and comes back: heard once each time.
        scrolls[1].jump(200.0);
        assert_eq!(frames(&mut marks, &scrolls, 0, &mut shown, |_| None).0, 1);
        scrolls[1].jump(90.0);
        assert_eq!(frames(&mut marks, &scrolls, 0, &mut shown, |_| None).0, 1);
        // Now the other pane is opened (the app paints it) and scrolls by itself.
        shown.offset = 90.0;
        marks.settle(|_| Some(shown));
        scrolls[0].jump(59.0);
        let steps = frames(&mut marks, &scrolls, 1, &mut shown, |t| (t < 10).then(|| 91.0 + t as f32));
        assert!(steps.0 <= 11 && steps.1 >= 9, "{steps:?}");
        // One step at rest of the pane that shows is painted.
        marks.ask(Mark { who: 1, view: shown.view, offset: 90.0, running: false, rows: (0.0, 300.0), moves: true }, Some(shown));
        assert!(!marks.is_empty());
    }

    #[test]
    fn two_marks_for_one_view_do_not_move_it() {
        let mark = |who, offset| Mark { who, view: (0.0, 0.0, 390.0, 300.0), offset, running: true, rows: (0.0, 300.0), moves: true };
        let shown = Some(Pane { view: (0.0, 0.0, 390.0, 300.0), offset: 0.0 });
        let mut marks = Marks::default();
        marks.ask(mark(1, 5.0), shown);
        marks.ask(mark(2, 9.0), shown);
        assert_eq!(marks.take().iter().map(|m| m.moves).collect::<Vec<_>>(), [false]);
        // The same scroll twice before a frame: its last word counts.
        marks.ask(mark(1, 5.0), shown);
        marks.ask(mark(1, 9.0), shown);
        assert_eq!(marks.take().iter().map(|m| (m.moves, m.offset)).collect::<Vec<_>>(), [(true, 9.0)]);
    }

    #[test]
    fn a_field_over_two_parts_that_stay_does_not_scroll() {
        let fixed = [((0.0, 500.0, 400.0, 40.0), false), ((0.0, 540.0, 400.0, 60.0), true)].map(|(r, solid)| Fixed { r, solid });
        assert!(covered(&fixed, (20.0, 520.0, 300.0, 60.0)) && covered(&fixed, (0.0, 499.5, 400.0, 101.0)));
        assert!(!covered(&fixed, (20.0, 480.0, 300.0, 60.0)) && !covered(&fixed, (20.0, 520.0, 300.0, 90.0)));
        assert!(!covered(&fixed[1..], (20.0, 520.0, 300.0, 60.0)) && !covered(&[], (0.0, 0.0, 10.0, 10.0)));
    }

    #[test]
    fn a_solid_bar_hides_the_tone_under_it() {
        let pane = Pane { view: (0.0, 0.0, 400.0, 600.0), offset: 100.0 };
        let fixed = [((0.0, 0.0, 400.0, 260.0), false), ((0.0, 0.0, 400.0, 54.0), true), ((0.0, 540.0, 400.0, 60.0), true), ((0.0, 500.0, 400.0, 40.0), false)];
        let fixed = fixed.map(|(r, solid)| Fixed { r, solid });
        let s = step(pane, 110.0, 1.0, (400, 600), (0.0, 600.0), &fixed, &[]).unwrap();
        assert_eq!((s.area.y, s.area.h), (260, 240));
        assert_eq!(s.paint, [IRect { x: 0, y: 54, w: 400, h: 206 }, IRect { x: 0, y: 500, w: 400, h: 40 }, IRect { x: 0, y: 490, w: 400, h: 10 }]);
        // A row covered in part is painted.
        let s = step(pane, 104.0, 1.25, (500, 750), (0.0, 600.0), &fixed, &[]).unwrap();
        assert_eq!(s.paint[0], IRect { x: 0, y: 67, w: 500, h: 258 });
    }

    #[test]
    fn what_cannot_move_is_painted_whole() {
        let pane = Pane { view: (0.0, 0.0, 400.0, 300.0), offset: 100.0 };
        let go = |to: f32, s: f32, damage: &[IRect]| step(pane, to, s, (800, 800), (0.0, 400.0), &[], damage);
        assert!(go(130.0, 1.0, &[]).is_some());
        assert!(go(130.0, 2.0, &[]).is_some_and(|s| s.up == 60));
        // Whole device pixels at a scale with a fraction, or not at all.
        assert!(go(130.0, 1.5, &[]).is_some_and(|s| s.up == 45));
        assert_eq!(go(131.0, 1.5, &[]), None);
        assert_eq!(go(390.0, 1.0, &[]), None);
        assert_eq!(go(130.0, 1.0, &[IRect::full(400, 300)]), None);
        // A row that changed is painted wherever it can be now.
        let s = go(130.0, 1.0, &[IRect { x: 10, y: 100, w: 50, h: 20 }]).unwrap();
        assert!(s.paint.contains(&IRect { x: 10, y: 70, w: 50, h: 80 }));
    }

    #[test]
    fn narrow_areas_move_both_ways() {
        let start: Vec<u8> = (0..6u8 * 4).flat_map(|i| [i; 4]).collect();
        let area = IRect { x: 1, y: 1, w: 2, h: 4 };
        let at = |p: &[u8], x: usize, y: usize| p[(y * 4 + x) * 4];
        let mut up = start.clone();
        shift(&mut up, 16, area, 1);
        assert_eq!((at(&up, 1, 1), at(&up, 2, 3), at(&up, 1, 4)), (9, 18, 17));
        assert_eq!((at(&up, 0, 1), at(&up, 3, 2)), (4, 11));
        let mut down = start;
        shift(&mut down, 16, area, -2);
        assert_eq!((at(&down, 1, 1), at(&down, 1, 3), at(&down, 2, 4)), (5, 5, 10));
    }
}
