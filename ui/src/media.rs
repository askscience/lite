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
//! let (cols, cw) = media::grid(w, media::CARD_MIN, media::GAP);
//! let r = (media::grid_x(x, w, cols, media::GAP, i), y, cw, media::card_height_for(cw, shape));
//! Card { art: art.as_deref(), icon: "ui/music", title, sub, play: Some(play_hover), lifts: true, hover, ..Card::default() }.paint(cv, &mut text, r);
//! hits.push((media::play_rect(r), Hit::Play(i)));     // on top of the card's own
//! let parts = media::shelf_parts(head_r, can_prev, can_next);
//! media::shelf_head(cv, &mut text, head_r, "Recently played", &parts, [hover_prev, hover_next]);
//! let hp = media::hero_parts(&text, hero_r, &["Listen", "Mix"], 5);
//! media::hero(cv, &mut text, hero_r, &hp, art.as_deref(), "ui/music", &item, &["Listen", "Mix"], 0, |i| hover(i));
//! ```

use resvg::tiny_skia::{Color, Pixmap};

use crate::access::{self, Info, Role};
use crate::button::{Button, ButtonKind};
use crate::button::KEY_SMALL;
use crate::canvas::{blend_pixmap_px, fill_circle, fill_rect, fill_rrect, shade_down, Canvas};
use crate::color::{contrast, oklch};
use crate::geom::R;
use crate::text::{baseline, Metrics, Spaced, Text, Weight, HEADING_SPACING};
use crate::tint::Tint;
use crate::{icon, theme, widgets};

/// Room under a round card's artwork for its two lines. The others carry their title on
/// the picture.
pub const CARD_TEXT_H: f32 = 44.0;
/// The least width of a card and the space between two, and the width in a narrow window.
pub const CARD_MIN: f32 = 168.0;
pub const CARD_MIN_NARROW: f32 = 138.0;
pub const GAP: f32 = 14.0;
/// How far a card that lifts goes up under the pointer: paint so much more over it.
pub const LIFT: f32 = 3.0;
/// Height of a shelf's title row.
pub const SHELF_HEAD_H: f32 = 42.0;
/// Size of a shelf's title.
pub const HEADING: f32 = 19.0;
const TITLE: f32 = 14.0;
const SUB: f32 = 12.0;
/// The lines of a card's texts, and their place on the picture.
const TITLE_LINE: f32 = 16.8;
const SUB_LINE: f32 = 20.3;
const TEXT_X: f32 = 13.0;
const TEXT_Y: f32 = 11.0;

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
    /// News, photos: 16:10.
    Photo,
    /// Books, films: 2:3, standing.
    Tall,
}

