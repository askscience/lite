//! The pieces of a desktop widget's content. LiteAura: `widget.js` (`widgetHead`,
//! `widgetEmpty`, `widgetRow`, `widgetStat`, `widgetTiles`, `widgetAction`,
//! `widgetMeter`, `fitRows`). The card around them is the host's
//! (`lite_core::widgets::paint_card`); these go inside [`body`].
//!
//! ```ignore
//! let card = lw::paint_card(cv, w, h);
//! let b = widget::body(card);
//! let top = widget::head(cv, &mut text, b, Some(icons::calendar), &label, &count, false);
//! // laid out once (on data or size changes), painted on every frame:
//! let e = widget::empty_layout(&text, (b.0, top, b.2, b.1 + b.3 - top), Some(&open));
//! widget::empty(cv, &mut text, &e, icons::calendar, &msg, Some(&open), hover);
//! widget::row(cv, &mut text, r, Some(Art::Icon(icons::clock, None)), "Dentist", "Tomorrow 10:00", 0.0, hover);
//! let n = widget::fit_rows(heights, widget::ROW_GAP, area.3); // rows that fit
//! ```
//!
//! Every card has the color of what it shows ([`Hue`], chosen with [`character`]:
//! the app's, a note's, a calendar's, the hour's): its ground is a deep (or in a light
//! theme a pale) shade of it that softens downwards ([`ground`], painted by the host),
//! and so are the head's icon, the art of rows, the main action. All of it is moved
//! until it can be read, so a theme never has to know it. One
//! thing is large on each card ([`stat`], a [`ring`], a picture of
//! [`crate::backdrop`]); the rest is details. Texts are the caller's, already
//! translated.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use resvg::tiny_skia::{Color, Pixmap, PixmapPaint};

use crate::access::{self, Info};
use crate::backdrop::Tones;
use crate::canvas::{fill_circle, fill_device_rect, fill_rrect, Canvas};
use crate::color::{contrast, fade, from_hsv, luminance, mix, over, readable, rgba, to_hsv};
use crate::geom::R;
use crate::icons::IconFn;
use crate::text::{Text, Weight};
use crate::theme::{self, Theme};

/// Padding of the content inside the card (LiteAura `.ui-widget`: 14 px 16 px).
pub const PAD_X: f32 = 16.0;
pub const PAD_Y: f32 = 14.0;
/// Gap between the head and what follows.
pub const GAP: f32 = 8.0;
/// Height and text size of the head line.
pub const HEAD_H: f32 = 18.0;
pub const HEAD_SIZE: f32 = 12.5;
/// Height of a [`row`] with art (36 px art), and of one without art or subtitle.
pub const ROW_H: f32 = 38.0;
pub const ROW_H_PLAIN: f32 = 22.0;
/// Gap between rows of a list.
pub const ROW_GAP: f32 = 6.0;
/// Side of a [`row`]'s art box.
pub const ART: f32 = 36.0;
/// Its corners.
pub const ART_RADIUS: f32 = 10.0;
/// Side of a tile's round face and of the round [`action`].
pub const TILE: f32 = 44.0;
pub const ACTION: f32 = 56.0;
/// Side of the empty state's round button.
pub const EMPTY_BUTTON: f32 = 36.0;

const TITLE: f32 = 13.5;
const SUB: f32 = 12.0;
const EMPTY_PLATE: (f32, f32) = (40.0, 104.0);
const EMPTY_TEXT: f32 = 14.0;
/// How much of the theme's panel covers a card's color at its foot.
const FOOT: f32 = 0.6;
/// The least a card covers of the wallpaper in a transparent theme.
const OPACITY_MIN: f32 = 0.74;

/// The color of an app's widgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Hue {
    /// The theme's accent.
    #[default]
    Accent,
    Red,
    Orange,
    Amber,
    Green,
    Teal,
    Sky,
    Blue,
    Violet,
    Pink,
    Gray,
    /// The color of what a card shows: a note's, a calendar's.
    Of(u8, u8, u8),
}

impl Hue {
    pub const ALL: [Hue; 11] = [Hue::Accent, Hue::Red, Hue::Orange, Hue::Amber, Hue::Green, Hue::Teal, Hue::Sky, Hue::Blue, Hue::Violet, Hue::Pink, Hue::Gray];

