//! The parts of an assistant's chat, after LiteAura's text chat (`textInput.js`,
//! `toolCards.js`, `askCards.js`, `chatModel.js`): the pending row (a spinner
//! and one status line), the folded thinking, the line of steps with its opened
//! list, the row of a result, the cards that wait
//! for the user (an approval, a question, a plan, a choice), the "stopped" mark
//! of an answer and the context gauge.
//!
//! Like every control, they hold no words: titles, labels and button captions
//! come from the app. What wraps is laid out once into a small view struct
//! (`StepDetails`, `AskView`) that keeps its line breaks and the rectangles the
//! app hit-tests, relative to the card's corner; painting reuses it.

use resvg::tiny_skia::{Color, FillRule, GradientStop, LineCap, LinearGradient, Paint, PathBuilder, Point, SpreadMode, Stroke, Transform};

use crate::access::{self, Info, Role};
use crate::backdrop::Backdrop;
use crate::button::{Button, ButtonKind, IconButton, KEY_SMALL};
use crate::canvas::{fill_rect, fill_ring, fill_rrect, paint, rrect_path, Canvas};
use crate::chart::Tone;
use crate::color::{fade, oklch, rgba, to_oklch};
use crate::data::{self, KeyValue};
use crate::geom::R;
use crate::icon;
use crate::text::{self, baseline, Metrics, Text, Weight};
use crate::theme;

/// Padding inside a card.
pub const PAD_X: f32 = 14.0;
pub const PAD_Y: f32 = 13.0;
/// Height of a card's head row (icon, label, buttons).
pub const HEAD_H: f32 = 20.0;
/// Text size of a card's label and of its body.
pub const LABEL: f32 = 13.0;
pub const BODY: f32 = 14.0;
pub const BODY_LINE: f32 = 20.0;
/// The text of the conversation itself: size and line height.
pub const SAID: f32 = 14.5;
pub const SAID_LINE: f32 = 22.5;
/// The pending row: a 16 px spinner and its line.
pub const PENDING_H: f32 = STEP_H;
/// Head of the thinking fold.
pub const FOLD_H: f32 = STEP_H;
pub const FOLD_TEXT: f32 = 12.5;
pub const FOLD_LINE: f32 = 19.0;
/// Buttons of the cards.
const BTN_H: f32 = 36.0;
const BTN_TEXT: f32 = 13.0;
/// The answers of a plain question: chips, and the room between them.
const CHIP_H: f32 = 32.0;
const CHIP_GAP: f32 = 6.0;
const GAP: f32 = 8.0;
const CODE: f32 = 12.0;
const CODE_LINE: f32 = 17.0;
/// Who says yes to a command reads all of it.
const CODE_MAX_LINES: usize = 400;
const OPTION_H: f32 = 40.0;

fn th_card(cv: &mut Canvas, r: R) {
    let th = theme::current();
    fill_rrect(cv, r.0, r.1, r.2, r.3, th.round(14.0), th.color("chat.card"));
}

/// What the user said: a bubble in the accent with its corner at the lower right.
pub fn bubble(cv: &mut Canvas, r: R, color: Color) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let most = r.2.min(r.3) / 2.0;
    let (big, small) = (th.round(20.0).min(most), th.round(6.0).min(most));
    let (x, y, x1, y1) = (r.0, r.1, r.0 + r.2, r.1 + r.3);
    // As far from the corner as a circle's curve has it.
    let (kb, ks) = (big * 0.447_715, small * 0.447_715);
    let mut pb = PathBuilder::new();
    pb.move_to(x + big, y);
    pb.line_to(x1 - big, y);
    pb.cubic_to(x1 - kb, y, x1, y + kb, x1, y + big);
    pb.line_to(x1, y1 - small);
    pb.cubic_to(x1, y1 - ks, x1 - ks, y1, x1 - small, y1);
    pb.line_to(x + big, y1);
    pb.cubic_to(x + kb, y1, x, y1 - kb, x, y1 - big);
    pb.line_to(x, y + big);
    pb.cubic_to(x, y + kb, x + kb, y, x + big, y);
    pb.close();
    if let Some(path) = pb.finish() {
        cv.fill_path(&path, &paint(color), FillRule::Winding, Transform::identity(), None);
    }
}

/// The row shown while the assistant works: a spinner turned by `angle`
/// ([`crate::feedback::spinner_angle`]) and the current step, in a row `w` wide
/// whose middle is at `cy`.
pub fn pending(cv: &mut Canvas, text: &mut Text, x: f32, cy: f32, w: f32, label: &str, angle: f32) {
    let th = theme::current();
    let track = th.color("chat.spinner_track");
    // LiteAura's wheel: a 2 px ring with its accent quarter.
    fill_ring(cv, (x, cy - 8.0, 16.0, 16.0, 8.0), (x + 2.0, cy - 6.0, 12.0, 12.0, 6.0), track);
    crate::feedback::spinner(cv, x + 8.0, cy, 16.0, angle, th.color("palette.accent"));
    text.draw_fit(cv, label, x + STEP_TEXT, (cy + STEP * 0.36).round(), STEP, Weight::Regular, th.color("palette.muted"), w - STEP_TEXT);
}

