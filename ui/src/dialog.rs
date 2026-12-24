//! Modal dialogs drawn inside a window: a veil over it ([`crate::overlay::veil`]), a
//! card with a title, a body the app fills and a row of buttons; and ready-made
//! ones: a confirmation ([`Confirm`]), a question with a text field ([`Prompt`])
//! and a small form of labelled fields ([`Form`]). LiteAura: `dialog.js`
//! (`confirmDialog`, `promptDialog`, `formDialog`).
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

use crate::canvas::Canvas;
use crate::field::{FieldEvent, TextField, ToggleRow};
use crate::geom::{inside, R};
use crate::keys::{code, Key};
use crate::menu::{Menu, Select};
use crate::scroll::Scroll;
use crate::text::{self, Spaced, Text, Weight};
use crate::theme;
use crate::button::{Button, ButtonKind};
use crate::overlay::{self, veil};
use crate::widgets;

// ---------- Dialog frame ----------

/// Height of the buttons of a dialog [`frame`].
pub const BUTTON_H: f32 = crate::button::PILL_H;
const PAD: f32 = 22.0;
const TITLE: f32 = 19.0;
/// From the card's top to the body: its padding, the title and the room under it.
const TITLE_H: f32 = 60.0;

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
    ground(cv, r);
    text.draw_fit(cv, title, r.0 + PAD, text::baseline(r.1 + PAD, 27.5, TITLE), TITLE, Weight::Bold, th.color("palette.text"), r.2 - 2.0 * PAD);
    body(r)
}

/// The card of a dialog: the page's second tone.
pub fn ground(cv: &mut Canvas, r: R) {
    let th = theme::current();
    widgets::card(cv, r, th.round(overlay::DIALOG_R), th.color("palette.tone"));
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
            let w = (text.width(l, 14.0, Weight::Medium) + 36.0).ceil().max(72.0).min(r.2 / labels.len() as f32 - 8.0);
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
const CONFIRM_TEXT: f32 = 14.0;
/// A longer question than this is read as a text, not as a title.
const TITLE_MAX: usize = 90;

/// A message as a dialog shows it: the question as its title, what follows it (after a
/// line break or the question mark) as the text under it.
#[derive(Debug, Default)]
struct Words {
    title: Vec<(usize, usize)>,
    body: Vec<(usize, usize)>,
    /// Where the text under the title starts in the message.
    from: usize,
}

impl Words {
    /// The end of the question and the start of the rest.
    fn split(s: &str) -> (usize, usize) {
        let rest = |at: usize| (at, at + s[at..].len() - s[at..].trim_start().len());
        let mut chars = s.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            let next = chars.peek().map(|n| n.1);
            let ends = match c {
                '\n' => return if i <= TITLE_MAX { rest(i) } else { (0, 0) },
                '?' | '\u{61f}' => next.is_none_or(char::is_whitespace),
                '\u{ff1f}' => true,
                _ => false,
            };
            if ends {
                let (a, b) = rest(i + c.len_utf8());
                return if a <= TITLE_MAX { (a, b) } else { (0, 0) };
            }
        }
        if s.len() <= TITLE_MAX {
            (s.len(), s.len())
        } else {
            (0, 0)
        }
    }

    /// Breaks `s` in lines `w` wide; returns their height.
    fn layout(&mut self, text: &Text, s: &str, w: f32) -> f32 {
        let (end, from) = Words::split(s);
        text::wrap(&Spaced(text, text::HEADING_SPACING), &s[..end], TITLE, Weight::Bold, w, &mut self.title);
        text.wrap(&s[from..], MSG, Weight::Regular, w, &mut self.body);
        self.from = from;
        self.title.len() as f32 * theme::line(TITLE_LINE) + self.gap() + self.body.len() as f32 * theme::line(LINE)
    }

    fn gap(&self) -> f32 {
        if self.title.is_empty() || self.body.is_empty() {
            0.0
        } else {
            7.0
        }
    }

    fn paint(&self, cv: &mut Canvas, text: &mut Text, s: &str, x: f32, mut y: f32) {
        let th = theme::current();
        for &(a, b) in &self.title {
            if let Some(line) = s.get(a..b) {
                text.draw_spaced(cv, line, x, text::baseline(y, theme::line(TITLE_LINE), TITLE), TITLE, Weight::Bold, text::HEADING_SPACING, th.color("palette.text"));
            }
            y += theme::line(TITLE_LINE);
        }
        y += self.gap();
        let ink = th.color(if self.title.is_empty() { "palette.text" } else { "palette.muted" });
        for &(a, b) in &self.body {
            if let Some(line) = s.get(self.from + a..self.from + b) {
                text.draw(cv, line, x, text::baseline(y, theme::line(LINE), MSG), MSG, Weight::Regular, ink);
            }
            y += theme::line(LINE);
        }
    }
}