    /// The color, readable as small text on the theme's panel.
    pub fn color(self, th: &Theme) -> Color {
        let panel = over(th.color("palette.background"), th.color("palette.panel"));
        let dark = is_dark(th);
        let (h, s) = match self {
            Hue::Accent => {
                let c = readable(th.color("palette.accent"), panel, 4.5);
                return settled(c, th);
            }
            Hue::Red => (2.0, 1.0),
            Hue::Orange => (24.0, 1.0),
            Hue::Amber => (42.0, 1.0),
            Hue::Green => (142.0, 0.9),
            Hue::Teal => (174.0, 0.95),
            Hue::Sky => (197.0, 1.0),
            Hue::Blue => (216.0, 1.0),
            Hue::Violet => (262.0, 0.85),
            Hue::Pink => (334.0, 0.9),
            Hue::Gray => (215.0, 0.22),
            Hue::Of(r, g, b) => {
                let (h, s, _) = to_hsv(rgba(r, g, b, 1.0));
                (h, s.max(0.1) * 1.4)
            }
        };
        let s = s.min(1.0);
        let c = if dark { from_hsv(h, s * 0.6, 0.98, 1.0) } else { from_hsv(h, s * 0.85, 0.72, 1.0) };
        settled(readable(c, panel, 4.5), th)
    }
}

impl From<Color> for Hue {
    fn from(c: Color) -> Hue {
        let c = c.to_color_u8();
        Hue::Of(c.red(), c.green(), c.blue())
    }
}

thread_local! {
    static HUE: Cell<Hue> = const { Cell::new(Hue::Accent) };
    /// The last [`tint`] and [`ground`], with the color and theme they were made for.
    static MADE: RefCell<Option<(Hue, Rc<Theme>, Color, Color)>> = const { RefCell::new(None) };
}

/// Chooses the color of this program's widgets: once when they start, or before
/// each card that has one of its own is painted.
pub fn character(hue: Hue) {
    HUE.with(|h| h.set(hue));
}

fn is_dark(th: &Theme) -> bool {
    luminance(th.color("palette.text")) > luminance(th.color("palette.panel"))
}

/// The color of this program's widgets ([`character`]).
pub fn tint() -> Color {
    made().0
}

/// The tint and the ground, worked out once per color and theme: finding readable
/// ones takes longer than painting a countdown.
fn made() -> (Color, Color) {
    let (hue, th) = (HUE.with(Cell::get), theme::current());
    MADE.with(|m| {
        let mut m = m.borrow_mut();
        if let Some((_, _, tint, ground)) = m.as_ref().filter(|(h, t, ..)| *h == hue && Rc::ptr_eq(t, &th)) {
            return (*tint, *ground);
        }
        let tint = hue.color(&th);
        let mut ground = ground_in(tint, &th);
        ground.set_alpha(opacity(&th));
        *m = Some((hue, th, tint, ground));
        (tint, ground)
    })
}

/// What is drawn on a plate of color `c`.
pub fn on(c: Color) -> Color {
    let th = theme::current();
    let (text, ground) = (th.color("palette.text"), th.color("palette.background"));
    readable(if contrast(ground, c) >= contrast(text, c) { ground } else { text }, c, 4.5)
}

/// `c` moved until it can be read on its own ground, which moves with it a little.
fn settled(c: Color, th: &Theme) -> Color {
    (0..4).fold(c, |c, _| readable(c, ground_in(c, th), 4.6))
}

/// The ground of a card in the color `c`, opaque: as much of its deep or pale shade as
/// leaves the theme's faint text readable.
fn ground_in(c: Color, th: &Theme) -> Color {
    let panel = over(th.color("palette.background"), th.color("palette.panel"));
    let shade = Tones::of(c, is_dark(th)).ground;
    let (text, muted) = (th.color("palette.text"), th.color("palette.muted"));
    (0..=20)
        .map(|i| mix(shade, panel, i as f32 / 20.0))
        .find(|g| contrast(muted, *g) >= 4.6 && contrast(text, *g) >= 7.0)
        .unwrap_or(panel)
}

/// The ground of this program's cards at their top ([`character`]), as see-through as
/// the theme's cards are, down to [`OPACITY_MIN`].
pub fn ground() -> Color {
    made().1
}

/// The theme's, but never so little that a light wallpaper takes the text away.
fn opacity(th: &Theme) -> f32 {
    th.color("widget.background").alpha().max(OPACITY_MIN)
}

/// Softens the ground of `card` towards the theme's panel, more the lower: a row of
/// pixels at a time, as cheap as filling it once.
pub fn settle(cv: &mut Canvas, card: R, radius: f32) {
    if !cv.visible(card.0, card.1, card.2, card.3) {
        return;
    }
    let th = theme::current();
    let panel = th.color("palette.panel");
    let most = FOOT * opacity(&th);
    let k = cv.scale();
    let (x, y) = (cv.dev(card.0), cv.dev(card.1));
    let (w, h) = (cv.dev(card.0 + card.2) - x, cv.dev(card.1 + card.3) - y);
    let (_, oy) = cv.origin();
    for j in (oy - y).max(0)..h.min(oy - y + cv.raw_height() as i32) {
        let t = (j as f32 + 0.5) / h as f32;
        let inset = corner(j, h, radius * k);
        fill_device_rect(cv, x + inset, y + j, w - 2 * inset, 1, fade(panel, most * t * t * (3.0 - 2.0 * t)));
    }
}