/// The head of the thinking fold: a line like that of the steps, with its label and a
/// chevron after it.
pub fn fold_head(cv: &mut Canvas, text: &mut Text, r: R, label: &str, open: bool, hover: f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    access::add(cv, r, || Info::button(label).on(open));
    let muted = theme::current().color("palette.muted");
    let cy = r.1 + r.3 / 2.0;
    let lw = text.width(label, STEP, Weight::Regular).min(r.2 - STEP_TEXT - 24.0);
    crate::widgets::highlight(cv, (r.0 - 6.0, r.1, STEP_TEXT + lw + 38.0, r.3), 9.0, 0.06, hover);
    icon::draw(cv, "ui/brain", r.0 + 8.0, cy, 16.0, muted);
    text.draw_fit(cv, label, r.0 + STEP_TEXT, (cy + STEP * 0.36).round(), STEP, Weight::Regular, muted, lw + 1.0);
    chevron(cv, r.0 + STEP_TEXT + lw + 16.0, cy, open);
}

/// The small arrow after a line that opens.
fn chevron(cv: &mut Canvas, cx: f32, cy: f32, open: bool) {
    let draw = if open { crate::icons::chevron_up } else { crate::icons::chevron_down };
    draw(cv, cx, cy, 16.0, theme::current().color("palette.muted"));
}

/// The body of an open thinking fold: a hairline at the left and the trace,
/// plain, in `lines` (from [`text::wrap`] at `FOLD_TEXT`, width [`fold_text_w`]).
pub fn fold_body(cv: &mut Canvas, text: &mut Text, r: R, body: &str, lines: &[(usize, usize)]) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    fill_rect(cv, r.0 + 8.0, r.1, 1.0, r.3, th.color("palette.soft2"));
    let col = th.color("palette.muted");
    let mut y = r.1 + 2.0;
    for &(a, b) in lines {
        if y > r.1 + r.3 {
            break;
        }
        if cv.visible(r.0, y, r.2, FOLD_LINE) {
            if let Some(s) = body.get(a..b) {
                let s = s.trim_end_matches('\n');
                if !s.is_empty() {
                    text.draw(cv, s, r.0 + STEP_TEXT, (y + theme::line(FOLD_LINE) / 2.0 + FOLD_TEXT * 0.36).round(), FOLD_TEXT, Weight::Regular, col);
                }
            }
        }
        y += theme::line(FOLD_LINE);
    }
}

/// The width of the text of a fold `w` wide.
pub fn fold_text_w(w: f32) -> f32 {
    (w - STEP_TEXT).max(20.0)
}

/// The height of a fold body of `n` lines.
pub fn fold_body_height(n: usize) -> f32 {
    n as f32 * theme::line(FOLD_LINE) + 4.0
}

/// The small "STOPPED" mark under an answer the user stopped (pass the word
/// upper-cased), at the left of (`x`, `y`) baseline.
pub fn stopped_mark(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, label: &str) {
    text.draw(cv, label, x, y, 10.5, Weight::Medium, theme::current().color("palette.faint"));
}

/// The context gauge (LiteAura's 18 px ring): how full the model's window is,
/// `frac` 0..=1, in the tone of the fill (orange past the summary point, red at
/// 85 %).
pub fn gauge(cv: &mut Canvas, cx: f32, cy: f32, size: f32, frac: f32, tone: Tone) {
    if !cv.visible(cx - size / 2.0 - 1.0, cy - size / 2.0 - 1.0, size + 2.0, size + 2.0) {
        return;
    }
    let th = theme::current();
    let r = size / 2.0 - 2.0;
    let track = th.color("chat.gauge_track");
    fill_ring(cv, (cx - r - 1.0, cy - r - 1.0, 2.0 * r + 2.0, 2.0 * r + 2.0, r + 1.0), (cx - r + 1.0, cy - r + 1.0, 2.0 * r - 2.0, 2.0 * r - 2.0, r - 1.0), track);
    let frac = frac.clamp(0.0, 1.0);
    if frac <= 0.005 {
        return;
    }
    let color = match tone {
        Tone::Normal => th.color("chat.gauge_fill"),
        Tone::Warn => th.color("control.warn"),
        Tone::Hot => th.color("palette.danger"),
    };
    // The arc from the top, clockwise, as cubic pieces of at most a quarter turn.
    let total = frac * std::f32::consts::TAU;
    let mut pb = PathBuilder::new();
    let start = -std::f32::consts::FRAC_PI_2;
    pb.move_to(cx + r * start.cos(), cy + r * start.sin());
    let pieces = (total / std::f32::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let step = total / pieces as f32;
    for i in 0..pieces {
        let a0 = start + step * i as f32;
        let a1 = a0 + step;
        let k = 4.0 / 3.0 * (step / 4.0).tan() * r;
        let (x0, y0) = (cx + r * a0.cos(), cy + r * a0.sin());
        let (x1, y1) = (cx + r * a1.cos(), cy + r * a1.sin());
        pb.cubic_to(x0 - k * a0.sin(), y0 + k * a0.cos(), x1 + k * a1.sin(), y1 - k * a1.cos(), x1, y1);
    }
    if let Some(path) = pb.finish() {
        let st = Stroke { width: 2.0, line_cap: LineCap::Round, ..Stroke::default() };
        cv.stroke_path(&path, &paint(color), &st, Transform::identity(), None);
    }
}

// ---------- what the assistant did ----------

/// Height of the line of steps, and of one step in its opened list.
pub const STEP_H: f32 = 26.0;
/// Height of a result's row.
pub const RESULT_H: f32 = 67.0;
/// Height of a result with a picture ([`picture_row`]).
pub const PICTURE_H: f32 = 118.0;
/// The corners of its picture.
pub const PICTURE_R: f32 = 17.0;
/// Text size of the lines of steps.
const STEP: f32 = 12.5;
/// Where the label of a line starts: after its icon or spinner.
const STEP_TEXT: f32 = 26.0;
/// How far the opened list is indented under its line.
const STEP_INDENT: f32 = 16.0;
/// A step's details show at most this many fields and lines of an error.
const DETAIL_FIELDS: usize = 10;
const DETAIL_LINES: usize = 6;

/// The slim line that stands for everything the assistant did between two
/// pieces of its text ("PDF · Read 12 times"). While it works the same line
/// holds the spinner and the current step.
#[derive(Clone, Copy, Debug)]
pub struct StepsHead<'a> {
    /// The first app's catalog icon.
    pub icon: &'a str,
    pub label: &'a str,
    /// Some step failed: the word for it (the sign has no text on the screen).
    pub failed: Option<&'a str>,
    pub open: bool,
    /// Still working: the angle of the spinner that takes the icon's place.
    pub busy: Option<f32>,
}

