//! lite-calculator: a basic and scientific calculator.
//!
//! Ported from LiteAura's Calculator plugin: the same evaluator (the crate
//! lite-calculator-core, detached from the plugin), the same keys and the same
//! translations (`i18n/`, read with `lite_ui::i18n`). The page shows the expression
//! over the result, a large light figure; while typing, the figure previews the
//! answer, muted, and the angle unit is a small button at its left. The scientific
//! keys and the history are shown from the window's top; a wide window keeps the
//! history beside the keypad.
//!
//! Keyboard: digits and operators type, Enter or = evaluates, Backspace deletes,
//! Delete or Esc clears.

mod expr;
mod history;
mod mcp;

use lite_calculator_core::eval::{evaluate_with, format_number, Angle};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::button::IconButton;
use lite_ui::canvas::{clipped, fill_rrect};
use lite_ui::chrome::{self, MenuEntry};
use lite_ui::color::mix;
use lite_ui::compact::Action;
use lite_ui::data;
use lite_ui::feedback::Empty;
use lite_ui::geom::inflate;
use lite_ui::head::tone_down;
use lite_ui::media;
use lite_ui::parts;
use lite_ui::scroll::Scroll;
use lite_ui::text::baseline;
use lite_ui::theme;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::{access, i18n, icons, inside, keys, widgets, Canvas, Key, Text, Weight, R};

use history::History;

