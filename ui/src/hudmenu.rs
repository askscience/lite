//! The menus of the top bar (sound, network, battery, clock, weather, notifications):
//! a popup in the page's tone going over to the page, one large light figure with its
//! line under it and round buttons or a switch beside it, small headings, sliders in the
//! accent and rows, the chosen one filled. [`crate::parts`] has the pieces of a page;
//! these are the ones of a popup.
//!
//! A menu says what it holds as a list of [`Part`]s and a [`Sheet`] does the rest: the
//! layout, the clicks, the painting, scrolling when there is no room for all of it, and
//! what to paint again when a part changed. Its first [`Part::Figure`] stays in place.
//!
//! ```ignore
//! // when something changed
//! let areas = self.sheet.show(&text, parts, WIDTH, max_h);      // what to paint again
//! self.sheet.place(hudmenu::place(anchor, self.sheet.size(), screen_w, 6.0, false, EDGE));
//! // painting
//! self.sheet.paint(cv, &mut text, |id| fx.get(id), spin, |cv, text, id, r| { /* Part::Own */ });
//! // a press
//! match self.sheet.hit(x, y) { Some(MUTE) => .., Some(VOLUME) => set(self.sheet.along(VOLUME, x)), .. }
//! ```
//!
//! Popups with a layout of their own (the clipboard, the browser's lists) use the single
//! pieces: [`popup`], [`label`], [`row`], [`icon_button`], [`note`].

use crate::access::{self, Info, Role};
use crate::button::{IconButton, ROUND};
use crate::canvas::{clipped, fill_rrect, tone_body};
use crate::color::fade;
use crate::feedback;
use crate::geom::{inflate, inside, union};
use crate::scroll::Scroll;
use crate::text::{baseline, Metrics, Spaced, FIGURE_SPACING};
use crate::theme;
use crate::tiny_skia::Color;
use crate::{icon, widgets, Canvas, Text, Weight, R};

/// Width of a popup, and what it keeps from the sides of the screen.
pub const WIDTH: f32 = 348.0;
pub const EDGE: f32 = 12.0;
/// From a popup's side to its rows, and from a row's side to what is in it.
pub const PAD: f32 = 8.0;
pub const INSET: f32 = 12.0;
/// Over the first part and under the last.
pub const TOP: f32 = 20.0;
pub const RADIUS: f32 = 22.0;
/// Heights: a figure with its line, a heading in a list, a row of one line and of two, a
/// slider, a note.
pub const FIGURE_H: f32 = 87.3;
pub const LABEL_H: f32 = 28.0;
pub const ROW_H: f32 = 36.3;
pub const ROW_SUB_H: f32 = 56.6;
pub const SLIDER_H: f32 = 34.0;
pub const NOTE_H: f32 = 30.0;
/// The room of a row's picture.
pub const PICTURE: (f32, f32) = (56.0, 38.0);
/// A quiet icon button in a row or beside a heading.
pub const BUTTON: f32 = 28.0;

/// The tone reaches this far down a popup.
const TONE: f32 = 230.0;
const LINE: f32 = 20.3;
const SMALL_LINE: f32 = 18.1;
const BIG: f32 = 60.0;
/// A name too long for its room is drawn smaller, down to this.
const BIG_LEAST: f32 = 30.0;
const UNIT: f32 = 26.0;
const TEXT: f32 = 14.0;
const SMALL: f32 = 12.5;
const ICON: f32 = 20.0;
const ICON_GAP: f32 = 14.0;
const CHECK: f32 = 16.0;
/// The name over a slider.
const CAPTION_H: f32 = 18.0;
/// The space over a heading and under it.
const HEAD_OVER: f32 = 16.0;
const HEAD_UNDER: f32 = 6.0;
const LINK_OVER: f32 = 12.0;
/// Lines a figure's line may take (what went wrong is told whole).
const SUB_LINES: usize = 4;
/// How far a popup's shadow reaches and falls, and how dark it is at the edge.
const SHADE: (f32, f32, f32) = (50.0, 18.0, 0.21);
/// The same in plain greys: a big soft shadow is what a popup costs most.
const SHADE_GREY: (f32, f32, f32) = (10.0, 2.0, 0.175);
/// The most room a popup's shadow takes on any side.
pub const ROOM: u32 = (SHADE.0 + SHADE.1) as u32;

fn shade() -> (f32, f32, f32) {
    if crate::tint::grey() { SHADE_GREY } else { SHADE }
}

fn col(key: &str) -> Color {
    theme::current().color(key)
}

fn text_color() -> Color {
    col("palette.text")
}

fn muted() -> Color {
    col("palette.muted")
}

/// All a popup at `r` covers, with its shadow.
pub fn covers(r: R) -> R {
    let (reach, fall, _) = shade();
    (r.0 - reach, r.1 - reach, r.2 + 2.0 * reach, r.3 + 2.0 * reach + fall)
}

/// The ground of a popup at `r`: `from` at the top going over to `to`, on a wide soft
/// shadow. Opaque, unless the blur is in use ([`crate::glass::menus`]).
pub fn ground(cv: &mut Canvas, r: R, radius: f32, from: Color, to: Color) {
    let c = covers(r);
    if !cv.visible(c.0, c.1, c.2, c.3) {
        return;
    }
    access::card(cv, r);
    crate::glass::frost_under(cv, r, radius);
    shadow(cv, r, radius);
    body(cv, r, radius, from, to);
}

