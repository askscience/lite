//! The drawing target.
//!
//! A [`Canvas`] stands for a rectangle (the clip) of a surface of logical size
//! `width()`×`height()`. Painting code always uses surface coordinates; the canvas
//! moves them into its own pixels and skips calls that fall outside the clip, so the
//! same painting code serves a full frame and a small damaged area.

use resvg::tiny_skia::{
    Color, FillRule, FilterQuality, Mask, Paint, Path, PathBuilder, Pattern, Pixmap, PixmapMut, PixmapPaint, PixmapRef, Rect, Shader,
    SpreadMode, Stroke, Transform,
};

use crate::geom::R;

pub struct Canvas<'a> {
    pm: PixmapMut<'a>,
    /// Clip origin in device pixels.
    ox: f32,
    oy: f32,
    /// Surface size in logical pixels.
    w: u32,
    h: u32,
    /// Device pixels per logical pixel (the output's scale; 1 on the netbook).
    s: f32,
    /// Controls painted here say what they are ([`crate::access`]).
    asks: bool,
    /// How far what is painted is moved from its place ([`Canvas::shifted`]), logical.
    moved: (f32, f32),
    /// How many of the surface's pixels one of its units is ([`zoomed`]).
    zoom: f32,
    /// What an opaque card painted later will hide ([`Canvas::cover`]).
    cover: Option<R>,
}