const TITLE_LINE: f32 = 27.0;

/// The two buttons at the bottom right of a card: cancel and ok.
fn two_buttons(text: &Text, c: R, cancel: &Button, ok: &Button) -> (R, R) {
    let (bw_ok, bw_cancel) = (ok.width(text).max(72.0), cancel.width(text).max(72.0));
    let y = c.1 + c.3 - PAD - BUTTON_H;
    let ok_r = (c.0 + c.2 - PAD - bw_ok, y, bw_ok, BUTTON_H);
    ((ok_r.0 - 8.0 - bw_cancel, y, bw_cancel, BUTTON_H), ok_r)
}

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
    words: Words,
    pub card: R,
    pub cancel_r: R,
    pub ok_r: R,
}

impl Confirm {
    pub fn new(message: String, ok: &str, cancel: &str, danger: bool) -> Confirm {
        let zero = (0.0, 0.0, 0.0, 0.0);
        Confirm { message, ok: ok.to_string(), cancel: cancel.to_string(), danger, words: Words::default(), card: zero, cancel_r: zero, ok_r: zero }
    }

    fn ok_button(&self) -> Button<'_> {
        Button::new(&self.ok, if self.danger { ButtonKind::Danger } else { ButtonKind::Primary }).size(CONFIRM_TEXT)
    }

    fn cancel_button(&self) -> Button<'_> {
        Button::new(&self.cancel, ButtonKind::Secondary).size(CONFIRM_TEXT)
    }

    /// Places the dialog in a `w`×`h` window.
    pub fn layout(&mut self, text: &Text, w: f32, h: f32) {
        let cw = (w - 48.0).clamp(200.0, 420.0);
        let ch = 2.0 * PAD + self.words.layout(text, &self.message, cw - 2.0 * PAD) + 20.0 + BUTTON_H;
        self.card = (((w - cw) / 2.0).round(), ((h - ch) / 2.0).round(), cw, ch.round());
        let (cancel, ok) = two_buttons(text, self.card, &self.cancel_button(), &self.ok_button());
        (self.cancel_r, self.ok_r) = (cancel, ok);
    }

    /// Paints the veil over `window` and the dialog; `hover` of cancel and ok.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, window: R, hover: [f32; 2]) {
        veil(cv, window);
        let c = self.card;
        ground(cv, c);
        self.words.paint(cv, text, &self.message, c.0 + PAD, c.1 + PAD);
        self.cancel_button().paint(cv, text, self.cancel_r, hover[0]);
        self.ok_button().paint(cv, text, self.ok_r, hover[1]);
    }
}

// ---------- Prompt ----------

/// What a key or a press did to a [`Prompt`] or a [`Form`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DialogEvent {
    /// Nothing for the app to do (a cursor move, a press on nothing).
    None,
    /// A field's text or a switch changed.
    Changed,
    /// Enter or the main button: the app reads the values and closes it.
    Submit,
    /// Escape or the cancel button.
    Cancel,
}

const FIELD_H: f32 = 40.0;
const FIELD_TEXT: f32 = 13.5;

fn field_key(f: &mut TextField, k: Key) -> DialogEvent {
    match k.code {
        code::ESC => DialogEvent::Cancel,
        _ => match f.key(k) {
            FieldEvent::Submit => DialogEvent::Submit,
            FieldEvent::Changed => DialogEvent::Changed,
            _ => DialogEvent::None,
        },
    }
}

