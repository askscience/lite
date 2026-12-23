//! Media homes: artwork cards, shelves (a titled row of cards paged with
//! previous/next buttons) and the hero banner on top. LiteAura: `media.js`
//! (`mediaCard`, `shelf`, `shelfCard`, `heroBanner`).
//!
//! The artwork is the caller's: a premultiplied pixmap of the exact size drawn
//! (decoded off the UI thread), or `None` for the fallback icon on a tinted
//! square while it loads. Layout and painting are apart, so hit zones come from
//! the layout (`grid`, `shelf_parts`, `hero_parts`) and never from inside a
//! clipped paint.
//!
//! ```ignore
//! let (cols, cw) = media::grid(body_w - 28.0, 150.0, 14.0);
//! let r = (x, y, cw, media::card_height(cw));
//! media::card(cv, &mut text, r, art.as_deref(), "ui/music", "Title", "Artist", media::Shape::Square, current, hover);
//! let parts = media::shelf_parts(head_r, can_prev, can_next);
//! media::shelf_head(cv, &mut text, head_r, "Recently played", &parts, [hover_prev, hover_next]);
//! let hp = media::hero_parts(&text, hero_r, &["Listen", "Mix"], 5);
//! media::hero(cv, &mut text, hero_r, &hp, art.as_deref(), "ui/music", &item, &["Listen", "Mix"], 0, |i| hover(i));
//! ```

use resvg::tiny_skia::{Color, Pixmap};

use crate::access::{self, Info, Role};
use crate::button::{Button, ButtonKind};
use crate::canvas::{blend_pixmap_px, fill_circle, fill_rect, fill_rrect, Canvas};
use crate::geom::R;
use crate::text::{Metrics, Text, Weight};
use crate::{icon, theme, widgets};

/// Room under a card's artwork for its two lines.
pub const CARD_TEXT_H: f32 = 44.0;
/// Height of a shelf's title row.
pub const SHELF_HEAD_H: f32 = 40.0;
const TITLE: f32 = 13.5;
const SUB: f32 = 12.0;

/// The artwork's shape.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    /// Albums, tracks: rounded corners.
    Square,
    /// Artists, stations: a circle.
    Round,
    /// Videos: a 16:9 frame with rounded corners (LiteAura's `mediaCard`
    /// with `aspect: 'video'`).
    Wide,
}

impl Shape {
    /// Corner radius of the artwork for a side of `side` px.
    pub fn radius(self, side: f32) -> f32 {
        match self {
            Shape::Square | Shape::Wide => (side * 0.06).clamp(4.0, 10.0).round(),
            Shape::Round => (side / 2.0).floor(),
        }
    }
}

/// Columns and card width for a grid `w` px wide with cards at least `min`
/// px wide and `gap` px between them.
pub fn grid(w: f32, min: f32, gap: f32) -> (usize, f32) {
    let cols = ((w + gap) / (min + gap)).floor().max(1.0) as usize;
    let cw = ((w - gap * (cols as f32 - 1.0)) / cols as f32).floor().max(1.0);
    (cols, cw)
}

/// The height of a card `w` px wide (square artwork, then the two lines).
pub fn card_height(w: f32) -> f32 {
    w + CARD_TEXT_H
}

/// The artwork's square in a card's rect.
pub fn art_rect(r: R) -> R {
    (r.0, r.1, r.2, r.2)
}

/// The artwork's height for a card `w` px wide of shape `shape`.
pub fn art_height(w: f32, shape: Shape) -> f32 {
    match shape {
        Shape::Wide => (w * 9.0 / 16.0).round(),
        _ => w,
    }
}

/// [`card_height`] for any shape.
pub fn card_height_for(w: f32, shape: Shape) -> f32 {
    art_height(w, shape) + CARD_TEXT_H
}

/// [`art_rect`] for any shape.
pub fn art_rect_for(r: R, shape: Shape) -> R {
    (r.0, r.1, r.2, art_height(r.2, shape))
}