/// The soft shadow of a popup under a card at `r`, for a card painted some other way. It
/// falls within [`covers`].
pub fn shadow(cv: &mut Canvas, r: R, radius: f32) {
    shadow_of(cv, &[r], radius);
}

/// One shadow under `cards` that stand one below the other, as wide as each other: painted
/// before them, it is as deep between them as at their sides.
pub fn shadow_of(cv: &mut Canvas, cards: &[R], radius: f32) {
    let th = theme::current();
    let (Some(a), Some(z)) = (cards.first(), cards.last()) else { return };
    if !th.flag("style.shadows") {
        return;
    }
    let (reach, fall, dark) = shade();
    let c = fade(th.color("palette.shade"), (dark * th.num("style.shadow_strength")).min(1.0));
    widgets::popup_shadow(cv, (a.0, a.1, a.2, z.1 + z.3 - a.1), radius, reach, fall, c);
    for two in cards.windows(2) {
        let top = two[0].1 + two[0].3 - radius;
        crate::canvas::fill_rect(cv, a.0, top, a.2, two[1].1 + radius - top, c);
    }
}

fn body(cv: &mut Canvas, r: R, radius: f32, from: Color, to: Color) {
    if crate::glass::menus() {
        return crate::glass::fill(cv, crate::glass::Kind::Menu, r, radius, from);
    }
    tone_body(cv, r, radius, TONE, from, to);
}

/// The popup card at `r`, in the page's tone going over to `body`.
pub fn popup(cv: &mut Canvas, r: R, body: Color) {
    let th = theme::current();
    ground(cv, r, th.round(RADIUS), th.color("palette.tone"), body);
}

/// The corners of a [`card`].
pub fn card_radius() -> f32 {
    theme::current().round(18.0)
}

/// A small card over the desktop (a notification): the ground of a popup without its
/// shadow, which goes first under all the cards that stand together ([`shadow_of`]).
pub fn card(cv: &mut Canvas, r: R, to: Color) {
    access::card(cv, r);
    body(cv, r, card_radius(), theme::current().color("palette.tone"), to);
}

// ---------- single pieces ----------

/// A small heading over a list, [`LABEL_H`] high, with an optional count after it.
/// Returns the x where a trailing action button may end.
pub fn label(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, label: &str, value: Option<&str>) -> f32 {
    let base = baseline(y + 4.0, 20.0, SMALL);
    let end = text.draw_fit(cv, label, x + INSET, base, SMALL, Weight::Bold, muted(), w - 60.0);
    if let Some(v) = value {
        text.draw(cv, v, end + 8.0, base, SMALL, Weight::Regular, muted());
    }
    x + w - 4.0
}

/// A quiet icon button (scan, disconnect, forget) centered in `r`, with its hover.
pub fn icon_button(cv: &mut Canvas, r: R, name: &str, hover: f32, disabled: bool) {
    IconButton::new(name).size(17.0).color(muted()).disabled(disabled).paint(cv, r, hover);
}

/// The button at the end of a label that starts at `y`, ending at `right`.
pub fn label_button(right: f32, y: f32) -> R {
    (right - BUTTON, y + (LABEL_H - BUTTON) / 2.0, BUTTON, BUTTON)
}

/// A row.
#[derive(Default)]
pub struct Row<'a> {
    pub icon: &'a str,
    /// A small picture instead of the icon, drawn as it is ([`PICTURE`] at most).
    pub picture: Option<&'a crate::tiny_skia::Pixmap>,
    pub title: &'a str,
    pub sub: Option<&'a str>,
    /// A small value at the end (a temperature, a battery).
    pub value: Option<&'a str>,
    /// A lock before the value (a secured network).
    pub lock: bool,
    /// The chosen one: filled, its title in the accent, a check at the end.
    pub selected: bool,
    /// Clickable: the hover shows.
    pub action: bool,
    pub hover: f32,
    pub disabled: bool,
    /// A spinner at the end (an action in flight), at this angle.
    pub busy: Option<f32>,
    /// Icon buttons at the very end, right to left.
    pub buttons: &'a [&'a str],
    /// Their hover (by index).
    pub button_hover: &'a [f32],
    /// The buttons come as far as this (0 to 1) in the place of the value, the lock and
    /// the check; `None`: they are there beside them.
    pub reveal: Option<f32>,
}

/// The height of a row with or without a sub line.
pub fn row_height(sub: bool) -> f32 {
    theme::line(if sub { ROW_SUB_H } else { ROW_H })
}

/// Where button `i` of row `r` is.
fn row_button(r: R, i: usize) -> R {
    (r.0 + r.2 - 10.0 - BUTTON + 6.0 - i as f32 * (BUTTON + 4.0), r.1 + (r.3 - BUTTON) / 2.0, BUTTON, BUTTON)
}

/// On whole pixels, where rows of a list meet.
fn snap(r: R) -> R {
    let (y0, y1) = (r.1.round(), (r.1 + r.3).round());
    (r.0, y0, r.2, y1 - y0)
}

