//! Controls drawn with the Lite look. Each takes its animation state as a number
//! (0..=1), so the caller decides what moves and for how long.

use std::cell::RefCell;

use resvg::tiny_skia::{Color, FilterQuality, Pixmap, PixmapPaint, Transform};

use crate::access::{self, Info, Role};
use crate::canvas::{blend_device, fill_circle, fill_device_rect, fill_rect, fill_ring, fill_rrect, shadow, Canvas};
use crate::text::FxMap;
use crate::color::{fade, mix, rgba};
use crate::motion::{self, Follow};
use crate::theme;
use crate::geom::R;
use crate::text::{Text, Weight};

const SHADOW_LAYERS: u32 = 4;
/// Alpha of each shadow ring at `style.shadow_strength` 1.
const SHADOW_ALPHA: f32 = 0.07;
const SHADOW_DY: f32 = 3.0;

/// Alpha of each shadow ring in the current theme; 0 without shadows.
fn shadow_alpha(t: &theme::Theme) -> f32 {
    if t.flag("style.shadows") {
        (SHADOW_ALPHA * t.num("style.shadow_strength")).min(1.0)
    } else {
        0.0
    }
}
/// The card's shadow as SwayFX draws it around a window whose corners and
/// shadow the compositor draws ([`crate::glass::swayfx_commands`]): its blur
/// radius (the client shadow's spread), its drop and the alpha of its color.
/// With the drop, SwayFX's blurred box is about as dark as its color just
/// below the card, so the color takes the alpha of the client shadow's stacked
/// rings there (measured at scale 2 on SwayFX 0.5.3: same reach, same depth).
pub fn compositor_shadow(t: &theme::Theme) -> (u32, u32, f32) {
    let a = shadow_alpha(t);
    let edge = 1.0 - (1.0 - a).powi(SHADOW_LAYERS as i32);
    (SHADOW_LAYERS * 2, SHADOW_DY as u32, edge.min(1.0))
}

/// The shadow of a [`card`] around a body drawn some other way (the dock's
/// glass): the same reach, drop and strength as every card and window.
pub fn card_shadow(cv: &mut Canvas, (x, y, w, h): R, radius: f32) {
    let a = shadow_alpha(&theme::current());
    if a > 0.0 {
        shadow(cv, x, y, w, h, radius, SHADOW_LAYERS, a, SHADOW_DY);
    }
}

/// Margin of the frame around the body: shadow spread plus its drop.
const FRAME_PAD: u32 = SHADOW_LAYERS * 2 + SHADOW_DY as u32 + 1;
/// Room a [`card`] needs around it for its shadow: the margin a surface that is
/// one card (a window, a docked panel) keeps transparent around it.
pub const CARD_MARGIN: f32 = FRAME_PAD as f32;

thread_local! {
    /// Card frames (shadow and light edge around an empty body) by corner radius
    /// and scale, for the theme generation they were drawn with.
    static FRAMES: RefCell<(u64, FxMap<(u32, u32), Pixmap>)> = RefCell::new((0, FxMap::default()));
}

/// Paints shadow and edge around a body of `radius` once, small: (2r+1)² body,
/// at `k` device pixels per logical pixel.
fn frame(radius: u32, k: u32) -> Option<Pixmap> {
    let b = 2 * radius + 1;
    let c = b + 2 * FRAME_PAD;
    let mut pm = Pixmap::new(c * k, c * k)?;
    {
        let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, c, c, k as f32);
        let (p, b, r) = (FRAME_PAD as f32, b as f32, radius as f32);
        let t = theme::current();
        let a = shadow_alpha(&t);
        if a > 0.0 {
            shadow(&mut cv, p, p, b, b, r, SHADOW_LAYERS, a, SHADOW_DY);
        }
        fill_ring(&mut cv, (p - 1.0, p - 1.0, b + 2.0, b + 2.0, r + 1.0), (p, p, b, b, r), t.color("style.edge"));
    }
    Some(pm)
}