impl Shape {
    /// Corner radius of the artwork for a side of `side` px: 15 of a card, less of a
    /// small picture in a row or a bar.
    pub fn radius(self, side: f32) -> f32 {
        match self {
            Shape::Square | Shape::Wide | Shape::Photo | Shape::Tall if side >= 100.0 => 15.0,
            Shape::Square | Shape::Wide | Shape::Photo | Shape::Tall => (5.0 + 0.1 * side).clamp(4.0, 12.0).round(),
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

/// The left edge of column `i` of a [`grid`] from `x`, on a whole pixel: the columns
/// spread over the whole width.
pub fn grid_x(x: f32, w: f32, cols: usize, gap: f32, i: usize) -> f32 {
    let cols = cols.max(1) as f32;
    (x + i as f32 * ((w - gap * (cols - 1.0)) / cols + gap)).round()
}

/// The height of a square card `w` px wide ([`card_height_for`] for the others).
pub fn card_height(w: f32) -> f32 {
    card_height_for(w, Shape::Square)
}

/// The artwork's square in a card's rect.
pub fn art_rect(r: R) -> R {
    (r.0, r.1, r.2, r.2)
}

/// The artwork's height for a card `w` px wide of shape `shape`.
pub fn art_height(w: f32, shape: Shape) -> f32 {
    match shape {
        Shape::Wide => (w * 9.0 / 16.0).round(),
        Shape::Photo => (w / 1.6).round(),
        Shape::Tall => (w * 1.5).round(),
        _ => w,
    }
}

/// The height of a card: its picture's, and two lines under a round one.
pub fn card_height_for(w: f32, shape: Shape) -> f32 {
    art_height(w, shape) + if shape == Shape::Round { CARD_TEXT_H } else { 0.0 }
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

/// A small label on artwork `a`'s top left corner (a length, `LIVE`),
/// with an optional icon before it (a tick for a watched video).
pub fn art_badge(cv: &mut Canvas, text: &mut Text, a: R, label: &str, icon_name: Option<&str>) {
    if label.is_empty() && icon_name.is_none() {
        return;
    }
    let size = 11.0;
    let iw = if icon_name.is_some() { 14.0 } else { 0.0 };
    let w = (text.width(label, size, Weight::Medium) + iw + if label.is_empty() { 8.0 } else { 12.0 }).ceil();
    let (x, y) = (a.0 + 9.0, a.1 + 9.0);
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
                Shape::Square | Shape::Wide | Shape::Photo | Shape::Tall => fill_rrect(cv, a.0, a.1, a.2, a.3, shape.radius(a.2), tint),
                Shape::Round => fill_circle(cv, a.0 + a.2 / 2.0, a.1 + a.3 / 2.0, a.2 / 2.0, tint),
            }
            icon::draw(cv, fallback, a.0 + a.2 / 2.0, a.1 + a.3 / 2.0, (a.2 * 0.34).clamp(14.0, 64.0).round(), th.color("palette.muted"));
        }
    }
}

/// A picture with its title: on it, at its foot, over a shade in the picture's own hue;
/// under it when it is round.
#[derive(Clone, Copy, Debug)]
pub struct Card<'a> {
    pub art: Option<&'a Pixmap>,
    /// The catalog icon shown while there is no picture.
    pub icon: &'a str,
    pub title: &'a str,
    pub sub: &'a str,
    pub shape: Shape,
    /// What plays or is open now.
    pub current: bool,
    /// How far it is (0: no line).
    pub progress: f32,
    /// The hover of its play button ([`play_rect`]), which shows with the card's own
    /// hover; `None`: it has none.
    pub play: Option<f32>,
    /// Titles under the picture ([`CARD_TEXT_H`] px more) and not on it: for pages of
    /// documents, which have words there themselves.
    pub below: bool,
    /// Goes up a little under the pointer: the app paints [`LIFT`] px over it too.
    pub lifts: bool,
    /// The title goes on in a second line: a headline.
    pub long: bool,
    pub hover: f32,
}

impl Default for Card<'_> {
    fn default() -> Self {
        Card { art: None, icon: "", title: "", sub: "", shape: Shape::Square, current: false, progress: 0.0, play: None, below: false, lifts: false, long: false, hover: 0.0 }
    }
}

/// Where the play button of a card in `r` is.
pub fn play_rect(r: R) -> R {
    (r.0 + r.2 - 10.0 - KEY_SMALL, r.1 + 10.0, KEY_SMALL, KEY_SMALL)
}

/// What the shade of a picture needs to know of it.
#[derive(Clone, Copy)]
struct Shade {
    color: Color,
    /// The grey as light as the lightest part under the texts.
    light: u8,
}