fn draw_icon(cv: &mut Canvas, name: &str, cx: f32, cy: f32, size: f32, col: resvg::tiny_skia::Color) {
    if !icon::draw(cv, name, cx, cy, size, col) {
        icon::draw(cv, "ui/puzzle", cx, cy, size, col);
    }
}

/// The small error sign with its middle at (`cx`, `cy`).
fn failed_mark(cv: &mut Canvas, cx: f32, cy: f32) {
    icon::draw(cv, "ui/warning", cx, cy, 13.0, theme::current().color("palette.danger"));
}

/// Draws a [`StepsHead`] in `r` (`STEP_H` tall): icon, label, error sign, chevron.
pub fn steps_head(cv: &mut Canvas, text: &mut Text, r: R, spec: &StepsHead, hover: f32) {
    if !cv.visible(r.0 - 4.0, r.1, r.2 + 8.0, r.3) {
        return;
    }
    let th = theme::current();
    access::add(cv, r, || Info::button(&spoken(spec.label, "", spec.failed)).on(spec.open));
    let muted = th.color("palette.muted");
    let cy = r.1 + r.3 / 2.0;
    let tail = 24.0 + if spec.failed.is_some() { 18.0 } else { 0.0 };
    let max = (r.2 - STEP_TEXT - tail).max(0.0);
    let lw = text.width(spec.label, STEP, Weight::Regular).min(max);
    crate::widgets::highlight(cv, (r.0 - 6.0, r.1, STEP_TEXT + lw + tail + 14.0, r.3), 9.0, 0.06, hover);
    match spec.busy {
        Some(angle) => pending(cv, text, r.0, cy, STEP_TEXT + max, spec.label, angle),
        None => {
            draw_icon(cv, spec.icon, r.0 + 8.0, cy, 16.0, muted);
            text.draw_fit(cv, spec.label, r.0 + STEP_TEXT, (cy + STEP * 0.36).round(), STEP, Weight::Regular, muted, max);
        }
    }
    let mut x = r.0 + STEP_TEXT + lw + 16.0;
    if spec.failed.is_some() {
        failed_mark(cv, x, cy);
        x += 18.0;
    }
    chevron(cv, x, cy, spec.open);
}

/// What a screen reader hears of a step.
fn spoken(label: &str, title: &str, failed: Option<&str>) -> String {
    [label, title, failed.unwrap_or("")].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(", ")
}

/// One step in the opened list.
#[derive(Clone, Copy, Debug)]
pub struct StepRow<'a> {
    pub icon: &'a str,
    /// "PDF · Read"
    pub label: &'a str,
    /// What it was about: the title of the file, the words searched.
    pub title: &'a str,
    /// Equal steps counted together: "×N" when above 1.
    pub repeat: u32,
    pub failed: Option<&'a str>,
    /// It has details to open, and they are open.
    pub can_open: bool,
    pub open: bool,
}

/// A "×N" at the left of `right`; returns the new right edge.
fn times(cv: &mut Canvas, text: &mut Text, n: u32, right: f32, cy: f32) -> f32 {
    if n < 2 {
        return right;
    }
    let s = format!("\u{d7}{n}");
    text.draw_right(cv, &s, right, (cy + 11.0 * 0.36).round(), 11.0, Weight::Medium, theme::current().color("palette.muted"));
    right - text.width(&s, 11.0, Weight::Medium) - 8.0
}

/// Label and title side by side between `x` and `right`: the label keeps at most
/// 60 % when a title follows.
fn label_title(cv: &mut Canvas, text: &mut Text, (x, right, cy): (f32, f32, f32), label: &str, title: &str) {
    let th = theme::current();
    let room = (right - x).max(0.0);
    let max = if title.is_empty() { room } else { room * 0.6 };
    let lw = text.width(label, LABEL, Weight::Regular).min(max);
    let base = (cy + LABEL * 0.36).round();
    text.draw_fit(cv, label, x, base, LABEL, Weight::Regular, th.color("palette.muted"), max);
    if !title.is_empty() {
        text.draw_fit(cv, title, x + lw + 8.0, base, LABEL, Weight::Regular, th.color("palette.text"), (room - lw - 8.0).max(0.0));
    }
}

/// The part of a line of steps' width its opened list has: (x offset, width).
pub fn steps_inset(w: f32) -> (f32, f32) {
    (STEP_INDENT, (w - STEP_INDENT).max(20.0))
}