/// Shadow and edge of a card on whole pixels, from the cached frame: corners are
/// copied, the straight parts are rows and columns of one color each. Works in
/// device pixels, at integer scales (a fractional one draws the shapes).
fn card_frame(cv: &mut Canvas, r: R, radius: u32) -> bool {
    let s = cv.scale();
    if s.fract() != 0.0 {
        return false;
    }
    let k = s as i32;
    let (x, y, w, h) = (r.0 as i32 * k, r.1 as i32 * k, r.2 as i32 * k, r.3 as i32 * k);
    let rad = radius as i32 * k;
    if w < 2 * rad + k || h < 2 * rad + k {
        return false;
    }
    let gen = theme::generation();
    FRAMES.with(|f| {
        let mut f = f.borrow_mut();
        if f.0 != gen {
            *f = (gen, FxMap::default());
        }
        let f = &mut f.1;
        if !f.contains_key(&(radius, k as u32)) {
            match frame(radius, k as u32) {
                Some(p) => f.insert((radius, k as u32), p),
                None => return false,
            };
        }
        let pm = &f[&(radius, k as u32)];
        let p = FRAME_PAD as i32 * k;
        let c = pm.width() as i32;
        let corner = (p + rad) as u32;
        let far = c - p - rad; // first cache column/row of the right/bottom corners
        // Corners.
        blend_device(cv, pm.as_ref(), 0, 0, corner, corner, x - p, y - p);
        blend_device(cv, pm.as_ref(), far as u32, 0, corner, corner, x + w - rad, y - p);
        blend_device(cv, pm.as_ref(), 0, far as u32, corner, corner, x - p, y + h - rad);
        blend_device(cv, pm.as_ref(), far as u32, far as u32, corner, corner, x + w - rad, y + h - rad);
        // Straight parts: the cache's middle row and column, stretched.
        let px = |cx: i32, cy: i32| pm.pixel(cx as u32, cy as u32).map(|q| q.demultiply()).map(|q| Color::from_rgba8(q.red(), q.green(), q.blue(), q.alpha()));
        let mid = p + rad + k / 2;
        for j in 0..corner as i32 {
            if let Some(col) = px(mid, j).filter(|c| c.alpha() > 0.0) {
                fill_device_rect(cv, x + rad, y - p + j, w - 2 * rad, 1, col);
            }
            if let Some(col) = px(mid, far + j).filter(|c| c.alpha() > 0.0) {
                fill_device_rect(cv, x + rad, y + h - rad + j, w - 2 * rad, 1, col);
            }
            if let Some(col) = px(j, mid).filter(|c| c.alpha() > 0.0) {
                fill_device_rect(cv, x - p + j, y + rad, 1, h - 2 * rad, col);
            }
            if let Some(col) = px(far + j, mid).filter(|c| c.alpha() > 0.0) {
                fill_device_rect(cv, x + w - rad + j, y + rad, 1, h - 2 * rad, col);
            }
        }
        true
    })
}

type Shadow = (u32, u32, u32, u32, u32, u8);

thread_local! {
    /// The shadow around a small popup ([`popup_shadow`]): by radius, reach, drop, color
    /// and scale. The last one only: a program has one kind of popup.
    static POPUP: RefCell<Option<(Shadow, Pixmap)>> = const { RefCell::new(None) };
}

