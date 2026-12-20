//! Feedback: a toast (a short message at the bottom that goes away by itself), a
//! snackbar (a message with an action), a progress bar, an empty state and count
//! badges. LiteAura: `feedback.js` (`toast`, `progress`, `emptyState`, `badge`).
//!
//! ```ignore
//! toast.show(msg, false);
//! let r = toast.place(&text, w, h);   // mark r; in tick: if toast.expire(now) { mark it }
//! toast.paint(cv, &mut text);
//! feedback::progress(cv, bar, 0.4, false);
//! feedback::badge(cv, &mut text, right, cy, "12", Tone::Danger);
//! ```

use std::hash::Hasher;
use std::time::{Duration, Instant};

use crate::canvas::{fill_rrect, Canvas};
use crate::geom::R;
use crate::icons::IconFn;
use crate::text::{Fx, Text, Weight};
use crate::theme;
use crate::widgets;

// ---------- Toast ----------

/// A short message at the bottom of a window that goes away by itself.
///
/// ```ignore
/// toast.show(msg, false);
/// let r = toast.place(&text, w, h);   // mark r to repaint
/// // in tick: if toast.expire(now) { mark toast.rect }
/// toast.paint(cv, &mut text);
/// ```
#[derive(Default, Debug)]
pub struct Toast {
    msg: String,
    error: bool,
    until: Option<Instant>,
    /// Where it was last placed (to repaint that area when it goes).
    pub rect: Option<R>,
}

const TOAST: f32 = 13.0;
/// How long a toast shows.
pub const TOAST_TIME: Duration = Duration::from_millis(2600);

impl Toast {
    /// Shows `msg` (in the danger color when `error`) for [`TOAST_TIME`].
    pub fn show(&mut self, msg: String, error: bool) {
        self.msg = msg;
        self.error = error;
        self.until = Some(Instant::now() + TOAST_TIME);
    }

    /// When it goes away, while it shows.
    pub fn deadline(&self) -> Option<Instant> {
        self.until
    }

    /// Hides it when its time is up; true when it just went away.
    pub fn expire(&mut self, now: Instant) -> bool {
        if self.until.is_some_and(|t| now >= t) {
            self.until = None;
            return true;
        }
        false
    }

    pub fn shown(&self) -> bool {
        self.until.is_some()
    }

    /// Where it shows in a `w`×`h` window.
    pub fn place(&mut self, text: &Text, w: f32, h: f32) -> R {
        let tw = (text.width(&self.msg, TOAST, Weight::Medium) + 34.0).ceil().min(w - 32.0);
        let r = (((w - tw) / 2.0).round(), h - 58.0, tw.round(), 36.0);
        self.rect = Some(r);
        r
    }

    /// Paints it where it was placed, while it shows.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text) {
        let (Some(r), true) = (self.rect, self.shown()) else { return };
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = theme::current();
        widgets::card(cv, r, r.3 / 2.0, th.color("palette.field"));
        let fg = if self.error { th.color("palette.danger") } else { th.color("palette.text") };
        text.draw_fit(cv, &self.msg, r.0 + 16.0, (r.1 + r.3 / 2.0 + TOAST * 0.36).round(), TOAST, Weight::Medium, fg, r.2 - 32.0);
    }
}

// ---------- Snackbar ----------

/// A snackbar's layout: a pill at the bottom of a window with a message and an
/// optional action button (an icon and a label, "Undo").
#[derive(Clone, Debug)]
pub struct Snack {
    pub pill: R,
    pub action: Option<R>,
    /// The message, fitted to the pill.
    pub message: String,
}

const SNACK: f32 = 13.0;

impl Snack {
    /// Lays out `message` and the `action` label, if any, centered at the bottom
    /// of a window `win`.
    pub fn layout(text: &Text, win: (f32, f32), message: &str, action: Option<&str>) -> Snack {
        let aw = action.map(|a| text.width(a, SNACK, Weight::Medium) + 52.0).unwrap_or(0.0);
        let max = (win.0 - 24.0).min(560.0);
        let message = text.fit(message, SNACK, Weight::Regular, max - aw - 28.0);
        let w = (text.width(&message, SNACK, Weight::Regular) + 28.0 + aw).min(max);
        let pill = (((win.0 - w) / 2.0).round(), win.1 - 14.0 - 40.0, w.round(), 40.0);
        let action = action.map(|_| (pill.0 + pill.2 - aw + 4.0, pill.1 + 5.0, aw - 10.0, 30.0));
        Snack { pill, action, message }
    }

