//! The share dialogs, LiteAura's `web/share.js` and Settings → Remote → File
//! sharing (`fileSharing.js`):
//!
//! - **Share link…** ([`ShareDlg`]): expiry, download limit, password, sender
//!   and note, end-to-end; the upload's progress; the link with Copy.
//! - **Shared links** ([`ListDlg`]): the links with their download counts,
//!   Copy and Revoke.
//! - **File sharing** ([`SetupDlg`]): on and off, Tailscale Funnel or a public
//!   URL of the user's own, the state, the Gokapi download. Lite has no
//!   Remote settings page, so this lives in the Files menu.
//!
//! The three are a [`Sheet`]: a `Modal` whose body is a column of [`Item`]s
//! laid out once per state change and window size, scrolled when the window
//! is short. Under 700 px the card fills the window's width and the list's
//! buttons drop their labels.

use std::path::PathBuf;
use std::time::Instant;

use lite_ui::button::{tool_button, Button, ButtonKind};
use lite_ui::canvas::{clipped, Canvas};
use lite_ui::compact::is_compact;
use lite_ui::feedback;
use lite_ui::field::{self, FieldEvent, TextField, ToggleRow};
use lite_ui::i18n;
use lite_ui::icons::{self, IconFn};
use lite_ui::keys::code;
use lite_ui::overlay::Modal;
use lite_ui::scroll::Scroll;
use lite_ui::tiny_skia::Color;
use lite_ui::{icon, inside, theme, widgets, Key, Text, Weight, R};

use lite_files_core::share::cli::UploadRequest;
use crate::tailscale::Tailscale;
use lite_files_core::share::store::Share;

use crate::share::{Row, Status};
use crate::t;

fn ic_link(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/link", cx, cy, s, c);
}
fn ic_settings(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/settings", cx, cy, s, c);
}

const GAP: f32 = 14.0;
const HINT: f32 = 13.0;
const HINT_LINE: f32 = 18.0;
const LABEL_H: f32 = 22.0;
const FIELD_H: f32 = 36.0;
const FIELD_TEXT: f32 = 13.5;
const BTN_H: f32 = 36.0;
const ROW_H: f32 = 58.0;
const SEG_H: f32 = 34.0;

/// A part of a share dialog, for hit-testing and hovers.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SHit {
    Close,
    Field(u8),
    Seg(u8),
    Toggle(u8),
    Choice(u8),
    Btn(u8),
    RowCopy(u16),
    RowRevoke(u16),
    /// The card: takes the presses hitting nothing in it.
    Card,
}

/// Button ids.
pub mod btn {
    pub const CANCEL: u8 = 1;
    pub const CREATE: u8 = 2;
    pub const DONE: u8 = 3;
    pub const COPY: u8 = 4;
    pub const SETTINGS: u8 = 5;
    pub const APPLY: u8 = 6;
    pub const COPY_URL: u8 = 7;
    pub const DOWNLOAD: u8 = 8;
    pub const TAILSCALE: u8 = 9;
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Muted,
    Text,
    Danger,
}

#[derive(Clone, Debug)]
pub struct BtnSpec {
    pub id: u8,
    pub label: String,
    pub kind: ButtonKind,
    pub icon: Option<IconFn>,
    pub disabled: bool,
}

fn b(id: u8, key: &'static str, kind: ButtonKind, icon: IconFn) -> BtnSpec {
    BtnSpec { id, label: t(key).to_string(), kind, icon: Some(icon), disabled: false }
}

/// One line of a sheet's column.
#[derive(Clone, Debug)]
pub enum Item {
    Hint(String, Tone),
    /// Field `idx` with its label, placeholder and hint; two `half` fields in
    /// a row share it when there is room.
    Field { idx: u8, label: String, placeholder: String, hint: String, half: bool },
    /// The segmented choice, with its label.
    Seg(String),
    Toggle(u8),
    /// A radio row: index, label, chosen.
    Choice(u8, String, bool),
    /// A determinate bar (0..=1) or a spinner with a caption.
    Progress(Option<f32>, String),
    /// Buttons at the end of a row, the main one last.
    Buttons(Vec<BtnSpec>),
    /// A read-only box (a link, a URL).
    Code(String),
    /// A shared link: name and the line under it.
    Row(String, String),
    Empty(String),
}

/// A modal with a column of items.
pub struct Sheet {
    pub title: String,
    pub wide: bool,
    pub items: Vec<Item>,
    pub fields: Vec<TextField>,
    pub toggles: Vec<(ToggleRow, bool)>,
    pub seg_labels: Vec<String>,
    pub seg: usize,
    pub focus: Option<u8>,
    pub modal: Modal,
    pub scroll: Scroll,
    pub compact: bool,
    /// Per item: its rectangle on screen at scroll 0, and wrapped lines.
    laid: Vec<R>,
    lines: Vec<Vec<(usize, usize)>>,
    /// Hit parts at scroll 0 (buttons, segments, row buttons).
    parts: Vec<(R, SHit)>,
    content_h: f32,
    win: (f32, f32),
}

impl Sheet {
    pub fn new(title: &str, wide: bool) -> Sheet {
        let zero = (0.0, 0.0, 0.0, 0.0);
        Sheet {
            title: title.to_string(),
            wide,
            items: Vec::new(),
            fields: Vec::new(),
            toggles: Vec::new(),
            seg_labels: Vec::new(),
            seg: 0,
            focus: None,
            modal: Modal { card: zero, close: zero, title: (0.0, 0.0), body: zero },
            scroll: Scroll::default(),
            compact: false,
            laid: Vec::new(),
            lines: Vec::new(),
            parts: Vec::new(),
            content_h: 0.0,
            win: (0.0, 0.0),
        }
    }