/// A wide soft shadow of `color` around the opaque body `r`, reaching `spread` px and
/// falling `dy`. As a card's it is computed once around a small body: the corners are
/// copied, the sides are one row and one column of it again and again. At a fractional
/// scale all of it is computed ([`crate::canvas::soft_shadow`]).
pub fn popup_shadow(cv: &mut Canvas, r: R, radius: f32, spread: f32, dy: f32, color: Color) {
    // On whole pixels, no larger than the body: what lies under its edge is covered.
    let (x, y) = (r.0.ceil(), r.1.ceil());
    let (w, h) = ((r.0 + r.2).floor() - x, (r.1 + r.3).floor() - y);
    let (pad, rad) = ((spread + dy).ceil(), radius.ceil());
    // Where neither the body's corners nor those of its fallen shadow reach.
    let (ex, ey) = (rad, rad + dy.ceil());
    let s = cv.scale();
    if s.fract() != 0.0 || dy < 0.0 || w < 2.0 * ex + 1.0 || h < 2.0 * ey + 1.0 {
        return crate::canvas::soft_shadow(cv, (r.0, r.1, r.2, r.3, radius), spread, dy, color);
    }
    let c = color.to_color_u8();
    let rgb = u32::from_be_bytes([0, c.red(), c.green(), c.blue()]);
    let key = (radius.to_bits(), spread.to_bits(), dy.to_bits(), rgb, s as u32, c.alpha());
    let (bw, bh) = (2.0 * ex + 1.0, 2.0 * ey + 1.0);
    POPUP.with(|p| {
        let mut p = p.borrow_mut();
        if p.as_ref().is_none_or(|p| p.0 != key) {
            let (fw, fh) = ((bw + 2.0 * pad) as u32, (bh + 2.0 * pad) as u32);
            let Some(mut pm) = Pixmap::new(fw * s as u32, fh * s as u32) else { return };
            crate::canvas::soft_shadow(&mut Canvas::scaled(pm.as_mut(), 0, 0, fw, fh, s), (pad, pad, bw, bh, radius), spread, dy, color);
            *p = Some((key, pm));
        }
        let Some((_, pm)) = p.as_ref() else { return };
        let dev = |v: f32| (v * s) as i32;
        let (fw, fh) = (pm.width() as i32, pm.height() as i32);
        // The pieces: corners of `cx` by `cy`, and between them.
        let (cx, cy, pad) = (dev(pad + ex), dev(pad + ey), dev(pad));
        let (x0, y0, x1, y1) = (dev(x) - pad, dev(y) - pad, dev(x + w) + pad, dev(y + h) + pad);
        let mut put = |sx: i32, sy: i32, w: i32, h: i32, x: i32, y: i32| blend_device(cv, pm.as_ref(), sx as u32, sy as u32, w as u32, h as u32, x, y);
        for (sx, x) in [(0, x0), (fw - cx, x1 - cx)] {
            put(sx, 0, cx, cy, x, y0);
            put(sx, fh - cy, cx, cy, x, y1 - cy);
        }
        for (sx, x) in [(0, x0), (fw - pad, x1 - pad)] {
            for y in y0 + cy..y1 - cy {
                put(sx, fh / 2, pad, 1, x, y);
            }
        }
        for j in 0..pad {
            for (sy, y) in [(j, y0 + j), (fh - 1 - j, y1 - 1 - j)] {
                if let Some(c) = pm.pixel(fw as u32 / 2, sy as u32).filter(|c| c.alpha() > 0) {
                    let c = c.demultiply();
                    fill_device_rect(cv, x0 + cx, y, x1 - x0 - 2 * cx, 1, Color::from_rgba8(c.red(), c.green(), c.blue(), c.alpha()));
                }
            }
        }
    });
}

/// A panel card: soft shadow, 1 px light edge, opaque body.
pub fn card(cv: &mut Canvas, r: R, radius: f32, body: Color) {
    access::card(cv, r);
    motion::layer(cv, r, radius);
    if card_shell(cv, r, radius) {
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, body);
    }
}

/// A [`card`] that belongs to the page and scrolls with it (a chart on a sheet): nothing
/// lies over the page, whose pixels can go on moving.
pub fn page_card(cv: &mut Canvas, r: R, radius: f32, body: Color) {
    if card_shell(cv, r, radius) {
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, body);
    }
}

/// A card's shadow and edge without its body, for an inside that is painted
/// opaque anyway (a window). False when nothing of it shows on `cv`.
pub fn card_shell(cv: &mut Canvas, r: R, radius: f32) -> bool {
    if !cv.visible(r.0 - 10.0, r.1 - 10.0, r.2 + 20.0, r.3 + 20.0) {
        return false;
    }
    let whole = |v: f32| v.fract() == 0.0;
    if whole(r.0) && whole(r.1) && whole(r.2) && whole(r.3) && whole(radius) && card_frame(cv, r, radius as u32) {
        return true;
    }
    let t = theme::current();
    let a = shadow_alpha(&t);
    if a > 0.0 {
        shadow(cv, r.0, r.1, r.2, r.3, radius, SHADOW_LAYERS, a, SHADOW_DY);
    }
    // The light edge: a 1 px band around the body.
    fill_ring(cv, (r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, radius + 1.0), (r.0, r.1, r.2, r.3, radius), t.color("style.edge"));
    true
}