/// How far the round corners of radius `r` reach into row `j` of `h`.
fn corner(j: i32, h: i32, r: f32) -> i32 {
    let near = (j as f32 + 0.5).min(h as f32 - j as f32 - 0.5);
    let up = (r - near).max(0.0);
    (r - (r * r - up * up).max(0.0).sqrt()).ceil() as i32
}

/// A history as the ground of a card: `values` (0 to 1, the last at the right end)
/// as a soft hill `height` tall standing on the card's foot, between its corners.
pub fn hill(cv: &mut Canvas, card: R, radius: f32, values: &[f32], height: f32, color: Color) {
    if values.len() < 2 || !cv.visible(card.0, card.1 + card.3 - height, card.2, height) {
        return;
    }
    let k = cv.scale();
    let (x0, bottom) = (cv.dev(card.0), cv.dev(card.1 + card.3));
    let (w, tall) = (cv.dev(card.0 + card.2) - x0, bottom - cv.dev(card.1));
    // From where to where each column goes, up from the foot.
    let columns: Vec<(i32, i32)> = (0..w)
        .map(|i| {
            let at = (i as f32 + 0.5) / w as f32 * (values.len() - 1) as f32;
            let n = (at as usize).min(values.len() - 2);
            let t = at - n as f32;
            let v = values[n] + (values[n + 1] - values[n]) * t * t * (3.0 - 2.0 * t);
            let foot = corner(i, w, radius * k);
            (foot, ((v.clamp(0.0, 1.0) * height * k).round() as i32).min(tall - foot))
        })
        .collect();
    // Row by row: a hill has few edges in a row, and a run of pixels is cheap.
    for up in 0..columns.iter().map(|c| c.1).max().unwrap_or(0) {
        let mut from = None;
        for i in 0..=w {
            let inside = columns.get(i as usize).is_some_and(|&(foot, h)| up >= foot && up < h);
            match (inside, from) {
                (true, None) => from = Some(i),
                (false, Some(a)) => {
                    fill_device_rect(cv, x0 + a, bottom - 1 - up, i - a, 1, color);
                    from = None;
                }
                _ => {}
            }
        }
    }
}

/// `name` large and faint behind the content, its lower right part cut by the card.
pub fn watermark(cv: &mut Canvas, card: R, name: &str, color: Color) {
    let side = (card.2.min(card.3) * 0.78).round();
    let (cx, cy) = (card.0 + card.2 - side * 0.36, card.1 + card.3 - side * 0.34);
    let _quiet = access::quiet(cv);
    // Cut by hand: the part of the glyph outside the rounded card is its lower right.
    crate::canvas::clipped(cv, (cx - side / 2.0, cy - side / 2.0, card.0 + card.2 - cx + side / 2.0 - 6.0, card.1 + card.3 - cy + side / 2.0 - 6.0), |cv| {
        crate::icon::draw(cv, name, cx, cy, side, fade(color, 0.13));
    });
}

/// A ring of radius `r` (to the middle of its line) filled clockwise from the top to
/// `frac`: how much of something there is, with its number inside.
#[allow(clippy::too_many_arguments)]
pub fn ring(cv: &mut Canvas, cx: f32, cy: f32, r: f32, width: f32, frac: f32, color: Color, track: Color) {
    let side = r + width;
    if !cv.visible(cx - side, cy - side, 2.0 * side, 2.0 * side) {
        return;
    }
    let turn = std::f32::consts::TAU;
    let from = -turn / 4.0;
    let f = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
    crate::dial::stroke_arc(cv, cx, cy, r, from, from + turn, width, track);
    if f > 0.0 {
        crate::dial::stroke_arc(cv, cx, cy, r, from, from + turn * f.max(0.004), width, color);
    }
}

/// A slim progress line in `r`, as round as it is tall.
pub fn line(cv: &mut Canvas, r: R, frac: f32, color: Color, track: Color) {
    fill_rrect(cv, r.0, r.1, r.2, r.3, r.3 / 2.0, track);
    let f = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
    if f > 0.0 {
        fill_rrect(cv, r.0, r.1, (r.2 * f).max(r.3), r.3, r.3 / 2.0, color);
    }
}