    pub fn set_focus(&mut self, f: Option<u8>) {
        for (i, fl) in self.fields.iter_mut().enumerate() {
            fl.focused = Some(i as u8) == f;
        }
        self.focus = f;
    }

    /// Field indices shown, in order.
    fn shown_fields(&self) -> Vec<u8> {
        self.items.iter().filter_map(|it| if let Item::Field { idx, .. } = it { Some(*idx) } else { None }).collect()
    }

    /// Places everything for a window `win`.
    pub fn layout(&mut self, text: &Text, win: (f32, f32)) {
        self.win = win;
        self.compact = is_compact(win.0);
        let w = Modal::body_width(win.0, self.wide);
        let mut y = 0.0;
        let mut rects = Vec::with_capacity(self.items.len());
        let mut lines = Vec::with_capacity(self.items.len());
        let mut parts: Vec<(R, SHit)> = Vec::new();
        let mut row_i = 0u16;
        for (row, _) in &mut self.toggles {
            row.layout(text, w);
        }
        // Two half fields side by side, when the body is wide enough.
        let half_w = ((w - 12.0) / 2.0).floor();
        let pairs = w >= 340.0;
        let mut open_pair: Option<(f32, f32)> = None;
        for (k, it) in self.items.iter().enumerate() {
            let mut ln = Vec::new();
            let half = pairs && matches!(it, Item::Field { half: true, .. });
            let next_half = matches!(self.items.get(k + 1), Some(Item::Field { half: true, .. }));
            let (x, iw) = match (half, open_pair) {
                (true, Some(_)) => (half_w + 12.0, half_w),
                (true, None) if next_half => (0.0, half_w),
                _ => (0.0, w),
            };
            let h = match it {
                Item::Hint(s, _) => {
                    text.wrap(s, HINT, Weight::Regular, iw, &mut ln);
                    ln.len().max(1) as f32 * lite_ui::theme::line(HINT_LINE)
                }
                Item::Field { hint, .. } => {
                    text.wrap(hint, 12.0, Weight::Regular, iw, &mut ln);
                    LABEL_H + FIELD_H + if ln.is_empty() { 0.0 } else { 4.0 + ln.len() as f32 * lite_ui::theme::line(16.0) }
                }
                Item::Seg(_) => LABEL_H + SEG_H,
                Item::Toggle(i) => self.toggles.get(*i as usize).map(|(r, _)| r.h).unwrap_or(0.0),
                Item::Choice(_, label, _) => {
                    text.wrap(label, 14.0, Weight::Regular, iw - 34.0, &mut ln);
                    (ln.len().max(1) as f32 * lite_ui::theme::line(19.0) + 12.0).max(36.0)
                }
                Item::Progress(..) => 26.0,
                Item::Buttons(_) => BTN_H,
                Item::Code(_) => FIELD_H,
                Item::Row(..) => ROW_H,
                Item::Empty(_) => 96.0,
            };
            let r = match (half, open_pair) {
                (true, Some((y0, h0))) => {
                    open_pair = None;
                    y = y0 + h0.max(h) + GAP;
                    (x, y0, iw, h)
                }
                (true, None) if next_half => {
                    open_pair = Some((y, h));
                    (x, y, iw, h)
                }
                _ => {
                    let r = (x, y, iw, h);
                    y += h + GAP;
                    r
                }
            };
            rects.push(r);
            lines.push(ln);
            // Parts, at body-relative coordinates for now.
            match it {
                Item::Field { idx, .. } => parts.push(((r.0, r.1 + LABEL_H, r.2, FIELD_H), SHit::Field(*idx))),
                Item::Seg(_) => {
                    let n = self.seg_labels.len().max(1);
                    let sw = r.2 / n as f32;
                    for i in 0..n {
                        parts.push(((r.0 + i as f32 * sw, r.1 + LABEL_H, sw, SEG_H), SHit::Seg(i as u8)));
                    }
                }
                Item::Toggle(i) => parts.push((r, SHit::Toggle(*i))),
                Item::Choice(i, ..) => parts.push((r, SHit::Choice(*i))),
                Item::Buttons(bs) => {
                    let mut x = r.0 + r.2;
                    let widths: Vec<f32> = bs.iter().map(|s| btn_width(text, s, self.compact)).collect();
                    // Narrow: the buttons share the row.
                    let total: f32 = widths.iter().sum::<f32>() + 8.0 * (bs.len().saturating_sub(1)) as f32;
                    let scale = if total > r.2 { r.2 / total } else { 1.0 };
                    for (s, bw) in bs.iter().zip(widths).rev() {
                        let bw = (bw * scale).floor();
                        x -= bw;
                        parts.push(((x, r.1, bw, BTN_H), SHit::Btn(s.id)));
                        x -= 8.0;
                    }
                }
                Item::Row(..) => {
                    let (copy, revoke) = row_buttons(text, r, self.compact);
                    parts.push((copy, SHit::RowCopy(row_i)));
                    parts.push((revoke, SHit::RowRevoke(row_i)));
                    row_i += 1;
                }
                _ => {}
            }
        }
        self.content_h = (y - GAP).max(0.0);
        self.modal = Modal::place(win, self.wide, self.content_h);
        let (bx, by) = (self.modal.body.0, self.modal.body.1);
        for r in &mut rects {
            r.0 += bx;
            r.1 += by;
        }
        for (r, _) in &mut parts {
            r.0 += bx;
            r.1 += by;
        }
        self.laid = rects;
        self.lines = lines;
        self.parts = parts;
        self.scroll.layout(self.content_h, self.modal.body.3);
    }