thread_local! {
    static PAINT_SCALE: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
    /// Device pixels of the largest surface painted so far.
    static PAINT_PIXELS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The scale of the surface being painted (or last painted): for code that
/// prepares pictures (covers, thumbnails) at the device size outside a canvas.
pub fn paint_scale() -> f32 {
    PAINT_SCALE.with(|s| s.get())
}

/// Bytes a cache of pictures made for the screen may keep: `floor`, or twice
/// the largest surface painted so far when that is more. What a window shows at
/// once always fits: under a fixed limit a large HiDPI window threw out pictures
/// still on show, asked for them again, and they flickered without end.
pub fn picture_budget(floor: usize) -> usize {
    floor.max(PAINT_PIXELS.with(|p| p.get()).saturating_mul(4 * 2))
}

/// A surface of `dw` x `dh` device pixels at scale `s` is about to be painted.
pub(crate) fn set_paint_target(s: f32, dw: u32, dh: u32) {
    PAINT_SCALE.with(|c| c.set(s));
    PAINT_PIXELS.with(|p| p.set(p.get().max(dw as usize * dh as usize)));
}

pub fn paint(color: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.shader = Shader::SolidColor(color);
    p.anti_alias = true;
    // Opaque solid fills take tiny-skia's fast path.
    p.force_hq_pipeline = false;
    p
}

impl<'a> Canvas<'a> {
    /// A canvas whose pixels are the area at (`ox`, `oy`) of a `w`×`h` surface,
    /// one pixel per logical pixel.
    pub fn new(pm: PixmapMut<'a>, ox: u32, oy: u32, w: u32, h: u32) -> Canvas<'a> {
        Canvas { pm, ox: ox as f32, oy: oy as f32, w, h, s: 1.0, asks: false, moved: (0.0, 0.0), zoom: 1.0, cover: None }
    }

    /// A canvas for a surface of `w`×`h` logical pixels drawn at `scale` device
    /// pixels per logical pixel (HiDPI): `pm` holds the device pixels at
    /// (`ox`, `oy`), in device pixels. Painting code keeps logical coordinates;
    /// shapes, text and icons are drawn at the device resolution.
    pub fn scaled(pm: PixmapMut<'a>, ox: u32, oy: u32, w: u32, h: u32, scale: f32) -> Canvas<'a> {
        Canvas { pm, ox: ox as f32, oy: oy as f32, w, h, s: if scale > 0.0 { scale } else { 1.0 }, asks: false, moved: (0.0, 0.0), zoom: 1.0, cover: None }
    }

    /// Whether the controls painted here should say what they are ([`crate::access`]).
    #[inline]
    pub fn asks(&self) -> bool {
        self.asks
    }

    pub(crate) fn ask(&mut self, on: bool) {
        self.asks = on;
    }

    /// Lets a layer of `from` (a canvas of its own, its corner at (`x`, `y`) of
    /// `from`) tell of its controls where `from` does.
    pub fn part_of(mut self, from: &Canvas, x: f32, y: f32) -> Canvas<'a> {
        self.asks = from.asks;
        self.moved = (from.moved.0 + x * from.zoom, from.moved.1 + y * from.zoom);
        self.zoom = from.zoom;
        self.cover = from.cover.filter(|_| (x, y) == (0.0, 0.0));
        self
    }

    /// `r` and what shows of the canvas, where they are on the surface.
    pub(crate) fn on_surface(&self, r: R) -> (R, R) {
        let ((dx, dy), z) = (self.moved, self.zoom);
        let on = |r: R| (r.0 * z + dx, r.1 * z + dy, r.2 * z, r.3 * z);
        (on(r), on(self.clip()))
    }

    /// Surface width in logical pixels (not the clip's).
    pub fn width(&self) -> u32 {
        self.w
    }

    pub fn height(&self) -> u32 {
        self.h
    }

    /// Device pixels per logical pixel: 1, 2, or a fraction (1.25, 1.5).
    #[inline]
    pub fn scale(&self) -> f32 {
        self.s
    }

    /// The area of the surface this canvas paints, in logical pixels.
    pub fn clip(&self) -> R {
        let s = self.s;
        (self.ox / s, self.oy / s, self.pm.width() as f32 / s, self.pm.height() as f32 / s)
    }

    /// Says that an opaque card will be painted over `r` (inside its rounded
    /// corners): until `None`, what lies wholly under it is not [`visible`](Self::visible),
    /// so a page that asks skips those rows and pictures.
    pub fn cover(&mut self, r: Option<R>) {
        self.cover = r;
    }

    /// Whether anything inside `(x, y, w, h)` (logical) can show on this canvas.
    #[inline]
    pub fn visible(&self, x: f32, y: f32, w: f32, h: f32) -> bool {
        if let Some(c) = self.cover {
            if x >= c.0 && y >= c.1 && x + w <= c.0 + c.2 && y + h <= c.1 + c.3 {
                return false;
            }
        }
        let s = self.s;
        x * s < self.ox + self.pm.width() as f32 && y * s < self.oy + self.pm.height() as f32 && (x + w) * s > self.ox && (y + h) * s > self.oy
    }

    /// A logical coordinate in device pixels, rounded: where a whole-pixel edge lands.
    #[inline]
    pub fn dev(&self, v: f32) -> i32 {
        crate::geom::px(v * self.s) as i32
    }

    #[inline]
    fn shift(&self, t: Transform) -> Transform {
        let t = if self.s == 1.0 { t } else { t.post_scale(self.s, self.s) };
        if self.ox == 0.0 && self.oy == 0.0 {
            t
        } else {
            t.post_translate(-self.ox, -self.oy)
        }
    }

    fn path_visible(&self, path: &Path, t: Transform, pad: f32) -> bool {
        let b = path.bounds();
        match b.transform(t) {
            Some(b) => self.visible(b.x() - pad, b.y() - pad, b.width() + 2.0 * pad, b.height() + 2.0 * pad),
            None => true,
        }
    }

    /// Fills the whole clip: an opaque or clear color replaces what is there, a
    /// translucent one is laid over it (so a translucent window body painted on
    /// the runtime's opaque base stays opaque; on a cleared area both are the same).
    pub fn fill(&mut self, c: Color) {
        if c.alpha() >= 1.0 || c.alpha() <= 0.0 {
            self.pm.fill(c);
        } else {
            let (ox, oy) = self.origin();
            let (w, h) = (self.pm.width() as i32, self.pm.height() as i32);
            blend_px(self, ox, oy, w, h, c);
        }
    }

    pub fn fill_rect(&mut self, r: Rect, paint: &Paint, t: Transform, mask: Option<&Mask>) {
        if t.is_identity() && !self.visible(r.x(), r.y(), r.width(), r.height()) {
            return;
        }
        let t = self.shift(t);
        self.pm.fill_rect(r, paint, t, mask);
    }

    pub fn fill_path(&mut self, path: &Path, paint: &Paint, rule: FillRule, t: Transform, mask: Option<&Mask>) {
        if !self.path_visible(path, t, 1.0) {
            return;
        }
        let t = self.shift(t);
        if mask.is_some() {
            return self.pm.fill_path(path, paint, rule, t, mask);
        }
        self.whole(path, t, 1.0, |pm, t| pm.fill_path(path, paint, rule, t, None));
    }

    /// A path in device pixels, for what stands on whole ones.
    fn fill_device_path(&mut self, path: &Path, paint: &Paint) {
        let t = Transform::from_translate(-self.ox, -self.oy);
        self.whole(path, t, 1.0, |pm, t| pm.fill_path(path, paint, FillRule::Winding, t, None));
    }

    /// Runs `draw` with room for all of `path` when it is small and reaches past the
    /// canvas: the rasterizer cuts a curve at the edge of the pixels it has, and the cut
    /// moves its edge by a hair, so a part painted alone would not be the same as in a
    /// whole paint.
    fn whole(&mut self, path: &Path, t: Transform, pad: f32, draw: impl FnOnce(&mut PixmapMut, Transform)) {
        const MOST: i32 = 300 * 300;
        let (pw, ph) = (self.pm.width() as i32, self.pm.height() as i32);
        let Some(b) = path.bounds().transform(t) else { return draw(&mut self.pm, t) };
        let (x0, y0) = ((b.left() - pad).floor() as i32, (b.top() - pad).floor() as i32);
        let (w, h) = ((b.right() + pad).ceil() as i32 - x0, (b.bottom() + pad).ceil() as i32 - y0);
        let inside = x0 >= 0 && y0 >= 0 && x0 + w <= pw && y0 + h <= ph;
        if inside || w <= 0 || h <= 0 || w.saturating_mul(h) > MOST {
            return draw(&mut self.pm, t);
        }
        let Some(mut room) = Pixmap::new(w as u32, h as u32) else { return };
        let (l, r) = (x0.max(0), (x0 + w).min(pw));
        if r <= l {
            // Nothing of it shows.
            return;
        }
        let n = (r - l) as usize * 4;
        let spans = |y: i32| ((y * pw + l) as usize * 4, ((y - y0) * w + l - x0) as usize * 4);
        for y in y0.max(0)..(y0 + h).min(ph) {
            let (at, to) = spans(y);
            room.data_mut()[to..to + n].copy_from_slice(&self.pm.data_mut()[at..at + n]);
        }
        draw(&mut room.as_mut(), t.post_translate(-x0 as f32, -y0 as f32));
        for y in y0.max(0)..(y0 + h).min(ph) {
            let (at, to) = spans(y);
            self.pm.data_mut()[at..at + n].copy_from_slice(&room.data()[to..to + n]);
        }
    }

    pub fn stroke_path(&mut self, path: &Path, paint: &Paint, stroke: &Stroke, t: Transform, mask: Option<&Mask>) {
        if !self.path_visible(path, t, stroke.width + 1.0) {
            return;
        }
        let t = self.shift(t);
        if mask.is_some() {
            return self.pm.stroke_path(path, paint, stroke, t, mask);
        }
        let pad = (stroke.width * self.s).max(1.0) * stroke.miter_limit.clamp(1.0, 4.0);
        self.whole(path, t, pad, |pm, t| pm.stroke_path(path, paint, stroke, t, None));
    }

    /// Draws `src` (one pixel per logical pixel) at logical (`x`, `y`). On a
    /// scaled canvas it is enlarged: pictures that should stay sharp at HiDPI
    /// are made at the device size and laid with [`blend_device`].
    pub fn draw_pixmap(&mut self, x: i32, y: i32, src: PixmapRef, paint: &PixmapPaint, t: Transform, mask: Option<&Mask>) {
        let (sw, sh) = (src.width() as f32, src.height() as f32);
        if let Some(b) = Rect::from_xywh(x as f32, y as f32, sw, sh).and_then(|r| r.transform(t)) {
            if !self.visible(b.x(), b.y(), b.width(), b.height()) {
                return;
            }
        }
        // Whole-pixel copy at full opacity: integer blend, no pipeline.
        if t.is_identity() && mask.is_none() && paint.opacity >= 1.0 && paint.blend_mode == resvg::tiny_skia::BlendMode::SourceOver {
            return blend_pixmap_px(self, src, 0, 0, src.width(), src.height(), x, y);
        }
        if self.s != 1.0 {
            let mut p = paint.clone();
            if p.quality == FilterQuality::Nearest && self.s.fract() != 0.0 {
                p.quality = FilterQuality::Bilinear;
            }
            let t = self.shift(t.pre_translate(x as f32, y as f32));
            self.pm.draw_pixmap(0, 0, src, &p, t, mask);
            return;
        }
        // Whole-pixel moves without scaling: blit with integer offsets.
        if t.is_identity() {
            self.pm.draw_pixmap(x - self.ox as i32, y - self.oy as i32, src, paint, Transform::identity(), mask);
        } else {
            let t = self.shift(t);
            self.pm.draw_pixmap(x, y, src, paint, t, mask);
        }
    }

    /// Draws `src`, made at the device resolution (its size is the logical size
    /// times [`Canvas::scale`]), with its top left at logical (`x`, `y`): one
    /// source pixel per device pixel, so it stays sharp at any scale.
    pub fn draw_device_pixmap(&mut self, x: f32, y: f32, src: PixmapRef, paint: &PixmapPaint) {
        let (dx, dy) = (self.dev(x), self.dev(y));
        let s = self.s;
        if !self.visible(dx as f32 / s, dy as f32 / s, src.width() as f32 / s, src.height() as f32 / s) {
            return;
        }
        if paint.opacity >= 1.0 && paint.blend_mode == resvg::tiny_skia::BlendMode::SourceOver {
            return blend_device(self, src, 0, 0, src.width(), src.height(), dx, dy);
        }
        self.pm.draw_pixmap(dx - self.ox as i32, dy - self.oy as i32, src, paint, Transform::identity(), None);
    }

    /// `ink`, or white where it is a dark one and what is painted under the control at `r` is
    /// nearly black: the controls every window has stay readable over a player or a photo,
    /// which are dark in a light theme too. Looks at the first point of `r` on this canvas, so
    /// a part of the control painted again has the ink of the rest; call it before anything
    /// of the control is painted.
    pub fn ink_over(&self, r: R, ink: Color) -> Color {
        let first = |a: f32, len: f32, o: f32| (self.dev(a + 1.0) - o as i32).max(0).min(self.dev(a + len) - o as i32 - 1);
        let (px, py) = (first(r.0, r.2, self.ox), first(r.1, r.3, self.oy));
        if px < 0 || py < 0 {
            return ink;
        }
        let Some(p) = self.pm.as_ref().pixel(px as u32, py as u32) else { return ink };
        let dark = p.alpha() > 200 && p.red().max(p.green()).max(p.blue()) < 40;
        if dark && crate::color::luminance(ink) < 0.18 { Color::from_rgba(1.0, 1.0, 1.0, ink.alpha() * 0.94).unwrap_or(ink) } else { ink }
    }

    /// Raw premultiplied RGBA pixels of the clip, `raw_width()` device pixels per row.
    pub fn data_mut(&mut self) -> &mut [u8] {
        self.pm.data_mut()
    }

    /// Clip width in device pixels.
    pub fn raw_width(&self) -> u32 {
        self.pm.width()
    }

    /// Clip height in device pixels.
    pub fn raw_height(&self) -> u32 {
        self.pm.height()
    }

    /// Clip origin in device pixels (surface pixels at scale 1).
    pub fn origin(&self) -> (i32, i32) {
        (self.ox as i32, self.oy as i32)
    }

    /// The pixmap, for code that draws on its own (resvg); apply [`Canvas::offset`].
    pub fn pixmap_mut(&mut self) -> &mut PixmapMut<'a> {
        &mut self.pm
    }

    /// The transform that brings logical surface coordinates into the pixmap.
    pub fn offset(&self) -> Transform {
        self.shift(Transform::identity())
    }

    /// Runs `draw` with everything it paints moved `dx` pixels right and `dy`
    /// down (whole pixels): a pane laid out at rest is painted where a slide has
    /// it, with no new layout. What lands outside the surface is cut off.
    pub fn shifted(&mut self, dx: f32, dy: f32, draw: impl FnOnce(&mut Canvas)) {
        let (dx, dy) = ((dx.round() * self.s).round(), (dy.round() * self.s).round());
        let moved = self.moved;
        self.moved = (moved.0 + dx / self.s * self.zoom, moved.1 + dy / self.s * self.zoom);
        self.ox -= dx;
        self.oy -= dy;
        let cover = self.cover.take();
        draw(self);
        self.cover = cover;
        self.ox += dx;
        self.oy += dy;
        self.moved = moved;
    }
}

// ---------- shapes ----------

/// src-over of `color` on a rectangle of whole device pixels (`x`, `y`, `w`,
/// `h` in device pixels): for drawings made at the device resolution.
pub fn fill_device_rect(cv: &mut Canvas, x: i32, y: i32, w: i32, h: i32, color: Color) {
    blend_px(cv, x, y, w, h, color);
}

/// Lays `color` over the lower part of `r`, from nothing at `from` (0 to 1 of its
/// height) to `strength` at its bottom: what a title on a picture stands on. It grows
/// evenly with a `bend` of 1, sooner with less. The bottom corners are cut round like the
/// picture's.
pub fn shade_down(cv: &mut Canvas, r: R, radius: f32, from: f32, color: Color, strength: f32, bend: f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let (x0, x1, y1) = (cv.dev(r.0), cv.dev(r.0 + r.2), cv.dev(r.1 + r.3));
    let y0 = cv.dev(r.1 + r.3 * from);
    let rad = radius * cv.scale();
    let (top, bottom) = (cv.origin().1, cv.origin().1 + cv.raw_height() as i32);
    for y in y0.max(top)..y1.min(bottom) {
        let t = (y as f32 + 0.5 - y0 as f32) / (y1 - y0).max(1) as f32;
        let c = crate::color::fade(color, strength * if bend == 1.0 { t } else { t.powf(bend) });
        let dy = y as f32 + 0.5 - (y1 as f32 - rad);
        let inset = if dy > 0.0 { rad - (rad * rad - dy * dy).max(0.0).sqrt() } else { 0.0 };
        let whole = inset.ceil() as i32;
        blend_px(cv, x0 + whole, y, x1 - x0 - 2 * whole, 1, c);
        // The pixel the curve crosses.
        let part = whole as f32 - inset;
        if whole > 0 && part > 0.05 {
            for x in [x0 + whole - 1, x1 - whole] {
                blend_px(cv, x, y, 1, 1, crate::color::fade(c, part));
            }
        }
    }
}

/// The body `r` with corners `radius`, `from` at its top going over to `to` within `over`
/// px, and `to` below: the ground of a page's menus, in the tone and then the page. One
/// color for each row of device pixels, mixed as the eye sees them; both colors opaque. In
/// plain greys ([`crate::tint::grey`]) it is `to` alone.
pub fn tone_body(cv: &mut Canvas, r: R, radius: f32, over: f32, from: Color, to: Color) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let from = if crate::tint::grey() { to } else { from };
    let s = cv.scale();
    let (x0, y0, x1, y1) = (cv.dev(r.0), cv.dev(r.1), cv.dev(r.0 + r.2), cv.dev(r.1 + r.3));
    let rad = (radius * s).min((x1 - x0) as f32 / 2.0).min((y1 - y0) as f32 / 2.0).max(0.0);
    let (top, bottom) = (cv.origin().1, cv.origin().1 + cv.raw_height() as i32);
    let (a, b) = (crate::color::to_oklab(from), crate::color::to_oklab(to));
    let plain = from == to;
    for y in y0.max(top)..y1.min(bottom) {
        let mid = y as f32 + 0.5;
        let t = (mid - y0 as f32) / (over * s).max(1.0);
        let c = if plain || t >= 1.0 { to } else { crate::color::from_oklab([0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t), 1.0) };
        // How far into the round of a corner this row is.
        let dy = (y0 as f32 + rad - mid).max(mid - (y1 as f32 - rad));
        let mut side = 0;
        if dy > 0.0 {
            side = ((rad - (rad * rad - dy * dy).max(0.0).sqrt()).ceil() as i32 + 1).min((x1 - x0) / 2);
            for i in 0..side {
                let dx = (rad - i as f32 - 0.5).max(0.0);
                let part = (rad + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
                if part > 0.0 {
                    blend_px(cv, x0 + i, y, 1, 1, crate::color::fade(c, part));
                    blend_px(cv, x1 - 1 - i, y, 1, 1, crate::color::fade(c, part));
                }
            }
        }
        blend_px(cv, x0 + side, y, x1 - x0 - 2 * side, 1, c);
    }
}

/// Writes `px` over every pixel of `area` (premultiplied RGBA). Sixteen bytes per
/// store: a `copy_from_slice` of four bytes is a call of memcpy for every pixel,
/// which was most of the time of a full repaint on the netbook.
pub(crate) fn fill_px(area: &mut [u8], px: [u8; 4]) {
    let mut four = [0u8; 16];
    for (i, b) in four.iter_mut().enumerate() {
        *b = px[i & 3];
    }
    let mut chunks = area.chunks_exact_mut(16);
    for c in &mut chunks {
        let c: &mut [u8; 16] = c.try_into().unwrap();
        *c = four;
    }
    for (d, s) in chunks.into_remainder().iter_mut().zip(four) {
        *d = s;
    }
}

/// src-over of one premultiplied color on whole pixels, two channels per multiply
/// (SWAR): several times faster than the general pipeline for translucent fills.
fn blend_px(cv: &mut Canvas, x: i32, y: i32, w: i32, h: i32, c: Color) {
    let (ox, oy) = cv.origin();
    let (rw, rh) = (cv.raw_width() as i32, cv.raw_height() as i32);
    let x0 = (x - ox).max(0);
    let y0 = (y - oy).max(0);
    let x1 = (x + w - ox).min(rw);
    let y1 = (y + h - oy).min(rh);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let p = c.premultiply().to_color_u8();
    // A clear color changes nothing: a menu's backdrop is one, as large as the screen.
    if p.alpha() == 0 {
        return;
    }
    let src = [p.red(), p.green(), p.blue(), p.alpha()];
    let inv = 255 - p.alpha() as u16;
    let stride = rw as usize * 4;
    let data = cv.data_mut();
    // 16 bytes (4 pixels) per step, in 16-bit lanes: the compiler turns this into
    // SSE2 multiplies (pmullw), which every x86-64 CPU has. One short loop for each step
    // over copies: written as one over the line itself, half of it stayed byte by byte.
    let mut src16 = [0u8; 16];
    for (i, b) in src16.iter_mut().enumerate() {
        *b = src[i & 3];
    }
    for row in y0..y1 {
        let line = &mut data[row as usize * stride + x0 as usize * 4..row as usize * stride + x1 as usize * 4];
        if inv == 0 {
            fill_px(line, src);
            continue;
        }
        let (chunks, rest) = line.as_chunks_mut::<16>();
        for c in chunks {
            // Counted loops over arrays: what an iterator does here stays a call.
            let (under, mut t) = (*c, [0u16; 16]);
            for j in 0..16 {
                t[j] = under[j] as u16 * inv + 128;
            }
            for t in &mut t {
                *t = (*t + (*t >> 8)) >> 8;
            }
            for j in 0..16 {
                c[j] = (t[j] as u8).wrapping_add(src16[j]);
            }
        }
        for (j, b) in rest.iter_mut().enumerate() {
            let t = *b as u16 * inv + 128;
            *b = src[j & 3].wrapping_add(((t + (t >> 8)) >> 8) as u8);
        }
    }
}

/// src-over of an area of a premultiplied pixmap (one pixel per logical pixel)
/// at logical (`x`, `y`). At scale 1 a straight integer blend; on a scaled
/// canvas the area is enlarged (each pixel a block at integer scales, filtered
/// at fractional ones). Pictures made at the device size go through
/// [`blend_device`] instead and stay sharp.
pub fn blend_pixmap_px(cv: &mut Canvas, src: PixmapRef, sx: u32, sy: u32, w: u32, h: u32, x: i32, y: i32) {
    let s = cv.scale();
    if s == 1.0 {
        return blend_device(cv, src, sx, sy, w, h, x, y);
    }
    if !cv.visible(x as f32, y as f32, w as f32, h as f32) {
        return;
    }
    if s.fract() == 0.0 {
        return blend_blocks(cv, src, sx, sy, w, h, x, y, s as i32);
    }
    let Some(rect) = Rect::from_xywh(x as f32, y as f32, w as f32, h as f32) else { return };
    let shader = Pattern::new(src, SpreadMode::Pad, FilterQuality::Bilinear, 1.0, Transform::from_translate(x as f32 - sx as f32, y as f32 - sy as f32));
    let p = Paint { shader, anti_alias: false, ..Paint::default() };
    cv.fill_rect(rect, &p, Transform::identity(), None);
}

/// [`blend_pixmap_px`] at an integer scale `k`: each source pixel becomes a
/// `k`×`k` block, with the same integer blend.
#[allow(clippy::too_many_arguments)]
fn blend_blocks(cv: &mut Canvas, src: PixmapRef, sx: u32, sy: u32, w: u32, h: u32, x: i32, y: i32, k: i32) {
    let (ox, oy) = cv.origin();
    let (rw, rh) = (cv.raw_width() as i32, cv.raw_height() as i32);
    let (dx, dy) = (x * k, y * k);
    let (i0, i1) = ((ox - dx).max(0), (rw + ox - dx).min(w as i32 * k));
    let (j0, j1) = ((oy - dy).max(0), (rh + oy - dy).min(h as i32 * k));
    if i0 >= i1 || j0 >= j1 {
        return;
    }
    let sw = src.width() as usize;
    let sdata = src.data();
    let stride = rw as usize * 4;
    let data = cv.data_mut();
    for j in j0..j1 {
        let srow = (sy as usize + (j / k) as usize) * sw + sx as usize;
        let drow = (dy + j - oy) as usize * stride;
        for i in i0..i1 {
            let si = (srow + (i / k) as usize) * 4;
            let s = &sdata[si..si + 4];
            let a = s[3];
            if a == 0 {
                continue;
            }
            let di = drow + (dx + i - ox) as usize * 4;
            let d = &mut data[di..di + 4];
            if a == 255 {
                // One 32-bit store; `copy_from_slice` calls memcpy for every pixel.
                let d: &mut [u8; 4] = d.try_into().unwrap();
                *d = [s[0], s[1], s[2], s[3]];
                continue;
            }
            let inv = 255 - a as u16;
            for c in 0..4 {
                let t = d[c] as u16 * inv + 128;
                d[c] = s[c].wrapping_add(((t + (t >> 8)) >> 8) as u8);
            }
        }
    }
}

/// src-over of an area of a premultiplied pixmap on whole device pixels, with
/// (`x`, `y`) in device pixels: for pictures made at the canvas's own
/// resolution (layers, glyphs, icons rendered at the device size).
pub fn blend_device(cv: &mut Canvas, src: PixmapRef, sx: u32, sy: u32, w: u32, h: u32, x: i32, y: i32) {
    let (ox, oy) = cv.origin();
    let (rw, rh) = (cv.raw_width() as i32, cv.raw_height() as i32);
    // The part of the source that lands on the canvas, worked out once.
    let (i0, i1) = ((ox - x).max(0), (rw + ox - x).min(w as i32));
    let (j0, j1) = ((oy - y).max(0), (rh + oy - y).min(h as i32));
    if i0 >= i1 || j0 >= j1 {
        return;
    }
    let sw = src.width() as usize;
    let sdata = src.data();
    let stride = rw as usize * 4;
    let data = cv.data_mut();
    let n = (i1 - i0) as usize * 4;
    for j in j0..j1 {
        let si = ((sy as usize + j as usize) * sw + sx as usize + i0 as usize) * 4;
        let di = (y + j - oy) as usize * stride + (x + i0 - ox) as usize * 4;
        blend_row(&mut data[di..di + n], &sdata[si..si + n]);
    }
}

/// Lays a row of premultiplied pixels over another: runs of opaque pixels are
/// copied whole (a window's inside is mostly opaque), clear ones skipped.
#[inline]
fn blend_row(d: &mut [u8], s: &[u8]) {
    let len = s.len();
    let mut k = 0;
    while k < len {
        let a = s[k + 3];
        if a == 255 {
            let mut e = k + 4;
            // Eight at a time: most of a window is one such run.
            while let Some(p) = s.get(e..e + 32).filter(|p| p.as_chunks::<4>().0.iter().fold(255, |all, p| all & p[3]) == 255) {
                e += p.len();
            }
            while e < len && s[e + 3] == 255 {
                e += 4;
            }
            d[k..e].copy_from_slice(&s[k..e]);
            k = e;
            continue;
        }
        if a != 0 {
            let inv = 255 - a as u16;
            for c in 0..4 {
                let t = d[k + c] as u16 * inv + 128;
                d[k + c] = s[k + c].wrapping_add(((t + (t >> 8)) >> 8) as u8);
            }
        }
        k += 4;
    }
}

pub fn fill_rect(cv: &mut Canvas, x: f32, y: f32, w: f32, h: f32, color: Color) {
    if !cv.visible(x, y, w, h) {
        return;
    }
    // Whole pixels: no anti-aliasing to do, blend directly. On a scaled canvas
    // the edges snap to device pixels (rounded the same way for every shape, so
    // rectangles that touch still touch).
    if x.fract() == 0.0 && y.fract() == 0.0 && w.fract() == 0.0 && h.fract() == 0.0 {
        if cv.scale() == 1.0 {
            return blend_px(cv, x as i32, y as i32, w as i32, h as i32, color);
        }
        let (x0, y0, x1, y1) = (cv.dev(x), cv.dev(y), cv.dev(x + w), cv.dev(y + h));
        return blend_px(cv, x0, y0, (x1 - x0).max(1), (y1 - y0).max(1), color);
    }
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        let mut p = paint(color);
        // Rectangles on whole pixels need no anti-aliasing.
        p.anti_alias = !(x.fract() == 0.0 && y.fract() == 0.0 && w.fract() == 0.0 && h.fract() == 0.0);
        cv.fill_rect(r, &p, Transform::identity(), None);
    }
}

