//! Controls drawn with the Lite look. Each takes its animation state as a number
//! (0..=1), so the caller decides what moves and for how long.

use std::cell::RefCell;

use resvg::tiny_skia::{Color, FilterQuality, Pixmap, PixmapPaint, Transform};

use crate::canvas::{blend_pixmap_px, fill_circle, fill_rect, fill_ring, fill_rrect, shadow, Canvas};
use crate::text::FxMap;
use crate::color::{fade, mix, rgba};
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
/// Margin of the frame around the body: shadow spread plus its drop.
const FRAME_PAD: u32 = SHADOW_LAYERS * 2 + SHADOW_DY as u32 + 1;
/// Room a [`card`] needs around it for its shadow: the margin a surface that is
/// one card (a window, a docked panel) keeps transparent around it.
pub const CARD_MARGIN: f32 = FRAME_PAD as f32;

thread_local! {
    /// Card frames (shadow and light edge around an empty body) by corner radius,
    /// for the theme generation they were drawn with.
    static FRAMES: RefCell<(u64, FxMap<u32, Pixmap>)> = RefCell::new((0, FxMap::default()));
}

/// Paints shadow and edge around a body of `radius` once, small: (2r+1)² body.
fn frame(radius: u32) -> Option<Pixmap> {
    let b = 2 * radius + 1;
    let c = b + 2 * FRAME_PAD;
    let mut pm = Pixmap::new(c, c)?;
    {
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, c, c);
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
/// copied, the straight parts are rows and columns of one color each.
fn card_frame(cv: &mut Canvas, r: R, radius: u32) -> bool {
    let (x, y, w, h) = (r.0 as i32, r.1 as i32, r.2 as i32, r.3 as i32);
    let rad = radius as i32;
    if w < 2 * rad + 1 || h < 2 * rad + 1 {
        return false;
    }
    let gen = theme::generation();
    FRAMES.with(|f| {
        let mut f = f.borrow_mut();
        if f.0 != gen {
            *f = (gen, FxMap::default());
        }
        let f = &mut f.1;
        if !f.contains_key(&radius) {
            match frame(radius) {
                Some(p) => f.insert(radius, p),
                None => return false,
            };
        }
        let pm = &f[&radius];
        let p = FRAME_PAD as i32;
        let c = pm.width() as i32;
        let corner = (p + rad) as u32;
        let far = c - p - rad; // first cache column/row of the right/bottom corners
        // Corners.
        blend_pixmap_px(cv, pm.as_ref(), 0, 0, corner, corner, x - p, y - p);
        blend_pixmap_px(cv, pm.as_ref(), far as u32, 0, corner, corner, x + w - rad, y - p);
        blend_pixmap_px(cv, pm.as_ref(), 0, far as u32, corner, corner, x - p, y + h - rad);
        blend_pixmap_px(cv, pm.as_ref(), far as u32, far as u32, corner, corner, x + w - rad, y + h - rad);
        // Straight parts: the cache's middle row and column, stretched.
        let px = |cx: i32, cy: i32| pm.pixel(cx as u32, cy as u32).map(|q| q.demultiply()).map(|q| Color::from_rgba8(q.red(), q.green(), q.blue(), q.alpha()));
        let mid = p + rad;
        for j in 0..corner as i32 {
            if let Some(col) = px(mid, j).filter(|c| c.alpha() > 0.0) {
                fill_rect(cv, (x + rad) as f32, (y - p + j) as f32, (w - 2 * rad) as f32, 1.0, col);
            }
            if let Some(col) = px(mid, far + j).filter(|c| c.alpha() > 0.0) {
                fill_rect(cv, (x + rad) as f32, (y + h - rad + j) as f32, (w - 2 * rad) as f32, 1.0, col);
            }
            if let Some(col) = px(j, mid).filter(|c| c.alpha() > 0.0) {
                fill_rect(cv, (x - p + j) as f32, (y + rad) as f32, 1.0, (h - 2 * rad) as f32, col);
            }
            if let Some(col) = px(far + j, mid).filter(|c| c.alpha() > 0.0) {
                fill_rect(cv, (x + w - rad + j) as f32, (y + rad) as f32, 1.0, (h - 2 * rad) as f32, col);
            }
        }
        true
    })
}

/// A panel card: soft shadow, 1 px light edge, opaque body.
pub fn card(cv: &mut Canvas, r: R, radius: f32, body: Color) {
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

/// A whole window drawn as a card: the theme's shadow, edge, radius and `body`
/// color around `r`, and `draw` painting the inside on a canvas of its own, whose
/// (0, 0) is the card's corner and whose size is the card's. The inside is cut to
/// the rounded shape. `layer` keeps the inside's pixels between frames.
pub fn window(cv: &mut Canvas, layer: &mut Option<Pixmap>, r: R, body: Color, draw: impl FnOnce(&mut Canvas)) {
    let (w, h) = (r.2.max(1.0) as u32, r.3.max(1.0) as u32);
    let radius = theme::current().num("style.radius").round();
    card(cv, r, radius, body);
    if !layer.as_ref().is_some_and(|p| p.width() == w && p.height() == h) {
        *layer = Pixmap::new(w, h);
    }
    let Some(pm) = layer.as_mut() else { return };
    pm.fill(Color::TRANSPARENT);
    draw(&mut Canvas::new(pm.as_mut(), 0, 0, w, h));
    crate::canvas::round_corners(pm, radius);
    blend_pixmap_px(cv, pm.as_ref(), 0, 0, w, h, r.0 as i32, r.1 as i32);
}

/// Hover or selection highlight: a light rounded layer at strength `t`.
pub fn highlight(cv: &mut Canvas, r: R, radius: f32, strength: f32, t: f32) {
    if t > 0.004 {
        let c = fade(theme::current().color("control.hover"), strength * t.min(1.0));
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, c);
    }
}

pub const SWITCH_W: f32 = 40.0;
pub const SWITCH_H: f32 = 22.0;

/// An on/off switch at (x, y); `t` goes from 0 (off) to 1 (on), so it can slide.
pub fn switch(cv: &mut Canvas, x: f32, y: f32, t: f32) {
    let t = t.clamp(0.0, 1.0);
    let th = theme::current();
    let track = mix(th.color("control.switch_off"), th.color("control.switch_on"), t);
    fill_rrect(cv, x, y, SWITCH_W, SWITCH_H, SWITCH_H / 2.0, track);
    let kx = x + 11.0 + 18.0 * t;
    fill_circle(cv, kx, y + 11.0, 8.0, th.color("control.knob"));
}

/// A horizontal slider from `x0` to `x1` around `cy`, at `value` (0..=1).
pub fn slider(cv: &mut Canvas, x0: f32, x1: f32, cy: f32, value: f32, active: bool) {
    let th = theme::current();
    fill_rrect(cv, x0, cy - 3.0, x1 - x0, 6.0, 3.0, th.color("control.slider_track"));
    let kx = x0 + (x1 - x0) * value.clamp(0.0, 1.0);
    let col = th.color(if active { "control.slider_fill" } else { "control.slider_inactive" });
    if kx > x0 {
        fill_rrect(cv, x0, cy - 3.0, kx - x0, 6.0, 3.0, col);
    }
    fill_circle(cv, kx, cy, 8.0, th.color("control.knob"));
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
        if (k - 1.0).abs() < 1e-3 {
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

/// How a [`button`] looks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonKind {
    /// The main action: accent background.
    Primary,
    /// Any other action: a faint background.
    Secondary,
}

/// A button with a text label, centered in `r`. `hover` goes from 0 to 1.
pub fn button(cv: &mut Canvas, text: &mut Text, r: R, label: &str, kind: ButtonKind, hover: f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let radius = th.num("style.control_radius").min(r.3 / 2.0);
    let (bg, fg) = match kind {
        ButtonKind::Primary => (mix(th.color("control.button"), th.color("control.button_hover"), hover), th.color("control.button_text")),
        ButtonKind::Secondary => (th.color("control.button_secondary"), th.color("palette.text")),
    };
    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, bg);
    if kind == ButtonKind::Secondary {
        highlight(cv, r, radius, 0.08, hover);
    }
    let size = 14.0;
    let label = text.fit(label, size, Weight::Medium, r.2 - 16.0);
    let lw = text.width(&label, size, Weight::Medium);
    text.draw(cv, &label, (r.0 + (r.2 - lw) / 2.0).round(), (r.1 + r.3 / 2.0 + size * 0.36).round(), size, Weight::Medium, fg);
}

/// The round hover background of an icon button centered at (cx, cy).
pub fn icon_button(cv: &mut Canvas, cx: f32, cy: f32, size: f32, hover: f32) {
    highlight(cv, (cx - size / 2.0, cy - size / 2.0, size, size), size / 2.0, 0.10, hover);
}

/// A row of mutually exclusive choices filling `r`; returns the rectangle of each.
/// `hover(i)` is the hover state of choice `i`.
pub fn segmented(cv: &mut Canvas, text: &mut Text, r: R, labels: &[&str], selected: usize, hover: impl Fn(usize) -> f32) -> Vec<R> {
    let th = theme::current();
    let n = labels.len().max(1) as f32;
    let seg_w = r.2 / n;
    fill_rrect(cv, r.0, r.1, r.2, r.3, r.3 / 2.0, th.color("control.segment"));
    let mut out = Vec::with_capacity(labels.len());
    for (i, label) in labels.iter().enumerate() {
        let sr = (r.0 + i as f32 * seg_w, r.1, seg_w, r.3);
        let inner = (sr.0 + 2.0, sr.1 + 2.0, sr.2 - 4.0, sr.3 - 4.0);
        let fg = if i == selected {
            fill_rrect(cv, inner.0, inner.1, inner.2, inner.3, inner.3 / 2.0, th.color("control.segment_selected"));
            th.color("control.button_text")
        } else {
            highlight(cv, inner, inner.3 / 2.0, 0.08, hover(i));
            th.color("palette.text")
        };
        let size = 13.0;
        let label = text.fit(label, size, Weight::Regular, sr.2 - 10.0);
        let lw = text.width(&label, size, Weight::Regular);
        text.draw(cv, &label, (sr.0 + (sr.2 - lw) / 2.0).round(), (sr.1 + sr.3 / 2.0 + size * 0.36).round(), size, Weight::Regular, fg);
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
}