    /// Hit areas on screen, the card and its close button first.
    pub fn hits(&self) -> Vec<(R, SHit)> {
        let off = self.scroll.offset();
        let b = self.modal.body;
        let mut out = vec![(self.modal.card, SHit::Card), (self.modal.close, SHit::Close)];
        for (r, h) in &self.parts {
            let top = (r.1 - off).max(b.1);
            let bottom = (r.1 - off + r.3).min(b.1 + b.3);
            if bottom > top {
                out.push(((r.0, top, r.2, bottom - top), *h));
            }
        }
        out
    }

    /// The rectangle of a part on screen (for a click in a field).
    fn part(&self, h: SHit) -> Option<R> {
        let off = self.scroll.offset();
        self.parts.iter().find(|(_, x)| *x == h).map(|(r, _)| (r.0, r.1 - off, r.2, r.3))
    }

    /// A press on a field: focus it and place the cursor.
    pub fn click_field(&mut self, text: &Text, idx: u8, x: f32) {
        self.set_focus(Some(idx));
        if let (Some(r), Some(f)) = (self.part(SHit::Field(idx)), self.fields.get_mut(idx as usize)) {
            f.click(text, r, x, FIELD_TEXT);
        }
    }

    /// Typing, Tab between the fields. `Some(true)`: Enter.
    pub fn key(&mut self, k: Key) -> Option<bool> {
        let shown = self.shown_fields();
        if k.code == code::TAB && !shown.is_empty() {
            let pos = self.focus.and_then(|f| shown.iter().position(|x| *x == f));
            let n = shown.len();
            let next = match pos {
                Some(p) if k.shift => (p + n - 1) % n,
                Some(p) => (p + 1) % n,
                None => 0,
            };
            self.set_focus(Some(shown[next]));
            self.reveal_field(shown[next]);
            return Some(false);
        }
        if k.code == code::ENTER {
            return Some(true);
        }
        let f = self.focus?;
        match self.fields.get_mut(f as usize)?.key(k) {
            FieldEvent::Changed | FieldEvent::Moved => Some(false),
            FieldEvent::Submit => Some(true),
            FieldEvent::Ignored => None,
        }
    }

    fn reveal_field(&mut self, idx: u8) {
        if let Some((r, _)) = self.parts.iter().find(|(_, h)| *h == SHit::Field(idx)) {
            let top = r.1 - self.modal.body.1 - LABEL_H;
            self.scroll.reveal(top, top + LABEL_H + r.3);
        }
    }

    /// Paste into the focused field.
    pub fn paste(&mut self, s: &str) -> bool {
        let Some(f) = self.focus else { return false };
        self.fields.get_mut(f as usize).is_some_and(|fl| fl.insert(s.lines().next().unwrap_or("")))
    }

    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, hover: &dyn Fn(SHit) -> f32) {
        self.modal.paint(cv, text, self.win, &self.title, hover(SHit::Close));
        let th = theme::current();
        let (fg, muted, danger) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.danger"));
        let b = self.modal.body;
        let off = self.scroll.offset();
        let mut row_i = 0u16;
        clipped(cv, b, |cv| {
            cv.shifted(0.0, -off, |cv| {
                for (i, it) in self.items.iter().enumerate() {
                    let r = self.laid[i];
                    let lines = &self.lines[i];
                    match it {
                        Item::Hint(s, tone) => {
                            let c = match tone {
                                Tone::Muted => muted,
                                Tone::Text => fg,
                                Tone::Danger => danger,
                            };
                            draw_lines(cv, text, s, lines, r.0, r.1, HINT, lite_ui::theme::line(HINT_LINE), Weight::Regular, c);
                        }
                        Item::Field { idx, label, placeholder, hint, .. } => {
                            text.draw_fit(cv, label, r.0, r.1 + 14.0, 12.5, Weight::Medium, fg, r.2);
                            if let Some(f) = self.fields.get(*idx as usize) {
                                f.paint(cv, text, (r.0, r.1 + LABEL_H, r.2, FIELD_H), FIELD_TEXT, placeholder);
                            }
                            draw_lines(cv, text, hint, lines, r.0, r.1 + LABEL_H + FIELD_H + 4.0, 12.0, lite_ui::theme::line(16.0), Weight::Regular, muted);
                        }
                        Item::Seg(label) => {
                            text.draw_fit(cv, label, r.0, r.1 + 14.0, 12.5, Weight::Medium, fg, r.2);
                            let labels: Vec<&str> = self.seg_labels.iter().map(String::as_str).collect();
                            widgets::segmented(cv, text, (r.0, r.1 + LABEL_H, r.2, SEG_H), &labels, self.seg, |k| hover(SHit::Seg(k as u8)));
                        }
                        Item::Toggle(k) => {
                            if let Some((row, on)) = self.toggles.get(*k as usize) {
                                row.paint(cv, text, r, if *on { 1.0 } else { 0.0 }, hover(SHit::Toggle(*k)));
                            }
                        }
                        Item::Choice(k, label, on) => {
                            field::round_check(cv, r.0 + 11.0, r.1 + r.3 / 2.0, 20.0, *on, None, 1.5, hover(SHit::Choice(*k)));
                            let top = r.1 + (r.3 - lines.len().max(1) as f32 * lite_ui::theme::line(19.0)) / 2.0;
                            draw_lines(cv, text, label, lines, r.0 + 34.0, top - 1.0, 14.0, lite_ui::theme::line(19.0), Weight::Regular, fg);
                        }
                        Item::Progress(frac, caption) => {
                            let cw = if caption.is_empty() { 0.0 } else { text.width(caption, 12.0, Weight::Regular) + 10.0 };
                            match frac {
                                Some(f) => feedback::progress(cv, (r.0, r.1 + 10.0, r.2 - cw, 6.0), *f, false),
                                None => feedback::spinner(cv, r.0 + 11.0, r.1 + 13.0, 20.0, feedback::spinner_angle(START.with(|s| s.elapsed())), muted),
                            }
                            if !caption.is_empty() {
                                text.draw(cv, caption, r.0 + r.2 - cw + 10.0, r.1 + 17.0, 12.0, Weight::Regular, muted);
                            }
                        }
                        Item::Buttons(bs) => {
                            for s in bs {
                                if let Some((br, _)) = self.parts.iter().find(|(_, h)| *h == SHit::Btn(s.id)) {
                                    let br = (br.0, br.1, br.2, br.3);
                                    paint_btn(cv, text, s, br, self.compact, hover(SHit::Btn(s.id)));
                                }
                            }
                        }
                        Item::Code(s) => {
                            let f = TextField::new(s);
                            f.paint(cv, text, r, FIELD_TEXT, "");
                        }
                        Item::Row(name, meta) => {
                            let (copy, revoke) = row_buttons(text, r, self.compact);
                            let room = copy.0 - r.0 - 10.0;
                            text.draw_fit(cv, name, r.0, r.1 + 22.0, 14.0, Weight::Medium, fg, room);
                            text.draw_fit(cv, meta, r.0, r.1 + 42.0, 12.0, Weight::Regular, muted, room);
                            let hc = hover(SHit::RowCopy(row_i));
                            let hr = hover(SHit::RowRevoke(row_i));
                            if self.compact {
                                tool_button(cv, copy.0 + copy.2 / 2.0, copy.1 + copy.3 / 2.0, copy.2, icons::copy, muted, hc);
                                tool_button(cv, revoke.0 + revoke.2 / 2.0, revoke.1 + revoke.3 / 2.0, revoke.2, icons::trash, danger, hr);
                            } else {
                                Button::new(t("plugin.files.share.copy"), ButtonKind::Ghost).icon(icons::copy).size(13.0).paint(cv, text, copy, hc);
                                Button::new(t("plugin.files.share.revoke"), ButtonKind::Danger).icon(icons::trash).size(13.0).paint(cv, text, revoke, hr);
                            }
                            if i + 1 < self.items.len() && matches!(self.items[i + 1], Item::Row(..)) {
                                lite_ui::canvas::fill_rect(cv, r.0, r.1 + r.3 + GAP / 2.0, r.2, 1.0, th.color("control.separator"));
                            }
                            row_i += 1;
                        }
                        Item::Empty(title) => {
                            ic_link(cv, r.0 + r.2 / 2.0, r.1 + 30.0, 32.0, muted);
                            let tw = text.width(title, 14.0, Weight::Medium);
                            text.draw(cv, title, (r.0 + (r.2 - tw) / 2.0).round(), r.1 + 72.0, 14.0, Weight::Medium, muted);
                        }
                    }
                }
            });
        });
        if self.scroll.scrolls() {
            self.scroll.paint_bar(cv, (b.0, b.1, b.2 + 16.0, b.3));
        }
    }
}

