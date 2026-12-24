//! Feedback: a toast (a short message at the bottom that goes away by itself), a
//! snackbar (a message with an action), a progress bar, an empty state, count
//! badges and a loading spinner. LiteAura: `feedback.js` (`toast`, `progress`,
//! `emptyState`, `badge`, `spinner`).
//!
//! ```ignore
//! toast.show(msg, false);
//! let r = toast.place(&text, w, h);   // mark r; in tick: if toast.expire(now) { mark it }
//! toast.paint(cv, &mut text);
//! feedback::progress(cv, bar, 0.4, false);
//! feedback::badge(cv, &mut text, right, cy, "12", Tone::Danger);
//! feedback::spinner(cv, cx, cy, 22.0, feedback::spinner_angle(started.elapsed()), muted);
//! ```

use std::hash::Hasher;
use std::time::{Duration, Instant};

use resvg::tiny_skia::{Color, GradientStop, LineCap, PathBuilder, Point, RadialGradient, Rect, SpreadMode, Stroke, Transform};

use crate::canvas::{fill_rrect, paint, Canvas};
use crate::color::fade;
use crate::geom::R;
use crate::icons::IconFn;
use crate::motion::{self, Follow};
use crate::text::{baseline, Fx, Text, Weight};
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
        self.show_for(msg, error, TOAST_TIME);
    }

    /// Shows `msg` for `time`: for a long sentence the user must read and act on.
    pub fn show_for(&mut self, msg: String, error: bool, time: Duration) {
        self.msg = msg;
        self.error = error;
        self.until = Some(Instant::now() + time);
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

    /// Hides it before its time (what it said is over).
    pub fn hide(&mut self) {
        self.until = None;
    }

    /// Where it shows in a `w`×`h` window.
    pub fn place(&mut self, text: &Text, w: f32, h: f32) -> R {
        self.place_in(text, (0.0, 0.0, w, h))
    }

    /// Where it shows in a part of the window: centred, over its lower edge.
    pub fn place_in(&mut self, text: &Text, area: R) -> R {
        let tw = (text.width(&self.msg, TOAST, Weight::Medium) + 34.0).ceil().min(area.2 - 32.0);
        let r = ((area.0 + (area.2 - tw) / 2.0).round(), area.1 + area.3 - 58.0, tw.round(), 36.0);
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
        motion::next(motion::Kind::Toast);
        widgets::card(cv, r, r.3 / 2.0, th.color("control.menu"));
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
        let max = (win.0 - 24.0).min(theme::line(560.0));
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
        motion::next(motion::Kind::Toast);
        widgets::card(cv, p, p.3 / 2.0, th.color("control.menu"));
        text.draw(cv, &self.message, p.0 + 14.0, (p.1 + p.3 / 2.0 + SNACK * 0.36).round(), SNACK, Weight::Regular, th.color("palette.text"));
        if let (Some(r), Some(label)) = (self.action, action) {
            widgets::highlight(cv, r, r.3 / 2.0, 0.1, hover);
            icon(cv, r.0 + 16.0, r.1 + r.3 / 2.0);
            text.draw(cv, label, r.0 + 30.0, (r.1 + r.3 / 2.0 + SNACK * 0.36).round(), SNACK, Weight::Medium, th.accent_ink());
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
    let frac = motion::follow(cv, r, 1, frac.clamp(0.0, 1.0), Follow::Amount);
    let w = (r.2 * frac.clamp(0.0, 1.0)).round();
    if w >= 1.0 {
        let c = th.color(if dim { "control.slider_inactive" } else { "control.slider_fill" });
        fill_rrect(cv, r.0, r.1, w.max(r.3), r.3, radius, c);
    }
}

// ---------- Loading blocks ----------

/// A block that stands for something still loading (LiteAura: `skeleton`): quiet, with
/// a slow shimmer where the machine has time to spare ([`crate::motion::level`]) and
/// still elsewhere. It repaints itself, the app does nothing for it.
pub fn skeleton(cv: &mut Canvas, r: R, radius: f32) {
    let light = motion::shimmer(cv, r);
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let c = theme::current().color("control.button_secondary");
    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, crate::color::fade(c, 0.6 + 0.6 * light));
}

/// The first rows of a page of cards that is loading, from the top of `area`: a title
/// and a line of cards `side` wide with their two lines of text.
pub fn loading_cards(cv: &mut Canvas, area: R, side: f32) {
    let gap = 16.0;
    skeleton(cv, (area.0, area.1 + 8.0, 160.0_f32.min(area.2), 14.0), 7.0);
    let n = (((area.2 + gap) / (side + gap)).floor()).clamp(1.0, 8.0) as usize;
    let side = side.min(area.2);
    let radius = theme::current().num("style.control_radius");
    for i in 0..n {
        let (x, y) = ((area.0 + i as f32 * (side + gap)).round(), area.1 + 40.0);
        skeleton(cv, (x, y, side, side), radius);
        skeleton(cv, (x, y + side + 12.0, side * 0.75, 10.0), 5.0);
        skeleton(cv, (x, y + side + 30.0, side * 0.5, 8.0), 4.0);
    }
}

// ---------- Badge ----------

/// How a badge is colored.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Neutral,
    Danger,
    /// Tinted with the accent (a kind or a tag, "ollama").
    Accent,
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
        Tone::Accent => (th.color("control.accent_soft"), th.color("palette.accent")),
    };
    let r = (right - w, cy - 9.0, w, 18.0);
    fill_rrect(cv, r.0, r.1, r.2, r.3, 9.0, bg);
    let lw = text.width(label, 11.5, Weight::Medium);
    text.draw(cv, label, (r.0 + (w - lw) / 2.0).round(), (cy + 4.0).round(), 11.5, Weight::Medium, fg);
}