/// The content box of a widget card `card`.
pub fn body(card: R) -> R {
    (card.0 + PAD_X, card.1 + PAD_Y, card.2 - 2.0 * PAD_X, card.3 - 2.0 * PAD_Y)
}

/// Color of the head line.
pub fn head_color(th: &Theme) -> Color {
    if theme::entry("widget.title").is_some() {
        th.color("widget.title")
    } else {
        th.color("palette.muted")
    }
}

/// The head: a small icon in the widgets' color, the label and an optional trailing
/// text at the right. `hover` brightens it (a head that opens the app). Returns the
/// y where the content under it starts.
#[allow(clippy::too_many_arguments)]
pub fn head(cv: &mut Canvas, text: &mut Text, b: R, icon: Option<IconFn>, label: &str, trailing: &str, hover: bool) -> f32 {
    let th = theme::current();
    let col = if hover { th.color("palette.text") } else { head_color(&th) };
    let cy = b.1 + HEAD_H / 2.0;
    let base = (cy + HEAD_SIZE * 0.36).round();
    let mut x = b.0;
    if let Some(icon) = icon {
        icon(cv, x + 7.5, cy, 15.0, tint());
        x += 22.0;
    }
    let mut right = b.0 + b.2;
    if !trailing.is_empty() {
        right = text.draw_right(cv, trailing, right, base, HEAD_SIZE, Weight::Regular, head_color(&th)) - 8.0;
    }
    if right > x {
        text.draw_fit(cv, label, x, base, HEAD_SIZE, Weight::Medium, col, right - x);
    }
    b.1 + HEAD_H + GAP
}

/// Height of [`count`].
pub const COUNT_H: f32 = 34.0;
const COUNT_SIZE: f32 = 32.0;

/// A head for a list that is about how many there are: the number large in the
/// widgets' color and what it counts beside it. Returns the y where the content
/// under it starts.
pub fn count(cv: &mut Canvas, text: &mut Text, b: R, value: &str, label: &str, hover: bool) -> f32 {
    let th = theme::current();
    let base = (b.1 + COUNT_SIZE * 0.8).round();
    let x = text.draw_fit(cv, value, b.0, base, COUNT_SIZE, Weight::Medium, tint(), b.2) + 10.0;
    let col = if hover { th.color("palette.text") } else { head_color(&th) };
    text.draw_fit(cv, label, x, base, 14.0, Weight::Medium, col, (b.0 + b.2 - x).max(0.0));
    b.1 + COUNT_H + GAP
}

/// Where the parts of an empty state go, worked out once by [`empty_layout`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EmptyBox {
    /// The icon's plate.
    pub plate: R,
    /// The box of the message, and whether it hangs from its top (beside the plate)
    /// or stands on its bottom.
    pub text: R,
    pub beside: bool,
    /// The round button, when there is one.
    pub button: Option<R>,
}

/// Lays out an empty state in `area`: the icon on a plate at the top left, what to
/// know at the bottom left, a round button at the bottom right when there is
/// something to do. In a low area the message goes beside the plate.
pub fn empty_layout(_text: &Text, area: R, action: Option<&str>) -> EmptyBox {
    let (x, y, w, h) = area;
    let line = theme::line(EMPTY_TEXT + 5.0);
    let plate = (h * 0.38).clamp(EMPTY_PLATE.0, EMPTY_PLATE.1).round().min(h).max(0.0);
    let d = EMPTY_BUTTON.min(h.max(24.0));
    let button = action.map(|_| ((x + w - d).round(), (y + h - d).round(), d, d));
    let beside = h < plate + 8.0 + line;
    let text = if beside {
        let tx = x + plate + 12.0;
        (tx, y, (x + w - tx - button.map_or(0.0, |_| d + 8.0)).max(0.0), h)
    } else {
        let top = y + plate + 8.0;
        (x, top, (w - button.map_or(0.0, |_| d + 10.0)).max(0.0), (y + h - top).max(line))
    };
    EmptyBox { plate: (x, y, plate, plate), text, beside, button }
}