thread_local! {
    /// Origin of the spinner's angle.
    static START: Instant = Instant::now();
}

#[allow(clippy::too_many_arguments)]
fn draw_lines(cv: &mut Canvas, text: &mut Text, s: &str, lines: &[(usize, usize)], x: f32, y: f32, size: f32, lh: f32, w: Weight, c: Color) {
    for (k, &(a, e)) in lines.iter().enumerate() {
        if let Some(line) = s.get(a..e) {
            text.draw(cv, line, x, (y + k as f32 * lh + lh * 0.5 + size * 0.36).round(), size, w, c);
        }
    }
}

fn btn_width(text: &Text, s: &BtnSpec, _compact: bool) -> f32 {
    let mut bt = Button::new(&s.label, s.kind).size(13.5);
    if let Some(i) = s.icon {
        bt = bt.icon(i);
    }
    bt.width(text).max(84.0)
}

fn paint_btn(cv: &mut Canvas, text: &mut Text, s: &BtnSpec, r: R, _compact: bool, hover: f32) {
    let mut bt = Button::new(&s.label, s.kind).size(13.5).disabled(s.disabled);
    if let Some(i) = s.icon {
        bt = bt.icon(i);
    }
    bt.paint(cv, text, r, hover);
}

/// Copy and Revoke at the end of a list row: icons when compact.
fn row_buttons(text: &Text, r: R, compact: bool) -> (R, R) {
    let cy = r.1 + (r.3 - 32.0) / 2.0;
    if compact {
        let revoke = (r.0 + r.2 - 32.0, cy, 32.0, 32.0);
        return ((revoke.0 - 36.0, cy, 32.0, 32.0), revoke);
    }
    let wr = Button::new(t("plugin.files.share.revoke"), ButtonKind::Danger).icon(icons::trash).size(13.0).width(text);
    let wc = Button::new(t("plugin.files.share.copy"), ButtonKind::Ghost).icon(icons::copy).size(13.0).width(text);
    let revoke = (r.0 + r.2 - wr, cy, wr, 32.0);
    ((revoke.0 - 6.0 - wc, cy, wc, 32.0), revoke)
}

/// A date as the user reads it (local time).
pub fn date(secs: i64, with_time: bool) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(secs, 0).single() {
        Some(d) if with_time => d.format("%Y-%m-%d %H:%M").to_string(),
        Some(d) => d.format("%Y-%m-%d").to_string(),
        None => String::new(),
    }
}

fn mb(n: u64) -> String {
    format!("{:.1} MB", n as f64 / 1_000_000.0)
}

// ---------- Share link… ----------

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Loading,
    Off,
    Form,
    /// Uploading: job id, bytes so far, total (0: unknown).
    Busy { job: u64, done: u64, total: u64 },
    Done(Share),
}

/// Expiry choices, in days (0: never).
pub const EXPIRY_DAYS: [u32; 4] = [1, 7, 30, 0];

