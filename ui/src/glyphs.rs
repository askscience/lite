//! Glyphs of a document's own fonts. [`crate::text`] draws the interface's faces;
//! a word processor or a slide sets text in any face, shaped by its own layout.
//! The app gives each glyph's outline once; its coverage is kept and copied from
//! then on, at quarter pixel positions, so a page repaints in the time of one copy
//! per glyph.

use std::collections::HashMap;

use resvg::tiny_skia::{FillRule, Mask, Path, PathBuilder, Transform};

use crate::canvas::Canvas;

/// A glyph at a size: `size` in device pixels per em, in 1/16.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Glyph {
    pub face: u32,
    pub gid: u32,
    size: u32,
    sub: u8,
    /// Synthetic styles: any bits the app's outline depends on.
    pub style: u8,
}

struct Cover {
    left: i32,
    top: i32,
    w: u32,
    h: u32,
    a: Box<[u8]>,
}

/// The coverages kept, dropped all together past [`GlyphCache::BUDGET`].
#[derive(Default)]
pub struct GlyphCache {
    map: HashMap<Glyph, Option<Cover>>,
    bytes: usize,
}

/// A glyph taller than this is filled as a path instead (a title at 400 %).
const MAX_PX: f32 = 160.0;

impl GlyphCache {
    /// Bytes of coverage kept: some screens of text in several sizes.
    pub const BUDGET: usize = 3 << 20;

    pub fn clear(&mut self) {
        self.map.clear();
        self.bytes = 0;
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Draws glyph `gid` of `face` with its origin at (`x`, `y`) (logical), `px` logical
    /// pixels per em, in opaque or translucent `color` (straight RGBA). `outline`
    /// gives the outline for one em = 1, y down; it is called once per size.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, cv: &mut Canvas, face: u32, gid: u32, style: u8, px: f32, x: f32, y: f32, color: [u8; 4], outline: impl FnOnce() -> Option<Path>) {
        let s = cv.scale();
        let (ox, oy) = cv.origin();
        let (dx, dy) = (x * s - ox as f32, y * s - oy as f32);
        let size = px * s;
        // Far outside the damage: nothing to look up.
        let reach = size * 2.0;
        if dx > cv.raw_width() as f32 + reach || dx < -reach || dy > cv.raw_height() as f32 + reach || dy < -reach || size < 1.0 {
            return;
        }
        if size > MAX_PX {
            let Some(p) = outline() else { return };
            let c = resvg::tiny_skia::Color::from_rgba8(color[0], color[1], color[2], color[3]);
            let t = Transform::from_row(size, 0.0, 0.0, size, dx, dy);
            cv.pixmap_mut().fill_path(&p, &crate::canvas::paint(c), FillRule::Winding, t, None);
            return;
        }
        let sub = ((dx - dx.floor()) * 4.0) as u8 & 3;
        let key = Glyph { face, gid, size: (size * 16.0).round() as u32, sub, style };
        if !self.map.contains_key(&key) {
            if self.bytes > Self::BUDGET {
                self.clear();
            }
            let c = outline().and_then(|p| cover(&p, size, f32::from(sub) / 4.0));
            self.bytes += 64 + c.as_ref().map_or(0, |c| c.a.len());
            self.map.insert(key, c);
        }
        let Some(Some(c)) = self.map.get(&key) else { return };
        blend(cv, c, dx.floor() as i32, dy.round() as i32, color);
    }
}

fn cover(path: &Path, size: f32, sub: f32) -> Option<Cover> {
    let b = path.bounds();
    let left = (b.left() * size + sub).floor() as i32 - 1;
    let top = (b.top() * size).floor() as i32 - 1;
    let w = ((b.right() * size + sub).ceil() as i32 + 1 - left).clamp(1, 1024) as u32;
    let h = ((b.bottom() * size).ceil() as i32 + 1 - top).clamp(1, 1024) as u32;
    let mut m = Mask::new(w, h)?;
    m.fill_path(path, FillRule::Winding, true, Transform::from_row(size, 0.0, 0.0, size, sub - left as f32, -top as f32));
    let mut a: Box<[u8]> = m.data().into();
    // Small dark text is thin without hinting: lift the edges a little.
    if size < 24.0 {
        for v in a.iter_mut() {
            let c = u32::from(*v);
            *v = (c + c * (255 - c) / 255 * 2 / 5).min(255) as u8;
        }
    }
    Some(Cover { left, top, w, h, a })
}