/// `v` on the grid the rasterizer counts on (1/256 px). Points on it add up exactly, so a
/// curve has the same edge wherever a scroll puts it.
fn fine(v: f32) -> f32 {
    (v * 256.0 + 0.502).floor() / 256.0
}

pub fn rrect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let (x, y, w, h) = (fine(x), fine(y), fine(w), fine(h));
    let r = fine(r.min(w / 2.0).min(h / 2.0).max(0.0)).min(w / 2.0).min(h / 2.0);
    // Cubic corners (kappa) look rounder than quadratics at the same cost.
    let k = fine(r * 0.447_715);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - k, y, x + w, y + k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - k, x + w - k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + k, y + h, x, y + h - k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + k, x + k, y, x + r, y);
    pb.close();
    pb.finish()
}

pub fn fill_rrect(cv: &mut Canvas, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color) {
    if w <= 0.0 || h <= 0.0 || !cv.visible(x - 1.0, y - 1.0, w + 2.0, h + 2.0) {
        return;
    }
    if r < 0.5 {
        return fill_rect(cv, x, y, w, h, color);
    }
    let r = r.min(w / 2.0).min(h / 2.0);
    let s = cv.scale();
    let (x0, y0, x1, y1) = (cv.dev(x), cv.dev(y), cv.dev(x + w), cv.dev(y + h));
    let rd = (r * s).round() as i32;
    if x1 - x0 > 2 * rd + 1 && y1 - y0 > 2 * rd + 1 {
        // Its edges fall on whole pixels of the screen, as a browser lays its boxes: the
        // straight parts are plain rectangles (fast blend), only the four corners go through
        // the rasterizer. Rows whose height has a fraction, or that scroll by one, were
        // rasterized whole: most of the time of a scrolled list on the netbook.
        blend_px(cv, x0, y0 + rd, x1 - x0, y1 - y0 - 2 * rd, color);
        blend_px(cv, x0 + rd, y0, x1 - x0 - 2 * rd, rd, color);
        blend_px(cv, x0 + rd, y1 - rd, x1 - x0 - 2 * rd, rd, color);
        // In device pixels: divided by a scale with a fraction and multiplied again, a corner
        // would land a hair beside the pixel, another one wherever a scroll puts it.
        let (r, k) = (rd as f32, fine(rd as f32 * 0.447_715));
        let (l, t, e, b) = (x0 as f32 + r, y0 as f32 + r, x1 as f32 - r, y1 as f32 - r);
        for (cx, cy, sx, sy) in [(l, t, -1.0, -1.0), (e, t, 1.0, -1.0), (l, b, -1.0, 1.0), (e, b, 1.0, 1.0)] {
            if !cv.visible(cx.min(cx + sx * r) / s, cy.min(cy + sy * r) / s, r / s, r / s) {
                continue;
            }
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy);
            pb.line_to(cx + sx * r, cy);
            pb.cubic_to(cx + sx * r, cy + sy * (r - k), cx + sx * (r - k), cy + sy * r, cx, cy + sy * r);
            pb.close();
            if let Some(path) = pb.finish() {
                cv.fill_device_path(&path, &paint(color));
            }
        }
        return;
    }
    if let Some(path) = rrect_path(x, y, w, h, r) {
        cv.fill_path(&path, &paint(color), FillRule::Winding, Transform::identity(), None);
    }
}

