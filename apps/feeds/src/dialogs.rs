//! The dialogs: confirmations, prompts (folder names), and LiteAura's modals:
//! Add a feed (an address, a folder, the feeds a site offers, suggestions),
//! a feed's settings (name, address, folder, full articles, how long to keep
//! its articles; refresh, open the site, unsubscribe) and the Feeds settings
//! (refresh interval, what to keep, mark while scrolling, pictures, OPML).

use lite_feeds_core::store::{self, Feed, FeedPatch, SettingsPatch};
use lite_ui::app::Cx;
use lite_ui::button::{tool_button, Button, ButtonKind};
use lite_ui::canvas::clipped;
use lite_ui::dialog::{Confirm, DialogEvent, Prompt};
use lite_ui::editorial;
use lite_ui::field::{self, FieldEvent, TextField, ToggleRow, LABEL_GAP, LABEL_H};
use lite_ui::keys::code;
use lite_ui::menu::{self, Menu};
use lite_ui::overlay::Modal;
use lite_ui::scroll::Scroll;
use lite_ui::{i18n, theme, Canvas, Key, Weight, R};

use crate::model::{self, KEEP_DAY_CHOICES, KEEP_ITEM_CHOICES, REFRESH_CHOICES};
use crate::{icons, t, Feeds, Focus, Hit, SubFrom, USER};

/// A drop-down of a dialog.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sel {
    AddFolder,
    FeedFolder,
    FeedKeepDays,
    FeedKeepItems,
    Refresh,
    KeepDays,
    KeepItems,
}

/// A part of a dialog a press can hit.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DHit {
    Close,
    /// Text field `n` of the dialog.
    Field(u8),
    /// Subscribe (Add a feed).
    Go,
    Select(Sel),
    /// One of the feeds a site offers.
    Choice(u16),
    Suggest(u16),
    Toggle(u8),
    /// A tool button: feed settings (refresh, open site, unsubscribe) or OPML (import, export).
    Tool(u8),
    ConfirmCancel,
    ConfirmOk,
    PromptField,
    PromptCancel,
    PromptOk,
}

/// What a confirmation does.
pub enum ConfirmFor {
    MarkAll { feed: Option<String>, folder: Option<String> },
    Unsubscribe(String),
    DeleteFolder(String),
    RemoveDownload(String),
}

/// What a prompt's answer is for.
pub enum PromptFor {
    RenameFolder(String),
    /// A new folder, for this drop-down.
    NewFolder(Sel),
}

/// An open drop-down: its menu and the value of each row.
pub struct Popup {
    pub which: Sel,
    pub menu: Menu,
    pub values: Vec<String>,
}

/// The value of the "New folder…" row.
const NEW_FOLDER: &str = "\u{1}new";
const ROW_H: f32 = 40.0;
const CHOICE_H: f32 = 46.0;
const FIELD_H: f32 = 36.0;
const SELECT_W: f32 = 320.0;

/// A modal's body: placed, scrolled, and its parts (relative to the content's top left).
#[derive(Default)]
pub struct Body {
    pub modal: Option<Modal>,
    pub scroll: Scroll,
    pub parts: Vec<(R, DHit)>,
}

impl Body {
    fn place(&mut self, win: (f32, f32), wide: bool, content: f32) {
        let m = Modal::place(win, wide, content);
        self.scroll.layout(content, m.body.3);
        self.modal = Some(m);
    }

    fn modal(&self) -> Modal {
        self.modal.unwrap_or(Modal { card: (0.0, 0.0, 0.0, 0.0), close: (0.0, 0.0, 0.0, 0.0), title: (0.0, 0.0), body: (0.0, 0.0, 0.0, 0.0) })
    }

    /// Where the content's origin is on screen.
    fn origin(&self) -> (f32, f32) {
        let b = self.modal().body;
        (b.0, b.1 - self.scroll.offset())
    }

    /// A part's rectangle on screen.
    fn abs(&self, r: R) -> R {
        let (x, y) = self.origin();
        (x + r.0, y + r.1, r.2, r.3)
    }

    /// The hits of the card: the veil, the card, close, and the parts cut to the body.
    fn hits(&self, out: &mut Vec<(R, Hit)>, win: (f32, f32)) {
        let m = self.modal();
        out.push(((0.0, 0.0, win.0, win.1), Hit::Modal));
        out.push((m.card, Hit::Modal));
        out.push((m.close, Hit::Dlg(DHit::Close)));
        let b = m.body;
        for &(r, h) in &self.parts {
            let r = self.abs(r);
            let top = r.1.max(b.1);
            let bottom = (r.1 + r.3).min(b.1 + b.3);
            if bottom > top {
                out.push(((r.0, top, r.2, bottom - top), Hit::Dlg(h)));
            }
        }
    }

    fn rect(&self, h: DHit) -> Option<R> {
        self.parts.iter().find(|(_, x)| *x == h).map(|(r, _)| self.abs(*r))
    }
}

pub struct AddDlg {
    pub url: TextField,
    pub folder: Option<String>,
    pub choices: Vec<(String, String)>,
    pub busy: bool,
    pub body: Body,
    choose_y: f32,
    sugg_y: f32,
}

pub struct FeedDlg {
    pub feed: Feed,
    pub name: TextField,
    pub url: TextField,
    pub full_text: ToggleRow,
    pub status: Vec<String>,
    pub body: Body,
    full_y: f32,
}

pub struct SetDlg {
    pub mark: ToggleRow,
    pub pics: ToggleRow,
    pub body: Body,
    mark_y: f32,
    pics_y: f32,
    opml_y: f32,
}

pub enum Dialog {
    Confirm(Confirm, ConfirmFor),
    Prompt(Prompt, PromptFor),
    Add(Box<AddDlg>),
    Feed(Box<FeedDlg>),
    Settings(Box<SetDlg>),
}

