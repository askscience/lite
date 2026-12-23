//! The parts of an assistant's chat, after LiteAura's text chat (`textInput.js`,
//! `toolCards.js`, `askCards.js`, `chatModel.js`): the pending row (a spinner
//! and one status line), the folded thinking, the tool card, the cards that wait
//! for the user (an approval, a question, a plan, a choice), the "stopped" mark
//! of an answer and the context gauge.
//!
//! Like every control, they hold no words: titles, labels and button captions
//! come from the app. Each card is laid out once into a small view struct
//! (`ToolCardView`, `AskView`) that keeps its line breaks and the rectangles the
//! app hit-tests, relative to the card's corner; painting reuses it.

use resvg::tiny_skia::{LineCap, PathBuilder, Stroke, Transform};

use crate::access::{self, Info, Role};
use crate::button::{Button, ButtonKind};
use crate::canvas::{fill_rect, fill_ring, fill_rrect, paint, Canvas};
use crate::chart::Tone;
use crate::data::KeyValue;
use crate::geom::R;
use crate::icon;
use crate::text::{self, Metrics, Text, Weight};
use crate::theme;

/// Padding inside a card: LiteAura's 12 x 10.
pub const PAD_X: f32 = 12.0;
pub const PAD_Y: f32 = 10.0;
/// Height of a card's head row (icon, label, buttons).
pub const HEAD_H: f32 = 20.0;
/// Text size of a card's label and of its body.
pub const LABEL: f32 = 12.0;
pub const BODY: f32 = 13.0;
pub const BODY_LINE: f32 = 18.0;
/// The pending row: a 16 px spinner and its line.
pub const PENDING_H: f32 = 22.0;
/// Head of the thinking fold.
pub const FOLD_H: f32 = 22.0;
pub const FOLD_TEXT: f32 = 12.0;
pub const FOLD_LINE: f32 = 17.0;
/// Small buttons of the cards (LiteAura's compact peers: 11.5 px text).
const BTN_H: f32 = 28.0;
const BTN_TEXT: f32 = 12.0;
const GAP: f32 = 8.0;
const CODE: f32 = 11.5;
const CODE_LINE: f32 = 16.0;
const CODE_MAX_LINES: usize = 6;
const OPTION_H: f32 = 34.0;

fn th_card(cv: &mut Canvas, r: R, error: bool) {
    let th = theme::current();
    let radius = th.num("style.control_radius").max(10.0);
    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, th.color("chat.card_edge"));
    let body = th.color(if error { "chat.card_error" } else { "chat.card" });
    fill_rrect(cv, r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, (radius - 1.0).max(0.0), body);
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
    text.draw_fit(cv, label, x + 26.0, (cy + 13.0 * 0.36).round(), 13.0, Weight::Regular, th.color("palette.muted"), w - 26.0);
}

/// The head of the thinking fold: a chevron (right when closed, down when open)
/// and its label, muted.
pub fn fold_head(cv: &mut Canvas, text: &mut Text, r: R, label: &str, open: bool, hover: f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    access::add(cv, r, || Info::button(label).on(open));
    crate::widgets::highlight(cv, (r.0 - 4.0, r.1, r.2 + 8.0, r.3), 6.0, 0.05, hover);
    let col = th.color("palette.muted");
    let cy = r.1 + r.3 / 2.0;
    let chevron = if open { crate::icons::chevron_down } else { crate::icons::chevron_right };
    chevron(cv, r.0 + 6.0, cy, 12.0, col);
    icon::draw(cv, "ui/brain", r.0 + 22.0, cy, 13.0, col);
    text.draw_fit(cv, label, r.0 + 34.0, (cy + FOLD_TEXT * 0.36).round(), FOLD_TEXT, Weight::Regular, col, r.2 - 34.0);
}

