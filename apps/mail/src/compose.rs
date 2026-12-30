//! The compose: a new message, a reply, a forward or a draft (LiteAura's
//! `openCompose`, `compose-html.js` and `recipients.js`).
//!
//! A wide card over the window: the sending address, To, Cc and Bcc (each
//! completing the address being typed from Contacts and the mail seen in
//! this window), the subject, the formatting bar, the message, the attached
//! files and Discard, Attach and Send. Ctrl+Enter sends; Escape or the close
//! button keeps what was typed as a draft (saved two seconds after the last
//! change while open, and to the server's Drafts when it closes).
//!
//! LiteAura's compose is a rich-text editor in the browser; lite-ui's text
//! area is plain text, so the formatting bar writes light markup into the
//! text (`**bold**`, `*italic*`, `++underline++`, `- ` lists, `> ` quotes,
//! `[text](address)` links: see `lite_mail_core::markup`), and the message
//! goes out as HTML with its plain-text twin, as LiteAura's did.

use std::time::{Duration, Instant};

use lite_mail_core::attach::{self, OutAttachment};
use lite_mail_core::markup::{self, LineKind};
use lite_ui::anim::Fades;
use lite_ui::app::{Pointer, BTN_LEFT};
use lite_ui::autocomplete::{AcKey, Autocomplete, Suggestion};
use lite_ui::button::{tool_button, Button, ButtonKind};
use lite_ui::canvas::clipped;
use lite_ui::data;
use lite_ui::field::{FieldEvent, TextField};
use lite_ui::icons::IconFn;
use lite_ui::keys::{code, Key};
use lite_ui::overlay::Modal;
use lite_ui::textarea::{TaEvent, TaStyle, TextArea};
use lite_ui::{inside, theme, Canvas, Text, Weight, R};

use crate::model::format_size;
use crate::{icons, t};

/// Drafts are saved this long after the last change.
pub const SAVE_DELAY: Duration = Duration::from_secs(2);
const ROW_H: f32 = 34.0;
const GAP: f32 = 8.0;
const LABEL_W: f32 = 46.0;
const TOOL: f32 = 30.0;
const CHIP_H: f32 = 30.0;
const FIELD_TEXT: f32 = 13.5;

/// The fields of the compose, in Tab order.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Field {
    To,
    Cc,
    Bcc,
    Subject,
    Body,
}

/// The formatting bar's commands.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Fmt {
    Bold,
    Italic,
    Underline,
    Bullets,
    Numbers,
    Quote,
    Link,
    Clear,
}

const FORMATS: [(Fmt, &str); 8] = [
    (Fmt::Bold, "plugin.mail.compose.bold"),
    (Fmt::Italic, "plugin.mail.compose.italic"),
    (Fmt::Underline, "plugin.mail.compose.underline"),
    (Fmt::Bullets, "plugin.mail.compose.bulletList"),
    (Fmt::Numbers, "plugin.mail.compose.numberedList"),
    (Fmt::Quote, "plugin.mail.compose.quote"),
    (Fmt::Link, "plugin.mail.compose.link"),
    (Fmt::Clear, "plugin.mail.compose.clearFormat"),
];