/// Paints a row in `r`; returns its buttons' rectangles, in `buttons` order.
pub fn row(cv: &mut Canvas, text: &mut Text, r: R, row: &Row) -> Vec<R> {
    let rects: Vec<R> = (0..row.buttons.len()).map(|i| row_button(r, i)).collect();
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return rects;
    }
    let th = theme::current();
    let g = snap(r);
    let radius = th.num("style.control_radius");
    if row.action && !row.disabled {
        access::add(cv, r, || Info::new(Role::Row, row.title).on(row.selected));
        if row.hover > 0.004 && !row.selected {
            fill_rrect(cv, g.0, g.1, g.2, g.3, radius, fade(th.color("palette.soft"), row.hover.min(1.0)));
        }
    }
    if row.selected {
        fill_rrect(cv, g.0, g.1, g.2, g.3, radius, th.color("palette.soft2"));
    }
    let cy = r.1 + r.3 / 2.0;
    let dim = |c: Color| if row.disabled { fade(c, 0.5) } else { c };
    let mut x = r.0 + INSET;
    if let Some(p) = row.picture {
        let s = cv.scale();
        let (w, h) = (p.width() as f32 / s, p.height() as f32 / s);
        cv.draw_device_pixmap((x + (PICTURE.0 - w) / 2.0 - 4.0).round(), (cy - h / 2.0).round(), p.as_ref(), &Default::default());
        x += PICTURE.0 + 6.0;
    } else if !row.icon.is_empty() {
        icon::draw(cv, row.icon, x + ICON / 2.0, cy, ICON, dim(text_color()));
        x += ICON + ICON_GAP;
    }
    // What is at the end, right to left.
    let mut end = r.0 + r.2 - INSET;
    let shown = if row.buttons.is_empty() { 0.0 } else { row.reveal.unwrap_or(1.0) };
    if shown <= 0.01 {
        // Out of sight, and still a stop of the keyboard.
        for (b, br) in row.buttons.iter().zip(&rects) {
            access::add(cv, *br, || Info::button("").icon(b).disabled(row.disabled));
        }
    } else {
        for (i, (b, br)) in row.buttons.iter().zip(&rects).enumerate() {
            IconButton::new(b).size(17.0).color(fade(muted(), shown)).disabled(row.disabled).paint(cv, *br, row.button_hover.get(i).copied().unwrap_or(0.0));
        }
        end = rects.last().map_or(end, |b| b.0 - 4.0);
    }
    let left = if row.reveal.is_some() { 1.0 - shown } else { 1.0 };
    if left > 0.01 {
        let mut e = if row.reveal.is_some() { r.0 + r.2 - INSET } else { end };
        if row.selected {
            icon::draw(cv, "ui/check", e - CHECK / 2.0, cy, CHECK, fade(text_color(), left));
            e -= CHECK + 8.0;
        }
        if row.lock {
            icon::draw(cv, "ui/lock", e - CHECK / 2.0, cy, CHECK, fade(muted(), left));
            e -= CHECK + 8.0;
        }
        if let Some(a) = row.busy {
            feedback::spinner(cv, e - 7.0, cy, 14.0, a, muted());
            e -= 14.0 + 8.0;
        }
        if let Some(v) = row.value {
            let vw = text.width(v, SMALL, Weight::Regular);
            text.draw(cv, v, (e - vw).round(), baseline(r.1, r.3, SMALL), SMALL, Weight::Regular, fade(muted(), left));
            e -= vw + 8.0;
        }
        end = end.min(e);
    }
    let max = (end - x - 4.0).max(10.0);
    let ink = dim(if row.selected { th.accent_ink() } else { text_color() });
    match row.sub {
        Some(sub) => {
            let line = theme::line(LINE).min(r.3 / 2.0);
            let y = cy - line;
            text.draw_fit(cv, row.title, x, baseline(y, line, TEXT), TEXT, Weight::Medium, ink, max);
            text.draw_fit(cv, sub, x, baseline(y + line, line, TEXT), SMALL, Weight::Regular, dim(muted()), max);
        }
        None => {
            text.draw_fit(cv, row.title, x, baseline(r.1, r.3, TEXT), TEXT, Weight::Medium, ink, max);
        }
    }
    rects
}

/// A quiet line of text ([`NOTE_H`] high).
pub fn note(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, s: &str) {
    text.draw_fit(cv, s, x + INSET, baseline(y, NOTE_H, TEXT), TEXT, Weight::Regular, muted(), w - 2.0 * INSET);
}

// ---------- a menu from its parts ----------

/// A round button beside a figure.
#[derive(Clone, Debug, PartialEq)]
pub struct Round {
    pub id: u32,
    pub icon: &'static str,
    /// What it is called.
    pub name: String,
    pub on: bool,
    pub disabled: bool,
}

/// The switch beside a figure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Switch {
    pub id: u32,
    pub on: bool,
    pub disabled: bool,
}

/// The state of a menu as one large figure or name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Figure {
    pub value: String,
    /// Smaller, after it: a percent sign, a degree, the seconds.
    pub unit: String,
    /// Nothing in use: the value is muted.
    pub off: bool,
    /// Low: the value in the warning color.
    pub warn: bool,
    /// The line under it, broken when it is long.
    pub sub: String,
    pub buttons: Vec<Round>,
    pub switch: Option<Switch>,
}

/// A slider with its icon and its value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Slide {
    pub id: u32,
    pub icon: &'static str,
    /// What it sets, for who cannot see it.
    pub name: String,
    /// A name over the track, where the icon does not say whose it is.
    pub caption: String,
    /// The icon is a button (mute).
    pub lead: Option<u32>,
    /// 0 to 1.
    pub value: f32,
    pub readout: String,
    /// It has no effect now (muted).
    pub quiet: bool,
    /// Past the normal range: the readout in the warning color.
    pub over: bool,
    pub disabled: bool,
}