/// Draws one step of the opened list in `r` (`STEP_H` tall).
pub fn step_row(cv: &mut Canvas, text: &mut Text, r: R, spec: &StepRow, hover: f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let muted = theme::current().color("palette.muted");
    access::add(cv, r, || {
        let i = Info::button(&spoken(spec.label, spec.title, spec.failed));
        if spec.can_open { i.on(spec.open) } else { i }
    });
    if spec.can_open {
        crate::widgets::highlight(cv, r, 9.0, 0.06, hover);
    }
    let cy = r.1 + r.3 / 2.0;
    draw_icon(cv, spec.icon, r.0 + 12.0, cy, 13.0, muted);
    let mut right = r.0 + r.2 - 6.0;
    if spec.can_open {
        chevron(cv, right - 5.0, cy, spec.open);
    }
    right -= 18.0;
    if spec.failed.is_some() {
        failed_mark(cv, right - 6.0, cy);
        right -= 20.0;
    }
    right = times(cv, text, spec.repeat, right, cy);
    label_title(cv, text, (r.0 + STEP_TEXT, right, cy), spec.label, spec.title);
}

/// The hairline at the left of an opened list, `h` tall.
pub fn steps_rule(cv: &mut Canvas, x: f32, y: f32, h: f32) {
    if cv.visible(x, y, STEP_INDENT, h) {
        fill_rect(cv, x + 8.0, y, 1.0, h, theme::current().color("palette.soft2"));
    }
}

/// The details of an opened step: its fields, or why it failed. Laid out only
/// when the step is opened.
#[derive(Debug, Default)]
pub struct StepDetails {
    pub height: f32,
    kv: KeyValue,
    error: String,
    msg: Vec<(usize, usize)>,
}

impl StepDetails {
    pub fn layout<'a>(m: &impl Metrics, error: Option<&str>, fields: impl IntoIterator<Item = (&'a str, &'a str)>, w: f32) -> StepDetails {
        let mut d = StepDetails { error: error.unwrap_or("").to_string(), ..Default::default() };
        let inner = (w - STEP_TEXT - 6.0).max(20.0);
        let h = if error.is_some() {
            text::wrap(m, &d.error, BODY, Weight::Regular, inner, &mut d.msg);
            d.msg.truncate(DETAIL_LINES);
            d.msg.len() as f32 * theme::line(BODY_LINE)
        } else {
            d.kv.layout(m, fields.into_iter().take(DETAIL_FIELDS), inner, 0.0)
        };
        d.height = if h > 0.0 { (h + 8.0).round() } else { 0.0 };
        d
    }

    /// Paints them under a step's row, in the row's width `w`.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32) {
        if self.height <= 0.0 || !cv.visible(x, y, w, self.height) {
            return;
        }
        let fg = theme::current().color("palette.text");
        let x = x + STEP_TEXT;
        if self.msg.is_empty() {
            self.kv.paint(cv, text, x, y, (w - STEP_TEXT - 6.0).max(20.0), |_| 0.0, |_| fg);
            return;
        }
        let mut by = y;
        for &(a, b) in &self.msg {
            if let Some(s) = self.error.get(a..b) {
                text.draw(cv, s.trim_end(), x, (by + theme::line(BODY_LINE) / 2.0 + BODY * 0.36).round(), BODY, Weight::Regular, fg);
            }
            by += theme::line(BODY_LINE);
        }
    }
}

/// Something the assistant made, changed or removed: one row in the color of its app,
/// that opens it.
#[derive(Clone, Copy, Debug)]
pub struct ResultRow<'a> {
    /// The strip at its left.
    pub color: Color,
    /// What it is ("Shopping"); `label` alone when it has no name.
    pub title: &'a str,
    /// "Notes · Created"
    pub label: &'a str,
    pub repeat: u32,
    pub can_open: bool,
}

/// Draws a [`ResultRow`] in `r` (`RESULT_H` tall); the whole row is the target.
pub fn result_row(cv: &mut Canvas, text: &mut Text, r: R, spec: &ResultRow, hover: f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    th_card(cv, r);
    access::add(cv, r, || {
        let i = Info::button(&spoken(spec.label, spec.title, None));
        if spec.can_open { i.icon("ui/chevron-right") } else { i }
    });
    let cy = r.1 + r.3 / 2.0;
    let mut right = r.0 + r.2 - PAD_X;
    if spec.can_open {
        crate::widgets::highlight(cv, r, th.round(14.0), 0.06, hover);
        icon::draw(cv, "ui/chevron-right", right - 8.0, cy, 16.0, th.color("palette.text"));
        right -= 30.0;
    }
    right = times(cv, text, spec.repeat, right, cy);
    fill_rrect(cv, r.0 + PAD_X, cy - 16.0, 5.0, 32.0, 2.5, spec.color);
    let x = r.0 + PAD_X + 5.0 + 12.0;
    let room = (right - x).max(0.0);
    let (title, small) = if spec.title.is_empty() { (spec.label, "") } else { (spec.title, spec.label) };
    let fg = th.color("palette.text");
    if small.is_empty() {
        text.draw_fit(cv, title, x, (cy + SAID * 0.36).round(), SAID, Weight::Medium, fg, room);
        return;
    }
    text.draw_fit(cv, title, x, baseline(r.1 + 10.5, SAID_LINE, SAID), SAID, Weight::Medium, fg, room);
    text.draw_fit(cv, small, x, baseline(r.1 + 34.5, 20.0, 12.0), 12.0, Weight::Regular, th.color("palette.muted"), room);
}

/// A result with a picture: an album, a photo, a screenshot.
#[derive(Clone, Copy)]
pub struct PictureRow<'a> {
    /// Made for the row's size with [`crate::backdrop::Fade::None`] and [`PICTURE_R`].
    pub picture: Option<&'a Backdrop>,
    pub title: &'a str,
    pub small: &'a str,
    /// The button at its right by catalog name (`ui/play`); empty: none.
    pub icon: &'a str,
}