/// A progress line along the bottom of artwork `a` (a video started).
pub fn art_progress(cv: &mut Canvas, a: R, frac: f32) {
    if frac <= 0.0 || !cv.visible(a.0, a.1 + a.3 - 4.0, a.2, 4.0) {
        return;
    }
    let th = theme::current();
    let inset = Shape::Wide.radius(a.2).min(8.0);
    let (x, w, y) = (a.0 + inset, a.2 - 2.0 * inset, a.1 + a.3 - 7.0);
    fill_rrect(cv, x, y, w, 3.0, 1.5, faded(Color::BLACK, 0.45));
    fill_rrect(cv, x, y, (w * frac.clamp(0.0, 1.0)).max(3.0), 3.0, 1.5, th.color("palette.accent"));
}

/// A small label on artwork `a`'s bottom right corner (a length, `LIVE`),
/// with an optional icon before it (a tick for a watched video).
pub fn art_badge(cv: &mut Canvas, text: &mut Text, a: R, label: &str, icon_name: Option<&str>) {
    if label.is_empty() && icon_name.is_none() {
        return;
    }
    let size = 11.0;
    let iw = if icon_name.is_some() { 14.0 } else { 0.0 };
    let w = (text.width(label, size, Weight::Medium) + iw + if label.is_empty() { 8.0 } else { 12.0 }).ceil();
    let (x, y) = (a.0 + a.2 - w - 6.0, a.1 + a.3 - 26.0);
    if !cv.visible(x, y, w, 18.0) {
        return;
    }
    fill_rrect(cv, x, y, w, 18.0, 5.0, faded(Color::BLACK, 0.68));
    let white = Color::from_rgba8(255, 255, 255, 255);
    let mut tx = x + 6.0;
    if let Some(n) = icon_name {
        icon::draw(cv, n, tx + 5.0, y + 9.0, 11.0, white);
        tx += iw;
    }
    if !label.is_empty() {
        text.draw(cv, label, tx, y + 13.0, size, Weight::Medium, white);
    }
}

/// Paints artwork in `a` (a square): the pixmap, or `fallback` on a tint. A
/// pixmap of another size (the one shown before a resize) is stretched to fit.
pub fn artwork(cv: &mut Canvas, a: R, art: Option<&Pixmap>, fallback: &str, shape: Shape) {
    if !cv.visible(a.0, a.1, a.2, a.3) {
        return;
    }
    let th = theme::current();
    match art {
        Some(pm) if (pm.width() as f32 - a.2 * cv.scale()).abs() >= 1.5 || (pm.height() as f32 - a.3 * cv.scale()).abs() >= 1.5 => {
            let to = (a.0.round(), a.1.round(), a.2.round(), a.3.round());
            crate::imageview::paint_scaled(cv, pm.as_ref(), to, to, crate::imageview::Quality::Best)
        }
        // Made at the device size (HiDPI): one pixel per device pixel.
        Some(pm) if cv.scale() != 1.0 && (pm.width() as f32 - a.2 * cv.scale()).abs() < 1.5 => {
            cv.draw_device_pixmap(a.0.round(), a.1.round(), pm.as_ref(), &resvg::tiny_skia::PixmapPaint::default())
        }
        Some(pm) => blend_pixmap_px(cv, pm.as_ref(), 0, 0, pm.width().min(a.2 as u32 + 1), pm.height().min(a.3 as u32 + 1), a.0.round() as i32, a.1.round() as i32),
        None => {
            let tint = th.color("control.button_secondary");
            match shape {
                Shape::Square | Shape::Wide => fill_rrect(cv, a.0, a.1, a.2, a.3, shape.radius(a.2), tint),
                Shape::Round => fill_circle(cv, a.0 + a.2 / 2.0, a.1 + a.3 / 2.0, a.2 / 2.0, tint),
            }
            icon::draw(cv, fallback, a.0 + a.2 / 2.0, a.1 + a.3 / 2.0, (a.2 * 0.34).clamp(14.0, 64.0).round(), th.color("palette.muted"));
        }
    }
}