/// A row, as [`Row`] says; `id` is also its hover when nothing happens on a press.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub id: u32,
    pub icon: &'static str,
    pub title: String,
    pub sub: String,
    pub value: String,
    pub lock: bool,
    pub selected: bool,
    pub action: bool,
    pub busy: bool,
    /// Buttons that come in the place of what is at the end while the pointer is on the
    /// row, right to left.
    pub buttons: Vec<(&'static str, u32)>,
}

/// A button beside a heading; one that is busy turns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Small {
    pub id: u32,
    pub icon: &'static str,
    pub busy: bool,
    pub disabled: bool,
}

/// What a menu is made of, from the top.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Figure(Figure),
    Heading(String, Vec<Small>),
    Slide(Slide),
    Row(Line),
    Note(String),
    /// Words that open something, in the accent.
    Link(u32, String),
    /// Something the app paints itself, this high, over the width between the insets; the
    /// number tells which, and changes when it is to be painted again.
    Own { id: u32, h: f32, state: u64, zones: Vec<(R, u32)> },
}

impl Part {
    fn height(&self, text: &impl Metrics, w: f32) -> f32 {
        let line = theme::line(LINE);
        match self {
            Part::Figure(f) => BIG + 7.0 + line * wrapped(text, &f.sub, w).len().clamp(1, SUB_LINES) as f32,
            Part::Heading(..) => HEAD_OVER + theme::line(SMALL_LINE) + HEAD_UNDER,
            Part::Slide(s) => theme::line(SLIDER_H) + if s.caption.is_empty() { 0.0 } else { CAPTION_H },
            Part::Row(l) => row_height(!l.sub.is_empty()),
            Part::Note(s) => line * wrapped(text, s, w).len().max(1) as f32 + 8.0,
            Part::Link(..) => LINK_OVER + line,
            Part::Own { h, .. } => *h,
        }
    }

    fn turns(&self) -> bool {
        match self {
            Part::Heading(_, b) => b.iter().any(|b| b.busy),
            Part::Row(l) => l.busy,
            _ => false,
        }
    }

    /// What can be pressed on it at `r` (from inset to inset), the innermost last.
    fn zones(&self, text: &impl Metrics, r: R, out: &mut Vec<(R, u32)>) {
        match self {
            Part::Figure(f) => {
                let mut end = figure_end(r, f);
                for b in f.buttons.iter().rev() {
                    let br = (end - ROUND, r.1 + (BIG - ROUND) / 2.0, ROUND, ROUND);
                    if !b.disabled {
                        out.push((br, b.id));
                    }
                    end = br.0 - 8.0;
                }
                if let Some(s) = f.switch.filter(|s| !s.disabled) {
                    out.push((inflate(switch_rect(r), 4.0), s.id));
                }
            }
            Part::Heading(_, list) => {
                for (i, b) in list.iter().enumerate().filter(|(_, b)| !b.busy && !b.disabled) {
                    out.push((heading_button(r, i), b.id));
                }
            }
            Part::Slide(s) => {
                let r = under_caption(r, s);
                if let Some(id) = s.lead {
                    out.push((lead_rect(r), id));
                }
                if !s.disabled {
                    let (x0, x1) = track(r);
                    out.push(((x0 - 10.0, r.1, x1 - x0 + 20.0, r.3), s.id));
                }
            }
            Part::Row(l) => {
                let rr = row_rect(r);
                out.push((rr, l.id));
                out.extend(l.buttons.iter().enumerate().map(|(i, b)| (row_button(rr, i), b.1)));
            }
            Part::Link(id, s) => {
                let w = text.width(s, TEXT, Weight::Bold).min(r.2);
                out.push(((r.0 - 8.0, r.1 + LINK_OVER - 6.0, w + 16.0, r.3 - LINK_OVER + 12.0), *id));
            }
            Part::Own { zones, .. } => out.extend(zones.iter().map(|(z, id)| ((z.0 + r.0, z.1 + r.1, z.2, z.3), *id))),
            Part::Note(_) => {}
        }
    }
}

fn wrapped(text: &impl Metrics, s: &str, w: f32) -> Vec<(usize, usize)> {
    let mut cuts = Vec::new();
    crate::text::wrap(text, s, TEXT, Weight::Regular, w, &mut cuts);
    cuts
}

fn row_rect(r: R) -> R {
    (r.0 - INSET, r.1, r.2 + 2.0 * INSET, r.3)
}

/// Where the round buttons of figure `f` end: before its switch.
fn figure_end(r: R, f: &Figure) -> f32 {
    if f.switch.is_some() { switch_rect(r).0 - 8.0 } else { r.0 + r.2 }
}

fn switch_rect(r: R) -> R {
    (r.0 + r.2 - widgets::SWITCH_W, r.1 + (BIG - widgets::SWITCH_H) / 2.0, widgets::SWITCH_W, widgets::SWITCH_H)
}

fn heading_button(r: R, i: usize) -> R {
    let mid = r.1 + HEAD_OVER + (r.3 - HEAD_OVER - HEAD_UNDER) / 2.0;
    (r.0 + r.2 + 6.0 - BUTTON - i as f32 * (BUTTON + 4.0), mid - BUTTON / 2.0, BUTTON, BUTTON)
}

/// The icon of a slider as a button.
fn lead_rect(r: R) -> R {
    (r.0 + ICON / 2.0 - 16.0, r.1 + r.3 / 2.0 - 16.0, 32.0, 32.0)
}