/// The card's light edge as a 1 px band just inside `r`, for a card whose
/// shadow the compositor draws (a window under SwayFX has no room around it).
/// Painted only where the damaged area touches the card's border.
pub fn card_edge_inside(cv: &mut Canvas, r: R, radius: f32) {
    let b = radius.max(1.0) + 1.0;
    let near = cv.visible(r.0, r.1, r.2, b)
        || cv.visible(r.0, r.1 + r.3 - b, r.2, b)
        || cv.visible(r.0, r.1, b, r.3)
        || cv.visible(r.0 + r.2 - b, r.1, b, r.3);
    if !near {
        return;
    }
    let inner = (r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, (radius - 1.0).max(0.0));
    fill_ring(cv, (r.0, r.1, r.2, r.3, radius), inner, theme::current().color("style.edge"));
}

/// A whole window drawn as a card: the theme's shadow, edge, radius and `body`
/// color around `r`, and `draw` painting the inside on a canvas of its own, whose
/// (0, 0) is the card's corner and whose size is the card's. The inside is cut to
/// the rounded shape. `layer` keeps the inside's pixels between frames.
pub fn window(cv: &mut Canvas, layer: &mut Option<Pixmap>, r: R, body: Color, draw: impl FnOnce(&mut Canvas)) {
    let (w, h) = (r.2.max(1.0) as u32, r.3.max(1.0) as u32);
    let radius = theme::current().num("style.radius").round();
    card(cv, r, radius, body);
    // The inside at the device resolution.
    let s = cv.scale();
    let (x0, y0) = (cv.dev(r.0), cv.dev(r.1));
    let (dw, dh) = ((cv.dev(r.0 + w as f32) - x0).max(1) as u32, (cv.dev(r.1 + h as f32) - y0).max(1) as u32);
    if !layer.as_ref().is_some_and(|p| p.width() == dw && p.height() == dh) {
        *layer = Pixmap::new(dw, dh);
    }
    let Some(pm) = layer.as_mut() else { return };
    pm.fill(Color::TRANSPARENT);
    draw(&mut Canvas::scaled(pm.as_mut(), 0, 0, w, h, s).part_of(cv, r.0, r.1));
    crate::canvas::round_corners(pm, radius * s);
    blend_device(cv, pm.as_ref(), 0, 0, dw, dh, x0, y0);
}

/// Hover or selection highlight: a light rounded layer at strength `t`. Call it
/// also at strength 0: what can be lit can be reached with the keyboard
/// ([`crate::access`]).
pub fn highlight(cv: &mut Canvas, r: R, radius: f32, strength: f32, t: f32) {
    access::add(cv, r, Info::default);
    if t > 0.004 {
        let c = fade(theme::current().color("control.hover"), strength * t.min(1.0));
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, c);
    }
}

pub const SWITCH_W: f32 = 44.0;
pub const SWITCH_H: f32 = 26.0;

/// An on/off switch at (x, y); `t` goes from 0 (off) to 1 (on), so it can slide.
pub fn switch(cv: &mut Canvas, x: f32, y: f32, t: f32) {
    let t = t.clamp(0.0, 1.0);
    access::add(cv, (x, y, SWITCH_W, SWITCH_H), || Info::new(Role::Switch, "").on(t > 0.5));
    let t = motion::follow(cv, (x, y, SWITCH_W, SWITCH_H), 2, t, Follow::Flip);
    let th = theme::current();
    let track = mix(th.color("control.switch_off"), th.color("control.switch_on"), t.clamp(0.0, 1.0));
    fill_rrect(cv, x, y, SWITCH_W, SWITCH_H, th.pill(SWITCH_H), track);
    knob(cv, &th, x + 13.0 + 18.0 * t, y + 13.0, 10.0);
}

/// The knob of a switch or a slider, on a soft shadow (`control.knob_shadow`).
fn knob(cv: &mut Canvas, th: &theme::Theme, cx: f32, cy: f32, r: f32) {
    let shade = th.color("control.knob_shadow");
    if shade.alpha() > 0.0 {
        crate::canvas::soft_shadow(cv, (cx - r, cy - r, 2.0 * r, 2.0 * r, r), 4.0, 1.0, fade(shade, 0.6));
    }
    fill_circle(cv, cx, cy, r, th.color("control.knob"));
}