/// A message with a one-line text field, Cancel and OK (LiteAura:
/// `promptDialog`). The field has the keyboard while it is open.
///
/// ```ignore
/// let mut p = Prompt::new("Group name".into(), "Friends", "Save", "Cancel");
/// p.layout(&text, w, h);
/// p.paint(cv, &mut text, (0.0, 0.0, w, h), [hover_cancel, hover_ok]);
/// match p.key(key) { DialogEvent::Submit => use_it(p.value()), DialogEvent::Cancel => close(), _ => {} }
/// ```
#[derive(Debug)]
pub struct Prompt {
    pub message: String,
    pub field: TextField,
    pub ok: String,
    pub cancel: String,
    words: Words,
    pub card: R,
    pub field_r: R,
    pub cancel_r: R,
    pub ok_r: R,
}

impl Prompt {
    /// A prompt asking `message`, its field holding `value` (cursor at the end).
    pub fn new(message: String, value: &str, ok: &str, cancel: &str) -> Prompt {
        let zero = (0.0, 0.0, 0.0, 0.0);
        let mut field = TextField::new(value);
        field.focused = true;
        Prompt { message, field, ok: ok.to_string(), cancel: cancel.to_string(), words: Words::default(), card: zero, field_r: zero, cancel_r: zero, ok_r: zero }
    }

    /// The text typed.
    pub fn value(&self) -> &str {
        self.field.text()
    }

    /// Places the dialog in a `w`×`h` window.
    pub fn layout(&mut self, text: &Text, w: f32, h: f32) {
        let cw = (w - 48.0).clamp(220.0, 420.0).min(w - 16.0);
        let top = PAD + self.words.layout(text, &self.message, cw - 2.0 * PAD) + 14.0;
        let ch = top + FIELD_H + 20.0 + BUTTON_H + PAD;
        self.card = (((w - cw) / 2.0).round(), ((h - ch) / 2.0).max(8.0).round(), cw, ch.round());
        let c = self.card;
        self.field_r = (c.0 + PAD, c.1 + top, cw - 2.0 * PAD, FIELD_H);
        let ok = Button::new(&self.ok, ButtonKind::Primary).size(CONFIRM_TEXT);
        let cancel = Button::new(&self.cancel, ButtonKind::Secondary).size(CONFIRM_TEXT);
        let (cancel, ok) = two_buttons(text, c, &cancel, &ok);
        (self.cancel_r, self.ok_r) = (cancel, ok);
    }

    /// Paints the veil over `window` and the dialog; `hover` of cancel and ok.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, window: R, hover: [f32; 2]) {
        veil(cv, window);
        let c = self.card;
        ground(cv, c);
        self.words.paint(cv, text, &self.message, c.0 + PAD, c.1 + PAD);
        self.field.paint(cv, text, self.field_r, FIELD_TEXT, "");
        Button::new(&self.cancel, ButtonKind::Secondary).size(CONFIRM_TEXT).paint(cv, text, self.cancel_r, hover[0]);
        Button::new(&self.ok, ButtonKind::Primary).size(CONFIRM_TEXT).paint(cv, text, self.ok_r, hover[1]);
    }

    /// Handles a key: typing, Enter (submit) and Escape (cancel).
    pub fn key(&mut self, k: Key) -> DialogEvent {
        field_key(&mut self.field, k)
    }

    /// Handles a press at (x, y): the buttons, or the cursor in the field.
    pub fn press(&mut self, text: &Text, x: f32, y: f32) -> DialogEvent {
        if inside(self.ok_r, x, y) {
            DialogEvent::Submit
        } else if inside(self.cancel_r, x, y) {
            DialogEvent::Cancel
        } else {
            if inside(self.field_r, x, y) {
                self.field.click(text, self.field_r, x, FIELD_TEXT);
            }
            DialogEvent::None
        }
    }
}

// ---------- Form ----------