/// The place of the slider itself in `r`.
fn under_caption(r: R, s: &Slide) -> R {
    let h = if s.caption.is_empty() { 0.0 } else { CAPTION_H };
    (r.0, r.1 + h, r.2, r.3 - h)
}

/// The ends of a slider's track.
fn track(r: R) -> (f32, f32) {
    (r.0 + 34.0, r.0 + r.2 - 42.0)
}

/// The size a large value is drawn at in `room`.
fn big_size(text: &impl Metrics, value: &str, unit_w: f32, room: f32) -> f32 {
    let w = Spaced(text, FIGURE_SPACING).width(value, BIG, Weight::Light) + unit_w;
    if w <= room { BIG } else { (BIG * room / w).floor().max(BIG_LEAST) }
}

fn paint_figure(cv: &mut Canvas, text: &mut Text, r: R, f: &Figure, hover: &dyn Fn(u32) -> f32) {
    let th = theme::current();
    let mut end = figure_end(r, f);
    if let Some(s) = f.switch {
        let sr = switch_rect(r);
        widgets::switch(cv, sr.0, sr.1, if s.on { 1.0 } else { 0.0 });
        if s.disabled {
            fill_rrect(cv, sr.0, sr.1, sr.2, sr.3, sr.3 / 2.0, fade(th.color("palette.tone"), 0.5));
        }
    }
    for b in f.buttons.iter().rev() {
        let br = (end - ROUND, r.1 + (BIG - ROUND) / 2.0, ROUND, ROUND);
        access::add(cv, br, || Info::button(&b.name).on(b.on).disabled(b.disabled));
        let _q = access::quiet(cv);
        IconButton::new(b.icon).soft().active(b.on).disabled(b.disabled).paint(cv, br, hover(b.id));
        end = br.0 - 8.0;
    }
    let ink = if f.warn { th.color("control.warn") } else if f.off { muted() } else { text_color() };
    let room = (end - r.0).max(40.0);
    let unit_w = if f.unit.is_empty() { 0.0 } else { text.width(&f.unit, UNIT, Weight::Light) };
    let size = big_size(text, &f.value, unit_w, room);
    let base = baseline(r.1, BIG, size);
    let cut = crate::text::cut_with(&Spaced(&*text, FIGURE_SPACING), &f.value, size, Weight::Light, room - unit_w);
    let at = match cut {
        Some(i) => text.draw_spaced(cv, &format!("{}…", f.value[..i].trim_end()), r.0, base, size, Weight::Light, FIGURE_SPACING, ink),
        None => text.draw_spaced(cv, &f.value, r.0, base, size, Weight::Light, FIGURE_SPACING, ink),
    };
    if !f.unit.is_empty() {
        text.draw(cv, &f.unit, at, base, UNIT, Weight::Light, ink);
    }
    let line = theme::line(LINE);
    let cuts = wrapped(text, &f.sub, r.2);
    for (i, &(a, b)) in cuts.iter().take(SUB_LINES).enumerate() {
        // The last line there is room for ends in an ellipsis when there is more.
        let s = if i + 1 == SUB_LINES { &f.sub[a..] } else { &f.sub[a..b] };
        text.draw_fit(cv, s, r.0, baseline(r.1 + BIG + 7.0 + i as f32 * line, line, TEXT), TEXT, Weight::Regular, muted(), r.2);
    }
}

fn paint_slide(cv: &mut Canvas, text: &mut Text, r: R, s: &Slide, hover: &dyn Fn(u32) -> f32) {
    let th = theme::current();
    if !s.caption.is_empty() {
        text.draw_fit(cv, &s.caption, track(r).0, baseline(r.1 + 4.0, CAPTION_H, SMALL), SMALL, Weight::Regular, muted(), r.2 - 34.0);
    }
    let r = under_caption(r, s);
    let cy = r.1 + r.3 / 2.0;
    if let Some(id) = s.lead {
        let lr = lead_rect(r);
        access::add(cv, lr, || Info::button(&s.name).on(s.quiet));
        if hover(id) > 0.004 {
            fill_rrect(cv, lr.0, lr.1, lr.2, lr.3, lr.3 / 2.0, fade(th.color("palette.soft2"), hover(id)));
        }
    }
    icon::draw(cv, s.icon, r.0 + ICON / 2.0, cy, ICON, if s.quiet { muted() } else { text_color() });
    let (x0, x1) = track(r);
    widgets::slider(cv, x0, x1, cy, s.value.clamp(0.0, 1.0), !s.quiet && !s.disabled);
    let ink = if s.over { th.color("control.warn") } else if s.quiet { muted() } else { text_color() };
    text.draw_right(cv, &s.readout, r.0 + r.2, baseline(r.1, r.3, TEXT), TEXT, Weight::Medium, ink);
}

/// What a [`Sheet`] is told to paint again.
#[derive(Clone, Debug, PartialEq)]
pub enum Fresh {
    /// Nothing changed.
    Same,
    /// These areas of it.
    Areas(Vec<R>),
    /// Its parts moved: all of it, before and after.
    All,
}

/// A menu of the bar: its parts, laid out ([module](self)).
#[derive(Default)]
pub struct Sheet {
    parts: Vec<Part>,
    /// Where each begins under the top of the content, and how high it is.
    at: Vec<(f32, f32)>,
    size: (f32, f32),
    /// Where what scrolls begins (under the figure).
    head: f32,
    rect: R,
    scroll: Scroll,
    zones: Vec<(R, u32)>,
}