/// A horizontal slider from `x0` to `x1` around `cy`, at `value` (0..=1).
pub fn slider(cv: &mut Canvas, x0: f32, x1: f32, cy: f32, value: f32, active: bool) {
    let pad = crate::nav::SLIDER_PAD;
    access::add(cv, (x0 - pad, cy - 13.0, x1 - x0 + 2.0 * pad, 26.0), || Info::new(Role::Slider, "").value(value.clamp(0.0, 1.0)));
    let th = theme::current();
    fill_rrect(cv, x0, cy - 3.0, x1 - x0, 6.0, 3.0, th.color("control.slider_track"));
    let kx = x0 + (x1 - x0) * value.clamp(0.0, 1.0);
    let col = th.color(if active { "control.slider_fill" } else { "control.slider_inactive" });
    if kx > x0 {
        fill_rrect(cv, x0, cy - 3.0, kx - x0, 6.0, 3.0, col);
    }
    knob(cv, &th, kx, cy, 9.0);
}

/// A thin vertical separator.
pub fn separator(cv: &mut Canvas, x: f32, y: f32, h: f32) {
    fill_rect(cv, x, y, 1.0, h, theme::current().color("control.separator"));
}

/// An icon image at (x, y) with side `s`, or a colored tile with the initial of
/// `name` when there is no image.
pub fn icon_tile(cv: &mut Canvas, text: &mut Text, icon: Option<&Pixmap>, name: &str, x: f32, y: f32, s: f32, opacity: f32) {
    if !cv.visible(x, y, s, s) {
        return;
    }
    if let Some(icon) = icon {
        let k = s / icon.width() as f32;
        let (x, y) = (x.round(), y.round());
        // An icon made at the device size (HiDPI): one pixel per device pixel.
        if cv.scale() != 1.0 && ((s * cv.scale()).round() - icon.width() as f32).abs() < 0.5 {
            let paint = PixmapPaint { opacity, ..PixmapPaint::default() };
            cv.draw_device_pixmap(x, y, icon.as_ref(), &paint);
        } else if (k - 1.0).abs() < 1e-3 {
            // Same size: a plain blit, no filtering.
            let paint = PixmapPaint { opacity, ..PixmapPaint::default() };
            cv.draw_pixmap(x as i32, y as i32, icon.as_ref(), &paint, Transform::identity(), None);
        } else {
            let paint = PixmapPaint { opacity, quality: FilterQuality::Bicubic, ..PixmapPaint::default() };
            cv.draw_pixmap(0, 0, icon.as_ref(), &paint, Transform::from_row(k, 0.0, 0.0, k, x, y), None);
        }
        return;
    }
    let hsh = name.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    let palette = [(76, 138, 230), (52, 168, 140), (220, 120, 70), (170, 100, 210), (210, 80, 120), (90, 160, 200)];
    let (r, g, b) = palette[(hsh % palette.len() as u32) as usize];
    fill_rrect(cv, x, y, s, s, s * 0.24, rgba(r, g, b, opacity));
    let initial: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    let size = s * 0.44;
    let iw = text.width(&initial, size, Weight::Medium);
    text.draw(cv, &initial, (x + (s - iw) / 2.0).round(), (y + s * 0.64).round(), size, Weight::Medium, fade(theme::current().color("palette.text"), opacity));
}

pub use crate::button::{button, icon_button, Button, ButtonKind};

/// How far apart the pills of a segmented control are.
const SEGMENT_GAP: f32 = 6.0;

/// The pill in cell `c` of the segmented control `r`: the outer ones reach its ends.
fn segment_pill(r: R, c: R) -> R {
    let (a, b) = (if c.0 <= r.0 + 0.5 { 0.0 } else { SEGMENT_GAP / 2.0 }, if c.0 + c.2 >= r.0 + r.2 - 1.0 { 0.0 } else { SEGMENT_GAP / 2.0 });
    (c.0 + a, c.1, (c.2 - a - b).max(0.0), c.3)
}

/// The pills of a segmented control `r` of `n` cells and the accent on the selected
/// one, which slides there from the one selected before. `cell(i)` is where cell `i` is.
/// Returns where the pill is, in cells.
pub(crate) fn segment_ground(cv: &mut Canvas, th: &theme::Theme, r: R, n: usize, selected: usize, cell: impl Fn(usize) -> R) -> f32 {
    let radius = th.pill(r.3);
    let at = if selected >= n { -1.0 } else { motion::follow(cv, r, 0x100 + n as u32, selected as f32, Follow::Place).clamp(0.0, (n - 1) as f32) };
    for i in (0..n).filter(|i| *i as f32 != at) {
        let p = segment_pill(r, cell(i));
        fill_rrect(cv, p.0, p.1, p.2, p.3, radius, th.color("control.segment"));
    }
    if selected >= n {
        return at;
    }
    let (a, b, t) = (segment_pill(r, cell(at.floor() as usize)), segment_pill(r, cell(at.ceil() as usize)), at.fract());
    let pill = (a.0 + (b.0 - a.0) * t, a.1, a.2 + (b.2 - a.2) * t, a.3);
    fill_rrect(cv, pill.0, pill.1, pill.2, pill.3, radius, th.color("control.segment_selected"));
    at
}

