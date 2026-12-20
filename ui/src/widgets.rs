//! Controls drawn with the Aura look. Each takes its animation state as a number
//! (0..=1), so the caller decides what moves and for how long.

use std::cell::RefCell;

use resvg::tiny_skia::{Color, FilterQuality, Pixmap, PixmapPaint, Transform};

use crate::canvas::{blend_pixmap_px, fill_circle, fill_rect, fill_ring, fill_rrect, shadow, Canvas};
use crate::text::FxMap;
use crate::color::{fade, mix, rgba, Theme};
use crate::geom::R;
use crate::text::{Text, Weight};

const SHADOW_LAYERS: u32 = 4;
const SHADOW_ALPHA: f32 = 0.07;
const SHADOW_DY: f32 = 3.0;
/// Margin of the frame around the body: shadow spread plus its drop.
const FRAME_PAD: u32 = SHADOW_LAYERS * 2 + SHADOW_DY as u32 + 1;

thread_local! {
    /// Card frames (shadow and light edge around an empty body) by corner radius.
    static FRAMES: RefCell<FxMap<u32, Pixmap>> = RefCell::new(FxMap::default());
}

/// Paints shadow and edge around a body of `radius` once, small: (2r+1)² body.
fn frame(radius: u32) -> Option<Pixmap> {
    let b = 2 * radius + 1;
    let c = b + 2 * FRAME_PAD;
    let mut pm = Pixmap::new(c, c)?;
    {
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, c, c);
        let (p, b, r) = (FRAME_PAD as f32, b as f32, radius as f32);
        shadow(&mut cv, p, p, b, b, r, SHADOW_LAYERS, SHADOW_ALPHA, SHADOW_DY);
        fill_ring(&mut cv, (p - 1.0, p - 1.0, b + 2.0, b + 2.0, r + 1.0), (p, p, b, b, r), rgba(255, 255, 255, 0.10));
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
    FRAMES.with(|f| {
        let mut f = f.borrow_mut();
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
    if !cv.visible(r.0 - 10.0, r.1 - 10.0, r.2 + 20.0, r.3 + 20.0) {
        return;
    }
    let whole = |v: f32| v.fract() == 0.0;
    if whole(r.0) && whole(r.1) && whole(r.2) && whole(r.3) && whole(radius) && card_frame(cv, r, radius as u32) {
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, body);
        return;
    }
    shadow(cv, r.0, r.1, r.2, r.3, radius, SHADOW_LAYERS, SHADOW_ALPHA, SHADOW_DY);
    // The light edge: a 1 px band around the body.
    fill_ring(cv, (r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, radius + 1.0), (r.0, r.1, r.2, r.3, radius), rgba(255, 255, 255, 0.10));
    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, body);
}

/// Hover or selection highlight: a light rounded layer at strength `t`.
pub fn highlight(cv: &mut Canvas, r: R, radius: f32, strength: f32, t: f32) {
    if t > 0.004 {
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, Theme::veil(strength * t.min(1.0)));
    }
}

pub const SWITCH_W: f32 = 40.0;
pub const SWITCH_H: f32 = 22.0;

/// An on/off switch at (x, y); `t` goes from 0 (off) to 1 (on), so it can slide.
pub fn switch(cv: &mut Canvas, x: f32, y: f32, t: f32) {
    let t = t.clamp(0.0, 1.0);
    let track = mix(rgba(255, 255, 255, 0.16), Theme::accent(), t);
    fill_rrect(cv, x, y, SWITCH_W, SWITCH_H, SWITCH_H / 2.0, track);
    let kx = x + 11.0 + 18.0 * t;
    fill_circle(cv, kx, y + 11.0, 8.0, Theme::fg());
}

/// A horizontal slider from `x0` to `x1` around `cy`, at `value` (0..=1).
pub fn slider(cv: &mut Canvas, x0: f32, x1: f32, cy: f32, value: f32, active: bool) {
    fill_rrect(cv, x0, cy - 3.0, x1 - x0, 6.0, 3.0, rgba(255, 255, 255, 0.12));
    let kx = x0 + (x1 - x0) * value.clamp(0.0, 1.0);
    let col = if active { Theme::accent() } else { Theme::faint() };
    if kx > x0 {
        fill_rrect(cv, x0, cy - 3.0, kx - x0, 6.0, 3.0, col);
    }
    fill_circle(cv, kx, cy, 8.0, Theme::fg());
}

/// A thin vertical separator.
pub fn separator(cv: &mut Canvas, x: f32, y: f32, h: f32) {
    fill_rect(cv, x, y, 1.0, h, rgba(255, 255, 255, 0.14));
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
    text.draw(cv, &initial, (x + (s - iw) / 2.0).round(), (y + s * 0.64).round(), size, Weight::Medium, fade(Theme::fg(), opacity));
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
        card(&mut Canvas::new(a.as_mut(), 0, 0, w, h), r, 16.0, Theme::panel());
        {
            let mut cv = Canvas::new(b.as_mut(), 0, 0, w, h);
            shadow(&mut cv, r.0, r.1, r.2, r.3, 16.0, SHADOW_LAYERS, SHADOW_ALPHA, SHADOW_DY);
            fill_ring(&mut cv, (r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, 17.0), (r.0, r.1, r.2, r.3, 16.0), rgba(255, 255, 255, 0.10));
            fill_rrect(&mut cv, r.0, r.1, r.2, r.3, 16.0, Theme::panel());
        }
        let worst = a.data().iter().zip(b.data()).map(|(x, y)| (*x as i32 - *y as i32).abs()).max().unwrap();
        assert!(worst <= 3, "differs by {worst}");
    }
}