// ---------- Spinner ----------

/// One turn of a [`spinner`] at the theme's normal animation speed.
pub const SPIN_TURN: Duration = Duration::from_millis(700);

/// The angle of a spinner that started `elapsed` ago, in radians: one turn per
/// [`SPIN_TURN`], slower or faster with `style.animation_speed`, still when
/// animations are off.
pub fn spinner_angle(elapsed: Duration) -> f32 {
    let factor = theme::anim_factor();
    if factor <= 0.0 {
        return 0.0;
    }
    let turn = SPIN_TURN.as_secs_f32() * factor;
    (elapsed.as_secs_f32() / turn).fract() * std::f32::consts::TAU
}

/// A loading spinner of diameter `size` centered on (`cx`, `cy`): a quarter of a
/// ring, 2 px wide, turned by `angle` ([`spinner_angle`]). While it shows the
/// app repaints its square every frame (`App::animating`).
pub fn spinner(cv: &mut Canvas, cx: f32, cy: f32, size: f32, angle: f32, color: Color) {
    if !cv.visible(cx - size / 2.0 - 1.0, cy - size / 2.0 - 1.0, size + 2.0, size + 2.0) {
        return;
    }
    let r = (size - 2.0) / 2.0;
    // A quarter arc as one cubic, centered on the top at angle 0.
    let (a0, a1) = (angle - std::f32::consts::FRAC_PI_4 * 3.0, angle - std::f32::consts::FRAC_PI_4);
    let k = 4.0 / 3.0 * ((a1 - a0) / 4.0).tan() * r;
    let (x0, y0) = (cx + r * a0.cos(), cy + r * a0.sin());
    let (x1, y1) = (cx + r * a1.cos(), cy + r * a1.sin());
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.cubic_to(x0 - k * a0.sin(), y0 + k * a0.cos(), x1 + k * a1.sin(), y1 - k * a1.cos(), x1, y1);
    if let Some(path) = pb.finish() {
        let st = Stroke { width: 2.0, line_cap: LineCap::Butt, ..Stroke::default() };
        cv.stroke_path(&path, &paint(color), &st, Transform::identity(), None);
    }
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

/// The soft square of an empty state and the icon on it.
const DISC: f32 = 76.0;
/// How far its light reaches.
const HALO: f32 = 190.0;
/// The narrowest state that stands on a page, not in a column.
const PAGE: f32 = 345.0;
const ICON: f32 = 26.0;
const TITLE_SIZE: f32 = 14.0;
const BODY: f32 = 14.0;
const LINE: f32 = 20.3;
/// Under the square, and between the title and the body.
const DISC_GAP: f32 = 14.0;
const BODY_GAP: f32 = 7.0;

impl Empty {
    /// Lays out `body` for width `w`; returns the height the state takes.
    pub fn layout(&mut self, text: &Text, body: &str, w: f32) -> f32 {
        let hash = Self::hash(body);
        if w != self.width || hash != self.body_hash {
            text.wrap(body, BODY, Weight::Regular, (w - 32.0).max(40.0), &mut self.lines);
            self.width = w;
            self.body_hash = hash;
        }
        DISC + DISC_GAP + theme::line(LINE) + BODY_GAP + self.lines.len() as f32 * theme::line(LINE)
    }

    fn hash(body: &str) -> u64 {
        let mut h = Fx::default();
        h.write(body.as_bytes());
        h.write_u32(theme::text_scale().to_bits());
        h.finish()
    }

    /// The button of an empty page, `w` wide, for a state painted from the top of `r`
    /// with the height `h` of [`Empty::layout`]: a pill under the text.
    pub fn action(r: R, h: f32, w: f32) -> R {
        ((r.0 + (r.2 - w) / 2.0).round(), (r.1 + h + 16.0).round(), w, crate::button::PILL_H)
    }

    /// Lays the state out and paints it, `icon` by its catalog name, centered in a pane `area`, at most
    /// 120 px under its top (in a tall pane it stays near the header).
    pub fn paint_in(&mut self, cv: &mut Canvas, text: &mut Text, area: R, icon: &str, title: &str, body: &str) {
        let w = area.2.clamp(40.0, 420.0);
        let h = self.layout(text, body, w);
        let y = area.1 + ((area.3 - h) / 2.0).clamp(24.0, 120.0);
        self.paint_with(cv, text, ((area.0 + (area.2 - w) / 2.0).round(), y.round(), w, h), (y.round() - area.1, area.1 + area.3 - y.round()), |cv, x, y, c| _ = crate::icon::draw(cv, icon, x, y, ICON, c), title, body);
    }

    /// Paints the state from the top of `r` (laid out for `r.2` and `body` before).
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, r: R, icon: IconFn, title: &str, body: &str) {
        self.paint_with(cv, text, r, (0.0, f32::MAX), |cv, x, y, c| icon(cv, x, y, ICON, c), title, body);
    }

    /// `room`: how much there is for its light over the top of `r`, and from there down.
    #[allow(clippy::too_many_arguments)]
    fn paint_with(&self, cv: &mut Canvas, text: &mut Text, r: R, room: (f32, f32), icon: impl FnOnce(&mut Canvas, f32, f32, Color), title: &str, body: &str) {
        let cx = r.0 + r.2 / 2.0;
        // Its light starts over the icon.
        if !cv.visible(r.0, r.1 - room.0, r.2, r.3.max(DISC / 2.0 + HALO) + room.0) {
            return;
        }
        let th = theme::current();
        // A column has a ground of its own.
        if th.content_color() > 0.0 && r.2 >= PAGE {
            halo(cv, r, room, th.color("palette.tone"));
        }
        fill_rrect(cv, cx - DISC / 2.0, r.1, DISC, DISC, th.round(24.0), th.color("palette.soft2"));
        icon(cv, cx, r.1 + DISC / 2.0, th.accent_ink());
        let mut y = r.1 + DISC + DISC_GAP;
        // A title wider than its pane gets a little smaller before it is cut.
        let room = r.2 - 16.0;
        let full = text.width(title, TITLE_SIZE, Weight::Bold);
        let size = if full > room { (TITLE_SIZE * room / full).max(12.5) } else { TITLE_SIZE };
        let tw = if full > room { text.width(title, size, Weight::Bold).min(room) } else { full };
        text.draw_fit(cv, title, (cx - tw / 2.0).round(), baseline(y, theme::line(LINE), size), size, Weight::Bold, th.color("palette.text"), room);
        y += theme::line(LINE) + BODY_GAP;
        let muted = th.color("palette.muted");
        // Two panes may share one of these: the breaks may be the other text's.
        let mut own = Vec::new();
        let same = Self::hash(body) == self.body_hash;
        if !same {
            text.wrap(body, BODY, Weight::Regular, (r.2 - 32.0).max(40.0), &mut own);
        }
        for &(a, b) in if same { &self.lines } else { &own } {
            if let Some(line) = body.get(a..b) {
                text.draw_center(cv, line, cx, baseline(y, theme::line(LINE), BODY), BODY, Weight::Regular, muted);
            }
            y += theme::line(LINE);
        }
    }
}