/// Paints an empty state laid out by [`empty_layout`] with the same `action`, which
/// names the button for the keyboard and screen readers; it shows an arrow.
#[allow(clippy::too_many_arguments)]
pub fn empty(cv: &mut Canvas, text: &mut Text, e: &EmptyBox, icon: IconFn, msg: &str, action: Option<&str>, hover: bool) {
    let th = theme::current();
    let tint = tint();
    let p = e.plate;
    fill_rrect(cv, p.0, p.1, p.2, p.3, p.2 * 0.28, fade(tint, 0.2));
    icon(cv, p.0 + p.2 / 2.0, p.1 + p.3 / 2.0, (p.2 * 0.52).round(), tint);
    let lh = theme::line(EMPTY_TEXT + 5.0);
    let n = count_lines(text, msg, e.text.2, EMPTY_TEXT, Weight::Medium, (e.text.3 / lh).floor().max(1.0) as usize);
    let top = if e.beside { e.text.1 + (e.text.3 - n as f32 * lh) / 2.0 } else { e.text.1 + e.text.3 - n as f32 * lh };
    lines(cv, text, msg, e.text.0, top + lh / 2.0 + EMPTY_TEXT * 0.36, e.text.2, EMPTY_TEXT, lh, Weight::Medium, th.color("palette.text"), n);
    if let (Some(b), Some(label)) = (e.button, action) {
        access::add(cv, b, || Info::button(label));
        let _quiet = access::quiet(cv);
        disc(cv, b.0 + b.2 / 2.0, b.1 + b.3 / 2.0, b.2, "ui/chevron-right", Tone::Accent, hover);
    }
}

/// What a [`row`] shows at its left.
#[derive(Clone, Copy)]
pub enum Art<'a> {
    /// A picture made at the device size, already round at its corners (`None`: not
    /// here yet, or there is none), and the icon that stands in for it.
    Picture(Option<&'a Pixmap>, IconFn),
    /// An icon on a soft square; the color tints the square (a calendar's color,
    /// say), else it is the neutral one.
    Icon(IconFn, Option<Color>),
    /// A colored dot (8 px), with no square.
    Dot(Color),
}

/// The colors of a card painted by the host: the theme's, with the widgets' own as
/// the accent.
pub fn tones() -> Tones {
    let c = tint();
    Tones { accent: c, on_accent: on(c), ..Tones::plain() }
}

/// A list row (LiteAura `widgetRow`): art, a title and an optional subtitle, cut to
/// fit. `trailing_w` keeps room at the right for something the caller draws
/// there. `hover` (0..=1) highlights a row that opens something.
#[allow(clippy::too_many_arguments)]
pub fn row(cv: &mut Canvas, text: &mut Text, r: R, art: Option<Art<'_>>, title: &str, sub: &str, trailing_w: f32, hover: f32) {
    row_on(cv, text, r, art, title, sub, trailing_w, hover, &tones());
}

/// A [`row`] in the colors `t`, for one that lies on a picture's ground.
#[allow(clippy::too_many_arguments)]
pub fn row_on(cv: &mut Canvas, text: &mut Text, r: R, art: Option<Art<'_>>, title: &str, sub: &str, trailing_w: f32, hover: f32, t: &Tones) {
    if !cv.visible(r.0 - 6.0, r.1 - 3.0, r.2 + 12.0, r.3 + 6.0) {
        return;
    }
    if hover > 0.0 {
        fill_rrect(cv, r.0 - 6.0, r.1 - 3.0, r.2 + 12.0, r.3 + 6.0, 12.0, fade(t.text, 0.07 * hover));
    }
    let cy = r.1 + r.3 / 2.0;
    let mut x = r.0;
    let plate = |cv: &mut Canvas, x: f32, side: f32, icon: IconFn, c: Color| {
        fill_rrect(cv, x, cy - side / 2.0, side, side, ART_RADIUS.min(side * 0.3), fade(c, 0.2));
        icon(cv, x + side / 2.0, cy, (side * 0.48).round(), c);
    };
    let side = ART.min(r.3);
    match art {
        Some(Art::Icon(icon, c)) => {
            plate(cv, x, side, icon, c.unwrap_or(t.accent));
            x += side + 10.0;
        }
        Some(Art::Picture(pm, icon)) => {
            match pm {
                Some(pm) if (pm.width() as f32 - side * cv.scale()).abs() <= 1.0 => cv.draw_device_pixmap(x, cy - side / 2.0, pm.as_ref(), &PixmapPaint::default()),
                Some(pm) => {
                    let b = (x, cy - side / 2.0, side, side);
                    crate::imageview::paint_scaled(cv, pm.as_ref(), b, b, crate::imageview::Quality::Best);
                }
                None => plate(cv, x, side, icon, t.accent),
            }
            x += side + 10.0;
        }
        Some(Art::Dot(c)) => {
            fill_circle(cv, x + 4.0, cy, 4.0, c);
            x += 8.0 + 10.0;
        }
        None => {}
    }
    let room = (r.0 + r.2 - trailing_w - x).max(0.0);
    if sub.is_empty() {
        text.draw_fit(cv, title, x, (cy + TITLE * 0.36).round(), TITLE, Weight::Medium, t.text, room);
    } else {
        // Two lines of 17 + 15 px, centered together.
        let top = cy - 16.0;
        text.draw_fit(cv, title, x, (top + 13.0).round(), TITLE, Weight::Medium, t.text, room);
        text.draw_fit(cv, sub, x, (top + 30.0).round(), SUB, Weight::Regular, t.muted, room);
    }
}