fn blend(cv: &mut Canvas, c: &Cover, x: i32, y: i32, color: [u8; 4]) {
    let (rw, rh) = (cv.raw_width() as i32, cv.raw_height() as i32);
    let (x, y) = (x + c.left, y + c.top);
    let (x0, y0) = (x.max(0), y.max(0));
    let (x1, y1) = ((x + c.w as i32).min(rw), (y + c.h as i32).min(rh));
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let [r, g, b, a] = color.map(u32::from);
    let data = cv.data_mut();
    for py in y0..y1 {
        let row = &c.a[((py - y) as usize * c.w as usize + (x0 - x) as usize)..][..(x1 - x0) as usize];
        let out = &mut data[(py as usize * rw as usize + x0 as usize) * 4..][..(x1 - x0) as usize * 4];
        for (px, &m) in out.chunks_exact_mut(4).zip(row) {
            if m == 0 {
                continue;
            }
            let k = u32::from(m) * a / 255;
            let q = 255 - k;
            px[0] = ((r * k + u32::from(px[0]) * q + 127) / 255) as u8;
            px[1] = ((g * k + u32::from(px[1]) * q + 127) / 255) as u8;
            px[2] = ((b * k + u32::from(px[2]) * q + 127) / 255) as u8;
            px[3] = (k + (u32::from(px[3]) * q + 127) / 255) as u8;
        }
    }
}

/// Builds an outline from its segments: 0 move, 1 line, 2 quadratic, 3 cubic, 4 close.
pub fn path_of(segments: impl Iterator<Item = (u8, [f32; 6])>) -> Option<Path> {
    let mut b = PathBuilder::new();
    for (k, p) in segments {
        match k {
            0 => b.move_to(p[0], p[1]),
            1 => b.line_to(p[0], p[1]),
            2 => b.quad_to(p[0], p[1], p[2], p[3]),
            3 => b.cubic_to(p[0], p[1], p[2], p[3], p[4], p[5]),
            _ => b.close(),
        }
    }
    b.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use resvg::tiny_skia::Pixmap;

    fn square() -> Option<Path> {
        path_of([(0, [0.0, -0.5, 0.0, 0.0, 0.0, 0.0]), (1, [0.5, -0.5, 0.0, 0.0, 0.0, 0.0]), (1, [0.5, 0.0, 0.0, 0.0, 0.0, 0.0]), (1, [0.0, 0.0, 0.0, 0.0, 0.0, 0.0]), (4, [0.0; 6])].into_iter())
    }

    #[test]
    fn drawn_once_and_cut_to_the_damage() {
        let mut g = GlyphCache::default();
        let mut pm = Pixmap::new(20, 20).unwrap();
        pm.fill(resvg::tiny_skia::Color::WHITE);
        let mut calls = 0;
        for x in [2.0, 10.0, 2.0] {
            let mut cv = Canvas::new(pm.as_mut(), 0, 0, 20, 20);
            g.draw(&mut cv, 1, 7, 0, 10.0, x, 12.0, [0, 0, 0, 255], || {
                calls += 1;
                square()
            });
        }
        assert_eq!(calls, 1);
        let at = |x: usize, y: usize| pm.data()[(y * 20 + x) * 4];
        assert_eq!((at(4, 9), at(4, 5), at(12, 9), at(8, 9)), (0, 255, 0, 255));
        // A canvas for a part of the surface gets that part of the glyph.
        let mut part = Pixmap::new(3, 3).unwrap();
        let mut cv = Canvas::new(part.as_mut(), 3, 8, 20, 20);
        g.draw(&mut cv, 1, 7, 0, 10.0, 2.0, 12.0, [255, 0, 0, 255], square);
        assert_eq!(&part.data()[..4], &[255, 0, 0, 255]);
    }
}
