//! Buttons: a text button with an optional leading icon in four looks, a round
//! icon button (the hover background alone, or with its icon) and a round accent
//! button for a window's main action. LiteAura: `button.js` (`button`,
//! `iconButton`, `toolButton`).
//!
//! [`crate::widgets`] re-exports [`button`], [`icon_button`], [`Button`] and
//! [`ButtonKind`], where they were first.

use resvg::tiny_skia::Color;

use crate::canvas::{fill_circle, fill_rrect, Canvas};
use crate::color::{fade, mix};
use crate::geom::R;
use crate::icons::IconFn;
use crate::text::{Metrics, Text, Weight};
use crate::theme;
use crate::widgets::highlight;

/// How a button looks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonKind {
    /// The main action: accent background.
    Primary,
    /// Any other action: a faint background.
    Secondary,
    /// No background until hovered.
    Ghost,
    /// Like `Ghost`, in the danger color (delete).
    Danger,
}

/// Text size of a [`button`].
pub const BUTTON_TEXT: f32 = 14.0;
const BUTTON_ICON: f32 = 16.0;
/// Room around the label of a button sized by [`Button::width`].
const BUTTON_PAD: f32 = 12.0;

/// A button with a label, a leading icon or both. [`button`] is the plain text
/// one; build this for an icon or another text size:
///
/// ```ignore
/// Button::new("Stop", ButtonKind::Primary).icon(icons::stop).paint(cv, &mut text, r, hover);
/// let w = Button::new("Cancel", ButtonKind::Secondary).width(&text);
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Button<'a> {
    pub label: &'a str,
    pub icon: Option<IconFn>,
    pub kind: ButtonKind,
    /// Text size; the icon is 16 px whatever it is.
    pub size: f32,
    /// Drawn faint, with no hover (an action not available now).
    pub disabled: bool,
}

impl<'a> Button<'a> {
    pub fn new(label: &'a str, kind: ButtonKind) -> Button<'a> {
        Button { label, icon: None, kind, size: BUTTON_TEXT, disabled: false }
    }

    /// With a leading icon.
    pub fn icon(self, icon: IconFn) -> Button<'a> {
        Button { icon: Some(icon), ..self }
    }

    /// With text of `size` px.
    pub fn size(self, size: f32) -> Button<'a> {
        Button { size, ..self }
    }

    /// Drawn faint when `disabled`.
    pub fn disabled(self, disabled: bool) -> Button<'a> {
        Button { disabled, ..self }
    }

    fn label_w(&self, text: &impl Metrics) -> f32 {
        if self.label.is_empty() {
            0.0
        } else {
            text.width(self.label, self.size, Weight::Medium)
        }
    }

    fn icon_w(&self) -> f32 {
        match (self.icon, self.label.is_empty()) {
            (None, _) => 0.0,
            (Some(_), true) => BUTTON_ICON,
            (Some(_), false) => BUTTON_ICON + 6.0,
        }
    }

    /// The width the button needs for its label and icon.
    pub fn width(&self, text: &impl Metrics) -> f32 {
        (self.label_w(text) + self.icon_w() + 2.0 * BUTTON_PAD).ceil()
    }

    /// Paints the button filling `r`, icon and label centered; a label too long is
    /// cut with an ellipsis. `hover` goes from 0 to 1.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, r: R, hover: f32) {
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = theme::current();
        let radius = th.num("style.control_radius").min(r.3 / 2.0);
        let fg = match self.kind {
            _ if self.disabled => {
                let bg = match self.kind {
                    ButtonKind::Primary => Some("control.button"),
                    ButtonKind::Secondary => Some("control.button_secondary"),
                    _ => None,
                };
                if let Some(bg) = bg {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, fade(th.color(bg), 0.5));
                }
                th.color("palette.faint")
            }
            ButtonKind::Primary => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, radius, mix(th.color("control.button"), th.color("control.button_hover"), hover));
                th.color("control.button_text")
            }
            ButtonKind::Secondary => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, radius, th.color("control.button_secondary"));
                highlight(cv, r, radius, 0.08, hover);
                th.color("palette.text")
            }
            ButtonKind::Ghost => {
                highlight(cv, r, radius, 0.10, hover);
                th.color("palette.text")
            }
            ButtonKind::Danger => {
                highlight(cv, r, radius, 0.10, hover);
                th.color("palette.danger")
            }
        };
        let (lw, iw) = (self.label_w(text), self.icon_w());
        let max = (r.2 - 16.0 - iw).max(8.0);
        let mut x = (r.0 + (r.2 - (lw.min(max) + iw)) / 2.0).round();
        let cy = r.1 + r.3 / 2.0;
        if let Some(draw) = self.icon {
            draw(cv, x + BUTTON_ICON / 2.0, cy, BUTTON_ICON, fg);
            x += iw;
        }
        if !self.label.is_empty() {
            text.draw_fit(cv, self.label, x, (cy + self.size * 0.36).round(), self.size, Weight::Medium, fg, max);
        }
    }
}

/// A button with a text label, centered in `r`. `hover` goes from 0 to 1.
pub fn button(cv: &mut Canvas, text: &mut Text, r: R, label: &str, kind: ButtonKind, hover: f32) {
    Button::new(label, kind).paint(cv, text, r, hover);
}

/// The round hover background of an icon button centered at (cx, cy).
pub fn icon_button(cv: &mut Canvas, cx: f32, cy: f32, size: f32, hover: f32) {
    highlight(cv, (cx - size / 2.0, cy - size / 2.0, size, size), size / 2.0, 0.10, hover);
}

/// An icon button centered at (cx, cy): `icon` at 60% of `size` in `color`, over
/// the round hover background of [`icon_button`].
pub fn tool_button(cv: &mut Canvas, cx: f32, cy: f32, size: f32, icon: IconFn, color: Color, hover: f32) {
    if !cv.visible(cx - size / 2.0, cy - size / 2.0, size, size) {
        return;
    }
    icon_button(cv, cx, cy, size, hover);
    icon(cv, cx, cy, (size * 0.6).round(), color);
}

/// A round accent button centered at (cx, cy) with `icon` (a window's main
/// action, "add").
pub fn round_button(cv: &mut Canvas, cx: f32, cy: f32, size: f32, icon: IconFn, hover: f32) {
    if !cv.visible(cx - size / 2.0, cy - size / 2.0, size, size) {
        return;
    }
    let th = theme::current();
    fill_circle(cv, cx, cy, size / 2.0, mix(th.color("control.button"), th.color("control.button_hover"), hover));
    icon(cv, cx, cy, (size * 0.62).round(), th.color("control.button_text"));
}