const APP: &str = "lite-calculator";
/// The app's own tint.
const OWN: Tint = Tint::new(35.0, 0.05);
const PAD: f32 = 16.0;
const GAP: f32 = 8.0;
const SCI_ROW: f32 = 34.0;
const SCI_GAP: f32 = 6.0;
/// The most the keypad grows: its width, and the height of a key.
const PAD_W: f32 = 520.0;
const KEY_H: f32 = 76.0;
/// The figure of the result: the largest and the smallest it gets.
const FIGURE: f32 = 92.0;
const FIGURE_NARROW: f32 = 64.0;
const FIGURE_LEAST: f32 = 22.0;
/// How far down the page's tone goes.
const TONE_H: f32 = 300.0;
/// Width from which the history sits beside the keypad.
const WIDE: f32 = 560.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    /// Type text, continuing from the last answer when it starts with an operator.
    Input(&'static str),
    /// Type text as it is (a closing bracket).
    Append(&'static str),
    Clear,
    Backspace,
    PlusMinus,
    Equals,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Look {
    Digit,
    Operator,
    Function,
    Clear,
    Equals,
}

struct KeyDef {
    label: &'static str,
    act: Act,
    look: Look,
}

const fn k(label: &'static str, act: Act, look: Look) -> KeyDef {
    KeyDef { label, act, look }
}

use Act::{Append, Backspace, Input, PlusMinus};
use Look::{Digit, Function, Operator};

/// The keypad, row by row (the same as LiteAura's).
const KEYPAD: [[KeyDef; 5]; 5] = [
    [k("C", Act::Clear, Look::Clear), k("", Backspace, Function), k("(", Input("("), Function), k(")", Append(")"), Function), k("÷", Input("/"), Operator)],
    [k("7", Input("7"), Digit), k("8", Input("8"), Digit), k("9", Input("9"), Digit), k("×", Input("*"), Operator), k("%", Input("%"), Operator)],
    [k("4", Input("4"), Digit), k("5", Input("5"), Digit), k("6", Input("6"), Digit), k("−", Input("-"), Operator), k("^", Input("^"), Operator)],
    [k("1", Input("1"), Digit), k("2", Input("2"), Digit), k("3", Input("3"), Digit), k("+", Input("+"), Operator), k("π", Input("pi"), Function)],
    [k("±", PlusMinus, Function), k("0", Input("0"), Digit), k(".", Input("."), Digit), k("=", Act::Equals, Look::Equals), k("e", Input("e"), Function)],
];

/// The scientific keys.
const SCIENTIFIC: [KeyDef; 20] = [
    k("sin", Input("sin("), Function),
    k("cos", Input("cos("), Function),
    k("tan", Input("tan("), Function),
    k("√", Input("sqrt("), Function),
    k("x²", Input("^2"), Function),
    k("asin", Input("asin("), Function),
    k("acos", Input("acos("), Function),
    k("atan", Input("atan("), Function),
    k("∛", Input("cbrt("), Function),
    k("10ˣ", Input("10^"), Function),
    k("ln", Input("ln("), Function),
    k("log", Input("log("), Function),
    k("log₂", Input("log2("), Function),
    k("exp", Input("exp("), Function),
    k("!", Input("!"), Function),
    k("abs", Input("abs("), Function),
    k("floor", Input("floor("), Function),
    k("ceil", Input("ceil("), Function),
    k("round", Input("round("), Function),
    k("fact", Input("fact("), Function),
];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Pad(u8),
    Sci(u8),
    Angle,
    SciToggle,
    HistoryToggle,
    Back,
    /// The top's More button, and a row of its menu.
    More,
    MoreRow(u8),
    Row(usize),
    ClearHistory,
}

/// Where everything is, for the current size and modes.
#[derive(Default)]
struct Layout {
    display: R,
    /// The size of the result before it has to shrink.
    figure: f32,
    sci: Option<R>,
    pad: R,
    /// The history: beside the keypad (wide) or over it (narrow).
    history: Option<R>,
    /// The history covers the keypad.
    history_over: bool,
}

struct Calc {
    id: Id,
    w: f32,
    h: f32,
    text: Text,
    expression: String,
    /// The answer of the last `=`, as text ("Ans" for the next calculation).
    last: Option<String>,
    /// The expression of the last `=`, shown over its answer.
    last_expression: String,
    /// The live answer of what is being typed.
    preview: String,
    /// An error from the last `=`, in the interface language.
    error: Option<String>,
    degrees: bool,
    scientific: bool,
    history_open: bool,
    history: History,
    scroll: Scroll,
    lay: Layout,
    top: Top<Hit>,
    empty: Empty,
    hits: Vec<(R, Hit)>,
    fx: Fades<Hit>,
    fx_running: bool,
    pointer: (f32, f32),
}

/// Settings kept between runs: the angle unit and the scientific keys.
fn load_prefs() -> (bool, bool) {
    let path = lite_core::paths::data_dir("calculator").join("settings.json");
    let v: serde_json::Value = std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    (v.get("angle").and_then(|a| a.as_str()) != Some("rad"), v.get("scientific").and_then(|s| s.as_bool()).unwrap_or(false))
}

impl Calc {
    fn save_prefs(&self) {
        let v = serde_json::json!({ "angle": if self.degrees { "deg" } else { "rad" }, "scientific": self.scientific });
        let path = lite_core::paths::data_dir("calculator").join("settings.json");
        let _ = lite_core::paths::write_atomic(&path, v.to_string().as_bytes());
    }

    fn angle(&self) -> Angle {
        if self.degrees {
            Angle::Degrees
        } else {
            Angle::Radians
        }
    }

    // ---------- Expression ----------

    fn set_expression(&mut self, e: String) {
        self.expression = e;
        self.error = None;
        let src = self.expression.trim();
        if src.is_empty() {
            self.preview.clear();
        } else if let Ok(v) = evaluate_with(&expr::close_parens(src), self.angle()) {
            // An unfinished expression keeps the last preview that worked. The
            // evaluator takes microseconds: no need to wait for the typing to stop.
            self.preview = format_number(v);
        }
    }

    fn act(&mut self, a: Act) {
        match a {
            Input(t) => {
                if self.expression.is_empty() {
                    if let Some(last) = self.last.take() {
                        if t.starts_with(['+', '-', '*', '/', '%', '^', '!']) {
                            self.expression = last;
                        }
                    }
                }
                let e = format!("{}{}", self.expression, t);
                self.set_expression(e);
            }
            Append(t) => {
                let e = format!("{}{}", self.expression, t);
                self.set_expression(e);
            }
            Act::Clear => {
                self.last = None;
                self.last_expression.clear();
                self.set_expression(String::new());
            }
            Backspace => {
                let e = &self.expression;
                // A function name or pi goes as a whole.
                let cut = trailing_symbol(e).unwrap_or_else(|| e.char_indices().last().map_or(0, |(i, _)| i));
                let e = e[..cut].to_string();
                self.set_expression(e);
            }
            PlusMinus => {
                if self.expression.is_empty() {
                    if let Some(last) = self.last.take() {
                        self.set_expression(expr::negate_text(&last));
                        return;
                    }
                }
                let e = expr::toggle_sign(&self.expression);
                self.set_expression(e);
            }
            Act::Equals => self.equals(),
        }
    }

    fn equals(&mut self) {
        let src = expr::close_parens(self.expression.trim());
        if src.is_empty() {
            return;
        }
        match evaluate_with(&src, self.angle()) {
            Ok(v) => {
                let text = format_number(v);
                self.history.push(&src, &text);
                self.last = Some(text);
                self.last_expression = src;
                self.expression.clear();
                self.preview.clear();
                self.error = None;
                self.scroll.reset();
            }
            Err(e) => {
                self.error = Some(i18n::t(&format!("plugin.calculator.error.{}", expr::error_kind(&e))).to_string());
            }
        }
    }

    // ---------- Layout ----------

    fn layout(&mut self) {
        let (w, h) = (self.w, self.h);
        // The history beside the keypad, as the details of what is chosen elsewhere.
        let side = parts::details_w(w).filter(|_| w >= WIDE && self.history_open);
        let main_w = w - side.unwrap_or(if w >= WIDE && self.history_open { 230.0 } else { 0.0 });
        let room = main_w - 2.0 * PAD;
        // The scientific keys stand beside the others where there is room for both.
        let beside = self.scientific && room >= 660.0;
        let cw = room.min(if beside { 2.0 * PAD_W } else { PAD_W });
        let x = ((main_w - cw) / 2.0).round();
        let sci_h = 4.0 * SCI_ROW + 3.0 * SCI_GAP;
        let above = if self.scientific && !beside { sci_h + GAP + 4.0 } else { 0.0 };
        let figure = if w <= chrome::NARROW || h < 560.0 { FIGURE_NARROW } else { FIGURE };
        // The keys at the foot of the window, the result in what is over them.
        let least = top::H + theme::line(24.0) + figure * 1.1 + 34.0;
        let pad_h = (h - PAD - least - above).clamp(120.0, 5.0 * KEY_H + 4.0 * GAP);
        let spare = (h - PAD - least - above - pad_h).max(0.0);
        let y = (h - PAD - pad_h - (spare / 2.0).round()).round();
        let pad_x = if beside { x + ((cw + GAP * 2.0) / 2.0).round() } else { x };
        let sci = self.scientific.then(|| if beside { (x, y, pad_x - 2.0 * GAP - x, pad_h) } else { (x, y - above, cw, sci_h) });
        let pad = (pad_x, y, x + cw - pad_x, pad_h);
        let foot = y - above - 14.0;
        let head = least - top::H - 14.0;
        let display = (x, foot - head, cw, head);
        let (history, over) = match (self.history_open, w >= WIDE) {
            (true, true) => (Some((main_w, 0.0, w - main_w, h)), false),
            (true, false) => (Some((0.0, 0.0, w, h)), true),
            _ => (None, false),
        };
        self.lay = Layout { display, figure, sci, pad, history, history_over: over };
        self.layout_top();
    }

    fn layout_top(&mut self) {
        let fill = self.fill();
        self.top.layout(&self.text, self.w, &fill);
    }

    /// What the top of the window has: the scientific keys, the history, and to clear it.
    fn fill(&self) -> Fill<'static, Hit> {
        let t = i18n::t;
        let over = self.lay.history_over;
        let mut actions = Vec::with_capacity(2);
        if !over {
            actions.push(Action::named(Hit::SciToggle, "ui/scientific", t("plugin.calculator.toolbar.scientific")).active(self.scientific));
            actions.push(Action::named(Hit::HistoryToggle, "ui/history", t("plugin.calculator.toolbar.history")).active(self.history_open));
        }
        Fill { back: over.then(|| (Hit::Back, t("common.back"))), actions, ..Fill::default() }
    }

    /// Where the history's rows are, under its title.
    fn history_view(&self) -> Option<R> {
        let r = self.lay.history?;
        let y = parts::DETAILS_TOP + 40.0;
        Some((r.0, y, r.2, (r.3 - y).max(0.0)))
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn rect_of(&self, h: Hit) -> Option<R> {
        self.hits.iter().find(|(_, x)| *x == h).map(|(r, _)| *r)
    }

    // ---------- Painting ----------

    fn paint_all(&mut self, cv: &mut Canvas) {
        let th = lite_ui::theme::current();
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        self.hits.clear();
        tone_down(cv, (0.0, 0.0, self.w, TONE_H));
        if !self.lay.history_over {
            self.paint_display(cv);
            if let Some(r) = self.lay.sci {
                let kw = (r.2 - 4.0 * SCI_GAP) / 5.0;
                let kh = (r.3 - 3.0 * SCI_GAP) / 4.0;
                for (i, key) in SCIENTIFIC.iter().enumerate() {
                    let (col, row) = ((i % 5) as f32, (i / 5) as f32);
                    let kr = (r.0 + col * (kw + SCI_GAP), r.1 + row * (kh + SCI_GAP), kw, kh);
                    self.paint_key(cv, kr, key, Hit::Sci(i as u8), if kh > 50.0 { 16.0 } else { 14.0 });
                }
            }
            let r = self.lay.pad;
            let kw = (r.2 - 4.0 * GAP) / 5.0;
            let kh = ((r.3 - 4.0 * GAP) / 5.0).max(30.0);
            for (ri, row) in KEYPAD.iter().enumerate() {
                for (ci, key) in row.iter().enumerate() {
                    let kr = (r.0 + ci as f32 * (kw + GAP), r.1 + ri as f32 * (kh + GAP), kw, kh);
                    self.paint_key(cv, kr, key, Hit::Pad((ri * 5 + ci) as u8), if kh > 60.0 { 24.0 } else { 20.0 });
                }
            }
        }
        if let Some(r) = self.lay.history {
            self.paint_history(cv, r);
        }
        self.paint_top(cv);
    }

    fn paint_top(&mut self, cv: &mut Canvas) {
        let fill = self.fill();
        let Calc { top, hits, fx, text, .. } = self;
        hits.extend(top.hits().map(|(r, h)| (r, h.unwrap_or(Hit::More))));
        top.paint(cv, text, &fill, None::<Mini>, false, |h| fx.get(h), fx.get(Hit::More));
        if top.bar.menu_open() {
            hits.extend(top.bar.menu_rows().map(|(r, i)| (r, Hit::MoreRow(i as u8))));
            top.paint_menu(cv, text, &fill, |i| fx.get(Hit::MoreRow(i as u8)));
        }
    }

    fn paint_display(&mut self, cv: &mut Canvas) {
        let r = self.lay.display;
        let th = theme::current();
        // The angle unit, at the left of the expression.
        let label = if self.degrees { "DEG" } else { "RAD" };
        let line_h = theme::line(24.0);
        let unit = (r.0, r.1, self.text.width(label, 12.5, Weight::Medium) + 22.0, line_h);
        self.hits.push((unit, Hit::Angle));
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let what = if self.degrees { "plugin.calculator.toolbar.angleDeg" } else { "plugin.calculator.toolbar.angleRad" };
        access::add(cv, unit, || access::Info::button(i18n::t(what)));
        {
            let _q = access::quiet(cv);
            fill_rrect(cv, unit.0, unit.1, unit.2, unit.3, th.round(line_h / 2.0), th.color("palette.soft"));
            widgets::highlight(cv, unit, th.round(line_h / 2.0), 0.08, self.fx.get(Hit::Angle));
            self.text.draw_center(cv, label, unit.0 + unit.2 / 2.0, baseline(unit.1, unit.3, 12.5), 12.5, Weight::Medium, th.color("palette.muted"));
        }
        let right = r.0 + r.2 - 4.0;
        // The expression line: what is typed, or the last calculation; what is wrong with it.
        let room = r.2 - unit.2 - 16.0;
        let base = baseline(r.1, line_h, 16.0);
        if let Some(e) = &self.error {
            let e = self.text.fit(e, 14.0, Weight::Regular, room);
            self.text.draw_right(cv, &e, right, base, 14.0, Weight::Regular, th.color("palette.danger"));
        } else {
            let line = expr::pretty(if self.expression.is_empty() { &self.last_expression } else { &self.expression });
            let shown = fit_left(&self.text, &line, 16.0, Weight::Regular, room);
            self.text.draw_right(cv, &shown, right, base, 16.0, Weight::Regular, th.color("palette.muted"));
        }
        // The result: a large light figure.
        let error;
        let (result, color) = if self.error.is_some() {
            // What was typed stays in sight while it cannot be worked out.
            error = expr::pretty(&self.expression);
            (error.as_str(), th.color("palette.muted"))
        } else if let Some(l) = self.last.as_ref().filter(|_| self.expression.is_empty()) {
            (l.as_str(), th.color("palette.text"))
        } else if !self.preview.is_empty() {
            (self.preview.as_str(), th.color("palette.muted"))
        } else {
            ("0", th.color("palette.muted"))
        };
        let max = r.2 - 8.0;
        let full = self.lay.figure;
        let wide = self.text.width(result, full, Weight::Light);
        let size = if wide > max { (full * max / wide).floor().max(FIGURE_LEAST) } else { full };
        let shown = self.text.fit(result, size, Weight::Light, max);
        let y = r.1 + line_h + 6.0;
        self.text.draw_right(cv, &shown, right, baseline(y, r.1 + r.3 - y, full).round(), size, Weight::Light, color);
    }

    fn paint_key(&mut self, cv: &mut Canvas, r: R, key: &KeyDef, hit: Hit, size: f32) {
        self.hits.push((r, hit));
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = lite_ui::theme::current();
        let radius = th.round(18.0_f32.min(r.3 * 0.36));
        let hv = self.fx.get(hit);
        let (soft, soft2) = (th.color("palette.soft"), th.color("palette.soft2"));
        let ink = th.color("palette.text");
        let (bg, fg) = match key.look {
            Look::Equals => (mix(th.color("control.button"), th.color("control.button_hover"), hv), th.color("control.button_text")),
            Look::Operator => (soft2, th.accent_ink()),
            Look::Clear => (soft2, th.color("palette.danger")),
            Look::Function => (soft, th.color("palette.muted")),
            Look::Digit => (soft, ink),
        };
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, bg);
        if key.look != Look::Equals {
            widgets::highlight(cv, r, radius, 0.08, hv);
        }
        let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
        if key.act == Backspace {
            icons::arrow_left(cv, cx, cy, 22.0, fg);
            return;
        }
        let weight = if matches!(key.look, Look::Digit | Look::Equals) { Weight::Medium } else { Weight::Regular };
        let size = if key.label.chars().count() > 3 { size - 2.0 } else { size };
        let lw = self.text.width(key.label, size, weight);
        self.text.draw(cv, key.label, (cx - lw / 2.0).round(), (cy + size * 0.36).round(), size, weight, fg);
    }

    fn paint_history(&mut self, cv: &mut Canvas, r: R) {
        let th = lite_ui::theme::current();
        let pad = if self.lay.history_over { PAD + 4.0 } else { parts::DETAILS_PAD };
        let head = (r.0 + pad, r.1 + parts::DETAILS_TOP, r.2 - 2.0 * pad, 32.0);
        let has = !self.history.items.is_empty();
        media::heading(cv, &mut self.text, head.0, baseline(head.1, head.3, media::HEADING), i18n::t("plugin.calculator.toolbar.history"), head.2 - 40.0);
        let Some(list) = self.history_view() else { return };
        if !has {
            let area = (list.0 + pad, list.1, list.2 - 2.0 * pad, list.3 * 0.7);
            self.empty.paint_in(cv, &mut self.text, area, "ui/history", i18n::t("plugin.calculator.empty.noHistory"), i18n::t("plugin.calculator.empty.noHistoryBody"));
            return;
        }
        let clear = (head.0 + head.2 - 32.0, head.1, 32.0, 32.0);
        let name = i18n::t("plugin.calculator.toolbar.clearHistory");
        access::add(cv, clear, || access::Info::button(name));
        {
            let _q = access::quiet(cv);
            IconButton::new("ui/trash").size(18.0).color(th.color("palette.muted")).paint(cv, clear, self.fx.get(Hit::ClearHistory));
        }
        self.hits.push((clear, Hit::ClearHistory));
        let row_h = theme::line(parts::ROW_TWO);
        self.scroll.layout(self.history.items.len() as f32 * row_h + parts::SIDE_PAD, list.3);
        let off = self.scroll.offset();
        let n = self.history.items.len();
        // Only the rows on screen are laid out and drawn.
        let first = (off / row_h).floor().max(0.0) as usize;
        let last = (((off + list.3) / row_h).ceil() as usize + 1).min(n);
        let (x, w) = (list.0 + pad - parts::ROW_PAD, list.2 - 2.0 * (pad - parts::ROW_PAD));
        for i in first..last {
            let y = list.1 + i as f32 * row_h - off;
            let top = y.max(list.1);
            let bottom = (y + row_h).min(list.1 + list.3);
            if bottom > top {
                self.hits.push(((x, top, w, bottom - top), Hit::Row(i)));
            }
        }
        let Calc { text, history, fx, .. } = self;
        clipped(cv, list, |cv| {
            for i in first..last {
                let rr = (x, list.1 + i as f32 * row_h - off, w, row_h);
                if !cv.visible(rr.0, rr.1, rr.2, rr.3) {
                    continue;
                }
                data::row_ground(cv, rr, false, fx.get(Hit::Row(i)));
                let e = &history.items[i];
                let (tx, room) = (rr.0 + parts::ROW_PAD, rr.2 - 2.0 * parts::ROW_PAD);
                let small = fit_left(text, &expr::pretty(&e.expression), parts::SMALL, Weight::Regular, room);
                parts::row_text(cv, text, rr, tx, room, &e.result, &small, false);
            }
        });
        self.scroll.paint_bar(cv, list);
    }

    /// What the top bar's window menu offers: the header's toggles.
    fn menu_list(&self) -> Vec<(Hit, MenuEntry)> {
        let t = i18n::t;
        let angle = if self.degrees { "plugin.calculator.toolbar.angleDeg" } else { "plugin.calculator.toolbar.angleRad" };
        use chrome::{Spot, Title};
        let v = vec![
            (Hit::HistoryToggle, MenuEntry::action(0, t("plugin.calculator.toolbar.history"), Some("ui/history")).on(self.history_open)),
            (Hit::SciToggle, MenuEntry::action(0, t("plugin.calculator.toolbar.scientific"), Some("ui/scientific")).on(self.scientific)),
            (Hit::Angle, MenuEntry::action(0, t(angle), None)),
            (Hit::ClearHistory, MenuEntry::action(0, t("plugin.calculator.toolbar.clearHistory"), Some("ui/trash")).disabled(self.history.items.is_empty())),
        ];
        chrome::arrange(v, |h| match h {
            Hit::ClearHistory => Spot::new(Title::Edit),
            Hit::Angle => Spot::new(Title::View).line(),
            _ => Spot::new(Title::View),
        })
    }

    // ---------- Input ----------

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        app::trace_input(format_args!("acted {hit:?}"));
        match hit {
            Hit::Pad(i) => {
                self.act(KEYPAD[i as usize / 5][i as usize % 5].act);
                self.mark_display(cx);
            }
            Hit::Sci(i) => {
                self.act(SCIENTIFIC[i as usize].act);
                self.mark_display(cx);
            }
            Hit::More => {
                let fill = self.fill();
                self.top.toggle_menu(&self.text, &fill, (self.w, self.h));
                self.fx.reset();
                cx.mark(self.id);
            }
            Hit::MoreRow(i) => {
                let chosen = self.top.menu_action(&self.fill(), i as usize);
                self.top.bar.close_menu();
                self.fx.reset();
                cx.mark(self.id);
                if let Some(h) = chosen {
                    self.press(cx, h);
                }
            }
            Hit::Angle => {
                self.degrees = !self.degrees;
                let e = self.expression.clone();
                self.set_expression(e);
                self.save_prefs();
                self.relayout(cx);
            }
            Hit::SciToggle => {
                self.scientific = !self.scientific;
                self.save_prefs();
                self.relayout(cx);
            }
            Hit::HistoryToggle | Hit::Back => {
                self.history_open = !self.history_open;
                self.scroll.reset();
                self.relayout(cx);
            }
            Hit::Row(i) => {
                // Reuse this result.
                if let Some(r) = self.history.items.get(i).map(|e| e.result.clone()) {
                    self.last = None;
                    let ex = format!("{}{}", self.expression, r);
                    self.set_expression(ex);
                    if self.lay.history_over {
                        self.history_open = false;
                    }
                    self.relayout(cx);
                }
            }
            Hit::ClearHistory => {
                self.history.clear();
                self.relayout(cx);
            }
        }
    }

    /// Repaints the display, and the history beside it (an `=` adds a row).
    fn mark_display(&mut self, cx: &mut Cx<Self>) {
        cx.mark_area(self.id, inflate(self.lay.display, 2.0));
        if let Some(r) = self.lay.history {
            cx.mark_area(self.id, r);
        }
    }

    fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        self.fx.reset();
        cx.mark(self.id);
    }
}