pub mod fld {
    pub const DOWNLOADS: u8 = 0;
    pub const PASSWORD: u8 = 1;
    pub const FROM: u8 = 2;
    pub const MESSAGE: u8 = 3;
    pub const URL: u8 = 0;
}

pub struct ShareDlg {
    pub sheet: Sheet,
    pub rel: String,
    pub name: String,
    pub abs: PathBuf,
    pub is_dir: bool,
    pub phase: Phase,
}

fn digits(c: char) -> bool {
    c.is_ascii_digit()
}

impl ShareDlg {
    pub fn new(rel: String, name: String, abs: PathBuf, is_dir: bool, sender: String) -> ShareDlg {
        let mut sheet = Sheet::new(t("plugin.files.share.title"), false);
        let mut downloads = TextField::new("1");
        downloads.allow = Some(digits);
        downloads.max_len = 6;
        let mut password = TextField::new("");
        password.secret = true;
        password.max_len = 256;
        let mut from = TextField::new(&sender);
        from.max_len = 64;
        let mut message = TextField::new("");
        message.max_len = 500;
        sheet.fields = vec![downloads, password, from, message];
        sheet.toggles = vec![(ToggleRow::new(t("plugin.files.share.e2e"), t("plugin.files.share.e2eHint")), true)];
        sheet.seg_labels = ["plugin.files.share.expiry1", "plugin.files.share.expiry7", "plugin.files.share.expiry30", "plugin.files.share.expiryNever"].iter().map(|k| t(k).to_string()).collect();
        let mut d = ShareDlg { sheet, rel, name, abs, is_dir, phase: Phase::Loading };
        d.rebuild();
        d
    }

    pub fn rebuild(&mut self) {
        let mut v = Vec::new();
        match &self.phase {
            Phase::Loading => v.push(Item::Hint(t("plugin.files.share.loading").to_string(), Tone::Muted)),
            Phase::Off => {
                v.push(Item::Hint(t("plugin.files.share.notEnabledLocal").to_string(), Tone::Text));
                v.push(Item::Buttons(vec![b(btn::CANCEL, "plugin.files.action.cancel", ButtonKind::Ghost, icons::close), b(btn::SETTINGS, "plugin.files.share.openSettings", ButtonKind::Primary, ic_settings)]));
            }
            Phase::Form | Phase::Busy { .. } => {
                let busy = matches!(self.phase, Phase::Busy { .. });
                v.push(Item::Hint(i18n::tf("plugin.files.share.sharing", &[("name", &self.name)]), Tone::Muted));
                v.push(Item::Seg(t("plugin.files.share.expiry").to_string()));
                v.push(Item::Field { idx: fld::DOWNLOADS, label: t("plugin.files.share.downloads").to_string(), placeholder: String::new(), hint: t("plugin.files.share.downloadsHint").to_string(), half: true });
                v.push(Item::Field { idx: fld::PASSWORD, label: t("plugin.files.share.password").to_string(), placeholder: t("plugin.files.share.optional").to_string(), hint: String::new(), half: true });
                v.push(Item::Field { idx: fld::FROM, label: t("plugin.files.share.from").to_string(), placeholder: String::new(), hint: String::new(), half: true });
                v.push(Item::Field { idx: fld::MESSAGE, label: t("plugin.files.share.message").to_string(), placeholder: t("plugin.files.share.optional").to_string(), hint: String::new(), half: true });
                v.push(Item::Toggle(0));
                if let Phase::Busy { done, total, .. } = self.phase {
                    let caption = if self.is_dir { "plugin.files.share.zipping" } else { "plugin.files.share.uploading" };
                    v.push(Item::Hint(t(caption).to_string(), Tone::Muted));
                    let frac = (total > 0).then(|| (done as f32 / total as f32).min(1.0));
                    let label = match frac {
                        Some(f) => format!("{} %", (f * 100.0).round() as u32),
                        None if done > 0 => mb(done),
                        None => String::new(),
                    };
                    v.push(Item::Progress(frac, label));
                }
                let mut create = b(btn::CREATE, "plugin.files.share.create", ButtonKind::Primary, ic_link);
                create.disabled = busy;
                v.push(Item::Buttons(vec![b(btn::CANCEL, "plugin.files.action.cancel", ButtonKind::Ghost, icons::close), create]));
            }
            Phase::Done(s) => {
                v.push(Item::Hint(t("plugin.files.share.link").to_string(), Tone::Text));
                v.push(Item::Code(s.url.clone()));
                let mut meta = Vec::new();
                if s.expires_at > 0 {
                    meta.push(i18n::tf("plugin.files.share.expires", &[("date", &date(s.expires_at, true))]));
                }
                if s.max_downloads > 0 {
                    meta.push(i18n::tf("plugin.files.share.maxDownloads", &[("n", &s.max_downloads.to_string())]));
                }
                if s.has_password {
                    meta.push(t("plugin.files.share.passwordSet").to_string());
                }
                if s.is_e2e() {
                    meta.push(t("plugin.files.share.e2eSet").to_string());
                }
                if !meta.is_empty() {
                    v.push(Item::Hint(meta.join(" · "), Tone::Muted));
                }
                v.push(Item::Buttons(vec![b(btn::DONE, "plugin.files.share.done", ButtonKind::Ghost, icons::check), b(btn::COPY, "plugin.files.share.copy", ButtonKind::Primary, icons::copy)]));
            }
        }
        if !matches!(self.phase, Phase::Form) {
            self.sheet.set_focus(None);
        } else if self.sheet.focus.is_none() {
            self.sheet.set_focus(Some(fld::DOWNLOADS));
        }
        self.sheet.items = v;
    }

    pub fn set_phase(&mut self, text: &Text, p: Phase) {
        self.phase = p;
        self.rebuild();
        self.sheet.layout(text, self.sheet.win);
    }