/// Cell `i` (`sr`) of the segmented control `r` with the accent at `at`: a hover layer when it is not the selected one. Returns the color for its label.
#[allow(clippy::too_many_arguments)]
pub(crate) fn segment_cell(cv: &mut Canvas, th: &theme::Theme, r: R, sr: R, i: usize, selected: bool, at: f32, hover: f32) -> Color {
    if !selected {
        highlight(cv, segment_pill(r, sr), th.pill(sr.3), 0.08, hover);
    }
    let on = (1.0 - (at - i as f32).abs()).clamp(0.0, 1.0);
    mix(th.color("palette.text"), th.color("palette.on_accent"), on)
}

/// A row of mutually exclusive choices filling `r`; returns the rectangle of each.
/// `hover(i)` is the hover state of choice `i`. With icons, see [`crate::tabs`].
pub fn segmented(cv: &mut Canvas, text: &mut Text, r: R, labels: &[&str], selected: usize, hover: impl Fn(usize) -> f32) -> Vec<R> {
    let th = theme::current();
    let n = labels.len().max(1) as f32;
    let seg_w = r.2 / n;
    let at = segment_ground(cv, &th, r, labels.len(), selected, |i| (r.0 + i as f32 * seg_w, r.1, seg_w, r.3));
    let mut out = Vec::with_capacity(labels.len());
    for (i, label) in labels.iter().enumerate() {
        let sr = (r.0 + i as f32 * seg_w, r.1, seg_w, r.3);
        access::add(cv, sr, || Info::new(Role::Choice, label).on(i == selected));
        let fg = segment_cell(cv, &th, r, sr, i, i == selected, at, hover(i));
        let size = 13.0;
        let label = text.fit(label, size, Weight::Medium, sr.2 - 14.0);
        let lw = text.width(&label, size, Weight::Medium);
        text.draw(cv, &label, (sr.0 + (sr.2 - lw) / 2.0).round(), (sr.1 + sr.3 / 2.0 + size * 0.36).round(), size, Weight::Medium, fg);
        out.push(sr);
    }
    out
}

/// A checkerboard in `r`, to show how transparent a color is.
pub fn checkerboard(cv: &mut Canvas, r: R, cell: f32) {
    fill_rect(cv, r.0, r.1, r.2, r.3, rgba(236, 238, 242, 1.0));
    let dark = rgba(188, 192, 200, 1.0);
    let (cols, rows) = ((r.2 / cell).ceil() as u32, (r.3 / cell).ceil() as u32);
    for j in 0..rows {
        for i in (j % 2..cols).step_by(2) {
            let (x, y) = (r.0 + i as f32 * cell, r.1 + j as f32 * cell);
            fill_rect(cv, x, y, cell.min(r.0 + r.2 - x), cell.min(r.1 + r.3 - y), dark);
        }
    }
}

/// A color sample: the color over a checkerboard (seen when it is translucent),
/// with a thin border so it shows on any background.
pub fn swatch(cv: &mut Canvas, r: R, radius: f32, color: Color) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    fill_rrect(cv, r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, radius + 1.0, th.color("control.field_border"));
    if color.alpha() < 0.999 {
        // The checkerboard, rounded by drawing it in a layer cut by the shape.
        crate::canvas::clipped(cv, r, |c| {
            checkerboard(c, r, 6.0);
            if radius > 0.0 {
                // Cut the corners back out: paint the outside of the rounded shape clear.
                let corner = radius.min(r.2 / 2.0).min(r.3 / 2.0);
                clear_corners(c, r, corner);
            }
        });
    }
    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, color);
}

