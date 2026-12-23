//! The parts of LiteAura's top-bar status menus (`hudMenuShared.js`): the
//! popup card, the hero (the state as one big value, a glyph and a switch, a
//! mono hint under it), section labels in mono capitals, 40 px rows with a
//! leading icon, title, sub line and trailing bits (the selected one ends in an
//! accent check), slider rows and quiet notes. Sound, Network, Bluetooth and
//! Battery are drawn from these, so they look alike.
//!
//! Immediate mode, like the rest of lite-ui: each function paints at a place and
//! returns the rectangles a click can land on. The heights are constants, so a
//! menu lays itself out before painting.

use crate::access::{self, Info, Role};
use crate::button::IconButton;
use crate::canvas::{fill_rect, fill_rrect};
use crate::feedback;
use crate::theme;
use crate::tiny_skia::Color;
use crate::{icon, widgets, Canvas, Text, Weight, R};

/// Popup widths: Sound and Battery, Network and Bluetooth.
pub const WIDTH: f32 = 300.0;
pub const WIDE: f32 = 320.0;
/// The popup's padding and corner radius.
pub const PAD: f32 = 8.0;
pub const RADIUS: f32 = 18.0;
pub const HERO_H: f32 = 78.0;
pub const LABEL_H: f32 = 28.0;
pub const ROW_H: f32 = 40.0;
pub const ROW_SUB_H: f32 = 46.0;
pub const SLIDER_H: f32 = 46.0;
pub const NOTE_H: f32 = 30.0;
/// The room of a row's picture.
pub const PICTURE: (f32, f32) = (56.0, 38.0);
/// The gap between sections.
pub const GAP: f32 = 6.0;
/// A quiet icon button in a row or a label.
pub const BUTTON: f32 = 28.0;

fn col(key: &str) -> Color {
    theme::current().color(key)
}

fn text_color() -> Color {
    col("palette.text")
}

fn muted() -> Color {
    col("palette.muted")
}

/// The popup card at `r`.
pub fn popup(cv: &mut Canvas, r: R, body: Color) {
    crate::glass::card(cv, crate::glass::Kind::Menu, r, RADIUS, body);
}

/// The hero: `value` big (a percentage), or as a name when `is_text`.
pub struct Hero<'a> {
    pub value: &'a str,
    pub is_text: bool,
    /// Nothing in use: the value is muted.
    pub off: bool,
    /// The glyph at the right (empty for none).
    pub icon: &'a str,
    /// The glyph in the accent (connected, charging).
    pub icon_on: bool,
    /// Low or warning: the value and glyph in the warning color.
    pub warn: bool,
    /// The mono hint under the value.
    pub hint: &'a str,
    /// A power switch after the glyph, at this position (0 off .. 1 on).
    pub switch: Option<f32>,
    /// The switch cannot be used.
    pub switch_disabled: bool,
}

/// Paints the hero in the box `(x, y, w)`, [`HERO_H`] high. Returns the switch's
/// rectangle when there is one.
pub fn hero(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, h: &Hero) -> Option<R> {
    let (x0, x1) = (x + 10.0, x + w - 10.0);
    let top = y + 8.0;
    let mid = top + 20.0;
    let mut end = x1;
    let mut switch_r = None;
    if let Some(t) = h.switch {
        let sw = (end - widgets::SWITCH_W, mid - widgets::SWITCH_H / 2.0, widgets::SWITCH_W, widgets::SWITCH_H);
        widgets::switch(cv, sw.0, sw.1, t);
        if h.switch_disabled {
            fill_rrect(cv, sw.0, sw.1, sw.2, sw.3, sw.3 / 2.0, crate::color::fade(col("palette.panel"), 0.5));
        }
        switch_r = Some(crate::geom::inflate(sw, 4.0));
        end = sw.0 - 12.0;
    }
    let warn = col("control.warn");
    if !h.icon.is_empty() {
        let ink = if h.warn {
            warn
        } else if h.icon_on {
            col("palette.accent")
        } else {
            muted()
        };
        icon::draw(cv, h.icon, end - 11.0, mid, 22.0, ink);
        end -= 22.0 + 12.0;
    }
    let ink = if h.warn {
        warn
    } else if h.off {
        muted()
    } else {
        text_color()
    };
    if h.is_text {
        text.draw_fit(cv, h.value, x0, mid + 8.0, 22.0, Weight::Medium, ink, end - x0);
    } else {
        text.draw_fit(cv, h.value, x0, mid + 14.0, 40.0, Weight::Medium, ink, end - x0);
    }
    if !h.hint.is_empty() {
        let hint = h.hint.to_uppercase();
        text.draw_fit(cv, &hint, x0, top + 40.0 + 6.0 + 10.0, 10.0, Weight::Mono, muted(), x1 - x0);
    }
    switch_r
}