/// The light an empty state stands in: the page's tone round its icon, gone on every
/// side before it meets anything: `room` is what there is over the top of `r` and from
/// there down.
fn halo(cv: &mut Canvas, r: R, room: (f32, f32), tone: Color) {
    let (cx, cy, wide) = (r.0 + r.2 / 2.0, r.1 + DISC / 2.0, (r.2 / 2.0).min(HALO));
    let (up, down) = ((room.0 + DISC / 2.0).min(HALO), (room.1 - DISC / 2.0).clamp(1.0, HALO));
    // Two halves, each flatter where there is little room.
    for (y, h) in [(cy - up, up), (cy, down)] {
        let stops = vec![GradientStop::new(0.0, tone), GradientStop::new(1.0, fade(tone, 0.0))];
        let (at, place) = (Point::from_xy(0.0, 0.0), Transform::from_row(wide, 0.0, 0.0, h, cx, cy));
        let (Some(shader), Some(b)) = (RadialGradient::new(at, at, 1.0, stops, SpreadMode::Pad, place), Rect::from_xywh(cx - wide, y, 2.0 * wide, h)) else { return };
        let mut p = paint(tone);
        p.shader = shader;
        cv.fill_rect(b, &p, Transform::identity(), None);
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

    /// A panel lower than the light: nothing of it on what is behind the panel.
    #[test]
    fn the_light_of_an_empty_state_ends_with_its_pane() {
        let mut text = crate::Text::new();
        let mut pm = resvg::tiny_skia::Pixmap::new(400, 400).unwrap();
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, 400, 400);
        Empty::default().paint_in(&mut cv, &mut text, (0.0, 40.0, 400.0, 180.0), "ui/clipboard", "Title", "");
        let lit = |y: u32| (0..400).any(|x| pm.pixel(x, y).is_some_and(|p| p.alpha() > 0));
        assert!(lit(200));
        assert!((220..400).all(|y| !lit(y)) && (0..40).all(|y| !lit(y)));
    }

    #[test]
    fn two_panes_may_share_an_empty_state() {
        let mut text = crate::Text::new();
        let (a, b) = ("A long text that takes more than one line in a narrow pane", "Short");
        let draw = |e: &Empty, text: &mut Text| {
            let mut pm = resvg::tiny_skia::Pixmap::new(200, 200).unwrap();
            let mut cv = Canvas::new(pm.as_mut(), 0, 0, 200, 200);
            e.paint_with(&mut cv, text, (0.0, 0.0, 200.0, 200.0), (0.0, f32::MAX), |_, _, _, _| (), "Title", a);
            pm.data().to_vec()
        };
        let mut e = Empty::default();
        e.layout(&text, a, 200.0);
        let alone = draw(&e, &mut text);
        e.layout(&text, b, 200.0);
        assert!(draw(&e, &mut text) == alone, "the other text's line breaks");
    }

    #[test]
    fn spinner_turns_once_per_turn_time() {
        assert_eq!(spinner_angle(Duration::ZERO), 0.0);
        let half = spinner_angle(SPIN_TURN / 2);
        assert!((half - std::f32::consts::PI).abs() < 1e-3);
        assert!(spinner_angle(SPIN_TURN * 3 + SPIN_TURN / 4) < std::f32::consts::PI);
    }
}