/// The position where a trailing function name (`sin(`, `log2(`) or `pi` starts.
fn trailing_symbol(e: &str) -> Option<usize> {
    if e.ends_with("pi") {
        return Some(e.len() - 2);
    }
    let body = e.strip_suffix('(')?;
    let start = body.trim_end_matches(|c: char| c.is_ascii_alphanumeric()).len();
    (start < body.len() && body[start..].starts_with(|c: char| c.is_ascii_alphabetic())).then_some(start)
}

/// Keeps the end of `s` (what was typed last) when it does not fit.
fn fit_left(text: &Text, s: &str, size: f32, w: Weight, max: f32) -> String {
    if text.width(s, size, w) <= max {
        return s.to_string();
    }
    let mut from = s.len();
    let mut used = text.width("…", size, w);
    while from > 0 {
        let at = lite_ui::emoji::prev(s, from);
        used += text.piece(&s[at..from], size, w);
        if used > max {
            break;
        }
        from = at;
    }
    format!("…{}", &s[from..])
}

fn digit(c: char) -> &'static str {
    ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"][c as usize - '0' as usize]
}

impl App for Calc {
    fn window_menu(&self, _id: Id) -> Vec<MenuEntry> {
        chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        if let Some(hit) = chrome::pick(self.menu_list(), action) {
            self.press(cx, hit);
        }
    }

    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.hits);
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        // The MCP server changed the history.
        if msg == "refresh" {
            self.history.reload();
            if self.lay.history.is_some() {
                cx.mark(self.id);
            }
        }
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.w = w as f32;
        self.h = h as f32;
        self.layout();
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.pointer = (x, y);
                let h = self.hit_at(x, y);
                self.fx.hover(h);
            }
            Pointer::Leave => {
                self.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } if self.top.bar.menu_open() && !self.top.bar.menu_contains(x, y) => {
                self.top.bar.close_menu();
                self.fx.reset();
                cx.mark(id);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => match self.hit_at(x, y) {
                Some(h) => self.press(cx, h),
                // The top stands for a title bar: dragging it moves the window.
                None if y < top::H => cx.begin_move(id),
                None => {}
            },
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                if let Some(r) = self.history_view().filter(|r| inside(*r, x, y)) {
                    if self.scroll.by(dy) {
                        cx.mark_area(id, r);
                    }
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if k.ctrl || k.alt {
            return;
        }
        match k.code {
            keys::code::ENTER => self.act(Act::Equals),
            keys::code::BACKSPACE => self.act(Backspace),
            keys::code::DELETE => self.act(Act::Clear),
            keys::code::ESC if self.history_open && self.lay.history_over => {
                self.history_open = false;
                return self.relayout(cx);
            }
            keys::code::ESC => self.act(Act::Clear),
            _ => {
                let a = match k.ch {
                    Some(c @ '0'..='9') => Input(digit(c)),
                    Some('=') => Act::Equals,
                    Some(')') => Append(")"),
                    Some('+') => Input("+"),
                    Some('-') => Input("-"),
                    Some('*' | 'x' | 'X') => Input("*"),
                    Some('/' | ':') => Input("/"),
                    Some('^') => Input("^"),
                    Some('%') => Input("%"),
                    Some('(') => Input("("),
                    Some('!') => Input("!"),
                    Some('.' | ',') => Input("."),
                    _ => return,
                };
                self.act(a);
            }
        }
        self.mark_display(cx);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            if let Some(r) = self.rect_of(h) {
                cx.mark_area(self.id, inflate(r, 2.0));
            }
        }
        if self.scroll.running() {
            if let Some(r) = self.lay.history {
                cx.mark_area(self.id, r);
            }
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running || self.scroll.running()
    }
}