/// The kind of a [`Form`] field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FormKind {
    Text,
    /// Text shown as dots.
    Password,
    /// An on/off switch ([`ToggleRow`]).
    Toggle,
    /// One of a few names, in a drop-down list.
    Choice,
}

/// One field of a [`Form`].
#[derive(Clone, Debug)]
pub struct FormField {
    pub kind: FormKind,
    pub label: String,
    pub hint: String,
    pub field: TextField,
    pub on: bool,
    /// The names of a [`FormKind::Choice`] and the chosen one.
    pub options: Vec<String>,
    pub chosen: usize,
    toggle: ToggleRow,
    hint_lines: Vec<(usize, usize)>,
    /// The control's rectangle (the text box, or the whole toggle row), in the
    /// form's content (scrolled with [`Form::scroll`]).
    pub rect: R,
    top: f32,
}

/// What a press hit in a [`Form`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum FormPart {
    Field(usize),
    Cancel,
    Submit,
}

const FORM_LABEL: f32 = 12.5;
const FORM_HINT: f32 = 12.0;
const FORM_HINT_LINE: f32 = 16.0;
const FORM_GAP: f32 = 14.0;

/// A small form in a dialog: text, password, on/off and choice fields with
/// labels and hints, an optional note and an error line, Cancel and a submit button
/// (LiteAura: `formDialog`). The body scrolls when the window is short.
///
/// ```ignore
/// let mut f = Form::new("Add an account", "Connect", "Cancel")
///     .text("Server address", "", "https://...")
///     .password("Password", "")
///     .toggle("Upload the contacts on this device", "", false);
/// f.layout(&text, w, h);
/// f.paint(cv, &mut text, (0.0, 0.0, w, h), |part| fx.get(part));
/// for (r, part) in f.parts() { /* hits */ }
/// if f.key(key) == DialogEvent::Submit { connect(f.value(0), f.value(1), f.is_on(2)) }
/// ```
#[derive(Debug)]
pub struct Form {
    pub title: String,
    pub note: String,
    /// Shown in the danger color under the fields (a wrong password, say).
    pub error: String,
    pub submit: String,
    pub cancel: String,
    /// The submit button is a destructive action.
    pub danger: bool,
    /// While true the buttons are drawn disabled and ignore presses (the app
    /// works on the values).
    pub busy: bool,
    pub fields: Vec<FormField>,
    focus: Option<usize>,
    note_lines: Vec<(usize, usize)>,
    error_lines: Vec<(usize, usize)>,
    pub card: R,
    /// The scrolled area between the title and the buttons.
    pub body: R,
    pub cancel_r: R,
    pub submit_r: R,
    pub scroll: Scroll,
    /// The open list of a choice, the row under the pointer, the window.
    menu: Option<(usize, Menu)>,
    menu_hover: Option<usize>,
    win: (f32, f32),
}

impl Form {
    pub fn new(title: &str, submit: &str, cancel: &str) -> Form {
        let zero = (0.0, 0.0, 0.0, 0.0);
        Form {
            title: title.to_string(),
            note: String::new(),
            error: String::new(),
            submit: submit.to_string(),
            cancel: cancel.to_string(),
            danger: false,
            busy: false,
            fields: Vec::new(),
            focus: None,
            note_lines: Vec::new(),
            error_lines: Vec::new(),
            card: zero,
            body: zero,
            cancel_r: zero,
            submit_r: zero,
            scroll: Scroll::default(),
            menu: None,
            menu_hover: None,
            win: (0.0, 0.0),
        }
    }

    fn push(mut self, kind: FormKind, label: &str, value: &str, hint: &str, on: bool) -> Form {
        let mut field = TextField::new(value);
        field.secret = kind == FormKind::Password;
        let toggle = ToggleRow::new(label, hint);
        let zero = (0.0, 0.0, 0.0, 0.0);
        self.fields.push(FormField { kind, label: label.to_string(), hint: hint.to_string(), field, on, options: Vec::new(), chosen: 0, toggle, hint_lines: Vec::new(), rect: zero, top: 0.0 });
        if self.focus.is_none() && !matches!(kind, FormKind::Toggle | FormKind::Choice) {
            let i = self.fields.len() - 1;
            self.set_focus(Some(i));
        }
        self
    }