/// Where the button of a [`PictureRow`] in `r` is.
pub fn picture_button(r: R) -> R {
    (r.0 + r.2 - 15.0 - KEY_SMALL, r.1 + r.3 - 13.0 - KEY_SMALL, KEY_SMALL, KEY_SMALL)
}

/// Draws a [`PictureRow`] in `r` ([`PICTURE_H`] tall): the picture, a dark veil from the
/// left in its own hue for the texts, and the button. `hover`: the row, the button.
pub fn picture_row(cv: &mut Canvas, text: &mut Text, r: R, spec: &PictureRow, hover: [f32; 2]) {
    if !cv.visible(r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 8.0) {
        return;
    }
    access::add(cv, r, || Info::button(&spoken(spec.title, spec.small, None)));
    let radius = PICTURE_R;
    let deep = match spec.picture {
        Some(p) if !crate::tint::grey() => oklch(0.24, 0.06, to_oklch(p.tones.accent).2),
        _ => rgba(24, 24, 24, 1.0),
    };
    match spec.picture {
        Some(p) => {
            p.paint(cv, r);
            let plain = crate::tint::grey();
            let veil = |a: f32| fade(deep, a);
            let stops = if plain { vec![GradientStop::new(0.0, veil(0.6)), GradientStop::new(1.0, veil(0.6))] } else { vec![GradientStop::new(0.0, veil(0.95)), GradientStop::new(0.8, veil(0.1)), GradientStop::new(1.0, veil(0.1))] };
            let along = LinearGradient::new(Point::from_xy(r.0, 0.0), Point::from_xy(r.0 + r.2, 0.0), stops, SpreadMode::Pad, Transform::identity());
            if let (Some(shader), Some(path)) = (along, rrect_path(r.0, r.1, r.2, r.3, radius)) {
                cv.fill_path(&path, &Paint { shader, anti_alias: true, ..Paint::default() }, FillRule::Winding, Transform::identity(), None);
            }
        }
        None => fill_rrect(cv, r.0, r.1, r.2, r.3, radius, deep),
    }
    let _parts = access::quiet(cv);
    crate::widgets::highlight(cv, r, radius, 0.06, hover[0]);
    let x = r.0 + 15.0;
    let mut room = r.2 - 30.0;
    if !spec.icon.is_empty() {
        room -= KEY_SMALL + 12.0;
        let b = picture_button(r);
        let more = 1.0 * hover[1];
        // White on every picture, in a light theme too.
        let ink = rgba(0x16, 0x18, 0x1f, 1.0);
        crate::canvas::soft_shadow(cv, (b.0, b.1, b.2, b.3, b.2 / 2.0), 8.0, 3.0, rgba(0, 0, 0, 0.25));
        crate::canvas::fill_circle(cv, b.0 + b.2 / 2.0, b.1 + b.3 / 2.0, b.2 / 2.0 + more, Color::WHITE);
        if spec.icon == "ui/play" {
            crate::button::play_solid(cv, b.0 + b.2 / 2.0, b.1 + b.3 / 2.0, 16.0, ink);
        } else {
            IconButton::new(spec.icon).size(20.0).color(ink).paint(cv, b, 0.0);
        }
    }
    let foot = r.1 + r.3;
    let small = if spec.small.is_empty() { 0.0 } else { 20.0 };
    text.draw_fit(cv, spec.title, x, baseline(foot - 13.0 - small - 27.0, 25.0, 17.0), 17.0, Weight::Bold, Color::WHITE, room);
    if small > 0.0 {
        text.draw_fit(cv, spec.small, x, baseline(foot - 13.0 - 21.0, 20.0, 12.0), 12.0, Weight::Regular, fade(Color::WHITE, 0.8), room);
    }
}

// ---------- the cards that wait for the user ----------

/// One choice of an ask card: a button (a question's options) or a row (a
/// choice card, with an optional hint and badge; a disabled one is faint).
#[derive(Clone, Copy, Debug)]
pub struct AskOption<'a> {
    pub label: &'a str,
    pub hint: &'a str,
    pub badge: &'a str,
    pub enabled: bool,
}

/// What an ask card shows: an approval ("Allow this action?" with the exact
/// call), a question, a plan or a choice (LiteAura's `askCards.js` kinds).
#[derive(Clone, Copy, Debug)]
pub struct AskSpec<'a> {
    /// A question as the assistant would write it: no card and no head, the text of the
    /// conversation and its options as chips, the first one in the accent.
    pub plain: bool,
    /// The head icon: `ui/shield` for an approval, `ui/message-circle`,
    /// `ui/list-ordered`, `ui/puzzle`.
    pub icon: &'a str,
    pub title: &'a str,
    /// A paragraph under the head.
    pub text: &'a str,
    /// The exact call, in a monospace block (an approval).
    pub code: &'a str,
    /// A plan's numbered steps.
    pub steps: &'a [String],
    /// Options: buttons (`rows` false) or full rows (a choice).
    pub options: &'a [AskOption<'a>],
    pub rows: bool,
    /// Room for a one-line text field (the app owns and paints the field).
    pub field: bool,
    /// The action buttons, right-aligned at the bottom, primary last.
    pub buttons: &'a [(&'a str, ButtonKind)],
    /// Answered: the card is inert, the head shows the outcome with a check
    /// (`true`) or a cross; no options, field or buttons.
    pub outcome: Option<(&'a str, bool)>,
}