fn fmt_icon(f: Fmt) -> IconFn {
    match f {
        Fmt::Bold => icons::bold,
        Fmt::Italic => icons::italic,
        Fmt::Underline => icons::underline,
        Fmt::Bullets => icons::list,
        Fmt::Numbers => icons::list_ordered,
        Fmt::Quote => icons::quote,
        Fmt::Link => icons::link,
        Fmt::Clear => icons::clear_format,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum CHit {
    Field(Field),
    Format(Fmt),
    /// The remove button of attached file `n`.
    RemoveFile(u16),
    Discard,
    Attach,
    Send,
    Close,
    Suggestion(u16),
    Card,
}

/// What the app does after an input.
#[derive(Clone, Debug, PartialEq)]
pub enum CEvent {
    None,
    /// Repaint this area (the whole window for `None`).
    Repaint(Option<R>),
    /// The text changed: save a draft soon (and repaint).
    Changed,
    /// The address being typed in a field changed: complete `query`.
    Complete(String),
    /// Close, keeping a draft.
    Close,
    /// Discard (ask first when anything was typed).
    Discard,
    Attach,
    Send,
    /// Ask for a link address for the selection.
    Link,
    Paste,
    Copy(String),
}

/// Where the compose came from: the threading of what it answers.
#[derive(Clone, Debug, Default)]
pub struct Origin {
    pub draft_id: Option<String>,
    pub reply_ref: Option<(String, String)>,
    pub forward_ref: Option<(String, String)>,
    pub in_reply_to: String,
    pub references: Vec<String>,
}

/// What a compose opens with.
#[derive(Clone, Debug, Default)]
pub struct Prefill {
    pub title: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub body: String,
    pub origin: Origin,
}

impl Prefill {
    /// What a `mailto:` link asks for (RFC 6068); `None` when it is not one.
    /// Attachments and other headers it may name are left out.
    pub fn mailto(link: &str) -> Option<Prefill> {
        let scheme = link.get(..7).filter(|s| s.eq_ignore_ascii_case("mailto:"))?;
        let (to, query) = link[scheme.len()..].split_once('?').unwrap_or((&link[scheme.len()..], ""));
        let text = |s: &str| lite_core::open::unpercent(s).replace("\r\n", "\n").replace('\0', "");
        // One line: a header cannot carry another.
        let line = |s: &str| text(s).replace(['\n', '\r'], " ").trim().to_string();
        let mut p = Prefill { to: line(to), ..Prefill::default() };
        for (k, v) in query.split('&').filter_map(|kv| kv.split_once('=')) {
            let add = |f: &mut String| {
                let v = line(v);
                *f = if f.is_empty() { v } else { format!("{f}, {v}") };
            };
            match k.to_ascii_lowercase().as_str() {
                "to" => add(&mut p.to),
                "cc" => add(&mut p.cc),
                "bcc" => add(&mut p.bcc),
                "subject" => p.subject = line(v),
                "body" => p.body = text(v),
                _ => {}
            }
        }
        Some(p)
    }
}

pub struct Compose {
    pub title: String,
    pub account_id: String,
    pub from: String,
    pub to: TextField,
    pub cc: TextField,
    pub bcc: TextField,
    pub subject: TextField,
    pub body: TextArea,
    pub files: Vec<OutAttachment>,
    pub origin: Origin,
    /// The snapshot it opened with and the one saved last.
    baseline: String,
    saved: String,
    /// Sent, discarded or closed: no more saves.
    pub done: bool,
    /// A send is on its way.
    pub sending: bool,
    pub save_due: Option<Instant>,
    /// Bumped on every open (a draft save answering an older compose is ignored).
    pub gen: u64,
    pub focus: Option<Field>,
    pub ac: Autocomplete,
    pub ac_for: Field,
    pub suggestions: Vec<markup::Suggestion>,
    modal: Modal,
    rects: Vec<(R, CHit)>,
    files_r: Vec<R>,
    from_y: f32,
    fx: Fades<CHit>,
    win: (f32, f32),
    /// Its place on a board, and whether there is room for the words only.
    pub board: Option<(R, bool)>,
}

impl Compose {
    pub fn new(text: &Text, account_id: &str, from: &str, p: Prefill, gen: u64) -> Compose {
        let field = |s: &str| {
            let mut f = TextField::new(s);
            f.max_len = 4000;
            f
        };
        let mut body = TextArea::new(TaStyle::field(14.0));
        body.ctrl_enter_submits = true;
        body.max_len = 2_000_000;
        body.set_text(&p.body, text);
        let title = if !p.title.is_empty() {
            p.title
        } else if p.origin.draft_id.is_some() {
            t("plugin.mail.compose.draftTitle").to_string()
        } else {
            t("plugin.mail.compose.title").to_string()
        };
        let mut c = Compose {
            title,
            account_id: account_id.to_string(),
            from: from.to_string(),
            to: field(&p.to),
            cc: field(&p.cc),
            bcc: field(&p.bcc),
            subject: field(&p.subject),
            body,
            files: Vec::new(),
            origin: p.origin,
            baseline: String::new(),
            saved: String::new(),
            done: false,
            sending: false,
            save_due: None,
            gen,
            focus: None,
            ac: Autocomplete::new(t("plugin.mail.compose.suggestions")),
            ac_for: Field::To,
            suggestions: Vec::new(),
            modal: Modal::place((0.0, 0.0), true, 0.0),
            rects: Vec::new(),
            files_r: Vec::new(),
            from_y: 0.0,
            fx: Fades::default(),
            win: (0.0, 0.0),
            board: None,
        };
        c.baseline = c.snapshot();
        if c.origin.draft_id.is_some() {
            c.saved = c.baseline.clone();
        }
        // A reply starts in the message, above the quote; a new one in To.
        let start = if p.to.is_empty() { Field::To } else { Field::Body };
        c.set_focus(start, text);
        if start == Field::Body {
            c.body.set_selection_offsets(0, 0, text);
        }
        c
    }

    /// The fields as a draft compares them.
    pub fn snapshot(&self) -> String {
        format!("{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}", self.to.text(), self.cc.text(), self.bcc.text(), self.subject.text(), self.body.text(), self.files.len())
    }

    /// Anything typed since it opened (or a draft already saved).
    pub fn touched(&self) -> bool {
        self.snapshot() != self.baseline || self.origin.draft_id.is_some()
    }

    /// Whether a save is due: changed since the last save, and not untouched.
    pub fn needs_save(&self, flush: bool) -> bool {
        if self.done && !flush {
            return false;
        }
        let snap = self.snapshot();
        if self.origin.draft_id.is_none() && snap == self.baseline {
            return false;
        }
        flush || snap != self.saved
    }

    /// As it was saved last.
    pub fn unchanged(&self) -> bool {
        self.snapshot() == self.saved
    }

    /// Nothing is being written: the keys are not for it.
    pub fn rest(&mut self) {
        for f in [Field::To, Field::Cc, Field::Bcc, Field::Subject] {
            if let Some(tf) = self.field_mut(f) {
                tf.focused = false;
            }
        }
        self.body.focused = false;
        self.focus = None;
        self.ac.close();
    }

    pub fn dragging(&self) -> bool {
        self.body.dragging()
    }

    /// The addresses that are offered, over everything.
    pub fn paint_offers(&self, cv: &mut Canvas, text: &mut Text) {
        self.ac.paint(cv, text);
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.snapshot();
    }

    /// The draft as the core stores it.
    pub fn draft(&self, flush: bool) -> lite_mail_core::drafts::DraftInput {
        let text = self.body.text();
        lite_mail_core::drafts::DraftInput {
            id: self.origin.draft_id.clone(),
            account_id: Some(self.account_id.clone()),
            to: markup::parse_addresses(self.to.text()),
            cc: markup::parse_addresses(self.cc.text()),
            bcc: markup::parse_addresses(self.bcc.text()),
            subject: self.subject.text().trim().to_string(),
            body: markup::to_plain(&text),
            html: Some(markup::to_html(&text)),
            in_reply_to: Some(self.origin.in_reply_to.clone()).filter(|s| !s.is_empty()),
            references: self.origin.references.clone(),
            reply_folder: self.origin.reply_ref.as_ref().map(|r| r.0.clone()),
            reply_uid: self.origin.reply_ref.as_ref().map(|r| r.1.clone()),
            flush,
        }
    }

    /// What a send carries.
    pub fn send_input(&self) -> lite_mail_core::api::SendInput {
        let text = self.body.text();
        lite_mail_core::api::SendInput {
            account: Some(self.account_id.clone()),
            to: markup::parse_addresses(self.to.text()),
            cc: markup::parse_addresses(self.cc.text()),
            bcc: markup::parse_addresses(self.bcc.text()),
            subject: self.subject.text().trim().to_string(),
            text: markup::to_plain(&text),
            html: Some(markup::to_html(&text)),
            reply_to: self.origin.reply_ref.clone(),
            forward_of: self.origin.forward_ref.clone(),
            in_reply_to: Some(self.origin.in_reply_to.clone()).filter(|s| !s.is_empty()),
            references: self.origin.references.clone(),
            draft_id: self.origin.draft_id.clone(),
        }
    }

    /// Adds files (the same name and size only once); false when the total
    /// would pass the send limit.
    pub fn add_files(&mut self, files: Vec<OutAttachment>) -> bool {
        let mut ok = true;
        for f in files {
            if self.files.iter().any(|x| x.filename == f.filename && x.bytes.len() == f.bytes.len()) {
                continue;
            }
            let total: usize = self.files.iter().map(|x| x.bytes.len()).sum::<usize>() + f.bytes.len();
            if total > attach::MAX_ATTACHMENTS_BYTES {
                ok = false;
                continue;
            }
            self.files.push(f);
        }
        ok
    }

    fn field_mut(&mut self, f: Field) -> Option<&mut TextField> {
        match f {
            Field::To => Some(&mut self.to),
            Field::Cc => Some(&mut self.cc),
            Field::Bcc => Some(&mut self.bcc),
            Field::Subject => Some(&mut self.subject),
            Field::Body => None,
        }
    }

    pub fn set_focus(&mut self, f: Field, _text: &Text) {
        for k in [Field::To, Field::Cc, Field::Bcc, Field::Subject] {
            if let Some(tf) = self.field_mut(k) {
                tf.focused = k == f;
            }
        }
        self.body.focused = f == Field::Body;
        if self.focus != Some(f) {
            self.ac.close();
        }
        self.focus = Some(f);
    }

    // ---------- Layout ----------

    pub fn layout(&mut self, text: &Text, w: f32, h: f32) {
        self.win = (w, h);
        if let Some((r, small)) = self.board {
            return self.lay_board(text, r, small);
        }
        let bw = Modal::body_width(w, true);
        let max_h = (h - 24.0).clamp(0.0, 720.0);
        let (_, py) = Modal::padding(w);
        let overhead = 2.0 * py + 34.0 + 20.0;
        let files_h = self.files_height(text, bw);
        // From, three address rows, the subject, the bar, files, actions.
        let fixed = 18.0 + GAP + 4.0 * (ROW_H + GAP) + TOOL + GAP + files_h + GAP + 36.0;
        let body_h = (max_h - overhead - fixed).max(72.0);
        self.modal = Modal::place((w, h), true, fixed + body_h);
        let b = self.modal.body;
        let mut rects = Vec::new();
        let mut y = b.1;
        self.from_y = y + 13.0;
        y += 18.0 + GAP;
        for f in [Field::To, Field::Cc, Field::Bcc] {
            rects.push(((b.0 + LABEL_W, y, b.2 - LABEL_W, ROW_H), CHit::Field(f)));
            y += ROW_H + GAP;
        }
        rects.push(((b.0, y, b.2, ROW_H), CHit::Field(Field::Subject)));
        y += ROW_H + GAP;
        for (i, (f, _)) in FORMATS.iter().enumerate() {
            rects.push(((b.0 + i as f32 * (TOOL + 2.0), y, TOOL, TOOL), CHit::Format(*f)));
        }
        y += TOOL + GAP;
        let body_r = (b.0, y, b.2, (b.1 + b.3 - y - GAP - files_h - GAP - 36.0).max(48.0));
        self.body.set_rect(body_r, text);
        rects.push((body_r, CHit::Field(Field::Body)));
        y = body_r.1 + body_r.3 + GAP;
        self.files_r.clear();
        if !self.files.is_empty() {
            let widths: Vec<f32> = self.files.iter().map(|f| data::chip_width(text, &file_label(f), true, true).min(b.2)).collect();
            data::flow(widths, b.0, y, b.2, CHIP_H, 6.0, &mut self.files_r);
            for (i, r) in self.files_r.iter().enumerate() {
                rects.push((data::chip_close_rect(*r), CHit::RemoveFile(i as u16)));
            }
            y += files_h + GAP;
        }
        let ay = (b.1 + b.3 - 36.0).max(y);
        let send_w = Button::new(t("plugin.mail.compose.send"), ButtonKind::Primary).icon(icons::send).width(text);
        rects.push(((b.0 + b.2 - send_w, ay, send_w, 36.0), CHit::Send));
        rects.push(((b.0, ay, 36.0, 36.0), CHit::Discard));
        rects.push(((b.0 + 40.0, ay, 36.0, 36.0), CHit::Attach));
        rects.push((self.modal.close, CHit::Close));
        self.rects = rects;
        self.place_ac(text);
    }

    /// The same controls without the card, in `b`; the words and Send only when `small`.
    fn lay_board(&mut self, text: &Text, b: R, small: bool) {
        if b.2 <= 0.0 {
            // Not on the board now: nothing of it to touch.
            (self.modal.card, self.modal.body, self.modal.close) = Default::default();
            self.files_r.clear();
            self.rects.clear();
            return;
        }
        (self.modal.card, self.modal.body, self.modal.close) = (lite_ui::geom::inflate(b, 4.0), b, (0.0, 0.0, 0.0, 0.0));
        let send_w = Button::new(t("plugin.mail.compose.send"), ButtonKind::Primary).icon(icons::send).width(text);
        let bottom = b.1 + b.3;
        let mut rects = Vec::new();
        self.files_r.clear();
        if small {
            // Two rows of buttons beside the words where there is height, one where there is not.
            let two = b.3 >= 78.0;
            let side = if two { send_w.max(76.0) } else { send_w + 84.0 };
            let (right, y) = (b.0 + b.2, if two { b.1 } else { bottom - 36.0 });
            let body = (b.0, b.1, (b.2 - side - 12.0).max(80.0), b.3);
            self.body.set_rect(body, text);
            rects.push((body, CHit::Field(Field::Body)));
            rects.push(((right - send_w, bottom - 36.0, send_w, 36.0), CHit::Send));
            let x = if two { right } else { right - send_w - 8.0 };
            rects.push(((x - 76.0, y, 36.0, 36.0), CHit::Discard));
            rects.push(((x - 36.0, y, 36.0, 36.0), CHit::Attach));
            if self.focus.is_some_and(|f| f != Field::Body) {
                self.set_focus(Field::Body, text);
            }
            self.rects = rects;
            return;
        }
        let mut y = b.1;
        let line = |x: f32, y: f32, w: f32| (x + LABEL_W, y, w - LABEL_W, ROW_H);
        rects.push((line(b.0, y, b.2), CHit::Field(Field::To)));
        y += ROW_H + GAP;
        if b.2 >= 420.0 {
            let half = (b.2 - 12.0) / 2.0;
            rects.push((line(b.0, y, half), CHit::Field(Field::Cc)));
            rects.push((line(b.0 + half + 12.0, y, half), CHit::Field(Field::Bcc)));
        } else {
            rects.push((line(b.0, y, b.2), CHit::Field(Field::Cc)));
            y += ROW_H + GAP;
            rects.push((line(b.0, y, b.2), CHit::Field(Field::Bcc)));
        }
        y += ROW_H + GAP;
        rects.push(((b.0, y, b.2, ROW_H), CHit::Field(Field::Subject)));
        y += ROW_H + GAP;
        let step = (TOOL + 2.0).min(b.2 / FORMATS.len() as f32);
        for (i, (f, _)) in FORMATS.iter().enumerate() {
            rects.push(((b.0 + i as f32 * step, y, TOOL, TOOL), CHit::Format(*f)));
        }
        y += TOOL + GAP;
        let files_h = self.files_height(text, b.2);
        let foot = if files_h > 0.0 { files_h + GAP } else { 0.0 } + 36.0 + GAP;
        let body = (b.0, y, b.2, (bottom - y - foot).max(48.0));
        self.body.set_rect(body, text);
        rects.push((body, CHit::Field(Field::Body)));
        if !self.files.is_empty() {
            let widths: Vec<f32> = self.files.iter().map(|f| data::chip_width(text, &file_label(f), true, true).min(b.2)).collect();
            data::flow(widths, b.0, body.1 + body.3 + GAP, b.2, CHIP_H, 6.0, &mut self.files_r);
            rects.extend(self.files_r.iter().enumerate().map(|(i, r)| (data::chip_close_rect(*r), CHit::RemoveFile(i as u16))));
        }
        let ay = bottom - 36.0;
        rects.push(((b.0 + b.2 - send_w, ay, send_w, 36.0), CHit::Send));
        rects.push(((b.0, ay, 36.0, 36.0), CHit::Discard));
        rects.push(((b.0 + 40.0, ay, 36.0, 36.0), CHit::Attach));
        self.rects = rects;
        self.place_ac(text);
    }

    fn files_height(&self, text: &Text, w: f32) -> f32 {
        if self.files.is_empty() {
            return 0.0;
        }
        let widths: Vec<f32> = self.files.iter().map(|f| data::chip_width(text, &file_label(f), true, true).min(w)).collect();
        let mut out = Vec::new();
        data::flow(widths, 0.0, 0.0, w, CHIP_H, 6.0, &mut out)
    }

    fn rect(&self, h: CHit) -> Option<R> {
        self.rects.iter().find(|(_, x)| *x == h).map(|(r, _)| *r)
    }

    pub fn card(&self) -> R {
        self.modal.card
    }

    /// The whole area to repaint (the card and its shadow, the list).
    pub fn area(&self) -> R {
        (0.0, 0.0, self.win.0, self.win.1)
    }

    fn place_ac(&mut self, text: &Text) {
        if let Some(r) = self.rect(CHit::Field(self.ac_for)) {
            self.ac.place(text, r, self.win);
        }
    }

    /// The matches for the address being typed in the focused field.
    pub fn set_suggestions(&mut self, text: &Text, list: Vec<markup::Suggestion>) {
        let items = list
            .iter()
            .map(|s| {
                let title = if s.name.is_empty() { s.email.clone() } else { s.name.clone() };
                let sub = if s.name.is_empty() { String::new() } else { s.email.clone() };
                Suggestion { avatar: title.clone(), title, sub }
            })
            .collect();
        self.suggestions = list;
        self.ac.set(items);
        self.place_ac(text);
    }

    fn pick(&mut self, i: usize) -> CEvent {
        let Some(s) = self.suggestions.get(i).cloned() else { return CEvent::None };
        let f = self.ac_for;
        let addr = markup::format_address(&s.name, &s.email);
        if let Some(tf) = self.field_mut(f) {
            let value = tf.text().to_string();
            let caret = byte_of(&value, tf.cursor());
            let (next, at) = markup::replace_token(&value, caret, &addr);
            tf.set(&next);
            tf.set_cursor(next[..at].chars().count());
        }
        self.ac.close();
        self.suggestions.clear();
        CEvent::Changed
    }

    /// The address being typed in `f`, for the completion.
    fn query_of(&self, f: Field) -> Option<String> {
        let tf = match f {
            Field::To => &self.to,
            Field::Cc => &self.cc,
            Field::Bcc => &self.bcc,
            _ => return None,
        };
        let caret = byte_of(tf.text(), tf.cursor());
        let (_, _, q) = markup::current_token(tf.text(), caret);
        Some(q)
    }

    // ---------- Formatting ----------

    /// Runs a formatting command on the message (one undo step).
    pub fn format(&mut self, f: Fmt, text: &Text) -> CEvent {
        let value = self.body.text();
        let sel = self.body.selection_offsets();
        let (next, s) = match f {
            Fmt::Bold => markup::toggle_inline(&value, sel, "**"),
            Fmt::Italic => markup::toggle_inline(&value, sel, "*"),
            Fmt::Underline => markup::toggle_inline(&value, sel, "++"),
            Fmt::Bullets => markup::toggle_lines(&value, sel, LineKind::Bullets),
            Fmt::Numbers => markup::toggle_lines(&value, sel, LineKind::Numbers),
            Fmt::Quote => markup::toggle_lines(&value, sel, LineKind::Quote),
            Fmt::Clear => markup::clear(&value, sel),
            Fmt::Link => return CEvent::Link,
        };
        self.set_focus(Field::Body, text);
        if next != value {
            self.body.apply(&next, s, text);
            return CEvent::Changed;
        }
        self.body.set_selection_offsets(s.0, s.1, text);
        CEvent::Repaint(Some(self.body.rect()))
    }

    /// Links the selection (or inserts the address) to `url`.
    pub fn link(&mut self, url: &str, text: &Text) -> bool {
        let value = self.body.text();
        let sel = self.body.selection_offsets();
        let Some((next, s)) = markup::link(&value, sel, url) else { return false };
        self.set_focus(Field::Body, text);
        self.body.apply(&next, s, text);
        true
    }

    // ---------- Input ----------

    fn hit_at(&self, x: f32, y: f32) -> Option<CHit> {
        if let Some(i) = self.ac.row_at(x, y) {
            return Some(CHit::Suggestion(i as u16));
        }
        if let Some((_, h)) = self.rects.iter().rev().find(|(r, _)| inside(*r, x, y)) {
            return Some(*h);
        }
        inside(self.modal.card, x, y).then_some(CHit::Card)
    }

    pub fn animating(&self) -> bool {
        self.body.dragging() || self.body.scrolling()
    }

    pub fn tick(&mut self) -> Vec<R> {
        let mut out = Vec::new();
        for h in self.fx.running() {
            if let Some(r) = self.rect(h) {
                out.push(lite_ui::geom::inflate(r, 4.0));
            }
        }
        if self.body.scrolling() {
            out.push(self.body.rect());
        }
        out
    }

    pub fn pointer(&mut self, text: &Text, ev: Pointer, shift: bool) -> CEvent {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if self.body.dragging() {
                    if self.body.drag(x, y, text) {
                        return CEvent::Repaint(Some(self.body.rect()));
                    }
                    return CEvent::None;
                }
                if self.ac.pointer(x, y) {
                    return CEvent::Repaint(Some(self.ac.area()));
                }
                let h = self.hit_at(x, y).filter(|h| !matches!(h, CHit::Card | CHit::Field(_)));
                let changed = self.fx.hover(h);
                let rs: Vec<R> = changed.iter().filter_map(|h| self.rect(*h)).collect();
                if rs.is_empty() {
                    CEvent::None
                } else {
                    CEvent::Repaint(Some(bounds(&rs)))
                }
            }
            Pointer::Leave => {
                self.fx.hover(None);
                CEvent::Repaint(Some(self.modal.card))
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                let hit = self.hit_at(x, y);
                if !matches!(hit, Some(CHit::Suggestion(_))) && self.ac.is_open() {
                    self.ac.close();
                }
                match hit {
                    None => CEvent::None,
                    Some(CHit::Card) => CEvent::Repaint(None),
                    Some(CHit::Suggestion(i)) => self.pick(i as usize),
                    Some(CHit::Field(Field::Body)) => {
                        self.set_focus(Field::Body, text);
                        self.body.press(x, y, shift, text);
                        CEvent::Repaint(None)
                    }
                    Some(CHit::Field(f)) => {
                        self.set_focus(f, text);
                        let r = self.rect(CHit::Field(f)).unwrap_or_default();
                        if let Some(tf) = self.field_mut(f) {
                            tf.click(text, r, x, FIELD_TEXT);
                        }
                        CEvent::Repaint(None)
                    }
                    Some(CHit::Format(f)) => self.format(f, text),
                    Some(CHit::RemoveFile(i)) => {
                        if (i as usize) < self.files.len() {
                            self.files.remove(i as usize);
                            self.layout(text, self.win.0, self.win.1);
                            return CEvent::Changed;
                        }
                        CEvent::None
                    }
                    Some(CHit::Discard) => CEvent::Discard,
                    Some(CHit::Attach) => CEvent::Attach,
                    Some(CHit::Send) => CEvent::Send,
                    Some(CHit::Close) => CEvent::Close,
                }
            }
            Pointer::Release { .. } => {
                if self.body.dragging() {
                    self.body.release();
                }
                CEvent::None
            }
            Pointer::Scroll { dy } => {
                if self.ac.is_open() && self.ac.scroll(dy) {
                    return CEvent::Repaint(Some(self.ac.area()));
                }
                if self.body.scroll_by(dy) {
                    return CEvent::Repaint(Some(self.body.rect()));
                }
                CEvent::None
            }
            _ => CEvent::None,
        }
    }

    pub fn key(&mut self, text: &Text, k: Key) -> CEvent {
        if k.ctrl && k.code == code::ENTER {
            return CEvent::Send;
        }
        if let Some(f) = self.focus.filter(|f| matches!(f, Field::To | Field::Cc | Field::Bcc)) {
            if self.ac.is_open() {
                match self.ac.key(&k) {
                    AcKey::Pick(i) => return self.pick(i),
                    AcKey::Moved => return CEvent::Repaint(Some(self.ac.area())),
                    AcKey::Closed => return CEvent::Repaint(None),
                    AcKey::Ignored => {}
                }
            }
            let _ = f;
        }
        if k.code == code::ESC {
            return CEvent::Close;
        }
        if k.ctrl && !k.alt && self.focus == Some(Field::Body) {
            match k.letter {
                Some('b') => return self.format(Fmt::Bold, text),
                Some('i') => return self.format(Fmt::Italic, text),
                Some('u') => return self.format(Fmt::Underline, text),
                Some('k') => return CEvent::Link,
                _ => {}
            }
        }
        if k.code == code::TAB && self.focus != Some(Field::Body) {
            let order = [Field::To, Field::Cc, Field::Bcc, Field::Subject, Field::Body];
            let cur = order.iter().position(|f| Some(*f) == self.focus).unwrap_or(0);
            let next = if k.shift { (cur + order.len() - 1) % order.len() } else { (cur + 1) % order.len() };
            self.set_focus(order[next], text);
            return CEvent::Repaint(None);
        }
        match self.focus {
            Some(Field::Body) => match self.body.key(k, text) {
                TaEvent::Changed => CEvent::Changed,
                TaEvent::Moved => CEvent::Repaint(self.body.take_damage().or(Some(self.body.rect()))),
                TaEvent::Copy(s) => CEvent::Copy(s),
                TaEvent::Cut(s) => {
                    let _ = s.len();
                    CEvent::Copy(s)
                }
                TaEvent::Paste => CEvent::Paste,
                TaEvent::Submit => CEvent::Send,
                TaEvent::Ignored => {
                    if k.code == code::TAB && k.shift {
                        self.set_focus(Field::Subject, text);
                        return CEvent::Repaint(None);
                    }
                    CEvent::None
                }
            },
            Some(f) => {
                if k.ctrl && k.letter == Some('v') {
                    return CEvent::Paste;
                }
                let ev = self.field_mut(f).map(|tf| tf.key(k)).unwrap_or(FieldEvent::Ignored);
                match ev {
                    FieldEvent::Changed => match self.query_of(f) {
                        Some(q) => {
                            self.ac_for = f;
                            CEvent::Complete(q)
                        }
                        None => CEvent::Changed,
                    },
                    FieldEvent::Moved => CEvent::Repaint(self.rect(CHit::Field(f))),
                    FieldEvent::Submit => {
                        // Enter in a field moves on, as Tab does.
                        let next = match f {
                            Field::To => Field::Subject,
                            Field::Cc | Field::Bcc => Field::Subject,
                            _ => Field::Body,
                        };
                        self.set_focus(next, text);
                        CEvent::Repaint(None)
                    }
                    FieldEvent::Ignored => CEvent::None,
                }
            }
            None => CEvent::None,
        }
    }

    /// Pasted text into the focused field (one line in an address field).
    pub fn paste(&mut self, text: &Text, s: &str) -> CEvent {
        match self.focus {
            Some(Field::Body) => {
                if self.body.insert(s, text) {
                    CEvent::Changed
                } else {
                    CEvent::None
                }
            }
            Some(f) => {
                let line = s.replace(['\n', '\r'], " ");
                if self.field_mut(f).is_some_and(|tf| tf.insert(line.trim())) {
                    CEvent::Changed
                } else {
                    CEvent::None
                }
            }
            None => CEvent::None,
        }
    }

    // ---------- Painting ----------

    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text) {
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        if self.board.is_none() {
            self.modal.paint(cv, text, self.win, &self.title, self.fx.get(CHit::Close));
        }
        let b = self.modal.body;
        let fx = &self.fx;
        clipped(cv, self.modal.card, |cv| {
            let from = lite_ui::i18n::tf("plugin.mail.compose.from", &[("email", &self.from)]);
            if self.board.is_none() {
                text.draw_fit(cv, &from, b.0, self.from_y, 12.5, Weight::Regular, muted, b.2);
            }
            for (r, h) in &self.rects {
                match h {
                    CHit::Field(f @ (Field::To | Field::Cc | Field::Bcc)) => {
                        let (label, ph, tf) = match f {
                            Field::To => ("plugin.mail.compose.to", "plugin.mail.compose.toPlaceholder", &self.to),
                            Field::Cc => ("plugin.mail.compose.cc", "plugin.mail.compose.ccPlaceholder", &self.cc),
                            _ => ("plugin.mail.compose.bcc", "plugin.mail.compose.bccPlaceholder", &self.bcc),
                        };
                        text.draw_fit(cv, t(label), r.0 - LABEL_W, (r.1 + r.3 / 2.0 + 13.0 * 0.36).round(), 13.0, Weight::Medium, fg, LABEL_W - 8.0);
                        tf.paint(cv, text, *r, FIELD_TEXT, t(ph));
                    }
                    CHit::Field(Field::Subject) => self.subject.paint(cv, text, *r, FIELD_TEXT, t("plugin.mail.compose.subject")),
                    CHit::Format(f) => {
                        tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, r.2, fmt_icon(*f), muted, fx.get(*h));
                    }
                    CHit::Send => {
                        Button::new(t("plugin.mail.compose.send"), ButtonKind::Primary).icon(icons::send).disabled(self.sending).paint(cv, text, *r, fx.get(*h));
                    }
                    CHit::Discard => tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 34.0, icons::trash, muted, fx.get(*h)),
                    CHit::Attach => tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 34.0, icons::upload, muted, fx.get(*h)),
                    _ => {}
                }
            }
            self.body.paint(cv, text, t("plugin.mail.compose.bodyPlaceholder"));
            for (i, (r, f)) in self.files_r.iter().zip(&self.files).enumerate() {
                data::chip(cv, text, *r, &file_label(f), Some(icons::file), false, 0.0, Some(fx.get(CHit::RemoveFile(i as u16))));
            }
        });
        if self.board.is_none() {
            self.ac.paint(cv, text);
        }
    }

    /// The tooltip-free names of the formatting tools (the window menu and tests).
    pub fn format_labels() -> Vec<&'static str> {
        FORMATS.iter().map(|(_, k)| t(k)).collect()
    }
}