/// A small round button over a picture, `d` across and centered on (`cx`, `cy`): the
/// catalog icon `name` on a disc of the picture's own ground.
#[allow(clippy::too_many_arguments)]
pub fn badge(cv: &mut Canvas, cx: f32, cy: f32, d: f32, name: &str, t: &Tones, hover: bool) {
    fill_circle(cv, cx, cy, d / 2.0 * if hover { 1.06 } else { 1.0 }, t.ground);
    crate::icon::draw(cv, name, cx, cy, (d * 0.5).round(), t.text);
}

/// Up to `lines` lines of `s`, `lh` apart, the first baseline at `y`; what does not
/// fit ends in an ellipsis. Returns how many were drawn.
#[allow(clippy::too_many_arguments)]
pub fn lines(cv: &mut Canvas, text: &mut Text, s: &str, x: f32, y: f32, w: f32, size: f32, lh: f32, weight: Weight, color: Color, lines: usize) -> usize {
    let mut spans = Vec::new();
    text.wrap(s, size, weight, w, &mut spans);
    let n = spans.len().min(lines);
    for (i, &(a, b)) in spans.iter().take(n).enumerate() {
        let end = if i + 1 == n { s.len() } else { b };
        text.draw_fit(cv, s[a..end].trim_end(), x, (y + i as f32 * lh).round(), size, weight, color, w + 1.0);
    }
    n
}

/// How many lines [`lines`] would draw.
pub fn count_lines(text: &Text, s: &str, w: f32, size: f32, weight: Weight, lines: usize) -> usize {
    let mut spans = Vec::new();
    text.wrap(s, size, weight, w, &mut spans);
    spans.len().min(lines)
}

/// Text size of a [`stat`]'s number for a card `card_h` tall (LiteAura
/// `clamp(26px, 22cqh, 52px)`, larger here: it is what the card is about).
pub fn stat_size(card_h: f32) -> f32 {
    (card_h * 0.29).clamp(30.0, 64.0)
}

/// A big number with a line under it (LiteAura `widgetStat`): unread mail,
/// updates. `size` from [`stat_size`]; (x, top) is its top left. Returns the
/// height it took.
#[allow(clippy::too_many_arguments)]
pub fn stat(cv: &mut Canvas, text: &mut Text, x: f32, top: f32, w: f32, size: f32, value: &str, label: &str, icon: Option<IconFn>) -> f32 {
    let th = theme::current();
    let base = (top + size * 0.82).round();
    text.draw_fit(cv, value, x, base, size, Weight::Medium, tint(), w);
    let ly = top + size + 2.0;
    let muted = th.color("palette.muted");
    let mut lx = x;
    if let Some(icon) = icon {
        icon(cv, lx + 6.5, ly + 8.0, 13.0, muted);
        lx += 18.0;
    }
    text.draw_fit(cv, label, lx, (ly + 12.0).round(), SUB, Weight::Regular, muted, (x + w - lx).max(0.0));
    size + 2.0 + 16.0
}

/// The initials of a name: the first letters of its first and last words,
/// upper-cased; `?` for an empty one (LiteAura's tile fallback).
pub fn initials(name: &str) -> String {
    let mut words = name.split_whitespace();
    let first = words.next().and_then(|w| w.chars().next());
    let last = words.last().and_then(|w| w.chars().next());
    let out: String = first.into_iter().chain(last).flat_map(char::to_uppercase).collect();
    if out.is_empty() {
        "?".into()
    } else {
        out
    }
}

/// Places `n` tiles in `area` (LiteAura `widgetTiles`): `columns` per line, or as
/// many 52 px columns as fit when 0; only whole lines that fit are kept. Each
/// rectangle is a tile: the face on top, its line under it.
pub fn tiles_layout(area: R, n: usize, columns: usize, with_text: bool, out: &mut Vec<R>) {
    out.clear();
    let (gap_x, gap_y) = (8.0, 10.0);
    let cols = if columns > 0 { columns } else { (((area.2 + gap_x) / (52.0 + gap_x)).floor() as usize).max(1) };
    let cw = (area.2 - gap_x * (cols - 1) as f32) / cols as f32;
    let th = TILE + if with_text { 5.0 + 15.0 } else { 0.0 };
    let lines = (((area.3 + gap_y) / (th + gap_y)).floor() as usize).max(1);
    for i in 0..n.min(cols * lines) {
        let (c, l) = (i % cols, i / cols);
        out.push((area.0 + c as f32 * (cw + gap_x), area.1 + l as f32 * (th + gap_y), cw, th));
    }
}