/// A laid-out ask card, rectangles relative to its corner.
#[derive(Debug, Default)]
pub struct AskView {
    pub height: f32,
    pub width: f32,
    pub buttons: Vec<R>,
    pub options: Vec<R>,
    pub field: Option<R>,
    text_lines: Vec<(usize, usize)>,
    code_lines: Vec<(usize, usize)>,
    step_lines: Vec<Vec<(usize, usize)>>,
    option_lines: Vec<Vec<(usize, usize)>>,
    y_text: f32,
    /// The answer given to a plain question, as a chip.
    given: Option<R>,
    y_code: f32,
    code_h: f32,
    y_steps: f32,
}

/// Height of the text field an ask card leaves room for.
pub const FIELD_H: f32 = 40.0;

/// Text size and line height of a card's text; of a plain question the conversation's.
fn said(plain: bool) -> (f32, f32) {
    if plain { (SAID, SAID_LINE) } else { (BODY, BODY_LINE) }
}

/// Breaks the lines wider than `max` between characters: code has words longer
/// than a line (ids, JSON).
fn break_wide(m: &impl Metrics, s: &str, size: f32, w: Weight, max: f32, lines: &mut Vec<(usize, usize)>) {
    if lines.iter().all(|&(a, b)| m.width(&s[a..b], size, w) <= max) {
        return;
    }
    let mut out = Vec::with_capacity(lines.len() + 4);
    for &(a, b) in lines.iter() {
        let (mut start, mut lw) = (a, 0.0);
        for (i, ch) in crate::emoji::pieces(&s[a..b]) {
            let cw = m.piece(ch, size, w);
            if lw + cw > max && a + i > start {
                out.push((start, a + i));
                (start, lw) = (a + i, 0.0);
            }
            lw += cw;
        }
        out.push((start, b));
    }
    *lines = out;
}

impl AskView {
    pub fn layout(&mut self, m: &impl Metrics, spec: &AskSpec, w: f32) -> f32 {
        let (px, py) = if spec.plain { (0.0, 0.0) } else { (PAD_X, PAD_Y) };
        let (size, line) = said(spec.plain);
        let inner = (w - 2.0 * px).max(40.0);
        let mut y = if spec.plain { -6.0 } else { py + HEAD_H };
        self.given = None;
        self.buttons.clear();
        self.options.clear();
        self.field = None;
        self.text_lines.clear();
        self.code_lines.clear();
        self.y_text = y + 6.0;
        if !spec.text.is_empty() {
            text::wrap(m, spec.text, size, Weight::Regular, inner, &mut self.text_lines);
            y += 6.0 + self.text_lines.len() as f32 * theme::line(line);
        }
        self.y_code = y + 6.0;
        self.code_h = 0.0;
        if !spec.code.is_empty() {
            text::wrap(m, spec.code, CODE, Weight::Mono, inner - 18.0, &mut self.code_lines);
            break_wide(m, spec.code, CODE, Weight::Mono, inner - 18.0, &mut self.code_lines);
            if self.code_lines.len() > CODE_MAX_LINES {
                self.code_lines.truncate(CODE_MAX_LINES);
            }
            self.code_h = self.code_lines.len() as f32 * theme::line(CODE_LINE) + 12.0;
            y += 6.0 + self.code_h;
        }
        self.y_steps = y + 6.0;
        self.step_lines.resize_with(spec.steps.len(), Vec::new);
        self.step_lines.truncate(spec.steps.len());
        if !spec.steps.is_empty() {
            y += 6.0;
            for (i, s) in spec.steps.iter().enumerate() {
                text::wrap(m, s, BODY, Weight::Regular, inner - 22.0, &mut self.step_lines[i]);
                y += self.step_lines[i].len().max(1) as f32 * theme::line(BODY_LINE);
            }
        }
        let waiting = spec.outcome.is_none();
        if let Some((label, _)) = spec.outcome.filter(|o| spec.plain && !o.0.is_empty()) {
            let cw = (m.width(label, BTN_TEXT, Weight::Medium) + 28.0).ceil().min(inner);
            self.given = Some((0.0, y + 10.0, cw, CHIP_H));
            y += 10.0 + CHIP_H;
        }
        self.option_lines.resize_with(spec.options.len(), Vec::new);
        self.option_lines.truncate(spec.options.len());
        if waiting && !spec.options.is_empty() {
            if spec.rows {
                for (i, o) in spec.options.iter().enumerate() {
                    let lines = &mut self.option_lines[i];
                    lines.clear();
                    if !o.hint.is_empty() {
                        text::wrap(m, o.hint, 12.5, Weight::Regular, inner - 24.0, lines);
                    }
                    let h = OPTION_H + lines.len() as f32 * 18.0;
                    self.options.push((px, y + GAP, inner, h));
                    y += GAP + h;
                }
            } else {
                let widths = spec.options.iter().map(|o| (m.width(o.label, BTN_TEXT, Weight::Medium) + 28.0).ceil());
                y = data::flow(widths, px, y + 10.0, inner, CHIP_H, CHIP_GAP, &mut self.options);
            }
        }
        if waiting && spec.field {
            // A plain question has its Send beside the field.
            let beside = spec.buttons.first().filter(|_| spec.plain).map(|(label, kind)| Button::new(label, *kind).size(BTN_TEXT).width(m).min(inner / 2.0));
            let fw = inner - beside.map_or(0.0, |b| b + GAP);
            self.field = Some((px, y + 10.0, fw, FIELD_H));
            if let Some(bw) = beside {
                self.buttons.push((px + inner - bw, y + 10.0, bw, FIELD_H));
            }
            y += 10.0 + FIELD_H;
        }
        if waiting && !spec.buttons.is_empty() && self.buttons.is_empty() {
            let mut right = px + inner;
            let mut rects: Vec<R> = Vec::with_capacity(spec.buttons.len());
            let mut row_y = y + 12.0;
            for (label, kind) in spec.buttons.iter().rev() {
                let bw = Button::new(label, *kind).size(BTN_TEXT).width(m).min(inner);
                if right - bw < px && right < px + inner {
                    right = px + inner;
                    row_y += BTN_H + GAP;
                }
                rects.push((right - bw, row_y, bw, BTN_H));
                right -= bw + GAP;
            }
            rects.reverse();
            self.buttons = rects;
            y = row_y + BTN_H;
        }
        self.height = (y + py).round();
        self.width = w;
        self.height
    }