/// The body of an open thinking fold: a hairline at the left and the trace,
/// plain, in `lines` (from [`text::wrap`] at `FOLD_TEXT`, width `r.2 - 10`).
pub fn fold_body(cv: &mut Canvas, text: &mut Text, r: R, body: &str, lines: &[(usize, usize)]) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    fill_rect(cv, r.0 + 1.0, r.1, 1.0, r.3, th.color("chat.card_edge"));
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
                    text.draw(cv, s, r.0 + 11.0, (y + theme::line(FOLD_LINE) / 2.0 + FOLD_TEXT * 0.36).round(), FOLD_TEXT, Weight::Regular, col);
                }
            }
        }
        y += theme::line(FOLD_LINE);
    }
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

// ---------- the tool card ----------

/// What a tool card shows (LiteAura's generic and error cards).
#[derive(Clone, Copy, Debug)]
pub struct ToolCardSpec<'a> {
    /// A catalog icon name (`apps/notes`), drawn at 14 px.
    pub icon: &'a str,
    /// The label, "Notes · Created".
    pub label: &'a str,
    /// Identical calls folded into this card: a "×N" badge when above 1.
    pub repeat: u32,
    /// Show the ↗ button that opens the tool's window.
    pub can_open: bool,
    /// A failed call: the message, on the error tint.
    pub error: Option<&'a str>,
}

/// A laid-out tool card: its height and the open button, relative to its corner.
#[derive(Debug, Default)]
pub struct ToolCardView {
    pub height: f32,
    pub width: f32,
    pub open: Option<R>,
    kv: KeyValue,
    msg: Vec<(usize, usize)>,
}

impl ToolCardView {
    /// Lays the card out `w` wide with its key/value `fields` (at most four are
    /// shown, as in LiteAura). Returns the height.
    pub fn layout<'a>(&mut self, m: &impl Metrics, spec: &ToolCardSpec, fields: impl IntoIterator<Item = (&'a str, &'a str)>, w: f32) -> f32 {
        let inner = (w - 2.0 * PAD_X).max(20.0);
        let mut h = PAD_Y + HEAD_H;
        self.msg.clear();
        if let Some(e) = spec.error {
            text::wrap(m, e, BODY, Weight::Regular, inner, &mut self.msg);
            self.msg.truncate(6);
            self.kv.layout(m, std::iter::empty(), inner, 0.0);
            if !self.msg.is_empty() {
                h += 6.0 + self.msg.len() as f32 * theme::line(BODY_LINE);
            }
        } else {
            let kh = self.kv.layout(m, fields.into_iter().take(4), inner, 0.0);
            if kh > 0.0 {
                h += 6.0 + kh;
            }
        }
        h += PAD_Y;
        self.open = spec.can_open.then_some((w - PAD_X - 22.0 + 4.0, PAD_Y - 2.0, 22.0, 22.0));
        self.height = h.round();
        self.width = w;
        self.height
    }

    /// Paints the card with its corner at (`x`, `y`); `open_hover` 0..=1.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, x: f32, y: f32, spec: &ToolCardSpec, open_hover: f32) {
        let r = (x, y, self.width, self.height);
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = theme::current();
        th_card(cv, r, spec.error.is_some());
        let muted = th.color("chat.card_label");
        let cy = y + PAD_Y + HEAD_H / 2.0;
        let icon_c = if spec.error.is_some() { th.color("palette.danger") } else { muted };
        if !icon::draw(cv, spec.icon, x + PAD_X + 7.0, cy, 14.0, icon_c) {
            icon::draw(cv, "ui/puzzle", x + PAD_X + 7.0, cy, 14.0, icon_c);
        }
        let mut right = x + self.width - PAD_X;
        if let Some(o) = self.open {
            let (ox, oy) = (x + o.0 + o.2 / 2.0, y + o.1 + o.3 / 2.0);
            access::add(cv, (x + o.0, y + o.1, o.2, o.3), || Info::button("").icon("ui/arrow-up"));
            crate::widgets::highlight(cv, (x + o.0, y + o.1, o.2, o.3), 6.0, 0.1, open_hover);
            icon::draw(cv, "ui/arrow-up", ox, oy, 12.0, if open_hover > 0.5 { th.color("palette.text") } else { muted });
            right = x + o.0 - 4.0;
        }
        if spec.repeat > 1 {
            let badge = format!("×{}", spec.repeat);
            let bw = text.width(&badge, 11.0, Weight::Medium) + 10.0;
            let br = (right - bw, cy - 9.0, bw, 18.0);
            fill_rrect(cv, br.0, br.1, br.2, br.3, 9.0, th.color("chat.card_edge"));
            text.draw_center(cv, &badge, br.0 + bw / 2.0, (cy + 11.0 * 0.36).round(), 11.0, Weight::Medium, muted);
            right = br.0 - 6.0;
        }
        let lx = x + PAD_X + 21.0;
        text.draw_fit(cv, spec.label, lx, (cy + LABEL * 0.36).round(), LABEL, Weight::Mono, muted, right - lx);
        let top = y + PAD_Y + HEAD_H + 6.0;
        if let Some(e) = spec.error {
            let mut by = top;
            for &(a, b) in &self.msg {
                if let Some(s) = e.get(a..b) {
                    text.draw(cv, s.trim_end(), x + PAD_X, (by + theme::line(BODY_LINE) / 2.0 + BODY * 0.36).round(), BODY, Weight::Regular, th.color("palette.text"));
                }
                by += theme::line(BODY_LINE);
            }
        } else if !self.kv.rows.is_empty() {
            let fg = th.color("palette.text");
            self.kv.paint(cv, text, x + PAD_X, top, self.width - 2.0 * PAD_X, |_| 0.0, |_| fg);
        }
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
    y_code: f32,
    code_h: f32,
    y_steps: f32,
}