/// One tile laid out by [`tiles_layout`]: a round face with an icon or `face`
/// (initials), and `label` under it when given.
#[allow(clippy::too_many_arguments)]
pub fn tile(cv: &mut Canvas, text: &mut Text, r: R, icon: Option<IconFn>, face: &str, label: &str, hover: bool) {
    let th = theme::current();
    let cx = r.0 + r.2 / 2.0;
    let rad = TILE / 2.0 * if hover { 1.06 } else { 1.0 };
    let cy = r.1 + TILE / 2.0;
    fill_circle(cv, cx, cy, rad, fade(tint(), 0.24));
    let fg = th.color("palette.text");
    match icon {
        Some(icon) => icon(cv, cx, cy, 18.0, fg),
        None => {
            text.draw_center(cv, face, cx, (cy + 15.0 * 0.36).round(), 15.0, Weight::Medium, fg);
        }
    }
    if !label.is_empty() {
        let w = text.width(label, 11.5, Weight::Regular).min(r.2);
        text.draw_fit(cv, label, (cx - w / 2.0).round(), (r.1 + TILE + 5.0 + 11.0).round(), 11.5, Weight::Regular, th.color("palette.muted"), r.2);
    }
}

/// Color of a round [`action`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Accent,
    Danger,
    Neutral,
}

impl Tone {
    /// The disc's color and its icon's.
    fn colors(self, th: &Theme) -> (Color, Color) {
        match self {
            Tone::Accent => (tint(), on(tint())),
            Tone::Danger => (th.color("palette.danger"), on(th.color("palette.danger"))),
            Tone::Neutral => (th.color("palette.text"), th.color("palette.background")),
        }
    }
}

/// A round action of diameter `d` centered on (cx, cy) with a catalog icon and
/// no glow: play over a cover, record in a small card. [`action`] is the big one.
#[allow(clippy::too_many_arguments)]
pub fn disc(cv: &mut Canvas, cx: f32, cy: f32, d: f32, name: &str, tone: Tone, hover: bool) {
    let (bg, fg) = tone.colors(&theme::current());
    fill_circle(cv, cx, cy, d / 2.0 * if hover { 1.05 } else { 1.0 }, bg);
    crate::icon::draw(cv, name, cx, cy, (d * 0.42).round().max(11.0), fg);
}

/// A round button in the colors given, for one on a picture's ground: [`disc`] with
/// an icon of the caller's.
#[allow(clippy::too_many_arguments)]
pub fn round(cv: &mut Canvas, cx: f32, cy: f32, d: f32, icon: IconFn, bg: Color, fg: Color, hover: bool) {
    fill_circle(cv, cx, cy, d / 2.0 * if hover { 1.05 } else { 1.0 }, bg);
    icon(cv, cx, cy, (d * 0.44).round().max(11.0), fg);
}

/// One big round action centered on (cx, cy), icon only (LiteAura
/// `widgetAction`): record, capture, play.
pub fn action(cv: &mut Canvas, cx: f32, cy: f32, icon: IconFn, tone: Tone, hover: bool) {
    let th = theme::current();
    let (bg, fg) = tone.colors(&th);
    let r = ACTION / 2.0 * if hover { 1.05 } else { 1.0 };
    if tone != Tone::Neutral && th.flag("style.shadows") {
        fill_circle(cv, cx, cy + 4.0, r + 2.0, fade(bg, 0.18));
    }
    fill_circle(cv, cx, cy, r, bg);
    icon(cv, cx, cy, 22.0, fg);
}

/// A thin progress bar (LiteAura `widgetMeter`), 4 px tall at the top of `r`;
/// `value` 0..=1.
pub fn meter(cv: &mut Canvas, r: R, value: f32) {
    let th = theme::current();
    let h = 4.0;
    fill_rrect(cv, r.0, r.1, r.2, h, 2.0, th.color("control.slider_track"));
    let v = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
    if v > 0.0 {
        fill_rrect(cv, r.0, r.1, (r.2 * v).max(h), h, 2.0, tint());
    }
}