impl Sheet {
    /// Forgets what it shows: a menu that opens starts at its top.
    pub fn reset(&mut self) {
        self.parts.clear();
        self.scroll.reset();
    }

    /// Takes the parts of the menu now, over a width of `w` and at most `max` high.
    pub fn show(&mut self, text: &impl Metrics, parts: Vec<Part>, w: f32, max: f32) -> Fresh {
        let inner = w - 2.0 * (PAD + INSET);
        let mut y = TOP;
        let mut at = Vec::with_capacity(parts.len());
        for p in &parts {
            let h = p.height(text, inner);
            at.push((y, h));
            y += h;
        }
        let whole = (y + TOP).round();
        let size = (w, whole.min(max.floor()));
        if at == self.at && size == self.size && self.parts.len() == parts.len() {
            let changed: Vec<usize> = (0..parts.len()).filter(|&i| parts[i] != self.parts[i]).collect();
            self.parts = parts;
            if changed.is_empty() {
                return Fresh::Same;
            }
            self.find_zones(text);
            return Fresh::Areas(changed.into_iter().filter_map(|i| self.area(i)).collect());
        }
        self.head = match parts.first() {
            Some(Part::Figure(_)) => at[0].0 + at[0].1,
            _ => 0.0,
        };
        (self.parts, self.at, self.size) = (parts, at, size);
        self.scroll.layout(whole - self.head, self.size.1 - self.head);
        Fresh::All
    }

    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    pub fn rect(&self) -> R {
        self.rect
    }

    /// Puts it at `r` (from [`place`], of its [`Sheet::size`]).
    pub fn place(&mut self, text: &impl Metrics, r: R) {
        self.rect = r;
        self.find_zones(text);
    }

    /// The part of it that scrolls.
    fn view(&self) -> R {
        let r = self.rect;
        (r.0, r.1 + self.head, r.2, r.3 - self.head)
    }

    fn part_rect(&self, i: usize) -> R {
        let (y, h) = self.at[i];
        let off = if y >= self.head { self.scroll.offset() } else { 0.0 };
        (self.rect.0 + PAD + INSET, self.rect.1 + y - off, self.rect.2 - 2.0 * (PAD + INSET), h)
    }

    /// What part `i` covers, as far as it shows.
    fn area(&self, i: usize) -> Option<R> {
        let r = inflate(row_rect(self.part_rect(i)), 4.0);
        let v = if self.at[i].0 >= self.head { self.view() } else { self.rect };
        crate::geom::overlaps(r, v).then_some(r)
    }

    fn find_zones(&mut self, text: &impl Metrics) {
        self.zones.clear();
        let mut zones = Vec::new();
        for (i, p) in self.parts.iter().enumerate() {
            let from = zones.len();
            p.zones(text, self.part_rect(i), &mut zones);
            if self.scroll.scrolls() && self.at[i].0 >= self.head {
                let v = self.view();
                let (top, bottom) = (v.1, v.1 + v.3);
                for z in &mut zones[from..] {
                    let (a, b) = (z.0 .1.max(top), (z.0 .1 + z.0 .3).min(bottom));
                    (z.0 .1, z.0 .3) = (a, (b - a).max(0.0));
                }
            }
        }
        zones.retain(|z| z.0 .3 > 0.0);
        self.zones = zones;
    }

    /// What can be pressed, the innermost last.
    pub fn zones(&self) -> &[(R, u32)] {
        &self.zones
    }