    /// The head of a card: its icon, its title and, once answered, the outcome.
    fn head(&self, cv: &mut Canvas, text: &mut Text, (x, y): (f32, f32), spec: &AskSpec) {
        let th = theme::current();
        let muted = th.color("chat.card_label");
        let cy = y + PAD_Y + HEAD_H / 2.0;
        icon::draw(cv, spec.icon, x + PAD_X + 8.0, cy, 16.0, muted);
        let mut right = x + self.width - PAD_X;
        if let Some((label, ok)) = spec.outcome {
            icon::draw(cv, if ok { "ui/check" } else { "ui/close" }, right - 8.0, cy, 16.0, th.color(if ok { "chat.ok" } else { "palette.danger" }));
            right -= 23.0;
            let lw = text.width(label, LABEL, Weight::Regular).min(right - x - 120.0).max(0.0);
            if lw > 0.0 {
                text.draw_fit(cv, label, right - lw, (cy + LABEL * 0.36).round(), LABEL, Weight::Regular, muted, lw + 1.0);
                right -= lw + 8.0;
            }
        }
        let lx = x + PAD_X + 25.0;
        text.draw_fit(cv, spec.title, lx, (cy + BODY * 0.36).round(), BODY, Weight::Medium, th.color("palette.text"), right - lx);
    }