/// A section label in mono capitals, [`LABEL_H`] high, with an optional count
/// or value after it. Returns the x where a trailing action button may end.
pub fn label(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, label: &str, value: Option<&str>) -> f32 {
    let base = y + 10.0 + 11.0;
    let s = label.to_uppercase();
    let end = text.draw_fit(cv, &s, x + 10.0, base, 10.0, Weight::Mono, muted(), w - 60.0);
    if let Some(v) = value {
        text.draw(cv, v, end + 8.0, base, 10.5, Weight::Mono, muted());
    }
    x + w - 4.0
}

/// A quiet icon button (scan, disconnect, forget) centered in `r`, with its hover.
pub fn icon_button(cv: &mut Canvas, r: R, name: &str, hover: f32, disabled: bool) {
    IconButton::new(name).corner(8.0).size(15.0).color(muted()).disabled(disabled).paint(cv, r, hover);
}

/// The button at the end of a label that starts at `y`, ending at `right`.
pub fn label_button(right: f32, y: f32) -> R {
    (right - BUTTON, y + (LABEL_H - BUTTON) / 2.0 + 3.0, BUTTON, BUTTON)
}

/// A row.
#[derive(Default)]
pub struct Row<'a> {
    pub icon: &'a str,
    /// A small picture instead of the icon, drawn as it is ([`PICTURE`] at most).
    pub picture: Option<&'a crate::tiny_skia::Pixmap>,
    pub title: &'a str,
    pub sub: Option<&'a str>,
    /// A small mono value at the end (a strength, a battery).
    pub value: Option<&'a str>,
    /// A lock glyph before the value (a secured network).
    pub lock: bool,
    /// The accent check at the end.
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
}

/// The height of a row with or without a sub line.
pub fn row_height(sub: bool) -> f32 {
    if sub {
        ROW_SUB_H
    } else {
        ROW_H
    }
}

/// Paints a row in `r`; returns its buttons' rectangles, in `buttons` order.
pub fn row(cv: &mut Canvas, text: &mut Text, r: R, row: &Row) -> Vec<R> {
    if row.action && !row.disabled {
        access::add(cv, r, || Info::new(Role::Row, row.title).on(row.selected));
        widgets::highlight(cv, r, 10.0, 0.08, row.hover);
    }
    let cy = r.1 + r.3 / 2.0;
    let fade = |c: Color| if row.disabled { crate::color::fade(c, 0.5) } else { c };
    let mut x = r.0 + 10.0;
    if let Some(p) = row.picture {
        let s = cv.scale();
        let (w, h) = (p.width() as f32 / s, p.height() as f32 / s);
        cv.draw_device_pixmap((x + (PICTURE.0 - w) / 2.0 - 4.0).round(), (cy - h / 2.0).round(), p.as_ref(), &Default::default());
        x += PICTURE.0 + 6.0;
    } else if !row.icon.is_empty() {
        icon::draw(cv, row.icon, x + 8.5, cy, 17.0, fade(if row.selected { text_color() } else { col("palette.faint") }));
        x += 17.0 + 12.0;
    }
    // The trailing bits, right to left.
    let mut end = r.0 + r.2 - 10.0;
    let mut rects = Vec::new();
    for (i, b) in row.buttons.iter().enumerate() {
        let br = (end - BUTTON + 6.0, cy - BUTTON / 2.0, BUTTON, BUTTON);
        icon_button(cv, br, b, row.button_hover.get(i).copied().unwrap_or(0.0), row.disabled);
        rects.push(br);
        end = br.0 - 4.0;
    }
    if row.selected {
        icon::draw(cv, "ui/check", end - 7.0, cy, 14.0, col("palette.accent"));
        end -= 14.0 + 8.0;
    }
    if let Some(a) = row.busy {
        feedback::spinner(cv, end - 6.5, cy, 13.0, a, muted());
        end -= 13.0 + 8.0;
    }
    if let Some(v) = row.value {
        let vw = text.width(v, 10.5, Weight::Mono);
        text.draw(cv, v, end - vw, cy + 4.0, 10.5, Weight::Mono, muted());
        end -= vw + 8.0;
    }
    if row.lock {
        icon::draw(cv, "ui/lock", end - 6.0, cy, 12.0, crate::color::fade(muted(), 0.7));
        end -= 12.0 + 8.0;
    }
    let max = (end - x - 4.0).max(10.0);
    match row.sub {
        Some(sub) => {
            text.draw_fit(cv, row.title, x, cy - 2.0, 13.0, Weight::Regular, fade(text_color()), max);
            text.draw_fit(cv, sub, x, cy + 13.0, 11.0, Weight::Regular, fade(muted()), max);
        }
        None => {
            text.draw_fit(cv, row.title, x, cy + 4.5, 13.0, Weight::Regular, fade(text_color()), max);
        }
    }
    rects
}