fn main() {
    // `lite-calculator --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let (degrees, scientific) = load_prefs();
    app::run(APP, |cx: &mut Cx<Calc>| {
        let title = i18n::t("plugin.calculator.widget.calculator.name").to_string();
        let id = cx.open_window(WindowSpec { app_id: APP, title, size: (360, 580), min_size: (280, 420) });
        cx.set_window_controls(id, Some(top::CY));
        cx.set_tint(id, Some(OWN));
        Calc {
            id,
            w: 360.0,
            h: 580.0,
            text: Text::new(),
            expression: String::new(),
            last: None,
            last_expression: String::new(),
            preview: String::new(),
            error: None,
            degrees,
            scientific,
            history_open: false,
            history: History::load(),
            scroll: Scroll::default(),
            lay: Layout::default(),
            top: Top::default(),
            empty: Empty::default(),
            hits: Vec::new(),
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::trailing_symbol;

    #[test]
    fn backspace_takes_whole_names() {
        assert_eq!(trailing_symbol("2+sin("), Some(2));
        assert_eq!(trailing_symbol("log2("), Some(0));
        assert_eq!(trailing_symbol("3*pi"), Some(2));
        assert_eq!(trailing_symbol("(2+3"), None);
        assert_eq!(trailing_symbol("2*("), None);
    }
}