/// The shades of the pictures shown last: looked at once each.
fn shade_of(pm: &Pixmap) -> Shade {
    const KEPT: usize = 96;
    thread_local! {
        static SEEN: std::cell::RefCell<Vec<((usize, u32, u32, u64), Shade)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let data = pm.data();
    // The address alone may be another picture's by now.
    let step = (data.len() / 61).max(1);
    let sum = data.iter().step_by(step).fold(7u64, |h, b| h.wrapping_mul(31).wrapping_add(*b as u64));
    let key = (data.as_ptr() as usize, pm.width(), pm.height(), sum ^ crate::tint::grey() as u64);
    SEEN.with(|s| {
        let s = &mut *s.borrow_mut();
        if let Some((_, v)) = s.iter().find(|(k, _)| *k == key) {
            return *v;
        }
        // In plain greys no color is taken from a picture.
        let tint = if crate::tint::grey() { Tint::new(250.0, 0.0) } else { Tint::of_picture(pm) };
        let px = data.as_chunks::<4>().0;
        let low = &px[px.len() * 11 / 20..];
        let mut greys: Vec<u8> = low.iter().step_by((low.len() / 1024).max(1) | 1).map(|p| ((p[0] as u32 * 54 + p[1] as u32 * 183 + p[2] as u32 * 19) >> 8) as u8).collect();
        greys.sort_unstable();
        let light = greys.get(greys.len() * 19 / 20).copied().unwrap_or(255);
        let v = Shade { color: oklch(0.2, 0.06_f32.min(tint.chroma), tint.hue), light };
        if s.len() >= KEPT {
            s.remove(0);
        }
        s.push((key, v));
        v
    })
}

impl Card<'_> {
    /// Paints it in `r` ([`card_height_for`] tall).
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, r: R) {
        let hover = self.hover.clamp(0.0, 1.0);
        if !cv.visible(r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 8.0) {
            return;
        }
        access::add(cv, r, || Info::new(Role::Row, self.title).on(self.current));
        let _parts = access::quiet(cv);
        let th = theme::current();
        let r = if self.lifts { (r.0, (r.1 - LIFT * hover).round(), r.2, r.3) } else { r };
        let a = art_rect_for(r, self.shape);
        let radius = self.shape.radius(a.2);
        artwork(cv, a, self.art, self.icon, self.shape);
        if self.below || self.shape == Shape::Round {
            self.under(cv, text, a, &th);
        } else {
            self.on_it(cv, text, a, radius, &th);
        }
        if !self.lifts {
            widgets::highlight(cv, a, radius, 0.10, hover);
        }
        if self.current {
            let (cx, cy) = (a.0 + 21.0, a.1 + 21.0);
            fill_circle(cv, cx, cy, 11.0, th.color("palette.accent"));
            icon::draw(cv, "ui/music", cx, cy, 12.0, th.color("palette.on_accent"));
        }
        if let Some(h) = self.play.filter(|_| hover > 0.01) {
            let white = Color::WHITE;
            let p = play_rect(r);
            let c = (p.0 + p.2 / 2.0, p.1 + p.3 / 2.0);
            // It comes with the pointer: a disc of its own, always white on a picture.
            fill_circle(cv, c.0, c.1, p.2 / 2.0 * (1.0 + 0.05 * h), faded(white, hover));
            crate::button::play_solid(cv, c.0, c.1, 16.0, faded(Color::from_rgba8(0x16, 0x18, 0x1f, 255), hover));
        }
    }

    /// The texts at the foot of the picture `a`.
    fn on_it(&self, cv: &mut Canvas, text: &mut Text, a: R, radius: f32, th: &theme::Theme) {
        let line = if self.progress > 0.0 { 11.0 } else { 0.0 };
        let sub_h = if self.sub.is_empty() { 3.0 } else { theme::line(SUB_LINE) };
        let y2 = a.1 + a.3 - TEXT_Y - line - sub_h;
        let (x, room) = (a.0 + TEXT_X, a.2 - 2.0 * TEXT_X);
        let mut cuts = Vec::new();
        if self.long && text.width(self.title, TITLE, Weight::Bold) > room {
            text.wrap(self.title, TITLE, Weight::Bold, room, &mut cuts);
        }
        // The lines before the last, which takes all the rest.
        let first = if cuts.len() > 1 { Some(cuts[0]) } else { None };
        let y1 = y2 - theme::line(TITLE_LINE) * if first.is_some() { 2.0 } else { 1.0 };
        let shade = match self.art {
            Some(pm) => shade_of(pm),
            None => Shade { color: oklch(0.2, 0.012, 250.0), light: if th.is_dark() { 90 } else { 235 } },
        };
        // The shade grows from a third of the way down to the foot; on a light picture
        // sooner, so that the title is always read.
        const FROM: f32 = 0.35;
        const STRENGTH: f32 = 0.94;
        let t = (((y1 + 3.0 - a.1) / a.3 - FROM) / (1.0 - FROM)).clamp(0.05, 0.95);
        let grey = Color::from_rgba8(shade.light, shade.light, shade.light, 255);
        let need = (0..=47).map(|i| i as f32 * 0.02).find(|&k| contrast(Color::WHITE, crate::color::mix(grey, shade.color, k)) >= 4.5).unwrap_or(STRENGTH);
        let bend = if need <= STRENGTH * t { 1.0 } else { ((need / STRENGTH).min(0.99).ln() / t.ln()).clamp(0.2, 1.0) };
        shade_down(cv, a, radius, FROM, shade.color, STRENGTH, bend);
        let (mut rest, mut y) = (self.title, y1);
        if let Some((from, to)) = first {
            text.draw(cv, self.title[from..to].trim_end(), x, baseline(y, theme::line(TITLE_LINE), TITLE), TITLE, Weight::Bold, Color::WHITE);
            rest = self.title[to..].trim_start();
            y += theme::line(TITLE_LINE);
        }
        text.draw_fit(cv, rest, x, baseline(y, theme::line(TITLE_LINE), TITLE), TITLE, Weight::Bold, Color::WHITE, room);
        if !self.sub.is_empty() {
            // On the line of the title's size, as it is written after it.
            text.draw_fit(cv, self.sub, x, baseline(y2, theme::line(SUB_LINE), TITLE), SUB, Weight::Regular, faded(Color::WHITE, 0.8), room);
        }
        if self.progress > 0.0 {
            let y = (a.1 + a.3 - TEXT_Y - 4.0).round();
            fill_rrect(cv, x, y, room, 4.0, 2.0, faded(Color::WHITE, 0.3));
            fill_rrect(cv, x, y, (room * self.progress.min(1.0)).max(4.0), 4.0, 2.0, Color::WHITE);
        }
    }

    /// The texts under the picture `a`: in the middle of a round one, else from its left.
    fn under(&self, cv: &mut Canvas, text: &mut Text, a: R, th: &theme::Theme) {
        let round = self.shape == Shape::Round;
        let room = if round { a.2 } else { a.2 - 8.0 };
        let y = (a.1 + a.3 + 8.0 + theme::line(TITLE) * 0.8).round();
        let ink = if self.current { th.accent_ink() } else { th.color("palette.text") };
        for (s, y, size, weight, c) in [(self.title, y, TITLE, Weight::Bold, ink), (self.sub, y + theme::line(SUB + 6.0), SUB, Weight::Regular, th.color("palette.muted"))] {
            if s.is_empty() {
            } else if round {
                let s = text.fit(s, size, weight, room);
                text.draw_center(cv, &s, a.0 + a.2 / 2.0, y, size, weight, c);
            } else {
                text.draw_fit(cv, s, a.0 + 4.0, y, size, weight, c, room);
            }
        }
    }
}