/// A card in `r` (from [`card_height`]): artwork, title and subtitle under it.
/// `current` marks what plays now (an accent ring and title).
#[allow(clippy::too_many_arguments)]
pub fn card(cv: &mut Canvas, text: &mut Text, r: R, art: Option<&Pixmap>, fallback: &str, title: &str, subtitle: &str, shape: Shape, current: bool, hover: f32) {
    if !cv.visible(r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 8.0) {
        return;
    }
    let th = theme::current();
    let a = art_rect_for(r, shape);
    artwork(cv, a, art, fallback, shape);
    let radius = shape.radius(a.2);
    access::add(cv, r, || Info::new(Role::Row, title).on(current));
    {
        let _parts = access::quiet(cv);
        widgets::highlight(cv, a, radius, 0.12, hover);
    }
    if current {
        let acc = th.color("palette.accent");
        fill_circle(cv, a.0 + a.2 - 16.0, a.1 + a.3 - 16.0, 11.0, acc);
        icon::draw(cv, "ui/music", a.0 + a.2 - 16.0, a.1 + a.3 - 16.0, 12.0, th.color("palette.panel"));
    }
    let tx = if shape == Shape::Round { None } else { Some(r.0) };
    let title_c = if current { th.color("palette.accent") } else { th.color("palette.text") };
    let y1 = (r.1 + a.3 + 8.0 + TITLE * 0.8).round();
    let y2 = (y1 + SUB + 6.0).round();
    match tx {
        Some(x) => {
            text.draw_fit(cv, title, x, y1, TITLE, Weight::Medium, title_c, r.2);
            if !subtitle.is_empty() {
                text.draw_fit(cv, subtitle, x, y2, SUB, Weight::Regular, th.color("palette.muted"), r.2);
            }
        }
        None => {
            let cx = r.0 + r.2 / 2.0;
            let t = text.fit(title, TITLE, Weight::Medium, r.2);
            text.draw_center(cv, &t, cx, y1, TITLE, Weight::Medium, title_c);
            if !subtitle.is_empty() {
                let s = text.fit(subtitle, SUB, Weight::Regular, r.2);
                text.draw_center(cv, &s, cx, y2, SUB, Weight::Regular, th.color("palette.muted"));
            }
        }
    }
}

/// A shelf's title row: the previous and next buttons, when the row pages.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShelfParts {
    pub prev: Option<R>,
    pub next: Option<R>,
}

/// Where a shelf's paging buttons go in its title row `r`.
pub fn shelf_parts(r: R, can_prev: bool, can_next: bool) -> ShelfParts {
    if !can_prev && !can_next {
        return ShelfParts::default();
    }
    let s = 32.0;
    let y = r.1 + (r.3 - s) / 2.0;
    ShelfParts { prev: Some((r.0 + r.2 - 2.0 * s - 4.0, y, s, s)), next: Some((r.0 + r.2 - s, y, s, s)) }
}

/// The number of cards a shelf shows at once in `w` px, at least `min` px each.
pub fn shelf_columns(w: f32, min: f32, gap: f32) -> (usize, f32) {
    grid(w, min, gap)
}

/// Paints a shelf's title row: the title, the paging buttons of `parts`
/// (dimmed when they cannot move: `can` is (previous, next)).
pub fn shelf_head(cv: &mut Canvas, text: &mut Text, r: R, title: &str, parts: &ShelfParts, can: (bool, bool), hover: [f32; 2]) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let room = parts.prev.map(|p| p.0 - r.0 - 8.0).unwrap_or(r.2);
    text.draw_fit(cv, title, r.0, (r.1 + r.3 / 2.0 + 16.0 * 0.36).round(), 16.0, Weight::Medium, th.color("palette.text"), room);
    for (i, (p, on)) in [(parts.prev, can.0), (parts.next, can.1)].into_iter().enumerate() {
        let Some(p) = p else { continue };
        let c = if on { th.color("palette.text") } else { faded(th.color("palette.muted"), 0.45) };
        access::add(cv, p, || Info::button("").icon(if i == 0 { "ui/chevron-left" } else { "ui/chevron-right" }).disabled(!on));
        widgets::highlight(cv, p, p.3 / 2.0, 0.10, if on { hover[i] } else { 0.0 });
        icon::draw(cv, if i == 0 { "ui/chevron-left" } else { "ui/chevron-right" }, p.0 + p.2 / 2.0, p.1 + p.3 / 2.0, 18.0, c);
    }
}

/// One item of a [`hero`] banner.
#[derive(Clone, Debug, Default)]
pub struct HeroItem {
    pub kicker: String,
    pub kicker_icon: &'static str,
    pub title: String,
    pub meta: String,
}