pub fn fill_circle(cv: &mut Canvas, cx: f32, cy: f32, r: f32, color: Color) {
    if !cv.visible(cx - r - 1.0, cy - r - 1.0, 2.0 * r + 2.0, 2.0 * r + 2.0) {
        return;
    }
    if let Some(path) = rrect_path(cx - r, cy - r, 2.0 * r, 2.0 * r, r) {
        cv.fill_path(&path, &paint(color), FillRule::Winding, Transform::identity(), None);
    }
}

/// The area between two rounded rectangles (`inner` inside `outer`): only the band
/// is rasterized, not the hidden middle.
pub fn fill_ring(cv: &mut Canvas, outer: (f32, f32, f32, f32, f32), inner: (f32, f32, f32, f32, f32), color: Color) {
    let (x, y, w, h, _) = outer;
    if !cv.visible(x - 1.0, y - 1.0, w + 2.0, h + 2.0) {
        return;
    }
    if ring_parts(cv, outer, inner, color) {
        return;
    }
    let mut pb = PathBuilder::new();
    for (x, y, w, h, r) in [outer, inner] {
        if let Some(p) = rrect_path(x, y, w, h, r) {
            pb.push_path(&p);
        }
    }
    if let Some(path) = pb.finish() {
        cv.fill_path(&path, &paint(color), FillRule::EvenOdd, Transform::identity(), None);
    }
}

