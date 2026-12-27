//! A document's pages in one scrolling column, at a zoom: the canvas of a PDF
//! (or any paged document) viewer. LiteAura's PDF window lays pdf.js pages in
//! a scrolling box; this is the same canvas drawn on the CPU.
//!
//! The app gives the page sizes in points (as displayed, rotation applied) and
//! the area on screen; [`PageView`] places the pages (centered, a gap between
//! them), scrolls both ways (gliding up and down, sideways when the pages are
//! wider than the view), keeps the point under the pointer still while the
//! zoom changes and maps screen points to page points and back. It holds no
//! pixels: the app paints each visible page with [`PageView::paint`], which
//! draws the paper and its shadow and hands the page's screen rectangle to a
//! closure (pixels through [`blit`] or [`blit_scaled`], already cut to the view).
//!
//! Layout is O(pages) once per zoom; finding the visible pages is a binary
//! search, so a 1000-page document scrolls like a short one.

use std::ops::Range;

use resvg::tiny_skia::{Color, PixmapRef};

use crate::canvas::{self, Canvas};
use crate::geom::R;
use crate::scroll::Scroll;

/// Most and least zoom (device pixels per point).
pub const ZOOM_MIN: f32 = 0.1;
pub const ZOOM_MAX: f32 = 8.0;

#[derive(Debug)]
pub struct PageView {
    sizes: Vec<(f32, f32)>,
    zoom: f32,
    /// Space between pages and around them, in pixels.
    pub gap: f32,
    pub pad: f32,
    /// Each page's top in content pixels (at the zoom).
    tops: Vec<f32>,
    content_w: f32,
    content_h: f32,
    view: R,
    y: Scroll,
    x: f32,
    /// `x` as it was painted last.
    painted_x: std::cell::Cell<f32>,
}

impl Default for PageView {
    fn default() -> PageView {
        PageView { sizes: Vec::new(), zoom: 1.0, gap: 12.0, pad: 12.0, tops: Vec::new(), content_w: 0.0, content_h: 0.0, view: (0.0, 0.0, 0.0, 0.0), y: Scroll::default(), x: 0.0, painted_x: Default::default() }
    }
}

impl PageView {
    /// The page sizes in points (as shown); the position stays where it can.
    pub fn set_pages(&mut self, sizes: Vec<(f32, f32)>) {
        self.sizes = sizes;
        self.layout();
    }

    pub fn len(&self) -> usize {
        self.sizes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sizes.is_empty()
    }

    pub fn size(&self, i: usize) -> Option<(f32, f32)> {
        self.sizes.get(i).copied()
    }

    /// The area on screen the pages show in.
    pub fn set_view(&mut self, r: R) {
        self.view = r;
        self.layout();
    }