    /// Paints it; `icon(cv, cx, cy)` draws the action's icon, at its left.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, action: Option<&str>, hover: f32, icon: impl FnOnce(&mut Canvas, f32, f32)) {
        let th = theme::current();
        let p = self.pill;
        widgets::card(cv, p, p.3 / 2.0, th.color("palette.field"));
        text.draw(cv, &self.message, p.0 + 14.0, (p.1 + p.3 / 2.0 + SNACK * 0.36).round(), SNACK, Weight::Regular, th.color("palette.text"));
        if let (Some(r), Some(label)) = (self.action, action) {
            widgets::highlight(cv, r, r.3 / 2.0, 0.1, hover);
            icon(cv, r.0 + 16.0, r.1 + r.3 / 2.0);
            text.draw(cv, label, r.0 + 30.0, (r.1 + r.3 / 2.0 + SNACK * 0.36).round(), SNACK, Weight::Medium, th.color("palette.accent"));
        }
    }
}

// ---------- Progress ----------

/// A thin progress bar across `r`, filled to `frac` (0..=1) with the accent;
/// `dim` fills it with the inactive color instead (paused).
pub fn progress(cv: &mut Canvas, r: R, frac: f32, dim: bool) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let radius = r.3 / 2.0;
    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, th.color("control.slider_track"));
    let w = (r.2 * frac.clamp(0.0, 1.0)).round();
    if w >= 1.0 {
        let c = th.color(if dim { "control.slider_inactive" } else { "control.slider_fill" });
        fill_rrect(cv, r.0, r.1, w.max(r.3), r.3, radius, c);
    }
}

// ---------- Badge ----------

/// How a badge is colored.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Neutral,
    Danger,
}

/// The width a badge with `label` takes.
pub fn badge_width(text: &Text, label: &str) -> f32 {
    (text.width(label, 11.5, Weight::Medium) + 12.0).max(20.0)
}

/// A small count pill ending at `right`, centered on `cy`.
pub fn badge(cv: &mut Canvas, text: &mut Text, right: f32, cy: f32, label: &str, tone: Tone) {
    let th = theme::current();
    let w = badge_width(text, label);
    let (bg, fg) = match tone {
        Tone::Neutral => (th.color("control.button_secondary"), th.color("palette.muted")),
        Tone::Danger => (th.color("control.badge_danger"), th.color("palette.danger")),
    };
    let r = (right - w, cy - 9.0, w, 18.0);
    fill_rrect(cv, r.0, r.1, r.2, r.3, 9.0, bg);
    let lw = text.width(label, 11.5, Weight::Medium);
    text.draw(cv, label, (r.0 + (w - lw) / 2.0).round(), (cy + 4.0).round(), 11.5, Weight::Medium, fg);
}

// ---------- Empty state ----------

/// An empty state. It keeps its line breaks between paints: they are worked out
/// again only when the width or the text changes.
#[derive(Default, Debug)]
pub struct Empty {
    lines: Vec<(usize, usize)>,
    width: f32,
    body_hash: u64,
}

const ICON: f32 = 34.0;
const TITLE_SIZE: f32 = 16.0;
const BODY: f32 = 13.0;
const LINE: f32 = 19.0;

impl Empty {
    /// Lays out `body` for width `w`; returns the height the state takes.
    pub fn layout(&mut self, text: &Text, body: &str, w: f32) -> f32 {
        let mut h = Fx::default();
        h.write(body.as_bytes());
        let hash = h.finish();
        if w != self.width || hash != self.body_hash {
            text.wrap(body, BODY, Weight::Regular, (w - 32.0).max(40.0), &mut self.lines);
            self.width = w;
            self.body_hash = hash;
        }
        ICON + 18.0 + 26.0 + self.lines.len() as f32 * LINE
    }

    /// Paints the state from the top of `r` (laid out for `r.2` and `body` before).
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, r: R, icon: IconFn, title: &str, body: &str) {
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = theme::current();
        let cx = r.0 + r.2 / 2.0;
        icon(cv, cx, r.1 + ICON / 2.0, ICON, th.color("palette.faint"));
        let mut y = r.1 + ICON + 18.0 + TITLE_SIZE * 0.8;
        text.draw_center(cv, title, cx, y.round(), TITLE_SIZE, Weight::Medium, th.color("palette.text"));
        y += 24.0;
        let muted = th.color("palette.muted");
        for &(a, b) in &self.lines {
            if let Some(line) = body.get(a..b) {
                text.draw_center(cv, line, cx, y.round(), BODY, Weight::Regular, muted);
            }
            y += LINE;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_expires() {
        let mut t = Toast::default();
        assert!(!t.shown());
        t.show("saved".into(), false);
        let now = Instant::now();
        assert!(!t.expire(now));
        assert!(t.expire(now + TOAST_TIME + Duration::from_millis(1)));
        assert!(!t.shown());
        assert!(!t.expire(now + TOAST_TIME * 2));
    }
}