/// The band of a large box on whole pixels, corner by corner with rectangles between
/// them: nothing as large as the box goes through the rasterizer. False when the ring is
/// not such a box.
fn ring_parts(cv: &mut Canvas, (x, y, w, h, r): (f32, f32, f32, f32, f32), inner: (f32, f32, f32, f32, f32), color: Color) -> bool {
    let d = inner.0 - x;
    let ri = r - d;
    let whole = [x, y, w, h, r, d, cv.scale()].iter().all(|v| v.fract() == 0.0);
    if !whole || d <= 0.0 || ri <= 0.0 || inner != (x + d, y + d, w - 2.0 * d, h - 2.0 * d, ri) || w < 4.0 * r || h < 4.0 * r {
        return false;
    }
    for (x, y, w, h) in [(x + r, y, w - 2.0 * r, d), (x + r, y + h - d, w - 2.0 * r, d), (x, y + r, d, h - 2.0 * r), (x + w - d, y + r, d, h - 2.0 * r)] {
        fill_rect(cv, x, y, w, h, color);
    }
    // The control points stand on the rasterizer's grid, see [`fine`].
    let (ko, ki) = (fine(r * 0.447_715), fine(ri * 0.447_715));
    for (cx, cy, sx, sy) in [(x + r, y + r, -1.0, -1.0), (x + w - r, y + r, 1.0, -1.0), (x + r, y + h - r, -1.0, 1.0), (x + w - r, y + h - r, 1.0, 1.0)] {
        if !cv.visible(cx.min(cx + sx * r), cy.min(cy + sy * r), r, r) {
            continue;
        }
        let at = |a: f32, b: f32| (cx + sx * a, cy + sy * b);
        let mut pb = PathBuilder::new();
        let ((ax, ay), (bx, by), (px, py), (qx, qy)) = (at(r, 0.0), at(r, r - ko), at(r - ko, r), at(0.0, r));
        pb.move_to(ax, ay);
        pb.cubic_to(bx, by, px, py, qx, qy);
        let ((ax, ay), (bx, by), (px, py), (qx, qy)) = (at(0.0, ri), at(ri - ki, ri), at(ri, ri - ki), at(ri, 0.0));
        pb.line_to(ax, ay);
        pb.cubic_to(bx, by, px, py, qx, qy);
        pb.close();
        if let Some(path) = pb.finish() {
            cv.fill_path(&path, &paint(color), FillRule::Winding, Transform::identity(), None);
        }
    }
    true
}

/// A soft drop shadow around a rounded rectangle, sized as `layers` stacked
/// rings of `alpha` (what it was drawn as before): reaching `2 × layers` px out,
/// dropped `dy` px, and about as heavy as the rings in all (a third darker at
/// the body's edge, where the smooth falloff starts). See [`soft_shadow`].
pub fn shadow(cv: &mut Canvas, x: f32, y: f32, w: f32, h: f32, r: f32, layers: u32, alpha: f32, dy: f32) {
    let rings = 1.0 - (1.0 - alpha.clamp(0.0, 1.0)).powi(layers as i32);
    let edge = (rings * 1.3).min(1.0);
    soft_shadow(cv, (x, y, w, h, r), layers as f32 * 2.0, dy, crate::color::rgba(0, 0, 0, edge));
}