/// How many rows of `heights`, `gap` apart, fit in `room` (LiteAura `fitRows`):
/// always at least one when there is any.
pub fn fit_rows(heights: impl IntoIterator<Item = f32>, gap: f32, room: f32) -> usize {
    let mut used = 0.0;
    let mut n = 0;
    for h in heights {
        let next = if n == 0 { h } else { used + gap + h };
        if n > 0 && next > room + 0.5 {
            break;
        }
        used = next;
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_like_liteaura() {
        assert_eq!(initials("Ada Lovelace"), "AL");
        assert_eq!(initials("  grace  brewster  hopper "), "GH");
        assert_eq!(initials("émile"), "É");
        assert_eq!(initials("   "), "?");
    }

    #[test]
    fn fit_rows_keeps_one() {
        assert_eq!(fit_rows([38.0, 38.0, 38.0], 6.0, 100.0), 2);
        assert_eq!(fit_rows([38.0, 38.0], 6.0, 82.0), 2);
        assert_eq!(fit_rows([80.0, 38.0], 6.0, 20.0), 1);
        assert_eq!(fit_rows(std::iter::empty(), 6.0, 20.0), 0);
    }

    #[test]
    fn tiles_fill_whole_lines() {
        let mut out = Vec::new();
        tiles_layout((0.0, 0.0, 200.0, 140.0), 10, 0, true, &mut out);
        // 200 px: three 52 px columns; 64 px tiles, 10 px apart: two lines.
        assert_eq!(out.len(), 6);
        assert_eq!(out[3].1, 74.0);
        tiles_layout((0.0, 0.0, 200.0, 10.0), 2, 4, false, &mut out);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn stat_size_is_clamped() {
        assert_eq!(stat_size(50.0), 30.0);
        assert_eq!(stat_size(1000.0), 64.0);
        assert!((stat_size(150.0) - 43.5).abs() < 1e-4);
    }

    #[test]
    fn an_empty_state_uses_its_area() {
        let t = Text::new();
        for (w, h) in [(166.0, 38.0), (166.0, 64.0), (166.0, 144.0), (378.0, 144.0), (378.0, 356.0)] {
            let e = empty_layout(&t, (10.0, 20.0, w, h), Some("Open"));
            let b = e.button.unwrap();
            for r in [e.plate, e.text, b] {
                assert!(r.0 >= 10.0 && r.1 >= 20.0 && r.0 + r.2 <= 10.5 + w && r.1 + r.3 <= 20.5 + h, "{r:?} in {w}x{h}");
            }
            // The message never runs under the button nor over the plate.
            assert!(e.text.0 + e.text.2 <= b.0 && e.text.2 > 60.0, "{w}x{h}");
            assert!(e.text.0 >= e.plate.0 + e.plate.2 || e.text.1 >= e.plate.1 + e.plate.3);
            assert!(empty_layout(&t, (10.0, 20.0, w, h), None).button.is_none());
        }
    }

    #[test]
    fn every_color_can_be_read_on_its_own_ground() {
        let th = theme::current();
        let panel = th.color("palette.panel");
        let own = (0..24).map(|i| from_hsv(i as f32 * 15.0, 0.9, if i % 2 == 0 { 1.0 } else { 0.4 }, 1.0).into());
        for hue in Hue::ALL.into_iter().chain(own).chain([Hue::Of(0, 0, 0), Hue::Of(255, 255, 255)]) {
            let c = hue.color(&th);
            for t in [0.0, 0.3, FOOT] {
                let g = mix(ground_in(c, &th), panel, t);
                assert!(contrast(c, g) >= 4.4, "{hue:?} at {t}: {}", contrast(c, g));
                assert!(contrast(th.color("palette.muted"), g) >= 4.5 && contrast(th.color("palette.text"), g) >= 7.0, "{hue:?} at {t}");
            }
            assert!(contrast(on(c), c) >= 4.5, "{hue:?}");
        }
    }

    #[test]
    fn grounds_stay_inside_the_corners() {
        // The apps register it with lite-core's keys.
        static KEYS: [theme::Entry; 1] = [theme::Entry::color("widget.background", "@panel/90%")];
        theme::register(&KEYS);
        let mut pm = Pixmap::new(60, 40).unwrap();
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, 60, 40);
        settle(&mut cv, (0.0, 0.0, 60.0, 40.0), 16.0);
        hill(&mut cv, (0.0, 0.0, 60.0, 40.0), 16.0, &[1.0, 0.0, 1.0], 40.0, Color::WHITE);
        let a = |x: u32, y: u32| pm.pixel(x, y).unwrap().alpha();
        assert!([(0, 0), (59, 0), (0, 39), (59, 39)].iter().all(|&(x, y)| a(x, y) == 0));
        assert!(a(30, 1) < a(30, 38) && a(1, 20) == 255);
    }
}