    /// What is under (`x`, `y`).
    pub fn hit(&self, x: f32, y: f32) -> Option<u32> {
        self.zones.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, id)| *id)
    }

    /// What to paint again when the hover of `id` moved: its zone, or its whole row.
    pub fn zone(&self, id: u32) -> Option<R> {
        for (i, p) in self.parts.iter().enumerate() {
            if matches!(p, Part::Row(l) if l.id == id || l.buttons.iter().any(|b| b.1 == id)) {
                return self.area(i);
            }
        }
        self.zones.iter().filter(|(_, z)| *z == id).map(|(r, _)| inflate(*r, 2.0)).reduce(union)
    }

    /// Where `x` is along the slider `id`, 0 to 1.
    pub fn along(&self, id: u32, x: f32) -> Option<f32> {
        let i = self.parts.iter().position(|p| matches!(p, Part::Slide(s) if s.id == id))?;
        let (x0, x1) = track(self.part_rect(i));
        Some(((x - x0) / (x1 - x0)).clamp(0.0, 1.0))
    }

    /// The wheel moved by `dy`: true when the list goes with it.
    pub fn scroll(&mut self, dy: f32) -> bool {
        self.scroll.by(dy)
    }

    /// Brings the row `id` into view.
    pub fn reveal(&mut self, id: u32) -> bool {
        let Some(i) = self.parts.iter().position(|p| matches!(p, Part::Row(l) if l.id == id)) else { return false };
        let (y, h) = self.at[i];
        y >= self.head && self.scroll.reveal(y - self.head, y - self.head + h + PAD)
    }

    /// Whether the list glides: [`Sheet::moved`] tells what to paint.
    pub fn moving(&self) -> bool {
        self.scroll.running()
    }

    /// The list moved: its zones too. What to paint.
    pub fn moved(&mut self, text: &impl Metrics) -> R {
        self.find_zones(text);
        self.view()
    }

    /// What turns now (a scan, a connection being made).
    pub fn turning(&self) -> Vec<R> {
        (0..self.parts.len()).filter(|&i| self.parts[i].turns()).filter_map(|i| self.area(i)).collect()
    }

    /// Paints it: `hover` of an id from 0 to 1, `spin` the angle of what turns, `own` the
    /// parts that are the app's.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, hover: &dyn Fn(u32) -> f32, spin: f32, mut own: impl FnMut(&mut Canvas, &mut Text, u32, R)) {
        popup(cv, self.rect, col("palette.panel"));
        let scrolls = self.scroll.scrolls();
        let fixed = if scrolls { self.at.iter().take_while(|a| a.0 < self.head).count() } else { self.parts.len() };
        for i in 0..fixed {
            self.paint_part(cv, text, i, hover, spin, &mut own);
        }
        if scrolls {
            let v = self.view();
            // Clear of the rounded corners.
            clipped(cv, (v.0, v.1, v.2, v.3 - 6.0), |cv| {
                for i in fixed..self.parts.len() {
                    self.paint_part(cv, text, i, hover, spin, &mut own);
                }
            });
            self.scroll.paint_bar(cv, (v.0, v.1 + 6.0, v.2 - 1.0, v.3 - 6.0 - RADIUS));
        }
    }

    fn paint_part(&self, cv: &mut Canvas, text: &mut Text, i: usize, hover: &dyn Fn(u32) -> f32, spin: f32, own: &mut impl FnMut(&mut Canvas, &mut Text, u32, R)) {
        let r = self.part_rect(i);
        let a = inflate(row_rect(r), 4.0);
        if !cv.visible(a.0, a.1, a.2, a.3) {
            return;
        }
        match &self.parts[i] {
            Part::Figure(f) => paint_figure(cv, text, r, f, hover),
            Part::Heading(s, buttons) => {
                let h = r.3 - HEAD_OVER - HEAD_UNDER;
                let room = r.2 - buttons.len() as f32 * (BUTTON + 4.0);
                text.draw_fit(cv, s, r.0, baseline(r.1 + HEAD_OVER, h, SMALL), SMALL, Weight::Bold, muted(), room);
                for (i, b) in buttons.iter().enumerate() {
                    let br = heading_button(r, i);
                    if b.busy {
                        feedback::spinner(cv, br.0 + BUTTON / 2.0, br.1 + BUTTON / 2.0, 14.0, spin, muted());
                    } else {
                        icon_button(cv, br, b.icon, hover(b.id), b.disabled);
                    }
                }
            }
            Part::Slide(s) => paint_slide(cv, text, r, s, hover),
            Part::Row(l) => {
                let names: Vec<&str> = l.buttons.iter().map(|b| b.0).collect();
                let over: Vec<f32> = l.buttons.iter().map(|b| hover(b.1)).collect();
                let reveal = over.iter().copied().fold(hover(l.id), f32::max);
                let data = Row {
                    icon: l.icon,
                    title: &l.title,
                    sub: Some(l.sub.as_str()).filter(|s| !s.is_empty()),
                    value: Some(l.value.as_str()).filter(|s| !s.is_empty()),
                    lock: l.lock,
                    selected: l.selected,
                    action: l.action,
                    hover: reveal,
                    busy: l.busy.then_some(spin),
                    buttons: &names,
                    button_hover: &over,
                    reveal: (!l.buttons.is_empty()).then_some(reveal),
                    ..Row::default()
                };
                row(cv, text, row_rect(r), &data);
            }
            Part::Note(s) => {
                let line = theme::line(LINE);
                for (i, (a, b)) in wrapped(text, s, r.2).into_iter().enumerate() {
                    text.draw(cv, &s[a..b], r.0, baseline(r.1 + 4.0 + i as f32 * line, line, TEXT), TEXT, Weight::Regular, muted());
                }
            }
            Part::Link(id, s) => {
                access::add(cv, r, || Info::button(s));
                let ink = theme::current().accent_ink();
                let end = text.draw_fit(cv, s, r.0, baseline(r.1 + LINK_OVER, r.3 - LINK_OVER, TEXT), TEXT, Weight::Bold, ink, r.2);
                let h = hover(*id);
                if h > 0.004 {
                    crate::canvas::fill_rect(cv, r.0, (r.1 + r.3 - 1.0).round(), (end - r.0).round(), 1.0, fade(ink, h));
                }
            }
            Part::Own { id, .. } => own(cv, text, *id, r),
        }
    }
}