/// A [`Card`] in `r` with neither play button nor progress.
#[allow(clippy::too_many_arguments)]
pub fn card(cv: &mut Canvas, text: &mut Text, r: R, art: Option<&Pixmap>, fallback: &str, title: &str, subtitle: &str, shape: Shape, current: bool, hover: f32) {
    Card { art, icon: fallback, title, sub: subtitle, shape, current, hover, ..Card::default() }.paint(cv, text, r);
}

/// A shelf's title row: the previous and next buttons, when the row pages.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShelfParts {
    pub prev: Option<R>,
    pub next: Option<R>,
}

/// The line of a shelf's title in its row `r`: at the top, with room to the pictures.
fn shelf_line(r: R) -> (f32, f32) {
    (r.1, theme::line(HEADING * 1.45).min(r.3))
}

/// Where a shelf's paging buttons go in its title row `r`.
pub fn shelf_parts(r: R, can_prev: bool, can_next: bool) -> ShelfParts {
    if !can_prev && !can_next {
        return ShelfParts::default();
    }
    let s = 34.0;
    let y = shelf_line(r).0 + (shelf_line(r).1 - s) / 2.0;
    ShelfParts { prev: Some((r.0 + r.2 - 2.0 * s - 4.0, y, s, s)), next: Some((r.0 + r.2 - s, y, s, s)) }
}

