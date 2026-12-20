//! Modal dialogs drawn inside a window: a veil over it ([`crate::overlay::veil`]), a
//! card with a title, a body the app fills and a row of buttons; and a ready-made
//! confirmation ([`Confirm`]). LiteAura: `dialog.js` (`confirmDialog`,
//! `formDialog`).
//!
//! The app keeps what a dialog holds (fields, choices), paints it last and
//! hit-tests the rectangles these return.
//!
//! ```ignore
//! let r = dialog::place((w, h), 400.0, 300.0);
//! let body = dialog::frame(cv, &mut text, (w, h), r, "Rename");
//! // ... the app paints its fields inside `body` ...
//! for (b, label) in dialog::buttons(&text, r, &["Cancel", "Save"]).iter().zip(["Cancel", "Save"]) {
//!     button::button(cv, &mut text, *b, label, ButtonKind::Secondary, hover);
//! }
//! ```

use crate::canvas::{fill_rrect, Canvas};
use crate::geom::R;
use crate::text::{Text, Weight};
use crate::theme;
use crate::button::{Button, ButtonKind};
use crate::overlay::veil;
use crate::widgets;

// ---------- Dialog frame ----------

/// Height of the buttons of a dialog [`frame`].
pub const BUTTON_H: f32 = 34.0;
const PAD: f32 = 18.0;
const TITLE_H: f32 = 44.0;

/// Where a dialog of `w` x `h` sits in a window of `win`: centered, kept 12 px
/// inside it.
pub fn place(win: (f32, f32), w: f32, h: f32) -> R {
    let w = w.min(win.0 - 24.0);
    let h = h.min(win.1 - 24.0);
    (((win.0 - w) / 2.0).round(), ((win.1 - h) / 2.0).round(), w.round(), h.round())
}

/// Paints the veil over the window, the card `r` and its title. Returns the body:
/// the room between the title and the buttons.
pub fn frame(cv: &mut Canvas, text: &mut Text, win: (f32, f32), r: R, title: &str) -> R {
    veil(cv, (0.0, 0.0, win.0, win.1));
    let th = theme::current();
    widgets::card(cv, r, th.num("style.radius"), th.color("palette.panel"));
    text.draw_fit(cv, title, r.0 + PAD, r.1 + 30.0, 16.0, Weight::Medium, th.color("palette.text"), r.2 - 2.0 * PAD);
    body(r)
}

/// The body of a dialog card `r`.
pub fn body(r: R) -> R {
    (r.0 + PAD, r.1 + TITLE_H, r.2 - 2.0 * PAD, r.3 - TITLE_H - BUTTON_H - 2.0 * PAD + 4.0)
}

/// Rectangles for `labels.len()` buttons at the bottom right of dialog `r`, the
/// last one rightmost (the main action goes last).
pub fn buttons(text: &Text, r: R, labels: &[&str]) -> Vec<R> {
    let y = r.1 + r.3 - PAD - BUTTON_H;
    let mut x = r.0 + r.2 - PAD;
    let mut out: Vec<R> = labels
        .iter()
        .rev()
        .map(|l| {
            let w = (text.width(l, 14.0, Weight::Medium) + 28.0).max(84.0).min(r.2 / labels.len() as f32 - 8.0);
            x -= w;
            let b = (x, y, w, BUTTON_H);
            x -= 8.0;
            b
        })
        .collect();
    out.reverse();
    out
}

// ---------- Confirm ----------

const MSG: f32 = 14.0;
const LINE: f32 = 20.0;
/// Text size of the confirmation's buttons.
const CONFIRM_TEXT: f32 = 13.5;

/// A question with a cancel and a confirm button, centered over a window.
///
/// ```ignore
/// let mut c = Confirm::new(question, "Delete", "Cancel", true);
/// c.layout(&text, w, h);              // then hit-test c.ok_r and c.cancel_r
/// c.paint(cv, &mut text, (0.0, 0.0, w, h), [hover_cancel, hover_ok]);
/// ```
#[derive(Debug)]
pub struct Confirm {
    pub message: String,
    pub ok: String,
    pub cancel: String,
    /// The confirm button is a destructive action (drawn in the danger color).
    pub danger: bool,
    lines: Vec<(usize, usize)>,
    pub card: R,
    pub cancel_r: R,
    pub ok_r: R,
}

impl Confirm {
    pub fn new(message: String, ok: &str, cancel: &str, danger: bool) -> Confirm {
        let zero = (0.0, 0.0, 0.0, 0.0);
        Confirm { message, ok: ok.to_string(), cancel: cancel.to_string(), danger, lines: Vec::new(), card: zero, cancel_r: zero, ok_r: zero }
    }

    fn ok_button(&self) -> Button<'_> {
        Button::new(&self.ok, if self.danger { ButtonKind::Danger } else { ButtonKind::Primary }).size(CONFIRM_TEXT)
    }

    fn cancel_button(&self) -> Button<'_> {
        Button::new(&self.cancel, ButtonKind::Secondary).size(CONFIRM_TEXT)
    }

    /// Places the dialog in a `w`×`h` window.
    pub fn layout(&mut self, text: &Text, w: f32, h: f32) {
        let cw = (w - 48.0).clamp(200.0, 340.0);
        text.wrap(&self.message, MSG, Weight::Medium, cw - 40.0, &mut self.lines);
        let ch = 24.0 + self.lines.len() as f32 * LINE + 22.0 + 36.0 + 18.0;
        self.card = (((w - cw) / 2.0).round(), ((h - ch) / 2.0).round(), cw, ch.round());
        let bw_ok = self.ok_button().width(text).max(88.0);
        let bw_cancel = self.cancel_button().width(text).max(88.0);
        let by = self.card.1 + self.card.3 - 18.0 - 36.0;
        let right = self.card.0 + cw - 18.0;
        self.ok_r = (right - bw_ok, by, bw_ok, 36.0);
        self.cancel_r = (self.ok_r.0 - 8.0 - bw_cancel, by, bw_cancel, 36.0);
    }

    /// Paints the veil over `window` and the dialog; `hover` of cancel and ok.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, window: R, hover: [f32; 2]) {
        veil(cv, window);
        let th = theme::current();
        let c = self.card;
        widgets::card(cv, c, th.num("style.radius"), th.color("palette.panel"));
        let fg = th.color("palette.text");
        let mut y = c.1 + 24.0 + MSG;
        for &(a, b) in &self.lines {
            if let Some(line) = self.message.get(a..b) {
                text.draw(cv, line, c.0 + 20.0, y.round(), MSG, Weight::Medium, fg);
            }
            y += LINE;
        }
        self.cancel_button().paint(cv, text, self.cancel_r, hover[0]);
        if self.danger {
            let r = self.ok_r;
            fill_rrect(cv, r.0, r.1, r.2, r.3, th.num("style.control_radius"), th.color("control.button_danger"));
        }
        self.ok_button().paint(cv, text, self.ok_r, hover[1]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn place_centers_and_keeps_inside() {
        assert_eq!(place((800.0, 600.0), 400.0, 300.0), (200.0, 150.0, 400.0, 300.0));
        assert_eq!(place((300.0, 200.0), 400.0, 300.0), (12.0, 12.0, 276.0, 176.0));
        let b = body((0.0, 0.0, 400.0, 300.0));
        assert_eq!(b, (PAD, TITLE_H, 400.0 - 2.0 * PAD, 300.0 - TITLE_H - BUTTON_H - 2.0 * PAD + 4.0));
    }

}