/// A slider row ([`SLIDER_H`] high): a leading icon button (mute), the track and
/// a mono value. Returns the lead button and the track's ends.
#[allow(clippy::too_many_arguments)]
pub fn slider_row(cv: &mut Canvas, text: &mut Text, r: R, lead: &str, lead_hover: f32, lead_warn: bool, value: f32, readout: &str, over: bool, disabled: bool) -> (R, (f32, f32)) {
    let cy = r.1 + r.3 / 2.0;
    let lr = (r.0 + 4.0, cy - BUTTON / 2.0, BUTTON + 4.0, BUTTON);
    widgets::highlight(cv, lr, 8.0, 0.10, lead_hover);
    icon::draw(cv, lead, lr.0 + lr.2 / 2.0, cy, 17.0, if lead_warn { col("control.warn") } else { col("palette.faint") });
    let vw = 30.0;
    let (x0, x1) = (lr.0 + lr.2 + 10.0, r.0 + r.2 - 10.0 - vw - 8.0);
    // LiteAura's thin track: white fill, a white knob.
    let th = theme::current();
    fill_rrect(cv, x0, cy - 2.0, x1 - x0, 4.0, 2.0, th.color("control.slider_track"));
    let v = value.clamp(0.0, 1.0);
    let pad = crate::nav::SLIDER_PAD;
    access::add(cv, (x0 - pad, cy - 12.0, x1 - x0 + 2.0 * pad, 24.0), || Info::new(Role::Slider, "").value(v).disabled(disabled));
    let kx = x0 + (x1 - x0) * v;
    let fill = if disabled { th.color("control.slider_inactive") } else { text_color() };
    if kx > x0 {
        fill_rrect(cv, x0, cy - 2.0, kx - x0, 4.0, 2.0, fill);
    }
    if !disabled {
        crate::canvas::fill_circle(cv, kx, cy, 7.0, th.color("control.knob"));
    }
    let ink = if over { col("control.warn") } else { muted() };
    text.draw_right(cv, readout, r.0 + r.2 - 10.0, cy + 4.0, 10.5, Weight::Mono, ink);
    (lr, (x0, x1))
}

/// A quiet line of text ([`NOTE_H`] high).
pub fn note(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, s: &str) {
    text.draw_fit(cv, s, x + 10.0, y + 19.0, 12.0, Weight::Regular, muted(), w - 20.0);
}

/// A hairline between two blocks of a popup.
pub fn hairline(cv: &mut Canvas, x: f32, y: f32, w: f32) {
    fill_rect(cv, x, y, w, 1.0, col("style.edge"));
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

    #[test]
    fn popups_stay_on_screen() {
        assert_eq!(place((900.0, 40.0), (300.0, 200.0), 1024.0, 6.0, true, 6.0), (640.0, 6.0, 300.0, 200.0));
        assert_eq!(place((1000.0, 20.0), (300.0, 200.0), 1024.0, 6.0, false, 6.0), (718.0, 6.0, 300.0, 200.0));
        assert_eq!(place((0.0, 40.0), (300.0, 200.0), 1024.0, 6.0, false, 6.0).0, 6.0);
        assert_eq!(row_height(true), ROW_SUB_H);
    }
}