/// The number of cards a shelf shows at once in `w` px, at least `min` px each.
pub fn shelf_columns(w: f32, min: f32, gap: f32) -> (usize, f32) {
    grid(w, min, gap)
}

/// The title of a part of a page (a shelf, a list), its baseline at `y`.
pub fn heading(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, title: &str, room: f32) {
    let ink = theme::current().color("palette.text");
    match crate::text::cut_with(&Spaced(&*text, HEADING_SPACING), title, HEADING, Weight::Bold, room) {
        None => _ = text.draw_spaced(cv, title, x, y, HEADING, Weight::Bold, HEADING_SPACING, ink),
        Some(i) => {
            let end = text.draw_spaced(cv, &title[..i], x, y, HEADING, Weight::Bold, HEADING_SPACING, ink);
            text.draw(cv, "…", end, y, HEADING, Weight::Bold, ink);
        }
    }
}

/// Paints a shelf's title row: the title, the paging buttons of `parts`
/// (dimmed when they cannot move: `can` is (previous, next)).
pub fn shelf_head(cv: &mut Canvas, text: &mut Text, r: R, title: &str, parts: &ShelfParts, can: (bool, bool), hover: [f32; 2]) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let room = parts.prev.map(|p| p.0 - r.0 - 8.0).unwrap_or(r.2);
    let line = shelf_line(r);
    heading(cv, text, r.0, baseline(line.0, line.1, HEADING), title, room);
    for (i, (p, on)) in [(parts.prev, can.0), (parts.next, can.1)].into_iter().enumerate() {
        let Some(p) = p else { continue };
        let c = if on { th.color("palette.text") } else { faded(th.color("palette.muted"), 0.45) };
        access::add(cv, p, || Info::button("").icon(if i == 0 { "ui/chevron-left" } else { "ui/chevron-right" }).disabled(!on));
        widgets::highlight(cv, p, p.3 / 2.0, 0.10, if on { hover[i] } else { 0.0 });
        icon::draw(cv, if i == 0 { "ui/chevron-left" } else { "ui/chevron-right" }, p.0 + p.2 / 2.0, p.1 + p.3 / 2.0, 20.0, c);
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
    text.draw_fit(cv, &item.title, x, y.round(), big, Weight::Bold, th.color("palette.text"), room);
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
    fill_rect(cv, r.0, r.1, r.2, r.3, th.color("palette.soft2"));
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

    /// White on the lightest of pictures.
    #[test]
    fn a_title_is_read_on_any_picture() {
        let mut text = Text::new();
        for c in [Color::WHITE, Color::BLACK, Color::from_rgba8(255, 230, 120, 255)] {
            for shape in [Shape::Square, Shape::Wide, Shape::Tall] {
                let (w, h) = (160.0, art_height(160.0, shape));
                let mut art = Pixmap::new(160, h as u32).unwrap();
                art.fill(c);
                let mut out = Pixmap::new(160, h as u32).unwrap();
                let mut cv = Canvas::new(out.as_mut(), 0, 0, 160, h as u32);
                Card { art: Some(&art), sub: "Sub", shape, ..Card::default() }.paint(&mut cv, &mut text, (0.0, 0.0, w, h));
                // Beside the texts, at the height of the title's middle.
                let y = (h - TEXT_Y - SUB_LINE - TITLE_LINE / 2.0) as u32;
                let p = out.pixel(150, y).unwrap();
                let k = contrast(Color::WHITE, Color::from_rgba8(p.red(), p.green(), p.blue(), 255));
                assert!(k >= 4.4, "{shape:?} {c:?} {k}");
            }
        }
    }

    #[test]
    fn grid_fills_the_width() {
        assert_eq!(grid_x(34.0, 1112.0, 6, GAP, 5), 972.0);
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
        // The title is on the picture, and under a round one.
        assert_eq!(card_height_for(160.0, Shape::Wide), 90.0);
        assert_eq!(card_height_for(160.0, Shape::Tall), 240.0);
        assert_eq!(card_height_for(160.0, Shape::Square), card_height(160.0));
        assert_eq!(card_height_for(160.0, Shape::Round), 160.0 + CARD_TEXT_H);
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