fn days_label(n: i64) -> String {
    i18n::tp("plugin.feeds.settings.days", n, &[])
}

fn items_label(n: i64) -> String {
    i18n::tp("plugin.feeds.count.items", n, &[])
}

/// A labelled control's label, then the control below it: returns the control's rectangle.
fn labelled(y: &mut f32, w: f32, h: f32) -> R {
    let r = (0.0, *y + LABEL_H + LABEL_GAP, w, h);
    *y = r.1 + h + 16.0;
    r
}

impl Feeds {
    // ---------- Opening ----------

    fn push_dialog(&mut self, cx: &mut Cx<Self>, d: Dialog) {
        self.close_menus_pub();
        self.dialogs.push(d);
        self.layout_dialogs();
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn close_menus_pub(&mut self) {
        self.head_bar.close_menu();
        self.art_bar.close_menu();
        self.popup = None;
        self.ctx = None;
    }

    fn pop_dialog(&mut self, cx: &mut Cx<Self>) {
        // A feed's name and address are saved when its dialog closes.
        if let Some(Dialog::Feed(_)) = self.dialogs.last() {
            self.save_feed_fields(cx);
        }
        self.dialogs.pop();
        self.popup = None;
        if matches!(self.focus, Focus::Dlg(_)) {
            self.focus = Focus::None;
        }
        self.dialog_focus_top();
        self.fx.reset();
        cx.mark(self.id);
    }

    /// The top dialog's first field takes the keyboard (the Add dialog's address).
    fn dialog_focus_top(&mut self) {
        if let Some(Dialog::Add(_)) = self.dialogs.last() {
            self.focus = Focus::Dlg(0);
            self.dialog_focus(0);
        }
    }

    pub fn open_add(&mut self, cx: &mut Cx<Self>) {
        let mut url = TextField::new("");
        url.max_len = 2000;
        let folder = match &self.scope {
            crate::Scope::Folder(id) => Some(id.clone()),
            _ => None,
        };
        // The suggestions show which ones are subscribed already.
        self.suggestions = self.starters();
        self.push_dialog(cx, Dialog::Add(Box::new(AddDlg { url, folder, choices: Vec::new(), busy: false, body: Body::default(), choose_y: 0.0, sugg_y: 0.0 })));
        self.search.focused = false;
        self.focus = Focus::Dlg(0);
        self.dialog_focus(0);
    }

    pub fn open_feed_settings(&mut self, cx: &mut Cx<Self>, id: &str) {
        let feed = match store::feed(&self.db, USER, id) {
            Ok(f) => f,
            Err(e) => return self.fail("plugin.feeds.toast.loadFailed", e),
        };
        let mut name = TextField::new(&feed.custom_title);
        name.max_len = 200;
        let mut url = TextField::new(&feed.url);
        url.max_len = 2000;
        let full_text = ToggleRow::new(t("plugin.feeds.feedSettings.fullText"), t("plugin.feeds.feedSettings.fullTextHint"));
        self.push_dialog(cx, Dialog::Feed(Box::new(FeedDlg { feed, name, url, full_text, status: Vec::new(), body: Body::default(), full_y: 0.0 })));
    }

    pub fn open_settings(&mut self, cx: &mut Cx<Self>) {
        let mark = ToggleRow::new(t("plugin.feeds.settings.markOnScroll"), "");
        let pics = ToggleRow::new(t("plugin.feeds.settings.loadImages"), t("plugin.feeds.settings.loadImagesHint"));
        self.push_dialog(cx, Dialog::Settings(Box::new(SetDlg { mark, pics, body: Body::default(), mark_y: 0.0, pics_y: 0.0, opml_y: 0.0 })));
    }

    // ---------- Subscription answers ----------

    /// A subscription went through: the Add dialog closes when it asked.
    pub fn dialogs_subscribed(&mut self, from: &SubFrom, _id: &str) {
        if matches!(from, SubFrom::Add) {
            if let Some(i) = self.dialogs.iter().position(|d| matches!(d, Dialog::Add(_))) {
                self.dialogs.remove(i);
                if matches!(self.focus, Focus::Dlg(_)) {
                    self.focus = Focus::None;
                }
            }
        }
        self.layout_dialogs();
    }

    pub fn dialogs_choices(&mut self, list: Vec<(String, String)>) {
        for d in &mut self.dialogs {
            if let Dialog::Add(a) = d {
                a.busy = false;
                a.choices = list.clone();
            }
        }
        self.layout_dialogs();
    }

    pub fn dialogs_subscribe_failed(&mut self) {
        for d in &mut self.dialogs {
            if let Dialog::Add(a) = d {
                a.busy = false;
            }
        }
        self.layout_dialogs();
    }

    fn submit_add(&mut self, cx: &mut Cx<Self>, url: Option<String>) {
        let Some(Dialog::Add(a)) = self.dialogs.last_mut() else { return };
        if a.busy {
            return;
        }
        let url = url.unwrap_or_else(|| a.url.text().trim().to_string());
        if url.is_empty() {
            return;
        }
        a.busy = true;
        let folder = a.folder.clone();
        self.subscribe(url, folder, SubFrom::Add);
        self.layout_dialogs();
        cx.mark(self.id);
    }

    // ---------- Focus and typing ----------

    pub fn dialog_blur(&mut self) {
        for d in &mut self.dialogs {
            match d {
                Dialog::Add(a) => a.url.focused = false,
                Dialog::Feed(f) => {
                    f.name.focused = false;
                    f.url.focused = false;
                }
                _ => {}
            }
        }
    }

    pub fn dialog_focus(&mut self, i: u8) {
        self.dialog_blur();
        match self.dialogs.last_mut() {
            Some(Dialog::Add(a)) => a.url.focused = true,
            Some(Dialog::Feed(f)) => {
                if i == 0 {
                    f.name.focused = true;
                } else {
                    f.url.focused = true;
                }
            }
            _ => {}
        }
    }

    fn focused_field(&mut self) -> Option<&mut TextField> {
        let Focus::Dlg(i) = self.focus else { return None };
        match self.dialogs.last_mut() {
            Some(Dialog::Add(a)) => Some(&mut a.url),
            Some(Dialog::Feed(f)) => Some(if i == 0 { &mut f.name } else { &mut f.url }),
            _ => None,
        }
    }

    pub fn dialog_paste(&mut self, cx: &mut Cx<Self>, s: &str) {
        if let Some(Dialog::Prompt(p, _)) = self.dialogs.last_mut() {
            p.field.insert(s);
            cx.mark(self.id);
            return;
        }
        if let Some(f) = self.focused_field() {
            f.insert(s.trim());
            cx.mark(self.id);
        }
    }

    /// Saves a feed's name and address from its dialog, when they changed.
    fn save_feed_fields(&mut self, cx: &mut Cx<Self>) {
        let Some(Dialog::Feed(f)) = self.dialogs.last_mut() else { return };
        let name = f.name.text().trim().to_string();
        let url = f.url.text().trim().to_string();
        let mut patch = FeedPatch::default();
        if name != f.feed.custom_title {
            patch.title = Some(name);
        }
        if !url.is_empty() && url != f.feed.url {
            if lite_feeds_core::fetch::check_url(&url).is_err() {
                f.url.set(&f.feed.url);
            } else {
                patch.url = Some(url);
            }
        }
        if patch.title.is_none() && patch.url.is_none() {
            return;
        }
        let id = f.feed.id.clone();
        self.save_feed(cx, &id, patch);
    }

    fn save_feed(&mut self, cx: &mut Cx<Self>, id: &str, patch: FeedPatch) {
        match store::update_feed(&self.db, USER, id, &patch) {
            Ok(feed) => {
                if let Some(Dialog::Feed(f)) = self.dialogs.iter_mut().rev().find(|d| matches!(d, Dialog::Feed(_))) {
                    f.feed = feed;
                }
                self.changed(cx);
                self.layout_dialogs();
            }
            Err(e) => self.fail("plugin.feeds.toast.saveFailed", e),
        }
    }

    fn save_settings(&mut self, cx: &mut Cx<Self>, patch: SettingsPatch) {
        match store::save_settings(&self.db, USER, &patch) {
            Ok(s) => {
                self.settings = s;
                if patch.refresh_minutes.is_some() {
                    // Shorter intervals apply now.
                    self.reload_all(cx, true);
                    let at = crate::net::next_due(&self.db);
                    self.refresh_at = at.map(|at| std::time::Instant::now() + (at - chrono::Utc::now()).to_std().unwrap_or_default());
                }
                self.wanted.clear();
                self.relayout(cx);
            }
            Err(e) => self.fail("plugin.feeds.toast.saveFailed", e),
        }
    }

    // ---------- Layout ----------

    pub fn layout_dialogs(&mut self) {
        let win = (self.w, self.h);
        if win.0 < 1.0 {
            return;
        }
        let text = &self.text;
        let n_sugg = self.suggestions.len();
        let now = chrono::Utc::now();
        for d in &mut self.dialogs {
            match d {
                Dialog::Confirm(c, _) => c.layout(text, win.0, win.1),
                Dialog::Prompt(p, _) => p.layout(text, win.0, win.1),
                Dialog::Add(a) => {
                    let bw = Modal::body_width(win.0, false);
                    let mut parts = Vec::new();
                    let mut y = 0.0;
                    let go_w = Button::new(t("plugin.feeds.action.subscribe"), ButtonKind::Primary).icon(icons::plus).size(13.5).width(text);
                    let field = labelled(&mut y, (bw - go_w - 8.0).max(80.0), FIELD_H);
                    parts.push((field, DHit::Field(0)));
                    parts.push(((field.0 + field.2 + 8.0, field.1, go_w, FIELD_H), DHit::Go));
                    let sel = labelled(&mut y, bw.min(SELECT_W), FIELD_H);
                    parts.push((sel, DHit::Select(Sel::AddFolder)));
                    a.choose_y = y;
                    if !a.choices.is_empty() {
                        y += 26.0;
                        for i in 0..a.choices.len() {
                            parts.push(((0.0, y, bw, CHOICE_H), DHit::Choice(i as u16)));
                            y += CHOICE_H;
                        }
                        y += 12.0;
                    }
                    a.sugg_y = y;
                    y += 26.0;
                    for i in 0..n_sugg {
                        parts.push(((bw - 34.0, y + i as f32 * ROW_H + 3.0, 34.0, 34.0), DHit::Suggest(i as u16)));
                    }
                    y += n_sugg as f32 * ROW_H;
                    a.body.parts = parts;
                    a.body.place(win, false, y);
                }
                Dialog::Feed(f) => {
                    let bw = Modal::body_width(win.0, false);
                    let mut parts = Vec::new();
                    let mut status = Vec::new();
                    if let Some(ok) = &f.feed.last_ok_at {
                        status.push(i18n::tf("plugin.feeds.feedSettings.updated", &[("when", &model::format_when(ok, now))]));
                    }
                    if !f.feed.error.is_empty() {
                        status.push(i18n::tf("plugin.feeds.feedSettings.error", &[("error", &f.feed.error)]));
                    }
                    let mut lines = Vec::new();
                    for s in &status {
                        lines.extend(crate::list::clamp_lines(text, s, 12.5, Weight::Regular, bw, 4));
                    }
                    f.status = lines;
                    let mut y = if f.status.is_empty() { 0.0 } else { f.status.len() as f32 * 18.0 + 14.0 };
                    parts.push((labelled(&mut y, bw, FIELD_H), DHit::Field(0)));
                    parts.push((labelled(&mut y, bw, FIELD_H), DHit::Field(1)));
                    parts.push((labelled(&mut y, bw.min(SELECT_W), FIELD_H), DHit::Select(Sel::FeedFolder)));
                    f.full_y = y;
                    let fh = f.full_text.layout(text, bw);
                    parts.push(((0.0, y, bw, fh), DHit::Toggle(0)));
                    y += fh + 16.0;
                    parts.push((labelled(&mut y, bw.min(SELECT_W), FIELD_H), DHit::Select(Sel::FeedKeepDays)));
                    parts.push((labelled(&mut y, bw.min(SELECT_W), FIELD_H), DHit::Select(Sel::FeedKeepItems)));
                    for i in 0..3u8 {
                        parts.push(((i as f32 * 38.0, y, 34.0, 34.0), DHit::Tool(i)));
                    }
                    y += 34.0;
                    f.body.parts = parts;
                    f.body.place(win, false, y);
                }
                Dialog::Settings(s) => {
                    let bw = Modal::body_width(win.0, false);
                    let sw = bw.min(SELECT_W);
                    let mut parts = Vec::new();
                    let mut y = 0.0;
                    parts.push((labelled(&mut y, sw, FIELD_H), DHit::Select(Sel::Refresh)));
                    parts.push((labelled(&mut y, sw, FIELD_H), DHit::Select(Sel::KeepDays)));
                    parts.push((labelled(&mut y, sw, FIELD_H), DHit::Select(Sel::KeepItems)));
                    s.mark_y = y;
                    let mh = s.mark.layout(text, bw);
                    parts.push(((0.0, y, bw, mh), DHit::Toggle(0)));
                    y += mh + 10.0;
                    s.pics_y = y;
                    let ph = s.pics.layout(text, bw);
                    parts.push(((0.0, y, bw, ph), DHit::Toggle(1)));
                    y += ph + 16.0;
                    s.opml_y = y;
                    y += LABEL_H + LABEL_GAP;
                    parts.push(((0.0, y, 34.0, 34.0), DHit::Tool(3)));
                    parts.push(((38.0, y, 34.0, 34.0), DHit::Tool(4)));
                    y += 34.0;
                    s.body.parts = parts;
                    s.body.place(win, false, y);
                }
            }
        }
    }

    // ---------- Painting ----------

    /// The label a drop-down shows.
    fn select_label(&self, which: Sel) -> String {
        let folder = |id: &Option<String>| match id {
            Some(id) => self.folders.iter().find(|(f, _)| f == id).map(|(_, n)| n.clone()).unwrap_or_default(),
            None => t("plugin.feeds.folder.none").to_string(),
        };
        let feed = self.dialogs.iter().rev().find_map(|d| match d {
            Dialog::Feed(f) => Some(&f.feed),
            _ => None,
        });
        match which {
            Sel::AddFolder => folder(&self.dialogs.iter().rev().find_map(|d| match d {
                Dialog::Add(a) => Some(a.folder.clone()),
                _ => None,
            }).flatten()),
            Sel::FeedFolder => folder(&feed.and_then(|f| f.folder_id.clone())),
            Sel::FeedKeepDays => match feed.map(|f| f.keep_days).unwrap_or(0) {
                0 => t("plugin.feeds.settings.default").to_string(),
                n => days_label(n),
            },
            Sel::FeedKeepItems => match feed.map(|f| f.keep_items).unwrap_or(0) {
                0 => t("plugin.feeds.settings.default").to_string(),
                n => items_label(n),
            },
            Sel::Refresh => model::minutes_label(self.settings.refresh_minutes),
            Sel::KeepDays => days_label(self.settings.keep_days),
            Sel::KeepItems => items_label(self.settings.keep_items),
        }
    }

    fn paint_select(&mut self, cv: &mut Canvas, r: R, which: Sel, label_text: &str, values: &[(Sel, String)]) {
        let th = theme::current();
        field::label(cv, &mut self.text, r.0, r.1 - LABEL_H - LABEL_GAP, r.2, label_text);
        let open = self.popup.as_ref().is_some_and(|p| p.which == which);
        let label = values.iter().find(|(s, _)| *s == which).map(|(_, l)| l.clone()).unwrap_or_default();
        let (x, y) = menu::select_button(cv, &mut self.text, r, &label, self.fx.get(Hit::Dlg(DHit::Select(which))), open);
        icons::chevron_down(cv, x, y, 16.0, th.color("palette.muted"));
    }

    pub fn paint_dialogs(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let n = self.dialogs.len();
        let win = (self.w, self.h);
        let full = (0.0, 0.0, win.0, win.1);
        for k in 0..n {
            let top = k + 1 == n;
            let mut local: Vec<(R, Hit)> = Vec::new();
            let h = |fx: &lite_ui::anim::Fades<Hit>, x: DHit| fx.get(Hit::Dlg(x));
            // The drop-downs' values, read while the dialog is in place.
            let sels: Vec<Sel> = match &self.dialogs[k] {
                Dialog::Add(a) => &a.body.parts,
                Dialog::Feed(f) => &f.body.parts,
                Dialog::Settings(s) => &s.body.parts,
                _ => &[][..],
            }
            .iter()
            .filter_map(|(_, p)| match p {
                DHit::Select(s) => Some(*s),
                _ => None,
            })
            .collect();
            let values: Vec<(Sel, String)> = sels.into_iter().map(|s| (s, self.select_label(s))).collect();
            // Each dialog is taken out while it paints (the selects read the app).
            let mut d = std::mem::replace(&mut self.dialogs[k], Dialog::Confirm(Confirm::new(String::new(), "", "", false), ConfirmFor::DeleteFolder(String::new())));
            match &mut d {
                Dialog::Confirm(c, _) => {
                    local.push((full, Hit::Modal));
                    c.paint(cv, &mut self.text, full, [h(&self.fx, DHit::ConfirmCancel), h(&self.fx, DHit::ConfirmOk)]);
                    local.push((c.cancel_r, Hit::Dlg(DHit::ConfirmCancel)));
                    local.push((c.ok_r, Hit::Dlg(DHit::ConfirmOk)));
                }
                Dialog::Prompt(p, _) => {
                    local.push((full, Hit::Modal));
                    p.paint(cv, &mut self.text, full, [h(&self.fx, DHit::PromptCancel), h(&self.fx, DHit::PromptOk)]);
                    local.push((p.card, Hit::Modal));
                    local.push((p.field_r, Hit::Dlg(DHit::PromptField)));
                    local.push((p.cancel_r, Hit::Dlg(DHit::PromptCancel)));
                    local.push((p.ok_r, Hit::Dlg(DHit::PromptOk)));
                }
                Dialog::Add(a) => {
                    a.body.hits(&mut local, win);
                    self.paint_add(cv, a, &values);
                }
                Dialog::Feed(f) => {
                    f.body.hits(&mut local, win);
                    self.paint_feed(cv, f, &values);
                }
                Dialog::Settings(s) => {
                    s.body.hits(&mut local, win);
                    self.paint_settings(cv, s, &values);
                }
            }
            self.dialogs[k] = d;
            if top {
                hits.extend(local);
            }
        }
    }

    fn paint_add(&mut self, cv: &mut Canvas, a: &mut AddDlg, values: &[(Sel, String)]) {
        let win = (self.w, self.h);
        let m = a.body.modal();
        m.paint(cv, &mut self.text, win, t("plugin.feeds.add.title"), self.fx.get(Hit::Dlg(DHit::Close)));
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        let b = m.body;
        let (ox, oy) = a.body.origin();
        let parts = a.body.parts.clone();
        clipped(cv, b, |cv| {
            for (r, part) in parts {
                let r = (ox + r.0, oy + r.1, r.2, r.3);
                match part {
                    DHit::Field(_) => {
                        field::label(cv, &mut self.text, r.0, r.1 - LABEL_H - LABEL_GAP, b.2, t("plugin.feeds.add.address"));
                        a.url.paint(cv, &mut self.text, r, 13.5, t("plugin.feeds.add.placeholder"));
                    }
                    DHit::Go => {
                        Button::new(t("plugin.feeds.action.subscribe"), ButtonKind::Primary).icon(icons::plus).size(13.5).disabled(a.busy).paint(cv, &mut self.text, r, self.fx.get(Hit::Dlg(DHit::Go)));
                    }
                    DHit::Select(s) => self.paint_select(cv, r, s, t("plugin.feeds.folder"), values),
                    DHit::Choice(i) => {
                        let Some((url, title)) = a.choices.get(i as usize) else { continue };
                        lite_ui::data::row_hover(cv, r, self.fx.get(Hit::Dlg(part)));
                        let cy = r.1 + r.3 / 2.0;
                        icons::broadcast(cv, r.0 + 12.0, cy, 16.0, muted);
                        let name = if title.is_empty() { url.as_str() } else { title.as_str() };
                        self.text.draw_fit(cv, name, r.0 + 32.0, (cy - 3.0).round(), 13.5, Weight::Medium, fg, r.2 - 40.0);
                        self.text.draw_fit(cv, url, r.0 + 32.0, (cy + 13.0).round(), 11.0, Weight::Regular, muted, r.2 - 40.0);
                    }
                    DHit::Suggest(i) => {
                        let Some(s) = self.suggestions.get(i as usize) else { continue };
                        let row = (ox, r.1 - 3.0, b.2, ROW_H);
                        if i > 0 {
                            editorial::hairline(cv, row.0, row.1, row.2);
                        }
                        let cy = row.1 + ROW_H / 2.0;
                        if s.podcast {
                            icons::mic(cv, row.0 + 8.0, cy, 16.0, muted);
                        } else {
                            icons::broadcast(cv, row.0 + 8.0, cy, 16.0, muted);
                        }
                        self.text.draw_fit(cv, &s.title, row.0 + 28.0, (cy + 13.5 * 0.36).round(), 13.5, Weight::Regular, fg, row.2 - 28.0 - 44.0);
                        let (bx, by) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
                        if s.subscribed {
                            tool_button(cv, bx, by, 32.0, icons::check, accent, 0.0);
                        } else if s.busy {
                            lite_ui::feedback::spinner(cv, bx, by, 16.0, 0.0, muted);
                        } else {
                            tool_button(cv, bx, by, 32.0, icons::plus, fg, self.fx.get(Hit::Dlg(part)));
                        }
                    }
                    _ => {}
                }
            }
            if !a.choices.is_empty() {
                self.text.draw_fit(cv, t("plugin.feeds.add.choose"), ox, (oy + a.choose_y + 16.0).round(), 12.5, Weight::Regular, muted, b.2);
            }
            self.text.draw(cv, &t("plugin.feeds.add.suggestions").to_uppercase(), ox, (oy + a.sugg_y + 16.0).round(), 10.5, Weight::Mono, muted);
        });
        if a.body.scroll.scrolls() {
            a.body.scroll.paint_bar(cv, (b.0, b.1, b.2 + 14.0, b.3));
        }
    }

    fn paint_feed(&mut self, cv: &mut Canvas, f: &mut FeedDlg, values: &[(Sel, String)]) {
        let win = (self.w, self.h);
        let m = f.body.modal();
        m.paint(cv, &mut self.text, win, &f.feed.display_title(), self.fx.get(Hit::Dlg(DHit::Close)));
        let th = theme::current();
        let (fg, muted, danger) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.danger"));
        let b = m.body;
        let (ox, oy) = f.body.origin();
        let parts = f.body.parts.clone();
        clipped(cv, b, |cv| {
            for (k, s) in f.status.iter().enumerate() {
                self.text.draw(cv, s, ox, (oy + k as f32 * 18.0 + 13.0).round(), 12.5, Weight::Regular, muted);
            }
            for (r, part) in parts {
                let r = (ox + r.0, oy + r.1, r.2, r.3);
                match part {
                    DHit::Field(0) => {
                        field::label(cv, &mut self.text, r.0, r.1 - LABEL_H - LABEL_GAP, b.2, t("plugin.feeds.feedSettings.name"));
                        f.name.paint(cv, &mut self.text, r, 13.5, &f.feed.title);
                    }
                    DHit::Field(_) => {
                        field::label(cv, &mut self.text, r.0, r.1 - LABEL_H - LABEL_GAP, b.2, t("plugin.feeds.feedSettings.url"));
                        f.url.paint(cv, &mut self.text, r, 13.5, "");
                    }
                    DHit::Select(s) => {
                        let label = match s {
                            Sel::FeedFolder => t("plugin.feeds.folder"),
                            Sel::FeedKeepDays => t("plugin.feeds.settings.keepDays"),
                            _ => t("plugin.feeds.settings.keepItems"),
                        };
                        self.paint_select(cv, r, s, label, values);
                    }
                    DHit::Toggle(_) => f.full_text.paint(cv, &mut self.text, r, if f.feed.full_text { 1.0 } else { 0.0 }, self.fx.get(Hit::Dlg(part))),
                    DHit::Tool(i) => {
                        let (icon, color): (lite_ui::icons::IconFn, _) = match i {
                            0 => (icons::refresh, fg),
                            1 => (icons::link, fg),
                            _ => (lite_ui::icons::trash, danger),
                        };
                        tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 32.0, icon, color, self.fx.get(Hit::Dlg(part)));
                    }
                    _ => {}
                }
            }
        });
        if f.body.scroll.scrolls() {
            f.body.scroll.paint_bar(cv, (b.0, b.1, b.2 + 14.0, b.3));
        }
    }