    /// The request the form describes.
    pub fn request(&self) -> UploadRequest {
        let f = &self.sheet.fields;
        let password = f[fld::PASSWORD as usize].text().to_string();
        UploadRequest {
            abs_path: self.abs.clone(),
            rel_path: self.rel.clone(),
            is_dir: self.is_dir,
            expiry_days: EXPIRY_DAYS[self.sheet.seg.min(3)],
            max_downloads: f[fld::DOWNLOADS as usize].text().parse::<u32>().unwrap_or(0).min(lite_files_core::share::cli::MAX_DOWNLOADS),
            password: (!password.is_empty()).then_some(password),
            from: f[fld::FROM as usize].text().trim().to_string(),
            message: f[fld::MESSAGE as usize].text().trim().to_string(),
            e2e: self.sheet.toggles[0].1,
        }
    }

    /// Whether the form takes input.
    pub fn editable(&self) -> bool {
        self.phase == Phase::Form
    }
}

// ---------- Shared links ----------

pub enum ListPhase {
    Loading,
    Loaded(Vec<Row>, bool),
    Failed(String),
}

pub struct ListDlg {
    pub sheet: Sheet,
    pub phase: ListPhase,
    pub status: Option<Status>,
}

impl ListDlg {
    pub fn new() -> ListDlg {
        let mut d = ListDlg { sheet: Sheet::new(t("plugin.files.share.listTitle"), true), phase: ListPhase::Loading, status: None };
        d.rebuild();
        d
    }

    pub fn rows(&self) -> &[Row] {
        match &self.phase {
            ListPhase::Loaded(r, _) => r,
            _ => &[],
        }
    }

    pub fn rebuild(&mut self) {
        let mut v = Vec::new();
        let enabled = self.status.as_ref().is_some_and(|s| s.enabled);
        match &self.phase {
            ListPhase::Loading => v.push(Item::Hint(t("plugin.files.share.loading").to_string(), Tone::Muted)),
            ListPhase::Failed(e) => v.push(Item::Hint(if e.is_empty() { t("plugin.files.share.listFailed").to_string() } else { e.clone() }, Tone::Danger)),
            ListPhase::Loaded(rows, live) => {
                if !enabled {
                    v.push(Item::Hint(t("plugin.files.share.offLocal").to_string(), Tone::Text));
                } else {
                    let url = self.status.as_ref().and_then(|s| s.public_url.clone()).unwrap_or_default();
                    v.push(Item::Hint(i18n::tf("plugin.files.share.servedAt", &[("url", &url)]), Tone::Muted));
                    if !live && !rows.is_empty() {
                        v.push(Item::Hint(t("plugin.files.share.notRunning").to_string(), Tone::Muted));
                    }
                }
                if rows.is_empty() {
                    v.push(Item::Empty(t("plugin.files.share.empty").to_string()));
                }
                for r in rows {
                    v.push(Item::Row(r.share.name.clone(), row_meta(r)));
                }
            }
        }
        v.push(Item::Buttons(vec![b(btn::SETTINGS, "plugin.files.share.openSettings", ButtonKind::Ghost, ic_settings)]));
        self.sheet.items = v;
    }

    pub fn refresh(&mut self, text: &Text) {
        self.rebuild();
        let win = self.sheet.win;
        self.sheet.layout(text, win);
    }
}

/// LiteAura's meta line of a shared link.
pub fn row_meta(r: &Row) -> String {
    let s = &r.share;
    let mut m = vec![s.path.clone()];
    if let Some(n) = r.download_count {
        m.push(i18n::tf("plugin.files.share.downloadCount", &[("n", &n.to_string())]));
    }
    if let Some(n) = r.downloads_remaining {
        m.push(i18n::tf("plugin.files.share.remaining", &[("n", &n.to_string())]));
    }
    m.push(if s.expires_at > 0 { i18n::tf("plugin.files.share.expires", &[("date", &date(s.expires_at, false))]) } else { t("plugin.files.share.noExpiry").to_string() });
    if s.has_password {
        m.push(t("plugin.files.share.passwordSet").to_string());
    }
    if s.is_e2e() {
        m.push(t("plugin.files.share.e2eSet").to_string());
    }
    m.join(" · ")
}

// ---------- File sharing (the settings) ----------

pub struct SetupDlg {
    pub sheet: Sheet,
    pub status: Option<Status>,
    pub busy: bool,
    /// Install progress while Gokapi downloads.
    pub installing: Option<f32>,
    pub install_error: Option<String>,
    /// 0: Funnel, 1: own URL.
    pub mode: u8,
    /// The user touched the mode or the URL: keep it over the status.
    pub edited: bool,
    /// Enable was pressed while Funnel cannot work: the hint says why.
    pub warn: bool,
}

impl SetupDlg {
    pub fn new() -> SetupDlg {
        let mut sheet = Sheet::new(t("settings.remote.share.heading"), false);
        let mut url = TextField::new("");
        url.max_len = 500;
        sheet.fields = vec![url];
        sheet.toggles = vec![(ToggleRow::new(t("settings.remote.share.enable"), t("settings.remote.share.enableHint")), false)];
        let mut d = SetupDlg { sheet, status: None, busy: false, installing: None, install_error: None, mode: 0, edited: false, warn: false };
        d.rebuild();
        d
    }