    /// Adds a text field with `value` and a `hint` under it ("" for none).
    pub fn text(self, label: &str, value: &str, hint: &str) -> Form {
        self.push(FormKind::Text, label, value, hint, false)
    }

    /// Adds a password field.
    pub fn password(self, label: &str, hint: &str) -> Form {
        self.push(FormKind::Password, label, "", hint, false)
    }

    /// Adds an on/off switch.
    pub fn toggle(self, label: &str, hint: &str, on: bool) -> Form {
        self.push(FormKind::Toggle, label, "", hint, on)
    }

    /// Adds a choice among `options`.
    pub fn choice(self, label: &str, options: &[&str], chosen: usize) -> Form {
        let mut f = self.push(FormKind::Choice, label, "", "", false);
        if let Some(c) = f.fields.last_mut() {
            (c.options, c.chosen) = (options.iter().map(|s| s.to_string()).collect(), chosen);
        }
        f
    }

    /// The chosen option of choice `i`.
    pub fn chosen(&self, i: usize) -> usize {
        self.fields.get(i).map_or(0, |f| f.chosen)
    }

    /// The pointer moved while the list of a choice is open; whether to repaint.
    pub fn hover_at(&mut self, x: f32, y: f32) -> bool {
        let Some((_, m)) = &self.menu else { return false };
        let at = (0..m.items.len()).find(|&i| m.row_rect(i).is_some_and(|r| inside(r, x, y)));
        std::mem::replace(&mut self.menu_hover, at) != at
    }

    fn open_choice(&mut self, text: &Text, i: usize) {
        let off = self.scroll.offset();
        let f = &self.fields[i];
        let r = (f.rect.0, f.rect.1 - off, f.rect.2, f.rect.3);
        self.menu = Some((i, Menu::open(text, &f.options, Some(f.chosen), r, self.win)));
        self.menu_hover = None;
    }

    /// The text of field `i` ("" for a switch or no such field).
    pub fn value(&self, i: usize) -> &str {
        self.fields.get(i).map(|f| f.field.text()).unwrap_or("")
    }

    /// Whether switch `i` is on.
    pub fn is_on(&self, i: usize) -> bool {
        self.fields.get(i).is_some_and(|f| f.on)
    }

    /// The field with the keyboard.
    pub fn focus(&self) -> Option<usize> {
        self.focus
    }

    pub fn set_focus(&mut self, i: Option<usize>) {
        for (k, f) in self.fields.iter_mut().enumerate() {
            f.field.focused = Some(k) == i;
        }
        self.focus = i;
    }

    /// Places the dialog in a `w`×`h` window.
    pub fn layout(&mut self, text: &Text, w: f32, h: f32) {
        if self.win != (w, h) {
            (self.win, self.menu) = ((w, h), None);
        }
        let cw = (w - 48.0).clamp(240.0, 440.0).min(w - 16.0);
        let inner = cw - 2.0 * PAD;
        text.wrap(&self.note, FORM_HINT, Weight::Regular, inner, &mut self.note_lines);
        text.wrap(&self.error, FORM_HINT, Weight::Medium, inner, &mut self.error_lines);
        let mut y = 0.0;
        if !self.note_lines.is_empty() {
            y += self.note_lines.len() as f32 * theme::line(FORM_HINT_LINE) + FORM_GAP;
        }
        for f in &mut self.fields {
            f.top = y;
            match f.kind {
                FormKind::Toggle => {
                    let th = f.toggle.layout(text, inner);
                    f.rect = (0.0, y, inner, th);
                    y += th + FORM_GAP;
                }
                _ => {
                    y += 20.0;
                    f.rect = (0.0, y, inner, FIELD_H);
                    y += FIELD_H;
                    text.wrap(&f.hint, FORM_HINT, Weight::Regular, inner, &mut f.hint_lines);
                    if !f.hint_lines.is_empty() {
                        y += 4.0 + f.hint_lines.len() as f32 * theme::line(FORM_HINT_LINE);
                    }
                    y += FORM_GAP;
                }
            }
        }
        if !self.error_lines.is_empty() {
            y += self.error_lines.len() as f32 * theme::line(FORM_HINT_LINE) + 4.0;
        }
        let content = (y - FORM_GAP).max(0.0) + 4.0;
        let ch = (TITLE_H + content + 2.0 * PAD + BUTTON_H).min(h - 16.0);
        self.card = (((w - cw) / 2.0).round(), ((h - ch) / 2.0).max(8.0).round(), cw.round(), ch.round());
        let c = self.card;
        self.body = (c.0 + PAD, c.1 + TITLE_H, inner, (c.3 - TITLE_H - BUTTON_H - 2.0 * PAD + 4.0).max(0.0));
        self.scroll.layout(content, self.body.3);
        for f in &mut self.fields {
            f.rect.0 = self.body.0;
            f.rect.1 += self.body.1;
            f.top += self.body.1;
        }
        let bs = buttons(text, c, &[&self.cancel, &self.submit]);
        self.cancel_r = bs[0];
        self.submit_r = bs[1];
    }