/// How dark a shadow is at `t` of its reach (0 at the body's edge, 1 at its
/// end): an S-curve with no slope at either end, the edge of a blurred box
/// (CSS `box-shadow`), so neither its start nor its end shows as a line.
#[inline]
fn shadow_falloff(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// Signed distance from (`px`, `py`) to the rounded rectangle `(x, y, w, h, r)`
/// (negative inside).
#[inline]
fn rrect_distance(px: f32, py: f32, (x, y, w, h, r): (f32, f32, f32, f32, f32)) -> f32 {
    let (hw, hh) = (w / 2.0, h / 2.0);
    let r = r.min(hw).min(hh).max(0.0);
    let qx = (px - x - hw).abs() - (hw - r);
    let qy = (py - y - hh).abs() - (hh - r);
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// A soft drop shadow of `color` (its alpha is the darkness at the body's
/// edge) around the rounded body `(x, y, w, h, r)`: a smooth falloff
/// ([`shadow_falloff`]) computed per device pixel, so it shows no rings or
/// bands at any scale, reaching `spread` px out and dropped `dy` px. Nothing is
/// laid under the body itself (a see-through body shows no shadow through it).
/// Only the part of the ring on this canvas is computed; cards drawn often go
/// through a cached frame instead ([`crate::widgets::card`]).
pub fn soft_shadow(cv: &mut Canvas, body: (f32, f32, f32, f32, f32), spread: f32, dy: f32, color: Color) {
    let (x, y, w, h, r) = body;
    let a0 = color.alpha();
    if a0 <= 0.0 || spread <= 0.0 || w <= 0.0 || h <= 0.0 {
        return;
    }
    let (bx, by, bw, bh) = (x - spread, y - spread + dy.min(0.0), w + 2.0 * spread, h + 2.0 * spread + dy.abs());
    if !cv.visible(bx, by, bw, bh) {
        return;
    }
    let s = cv.scale();
    let (ox, oy) = (cv.ox, cv.oy);
    let (cw, ch) = (cv.pm.width() as i32, cv.pm.height() as i32);
    // The ring's box in canvas pixels.
    let i0 = ((bx * s - ox).floor() as i32).max(0);
    let j0 = ((by * s - oy).floor() as i32).max(0);
    let i1 = (((bx + bw) * s - ox).ceil() as i32).min(cw);
    let j1 = (((by + bh) * s - oy).ceil() as i32).min(ch);
    if i1 <= i0 || j1 <= j0 {
        return;
    }
    // Inside this box nothing shows: under the body, away from its corners.
    let rr = r.min(w / 2.0).min(h / 2.0);
    let (hx0, hx1) = ((x + rr) * s - ox, (x + w - rr) * s - ox);
    let (hy0, hy1) = ((y + 1.0) * s - oy, (y + h - 1.0) * s - oy);
    let (vx0, vx1) = ((x + 1.0) * s - ox, (x + w - 1.0) * s - ox);
    let (vy0, vy1) = ((y + rr) * s - oy, (y + h - rr) * s - oy);
    let c = color.premultiply();
    let (cr, cg, cb) = (c.red(), c.green(), c.blue());
    let src = (cr / a0.max(1e-6), cg / a0.max(1e-6), cb / a0.max(1e-6));
    let shadow_body = (x, y + dy, w, h, r);
    let stride = cw as usize * 4;
    let data = cv.pm.data_mut();
    // Off the corners the darkness is that of the pixel beside it, along the top and the
    // bottom, or of the one above, along the sides; and a ground of one color takes it the
    // same way. What came out there is written again: three pixels of four on a popup.
    let (mx0, mx1) = ((x + rr + 1.0) * s - ox, (x + w - rr - 1.0) * s - ox);
    let (my0, my1) = ((y + dy.max(0.0) + rr + 1.0) * s - oy, (y + dy.min(0.0) + h - rr - 1.0) * s - oy);
    let word = |p: &[u8]| u32::from_ne_bytes([p[0], p[1], p[2], p[3]]);
    let mut above: Vec<Option<(u32, u32)>> = vec![None; (i1 - i0) as usize];
    for j in j0..j1 {
        let fy = j as f32 + 0.5;
        let py = (fy + oy) / s;
        let row = j as usize * stride;
        let along = fy > my0 && fy < my1;
        let mut beside: Option<(u32, u32)> = None;
        let mut i = i0;
        while i < i1 {
            let fx = i as f32 + 0.5;
            // Skip the run hidden under the body.
            if (fy > hy0 && fy < hy1 && fx > hx0 && fx < hx1) || (fy > vy0 && fy < vy1 && fx > vx0 && fx < vx1) {
                let end = if fy > vy0 && fy < vy1 { vx1 } else { hx1 };
                i = (end.floor() as i32).max(i + 1);
                continue;
            }
            let k = row + i as usize * 4;
            let before = word(&data[k..k + 4]);
            let level = fx > mx0 && fx < mx1;
            let known = if along { &mut above[(i - i0) as usize] } else { &mut beside };
            if let Some((_, after)) = known.filter(|n| (along || level) && n.0 == before) {
                data[k..k + 4].copy_from_slice(&after.to_ne_bytes());
                i += 1;
                continue;
            }
            let px = (fx + ox) / s;
            let d = rrect_distance(px, py, shadow_body);
            if d >= spread {
                if along || level {
                    *known = Some((before, before));
                }
                i += 1;
                continue;
            }
            let mut a = if d <= 0.0 { a0 } else { a0 * shadow_falloff(d / spread) };
            // Cut out under the body, with the body's anti-aliased edge.
            let inside = (0.5 - rrect_distance(px, py, body) * s).clamp(0.0, 1.0);
            a *= 1.0 - inside;
            if a > 0.5 / 255.0 {
                let px = &mut data[k..k + 4];
                let keep = 1.0 - a;
                let blend = |d: u8, sc: f32| (d as f32 * keep + sc * a * 255.0 + 0.5).min(255.0) as u8;
                px[0] = blend(px[0], src.0);
                px[1] = blend(px[1], src.1);
                px[2] = blend(px[2], src.2);
                px[3] = blend(px[3], 1.0);
            }
            if along || level {
                *known = Some((before, word(&data[k..k + 4])));
            }
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use resvg::tiny_skia::Pixmap;

    #[test]
    fn dark_ink_turns_white_only_over_black() {
        let mut pm = Pixmap::new(20, 20).unwrap();
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, 20, 20);
        let (black, white) = (Color::BLACK, Color::WHITE);
        let at = |x: f32, y: f32| (x, y, 8.0, 8.0);
        assert_eq!(cv.ink_over(at(4.0, 4.0), black), black, "nothing painted");
        fill_rect(&mut cv, 0.0, 0.0, 20.0, 10.0, black);
        assert!(cv.ink_over(at(4.0, 4.0), black).red() > 0.9);
        assert_eq!(cv.ink_over(at(4.0, 4.0), white), white);
        fill_rect(&mut cv, 0.0, 0.0, 20.0, 20.0, white);
        assert_eq!(cv.ink_over(at(4.0, 4.0), black), black);
        assert_eq!(cv.ink_over(at(-9.0, 50.0), black), black, "not on the canvas");
    }

    #[test]
    fn a_part_of_a_button_has_the_ink_of_the_whole() {
        // The area painted again starts inside the button, or ends in it.
        let button = (10.0, 10.0, 34.0, 34.0);
        for (ox, oy) in [(0, 0), (20, 25), (0, 30), (43, 43)] {
            for scale in [1.0, 2.0] {
                let mut pm = Pixmap::new(40, 40).unwrap();
                let k = scale as u32;
                let mut cv = Canvas::scaled(pm.as_mut(), ox * k, oy * k, 100, 100, scale);
                fill_rect(&mut cv, 0.0, 0.0, 100.0, 100.0, Color::BLACK);
                assert!(cv.ink_over(button, Color::BLACK).red() > 0.9, "{ox} {oy} {scale}");
            }
        }
    }

    #[test]
    fn what_a_card_hides_is_not_visible() {
        let mut pm = Pixmap::new(100, 100).unwrap();
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, 100, 100);
        assert!(cv.visible(20.0, 20.0, 10.0, 10.0));
        cv.cover(Some((10.0, 10.0, 50.0, 50.0)));
        assert!(!cv.visible(20.0, 20.0, 10.0, 10.0));
        assert!(cv.visible(5.0, 20.0, 10.0, 10.0) && cv.visible(0.0, 0.0, 100.0, 100.0));
        cv.shifted(5.0, 0.0, |cv| assert!(cv.visible(20.0, 20.0, 10.0, 10.0)));
        cv.cover(None);
        assert!(cv.visible(20.0, 20.0, 10.0, 10.0));
    }

    /// A list as wide as what is painted goes straight onto it, one beside other things
    /// through a layer: the same pixels, and nothing outside.
    #[test]
    fn a_cut_as_wide_as_the_canvas_is_the_same_picture() {
        let draw = |cv: &mut Canvas| {
            fill_rrect(cv, -5.0, 4.4, 60.0, 58.6, 13.0, Color::from_rgba8(200, 40, 40, 90));
            fill_rrect(cv, 3.0, 30.0, 30.0, 20.0, 6.0, Color::from_rgba8(40, 90, 200, 255));
        };
        let ground = Color::from_rgba8(30, 30, 40, 255);
        let mut narrow = Pixmap::new(40, 80).unwrap();
        narrow.fill(ground);
        clipped(&mut Canvas::new(narrow.as_mut(), 0, 0, 40, 80), (0.0, 10.0, 40.0, 40.0), draw);
        let mut wide = Pixmap::new(41, 80).unwrap();
        wide.fill(ground);
        clipped(&mut Canvas::new(wide.as_mut(), 0, 0, 41, 80), (0.0, 10.0, 40.0, 40.0), draw);
        for y in 0..80 {
            for x in 0..40 {
                let (a, b) = (narrow.pixel(x, y).unwrap(), wide.pixel(x, y).unwrap());
                let near = [(a.red(), b.red()), (a.green(), b.green()), (a.blue(), b.blue())].iter().all(|(a, b)| a.abs_diff(*b) <= 2);
                assert!(near, "{x},{y}: {a:?} {b:?}");
            }
        }
        assert_eq!(narrow.pixel(20, 5), wide.pixel(40, 40), "over the cut");
        assert_eq!(narrow.pixel(20, 55), wide.pixel(40, 40), "under it");
    }

    /// The edges of a box fall on whole pixels, so a row that scrolls by a fraction is
    /// plain rectangles and round corners.
    #[test]
    fn a_box_has_sharp_edges_wherever_it_is() {
        let c = Color::from_rgba8(0, 0, 0, 128);
        let mut pm = Pixmap::new(60, 60).unwrap();
        fill_rrect(&mut Canvas::new(pm.as_mut(), 0, 0, 60, 60), 4.3, 6.6, 40.0, 38.3, 8.0, c);
        let a = |x, y| pm.pixel(x, y).unwrap().alpha();
        assert_eq!([a(3, 25), a(4, 25), a(43, 25), a(44, 25)], [0, 128, 128, 0]);
        assert_eq!([a(24, 6), a(24, 7), a(24, 44), a(24, 45)], [0, 128, 128, 0]);
        assert!(a(4, 7) < 40 && a(12, 15) == 128);
    }

    #[test]
    fn pictures_on_show_always_fit() {
        // A maximised window on a 3072 x 1920 screen, then a small menu.
        assert_eq!(picture_budget(6 << 20), 6 << 20);
        set_paint_target(2.0, 3072, 1920);
        set_paint_target(2.0, 300, 200);
        assert_eq!(picture_budget(6 << 20), 3072 * 1920 * 4 * 2);
    }

    /// What the shadow takes over from the pixel beside or above is what it would have
    /// computed: every pixel is that of a canvas which shows nothing else.
    #[test]
    fn a_shadow_is_the_same_pixel_by_pixel() {
        let (w, h) = (90u32, 100u32);
        for (body, spread, dy, scale) in [((20.0, 18.0, 44.0, 50.0, 10.0), 16.0, 5.0, 1.0), ((20.5, 20.3, 40.0, 46.0, 0.0), 12.0, -3.0, 1.0), ((14.0, 12.0, 16.0, 20.0, 4.0), 8.0, 2.0, 1.5)] {
            let shade = Color::from_rgba8(10, 20, 40, 120);
            let mut pm = Pixmap::new(w, h).unwrap();
            // Clear, then two colors in stripes both ways.
            for (i, p) in pm.data_mut().chunks_exact_mut(4).enumerate() {
                let (x, y) = (i as u32 % w, i as u32 / w);
                if x > 25 && (x / 7 + y / 5) % 3 != 0 {
                    p.copy_from_slice(if y > 70 { &[90, 60, 30, 255] } else { &[20, 30, 10, 90] });
                }
            }
            let base = pm.clone();
            let size = ((w as f32 / scale) as u32, (h as f32 / scale) as u32);
            soft_shadow(&mut Canvas::scaled(pm.as_mut(), 0, 0, size.0, size.1, scale), body, spread, dy, shade);
            assert!(pm.data() != base.data());
            let mut one = Pixmap::new(1, 1).unwrap();
            for y in 0..h {
                for x in 0..w {
                    let at = ((y * w + x) * 4) as usize;
                    one.data_mut().copy_from_slice(&base.data()[at..at + 4]);
                    soft_shadow(&mut Canvas::scaled(one.as_mut(), x, y, size.0, size.1, scale), body, spread, dy, shade);
                    assert_eq!(one.data(), &pm.data()[at..at + 4], "{x},{y} of {body:?}");
                }
            }
        }
    }

    #[test]
    fn fill_px_writes_every_pixel() {
        for n in [1usize, 3, 4, 7] {
            let mut area = vec![0u8; n * 4];
            fill_px(&mut area, [1, 2, 3, 4]);
            assert!(area.chunks(4).all(|p| p == [1, 2, 3, 4]), "{n} pixels");
        }
    }

    /// The row blend gives the very bytes of the plain per-pixel loop, clipped
    /// at every side of the canvas.
    #[test]
    fn blend_pixmap_matches_reference() {
        #[allow(clippy::too_many_arguments)]
        fn reference(dst: &mut [u8], dw: i32, dh: i32, ox: i32, oy: i32, src: &[u8], sw: usize, (sx, sy, w, h, x, y): (u32, u32, u32, u32, i32, i32)) {
            for j in 0..h as i32 {
                let ty = y + j - oy;
                if ty < 0 || ty >= dh {
                    continue;
                }
                for i in 0..w as i32 {
                    let tx = x + i - ox;
                    if tx < 0 || tx >= dw {
                        continue;
                    }
                    let si = ((sy as usize + j as usize) * sw + sx as usize + i as usize) * 4;
                    let s = &src[si..si + 4];
                    let a = s[3] as u16;
                    if a == 0 {
                        continue;
                    }
                    let di = (ty * dw + tx) as usize * 4;
                    let d = &mut dst[di..di + 4];
                    if a == 255 {
                        d.copy_from_slice(s);
                        continue;
                    }
                    let inv = 255 - a;
                    for k in 0..4 {
                        let t = d[k] as u16 * inv + 128;
                        d[k] = s[k].wrapping_add(((t + (t >> 8)) >> 8) as u8);
                    }
                }
            }
        }
        // A source with opaque, clear and translucent runs (premultiplied).
        let (sw, sh) = (23u32, 17u32);
        let mut src = Pixmap::new(sw, sh).unwrap();
        let mut seed = 7u32;
        let data = src.data_mut();
        for k in (0..data.len()).step_by(4) {
            let px = &mut data[k..k + 4];
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let a = match (seed >> 16) % 4 {
                0 | 1 => 255,
                2 => 0,
                _ => ((seed >> 8) & 0xff) as u8,
            };
            for c in &mut px[..3] {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                *c = (((seed >> 16) & 0xff) as u16 * a as u16 / 255) as u8;
            }
            px[3] = a;
        }
        for (ox, oy, x, y, sx, sy, w, h) in [(0, 0, 0, 0, 0, 0, 23, 17), (5, 3, 0, 0, 2, 1, 20, 15), (0, 0, -4, -6, 0, 0, 23, 17), (10, 8, 12, 9, 3, 2, 18, 12), (0, 0, 40, 40, 0, 0, 5, 5)] {
            let (dw, dh) = (19, 13);
            let mut base = Pixmap::new(dw, dh).unwrap();
            base.fill(Color::from_rgba8(30, 60, 90, 255));
            let mut want = base.data().to_vec();
            reference(&mut want, dw as i32, dh as i32, ox, oy, src.data(), sw as usize, (sx, sy, w, h, x, y));
            let mut got = base.clone();
            blend_pixmap_px(&mut Canvas::new(got.as_mut(), ox as u32, oy as u32, 64, 64), src.as_ref(), sx, sy, w, h, x, y);
            assert_eq!(got.data(), &want[..], "case {ox},{oy} at {x},{y}");
        }
    }

    /// On a scaled canvas, logical shapes land on device pixels: a 3×2 logical
    /// rectangle at (1, 1) covers 6×4 device pixels at (2, 2) at scale 2, and a
    /// logical pixmap is laid as 2×2 blocks.
    #[test]
    fn scaled_canvas_draws_in_device_pixels() {
        let mut pm = Pixmap::new(20, 20).unwrap();
        {
            let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, 10, 10, 2.0);
            assert_eq!(cv.clip(), (0.0, 0.0, 10.0, 10.0));
            fill_rect(&mut cv, 1.0, 1.0, 3.0, 2.0, Color::from_rgba8(255, 0, 0, 255));
        }
        let red = |x: u32, y: u32| pm.pixel(x, y).unwrap().red() == 255;
        assert!(red(2, 2) && red(7, 5) && !red(1, 2) && !red(8, 2) && !red(2, 6));
        let mut src = Pixmap::new(1, 1).unwrap();
        src.fill(Color::from_rgba8(0, 0, 255, 255));
        {
            let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, 10, 10, 2.0);
            blend_pixmap_px(&mut cv, src.as_ref(), 0, 0, 1, 1, 5, 5);
        }
        let blue = |x: u32, y: u32| pm.pixel(x, y).unwrap().blue() == 255;
        assert!(blue(10, 10) && blue(11, 11) && !blue(12, 10) && !blue(9, 10));
        // A clip at device (4, 6) of the same surface: logical clip (2, 3, ...).
        let mut part = Pixmap::new(4, 4).unwrap();
        let cv = Canvas::scaled(part.as_mut(), 4, 6, 10, 10, 2.0);
        assert_eq!(cv.clip(), (2.0, 3.0, 2.0, 2.0));
        assert!(cv.visible(3.5, 4.5, 1.0, 1.0) && !cv.visible(4.0, 3.0, 1.0, 1.0));
    }

    /// A translucent fill is laid over what is there (an opaque base stays opaque).
    #[test]
    fn translucent_fill_blends() {
        let mut pm = Pixmap::new(2, 2).unwrap();
        pm.fill(Color::from_rgba8(0, 0, 0, 255));
        Canvas::new(pm.as_mut(), 0, 0, 2, 2).fill(Color::from_rgba8(255, 255, 255, 128));
        let p = pm.pixel(0, 0).unwrap();
        assert_eq!(p.alpha(), 255);
        assert!((p.red() as i32 - 128).abs() <= 1);
    }

    /// A shape cut by the edge of a part has the pixels it has in a whole paint, and the
    /// edge of a window comes out the same from its corners as in one piece.
    #[test]
    fn parts_are_painted_as_the_whole() {
        let draw = |cv: &mut Canvas| {
            cv.fill(Color::from_rgba8(30, 34, 44, 255));
            fill_circle(cv, 40.0, 50.5, 27.0, Color::WHITE);
            fill_rrect(cv, 60.5, 30.0, 70.0, 44.0, 13.0, Color::from_rgba8(200, 90, 40, 190));
            fill_ring(cv, (0.0, 0.0, 160.0, 120.0, 18.0), (1.0, 1.0, 158.0, 118.0, 17.0), Color::from_rgba8(255, 255, 255, 40));
        };
        let mut all = Pixmap::new(160, 120).unwrap();
        draw(&mut Canvas::new(all.as_mut(), 0, 0, 160, 120));
        for (x, y, w, h) in [(0u32, 0u32, 160u32, 54u32), (0, 41, 160, 9), (33, 0, 3, 120), (150, 7, 10, 90)] {
            let mut part = Pixmap::new(w, h).unwrap();
            draw(&mut Canvas::new(part.as_mut(), x, y, 160, 120));
            for (i, p) in part.pixels().iter().enumerate() {
                let i = i as u32;
                assert_eq!(Some(*p), all.pixel(x + i % w, y + i / w), "{x} {y} {w} {h} at {i}");
            }
        }
    }

    /// The integer blend matches tiny-skia within one step per channel.
    #[test]
    fn blend_matches_pipeline() {
        for (base, c) in [
            ((20, 23, 32, 255), crate::color::rgba(0, 0, 0, 0.18)),
            ((200, 100, 50, 255), crate::color::rgba(255, 255, 255, 0.10)),
            ((0, 0, 0, 0), crate::color::rgba(9, 11, 17, 0.86)),
            ((10, 200, 30, 128), crate::color::rgba(111, 168, 255, 1.0)),
        ] {
            let mut a = Pixmap::new(4, 4).unwrap();
            let mut b = Pixmap::new(4, 4).unwrap();
            let bc = Color::from_rgba8(base.0, base.1, base.2, base.3);
            a.fill(bc);
            b.fill(bc);
            fill_rect(&mut Canvas::new(a.as_mut(), 0, 0, 4, 4), 0.0, 0.0, 4.0, 4.0, c);
            b.fill_rect(Rect::from_xywh(0.0, 0.0, 4.0, 4.0).unwrap(), &paint(c), Transform::identity(), None);
            for (x, y) in a.data().iter().zip(b.data()) {
                assert!((*x as i32 - *y as i32).abs() <= 1, "{:?} vs {:?}", &a.data()[..4], &b.data()[..4]);
            }
        }
    }

    /// A color over whole pixels: each byte as the formula has it, also at the end of a row
    /// that is no multiple of the step, and nothing at all for a clear one.
    #[test]
    fn a_color_is_laid_byte_by_byte_the_same() {
        let ground: Vec<u8> = (0..11 * 3).flat_map(|i| [(i * 7) as u8, (i * 5) as u8, i as u8, 255]).collect();
        for a in [0u8, 1, 40, 128, 254, 255] {
            let mut pm = Pixmap::from_vec(ground.clone(), resvg::tiny_skia::IntSize::from_wh(11, 3).unwrap()).unwrap();
            let c = Color::from_rgba8(200, 90, 30, a);
            blend_px(&mut Canvas::new(pm.as_mut(), 0, 0, 11, 3), 0, 0, 11, 3, c);
            let p = c.premultiply().to_color_u8();
            let s = [p.red(), p.green(), p.blue(), p.alpha()];
            for (i, (now, was)) in pm.data().iter().zip(&ground).enumerate() {
                let t = *was as u32 * (255 - a as u32) + 128;
                assert_eq!(*now as u32, s[i & 3] as u32 + ((t + (t >> 8)) >> 8), "byte {i} at {a}");
            }
        }
    }

    #[test]
    fn a_shape_just_out_of_the_part_painted() {
        // On a screen at 3: near enough to be tried, with no pixel in common.
        for scale in [2.25, 2.5, 3.0] {
            for x in (-60..160).map(|v| v as f32 / 3.0) {
                for (ox, oy) in [(0, 0), (30, 30), (60, 9)] {
                    let mut pm = Pixmap::new(40, 40).unwrap();
                    fill_rrect(&mut Canvas::scaled(pm.as_mut(), ox, oy, 40, 40, scale), x, 2.0, 12.0, 40.0, 5.0, Color::BLACK);
                }
            }
        }
    }
}