    pub fn mode_str(&self) -> &'static str {
        if self.mode == 0 {
            "funnel"
        } else {
            "custom"
        }
    }

    pub fn tailscale(&self) -> Option<&Tailscale> {
        self.status.as_ref().and_then(|s| s.tailscale.as_ref())
    }

    /// Funnel can be used now.
    pub fn funnel_ready(&self) -> bool {
        matches!(self.tailscale(), Some(Tailscale::Ready(_)))
    }

    /// Take a new status (keeps what the user is editing).
    pub fn set_status(&mut self, s: Status) {
        if !self.edited {
            self.mode = match s.mode.as_deref() {
                Some("custom") => 1,
                Some(_) => 0,
                None if s.tailscale.as_ref().is_some_and(|t| t.installed()) => 0,
                None => 1,
            };
            if s.mode.as_deref() == Some("custom") {
                self.sheet.fields[fld::URL as usize].set(s.public_url.as_deref().unwrap_or(""));
            }
        }
        self.sheet.toggles[0].1 = s.enabled;
        self.status = Some(s);
        self.rebuild();
    }

    fn normalized(url: &str) -> String {
        let u = url.trim();
        if !u.is_empty() && !u.ends_with('/') {
            format!("{u}/")
        } else {
            u.to_string()
        }
    }

    /// "Apply" matters when sharing is on and the choice differs from what runs.
    pub fn changed(&self) -> bool {
        let Some(s) = &self.status else { return false };
        s.enabled && (Some(self.mode_str()) != s.mode.as_deref() || (self.mode == 1 && Self::normalized(self.sheet.fields[0].text()) != s.public_url.clone().unwrap_or_default()))
    }

    pub fn rebuild(&mut self) {
        let mut v = Vec::new();
        let Some(s) = self.status.clone() else {
            v.push(Item::Hint(t("settings.remote.share.reading").to_string(), Tone::Muted));
            self.sheet.items = v;
            return;
        };
        v.push(Item::Toggle(0));
        let mut line = if !s.installed {
            match (self.installing, &self.install_error) {
                (Some(f), _) => i18n::tf("settings.remote.share.downloading", &[("step", &format!("{} %", (f * 100.0).round() as u32))]),
                (None, Some(e)) => i18n::tf("settings.remote.share.downloadFailed", &[("error", e)]),
                _ => t("settings.remote.share.notInstalled").to_string(),
            }
        } else if self.busy {
            t("settings.remote.share.starting").to_string()
        } else if !s.enabled {
            t("settings.remote.share.off").to_string()
        } else if s.running {
            i18n::tf("settings.remote.share.on", &[("url", s.public_url.as_deref().unwrap_or(""))])
        } else {
            t("settings.remote.share.stopped").to_string()
        };
        if let Some(e) = &s.error {
            line.push_str(&format!(" ({e})"));
        }
        v.push(Item::Hint(line, Tone::Muted));
        if !s.installed {
            match self.installing {
                Some(f) => v.push(Item::Progress(Some(f), String::new())),
                None => v.push(Item::Buttons(vec![b(btn::DOWNLOAD, "settings.remote.share.download", ButtonKind::Secondary, icons::download)])),
            }
            self.sheet.items = v;
            return;
        }
        v.push(Item::Hint(t("settings.remote.share.mode").to_string(), Tone::Text));
        v.push(Item::Choice(0, t("settings.remote.share.modeFunnel").to_string(), self.mode == 0));
        v.push(Item::Choice(1, t("settings.remote.share.modeCustom").to_string(), self.mode == 1));
        let (hint, tone) = if self.mode == 0 {
            let tone = if self.warn { Tone::Danger } else { Tone::Muted };
            match self.tailscale() {
                Some(Tailscale::Ready(host)) => (i18n::tf("settings.remote.share.tsReady", &[("host", host)]), Tone::Muted),
                Some(_) => (t("lite.files.share.tsSetup").to_string(), tone),
                None => (String::new(), Tone::Muted),
            }
        } else {
            match s.forward_port {
                Some(port) => (i18n::tf("settings.remote.share.forwardTo", &[("port", &port.to_string())]), Tone::Muted),
                None => (String::new(), Tone::Muted),
            }
        };
        if !hint.is_empty() {
            v.push(Item::Hint(hint, tone));
        }
        if self.mode == 0 && matches!(self.tailscale(), Some(t) if !matches!(t, Tailscale::Ready(_))) {
            v.push(Item::Buttons(vec![b(btn::TAILSCALE, "lite.files.share.tsOpen", ButtonKind::Secondary, ic_settings)]));
        }
        if self.mode == 1 {
            v.push(Item::Field { idx: fld::URL, label: t("settings.remote.share.url").to_string(), placeholder: "https://share.example.com/".into(), hint: t("settings.remote.share.urlHint").to_string(), half: false });
        }
        // Funnel that cannot work now offers nothing to apply: the hint says why.
        if self.changed() && !self.busy && (self.mode == 1 || self.funnel_ready()) {
            v.push(Item::Buttons(vec![b(btn::APPLY, "settings.remote.share.apply", ButtonKind::Ghost, icons::check)]));
        }
        if s.enabled {
            if let Some(url) = s.public_url.as_ref().filter(|u| !u.is_empty()) {
                v.push(Item::Code(url.clone()));
                v.push(Item::Buttons(vec![b(btn::COPY_URL, "settings.remote.share.copyUrl", ButtonKind::Ghost, icons::copy)]));
            }
        }
        self.sheet.items = v;
        if self.mode != 1 && self.sheet.focus.is_some() {
            self.sheet.set_focus(None);
        }
    }

    pub fn refresh(&mut self, text: &Text) {
        self.rebuild();
        let win = self.sheet.win;
        self.sheet.layout(text, win);
    }
}

/// A share dialog of any kind.
pub enum ShareUi {
    Share(ShareDlg),
    List(ListDlg),
    Setup(SetupDlg),
}

impl ShareUi {
    pub fn sheet(&self) -> &Sheet {
        match self {
            ShareUi::Share(d) => &d.sheet,
            ShareUi::List(d) => &d.sheet,
            ShareUi::Setup(d) => &d.sheet,
        }
    }