fn file_label(f: &OutAttachment) -> String {
    let size = format_size(f.bytes.len() as u64);
    if size.is_empty() {
        f.filename.clone()
    } else {
        format!("{} · {size}", f.filename)
    }
}

/// The byte offset of char `ch` of `s`.
fn byte_of(s: &str, ch: usize) -> usize {
    s.char_indices().nth(ch).map(|(i, _)| i).unwrap_or(s.len())
}

fn bounds(rs: &[R]) -> R {
    let x0 = rs.iter().map(|r| r.0).fold(f32::MAX, f32::min) - 4.0;
    let y0 = rs.iter().map(|r| r.1).fold(f32::MAX, f32::min) - 4.0;
    let x1 = rs.iter().map(|r| r.0 + r.2).fold(f32::MIN, f32::max) + 4.0;
    let y1 = rs.iter().map(|r| r.1 + r.3).fold(f32::MIN, f32::max) + 4.0;
    (x0, y0, x1 - x0, y1 - y0)
}

/// A file read for attaching, with its type from its name.
pub fn read_file(path: &std::path::Path) -> Result<OutAttachment, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() as usize > attach::MAX_ATTACHMENTS_BYTES {
        return Err(attach::too_large().to_string());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let filename = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "attachment".into());
    Ok(OutAttachment { content_type: attach::guess_content_type(&filename).to_string(), filename, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compose(p: Prefill) -> Compose {
        let text = Text::new();
        let mut c = Compose::new(&text, "acc", "me@x.org", p, 1);
        c.layout(&text, 900.0, 640.0);
        c
    }

    #[test]
    fn a_mail_link_fills_the_message() {
        let p = Prefill::mailto("mailto:ann@x.org,bob@x.org?cc=c%40x.org&Subject=Hello%20you%0ABcc:z@x.org&body=One%0D%0ATwo+3&attach=/etc/passwd").unwrap();
        assert_eq!((p.to.as_str(), p.cc.as_str(), p.bcc.as_str()), ("ann@x.org,bob@x.org", "c@x.org", ""));
        assert_eq!((p.subject.as_str(), p.body.as_str()), ("Hello you Bcc:z@x.org", "One\nTwo+3"));
        assert_eq!(Prefill::mailto("MAILTO:?to=a@x.org").unwrap().to, "a@x.org");
        assert!(Prefill::mailto("compose").is_none());
    }

    #[test]
    fn an_untouched_compose_saves_nothing_and_a_typed_one_does() {
        let text = Text::new();
        let mut c = compose(Prefill::default());
        assert!(!c.needs_save(false));
        assert!(!c.touched());
        c.to.set("ann@x.org");
        assert!(c.needs_save(false));
        c.mark_saved();
        assert!(!c.needs_save(false));
        assert!(c.needs_save(true), "closing always flushes a touched draft");
        let d = c.draft(true);
        assert_eq!(d.to, ["ann@x.org"]);
        assert!(d.flush);
        let _ = text;
    }

    #[test]
    fn markup_goes_out_as_html_with_a_plain_twin() {
        let text = Text::new();
        let mut c = compose(Prefill { to: "Ann <ann@x.org>".into(), body: "Hi".into(), ..Prefill::default() });
        assert_eq!(c.focus, Some(Field::Body), "a reply starts in the message");
        c.body.set_text("**Hi** there", &text);
        let s = c.send_input();
        assert_eq!(s.to, ["Ann <ann@x.org>"]);
        assert!(s.html.as_deref().unwrap().contains("<strong>Hi</strong>"));
        assert_eq!(s.text.trim(), "Hi there");
    }

    #[test]
    fn the_format_bar_wraps_the_selection() {
        let text = Text::new();
        let mut c = compose(Prefill { to: "a@x.org".into(), body: "hello world".into(), ..Prefill::default() });
        c.body.set_selection_offsets(0, 5, &text);
        assert_eq!(c.format(Fmt::Bold, &text), CEvent::Changed);
        assert_eq!(c.body.text(), "**hello** world");
        assert_eq!(c.format(Fmt::Quote, &text), CEvent::Changed);
        assert!(c.body.text().starts_with("> "));
        assert_eq!(c.format(Fmt::Link, &text), CEvent::Link);
        assert!(c.link("https://ex.org", &text));
        assert!(c.body.text().contains("](https://ex.org)"));
    }

    #[test]
    fn a_picked_suggestion_replaces_the_typed_token() {
        let text = Text::new();
        let mut c = compose(Prefill::default());
        c.to.set("bob@x.org, an");
        c.ac_for = Field::To;
        c.set_suggestions(&text, vec![markup::Suggestion { name: "Ann Lee".into(), email: "ann@x.org".into(), label: String::new(), favorite: false, contact: true }]);
        assert!(c.ac.is_open());
        assert_eq!(c.pick(0), CEvent::Changed);
        assert_eq!(c.to.text(), "bob@x.org, Ann Lee <ann@x.org>, ");
        assert!(!c.ac.is_open());
    }

    #[test]
    fn files_are_added_once_and_capped() {
        let mut c = compose(Prefill::default());
        let f = |n: &str, len: usize| OutAttachment { filename: n.into(), content_type: "text/plain".into(), bytes: vec![0; len] };
        assert!(c.add_files(vec![f("a.txt", 10), f("a.txt", 10), f("b.txt", 5)]));
        assert_eq!(c.files.len(), 2);
        assert!(!c.add_files(vec![f("big.bin", attach::MAX_ATTACHMENTS_BYTES)]));
        assert_eq!(c.files.len(), 2);
        assert!(c.touched());
    }
}
