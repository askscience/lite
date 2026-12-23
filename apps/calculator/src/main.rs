//! lite-calculator: a basic and scientific calculator.
//!
//! Ported from LiteAura's Calculator plugin: the same evaluator (the crate
//! lite-calculator-core, detached from the plugin), the same keys and the same
//! translations (`i18n/`, read with `lite_ui::i18n`). The display shows the
//! expression over the result; while typing, the result line previews the answer,
//! muted. The scientific keys and the history can be shown or hidden; a wide window
//! keeps the history beside the keypad.
//!
//! Keyboard: digits and operators type, Enter or = evaluates, Backspace deletes,
//! Delete or Esc clears.

mod expr;
mod history;
mod mcp;

use lite_calculator_core::eval::{evaluate_with, format_number, Angle};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::color::{fade, mix};
use lite_ui::geom::inflate;
use lite_ui::scroll::Scroll;
use lite_ui::chrome::{self, MenuEntry};
use lite_ui::{i18n, icons, inside, keys, widgets, Canvas, Key, Text, Weight, R};

use history::History;

const APP: &str = "lite-calculator";
const HEADER: f32 = 46.0;
const PAD: f32 = 12.0;
const GAP: f32 = 7.0;
const SCI_ROW: f32 = 32.0;
const SCI_GAP: f32 = 5.0;
const SIDE_W: f32 = 230.0;
/// Width from which the history sits beside the keypad.
const WIDE: f32 = 560.0;
const ROW_H: f32 = 52.0;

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
    Row(usize),
    ClearHistory,
}