    pub fn sheet_mut(&mut self) -> &mut Sheet {
        match self {
            ShareUi::Share(d) => &mut d.sheet,
            ShareUi::List(d) => &mut d.sheet,
            ShareUi::Setup(d) => &mut d.sheet,
        }
    }

    /// The part under (x, y), topmost first.
    pub fn hit(&self, x: f32, y: f32) -> Option<SHit> {
        self.sheet().hits().into_iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text() -> Text {
        Text::new()
    }

    #[test]
    fn the_form_lays_out_and_scrolls_when_short() {
        let tx = text();
        let mut d = ShareDlg::new("Documents/a.txt".into(), "a.txt".into(), PathBuf::from("/h/Documents/a.txt"), false, "Ada".into());
        d.set_phase(&tx, Phase::Form);
        d.sheet.layout(&tx, (980.0, 600.0));
        assert!(!d.sheet.compact);
        // The whole form fits the netbook's 1024 x 600 screen, no scrolling.
        assert!(!d.sheet.scroll.scrolls(), "{}", d.sheet.content_h);
        let hits = d.sheet.hits();
        for h in [SHit::Seg(0), SHit::Seg(3), SHit::Field(fld::DOWNLOADS), SHit::Field(fld::PASSWORD), SHit::Toggle(0), SHit::Btn(btn::CREATE), SHit::Close] {
            assert!(hits.iter().any(|(_, x)| *x == h), "{h:?}");
        }
        // Compact and short: the card fits the window, the body scrolls.
        d.sheet.layout(&tx, (340.0, 400.0));
        assert!(d.sheet.compact);
        assert!(d.sheet.modal.card.2 <= 340.0);
        assert!(d.sheet.scroll.scrolls());
        // The request follows the form.
        d.sheet.seg = 1;
        d.sheet.fields[fld::DOWNLOADS as usize].set("3");
        d.sheet.fields[fld::PASSWORD as usize].set("pw");
        let r = d.request();
        assert_eq!((r.expiry_days, r.max_downloads, r.password.as_deref(), r.e2e, r.from.as_str()), (7, 3, Some("pw"), true, "Ada"));
    }

    #[test]
    fn tab_moves_between_the_fields() {
        let tx = text();
        let mut d = ShareDlg::new("a".into(), "a".into(), PathBuf::from("/a"), false, String::new());
        d.set_phase(&tx, Phase::Form);
        assert_eq!(d.sheet.focus, Some(fld::DOWNLOADS));
        let tab = Key { code: code::TAB, ch: None, letter: None, ctrl: false, shift: false, alt: false };
        d.sheet.key(tab);
        assert_eq!(d.sheet.focus, Some(fld::PASSWORD));
        let x = Key { code: 0, ch: Some('x'), letter: Some('x'), ctrl: false, shift: false, alt: false };
        d.sheet.key(x);
        assert_eq!(d.sheet.fields[fld::PASSWORD as usize].text(), "x");
        // Digits only in the download limit.
        d.sheet.set_focus(Some(fld::DOWNLOADS));
        d.sheet.key(x);
        assert_eq!(d.sheet.fields[fld::DOWNLOADS as usize].text(), "1");
    }

    #[test]
    fn list_rows_have_copy_and_revoke() {
        let tx = text();
        let mut l = ListDlg::new();
        let share = Share { id: "a1".into(), path: "Documents/a.txt".into(), name: "a.txt".into(), url: "http://h/d?id=a1".into(), size_bytes: 1, expires_at: 0, max_downloads: 2, has_password: true, created_at: String::new() };
        l.status = Some(Status { enabled: true, public_url: Some("http://h/".into()), ..Status::default() });
        l.phase = ListPhase::Loaded(vec![Row { share, download_count: Some(1), downloads_remaining: Some(1) }], true);
        l.rebuild();
        l.sheet.layout(&tx, (980.0, 600.0));
        let hits = l.sheet.hits();
        assert!(hits.iter().any(|(_, h)| *h == SHit::RowCopy(0)));
        assert!(hits.iter().any(|(_, h)| *h == SHit::RowRevoke(0)));
        assert!(row_meta(&l.rows()[0]).starts_with("Documents/a.txt · "));
    }

    #[test]
    fn setup_explains_a_stopped_tailscale() {
        let mut s = SetupDlg::new();
        s.set_status(Status { installed: true, tailscale: Some(Tailscale::NotRunning), ..Status::default() });
        assert_eq!(s.mode, 0);
        assert!(!s.funnel_ready());
        assert!(s.sheet.items.iter().any(|i| matches!(i, Item::Hint(h, _) if h == t("lite.files.share.tsSetup"))));
        // ...and offers the Settings page that sets Tailscale up.
        assert!(s.sheet.items.iter().any(|i| matches!(i, Item::Buttons(b) if b[0].id == btn::TAILSCALE)));
        // Sharing on through a custom URL, Funnel picked while Tailscale is
        // stopped: the hint explains, nothing to apply.
        s.set_status(Status { installed: true, enabled: true, mode: Some("custom".into()), public_url: Some("https://x.example/".into()), tailscale: Some(Tailscale::NotRunning), ..Status::default() });
        s.mode = 0;
        s.edited = true;
        s.rebuild();
        assert!(s.changed());
        assert!(!s.sheet.items.iter().any(|i| matches!(i, Item::Buttons(b) if b[0].id == btn::APPLY)));
        assert!(s.sheet.items.iter().any(|i| matches!(i, Item::Hint(h, _) if h == t("lite.files.share.tsSetup"))));
        // Not installed: the download button, no mode.
        s.set_status(Status { installed: false, ..Status::default() });
        assert!(s.sheet.items.iter().any(|i| matches!(i, Item::Buttons(b) if b[0].id == btn::DOWNLOAD)));
        assert!(!s.sheet.items.iter().any(|i| matches!(i, Item::Choice(..))));
    }
}