    fn paint_settings(&mut self, cv: &mut Canvas, s: &mut SetDlg, values: &[(Sel, String)]) {
        let win = (self.w, self.h);
        let m = s.body.modal();
        m.paint(cv, &mut self.text, win, t("plugin.feeds.settings.title"), self.fx.get(Hit::Dlg(DHit::Close)));
        let th = theme::current();
        let fg = th.color("palette.text");
        let b = m.body;
        let (ox, oy) = s.body.origin();
        let parts = s.body.parts.clone();
        let (mark, pics) = (self.settings.mark_on_scroll, self.settings.proxy_images);
        clipped(cv, b, |cv| {
            for (r, part) in parts {
                let r = (ox + r.0, oy + r.1, r.2, r.3);
                match part {
                    DHit::Select(sel) => {
                        let label = match sel {
                            Sel::Refresh => t("plugin.feeds.settings.refresh"),
                            Sel::KeepDays => t("plugin.feeds.settings.keepDays"),
                            _ => t("plugin.feeds.settings.keepItems"),
                        };
                        self.paint_select(cv, r, sel, label, values);
                    }
                    DHit::Toggle(0) => s.mark.paint(cv, &mut self.text, r, if mark { 1.0 } else { 0.0 }, self.fx.get(Hit::Dlg(part))),
                    DHit::Toggle(_) => s.pics.paint(cv, &mut self.text, r, if pics { 1.0 } else { 0.0 }, self.fx.get(Hit::Dlg(part))),
                    DHit::Tool(i) => {
                        let icon: lite_ui::icons::IconFn = if i == 3 { icons::upload } else { icons::download };
                        tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 32.0, icon, fg, self.fx.get(Hit::Dlg(part)));
                    }
                    _ => {}
                }
            }
            field::label(cv, &mut self.text, ox, oy + s.opml_y, b.2, t("plugin.feeds.settings.opml"));
        });
        if s.body.scroll.scrolls() {
            s.body.scroll.paint_bar(cv, (b.0, b.1, b.2 + 14.0, b.3));
        }
    }

    pub fn paint_popup(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let Some(p) = &self.popup else { return };
        let accent = theme::current().color("palette.accent");
        hits.push((p.menu.rect, Hit::Modal));
        for i in 0..p.menu.items.len() {
            if let Some(r) = p.menu.row_rect(i) {
                hits.push((r, Hit::Popup(i as u16)));
            }
        }
        let fx = &self.fx;
        p.menu.paint(cv, &mut self.text, |i| fx.get(Hit::Popup(i as u16)), |cv, x, y| icons::check(cv, x, y, 16.0, accent));
    }

    // ---------- Input ----------

    fn open_select(&mut self, cx: &mut Cx<Self>, which: Sel) {
        if self.popup.as_ref().is_some_and(|p| p.which == which) {
            self.popup = None;
            cx.mark(self.id);
            return;
        }
        let rect = self.dialogs.last().and_then(|d| match d {
            Dialog::Add(a) => a.body.rect(DHit::Select(which)),
            Dialog::Feed(f) => f.body.rect(DHit::Select(which)),
            Dialog::Settings(s) => s.body.rect(DHit::Select(which)),
            _ => None,
        });
        let Some(anchor) = rect else { return };
        let mut labels = Vec::new();
        let mut values = Vec::new();
        let cur: String = match which {
            Sel::AddFolder | Sel::FeedFolder => {
                labels.push(t("plugin.feeds.folder.none").to_string());
                values.push(String::new());
                for (id, name) in &self.folders {
                    labels.push(name.clone());
                    values.push(id.clone());
                }
                labels.push(t("plugin.feeds.folder.new").to_string());
                values.push(NEW_FOLDER.to_string());
                match self.dialogs.last() {
                    Some(Dialog::Add(a)) => a.folder.clone().unwrap_or_default(),
                    Some(Dialog::Feed(f)) => f.feed.folder_id.clone().unwrap_or_default(),
                    _ => String::new(),
                }
            }
            Sel::FeedKeepDays | Sel::FeedKeepItems => {
                let (choices, label): (&[i64], fn(i64) -> String) = if which == Sel::FeedKeepDays { (KEEP_DAY_CHOICES, days_label) } else { (KEEP_ITEM_CHOICES, items_label) };
                labels.push(t("plugin.feeds.settings.default").to_string());
                values.push("0".to_string());
                for &n in choices {
                    labels.push(label(n));
                    values.push(n.to_string());
                }
                match self.dialogs.last() {
                    Some(Dialog::Feed(f)) => (if which == Sel::FeedKeepDays { f.feed.keep_days } else { f.feed.keep_items }).to_string(),
                    _ => "0".to_string(),
                }
            }
            Sel::Refresh | Sel::KeepDays | Sel::KeepItems => {
                let (choices, label, now): (&[i64], fn(i64) -> String, i64) = match which {
                    Sel::Refresh => (REFRESH_CHOICES, model::minutes_label, self.settings.refresh_minutes),
                    Sel::KeepDays => (KEEP_DAY_CHOICES, days_label, self.settings.keep_days),
                    _ => (KEEP_ITEM_CHOICES, items_label, self.settings.keep_items),
                };
                for &n in choices {
                    labels.push(label(n));
                    values.push(n.to_string());
                }
                now.to_string()
            }
        };
        let selected = values.iter().position(|v| *v == cur);
        let menu = Menu::open(&self.text, &labels, selected, anchor, (self.w, self.h));
        self.popup = Some(Popup { which, menu, values });
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn pick_popup(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(p) = self.popup.take() else { return };
        self.fx.reset();
        cx.mark(self.id);
        let Some(v) = p.values.get(i).cloned() else { return };
        if v == NEW_FOLDER {
            return self.prompt(cx, t("plugin.feeds.folder.namePrompt").to_string(), "", PromptFor::NewFolder(p.which));
        }
        self.set_select(cx, p.which, v);
    }

    fn set_select(&mut self, cx: &mut Cx<Self>, which: Sel, v: String) {
        let num = v.parse::<i64>().unwrap_or(0);
        match which {
            Sel::AddFolder => {
                if let Some(a) = self.dialogs.iter_mut().rev().find_map(|d| match d {
                    Dialog::Add(a) => Some(a),
                    _ => None,
                }) {
                    a.folder = (!v.is_empty()).then_some(v);
                }
                cx.mark(self.id);
            }
            Sel::FeedFolder | Sel::FeedKeepDays | Sel::FeedKeepItems => {
                let Some(id) = self.dialogs.iter().rev().find_map(|d| match d {
                    Dialog::Feed(f) => Some(f.feed.id.clone()),
                    _ => None,
                }) else {
                    return;
                };
                let patch = match which {
                    Sel::FeedFolder => FeedPatch { folder_id: Some((!v.is_empty()).then_some(v)), ..FeedPatch::default() },
                    Sel::FeedKeepDays => FeedPatch { keep_days: Some(num), ..FeedPatch::default() },
                    _ => FeedPatch { keep_items: Some(num), ..FeedPatch::default() },
                };
                self.save_feed(cx, &id, patch);
            }
            Sel::Refresh => self.save_settings(cx, SettingsPatch { refresh_minutes: Some(num), ..SettingsPatch::default() }),
            Sel::KeepDays => self.save_settings(cx, SettingsPatch { keep_days: Some(num), ..SettingsPatch::default() }),
            Sel::KeepItems => self.save_settings(cx, SettingsPatch { keep_items: Some(num), ..SettingsPatch::default() }),
        }
    }

    pub fn press_dialog(&mut self, cx: &mut Cx<Self>, h: DHit, x: f32, y: f32) {
        match h {
            DHit::Close => self.pop_dialog(cx),
            DHit::ConfirmCancel => self.pop_dialog(cx),
            DHit::ConfirmOk => self.confirmed(cx),
            DHit::PromptField | DHit::PromptCancel | DHit::PromptOk => {
                let ev = match self.dialogs.last_mut() {
                    Some(Dialog::Prompt(p, _)) => p.press(&self.text, x, y),
                    _ => return,
                };
                self.prompt_event(cx, ev);
            }
            DHit::Field(i) => {
                self.set_focus(cx, Focus::Dlg(i));
                let rect = self.dialogs.last().and_then(|d| match d {
                    Dialog::Add(a) => a.body.rect(h),
                    Dialog::Feed(f) => f.body.rect(h),
                    _ => None,
                });
                let text = std::mem::take(&mut self.text);
                if let (Some(r), Some(f)) = (rect, self.focused_field()) {
                    f.click(&text, r, x, 13.5);
                }
                self.text = text;
                cx.mark(self.id);
            }
            DHit::Go => self.submit_add(cx, None),
            DHit::Select(s) => self.open_select(cx, s),
            DHit::Choice(i) => {
                let url = match self.dialogs.last() {
                    Some(Dialog::Add(a)) => a.choices.get(i as usize).map(|c| c.0.clone()),
                    _ => None,
                };
                if url.is_some() {
                    self.submit_add(cx, url);
                }
            }
            DHit::Suggest(i) => {
                self.subscribe_suggestion(cx, i as usize);
            }
            DHit::Toggle(i) => match self.dialogs.last() {
                Some(Dialog::Feed(f)) => {
                    let (id, on) = (f.feed.id.clone(), !f.feed.full_text);
                    self.save_feed(cx, &id, FeedPatch { full_text: Some(on), ..FeedPatch::default() });
                }
                Some(Dialog::Settings(_)) => {
                    let patch = if i == 0 {
                        SettingsPatch { mark_on_scroll: Some(!self.settings.mark_on_scroll), ..SettingsPatch::default() }
                    } else {
                        SettingsPatch { proxy_images: Some(!self.settings.proxy_images), ..SettingsPatch::default() }
                    };
                    self.save_settings(cx, patch);
                }
                _ => {}
            },
            DHit::Tool(i) => {
                let feed = match self.dialogs.last() {
                    Some(Dialog::Feed(f)) => Some((f.feed.id.clone(), if f.feed.site_url.is_empty() { f.feed.url.clone() } else { f.feed.site_url.clone() })),
                    _ => None,
                };
                match (i, feed) {
                    (0, Some((id, _))) => self.refresh(cx, Some(id)),
                    (1, Some((_, site))) => {
                        crate::open_external(&site);
                    }
                    (2, Some((id, _))) => {
                        self.pop_dialog(cx);
                        self.ask_unsubscribe(cx, &id);
                    }
                    (3, _) => self.ask_import(cx),
                    (4, _) => self.ask_export(cx),
                    _ => {}
                }
            }
        }
    }

    /// The top confirmation was accepted.
    fn confirmed(&mut self, cx: &mut Cx<Self>) {
        let Some(Dialog::Confirm(_, what)) = self.dialogs.pop() else { return };
        self.fx.reset();
        cx.mark(self.id);
        match what {
            ConfirmFor::MarkAll { feed, folder } => self.do_mark_all(cx, feed.as_deref(), folder.as_deref(), None),
            ConfirmFor::Unsubscribe(id) => self.unsubscribe(cx, &id),
            ConfirmFor::DeleteFolder(id) => match store::delete_folder(&self.db, USER, &id) {
                Ok(()) => {
                    self.collapsed.remove(&id);
                    self.changed(cx);
                }
                Err(e) => self.fail("plugin.feeds.toast.saveFailed", e),
            },
            ConfirmFor::RemoveDownload(id) => self.remove_download(cx, &id),
        }
    }

    fn prompt_event(&mut self, cx: &mut Cx<Self>, ev: DialogEvent) {
        match ev {
            DialogEvent::Submit => {
                let Some(Dialog::Prompt(p, what)) = self.dialogs.pop() else { return };
                self.fx.reset();
                cx.mark(self.id);
                self.prompt_done(cx, p.value().trim().to_string(), what);
            }
            DialogEvent::Cancel => self.pop_dialog(cx),
            DialogEvent::Changed | DialogEvent::None => cx.mark(self.id),
        }
    }

    fn prompt_done(&mut self, cx: &mut Cx<Self>, v: String, what: PromptFor) {
        if v.is_empty() {
            return;
        }
        match what {
            PromptFor::RenameFolder(id) => match store::rename_folder(&self.db, USER, &id, &v) {
                Ok(()) => self.changed(cx),
                Err(e) => self.fail("plugin.feeds.toast.saveFailed", e),
            },
            PromptFor::NewFolder(which) => match store::folder_named(&self.db, USER, &v) {
                Ok(Some(f)) => {
                    self.load_overview();
                    self.set_select(cx, which, f.id);
                    self.relayout(cx);
                }
                Ok(None) => {}
                Err(e) => self.fail("plugin.feeds.toast.saveFailed", e),
            },
        }
    }

    pub fn key_dialog(&mut self, cx: &mut Cx<Self>, k: Key) {
        match self.dialogs.last_mut() {
            Some(Dialog::Prompt(p, _)) => {
                let ev = p.key(k);
                return self.prompt_event(cx, ev);
            }
            Some(Dialog::Confirm(..)) => {
                match k.code {
                    code::ESC => self.pop_dialog(cx),
                    code::ENTER => self.confirmed(cx),
                    _ => {}
                }
                return;
            }
            None => return,
            _ => {}
        }
        if k.code == code::ESC {
            return self.pop_dialog(cx);
        }
        if k.code == code::TAB {
            // The feed dialog's two fields take turns.
            if let (Some(Dialog::Feed(_)), Focus::Dlg(i)) = (self.dialogs.last(), self.focus) {
                return self.set_focus(cx, Focus::Dlg(1 - i.min(1)));
            }
            return;
        }
        let is_add = matches!(self.dialogs.last(), Some(Dialog::Add(_)));
        let Some(f) = self.focused_field() else { return };
        match f.key(k) {
            FieldEvent::Submit => {
                if is_add {
                    self.submit_add(cx, None);
                } else {
                    self.save_feed_fields(cx);
                    self.set_focus(cx, Focus::None);
                }
            }
            FieldEvent::Changed | FieldEvent::Moved => cx.mark(self.id),
            FieldEvent::Ignored => {}
        }
    }

    /// The top dialog's body scrolls.
    pub fn scroll_dialog(&mut self, cx: &mut Cx<Self>, dy: f32) {
        let moved = match self.dialogs.last_mut() {
            Some(Dialog::Add(a)) => a.body.scroll.by(dy),
            Some(Dialog::Feed(f)) => f.body.scroll.by(dy),
            Some(Dialog::Settings(s)) => s.body.scroll.by(dy),
            _ => false,
        };
        if moved {
            self.popup = None;
            self.fx.reset();
            cx.mark(self.id);
        }
    }

    pub fn dialog_scrolling(&self) -> bool {
        self.dialogs.iter().any(|d| match d {
            Dialog::Add(a) => a.body.scroll.running(),
            Dialog::Feed(f) => f.body.scroll.running(),
            Dialog::Settings(s) => s.body.scroll.running(),
            _ => false,
        })
    }
}