/// Where a hero's parts go: the artwork, its buttons and its dots.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeroParts {
    pub art: R,
    pub text_x: f32,
    pub actions: Vec<R>,
    pub dots: Vec<R>,
}

/// The hero's height for a width `w`.
pub fn hero_height(w: f32) -> f32 {
    if w < 520.0 { 186.0 } else { 232.0 }
}

/// Lays out a hero in `r` with buttons labelled `actions` (the first is the
/// primary one) and `dots` items to rotate through (no dots for one).
pub fn hero_parts(text: &impl Metrics, r: R, actions: &[&str], dots: usize) -> HeroParts {
    hero_parts_for(text, r, actions, dots, Shape::Square)
}

/// [`hero_parts`] with artwork of `shape` ([`Shape::Wide`] for a video's
/// frame; it gives up to 45% of the width).
pub fn hero_parts_for(text: &impl Metrics, r: R, actions: &[&str], dots: usize, shape: Shape) -> HeroParts {
    let pad = if r.2 < 520.0 { 14.0 } else { 22.0 };
    // Dots get a strip of their own at the bottom.
    let strip = if dots > 1 { 14.0 } else { 0.0 };
    let side = (r.3 - 2.0 * pad - strip).max(40.0);
    let art_w = match shape {
        Shape::Wide => (side * 16.0 / 9.0).min(r.2 * 0.45).round(),
        _ => side,
    };
    let art = (r.0 + pad, r.1 + pad, art_w, if shape == Shape::Wide { (art_w * 9.0 / 16.0).round() } else { side });
    let text_x = art.0 + art_w + pad;
    let mut actions_r = Vec::new();
    let mut x = text_x;
    let by = r.1 + pad + side - 36.0;
    for (i, label) in actions.iter().enumerate() {
        let kind = if i == 0 { ButtonKind::Primary } else { ButtonKind::Secondary };
        let w = Button::new(label, kind).width(text).min((r.0 + r.2 - pad - x).max(36.0));
        if x + 36.0 > r.0 + r.2 - pad {
            break;
        }
        actions_r.push((x, by, w, 36.0));
        x += w + 8.0;
    }
    let mut dots_r = Vec::new();
    if dots > 1 {
        let d = 18.0;
        let total = dots as f32 * d;
        let x0 = r.0 + (r.2 - total) / 2.0;
        for i in 0..dots {
            dots_r.push((x0 + i as f32 * d, r.1 + r.3 - pad / 2.0 - d + 2.0, d, d));
        }
    }
    HeroParts { art, text_x, actions: actions_r, dots: dots_r }
}

/// Paints a hero banner in `r`: a tinted card, the artwork at the left, the
/// kicker, title and meta lines, the buttons (`actions`: label and icon name)
/// and the dots, `shown` the item in view.
#[allow(clippy::too_many_arguments)]
pub fn hero(cv: &mut Canvas, text: &mut Text, r: R, parts: &HeroParts, art: Option<&Pixmap>, fallback: &str, item: &HeroItem, actions: &[&str], shown: usize, hover: impl Fn(usize) -> f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let radius = th.num("style.radius").max(10.0);
    let acc = th.color("palette.accent");
    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, mix(th.color("palette.panel"), acc, 0.14));
    let shape = if parts.art.2 > parts.art.3 + 1.0 { Shape::Wide } else { Shape::Square };
    artwork(cv, parts.art, art, fallback, shape);
    let x = parts.text_x;
    let room = (r.0 + r.2 - x - 14.0).max(10.0);
    let mut y = parts.art.1 + 14.0;
    if !item.kicker.is_empty() {
        let mut kx = x;
        if !item.kicker_icon.is_empty() {
            icon::draw(cv, item.kicker_icon, x + 7.0, y - 4.0, 13.0, acc);
            kx += 19.0;
        }
        text.draw_fit(cv, &item.kicker, kx, y, 12.0, Weight::Medium, acc, room - (kx - x));
        y += 12.0;
    }
    let big = if r.2 < 520.0 { 18.0 } else { 23.0 };
    y += big + 4.0;
    text.draw_fit(cv, &item.title, x, y.round(), big, Weight::Medium, th.color("palette.text"), room);
    if !item.meta.is_empty() {
        y += 20.0;
        text.draw_fit(cv, &item.meta, x, y.round(), 13.0, Weight::Regular, th.color("palette.muted"), room);
    }
    for (i, b) in parts.actions.iter().enumerate() {
        let Some(label) = actions.get(i) else { break };
        let kind = if i == 0 { ButtonKind::Primary } else { ButtonKind::Secondary };
        Button::new(label, kind).paint(cv, text, *b, hover(i));
    }
    for (i, d) in parts.dots.iter().enumerate() {
        let on = i == shown;
        access::add(cv, *d, || Info::new(Role::Choice, &(i + 1).to_string()).on(on));
        let c = if on { acc } else { faded(th.color("palette.muted"), 0.5) };
        let w = if on { 12.0 } else { 6.0 };
        fill_rrect(cv, d.0 + (d.2 - w) / 2.0, d.1 + d.3 / 2.0 - 3.0, w, 6.0, 3.0, c);
    }
}