/// Where a popup of `size` goes under a bar button at `anchor` (x, width):
/// centered on it (`right` = false) or with its right edge on the button's,
/// kept `margin` inside the screen width `screen_w`, `top` below the bar.
pub fn place(anchor: (f32, f32), size: (f32, f32), screen_w: f32, top: f32, right: bool, margin: f32) -> R {
    let (ax, aw) = anchor;
    let x = if right { ax + aw - size.0 } else { ax + aw / 2.0 - size.0 / 2.0 };
    let x = x.min(screen_w - margin - size.0).max(margin).round();
    (x, top.round(), size.0, size.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character is half its size wide.
    struct Half;
    impl Metrics for Half {
        fn adv(&self, _: char, size: f32, _: Weight) -> f32 {
            size / 2.0
        }
    }

    fn slide(id: u32, value: f32) -> Part {
        Part::Slide(Slide { id, value, lead: Some(id + 1), ..Slide::default() })
    }

    fn rows(n: u32) -> Vec<Part> {
        let mut v = vec![Part::Figure(Figure { value: "Home".into(), ..Figure::default() }), Part::Heading("Near".into(), Vec::new())];
        v.extend((0..n).map(|i| Part::Row(Line { id: 100 + i, title: "x".into(), action: true, buttons: vec![("ui/trash", 200 + i)], ..Line::default() })));
        v
    }

    #[test]
    fn popups_stay_on_screen() {
        assert_eq!(place((900.0, 40.0), (300.0, 200.0), 1024.0, 6.0, true, 6.0), (640.0, 6.0, 300.0, 200.0));
        assert_eq!(place((1000.0, 20.0), (300.0, 200.0), 1024.0, 6.0, false, 6.0), (718.0, 6.0, 300.0, 200.0));
        assert_eq!(place((0.0, 40.0), (300.0, 200.0), 1024.0, 6.0, false, 6.0).0, 6.0);
        assert_eq!(row_height(true), ROW_SUB_H);
    }

    #[test]
    fn in_greys_a_popup_is_one_color_with_a_small_shadow() {
        let r = (60.0, 60.0, 100.0, 100.0);
        let draw = |set: &str| {
            theme::test_set(set);
            let mut pm = resvg::tiny_skia::Pixmap::new(220, 260).unwrap();
            popup(&mut Canvas::new(pm.as_mut(), 0, 0, 220, 260), r, col("palette.panel"));
            (pm.pixel(110, 62) == pm.pixel(110, 158), pm.pixel(110, 200).unwrap().alpha() > 0, covers(r))
        };
        assert_eq!(draw("{}"), (false, true, (10.0, 10.0, 200.0, 218.0)));
        assert_eq!(draw(r#"{"style": {"content_color": "grey"}}"#), (true, false, (50.0, 50.0, 120.0, 122.0)));
        theme::test_set("{}");
    }

    #[test]
    fn the_parts_are_where_the_look_wants_them() {
        // The sound menu of the design: a figure, two sliders under headings, two rows.
        let mut s = Sheet::default();
        let parts = vec![
            Part::Figure(Figure { value: "64".into(), unit: "%".into(), sub: "Speakers".into(), ..Figure::default() }),
            Part::Heading("Output".into(), Vec::new()),
            slide(1, 0.64),
            Part::Heading("Input".into(), Vec::new()),
            slide(3, 0.4),
        ];
        assert_eq!(s.show(&Half, parts, WIDTH, 900.0), Fresh::All);
        s.place(&Half, (0.0, 0.0, s.size().0, s.size().1));
        assert!((s.part_rect(2).1 - 147.4).abs() < 0.2, "{:?}", s.part_rect(2));
        assert!((s.part_rect(4).1 - 221.5).abs() < 0.3, "{:?}", s.part_rect(4));
        assert_eq!(track(s.part_rect(2)), (54.0, 286.0));
        assert_eq!((s.along(1, 54.0), s.along(1, 170.0), s.along(1, 999.0)), (Some(0.0), Some(0.5), Some(1.0)));
        assert_eq!((s.hit(30.0, 164.0), s.hit(170.0, 164.0), s.hit(5.0, 5.0)), (Some(2), Some(1), None));
    }

    #[test]
    fn only_what_changed_is_painted_again() {
        let mut s = Sheet::default();
        s.show(&Half, rows(3), WIDTH, 900.0);
        s.place(&Half, (0.0, 0.0, s.size().0, s.size().1));
        assert_eq!(s.show(&Half, rows(3), WIDTH, 900.0), Fresh::Same);
        let mut other = rows(3);
        if let Part::Row(l) = &mut other[3] {
            l.selected = true;
        }
        let Fresh::Areas(a) = s.show(&Half, other, WIDTH, 900.0) else { panic!() };
        assert!(a.len() == 1 && a[0].3 < 50.0 && inside(a[0], 100.0, s.part_rect(3).1 + 5.0));
        assert_eq!(s.show(&Half, rows(4), WIDTH, 900.0), Fresh::All);
    }

    #[test]
    fn a_long_list_scrolls_under_its_figure() {
        let mut s = Sheet::default();
        s.show(&Half, rows(40), WIDTH, 500.0);
        s.place(&Half, (10.0, 6.0, s.size().0, s.size().1));
        assert_eq!(s.size().1, 500.0);
        assert!(s.zones().iter().all(|(r, _)| r.1 + r.3 <= 506.5), "nothing can be pressed outside");
        assert!(s.zones().iter().any(|z| z.1 == 100) && !s.zones().iter().any(|z| z.1 == 139));
        assert!(s.reveal(139));
        s.scroll.settle();
        s.moved(&Half);
        assert!(s.zones().iter().any(|z| z.1 == 139) && !s.zones().iter().any(|z| z.1 == 100));
        // The button of a row over the row.
        let r = s.zone(139).unwrap();
        assert_eq!(s.hit(r.0 + 10.0, r.1 + 12.0), Some(139));
    }

    #[test]
    fn a_long_name_gets_smaller_before_it_is_cut() {
        assert_eq!(big_size(&Half, "Home", 0.0, 250.0), BIG);
        let s = big_size(&Half, "A long name", 0.0, 250.0);
        assert!(s < BIG && s > BIG_LEAST, "{s}");
        assert_eq!(big_size(&Half, &"long ".repeat(20), 0.0, 250.0), BIG_LEAST);
    }
}