    /// Rectangles to hit-test, on screen (the visible part of the fields).
    pub fn parts(&self) -> Vec<(R, FormPart)> {
        let off = self.scroll.offset();
        let mut out = Vec::with_capacity(self.fields.len() + 2);
        for (i, f) in self.fields.iter().enumerate() {
            let r = (f.rect.0, f.rect.1 - off, f.rect.2, f.rect.3);
            let top = r.1.max(self.body.1);
            let bottom = (r.1 + r.3).min(self.body.1 + self.body.3);
            if bottom > top {
                out.push(((r.0, top, r.2, bottom - top), FormPart::Field(i)));
            }
        }
        out.push((self.cancel_r, FormPart::Cancel));
        out.push((self.submit_r, FormPart::Submit));
        out
    }

    /// Paints the veil over `window` and the form; `hover` of each part.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, window: R, hover: impl Fn(FormPart) -> f32) {
        frame(cv, text, (window.2, window.3), self.card, &self.title);
        let th = theme::current();
        let off = self.scroll.offset();
        let (fg, muted, danger) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.danger"));
        let b = self.body;
        crate::canvas::clipped(cv, b, |cv| {
            cv.shifted(0.0, -off, |cv| {
                let mut y = b.1;
                for &(s, e) in &self.note_lines {
                    if let Some(line) = self.note.get(s..e) {
                        text.draw(cv, line, b.0, (y + FORM_HINT).round(), FORM_HINT, Weight::Regular, muted);
                    }
                    y += theme::line(FORM_HINT_LINE);
                }
                let mut bottom = y;
                for (i, f) in self.fields.iter().enumerate() {
                    let hv = hover(FormPart::Field(i));
                    match f.kind {
                        FormKind::Toggle => f.toggle.paint(cv, text, f.rect, if f.on { 1.0 } else { 0.0 }, hv),
                        _ => {
                            text.draw_fit(cv, &f.label, b.0, (f.top + 14.0).round(), FORM_LABEL, Weight::Medium, fg, b.2);
                            if f.kind == FormKind::Choice {
                                let open = self.menu.as_ref().is_some_and(|(k, _)| *k == i) || self.focus == Some(i);
                                Select::new(f.options.get(f.chosen).map_or("", String::as_str)).open(open).paint(cv, text, f.rect, hv);
                            } else {
                                f.field.paint(cv, text, f.rect, FIELD_TEXT, "");
                            }
                            let mut hy = f.rect.1 + f.rect.3 + 4.0;
                            for &(s, e) in &f.hint_lines {
                                if let Some(line) = f.hint.get(s..e) {
                                    text.draw(cv, line, b.0, (hy + FORM_HINT).round(), FORM_HINT, Weight::Regular, muted);
                                }
                                hy += theme::line(FORM_HINT_LINE);
                            }
                        }
                    }
                    bottom = f.rect.1 + f.rect.3 + if f.hint_lines.is_empty() { 0.0 } else { 4.0 + f.hint_lines.len() as f32 * theme::line(FORM_HINT_LINE) };
                }
                let mut y = bottom + FORM_GAP;
                for &(s, e) in &self.error_lines {
                    if let Some(line) = self.error.get(s..e) {
                        text.draw(cv, line, b.0, (y + FORM_HINT).round(), FORM_HINT, Weight::Medium, danger);
                    }
                    y += theme::line(FORM_HINT_LINE);
                }
            });
        });
        if self.scroll.scrolls() {
            self.scroll.paint_bar(cv, (b.0, b.1, b.2 + PAD - 4.0, b.3));
        }
        Button::new(&self.cancel, ButtonKind::Secondary).disabled(self.busy).paint(cv, text, self.cancel_r, hover(FormPart::Cancel));
        let kind = if self.danger { ButtonKind::Danger } else { ButtonKind::Primary };
        Button::new(&self.submit, kind).disabled(self.busy).paint(cv, text, self.submit_r, hover(FormPart::Submit));
        if let Some((_, m)) = &self.menu {
            m.paint(cv, text, |i| (self.menu_hover == Some(i)) as u8 as f32);
        }
    }

    /// Handles a key: typing in the focused field, Tab and Shift+Tab between
    /// fields, Space on a focused switch, Enter (submit), Escape (cancel).
    pub fn key(&mut self, k: Key) -> DialogEvent {
        if k.code == code::ESC {
            return if self.menu.take().is_some() { DialogEvent::Changed } else { DialogEvent::Cancel };
        }
        if self.busy {
            return DialogEvent::None;
        }
        if k.code == code::TAB && !self.fields.is_empty() {
            let n = self.fields.len();
            let cur = self.focus.unwrap_or(if k.shift { 0 } else { n - 1 });
            let next = if k.shift { (cur + n - 1) % n } else { (cur + 1) % n };
            self.set_focus(Some(next));
            self.reveal(next);
            return DialogEvent::None;
        }
        let Some(i) = self.focus else {
            return if k.code == code::ENTER { DialogEvent::Submit } else { DialogEvent::None };
        };
        let f = &mut self.fields[i];
        if f.kind == FormKind::Toggle {
            return match k.code {
                code::ENTER => DialogEvent::Submit,
                _ if k.ch == Some(' ') => {
                    f.on = !f.on;
                    DialogEvent::Changed
                }
                _ => DialogEvent::None,
            };
        }
        if f.kind == FormKind::Choice {
            let to = match k.code {
                code::ENTER => return DialogEvent::Submit,
                code::UP => f.chosen.saturating_sub(1),
                code::DOWN => (f.chosen + 1).min(f.options.len().saturating_sub(1)),
                _ => return DialogEvent::None,
            };
            self.menu = None;
            return if std::mem::replace(&mut f.chosen, to) == to { DialogEvent::None } else { DialogEvent::Changed };
        }
        field_key(&mut f.field, k)
    }

    /// Scrolls the body so field `i` shows.
    fn reveal(&mut self, i: usize) {
        if let Some(f) = self.fields.get(i) {
            let (top, bottom) = (f.top - self.body.1, f.rect.1 + f.rect.3 - self.body.1);
            self.scroll.reveal(top, bottom);
        }
    }

    /// Handles a press at (x, y): a button, a field (focus and cursor), a
    /// switch (flipped).
    pub fn press(&mut self, text: &Text, x: f32, y: f32) -> DialogEvent {
        if let Some((i, m)) = self.menu.take() {
            if let Some(k) = (0..m.items.len()).find(|&k| m.row_rect(k).is_some_and(|r| inside(r, x, y))) {
                self.fields[i].chosen = k;
            }
            return DialogEvent::Changed;
        }
        let hit = self.parts().into_iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, p)| p);
        match hit {
            Some(FormPart::Submit) if !self.busy => DialogEvent::Submit,
            Some(FormPart::Cancel) if !self.busy => DialogEvent::Cancel,
            Some(FormPart::Field(i)) if !self.busy => {
                self.set_focus(Some(i));
                let off = self.scroll.offset();
                let f = &mut self.fields[i];
                if f.kind == FormKind::Toggle {
                    f.on = !f.on;
                    return DialogEvent::Changed;
                }
                if f.kind == FormKind::Choice {
                    self.open_choice(text, i);
                    return DialogEvent::Changed;
                }
                let r = (f.rect.0, f.rect.1 - off, f.rect.2, f.rect.3);
                f.field.click(text, r, x, FIELD_TEXT);
                DialogEvent::None
            }
            _ => DialogEvent::None,
        }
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

    #[test]
    fn a_question_is_the_title_and_the_rest_its_text() {
        let cut = |s: &str| {
            let (a, b) = Words::split(s);
            (s[..a].to_string(), s[b..].to_string())
        };
        assert_eq!(cut("Delete \"A?b\"? It goes to the trash."), ("Delete \"A?b\"?".into(), "It goes to the trash.".into()));
        assert_eq!(cut("Name\nOf the folder"), ("Name".into(), "Of the folder".into()));
        assert_eq!(cut("New name"), ("New name".into(), String::new()));
        let long = "a word and ".repeat(12);
        assert_eq!(cut(&long).0, "");
    }

    fn key(code: u32, ch: Option<char>) -> Key {
        Key { code, ch, letter: ch, ctrl: false, shift: false, alt: false }
    }

    #[test]
    fn prompt_types_submits_and_cancels() {
        let mut p = Prompt::new("Name".into(), "Fr", "Save", "Cancel");
        assert!(p.field.focused);
        assert_eq!(p.key(key(0, Some('x'))), DialogEvent::Changed);
        assert_eq!(p.value(), "Frx");
        assert_eq!(p.key(key(code::ENTER, None)), DialogEvent::Submit);
        assert_eq!(p.key(key(code::ESC, None)), DialogEvent::Cancel);
    }

    #[test]
    fn form_opens_a_list_of_choices() {
        let text = Text::new();
        let mut f = Form::new("Place", "Save", "Cancel").choice("Kind", &["One", "Two", "Three"], 0).text("Name", "", "");
        f.layout(&text, 800.0, 600.0);
        assert_eq!(f.focus(), Some(1));
        let r = f.fields[0].rect;
        assert_eq!(f.press(&text, r.0 + 5.0, r.1 + 5.0), DialogEvent::Changed);
        let row = f.menu.as_ref().and_then(|(_, m)| m.row_rect(2)).unwrap();
        assert!(f.hover_at(row.0 + 5.0, row.1 + 5.0) && !f.hover_at(row.0 + 6.0, row.1 + 5.0));
        f.press(&text, row.0 + 5.0, row.1 + 5.0);
        assert_eq!((f.chosen(0), f.menu.is_some()), (2, false));
        assert_eq!(f.key(key(code::UP, None)), DialogEvent::Changed);
        assert_eq!(f.chosen(0), 1);
    }

    #[test]
    fn form_moves_focus_and_flips_switches() {
        let mut f = Form::new("Account", "Connect", "Cancel").text("URL", "https://", "").password("Password", "").toggle("Upload", "", false);
        // The first text field takes the keyboard.
        assert_eq!(f.focus(), Some(0));
        assert!(f.fields[1].field.secret);
        f.key(key(code::TAB, None));
        assert_eq!(f.focus(), Some(1));
        f.key(key(0, Some('p')));
        assert_eq!(f.value(1), "p");
        f.key(key(code::TAB, None));
        assert_eq!(f.key(key(0, Some(' '))), DialogEvent::Changed);
        assert!(f.is_on(2));
        f.key(key(code::TAB, None));
        assert_eq!(f.focus(), Some(0));
        f.busy = true;
        assert_eq!(f.key(key(code::ENTER, None)), DialogEvent::None);
        assert_eq!(f.key(key(code::ESC, None)), DialogEvent::Cancel);
    }
}