/// Where everything is, for the current size and modes.
#[derive(Default)]
struct Layout {
    display: R,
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
    /// Line breaks of the empty history's text, kept between paints.
    lines: Vec<(usize, usize)>,
    lay: Layout,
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
        let wide = w >= WIDE;
        let main_w = if wide && self.history_open { w - SIDE_W } else { w };
        let display = (PAD, HEADER, main_w - 2.0 * PAD, 96.0);
        let mut y = display.1 + display.3 + 10.0;
        let sci = self.scientific.then(|| {
            let r = (PAD, y, main_w - 2.0 * PAD, 4.0 * SCI_ROW + 3.0 * SCI_GAP);
            y += r.3 + GAP + 4.0;
            r
        });
        let pad = (PAD, y, main_w - 2.0 * PAD, (h - PAD - y).max(120.0));
        let (history, over) = match (self.history_open, wide) {
            (true, true) => (Some((main_w, HEADER, SIDE_W, h - HEADER)), false),
            (true, false) => (Some((0.0, HEADER, w, h - HEADER)), true),
            _ => (None, false),
        };
        self.lay = Layout { display, sci, pad, history, history_over: over };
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
        self.paint_header(cv);
        if !self.lay.history_over {
            self.paint_display(cv);
            if let Some(r) = self.lay.sci {
                let kw = (r.2 - 4.0 * SCI_GAP) / 5.0;
                for (i, key) in SCIENTIFIC.iter().enumerate() {
                    let (col, row) = ((i % 5) as f32, (i / 5) as f32);
                    let kr = (r.0 + col * (kw + SCI_GAP), r.1 + row * (SCI_ROW + SCI_GAP), kw, SCI_ROW);
                    self.paint_key(cv, kr, key, Hit::Sci(i as u8), 13.0);
                }
            }
            let r = self.lay.pad;
            let kw = (r.2 - 4.0 * GAP) / 5.0;
            let kh = ((r.3 - 4.0 * GAP) / 5.0).max(30.0);
            for (ri, row) in KEYPAD.iter().enumerate() {
                for (ci, key) in row.iter().enumerate() {
                    let kr = (r.0 + ci as f32 * (kw + GAP), r.1 + ri as f32 * (kh + GAP), kw, kh);
                    self.paint_key(cv, kr, key, Hit::Pad((ri * 5 + ci) as u8), 19.0);
                }
            }
        }
        if let Some(r) = self.lay.history {
            self.paint_history(cv, r);
        }
    }

    fn paint_header(&mut self, cv: &mut Canvas) {
        let th = lite_ui::theme::current();
        let cy = HEADER / 2.0;
        let fg = th.color("palette.text");
        let accent = th.color("palette.accent");
        // The window controls come first (lite-ui's chrome).
        let mut x = chrome::INSET;
        if self.lay.history_over {
            let r = (chrome::INSET - 6.0, cy - 16.0, 32.0, 32.0);
            widgets::icon_button(cv, r.0 + 16.0, cy, 32.0, self.fx.get(Hit::Back));
            icons::back(cv, r.0 + 16.0, cy, 20.0, fg);
            self.hits.push((r, Hit::Back));
            x = r.0 + 38.0;
        }
        let title = if self.lay.history_over { "plugin.calculator.toolbar.history" } else { "plugin.calculator.widget.calculator.name" };
        self.text.draw(cv, i18n::t(title), x, cy + 5.0, 15.0, Weight::Medium, fg);

        // Right to left: history, then the text toggles.
        let mut rx = self.w - PAD + 2.0;
        let mut round = |s: &mut Calc, cv: &mut Canvas, hit: Hit, on: bool| -> f32 {
            rx -= 34.0;
            let r = (rx, cy - 16.0, 32.0, 32.0);
            if on {
                fill_rrect(cv, r.0 + 2.0, r.1 + 2.0, 28.0, 28.0, 14.0, fade(accent, 0.22));
            }
            widgets::icon_button(cv, rx + 16.0, cy, 32.0, s.fx.get(hit));
            s.hits.push((r, hit));
            rx + 16.0
        };
        if self.lay.history_over {
            return;
        }
        let open = self.history_open;
        let c = round(self, cv, Hit::HistoryToggle, open);
        icons::history(cv, c, cy, 20.0, if open { accent } else { fg });
        // "f(x)" shows the scientific keys; DEG/RAD switches the angle unit.
        let mut pill = |s: &mut Calc, cv: &mut Canvas, label: &str, hit: Hit, on: bool| {
            let tw = s.text.width(label, 12.5, Weight::Medium) + 18.0;
            rx -= tw + 4.0;
            let r = (rx, cy - 13.0, tw, 26.0);
            let bg = if on { fade(accent, 0.22) } else { th.color("control.button_secondary") };
            fill_rrect(cv, r.0, r.1, r.2, r.3, 13.0, bg);
            widgets::highlight(cv, r, 13.0, 0.08, s.fx.get(hit));
            s.text.draw(cv, label, (r.0 + 9.0).round(), cy + 4.5, 12.5, Weight::Medium, if on { accent } else { fg });
            s.hits.push((r, hit));
        };
        let sci = self.scientific;
        pill(self, cv, "f(x)", Hit::SciToggle, sci);
        pill(self, cv, if self.degrees { "DEG" } else { "RAD" }, Hit::Angle, false);
    }

    fn paint_display(&mut self, cv: &mut Canvas) {
        let r = self.lay.display;
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = lite_ui::theme::current();
        fill_rrect(cv, r.0, r.1, r.2, r.3, th.num("style.control_radius") + 4.0, th.color("palette.field"));
        let right = r.0 + r.2 - 14.0;
        let max = r.2 - 28.0;
        // The expression line: what is typed, or the last calculation.
        let line = expr::pretty(if self.expression.is_empty() { &self.last_expression } else { &self.expression });
        if !line.is_empty() {
            let shown = fit_left(&self.text, &line, 15.0, Weight::Mono, max);
            let lw = self.text.width(&shown, 15.0, Weight::Mono);
            self.text.draw(cv, &shown, right - lw, r.1 + 28.0, 15.0, Weight::Mono, th.color("palette.muted"));
        }
        // The result line.
        let (result, color) = if self.error.is_some() {
            (i18n::t("plugin.calculator.display.error").to_string(), th.color("palette.danger"))
        } else if let Some(l) = self.last.as_ref().filter(|_| self.expression.is_empty()) {
            (l.clone(), th.color("palette.text"))
        } else if !self.preview.is_empty() {
            (self.preview.clone(), th.color("palette.muted"))
        } else {
            ("0".to_string(), th.color("palette.faint"))
        };
        let mut size = 40.0;
        while size > 18.0 && self.text.width(&result, size, Weight::Regular) > max {
            size -= 2.0;
        }
        let shown = self.text.fit(&result, size, Weight::Regular, max);
        let lw = self.text.width(&shown, size, Weight::Regular);
        let base = if self.error.is_some() { r.1 + 64.0 } else { r.1 + 76.0 };
        self.text.draw(cv, &shown, right - lw, base, size, Weight::Regular, color);
        if let Some(e) = &self.error {
            let e = self.text.fit(e, 12.5, Weight::Regular, max);
            let ew = self.text.width(&e, 12.5, Weight::Regular);
            self.text.draw(cv, &e, right - ew, r.1 + r.3 - 10.0, 12.5, Weight::Regular, th.color("palette.danger"));
        }
    }

    fn paint_key(&mut self, cv: &mut Canvas, r: R, key: &KeyDef, hit: Hit, size: f32) {
        self.hits.push((r, hit));
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = lite_ui::theme::current();
        let radius = th.num("style.control_radius");
        let hv = self.fx.get(hit);
        let plain = th.color("control.button_secondary");
        let (bg, fg) = match key.look {
            Look::Equals => (mix(th.color("control.button"), th.color("control.button_hover"), hv), th.color("control.button_text")),
            Look::Operator => (plain, th.color("palette.accent")),
            Look::Clear => (plain, th.color("palette.danger")),
            Look::Function => (plain, th.color("palette.muted")),
            Look::Digit => (plain, th.color("palette.text")),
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
        if !self.lay.history_over {
            fill_rect(cv, r.0, r.1, 1.0, r.3, th.color("control.separator"));
        }
        let fg = th.color("palette.text");
        let dim = th.color("palette.muted");
        if self.history.items.is_empty() {
            let list = (r.0 + 8.0, r.1, r.2 - 16.0, r.3);
            let cy = list.1 + list.3 * 0.4;
            let title = i18n::t("plugin.calculator.empty.noHistory");
            let tw = self.text.width(title, 15.0, Weight::Medium);
            self.text.draw(cv, title, (list.0 + (list.2 - tw) / 2.0).round(), cy, 15.0, Weight::Medium, fg);
            let mut y = cy + 24.0;
            let body = i18n::t("plugin.calculator.empty.noHistoryBody");
            self.text.wrap(body, 13.0, Weight::Regular, list.2 - 24.0, &mut self.lines);
            for &(a, b) in &self.lines {
                self.text.draw_center(cv, &body[a..b], list.0 + list.2 / 2.0, y, 13.0, Weight::Regular, dim);
                y += 18.0;
            }
            return;
        }
        let list = (r.0 + 8.0, r.1 + 4.0, r.2 - 16.0, r.3 - 58.0);
        self.scroll.layout(self.history.items.len() as f32 * ROW_H, list.3);
        let off = self.scroll.offset();
        let n = self.history.items.len();
        // Only the rows on screen are laid out and drawn.
        let first = (off / ROW_H).floor().max(0.0) as usize;
        let last = (((off + list.3) / ROW_H).ceil() as usize + 1).min(n);
        for i in first..last {
            let y = list.1 + i as f32 * ROW_H - off;
            let top = y.max(list.1);
            let bottom = (y + ROW_H - 2.0).min(list.1 + list.3);
            if bottom > top {
                self.hits.push(((list.0, top, list.2, bottom - top), Hit::Row(i)));
            }
        }
        let Calc { text, history, fx, .. } = self;
        lite_ui::canvas::clipped(cv, list, |cv| {
            for i in first..last {
                let y = list.1 + i as f32 * ROW_H - off;
                let rr = (list.0, y, list.2, ROW_H - 2.0);
                if !cv.visible(rr.0, rr.1, rr.2, rr.3) {
                    continue;
                }
                widgets::highlight(cv, rr, 10.0, 0.08, fx.get(Hit::Row(i)));
                let e = &history.items[i];
                let right = rr.0 + rr.2 - 10.0;
                let ex = fit_left(text, &expr::pretty(&e.expression), 12.5, Weight::Mono, rr.2 - 20.0);
                let ew = text.width(&ex, 12.5, Weight::Mono);
                text.draw(cv, &ex, right - ew, y + 19.0, 12.5, Weight::Mono, dim);
                let res = text.fit(&format!("= {}", e.result), 17.0, Weight::Medium, rr.2 - 20.0);
                let rw = text.width(&res, 17.0, Weight::Medium);
                text.draw(cv, &res, right - rw, y + 41.0, 17.0, Weight::Medium, fg);
            }
        });
        self.scroll.paint_bar(cv, list);
        let br = (r.0 + 12.0, r.1 + r.3 - 46.0, r.2 - 24.0, 34.0);
        // LiteAura's clear-history action: ui/trash.
        widgets::Button::new(i18n::t("plugin.calculator.toolbar.clearHistory"), widgets::ButtonKind::Secondary)
            .icon(icons::trash)
            .paint(cv, &mut self.text, br, self.fx.get(Hit::ClearHistory));
        self.hits.push((br, Hit::ClearHistory));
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
            Pointer::Press { button: BTN_LEFT, x, y } => match self.hit_at(x, y) {
                Some(h) => self.press(cx, h),
                // The header stands for a title bar: dragging it moves the window.
                None if y < HEADER => cx.begin_move(id),
                None => {}
            },
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                if let Some(r) = self.lay.history.filter(|r| inside(*r, x, y)) {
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
        let id = cx.open_window(WindowSpec { app_id: APP, title, size: (340, 540), min_size: (280, 420) });
        cx.set_window_controls(id, Some(HEADER / 2.0));
        Calc {
            id,
            w: 340.0,
            h: 540.0,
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
            lines: Vec::new(),
            lay: Layout::default(),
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