/// Makes the four corners of `r` outside a rounded rectangle transparent again.
fn clear_corners(cv: &mut Canvas, r: R, radius: f32) {
    // In device pixels.
    let k = cv.scale();
    let (r, radius) = ((r.0 * k, r.1 * k, r.2 * k, r.3 * k), radius * k);
    let (ox, oy) = cv.origin();
    let (rw, rh) = (cv.raw_width() as i32, cv.raw_height() as i32);
    let stride = rw as usize * 4;
    let data = cv.data_mut();
    let n = radius.ceil() as i32;
    for (cx, cy, sx, sy) in [
        (r.0 + radius, r.1 + radius, r.0, r.1),
        (r.0 + r.2 - radius, r.1 + radius, r.0 + r.2 - n as f32, r.1),
        (r.0 + radius, r.1 + r.3 - radius, r.0, r.1 + r.3 - n as f32),
        (r.0 + r.2 - radius, r.1 + r.3 - radius, r.0 + r.2 - n as f32, r.1 + r.3 - n as f32),
    ] {
        for j in 0..n {
            for i in 0..n {
                let (px, py) = (sx + i as f32 + 0.5, sy + j as f32 + 0.5);
                let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                let in_corner = (px < cx && px < r.0 + radius || px > cx && px > r.0 + r.2 - radius) && (py < cy && py < r.1 + radius || py > cy && py > r.1 + r.3 - radius);
                if !in_corner || d <= radius - 0.5 {
                    continue;
                }
                let keep = (radius + 0.5 - d).clamp(0.0, 1.0);
                let (tx, ty) = (px as i32 - ox, py as i32 - oy);
                if tx < 0 || ty < 0 || tx >= rw || ty >= rh {
                    continue;
                }
                let di = ty as usize * stride + tx as usize * 4;
                for k in 0..4 {
                    data[di + k] = (data[di + k] as f32 * keep) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The card drawn from the cached frame looks like the card drawn in full.
    #[test]
    fn card_frame_matches_full_drawing() {
        let (w, h) = (200u32, 160u32);
        let r = (30.0, 24.0, 130.0, 100.0);
        let mut a = Pixmap::new(w, h).unwrap();
        let mut b = Pixmap::new(w, h).unwrap();
        a.fill(rgba(40, 60, 90, 1.0));
        b.fill(rgba(40, 60, 90, 1.0));
        let panel = theme::current().color("palette.panel");
        card(&mut Canvas::new(a.as_mut(), 0, 0, w, h), r, 16.0, panel);
        {
            let mut cv = Canvas::new(b.as_mut(), 0, 0, w, h);
            shadow(&mut cv, r.0, r.1, r.2, r.3, 16.0, SHADOW_LAYERS, SHADOW_ALPHA, SHADOW_DY);
            fill_ring(&mut cv, (r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, 17.0), (r.0, r.1, r.2, r.3, 16.0), rgba(255, 255, 255, 0.10));
            fill_rrect(&mut cv, r.0, r.1, r.2, r.3, 16.0, panel);
        }
        let worst = a.data().iter().zip(b.data()).map(|(x, y)| (*x as i32 - *y as i32).abs()).max().unwrap();
        assert!(worst <= 3, "differs by {worst}");
    }

    /// A popup's shadow put together from its pieces is the one computed pixel by pixel.
    #[test]
    fn a_popup_shadow_matches_full_drawing() {
        let (r, shade) = ((40.0, 6.0, 160.0, 150.0), rgba(0, 0, 0, 0.21));
        for s in [1u32, 2] {
            for (spread, dy) in [(50.0, 18.0), (10.0, 2.0)] {
                let (mut a, mut b) = (Pixmap::new(240 * s, 230 * s).unwrap(), Pixmap::new(240 * s, 230 * s).unwrap());
                popup_shadow(&mut Canvas::scaled(a.as_mut(), 0, 0, 240, 230, s as f32), r, 22.0, spread, dy, shade);
                crate::canvas::soft_shadow(&mut Canvas::scaled(b.as_mut(), 0, 0, 240, 230, s as f32), (r.0, r.1, r.2, r.3, 22.0), spread, dy, shade);
                let worst = a.data().iter().zip(b.data()).map(|(x, y)| (*x as i32 - *y as i32).abs()).max().unwrap();
                assert!(worst <= 1, "differs by {worst} at {s}, {spread}");
                assert!(b.data().iter().any(|v| *v > 40));
            }
        }
    }
}