    pub fn view(&self) -> R {
        self.view
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// Content size in pixels at the zoom.
    pub fn content(&self) -> (f32, f32) {
        (self.content_w, self.content_h)
    }

    fn layout(&mut self) {
        let z = self.zoom;
        self.tops.clear();
        let mut y = self.pad;
        let mut w: f32 = 0.0;
        for &(pw, ph) in &self.sizes {
            self.tops.push(y);
            y += (ph * z).round() + self.gap;
            w = w.max((pw * z).round());
        }
        self.content_h = if self.sizes.is_empty() { 0.0 } else { y - self.gap + self.pad };
        self.content_w = w + 2.0 * self.pad;
        self.y.layout(self.content_h, self.view.3);
        self.x = self.x.clamp(0.0, self.max_x());
    }

    fn max_x(&self) -> f32 {
        (self.content_w - self.view.2).max(0.0)
    }

    /// The zoom that makes the widest page fill the view's width.
    pub fn fit_width(&self) -> f32 {
        let w = self.sizes.iter().map(|s| s.0).fold(0.0, f32::max);
        if w <= 0.0 {
            return 1.0;
        }
        ((self.view.2 - 2.0 * self.pad - 8.0) / w).clamp(ZOOM_MIN, ZOOM_MAX)
    }

    /// The zoom that shows page `i` whole.
    pub fn fit_page(&self, i: usize) -> f32 {
        let Some(&(w, h)) = self.sizes.get(i).or(self.sizes.first()) else { return 1.0 };
        let by_w = (self.view.2 - 2.0 * self.pad - 8.0) / w.max(1.0);
        let by_h = (self.view.3 - 2.0 * self.pad) / h.max(1.0);
        by_w.min(by_h).clamp(ZOOM_MIN, ZOOM_MAX)
    }

    /// Sets the zoom, keeping the content point under `anchor` (screen) where it
    /// is; `None` keeps the view's top center.
    pub fn set_zoom(&mut self, zoom: f32, anchor: Option<(f32, f32)>) {
        let zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        if (zoom - self.zoom).abs() < 1e-4 {
            return;
        }
        let (ax, ay) = anchor.unwrap_or((self.view.0 + self.view.2 / 2.0, self.view.1));
        // The anchor as (page, point on it), when it is on a page; else as a fraction.
        let held = self.at_near(ax, ay);
        let frac = (self.y.offset() + ay - self.view.1) / self.content_h.max(1.0);
        self.zoom = zoom;
        self.layout();
        match held {
            Some((i, px, py)) => {
                let (sx, sy) = self.to_screen(i, px, py);
                self.y.jump(self.y.offset() + sy - ay);
                self.x = (self.x + sx - ax).clamp(0.0, self.max_x());
            }
            None => self.y.jump(frac * self.content_h - (ay - self.view.1)),
        }
    }

    /// Page `i`'s left edge in content pixels.
    fn left(&self, i: usize) -> f32 {
        let w = (self.sizes[i].0 * self.zoom).round();
        // Centered in the view when the content is narrower, else in the content.
        let span = self.content_w.max(self.view.2);
        ((span - w) / 2.0).round()
    }

    /// Page `i` on screen (it may lie outside the view).
    pub fn page_rect(&self, i: usize) -> Option<R> {
        let &(w, h) = self.sizes.get(i)?;
        let x = self.view.0 + self.left(i) - self.x;
        let y = self.view.1 + self.tops[i] - self.y.offset();
        Some((x, y, (w * self.zoom).round(), (h * self.zoom).round()))
    }

    /// The pages that show (wholly or in part), in order.
    pub fn visible(&self) -> Range<usize> {
        if self.sizes.is_empty() {
            return 0..0;
        }
        let top = self.y.offset();
        let bottom = top + self.view.3;
        let first = self.tops.partition_point(|&t| t <= top).saturating_sub(1);
        let mut end = first;
        while end < self.tops.len() && self.tops[end] < bottom {
            end += 1;
        }
        first..end.max(first + 1).min(self.sizes.len())
    }

    /// The page being read: the one covering the view's upper third (the last
    /// page once the view reaches the end).
    pub fn current(&self) -> usize {
        if self.sizes.is_empty() {
            return 0;
        }
        if self.y.scrolls() && self.y.offset() >= self.content_h - self.view.3 - 1.0 {
            return self.sizes.len() - 1;
        }
        let line = self.y.offset() + self.view.3 / 3.0;
        self.tops.partition_point(|&t| t <= line).saturating_sub(1)
    }

    /// The page under a screen point and the point on it in page points
    /// (origin top left, y down).
    pub fn at(&self, x: f32, y: f32) -> Option<(usize, f32, f32)> {
        if !crate::geom::inside(self.view, x, y) {
            return None;
        }
        let (i, px, py) = self.at_near(x, y)?;
        let (w, h) = self.sizes[i];
        (px >= 0.0 && py >= 0.0 && px <= w && py <= h).then_some((i, px, py))
    }

    /// Like [`PageView::at`] but the nearest page, the point maybe off it.
    pub fn at_near(&self, x: f32, y: f32) -> Option<(usize, f32, f32)> {
        if self.sizes.is_empty() {
            return None;
        }
        let cy = y - self.view.1 + self.y.offset();
        let mut i = self.tops.partition_point(|&t| t <= cy).saturating_sub(1);
        // In the gap under a page: the nearer of the two.
        if i + 1 < self.tops.len() {
            let bottom = self.tops[i] + self.sizes[i].1 * self.zoom;
            if cy > bottom && cy - bottom > (self.tops[i + 1] - cy) {
                i += 1;
            }
        }
        let r = self.page_rect(i)?;
        Some((i, (x - r.0) / self.zoom, (y - r.1) / self.zoom))
    }

    /// A page point on screen.
    pub fn to_screen(&self, i: usize, px: f32, py: f32) -> (f32, f32) {
        let r = self.page_rect(i).unwrap_or_default();
        (r.0 + px * self.zoom, r.1 + py * self.zoom)
    }

    /// A rectangle `[x0, y0, x1, y1]` in page points on screen.
    pub fn rect_to_screen(&self, i: usize, r: [f32; 4]) -> R {
        let (x0, y0) = self.to_screen(i, r[0].min(r[2]), r[1].min(r[3]));
        let (x1, y1) = self.to_screen(i, r[0].max(r[2]), r[1].max(r[3]));
        (x0, y0, x1 - x0, y1 - y0)
    }

    /// Scrolls by `dx`, `dy` pixels (up and down glide); whether anything moved.
    pub fn scroll_by(&mut self, dx: f32, dy: f32) -> bool {
        let mut moved = false;
        if dy != 0.0 {
            moved |= self.y.by(dy);
        }
        if dx != 0.0 {
            let x = (self.x + dx).clamp(0.0, self.max_x());
            moved |= (x - self.x).abs() >= 0.5;
            self.x = x;
        }
        moved
    }

    /// Shows page `i` with its point `py` (points from its top) at the view's top.
    pub fn go_to(&mut self, i: usize, py: f32) {
        if i < self.tops.len() {
            let y = self.tops[i] + py * self.zoom - if py > 0.0 { 0.0 } else { self.pad };
            self.y.jump(y);
        }
    }

    /// Brings a rectangle of page `i` (points) into view, the least scroll needed.
    pub fn reveal(&mut self, i: usize, r: [f32; 4]) -> bool {
        if i >= self.tops.len() {
            return false;
        }
        let top = self.tops[i] + r[1].min(r[3]) * self.zoom - 40.0;
        let bottom = self.tops[i] + r[1].max(r[3]) * self.zoom + 40.0;
        let moved = self.y.reveal_page(top, bottom);
        let left = self.left(i) + r[0].min(r[2]) * self.zoom;
        let right = self.left(i) + r[0].max(r[2]) * self.zoom;
        if left < self.x || right > self.x + self.view.2 {
            self.x = (left - 40.0).clamp(0.0, self.max_x());
            return true;
        }
        moved
    }

    /// Scroll position in content pixels (x, y).
    pub fn offset(&self) -> (f32, f32) {
        (self.x, self.y.offset())
    }

    /// Jumps to a scroll position (no glide).
    pub fn jump(&mut self, x: f32, y: f32) {
        self.x = x.clamp(0.0, self.max_x());
        self.y.jump(y);
    }

    pub fn running(&self) -> bool {
        self.y.running()
    }

    /// Call with every paint, also one of another area: says how far the view is
    /// scrolled, so that the next step can move the pixels instead of drawing the
    /// pages again. Whether anything of the view is to be painted now.
    pub fn shows(&self, cv: &Canvas) -> bool {
        let v = self.view;
        self.painted_x.set(self.x);
        self.y.pane(cv, v);
        v.2 > 0.0 && cv.visible(v.0, v.1, v.2, v.3)
    }

    /// Call after anything that scrolls the view, and with every tick: repaints what the
    /// scroll needs, and nothing at rest. A change of what the pages show is still
    /// [`crate::app::Cx::mark_area`].
    pub fn mark_scrolled<A: crate::app::App>(&self, cx: &mut crate::app::Cx<A>, id: crate::app::Id) {
        if self.painted_x.replace(self.x) == self.x {
            cx.mark_scroll(id, self.view, &self.y);
        } else {
            // Sideways there are no pixels to move: painted whole.
            cx.mark_area(id, self.view);
        }
    }

    /// Paints the visible pages: shadow, white paper, then `page(cv, i, rect)`
    /// for each, where `rect` is the page on screen; everything is cut to the view.
    pub fn paint(&self, cv: &mut Canvas, mut page: impl FnMut(&mut Canvas, usize, R)) {
        let v = self.view;
        for i in self.visible() {
            let Some(r) = self.page_rect(i) else { continue };
            if !cv.visible(r.0 - 8.0, r.1 - 8.0, r.2 + 16.0, r.3 + 16.0) {
                continue;
            }
            // The shadow is cheap rings; cut to the view by hand where it pokes out.
            if r.1 - 6.0 >= v.1 && r.1 + r.3 + 8.0 <= v.1 + v.3 && r.0 - 6.0 >= v.0 && r.0 + r.2 + 6.0 <= v.0 + v.2 {
                canvas::shadow(cv, r.0, r.1, r.2, r.3, 2.0, 3, 0.05, 1.0);
            }
            fill_cut(cv, r, v, Color::WHITE);
            page(cv, i, r);
        }
    }

    /// The scrollbar at the view's right edge.
    pub fn paint_bar(&self, cv: &mut Canvas) {
        self.y.paint_bar(cv, self.view);
    }
}

/// `r` cut to `clip`, or `None` when nothing is left.
pub fn cut(r: R, clip: R) -> Option<R> {
    let x0 = r.0.max(clip.0);
    let y0 = r.1.max(clip.1);
    let x1 = (r.0 + r.2).min(clip.0 + clip.2);
    let y1 = (r.1 + r.3).min(clip.1 + clip.3);
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
}

/// Fills `r` cut to `clip` (an overlay on a page that may reach under a toolbar).
pub fn fill_cut(cv: &mut Canvas, r: R, clip: R, color: Color) {
    if let Some(c) = cut(r, clip) {
        canvas::fill_rect(cv, c.0, c.1, c.2, c.3, color);
    }
}

/// Lays `src` with its top left at (`x`, `y`) (whole pixels), only inside `clip`.
pub fn blit(cv: &mut Canvas, src: PixmapRef, x: f32, y: f32, clip: R) {
    let (x, y) = (x.round(), y.round());
    let Some(c) = cut((x, y, src.width() as f32, src.height() as f32), clip) else { return };
    let (sx, sy) = ((c.0.ceil() - x) as u32, (c.1.ceil() - y) as u32);
    let w = (c.2.floor() as u32).min(src.width().saturating_sub(sx));
    let h = (c.3.floor() as u32).min(src.height().saturating_sub(sy));
    if w > 0 && h > 0 {
        // Signed: the source may start above or left of the surface.
        canvas::blend_pixmap_px(cv, src, sx, sy, w, h, x as i32 + sx as i32, y as i32 + sy as i32);
    }
}

/// Draws `src` stretched over `dst` (bilinear), only inside `clip` and the
/// canvas: a low resolution picture standing in until the sharp one comes.
/// Opaque sources only (a page): the pixels are written, not blended.
pub fn blit_scaled(cv: &mut Canvas, src: PixmapRef, dst: R, clip: R) {
    stretch(cv, src, dst, clip, false);
}

/// The same with a source that lets some of what is under it through (a picture or a
/// drawing on a page).
pub fn blend_scaled(cv: &mut Canvas, src: PixmapRef, dst: R, clip: R) {
    stretch(cv, src, dst, clip, true);
}

fn stretch(cv: &mut Canvas, src: PixmapRef, dst: R, clip: R, blend: bool) {
    let Some(c) = cut(dst, clip).and_then(|c| cut(c, cv.clip())) else { return };
    // In device pixels.
    let k = cv.scale();
    let (c, dst) = if k == 1.0 { (c, dst) } else { ((c.0 * k, c.1 * k, c.2 * k, c.3 * k), (dst.0 * k, dst.1 * k, dst.2 * k, dst.3 * k)) };
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    if sw == 0 || sh == 0 || dst.2 < 1.0 || dst.3 < 1.0 {
        return;
    }
    let (ox, oy) = cv.origin();
    let stride = cv.raw_width() as usize * 4;
    let (x0, y0) = (c.0.floor() as i32, c.1.floor() as i32);
    let (x1, y1) = ((c.0 + c.2).ceil() as i32, (c.1 + c.3).ceil() as i32);
    // Already as large as it is shown, on whole pixels: there is nothing to stretch, and a copy
    // costs a tenth of looking at four pixels for each one.
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    if near(dst.2, sw as f32) && near(dst.3, sh as f32) && near(dst.0, dst.0.round()) && near(dst.1, dst.1.round()) {
        let (dx, dy) = (dst.0.round() as i32, dst.1.round() as i32);
        let (x0, y0) = (x0.max(dx).max(ox), y0.max(dy).max(oy));
        let (x1, y1) = (x1.min(dx + sw as i32).min(ox + cv.raw_width() as i32), y1.min(dy + sh as i32).min(oy + cv.raw_height() as i32));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        if blend {
            return canvas::blend_device(cv, src, (x0 - dx) as u32, (y0 - dy) as u32, (x1 - x0) as u32, (y1 - y0) as u32, x0, y0);
        }
        let (sdata, data, n) = (src.data(), cv.data_mut(), (x1 - x0) as usize * 4);
        for y in y0..y1 {
            let s = ((y - dy) as usize * sw + (x0 - dx) as usize) * 4;
            let d = (y - oy) as usize * stride + (x0 - ox) as usize * 4;
            data[d..d + n].copy_from_slice(&sdata[s..s + n]);
        }
        return;
    }
    let (fx, fy) = (sw as f32 / dst.2, sh as f32 / dst.3);
    let sdata = src.data();
    let data = cv.data_mut();
    // Horizontal sample positions, worked out once per call.
    let cols: Vec<(usize, usize, u32)> = (x0..x1)
        .map(|x| {
            let s = ((x as f32 + 0.5 - dst.0) * fx - 0.5).clamp(0.0, (sw - 1) as f32);
            let i = s as usize;
            (i, (i + 1).min(sw - 1), ((s - i as f32) * 256.0) as u32)
        })
        .collect();
    for y in y0..y1 {
        let ry = y - oy;
        if ry < 0 || ry as u32 >= cv_rows(data.len(), stride) {
            continue;
        }
        let s = ((y as f32 + 0.5 - dst.1) * fy - 0.5).clamp(0.0, (sh - 1) as f32);
        let j0 = s as usize;
        let j1 = (j0 + 1).min(sh - 1);
        let wy = ((s - j0 as f32) * 256.0) as u32;
        let (r0, r1) = (&sdata[j0 * sw * 4..(j0 + 1) * sw * 4], &sdata[j1 * sw * 4..(j1 + 1) * sw * 4]);
        let row = ry as usize * stride;
        for (k, &(i0, i1, wx)) in cols.iter().enumerate() {
            let rx = x0 + k as i32 - ox;
            if rx < 0 || (rx as usize) * 4 >= stride {
                continue;
            }
            let d = row + rx as usize * 4;
            let at = |ch: usize| {
                let a = r0[i0 * 4 + ch] as u32 * (256 - wx) + r0[i1 * 4 + ch] as u32 * wx;
                let b = r1[i0 * 4 + ch] as u32 * (256 - wx) + r1[i1 * 4 + ch] as u32 * wx;
                (a * (256 - wy) + b * wy) >> 16
            };
            let left = if blend { 255 - at(3) } else { 0 };
            if left == 255 {
                continue;
            }
            for ch in 0..4 {
                data[d + ch] = (at(ch) + (data[d + ch] as u32 * left + 127) / 255).min(255) as u8;
            }
        }
    }
}

fn cv_rows(len: usize, stride: usize) -> u32 {
    (len / stride.max(1)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(n: usize) -> PageView {
        let mut v = PageView::default();
        v.set_view((0.0, 40.0, 600.0, 400.0));
        v.set_pages(vec![(500.0, 700.0); n]);
        v
    }

    #[test]
    fn a_picture_with_holes_shows_the_paper() {
        let mut pm = resvg::tiny_skia::Pixmap::new(20, 20).unwrap();
        pm.fill(Color::WHITE);
        let mut pic = resvg::tiny_skia::Pixmap::new(10, 10).unwrap();
        for p in &mut pic.pixels_mut()[..50] {
            *p = resvg::tiny_skia::PremultipliedColorU8::from_rgba(200, 0, 0, 255).unwrap();
        }
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, 20, 20);
        blend_scaled(&mut cv, pic.as_ref(), (0.0, 0.0, 20.0, 20.0), (0.0, 0.0, 20.0, 20.0));
        let at = |x: u32, y: u32| pm.pixel(x, y).map(|p| (p.red(), p.green(), p.alpha())).unwrap();
        assert_eq!((at(5, 3), at(5, 18)), ((200, 0, 255), (255, 255, 255)));
    }

    /// At its own size a picture is copied: the same pixels as next to that size, wherever it
    /// is cut and wherever the canvas begins.
    #[test]
    fn at_its_own_size_it_is_the_picture() {
        let mut pic = resvg::tiny_skia::Pixmap::new(30, 20).unwrap();
        for (i, p) in pic.pixels_mut().iter_mut().enumerate() {
            *p = resvg::tiny_skia::PremultipliedColorU8::from_rgba((i % 251) as u8, (i % 7) as u8, (i / 30) as u8, 255).unwrap();
        }
        for (x, y, clip, origin) in [(5.0, 4.0, (0.0, 0.0, 60.0, 40.0), (0, 0)), (-6.0, -3.0, (0.0, 0.0, 60.0, 40.0), (0, 0)), (12.0, 9.0, (15.0, 11.0, 20.0, 9.0), (14, 10)), (50.0, 30.0, (0.0, 0.0, 60.0, 40.0), (2, 3))] {
            for blend in [false, true] {
                let mut pm = resvg::tiny_skia::Pixmap::new(40, 24).unwrap();
                stretch(&mut Canvas::new(pm.as_mut(), origin.0, origin.1, 60, 40), pic.as_ref(), (x, y, 30.0, 20.0), clip, blend);
                for v in 0..24 {
                    for u in 0..40 {
                        let (sx, sy) = ((u + origin.0) as f32, (v + origin.1) as f32);
                        let there = crate::geom::inside(clip, sx, sy) && sx >= x && sx < x + 30.0 && sy >= y && sy < y + 20.0;
                        let want = if there { pic.pixel((sx - x) as u32, (sy - y) as u32) } else { Some(resvg::tiny_skia::PremultipliedColorU8::TRANSPARENT) };
                        assert_eq!(pm.pixel(u, v), want, "{x},{y} cut {clip:?} at {u},{v}, blend {blend}");
                    }
                }
            }
        }
    }

    #[test]
    fn lays_out_and_finds_visible_pages() {
        let mut v = view(300);
        assert_eq!(v.visible(), 0..1);
        assert_eq!(v.current(), 0);
        let r = v.page_rect(0).unwrap();
        assert_eq!((r.0, r.1, r.2, r.3), (50.0, 52.0, 500.0, 700.0));
        v.jump(0.0, 712.0 * 150.0);
        assert!(v.visible().contains(&150));
        assert_eq!(v.current(), 150);
        assert!(v.visible().len() <= 2);
    }

    #[test]
    fn maps_points_both_ways() {
        let v = view(3);
        let (i, px, py) = v.at(300.0, 152.0).unwrap();
        assert_eq!((i, px, py), (0, 250.0, 100.0));
        assert_eq!(v.to_screen(0, 250.0, 100.0), (300.0, 152.0));
        assert!(v.at(10.0, 152.0).is_none());
        assert!(v.at(300.0, 10.0).is_none());
    }

    #[test]
    fn zoom_keeps_the_anchor_still() {
        let mut v = view(10);
        v.jump(0.0, 2000.0);
        let before = v.at(300.0, 200.0).unwrap();
        v.set_zoom(2.0, Some((300.0, 200.0)));
        let after = v.at_near(300.0, 200.0).unwrap();
        assert_eq!(before.0, after.0);
        assert!((before.1 - after.1).abs() < 1.0 && (before.2 - after.2).abs() < 1.0, "{before:?} {after:?}");
        // Wider than the view: it scrolls sideways.
        assert!(v.content().0 > 600.0);
        assert!(v.scroll_by(50.0, 0.0));
    }

    #[test]
    fn fits() {
        let v = view(2);
        assert!((v.fit_width() - (600.0 - 24.0 - 8.0) / 500.0).abs() < 1e-4);
        assert!((v.fit_page(0) - (400.0 - 24.0) / 700.0).abs() < 1e-4);
    }

    #[test]
    fn scaled_blit_stays_in_the_clip() {
        use resvg::tiny_skia::Pixmap;
        let mut src = Pixmap::new(2, 2).unwrap();
        src.fill(Color::from_rgba8(255, 0, 0, 255));
        let mut dst = Pixmap::new(20, 20).unwrap();
        {
            let mut cv = Canvas::new(dst.as_mut(), 0, 0, 20, 20);
            blit_scaled(&mut cv, src.as_ref(), (0.0, 0.0, 20.0, 20.0), (5.0, 5.0, 10.0, 10.0));
        }
        assert_eq!(dst.pixel(0, 0).unwrap().alpha(), 0);
        assert_eq!(dst.pixel(7, 7).unwrap().red(), 255);
        assert_eq!(dst.pixel(15, 15).unwrap().alpha(), 0);
    }

    #[test]
    fn a_picture_past_the_top_left_keeps_its_place() {
        use crate::canvas::Canvas;
        use resvg::tiny_skia::{Pixmap, PixmapMut};
        // Each source pixel says where it comes from.
        let mut src = Pixmap::new(40, 40).unwrap();
        for (i, p) in src.data_mut().chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(&[(i % 40) as u8, (i / 40) as u8, 0, 255]);
        }
        let mut px = vec![0; 30 * 30 * 4];
        let mut cv = Canvas::scaled(PixmapMut::from_bytes(&mut px, 30, 30).unwrap(), 0, 0, 30, 30, 1.0);
        blit(&mut cv, src.as_ref(), -10.0, -7.0, (0.0, 5.0, 30.0, 25.0));
        let at = |x: usize, y: usize| (px[(y * 30 + x) * 4], px[(y * 30 + x) * 4 + 1], px[(y * 30 + x) * 4 + 3]);
        assert_eq!(at(0, 5), (10, 12, 255));
        assert_eq!(at(29, 29), (39, 36, 255));
        assert_eq!(at(0, 4).2, 0);
    }
}