/// Runs `draw` on a canvas of `w`×`h` of its own and lays it with its middle at
/// (`cx`, `cy`), turned `degrees` to the left. A quarter turn stays sharp.
pub fn turned(cv: &mut Canvas, (w, h): (f32, f32), (cx, cy): (f32, f32), degrees: f32, draw: impl FnOnce(&mut Canvas)) {
    let reach = (w * w + h * h).sqrt() / 2.0 + 1.0;
    if !cv.visible(cx - reach, cy - reach, 2.0 * reach, 2.0 * reach) {
        return;
    }
    let s = cv.scale();
    let (pw, ph) = ((w * s).ceil().max(1.0), (h * s).ceil().max(1.0));
    if pw > 8192.0 || ph > 8192.0 {
        return;
    }
    let Some(mut layer) = Pixmap::new(pw as u32, ph as u32) else { return };
    draw(&mut Canvas::scaled(layer.as_mut(), 0, 0, w.ceil() as u32, h.ceil() as u32, s));
    let (mut x, mut y) = (cx * s - cv.ox, cy * s - cv.oy);
    let quarter = degrees.rem_euclid(180.0) == 90.0;
    if quarter {
        // Its edges on whole pixels.
        (x, y) = ((x - ph / 2.0).round() + ph / 2.0, (y - pw / 2.0).round() + pw / 2.0);
    }
    let t = Transform::from_translate(-pw / 2.0, -ph / 2.0).post_concat(Transform::from_rotate(-degrees)).post_translate(x, y);
    let paint = PixmapPaint { quality: if quarter { FilterQuality::Nearest } else { FilterQuality::Bilinear }, ..PixmapPaint::default() };
    cv.pm.draw_pixmap(0, 0, layer.as_ref(), &paint, t, None);
}