/// A thin progress line (what plays, how far), `frac` 0 to 1.
pub fn progress_line(cv: &mut Canvas, r: R, frac: f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    fill_rect(cv, r.0, r.1, r.2, r.3, th.color("control.separator"));
    let w = (r.2 * frac.clamp(0.0, 1.0)).round();
    if w > 0.0 {
        fill_rect(cv, r.0, r.1, w, r.3, th.color("palette.accent"));
    }
}

fn faded(c: Color, a: f32) -> Color {
    let mut c = c;
    c.apply_opacity(a);
    c
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let l = |x: f32, y: f32| x + (y - x) * t;
    Color::from_rgba(l(a.red(), b.red()), l(a.green(), b.green()), l(a.blue(), b.blue()), a.alpha()).unwrap_or(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The picture a pixmap of another size stands in for fills its box.
    #[test]
    fn artwork_of_another_size_fills_the_box() {
        let mut art = Pixmap::new(40, 40).unwrap();
        art.fill(Color::from_rgba8(200, 10, 10, 255));
        for side in [24.0f32, 40.0, 57.0] {
            let mut out = Pixmap::new(80, 80).unwrap();
            let mut cv = Canvas::new(out.as_mut(), 0, 0, 80, 80);
            artwork(&mut cv, (10.0, 10.0, side, side), Some(&art), "ui/music", Shape::Square);
            let red = |x: u32, y: u32| out.pixel(x, y).unwrap().red() > 150;
            let last = 10 + side as u32 - 1;
            assert!(red(11, 11) && red(last - 1, last - 1), "side {side}");
            assert!(!red(last + 2, last + 2), "side {side}");
        }
    }

    #[test]
    fn grid_fills_the_width() {
        let (cols, w) = grid(628.0, 150.0, 14.0);
        assert_eq!(cols, 3);
        assert!(cols as f32 * w + 2.0 * 14.0 <= 628.0);
        assert_eq!(grid(100.0, 150.0, 14.0).0, 1);
    }

    #[test]
    fn shelf_buttons_only_when_paging() {
        assert_eq!(shelf_parts((0.0, 0.0, 400.0, 40.0), false, false), ShelfParts::default());
        let p = shelf_parts((0.0, 0.0, 400.0, 40.0), false, true);
        assert!(p.next.unwrap().0 > p.prev.unwrap().0);
    }

    #[test]
    fn wide_cards_are_sixteen_by_nine() {
        assert_eq!(art_height(160.0, Shape::Wide), 90.0);
        assert_eq!(card_height_for(160.0, Shape::Wide), 90.0 + CARD_TEXT_H);
        assert_eq!(card_height_for(160.0, Shape::Square), card_height(160.0));
        let t = Text::new();
        let p = hero_parts_for(&t, (0.0, 0.0, 900.0, 232.0), &["Watch"], 1, Shape::Wide);
        assert!(p.art.2 > p.art.3);
        assert!(p.actions[0].0 > p.art.0 + p.art.2);
    }

    #[test]
    fn hero_parts_place_buttons_and_dots() {
        let t = Text::new();
        let p = hero_parts(&t, (0.0, 0.0, 700.0, 220.0), &["Listen", "Mix"], 5);
        assert_eq!(p.actions.len(), 2);
        assert_eq!(p.dots.len(), 5);
        assert!(p.actions[0].0 >= p.art.0 + p.art.2);
    }
}