    /// Paints the card at (`x`, `y`). `hover(kind, i)`: kind 0 a button, 1 an option.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, x: f32, y: f32, spec: &AskSpec, hover: impl Fn(u8, usize) -> f32) {
        let r = (x, y, self.width, self.height);
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = theme::current();
        let muted = th.color("chat.card_label");
        let fg = th.color("palette.text");
        let px = if spec.plain { 0.0 } else { PAD_X };
        if !spec.plain {
            th_card(cv, r);
            self.head(cv, text, (x, y), spec);
        }
        let (size, line) = said(spec.plain);
        let mut ty = y + self.y_text;
        for &(a, b) in &self.text_lines {
            if let Some(s) = spec.text.get(a..b) {
                text.draw(cv, s.trim_end(), x + px, baseline(ty, theme::line(line), size), size, Weight::Regular, fg);
            }
            ty += theme::line(line);
        }
        if let (Some(g), Some((label, _))) = (self.given, spec.outcome) {
            data::chip(cv, text, (x + g.0, y + g.1, g.2, g.3), label, None, true, 0.0, None);
        }
        if self.code_h > 0.0 {
            let cr = (x + PAD_X, y + self.y_code, self.width - 2.0 * PAD_X, self.code_h);
            fill_rrect(cv, cr.0, cr.1, cr.2, cr.3, th.round(11.0), th.color("chat.code"));
            let mut cy2 = cr.1 + 6.0;
            for &(a, b) in &self.code_lines {
                if let Some(s) = spec.code.get(a..b) {
                    text.draw(cv, s.trim_end_matches('\n'), cr.0 + 9.0, (cy2 + theme::line(CODE_LINE) / 2.0 + CODE * 0.36).round(), CODE, Weight::Mono, fg);
                }
                cy2 += theme::line(CODE_LINE);
            }
        }
        let mut sy = y + self.y_steps;
        for (i, s) in spec.steps.iter().enumerate() {
            let num = format!("{}.", i + 1);
            let base = (sy + theme::line(BODY_LINE) / 2.0 + BODY * 0.36).round();
            text.draw(cv, &num, x + PAD_X, base, BODY, Weight::Medium, muted);
            for (k, &(a, b)) in self.step_lines.get(i).map(|v| v.as_slice()).unwrap_or(&[]).iter().enumerate() {
                if let Some(t) = s.get(a..b) {
                    text.draw(cv, t.trim_end(), x + PAD_X + 22.0, base + k as f32 * theme::line(BODY_LINE), BODY, Weight::Regular, fg);
                }
            }
            sy += self.step_lines.get(i).map(|v| v.len().max(1)).unwrap_or(1) as f32 * theme::line(BODY_LINE);
        }
        for (i, o) in self.options.iter().enumerate() {
            let Some(opt) = spec.options.get(i) else { continue };
            let orr = (x + o.0, y + o.1, o.2, o.3);
            if spec.rows {
                let h = if opt.enabled { hover(1, i) } else { 0.0 };
                fill_rrect(cv, orr.0, orr.1, orr.2, orr.3, th.round(11.0), th.color("palette.soft"));
                access::add(cv, orr, || Info::new(Role::Row, "").disabled(!opt.enabled));
                crate::widgets::highlight(cv, orr, th.round(11.0), 0.08, h);
                let col = if opt.enabled { fg } else { th.color("palette.faint") };
                let mut bright = orr.0 + orr.2 - 12.0;
                if !opt.badge.is_empty() {
                    let bw = text.width(opt.badge, 10.5, Weight::Medium) + 12.0;
                    let br = (bright - bw, orr.1 + OPTION_H / 2.0 - 9.0, bw, 18.0);
                    fill_rrect(cv, br.0, br.1, br.2, br.3, 9.0, th.color("control.accent_soft"));
                    text.draw_center(cv, opt.badge, br.0 + bw / 2.0, (br.1 + 9.0 + 10.5 * 0.36).round(), 10.5, Weight::Medium, col);
                    bright = br.0 - 6.0;
                }
                text.draw_fit(cv, opt.label, orr.0 + 12.0, (orr.1 + OPTION_H / 2.0 + BODY * 0.36).round(), BODY, Weight::Medium, col, bright - orr.0 - 12.0);
                let mut hy = orr.1 + OPTION_H - 8.0;
                for &(a, b) in self.option_lines.get(i).map(|v| v.as_slice()).unwrap_or(&[]) {
                    if let Some(t) = opt.hint.get(a..b) {
                        text.draw(cv, t.trim_end(), orr.0 + 12.0, (hy + 9.0 + 12.5 * 0.36).round(), 12.5, Weight::Regular, th.color("palette.muted"));
                    }
                    hy += 18.0;
                }
            } else {
                data::chip(cv, text, orr, opt.label, None, spec.plain && i == 0, if opt.enabled { hover(1, i) } else { 0.0 }, None);
            }
        }
        for (i, b) in self.buttons.iter().enumerate() {
            let Some((label, kind)) = spec.buttons.get(i) else { continue };
            Button::new(label, *kind).size(BTN_TEXT).paint(cv, text, (x + b.0, y + b.1, b.2, b.3), hover(0, i));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _c: char, size: f32, _w: Weight) -> f32 {
            size * 0.5
        }
    }

    #[test]
    fn long_code_words_break_between_characters() {
        // 6 px a character, 60 px a line: ten characters.
        let s = "delete {\"id\":\"0123456789abcdef\"}";
        let mut lines = Vec::new();
        text::wrap(&Fixed, s, 12.0, Weight::Mono, 60.0, &mut lines);
        break_wide(&Fixed, s, 12.0, Weight::Mono, 60.0, &mut lines);
        assert!(lines.iter().all(|&(a, b)| b - a <= 10));
        assert_eq!(lines.iter().map(|&(a, b)| &s[a..b]).collect::<String>().replace(' ', ""), s.replace(' ', ""));
    }

    #[test]
    fn step_details_grow_with_their_fields_and_error() {
        let none = StepDetails::layout(&Fixed, None, std::iter::empty(), 300.0);
        assert_eq!(none.height, 0.0);
        let one = StepDetails::layout(&Fixed, None, [("title", "Milk")], 300.0);
        let two = StepDetails::layout(&Fixed, None, [("title", "Milk"), ("tags", "shop")], 300.0);
        assert!(two.height > one.height && one.height > 0.0);
        // A long list and a long error stay within a few lines.
        let many = |n: usize| StepDetails::layout(&Fixed, None, (0..n).map(|_| ("a", "1")), 300.0).height;
        assert_eq!(many(DETAIL_FIELDS), many(DETAIL_FIELDS + 20));
        let e = StepDetails::layout(&Fixed, Some(&"no such page ".repeat(400)), std::iter::empty(), 300.0);
        assert_eq!(e.height, (DETAIL_LINES as f32 * theme::line(BODY_LINE) + 8.0).round());
        assert_eq!(spoken("PDF · Read", "Report", Some("Failed")), "PDF · Read, Report, Failed");
    }

    #[test]
    fn ask_card_places_its_controls_and_goes_inert_when_answered() {
        let buttons = [("Deny", ButtonKind::Ghost), ("Allow for this chat", ButtonKind::Secondary), ("Allow", ButtonKind::Primary)];
        let mut spec = AskSpec {
            plain: false,
            icon: "ui/shield",
            title: "Allow this action?",
            text: "",
            code: "notes_delete {\"note_id\":\"Milk\"}",
            steps: &[],
            options: &[],
            rows: false,
            field: false,
            buttons: &buttons,
            outcome: None,
        };
        let mut v = AskView::default();
        let h = v.layout(&Fixed, &spec, 372.0);
        assert_eq!(v.buttons.len(), 3);
        // Primary last, at the right edge.
        assert!(v.buttons[2].0 > v.buttons[1].0 && v.buttons[1].0 > v.buttons[0].0);
        assert!((v.buttons[2].0 + v.buttons[2].2 - (372.0 - PAD_X)).abs() < 0.01);
        spec.outcome = Some(("Allowed", true));
        let h2 = v.layout(&Fixed, &spec, 372.0);
        assert!(h2 < h && v.buttons.is_empty());
        let opts = [AskOption { label: "Red", hint: "", badge: "", enabled: true }, AskOption { label: "Blue", hint: "", badge: "", enabled: true }];
        let q = AskSpec { icon: "ui/message-circle", title: "Question", text: "Which color?", code: "", options: &opts, field: true, buttons: &[("Send", ButtonKind::Primary)], outcome: None, ..spec };
        v.layout(&Fixed, &q, 320.0);
        assert_eq!(v.options.len(), 2);
        assert!(v.field.is_some_and(|f| f.1 > v.options[0].1));
        // Plain: nothing around it, Send beside the field; the answer stays as a chip.
        let q = AskSpec { plain: true, ..q };
        v.layout(&Fixed, &q, 320.0);
        assert_eq!((v.options[0].0, v.options[0].3), (0.0, CHIP_H));
        assert_eq!(v.buttons[0].1, v.field.unwrap().1);
        v.layout(&Fixed, &AskSpec { outcome: Some(("Red", true)), ..q }, 320.0);
        assert!(v.given.is_some() && v.options.is_empty() && v.field.is_none());
    }
}