/// Runs `draw` on the part of `cv` inside `r` (surface pixels). For content that
/// scrolls under a fixed frame: what `draw` paints outside `r` is cut off. Only the part
/// of `r` that `cv` shows is drawn.
///
/// When the damaged area does not touch `r`, `draw` does not run at all, so never
/// collect hit zones (or any other state) inside it: build them from the layout.
pub fn clipped(cv: &mut Canvas, r: R, draw: impl FnOnce(&mut Canvas)) {
    // In device pixels.
    let s = cv.scale();
    let (ox, oy) = cv.origin();
    let (ox, oy) = (ox as f32, oy as f32);
    let (cw, ch) = (cv.raw_width() as f32, cv.raw_height() as f32);
    let x0 = (r.0 * s).floor().max(ox).max(0.0);
    let y0 = (r.1 * s).floor().max(oy).max(0.0);
    let x1 = ((r.0 + r.2) * s).ceil().min(ox + cw);
    let y1 = ((r.1 + r.3) * s).ceil().min(oy + ch);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
    let (cv_w, cv_h, asks, moved, zoom, cover) = (cv.w, cv.h, cv.asks, cv.moved, cv.zoom, cv.cover);
    // Drawn over the very pixels it goes on, so a part painted alone is the same as in a
    // whole paint: whole rows in place, else on a copy that goes back.
    let (from, stride) = ((y0 - oy) as usize, cw as usize * 4);
    let (lead, row) = ((x0 - ox) as usize * 4, w as usize * 4);
    let sub = |pm| Canvas { pm, ox: x0, oy: y0, w: cv_w, h: cv_h, s, asks, moved, zoom, cover };
    let rows = &mut cv.pm.data_mut()[from * stride..(from + h as usize) * stride];
    if row == stride {
        if let Some(pm) = PixmapMut::from_bytes(rows, w, h) {
            draw(&mut sub(pm));
        }
        return;
    }
    let mut part = Vec::with_capacity(row * h as usize);
    for line in rows.chunks_exact(stride) {
        part.extend_from_slice(&line[lead..lead + row]);
    }
    let Some(pm) = PixmapMut::from_bytes(&mut part, w, h) else { return };
    draw(&mut sub(pm));
    for (line, new) in rows.chunks_exact_mut(stride).zip(part.chunks_exact(row)) {
        line[lead..lead + row].copy_from_slice(new);
    }
}

/// Runs `draw` with units of `z` logical pixels, from (`x`, `y`) on: a widget drawn once
/// in its own measures stands larger or smaller, its words as sharp as the others.
pub fn zoomed(cv: &mut Canvas, (x, y): (f32, f32), z: f32, draw: impl FnOnce(&mut Canvas)) {
    if z <= 0.0 {
        return;
    }
    let was = (cv.ox, cv.oy, cv.s, cv.moved, cv.zoom, cv.cover.take());
    (cv.ox, cv.oy) = (cv.ox - (x * cv.s).round(), cv.oy - (y * cv.s).round());
    cv.moved = (cv.moved.0 + x * cv.zoom, cv.moved.1 + y * cv.zoom);
    cv.zoom *= z;
    cv.s *= z;
    draw(cv);
    (cv.ox, cv.oy, cv.s, cv.moved, cv.zoom, cv.cover) = was;
}

/// Paints `ground` outside the rounded corners of `r`: what was drawn up to its edges
/// gets them round.
pub fn corners(cv: &mut Canvas, (x, y, w, h): R, radius: f32, ground: Color) {
    let r = radius.min(w / 2.0).min(h / 2.0);
    if r < 0.5 {
        return;
    }
    // The way a quarter of a circle is bent.
    let c = r * 0.447_715_2;
    for (cx, cy, dx, dy) in [(x, y, 1.0, 1.0), (x + w, y, -1.0, 1.0), (x, y + h, 1.0, -1.0), (x + w, y + h, -1.0, -1.0)] {
        if !cv.visible(cx.min(cx + dx * r), cy.min(cy + dy * r), r, r) {
            continue;
        }
        // From a hair outside, so that no line of the edge is left.
        let o = 0.6;
        let mut b = PathBuilder::new();
        b.move_to(cx - dx * o, cy - dy * o);
        b.line_to(cx + dx * r, cy - dy * o);
        b.line_to(cx + dx * r, cy);
        b.cubic_to(cx + dx * c, cy, cx, cy + dy * c, cx, cy + dy * r);
        b.line_to(cx - dx * o, cy + dy * r);
        b.close();
        if let Some(p) = b.finish() {
            cv.fill_path(&p, &paint(ground), FillRule::Winding, Transform::identity(), None);
        }
    }
}

/// Rounds the corners of a `w`×`h` card on a part of it: `data` holds premultiplied
/// RGBA rows `stride` pixels wide for the card area at (`ox`, `oy`). Only pixels in
/// the four corner squares are touched, so a part away from the corners costs nothing.
pub fn round_corners_at(data: &mut [u8], stride: u32, ox: u32, oy: u32, w: u32, h: u32, r: f32) {
    let n = (r.ceil() as u32).min(w / 2).min(h / 2);
    if n == 0 {
        return;
    }
    let rows = (data.len() / 4) as u32 / stride.max(1);
    let (ax, ay, aw, ah) = (ox, oy, stride, rows);
    // Corner squares in card pixels, with the pixel that is the corner's own (0, 0).
    for (cx0, cy0, flip_x, flip_y) in [(0, 0, false, false), (w - n, 0, true, false), (0, h - n, false, true), (w - n, h - n, true, true)] {
        let x_lo = cx0.max(ax);
        let x_hi = (cx0 + n).min(ax + aw);
        let y_lo = cy0.max(ay);
        let y_hi = (cy0 + n).min(ay + ah);
        if x_lo >= x_hi || y_lo >= y_hi {
            continue;
        }
        for y in y_lo..y_hi {
            let j = if flip_y { h - 1 - y } else { y };
            let row = ((y - ay) * stride) as usize * 4;
            for x in x_lo..x_hi {
                let i = if flip_x { w - 1 - x } else { x };
                let (fx, fy) = (i as f32 + 0.5, j as f32 + 0.5);
                let d = ((fx - r).powi(2) + (fy - r).powi(2)).sqrt();
                let keep = (r + 0.5 - d).clamp(0.0, 1.0);
                if keep >= 1.0 || fx >= r || fy >= r {
                    continue;
                }
                let k = row + (x - ax) as usize * 4;
                if keep <= 0.0 {
                    data[k..k + 4].fill(0);
                } else {
                    let q = (keep * 256.0) as u32;
                    for c in &mut data[k..k + 4] {
                        *c = ((*c as u32 * q) >> 8) as u8;
                    }
                }
            }
        }
    }
}

/// Fades out the pixels of `p` outside a rounded rectangle of radius `r` that
/// fills it: rounds the corners of a picture.
pub fn round_corners(p: &mut Pixmap, r: f32) {
    let (pw, ph) = (p.width(), p.height());
    let n = (r.ceil() as u32).min(pw / 2).min(ph / 2);
    let pixels = p.pixels_mut();
    for j in 0..n {
        for i in 0..n {
            let (x, y) = (i as f32 + 0.5, j as f32 + 0.5);
            let d = ((x - r).powi(2) + (y - r).powi(2)).sqrt();
            let keep = (r + 0.5 - d).clamp(0.0, 1.0);
            if keep >= 1.0 {
                continue;
            }
            for (cx, cy) in [(i, j), (pw - 1 - i, j), (i, ph - 1 - j), (pw - 1 - i, ph - 1 - j)] {
                let k = &mut pixels[(cy * pw + cx) as usize];
                let q = |c: u8| (c as f32 * keep) as u8;
                *k = resvg::tiny_skia::PremultipliedColorU8::from_rgba(q(k.red()), q(k.green()), q(k.blue()), q(k.alpha()))
                    .unwrap_or(resvg::tiny_skia::PremultipliedColorU8::TRANSPARENT);
            }
        }
    }
}