/// Height of the text field an ask card leaves room for.
pub const FIELD_H: f32 = 34.0;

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
        let inner = (w - 2.0 * PAD_X).max(40.0);
        let mut y = PAD_Y + HEAD_H;
        self.buttons.clear();
        self.options.clear();
        self.field = None;
        self.text_lines.clear();
        self.code_lines.clear();
        self.y_text = y + 6.0;
        if !spec.text.is_empty() {
            text::wrap(m, spec.text, BODY, Weight::Regular, inner, &mut self.text_lines);
            y += 6.0 + self.text_lines.len() as f32 * theme::line(BODY_LINE);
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
        self.option_lines.resize_with(spec.options.len(), Vec::new);
        self.option_lines.truncate(spec.options.len());
        if waiting && !spec.options.is_empty() {
            if spec.rows {
                for (i, o) in spec.options.iter().enumerate() {
                    let lines = &mut self.option_lines[i];
                    lines.clear();
                    if !o.hint.is_empty() {
                        text::wrap(m, o.hint, 12.0, Weight::Regular, inner - 20.0, lines);
                    }
                    let h = OPTION_H + lines.len() as f32 * 16.0;
                    self.options.push((PAD_X, y + GAP, inner, h));
                    y += GAP + h;
                }
            } else {
                // Buttons that wrap into rows, left-aligned.
                let (mut x, mut row_y) = (PAD_X, y + GAP);
                for o in spec.options {
                    let bw = Button::new(o.label, ButtonKind::Secondary).size(BTN_TEXT).width(m).min(inner);
                    if x > PAD_X && x + bw > PAD_X + inner {
                        x = PAD_X;
                        row_y += BTN_H + 6.0;
                    }
                    self.options.push((x, row_y, bw, BTN_H));
                    x += bw + 6.0;
                }
                y = row_y + BTN_H;
            }
        }
        if waiting && spec.field {
            self.field = Some((PAD_X, y + GAP, inner, FIELD_H));
            y += GAP + FIELD_H;
        }
        if waiting && !spec.buttons.is_empty() {
            let by = y + GAP;
            let mut right = PAD_X + inner;
            let mut rects: Vec<R> = Vec::with_capacity(spec.buttons.len());
            let mut row_y = by;
            for (label, kind) in spec.buttons.iter().rev() {
                let bw = Button::new(label, *kind).size(BTN_TEXT).width(m).min(inner);
                if right - bw < PAD_X && right < PAD_X + inner {
                    right = PAD_X + inner;
                    row_y += BTN_H + 6.0;
                }
                rects.push((right - bw, row_y, bw, BTN_H));
                right -= bw + 4.0;
            }
            rects.reverse();
            self.buttons = rects;
            y = row_y + BTN_H;
        }
        self.height = (y + PAD_Y).round();
        self.width = w;
        self.height
    }

    /// Paints the card at (`x`, `y`). `hover(kind, i)`: kind 0 a button, 1 an option.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, x: f32, y: f32, spec: &AskSpec, hover: impl Fn(u8, usize) -> f32) {
        let r = (x, y, self.width, self.height);
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = theme::current();
        th_card(cv, r, false);
        let muted = th.color("chat.card_label");
        let fg = th.color("palette.text");
        let cy = y + PAD_Y + HEAD_H / 2.0;
        icon::draw(cv, spec.icon, x + PAD_X + 7.0, cy, 14.0, muted);
        let mut right = x + self.width - PAD_X;
        if let Some((label, ok)) = spec.outcome {
            // LiteAura's outcome mark: a small ring with a check or a cross.
            let col = th.color(if ok { "chat.ok" } else { "palette.danger" });
            let (mx, my) = (right - 8.5, cy);
            fill_ring(cv, (mx - 8.5, my - 8.5, 17.0, 17.0, 8.5), (mx - 7.5, my - 7.5, 15.0, 15.0, 7.5), col);
            icon::draw(cv, if ok { "ui/check" } else { "ui/close" }, mx, my, 10.0, col);
            right -= 23.0;
            let lw = text.width(label, LABEL, Weight::Regular).min(right - x - 120.0).max(0.0);
            if lw > 0.0 {
                text.draw_fit(cv, label, right - lw, (cy + LABEL * 0.36).round(), LABEL, Weight::Regular, muted, lw);
                right -= lw + 8.0;
            }
        }
        let lx = x + PAD_X + 21.0;
        text.draw_fit(cv, spec.title, lx, (cy + LABEL * 0.36).round(), LABEL, Weight::Medium, fg, right - lx);
        let mut ty = y + self.y_text;
        for &(a, b) in &self.text_lines {
            if let Some(s) = spec.text.get(a..b) {
                text.draw(cv, s.trim_end(), x + PAD_X, (ty + theme::line(BODY_LINE) / 2.0 + BODY * 0.36).round(), BODY, Weight::Regular, fg);
            }
            ty += theme::line(BODY_LINE);
        }
        if self.code_h > 0.0 {
            let cr = (x + PAD_X, y + self.y_code, self.width - 2.0 * PAD_X, self.code_h);
            fill_rrect(cv, cr.0, cr.1, cr.2, cr.3, 10.0, th.color("chat.card_edge"));
            fill_rrect(cv, cr.0 + 1.0, cr.1 + 1.0, cr.2 - 2.0, cr.3 - 2.0, 9.0, th.color("chat.code"));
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
                fill_rrect(cv, orr.0, orr.1, orr.2, orr.3, 10.0, th.color("chat.card_edge"));
                access::add(cv, orr, || Info::new(Role::Row, "").disabled(!opt.enabled));
                crate::widgets::highlight(cv, orr, 10.0, 0.08, h);
                let col = if opt.enabled { fg } else { th.color("palette.faint") };
                let mut bright = orr.0 + orr.2 - 10.0;
                if !opt.badge.is_empty() {
                    let bw = text.width(opt.badge, 10.5, Weight::Medium) + 12.0;
                    let br = (bright - bw, orr.1 + OPTION_H / 2.0 - 9.0, bw, 18.0);
                    fill_rrect(cv, br.0, br.1, br.2, br.3, 9.0, th.color("control.chip_active"));
                    text.draw_center(cv, opt.badge, br.0 + bw / 2.0, (br.1 + 9.0 + 10.5 * 0.36).round(), 10.5, Weight::Medium, col);
                    bright = br.0 - 6.0;
                }
                text.draw_fit(cv, opt.label, orr.0 + 10.0, (orr.1 + OPTION_H / 2.0 + BODY * 0.36).round(), BODY, Weight::Medium, col, bright - orr.0 - 10.0);
                let mut hy = orr.1 + OPTION_H - 6.0;
                for &(a, b) in self.option_lines.get(i).map(|v| v.as_slice()).unwrap_or(&[]) {
                    if let Some(t) = opt.hint.get(a..b) {
                        text.draw(cv, t.trim_end(), orr.0 + 10.0, (hy + 8.0 + 12.0 * 0.36).round(), 12.0, Weight::Regular, th.color("palette.muted"));
                    }
                    hy += 16.0;
                }
            } else {
                Button::new(opt.label, ButtonKind::Secondary).size(BTN_TEXT).disabled(!opt.enabled).paint(cv, text, orr, hover(1, i));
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
    fn tool_card_grows_with_its_fields_and_error() {
        let spec = ToolCardSpec { icon: "apps/notes", label: "Notes · Created", repeat: 1, can_open: true, error: None };
        let mut v = ToolCardView::default();
        let bare = v.layout(&Fixed, &spec, std::iter::empty(), 300.0);
        assert_eq!(bare, (2.0 * PAD_Y + HEAD_H).round());
        assert!(v.open.is_some());
        let two = v.layout(&Fixed, &spec, [("title", "Milk"), ("tags", "shop")], 300.0);
        assert!(two > bare);
        let five = v.layout(&Fixed, &spec, [("a", "1"), ("b", "2"), ("c", "3"), ("d", "4"), ("e", "5")], 300.0);
        let four = v.layout(&Fixed, &spec, [("a", "1"), ("b", "2"), ("c", "3"), ("d", "4")], 300.0);
        assert_eq!(five, four);
        let err = ToolCardSpec { error: Some("No note is called Milk."), can_open: false, ..spec };
        let e = v.layout(&Fixed, &err, std::iter::empty(), 300.0);
        assert!(e > bare && v.open.is_none());
    }

    #[test]
    fn ask_card_places_its_controls_and_goes_inert_when_answered() {
        let buttons = [("Deny", ButtonKind::Ghost), ("Allow for this chat", ButtonKind::Secondary), ("Allow", ButtonKind::Primary)];
        let mut spec = AskSpec {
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
        let h = v.layout(&Fixed, &spec, 320.0);
        assert_eq!(v.buttons.len(), 3);
        // Primary last, at the right edge.
        assert!(v.buttons[2].0 > v.buttons[1].0 && v.buttons[1].0 > v.buttons[0].0);
        assert!((v.buttons[2].0 + v.buttons[2].2 - (320.0 - PAD_X)).abs() < 0.01);
        spec.outcome = Some(("Allowed", true));
        let h2 = v.layout(&Fixed, &spec, 320.0);
        assert!(h2 < h && v.buttons.is_empty());
        let opts = [AskOption { label: "Red", hint: "", badge: "", enabled: true }, AskOption { label: "Blue", hint: "", badge: "", enabled: true }];
        let q = AskSpec { icon: "ui/message-circle", title: "Question", text: "Which color?", code: "", options: &opts, field: true, buttons: &[("Send", ButtonKind::Primary)], outcome: None, ..spec };
        v.layout(&Fixed, &q, 320.0);
        assert_eq!(v.options.len(), 2);
        assert!(v.field.is_some_and(|f| f.1 > v.options[0].1));
    }
}
