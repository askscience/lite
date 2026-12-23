//! lite-contacts: the address book.
//!
//! Ported from LiteAura's Contacts plugin: the same logic (the crate
//! lite-contacts-core, detached from the plugin), the same SQLite tables and the
//! same translations (`i18n/`, read with `lite_ui::i18n`). As in LiteAura the
//! window bar holds the search, New contact and the address book's tools
//! (select, import, export, birthdays, duplicates, settings); below it a list
//! pane (filters for everyone, favourites and each group; alphabetical sections
//! with an A to Z rail) and a detail pane (the contact, or its editor). Wide,
//! the panes sit side by side; at 700 px and under they are a stack: the list
//! is the floor and the detail slides over it with a Back button.
//!
//! Files: importing, exporting and choosing a photo use lite-ui's file chooser
//! (`lite_ui::filechooser`), drawn inside the window; Import and Export start
//! in `~/Documents`, the photo in `~/Pictures`.
//!
//! CardDAV accounts sync in a worker thread (see `sync`); the window stays live.
//!
//! Keyboard: Ctrl+N new contact, Ctrl+F search, Ctrl+S save the editor, Up and
//! Down open the previous or next contact, Delete deletes it, Escape closes
//! what is open (menus and dialogs first, then the editor and the detail).

mod announce;
mod detail;
mod dialogs;
mod editor;
mod icons;
mod list;
mod mcp;
mod model;
mod photos;
mod sync;
mod widget;

use std::collections::HashSet;
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_contacts_core::carddav::{self, Account};
use lite_contacts_core::model::Contact;
use lite_contacts_core::{crypto, ops, store, vcard, MIGRATIONS};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT, BTN_RIGHT};
use lite_ui::button::ButtonKind;
use lite_ui::canvas::fill_rect;
use lite_ui::clipboard::Clipboard;
use lite_ui::compact::{self, Action, Align, Toolbar};
use lite_ui::datepicker::DatePicker;
use lite_ui::dialog::{Confirm, Form, FormPart, Prompt};
use lite_ui::feedback::Toast;
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Filter as FileFilter, Options};
use lite_ui::geom::inflate;
use lite_ui::keys::code;
use lite_ui::menu::Menu;
use lite_ui::panes::{self, Frame, PaneStack};
use lite_ui::pinned::{TagGroup, Pinned, TagEvent, Took};
use lite_ui::scroll::Scroll;
use lite_ui::{chrome, i18n, inside, theme, Canvas, Key, Text, Weight, R};
use serde_json::{json, Value};

use model::{Filter, Row};

pub const APP: &str = "lite-contacts";
/// The tags menu's own action: rename (or empty) a group.
const RENAME_GROUP: u32 = 10;
/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";

const HEADER: f32 = 46.0;
/// The detail pane's bar.
const DBAR: f32 = 46.0;
/// Accounts not synced for this long sync when the window opens.
const SYNC_STALE: chrono::Duration = chrono::Duration::minutes(15);

/// A pane of the window, floor first.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Pane {
    List,
    Detail,
}

/// A command of one of the bars.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    New,
    Select,
    Import,
    ExportAll,
    Birthdays,
    Dupes,
    Settings,
    Favorite,
    Edit,
    ExportOne,
    Delete,
    Cancel,
    Save,
    SelAll,
    SelFavorite,
    SelGroup,
    SelExport,
    SelMerge,
    SelDelete,
}

/// The toolbars.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Bar {
    Head,
    Detail,
    Sel,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Search,
    SearchClear,
    Act(Act),
    More(Bar),
    MoreRow(Bar, u8),
    Row(u32),
    Rail,
    SelDone,
    Back,
    /// The copy button of row `n` of the detail.
    Copy(u16),
    /// The value of row `n` of the detail (a website opens).
    Value(u16),
    HeroGroup(u16),
    Ed(editor::EHit),
    /// A part of a dialog: its meaning depends on the dialog.
    Dlg(dialogs::DHit),
    Form(FormPart),
    Popup(u16),
    /// A card or veil that takes the clicks hitting nothing in it.
    Modal,
}

/// Where the keyboard goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    None,
    Search,
    Ed(editor::EF),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    View,
    Edit,
    New,
}

/// What a confirmation does.
pub enum ConfirmFor {
    Delete(String),
    DeleteMany,
    Merge(Vec<String>),
    RemoveAccount(String),
}

/// What a prompt's answer is for.
pub enum PromptFor {
    RenameGroup(String),
    BulkGroup,
    CustomLabel(editor::LabelTarget),
}

/// What the open file chooser is for.
pub enum ChooseFor {
    Import,
    Export(Vec<String>),
    Photo,
}

pub enum Dialog {
    Confirm(Confirm, ConfirmFor),
    Prompt(Prompt, PromptFor),
    /// Adding a CardDAV account.
    Account(Form),
    Dupes(dialogs::Dupes),
    Birthdays(dialogs::Birthdays),
    Settings(dialogs::Settings),
    Crop(dialogs::Crop),
}

/// A drop-down open over the window.
pub enum Popup {
    /// The label of an editor item: the standard labels, the custom one in use,
    /// then "Custom label".
    Label { target: editor::LabelTarget, menu: Menu, values: Vec<String> },
    /// The account a contact is saved in ("" for this device).
    Account { menu: Menu, ids: Vec<String> },
    /// The groups: a press puts the contact in one or takes it out.
    Groups { menu: Menu, keys: Vec<String>, on: Vec<bool> },
    Date(DatePicker),
}

/// Window geometry, computed in `layout`.
#[derive(Default)]
pub struct Lay {
    /// The window title (empty in a compact window).
    pub title: String,
    pub search: R,
    pub list: R,
    pub detail: R,
    /// The strip above the list (tags or the selection bar); zero height when none.
    pub strip: R,
    /// The scrolled list.
    pub body: R,
    /// The A to Z rail, when shown.
    pub rail: Option<R>,
    pub dbar: R,
    pub dbody: R,
    pub stacked: bool,
}

pub struct Contacts {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    pub db: Db,
    pub db_path: PathBuf,
    pub settings: store::Settings,
    pub vcard4: bool,
    pub rows: Vec<Row>,
    pub accounts: Vec<Account>,
    pub loaded: bool,
    pub search: TextField,
    pub filter: Filter,
    /// The rows shown (indices into `rows`), and the list built from them.
    pub shown: Vec<usize>,
    pub list: list::ListLay,
    /// Favourites and the groups, behind the button beside the search.
    pub tags: Pinned,
    pub list_scroll: Scroll,
    pub selecting: bool,
    pub selection: HashSet<String>,
    pub selected: Option<String>,
    pub detail: Option<Contact>,
    pub dlay: detail::DetailLay,
    pub mode: Mode,
    pub editor: Option<editor::Editor>,
    pub detail_scroll: Scroll,
    pub panes: PaneStack<Pane>,
    pub head_bar: Toolbar<Act>,
    pub detail_bar: Toolbar<Act>,
    pub sel_bar: Toolbar<Act>,
    pub lay: Lay,
    pub hits: Vec<(R, Hit)>,
    pub modal_from: usize,
    pub fx: Fades<Hit>,
    pub fx_running: bool,
    pub pointer: (f32, f32),
    /// What a held button drags.
    pub drag: Drag,
    pub focus: Focus,
    pub dialogs: Vec<Dialog>,
    /// The file chooser, while it is open (over everything but the toast).
    pub chooser: Option<(FileChooser, ChooseFor)>,
    pub popup: Option<Popup>,
    pub toast: Toast,
    /// A toast was shown since the last tick: it gets placed there.
    pub toast_new: bool,
    pub photos: photos::Photos,
    pub worker: Option<sync::Worker>,
    /// Accounts left to sync after the running one (the stale ones at start).
    pub sync_queue: Vec<String>,
    pub clip: Option<Clipboard>,
    /// A contact to open once the window has its size (`open <id>`).
    pub open_later: Option<String>,
    /// A vCard file to import once the window has its size.
    pub import_later: Option<PathBuf>,
    pub empty: lite_ui::feedback::Empty,
}

/// What the pointer drags while a button is held.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Drag {
    None,
    Rail,
    /// The photo in the crop dialog: where the press was and the pan then.
    Crop { x: f32, y: f32, pan: (f32, f32) },
    Zoom,
}

pub fn t(key: &'static str) -> &'static str {
    i18n::t(key)
}

/// Tells the desktop widgets the address book changed (nothing is sent when no
/// widget is placed).
pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

pub fn baseline(r: R, size: f32) -> f32 {
    (r.1 + r.3 / 2.0 + size * 0.36).round()
}

/// The vCard type of the file chooser.
fn vcard_filter() -> FileFilter {
    FileFilter::new("vCard", &["vcf", "vcard"])
}

/// A file's change time in the file chooser, in local time.
fn file_date(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// `~/<name>` (or the home folder when it does not exist): where the file chooser starts.
pub fn home_folder(name: &str) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
    let dir = home.join(name);
    if dir.is_dir() {
        dir
    } else {
        home
    }
}

/// A path as shown in a message: the home folder as `~`.
fn tilde(p: &std::path::Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    match p.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => p.display().to_string(),
    }
}

fn prefs_path() -> PathBuf {
    lite_core::paths::data_dir("contacts").join("settings.json")
}

/// The vCard version for exports (LiteAura keeps it in the browser).
fn load_vcard4() -> bool {
    std::fs::read_to_string(prefs_path()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).is_some_and(|v| v["vcard_version"] == "4.0")
}

fn save_vcard4(on: bool) {
    let body = json!({ "vcard_version": if on { "4.0" } else { "3.0" } }).to_string();
    let _ = lite_core::paths::write_atomic(&prefs_path(), body.as_bytes());
}

impl Contacts {
    // ---------- Data ----------

    pub fn fail(&mut self, key: &'static str, e: impl std::fmt::Display) {
        eprintln!("{APP}: {}: {e}", t(key));
        // The core's messages are English; the toast says what failed, as LiteAura's fallback does.
        self.toast.show(t(key).to_string(), true);
        self.toast_new = true;
    }

    pub fn info(&mut self, msg: String) {
        self.toast.show(msg, false);
        self.toast_new = true;
    }

    /// An error message the core or the system gave, as is.
    pub fn error(&mut self, msg: String) {
        self.toast.show(msg, true);
        self.toast_new = true;
    }

    /// Reads the list and the settings again.
    pub fn reload(&mut self) {
        match store::settings(&self.db, USER) {
            Ok(s) => self.settings = s,
            Err(e) => eprintln!("{APP}: settings: {e}"),
        }
        match store::list(&self.db, USER) {
            Ok(list) => {
                self.rows = model::rows(list, &self.settings.sort_order);
                self.loaded = true;
            }
            Err(e) => self.fail("plugin.contacts.toast.loadFailed", e),
        }
        self.accounts = carddav::accounts(&self.db, USER).unwrap_or_default();
        let ids: HashSet<&str> = self.rows.iter().map(|r| r.id.as_str()).collect();
        self.selection.retain(|id| ids.contains(id.as_str()));
        if let Filter::Group(g) = &self.filter {
            let gf = lite_contacts_core::text::fold(g);
            if !self.rows.iter().any(|r| r.groups.iter().any(|x| lite_contacts_core::text::fold(x) == gf)) {
                self.filter = Filter::All;
            }
        }
        if self.mode == Mode::View {
            match self.selected.clone() {
                Some(id) if ids.contains(id.as_str()) => self.detail = store::get(&self.db, USER, &id).ok().flatten(),
                Some(_) => {
                    self.selected = None;
                    self.detail = None;
                }
                None => {}
            }
        }
    }

    /// After a change saved here: read again, lay out, tell the widgets.
    pub fn changed(&mut self, cx: &mut Cx<Self>) {
        self.reload();
        notify_widgets();
        self.relayout(cx);
    }

    pub fn row_index(&self, id: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.id == id)
    }

    /// Opens contact `id` in the detail pane.
    pub fn open_contact(&mut self, cx: &mut Cx<Self>, id: &str) {
        match store::get(&self.db, USER, id) {
            Ok(Some(c)) => {
                self.selected = Some(c.id.clone());
                self.detail = Some(c);
            }
            Ok(None) => return,
            Err(e) => return self.fail("plugin.contacts.toast.loadFailed", e),
        }
        self.mode = Mode::View;
        self.editor = None;
        if matches!(self.focus, Focus::Ed(_)) {
            self.focus = Focus::None;
        }
        self.popup = None;
        self.detail_scroll.reset();
        self.panes.show(Pane::Detail);
        self.relayout(cx);
        self.reveal_selected();
    }

    /// Closes the contact (deleted, or Back from an unsaved new one).
    pub fn clear_detail(&mut self) {
        self.selected = None;
        self.detail = None;
        self.mode = Mode::View;
        self.editor = None;
        if matches!(self.focus, Focus::Ed(_)) {
            self.focus = Focus::None;
        }
    }

    // ---------- Layout ----------

    pub fn layout(&mut self) {
        let (w, h) = (self.w, self.h);
        if w < 1.0 {
            return;
        }
        let compact = compact::is_compact(w);
        let mut l = Lay { stacked: self.panes.is_stacked(), ..Lay::default() };
        // Header: the window controls (lite-ui's chrome), title (wide), search,
        // the bar's tools.
        let cy = HEADER / 2.0;
        let mut x = chrome::INSET;
        if !compact {
            l.title = t("plugin.contacts.appName").to_string();
            x = chrome::INSET + self.text.width(&l.title, 15.0, Weight::Medium) + 16.0;
        }
        let min_search = if compact { 110.0 } else { 160.0 };
        let right = w - 8.0;
        let acts = self.head_actions();
        // The search, the tags button, the tools.
        let tag_w = lite_ui::pinned::BUTTON + 2.0;
        let bar_r = (x + min_search + tag_w + 8.0, cy - 16.0, (right - x - min_search - tag_w - 8.0).max(0.0), 32.0);
        self.head_bar.layout(&self.text, &acts, bar_r, compact);
        let bar_left = self.head_bar.area().map(|a| a.0).unwrap_or(right);
        let sw = (bar_left - tag_w - 6.0 - x).clamp(0.0, 420.0);
        self.tags.button = (bar_left - tag_w - 2.0, cy - 17.0, lite_ui::pinned::BUTTON, 34.0);
        l.search = (bar_left - tag_w - 6.0 - sw, cy - field::SEARCH_H / 2.0, sw, field::SEARCH_H);
        // Panes.
        let body = (0.0, HEADER, w, h - HEADER);
        if l.stacked {
            l.list = body;
            l.detail = body;
        } else {
            let lw = (w * 0.36).clamp(260.0, 340.0).round();
            l.list = (0.0, HEADER, lw, body.3);
            l.detail = (lw + 1.0, HEADER, w - lw - 1.0, body.3);
        }
        self.lay = l;
        self.layout_list();
        self.layout_detail();
    }

    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        self.fx.reset();
        cx.mark(self.id);
    }

    /// The header's actions, in bar order (the last ones fold first).
    pub fn head_actions(&self) -> Vec<Action<'static, Act>> {
        vec![
            Action::button(Act::New, t("plugin.contacts.newContact"), ButtonKind::Primary).with_icon(icons::plus).keep(),
            Action::icon(Act::Select, icons::select_all, t("plugin.contacts.select.title")).active(self.selecting),
            Action::icon(Act::Import, icons::upload, t("plugin.contacts.action.import")),
            Action::icon(Act::ExportAll, icons::download, t("plugin.contacts.action.exportAll")),
            Action::icon(Act::Birthdays, icons::calendar, t("plugin.contacts.birthdays.title")),
            Action::icon(Act::Dupes, icons::layers, t("plugin.contacts.dupes.title")),
            Action::icon(Act::Settings, icons::gear, t("plugin.contacts.settings.title")),
        ]
    }

    /// The detail bar's actions: the contact's, or the editor's.
    pub fn detail_actions(&self) -> Vec<Action<'static, Act>> {
        match (self.mode, &self.detail) {
            (Mode::Edit | Mode::New, _) => vec![
                Action::icon(Act::Cancel, icons::close, t("plugin.contacts.action.cancel")),
                Action::button(Act::Save, t("plugin.contacts.action.save"), ButtonKind::Primary).with_icon(icons::check).keep(),
            ],
            (Mode::View, Some(c)) => vec![
                Action::icon(Act::Favorite, icons::star, t(if c.favorite { "plugin.contacts.action.unfavorite" } else { "plugin.contacts.action.favorite" })).active(c.favorite),
                Action::icon(Act::Edit, icons::pencil, t("plugin.contacts.action.edit")),
                Action::icon(Act::ExportOne, icons::download, t("plugin.contacts.action.exportOne")),
                Action::icon(Act::Delete, icons::trash, t("plugin.contacts.action.delete")).kind(ButtonKind::Danger),
            ],
            _ => Vec::new(),
        }
    }

    /// The selection bar's actions (some need one or two contacts chosen).
    pub fn sel_actions(&self) -> Vec<Action<'static, Act>> {
        let n = self.selection.len();
        vec![
            Action::icon(Act::SelAll, icons::select_all, t("plugin.contacts.select.all")),
            Action::icon(Act::SelFavorite, icons::star, t("plugin.contacts.action.favorite")).disabled(n < 1),
            Action::icon(Act::SelGroup, icons::layers, t("plugin.contacts.action.addToGroup")).disabled(n < 1),
            Action::icon(Act::SelExport, icons::download, t("plugin.contacts.action.exportSelected")).disabled(n < 1),
            Action::icon(Act::SelMerge, icons::link, t("plugin.contacts.action.merge")).disabled(n < 2),
            Action::icon(Act::SelDelete, icons::trash, t("plugin.contacts.action.deleteSelected")).kind(ButtonKind::Danger).disabled(n < 1),
        ]
    }

    pub fn actions_of(&self, bar: Bar) -> Vec<Action<'static, Act>> {
        match bar {
            Bar::Head => self.head_actions(),
            Bar::Detail => self.detail_actions(),
            Bar::Sel => self.sel_actions(),
        }
    }

    pub fn toolbar(&mut self, bar: Bar) -> &mut Toolbar<Act> {
        match bar {
            Bar::Head => &mut self.head_bar,
            Bar::Detail => &mut self.detail_bar,
            Bar::Sel => &mut self.sel_bar,
        }
    }

    /// Whether pane `p` takes input now: while stacked, only the top one.
    pub fn pane_live(&self, p: Pane) -> bool {
        !self.panes.is_stacked() || self.panes.top() == p
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        let from = if self.popup.is_some() || !self.dialogs.is_empty() || self.any_menu() { self.modal_from.min(self.hits.len()) } else { 0 };
        self.hits[from..].iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn any_menu(&self) -> bool {
        self.head_bar.menu_open() || self.detail_bar.menu_open() || self.sel_bar.menu_open()
    }

    fn rect_of(&self, h: Hit) -> Option<R> {
        self.hits.iter().find(|(_, x)| *x == h).map(|(r, _)| *r)
    }

    fn mark_hit(&self, cx: &mut Cx<Self>, h: Hit) {
        if let Some(r) = self.rect_of(h) {
            let r = match h {
                // A list row repaints whole with its neighbours' edges.
                Hit::Row(_) => (r.0, r.1 - 1.0, r.2, r.3 + 2.0),
                _ => inflate(r, 4.0),
            };
            cx.mark_area(self.id, r);
        }
    }

    // ---------- Painting ----------

    fn paint_all(&mut self, cv: &mut Canvas) {
        if self.w < 1.0 {
            return;
        }
        let th = theme::current();
        let bg = th.color("palette.panel");
        lite_ui::glass::fill_window(cv, bg);
        let mut hits = std::mem::take(&mut self.hits);
        hits.clear();
        self.paint_header(cv, &mut hits);
        if self.lay.stacked {
            let area = self.lay.list;
            match self.panes.frame(self.w) {
                Frame::Still(p) => self.paint_pane(cv, &mut hits, p),
                Frame::Slide { under, over, dx } => {
                    self.paint_pane(cv, &mut hits, under);
                    panes::edge(cv, area, dx);
                    cv.shifted(dx, 0.0, |cv| {
                        fill_rect(cv, area.0, area.1, area.2, area.3, bg);
                        self.paint_pane(cv, &mut hits, over);
                    });
                }
            }
        } else {
            self.paint_pane(cv, &mut hits, Pane::List);
            self.paint_pane(cv, &mut hits, Pane::Detail);
            let d = self.lay.detail;
            fill_rect(cv, d.0 - 1.0, d.1, 1.0, d.3, th.color("control.separator"));
        }
        self.modal_from = hits.len();
        self.paint_menus(cv, &mut hits);
        self.paint_popup(cv, &mut hits);
        self.tags.paint_menu(cv, &mut self.text);
        self.paint_dialogs(cv, &mut hits);
        if let Some((fc, _)) = &mut self.chooser {
            fc.paint(cv, &mut self.text);
        }
        self.toast.paint(cv, &mut self.text);
        self.hits = hits;
    }

    fn paint_pane(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, p: Pane) {
        match p {
            Pane::List => {
                self.list_hits(hits);
                self.paint_list(cv);
            }
            Pane::Detail => {
                self.detail_hits(hits);
                self.paint_detail(cv);
            }
        }
    }

    fn paint_header(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let th = theme::current();
        let w = self.w;
        let cy = HEADER / 2.0;
        if cv.visible(0.0, 0.0, w, HEADER) {
            fill_rect(cv, 0.0, HEADER - 1.0, w, 1.0, th.color("control.separator"));
            if !self.lay.title.is_empty() {
                self.text.draw(cv, &self.lay.title, chrome::INSET, cy + 5.0, 15.0, Weight::Medium, th.color("palette.text"));
            }
        }
        let s = self.lay.search;
        if s.2 > 40.0 {
            hits.push((s, Hit::Search));
            let parts = field::search_bar(cv, &mut self.text, s, &self.search, t("plugin.contacts.search.placeholder"), self.fx.get(Hit::Search), self.fx.get(Hit::SearchClear));
            if let Some(c) = parts.clear {
                hits.push((c, Hit::SearchClear));
            }
        }
        self.tags.paint_button(cv);
        let acts = self.head_actions();
        for (r, a) in self.head_bar.hits() {
            hits.push((r, a.map(Hit::Act).unwrap_or(Hit::More(Bar::Head))));
        }
        let fx = &self.fx;
        self.head_bar.paint(cv, &mut self.text, &acts, |a| fx.get(Hit::Act(a)), fx.get(Hit::More(Bar::Head)));
    }

    /// The open More menu of a bar, over everything but the dialogs.
    fn paint_menus(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        for bar in [Bar::Head, Bar::Detail, Bar::Sel] {
            let acts = self.actions_of(bar);
            let tb = match bar {
                Bar::Head => &self.head_bar,
                Bar::Detail => &self.detail_bar,
                Bar::Sel => &self.sel_bar,
            };
            if !tb.menu_open() {
                continue;
            }
            for (r, i) in tb.menu_rows() {
                hits.push((r, Hit::MoreRow(bar, i as u8)));
            }
            let fx = &self.fx;
            tb.paint_menu(cv, &mut self.text, &acts, |i| fx.get(Hit::MoreRow(bar, i as u8)));
        }
    }

    fn paint_popup(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let Some(p) = &self.popup else { return };
        let th = theme::current();
        let accent = th.color("palette.accent");
        let fx = &self.fx;
        match p {
            Popup::Label { menu, .. } | Popup::Account { menu, .. } | Popup::Groups { menu, .. } => {
                hits.push((menu.rect, Hit::Modal));
                for i in 0..menu.items.len() {
                    if let Some(r) = menu.row_rect(i) {
                        hits.push((r, Hit::Popup(i as u16)));
                    }
                }
                let hover = |i: usize| fx.get(Hit::Popup(i as u16));
                if let Popup::Groups { on, .. } = p {
                    let fg = th.color("palette.text");
                    menu.paint_actions(cv, &mut self.text, hover, |i| if on[i] { accent } else { fg }, |cv, _, i, x, y, c| {
                        if on[i] {
                            icons::check(cv, x, y, 16.0, c);
                        }
                    });
                } else {
                    menu.paint(cv, &mut self.text, hover);
                }
            }
            Popup::Date(dp) => {
                hits.push((dp.rect, Hit::Modal));
                for (r, part) in dp.parts() {
                    hits.push((r, Hit::Ed(editor::EHit::Pick(part))));
                }
                let names: Vec<&str> = t("plugin.contacts.date.weekdays").split(',').collect();
                let fg = th.color("palette.text");
                dp.paint(cv, &mut self.text, &names, |part| fx.get(Hit::Ed(editor::EHit::Pick(part))), |cv, x, y, next| {
                    // A chevron: right for the next month, left for the previous.
                    let d = 4.0;
                    let dir = if next { 1.0 } else { -1.0 };
                    let mut pb = lite_ui::tiny_skia::PathBuilder::new();
                    pb.move_to(x - dir * d * 0.6, y - d * 1.4);
                    pb.line_to(x + dir * d * 0.8, y);
                    pb.line_to(x - dir * d * 0.6, y + d * 1.4);
                    if let Some(path) = pb.finish() {
                        let st = lite_ui::tiny_skia::Stroke { width: 1.6, line_cap: lite_ui::tiny_skia::LineCap::Round, ..Default::default() };
                        cv.stroke_path(&path, &lite_ui::canvas::paint(fg), &st, lite_ui::tiny_skia::Transform::identity(), None);
                    }
                });
            }
        }
    }

    // ---------- Actions ----------

    pub fn set_focus(&mut self, cx: &mut Cx<Self>, f: Focus) {
        if self.focus == f {
            return;
        }
        let old = self.focus;
        self.search.focused = false;
        if let Some(e) = &mut self.editor {
            e.blur();
        }
        match f {
            Focus::Search => self.search.focused = true,
            Focus::Ed(ef) => {
                if let Some(e) = &mut self.editor {
                    e.focus(ef);
                }
            }
            Focus::None => {}
        }
        self.focus = f;
        self.mark_focus(cx, old);
        self.mark_focus(cx, f);
    }

    fn mark_focus(&self, cx: &mut Cx<Self>, f: Focus) {
        match f {
            Focus::Search => cx.mark_area(self.id, inflate(self.lay.search, 2.0)),
            Focus::Ed(_) => cx.mark_area(self.id, self.lay.dbody),
            Focus::None => {}
        }
    }

    /// Runs a bar command.
    fn act(&mut self, cx: &mut Cx<Self>, a: Act) {
        match a {
            Act::New => self.start_new(cx),
            Act::Select => {
                self.selecting = !self.selecting;
                if !self.selecting {
                    self.selection.clear();
                }
                self.relayout(cx);
            }
            Act::Import => {
                let opts = Options::open(false).title(t("plugin.contacts.action.import")).filter(vcard_filter()).start(home_folder("Documents"));
                self.choose(cx, opts, ChooseFor::Import);
            }
            Act::ExportAll => self.ask_export(cx, Vec::new()),
            Act::Birthdays => self.open_birthdays(cx),
            Act::Dupes => self.open_dupes(cx),
            Act::Settings => self.open_settings(cx),
            Act::Favorite => self.toggle_favorite(cx),
            Act::Edit => self.start_edit(cx),
            Act::ExportOne => {
                if let Some(id) = self.selected.clone() {
                    self.ask_export(cx, vec![id]);
                }
            }
            Act::Delete => {
                if let Some(c) = &self.detail {
                    let name = detail::display_name(c);
                    let msg = i18n::tf("plugin.contacts.confirm.delete", &[("name", &name)]);
                    self.confirm(cx, msg, t("plugin.contacts.action.delete"), ConfirmFor::Delete(c.id.clone()));
                }
            }
            Act::Cancel => self.cancel_edit(cx),
            Act::Save => self.save_editor(cx),
            Act::SelAll => {
                let all = self.shown.iter().all(|&i| self.selection.contains(&self.rows[i].id));
                for &i in &self.shown {
                    let id = &self.rows[i].id;
                    if all {
                        self.selection.remove(id);
                    } else {
                        self.selection.insert(id.clone());
                    }
                }
                self.relayout(cx);
            }
            Act::SelFavorite => {
                let ids: Vec<String> = self.selection.iter().cloned().collect();
                for id in ids {
                    if let Err(e) = ops::update(&self.db, USER, &id, &json!({ "favorite": true })) {
                        self.fail("plugin.contacts.toast.saveFailed", e);
                        break;
                    }
                }
                self.changed(cx);
            }
            Act::SelGroup => {
                let value = match &self.filter {
                    Filter::Group(g) => g.clone(),
                    _ => String::new(),
                };
                self.prompt(cx, t("plugin.contacts.group.addPrompt").to_string(), &value, t("plugin.contacts.action.save"), PromptFor::BulkGroup);
            }
            Act::SelExport => {
                let ids: Vec<String> = self.selection.iter().cloned().collect();
                self.ask_export(cx, ids);
            }
            Act::SelMerge => {
                let ids = self.selection_in_order();
                if ids.len() < 2 {
                    return;
                }
                let names: Vec<String> = ids.iter().filter_map(|id| self.row_index(id)).map(|i| self.rows[i].name.clone()).collect();
                let msg = i18n::tf("plugin.contacts.confirm.merge", &[("names", &names.join(", "))]);
                self.confirm(cx, msg, t("plugin.contacts.action.merge"), ConfirmFor::Merge(ids));
            }
            Act::SelDelete => {
                let n = self.selection.len();
                let msg = i18n::tp("plugin.contacts.confirm.deleteMany", n as i64, &[]);
                self.confirm(cx, msg, t("plugin.contacts.action.delete"), ConfirmFor::DeleteMany);
            }
        }
    }

    /// The chosen contacts in list order (the first is the one a merge keeps).
    fn selection_in_order(&self) -> Vec<String> {
        self.rows.iter().filter(|r| self.selection.contains(&r.id)).map(|r| r.id.clone()).collect()
    }

    pub fn confirm(&mut self, cx: &mut Cx<Self>, msg: String, ok: &str, what: ConfirmFor) {
        let danger = !matches!(what, ConfirmFor::Merge(_));
        let mut c = Confirm::new(msg, ok, t("plugin.contacts.action.cancel"), danger);
        c.layout(&self.text, self.w, self.h);
        self.close_menus();
        self.dialogs.push(Dialog::Confirm(c, what));
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn prompt(&mut self, cx: &mut Cx<Self>, msg: String, value: &str, ok: &str, what: PromptFor) {
        let mut p = Prompt::new(msg, value, ok, t("plugin.contacts.action.cancel"));
        p.layout(&self.text, self.w, self.h);
        self.close_menus();
        self.dialogs.push(Dialog::Prompt(p, what));
        self.fx.reset();
        cx.mark(self.id);
    }

    /// Opens the file chooser over the window.
    pub fn choose(&mut self, cx: &mut Cx<Self>, opts: Options, what: ChooseFor) {
        let mut fc = FileChooser::open(opts.dates(file_date));
        fc.layout(&self.text, self.w, self.h);
        self.close_menus();
        self.chooser = Some((fc, what));
        self.fx.reset();
        cx.mark(self.id);
    }

    /// What the file chooser answered.
    pub fn chooser_event(&mut self, cx: &mut Cx<Self>, ev: ChooserEvent) {
        match ev {
            ChooserEvent::None => {}
            ChooserEvent::Repaint(Some(r)) => cx.mark_area(self.id, r),
            ChooserEvent::Repaint(None) => cx.mark(self.id),
            ChooserEvent::Cancel => {
                self.chooser = None;
                cx.mark(self.id);
            }
            ChooserEvent::Chosen(paths) => {
                let Some((_, what)) = self.chooser.take() else { return };
                cx.mark(self.id);
                let Some(p) = paths.into_iter().next() else { return };
                match what {
                    ChooseFor::Import => self.import_from(cx, &p),
                    ChooseFor::Export(ids) => self.export_to(&ids, &p),
                    ChooseFor::Photo => self.photo_from(cx, &p),
                }
            }
        }
    }

    fn close_menus(&mut self) -> bool {
        let a = self.head_bar.close_menu().is_some();
        let b = self.detail_bar.close_menu().is_some();
        let c = self.sel_bar.close_menu().is_some();
        let d = self.popup.take().is_some();
        a || b || c || d
    }

    fn ask_export(&mut self, cx: &mut Cx<Self>, ids: Vec<String>) {
        let name = match ids.as_slice() {
            [one] => self.row_index(one).map(|i| self.rows[i].name.clone()).unwrap_or_default(),
            _ => String::new(),
        };
        let base: String = if name.trim().is_empty() { "contacts".into() } else { name.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '-' } else { c }).collect() };
        let opts = Options::save(&format!("{base}.vcf")).title(t("plugin.contacts.action.exportOne")).filter(vcard_filter()).start(home_folder("Documents"));
        self.choose(cx, opts, ChooseFor::Export(ids));
    }

    fn export_to(&mut self, ids: &[String], p: &Path) {
        let version = vcard::Version::parse(if self.vcard4 { "4.0" } else { "3.0" });
        let res = ops::select(&self.db, USER, ids, None).and_then(|list| {
            if list.is_empty() {
                return Err(lite_compat::errors::AppError::NotFound("No contacts to export".into()));
            }
            ops::export(&self.db, USER, &list, version)
        });
        match res {
            Ok(text) => {
                match lite_core::paths::write_atomic(p, text.as_bytes()) {
                    Ok(()) => self.info(i18n::tf("plugin.contacts.file.exported", &[("path", &tilde(p))])),
                    Err(e) => self.fail("plugin.contacts.toast.exportFailed", e),
                }
            }
            Err(e) => self.fail("plugin.contacts.toast.exportFailed", e),
        }
    }

    fn import_from(&mut self, cx: &mut Cx<Self>, p: &Path) {
        let text = match std::fs::read(p) {
            Ok(b) if b.len() <= 64 * 1024 * 1024 => String::from_utf8_lossy(&b).into_owned(),
            Ok(_) => return self.fail("plugin.contacts.toast.importFailed", "too large"),
            Err(e) => return self.fail("plugin.contacts.toast.importFailed", e),
        };
        match ops::import(&self.db, USER, &text, None) {
            Ok(rep) => {
                if rep.created + rep.updated > 0 {
                    let (c, u) = (rep.created.to_string(), rep.updated.to_string());
                    self.info(i18n::tf("plugin.contacts.toast.imported", &[("created", &c), ("updated", &u)]));
                }
                self.changed(cx);
            }
            Err(e) => self.fail("plugin.contacts.toast.importFailed", e),
        }
    }

    fn toggle_favorite(&mut self, cx: &mut Cx<Self>) {
        let Some(c) = &self.detail else { return };
        match ops::update(&self.db, USER, &c.id, &json!({ "favorite": !c.favorite })) {
            Ok(c) => {
                self.detail = Some(c);
                self.changed(cx);
            }
            Err(e) => self.fail("plugin.contacts.toast.saveFailed", e),
        }
    }

    /// Deletes contacts; false when one could not be deleted.
    pub fn delete_ids(&mut self, cx: &mut Cx<Self>, ids: &[String]) -> bool {
        let mut ok = true;
        for id in ids {
            if let Err(e) = store::delete(&self.db, USER, id) {
                self.fail("plugin.contacts.toast.deleteFailed", e);
                ok = false;
                break;
            }
        }
        if self.selected.as_ref().is_some_and(|s| ids.contains(s)) {
            self.clear_detail();
            self.panes.close(Pane::Detail);
        }
        self.changed(cx);
        ok
    }

    pub fn merge(&mut self, cx: &mut Cx<Self>, ids: &[String]) -> bool {
        match ops::merge(&self.db, USER, ids) {
            Ok(c) => {
                self.info(t("plugin.contacts.toast.merged").to_string());
                self.selecting = false;
                self.selection.clear();
                self.changed(cx);
                self.open_contact(cx, &c.id);
                true
            }
            Err(e) => {
                self.fail("plugin.contacts.toast.mergeFailed", e);
                false
            }
        }
    }

    pub fn save_setting(&mut self, cx: &mut Cx<Self>, sort: Option<&str>, reminders: Option<bool>) {
        let mut s = self.settings.clone();
        if let Some(o) = sort {
            s.sort_order = o.to_string();
        }
        if let Some(r) = reminders {
            s.birthday_reminders = r;
        }
        match store::save_settings(&self.db, USER, &s) {
            Ok(()) => {
                self.settings = s;
                if sort.is_some() {
                    self.changed(cx);
                }
            }
            Err(e) => self.fail("plugin.contacts.toast.saveFailed", e),
        }
    }

    pub fn set_vcard4(&mut self, on: bool) {
        self.vcard4 = on;
        save_vcard4(on);
    }

    // ---------- CardDAV ----------

    /// Starts a job when none runs.
    pub fn start_job(&mut self, cx: &mut Cx<Self>, job: sync::Job) -> bool {
        if self.worker.is_some() {
            return false;
        }
        match sync::Worker::start(self.db_path.clone(), job) {
            Ok(w) => {
                self.worker = Some(w);
                cx.mark(self.id);
                true
            }
            Err(e) => {
                self.fail("plugin.contacts.toast.syncFailed", e);
                false
            }
        }
    }

    /// Syncs the accounts whose last sync is older than a quarter of an hour.
    fn sync_stale(&mut self, cx: &mut Cx<Self>) {
        let now = chrono::Utc::now().naive_utc();
        self.sync_queue = self
            .accounts
            .iter()
            .filter(|a| chrono::NaiveDateTime::parse_from_str(&a.last_sync, "%Y-%m-%d %H:%M:%S").map(|t| now - t > SYNC_STALE).unwrap_or(true))
            .map(|a| a.id.clone())
            .collect();
        self.next_sync(cx);
    }

    fn next_sync(&mut self, cx: &mut Cx<Self>) {
        if self.worker.is_none() {
            if let Some(id) = self.sync_queue.pop() {
                self.start_job(cx, sync::Job::Sync { account: id });
            }
        }
    }

    fn job_done(&mut self, cx: &mut Cx<Self>) {
        let Some(w) = self.worker.take() else { return };
        let out = w.finish();
        let quiet = !self.sync_queue.is_empty();
        match out.result {
            Ok((_, down, up)) => {
                if out.added {
                    self.info(t("plugin.contacts.accounts.connected").to_string());
                    self.dialogs.retain(|d| !matches!(d, Dialog::Account(_)));
                } else if !quiet {
                    let (d, u) = (down.to_string(), up.to_string());
                    self.info(i18n::tf("plugin.contacts.toast.synced", &[("down", &d), ("up", &u)]));
                }
            }
            Err(e) => {
                eprintln!("{APP}: carddav: {e}");
                if out.added {
                    if let Some(Dialog::Account(f)) = self.dialogs.iter_mut().find(|d| matches!(d, Dialog::Account(_))) {
                        f.busy = false;
                        f.error = format!("{}: {e}", t("plugin.contacts.accounts.connectFailed"));
                        f.layout(&self.text, self.w, self.h);
                    }
                } else {
                    self.error(t("plugin.contacts.toast.syncFailed").to_string());
                }
            }
        }
        self.changed(cx);
        if let Some(Dialog::Settings(s)) = self.dialogs.iter_mut().find(|d| matches!(d, Dialog::Settings(_))) {
            s.dirty = true;
        }
        self.layout_dialogs();
        self.next_sync(cx);
    }

    // ---------- Input ----------

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit, x: f32, y: f32) {
        match hit {
            Hit::Search => {
                self.set_focus(cx, Focus::Search);
                let parts = field::search_parts(self.lay.search, !self.search.is_empty());
                self.search.click(&self.text, parts.field, x, 13.5);
                cx.mark_area(self.id, inflate(self.lay.search, 2.0));
            }
            Hit::SearchClear => {
                self.search.set("");
                self.set_focus(cx, Focus::Search);
                self.search_changed(cx);
            }
            Hit::Act(a) => {
                self.close_menus();
                self.act(cx, a);
            }
            Hit::More(bar) => {
                let acts = self.actions_of(bar);
                let bounds = (self.w, self.h);
                let others: Vec<Bar> = [Bar::Head, Bar::Detail, Bar::Sel].into_iter().filter(|b| *b != bar).collect();
                for b in others {
                    self.toolbar(b).close_menu();
                }
                let text = std::mem::take(&mut self.text);
                self.toolbar(bar).toggle_menu(&text, &acts, bounds);
                self.text = text;
                self.fx.reset();
                cx.mark(self.id);
            }
            Hit::MoreRow(bar, i) => {
                let acts = self.actions_of(bar);
                let chosen = match bar {
                    Bar::Head => self.head_bar.menu_action(&acts, i as usize),
                    Bar::Detail => self.detail_bar.menu_action(&acts, i as usize),
                    Bar::Sel => self.sel_bar.menu_action(&acts, i as usize),
                };
                self.close_menus();
                cx.mark(self.id);
                if let Some(a) = chosen {
                    self.act(cx, a);
                }
            }
            Hit::Row(i) => self.press_row(cx, i as usize),
            Hit::Rail => {
                self.drag = Drag::Rail;
                self.rail_at(cx, y);
            }
            Hit::SelDone => {
                self.selecting = false;
                self.selection.clear();
                self.relayout(cx);
            }
            Hit::Back => self.pane_back(cx),
            Hit::Copy(n) => {
                if let Some(v) = self.dlay.value_of(n as usize) {
                    match &mut self.clip {
                        Some(c) => {
                            c.set(v);
                            self.info(t("plugin.contacts.toast.copied").to_string());
                        }
                        None => self.error(t("plugin.contacts.toast.copyFailed").to_string()),
                    }
                }
            }
            Hit::Value(n) => {
                if let Some(url) = self.dlay.link_of(n as usize) {
                    lite_core::open::later(url);
                }
            }
            Hit::HeroGroup(n) => {
                let shown = self.dlay.groups.len();
                let all = self.detail.as_ref().map(|c| c.groups.clone()).unwrap_or_default();
                if shown <= all.len() && n as usize + 1 == shown && self.dlay.groups[n as usize].0 != all[n as usize] {
                    // "+N": all of them, in the tags menu.
                    let r = self.hits.iter().find(|(_, h)| *h == hit).map(|(r, _)| *r);
                    let list = vec![TagGroup::new(t("plugin.contacts.field.groups"), all.iter().map(|g| model::group_tag(g)).collect())];
                    self.tags.open(&self.text, (self.w, self.h), r, list, "");
                    cx.mark(self.id);
                } else if let Some(g) = all.get(n as usize).cloned() {
                    self.set_filter(cx, Filter::Group(g));
                }
            }
            Hit::Ed(e) => self.press_editor(cx, e, x, y),
            Hit::Dlg(d) => self.press_dialog(cx, d, x, y),
            Hit::Form(p) => self.press_form(cx, p, x, y),
            Hit::Popup(i) => self.pick_popup(cx, i as usize),
            Hit::Modal => {}
        }
    }

    /// What the tags control says: opens its menu, sets or clears the filter.
    fn tags_did(&mut self, cx: &mut Cx<Self>, took: Took) -> bool {
        if let Some(r) = took.mark {
            cx.mark_area(self.id, r);
        }
        match took.event {
            Some(TagEvent::Open) => {
                self.set_focus(cx, Focus::None);
                let groups = self.tag_groups();
                self.tags.open(&self.text, (self.w, self.h), None, groups, "");
                cx.mark(self.id);
            }
            Some(TagEvent::Apply(t)) => self.set_filter(cx, if t.id == "favorites" { Filter::Favorites } else { Filter::Group(t.label) }),
            Some(TagEvent::Clear(_)) => self.set_filter(cx, Filter::All),
            Some(TagEvent::Changed) => self.relayout(cx),
            Some(TagEvent::Extra(_, tag)) => {
                // An empty name removes the group from everyone.
                let msg = i18n::tf("plugin.contacts.group.renamePrompt", &[("name", &tag.label)]);
                self.prompt(cx, msg, &tag.label, t("plugin.contacts.action.save"), PromptFor::RenameGroup(tag.label.clone()));
            }
            None => {}
        }
        took.used
    }

    fn set_filter(&mut self, cx: &mut Cx<Self>, f: Filter) {
        self.filter = f;
        self.list_scroll.reset();
        if self.panes.is_stacked() && self.panes.top() == Pane::Detail && self.mode == Mode::View {
            self.panes.back();
        }
        self.relayout(cx);
    }

    fn press_row(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(row) = self.rows.get(i) else { return };
        let id = row.id.clone();
        if self.selecting {
            if !self.selection.remove(&id) {
                self.selection.insert(id);
            }
            // The selection bar's counts and buttons follow.
            self.relayout(cx);
            return;
        }
        if self.mode != Mode::View && self.editor.is_some() {
            // Leaving the editor for another contact drops the changes, as LiteAura does.
            self.editor = None;
            self.mode = Mode::View;
        }
        self.open_contact(cx, &id);
    }

    /// The rail: jump to the section of the letter under `y`.
    fn rail_at(&mut self, cx: &mut Cx<Self>, y: f32) {
        let Some(r) = self.lay.rail else { return };
        let k = (((y - r.1) / r.3) * model::INDEX_LETTERS.len() as f32).floor().clamp(0.0, 26.0) as usize;
        if let Some(top) = self.list.jump(model::INDEX_LETTERS[k]) {
            let to = top - self.list_scroll.offset();
            if self.list_scroll.by(to) {
                cx.mark_area(self.id, self.lay.body);
            }
        }
    }

    fn pane_back(&mut self, cx: &mut Cx<Self>) {
        if self.mode == Mode::New {
            self.clear_detail();
        } else if self.mode == Mode::Edit {
            self.mode = Mode::View;
            self.editor = None;
        }
        if matches!(self.focus, Focus::Ed(_)) {
            self.focus = Focus::None;
        }
        self.popup = None;
        self.panes.back();
        self.relayout(cx);
    }

    fn search_changed(&mut self, cx: &mut Cx<Self>) {
        self.list_scroll.reset();
        self.layout_list();
        cx.mark_area(self.id, self.lay.list);
        cx.mark_area(self.id, inflate(self.lay.search, 2.0));
    }

    fn reveal_selected(&mut self) {
        let Some(id) = &self.selected else { return };
        if let Some((top, bottom)) = self.list.row_span(&self.rows, id) {
            self.list_scroll.reveal(top, bottom);
        }
    }

    /// Up and Down: the previous or next contact of the list.
    fn step_contact(&mut self, cx: &mut Cx<Self>, delta: i32) {
        let order = self.list.order();
        if order.is_empty() {
            return;
        }
        let cur = self.selected.as_ref().and_then(|id| order.iter().position(|&i| self.rows[i].id == *id));
        let next = match cur {
            Some(k) => (k as i32 + delta).clamp(0, order.len() as i32 - 1) as usize,
            None => 0,
        };
        let id = self.rows[order[next]].id.clone();
        if Some(&id) != self.selected.as_ref() {
            self.open_contact(cx, &id);
        }
    }

    fn key_search(&mut self, cx: &mut Cx<Self>, k: Key) {
        match k.code {
            code::ESC => {
                if self.search.is_empty() {
                    self.set_focus(cx, Focus::None);
                } else {
                    self.search.set("");
                    self.search_changed(cx);
                }
            }
            code::DOWN => {
                self.set_focus(cx, Focus::None);
                self.step_contact(cx, 1);
            }
            _ => match self.search.key(k) {
                FieldEvent::Changed => self.search_changed(cx),
                FieldEvent::Submit => {
                    // Enter opens the first match.
                    if let Some(&i) = self.list.order().first() {
                        let id = self.rows[i].id.clone();
                        self.set_focus(cx, Focus::None);
                        self.open_contact(cx, &id);
                    }
                }
                FieldEvent::Moved => cx.mark_area(self.id, inflate(self.lay.search, 2.0)),
                FieldEvent::Ignored => {}
            },
        }
    }

    fn key_plain(&mut self, cx: &mut Cx<Self>, k: Key) {
        match k.code {
            code::ESC => {
                if self.selecting {
                    self.selecting = false;
                    self.selection.clear();
                    self.relayout(cx);
                } else if self.panes.is_stacked() && self.panes.top() == Pane::Detail {
                    self.pane_back(cx);
                } else if self.mode != Mode::View {
                    self.cancel_edit(cx);
                }
            }
            code::DOWN => self.step_contact(cx, 1),
            code::UP => self.step_contact(cx, -1),
            code::DELETE if self.mode == Mode::View && self.detail.is_some() => self.act(cx, Act::Delete),
            code::PAGE_DOWN | code::PAGE_UP => {
                let dy = if k.code == code::PAGE_DOWN { self.lay.body.3 * 0.8 } else { -self.lay.body.3 * 0.8 };
                if self.list_scroll.by(dy) {
                    cx.mark_area(self.id, self.lay.body);
                }
            }
            _ => {
                // Typing starts a search.
                if let Some(c) = k.text().filter(|c| !c.is_control() && !k.ctrl && !k.alt) {
                    self.set_focus(cx, Focus::Search);
                    self.search.insert(&c.to_string());
                    self.search_changed(cx);
                }
            }
        }
    }

    fn paste(&mut self, cx: &mut Cx<Self>, s: &str) {
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.paste(s);
            return self.chooser_event(cx, ev);
        }
        let line: String = s.replace(['\n', '\r'], " ");
        if let Some(Dialog::Prompt(p, _)) = self.dialogs.last_mut() {
            p.field.insert(&line);
            cx.mark(self.id);
            return;
        }
        if let Some(Dialog::Account(f)) = self.dialogs.last_mut() {
            if let Some(i) = f.focus() {
                f.fields[i].field.insert(&line);
                cx.mark(self.id);
            }
            return;
        }
        match self.focus {
            Focus::Search => {
                self.search.insert(&line);
                self.search_changed(cx);
            }
            Focus::Ed(ef) => {
                if let Some(e) = &mut self.editor {
                    e.paste(ef, s, &self.text);
                    self.layout_detail();
                    cx.mark_area(self.id, self.lay.dbody);
                }
            }
            Focus::None => {}
        }
    }
}

impl Contacts {
    /// The top bar's window menu: the header's actions (the
    /// selection's while selecting), then the shown contact's.
    fn menu_list(&self) -> Vec<(Act, chrome::MenuEntry)> {
        let mut v = chrome::from_actions(&if self.selecting { self.sel_actions() } else { self.head_actions() });
        v.extend(chrome::from_actions(&self.detail_actions()));
        use chrome::{Spot, Title};
        chrome::arrange(v, |a| match a {
            Act::New => Spot::new(Title::File).keys("Ctrl+N"),
            Act::Save => Spot::new(Title::File).keys("Ctrl+S").line(),
            Act::Import => Spot::new(Title::File).line(),
            Act::ExportAll | Act::ExportOne | Act::SelExport => Spot::new(Title::File),
            Act::Settings => Spot::new(Title::App),
            Act::Birthdays | Act::Dupes | Act::SelMerge => Spot::new(Title::Tools),
            Act::Delete | Act::SelDelete => Spot::new(Title::Edit).line(),
            _ => Spot::new(Title::Edit),
        })
    }
}

impl App for Contacts {
    fn window_menu(&self, _id: Id) -> Vec<chrome::MenuEntry> {
        chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        if let Some(a) = chrome::pick(self.menu_list(), action) {
            self.act(cx, a);
            cx.mark(self.id);
        }
    }

    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.hits);
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn configured(&mut self, cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        let first = self.w < 1.0;
        self.w = w as f32;
        self.h = h as f32;
        self.popup = None;
        self.close_menus();
        self.panes.resize(self.w);
        self.layout();
        self.tags.resize((self.w, self.h));
        self.layout_dialogs();
        if let Some((fc, _)) = &mut self.chooser {
            fc.layout(&self.text, self.w, self.h);
        }
        if let Some(p) = self.import_later.take() {
            self.import_from(cx, &p);
        }
        if let Some(id) = self.open_later.take() {
            self.open_contact(cx, &id);
        }
        if first {
            self.sync_stale(cx);
        }
    }

    /// `show` (a second start), `open <id>` (a widget, Calendar's birthdays),
    /// `new` and `refresh` (data changed elsewhere).
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if let Some(id) = msg.strip_prefix("open ") {
            if self.w > 0.0 {
                self.open_contact(cx, id.trim());
            } else {
                self.open_later = Some(id.trim().to_string());
            }
        } else if let Some(p) = msg.strip_prefix("import ") {
            self.import_from(cx, Path::new(p));
            cx.mark(self.id);
        } else if msg == "pins" {
            self.tags.reload();
            self.relayout(cx);
        } else if msg == "new" {
            self.start_new(cx);
        } else if msg == "refresh" {
            // The widgets or the MCP server changed the book. The list follows at
            // once; a contact being edited keeps the user's form (reload only
            // re-reads the detail pane in View mode).
            self.reload();
            self.relayout(cx);
        }
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        cx.destroy(id);
        cx.quit();
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.pointer(&self.text, ev, cx.modifiers());
            return self.chooser_event(cx, ev);
        }
        if let Pointer::Enter { x, y } | Pointer::Motion { x, y } = ev {
            self.pointer = (x, y);
        }
        let free = self.dialogs.is_empty() && self.popup.is_none() && !self.any_menu() && self.drag == Drag::None && !self.panes.running();
        if self.tags.is_open() || free {
            // The row belongs to the list: not there when the contact covers it.
            self.tags.view = if self.pane_live(Pane::List) { R::default() } else { (0.0, 0.0, self.w, HEADER) };
            let took = self.tags.pointer(&self.text, ev, Some(self.pointer), (self.w, self.h));
            if self.tags_did(cx, took) {
                return;
            }
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                match self.drag {
                    Drag::Rail => return self.rail_at(cx, y),
                    Drag::Crop { .. } | Drag::Zoom => return self.drag_crop(cx, x, y),
                    Drag::None => {}
                }
                let h = self.hit_at(x, y).filter(|h| *h != Hit::Modal);
                self.fx.hover(h);
            }
            Pointer::Leave => {
                self.fx.hover(None);
            }
            Pointer::Release { .. } => {
                self.drag = Drag::None;
            }
            Pointer::Press { button: BTN_LEFT | BTN_RIGHT, x, y } => {
                if self.panes.running() {
                    self.panes.settle();
                    self.layout();
                    cx.mark(id);
                    return;
                }
                // A press outside an open menu closes it and does nothing else.
                let in_popup = match &self.popup {
                    Some(Popup::Label { menu, .. } | Popup::Account { menu, .. } | Popup::Groups { menu, .. }) => Some(menu.contains(x, y)),
                    Some(Popup::Date(dp)) => Some(dp.contains(x, y)),
                    None => None,
                };
                let in_menu = [&self.head_bar, &self.detail_bar, &self.sel_bar].iter().any(|b| b.menu_contains(x, y));
                if in_popup == Some(false) || (self.any_menu() && !in_menu) {
                    self.close_menus();
                    self.fx.reset();
                    cx.mark(id);
                    return;
                }
                match self.hit_at(x, y) {
                    Some(h) => self.press(cx, h, x, y),
                    None if y < HEADER && self.dialogs.is_empty() => {
                        self.set_focus(cx, Focus::None);
                        cx.begin_move(id);
                    }
                    None if self.dialogs.is_empty() => self.set_focus(cx, Focus::None),
                    None => {}
                }
            }
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                if let Some(Popup::Label { menu, .. } | Popup::Account { menu, .. } | Popup::Groups { menu, .. }) = &mut self.popup {
                    if menu.contains(x, y) && menu.scroll(dy) {
                        let r = menu.rect;
                        cx.mark_area(id, inflate(r, 14.0));
                    }
                    return;
                }
                if self.popup.is_some() {
                    return;
                }
                if !self.dialogs.is_empty() {
                    return self.scroll_dialog(cx, dy);
                }
                if inside(self.lay.body, x, y) && self.pane_live(Pane::List) {
                    if self.list_scroll.by(dy) {
                        cx.mark_area(id, self.lay.body);
                    }
                } else if inside(self.lay.dbody, x, y) && self.pane_live(Pane::Detail) && self.detail_scroll.by(dy) {
                    cx.mark_area(id, self.lay.dbody);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if k.ctrl && k.letter == Some('v') {
            if let Some(s) = self.clip.as_mut().and_then(|c| c.request()) {
                self.paste(cx, &s);
            }
            return;
        }
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.key(k);
            return self.chooser_event(cx, ev);
        }
        if let Some(took) = self.tags.key(k) {
            self.tags_did(cx, took);
            return;
        }
        if !self.dialogs.is_empty() {
            return self.key_dialog(cx, k);
        }
        if self.popup.is_some() || self.any_menu() {
            if k.code == code::ESC {
                self.close_menus();
                self.fx.reset();
                cx.mark(self.id);
            }
            return;
        }
        if k.ctrl && !k.alt {
            match k.letter {
                Some('n') => return self.start_new(cx),
                Some('f') => return self.set_focus(cx, Focus::Search),
                Some('s') if self.editor.is_some() => return self.save_editor(cx),
                Some('r') => {
                    self.reload();
                    return self.relayout(cx);
                }
                _ => {}
            }
        }
        match self.focus {
            Focus::Search => self.key_search(cx, k),
            Focus::Ed(ef) => self.key_editor(cx, ef, k),
            Focus::None => self.key_plain(cx, k),
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if self.panes.tick() {
            if !self.panes.running() && self.panes.is_stacked() && self.panes.top() == Pane::List && self.mode == Mode::New {
                self.clear_detail();
                self.layout();
            }
            cx.mark_area(self.id, (0.0, HEADER, self.w, self.h - HEADER));
        }
        if let Some(r) = self.toast.rect {
            if self.toast.expire(Instant::now()) {
                cx.mark_area(self.id, inflate(r, 14.0));
            }
        }
        if self.toast_new {
            // A new message: clear the old one's place, show this one.
            self.toast_new = false;
            if let Some(old) = self.toast.rect {
                cx.mark_area(self.id, inflate(old, 14.0));
            }
            let r = self.toast.place(&self.text, self.w, self.h);
            cx.mark_area(self.id, inflate(r, 14.0));
        }
        if let Some(r) = self.tags.tick(&self.text, (self.w, self.h)) {
            cx.mark_area(self.id, r);
        }
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            self.mark_hit(cx, h);
        }
        if self.list_scroll.running() {
            cx.mark_area(self.id, self.lay.body);
        }
        if self.detail_scroll.running() {
            cx.mark_area(self.id, self.lay.dbody);
        }
        if self.dialog_scrolling() {
            cx.mark(self.id);
        }
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.tick();
            self.chooser_event(cx, ev);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.panes.running() || self.fx_running || self.tags.animating() || self.list_scroll.running() || self.detail_scroll.running() || self.dialog_scrolling() || self.chooser.as_ref().is_some_and(|(fc, _)| fc.animating())
    }

    fn wake_in(&self) -> Option<Duration> {
        let toast = self.toast.deadline().map(|t| t.saturating_duration_since(Instant::now()) + Duration::from_millis(5));
        toast.into_iter().chain(self.tags.wake_in()).min()
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = Vec::new();
        if let Some(c) = &self.clip {
            v.push(c.fd());
            v.extend(c.paste_fd());
        }
        if let Some(w) = &self.worker {
            v.push(w.fd());
        }
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        let clip_fds = self.clip.as_ref().map(|c| 1 + c.paste_fd().is_some() as usize).unwrap_or(0);
        if index >= clip_fds {
            return self.job_done(cx);
        }
        let Some(c) = self.clip.as_mut() else { return };
        if index == 0 {
            c.dispatch();
        } else if let Some(s) = c.paste_ready() {
            self.paste(cx, &s);
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.photos.clear();
        if let Some(e) = &mut self.editor {
            e.preview_dirty = true;
        }
        self.relayout(cx);
    }
}

fn open_db() -> (Db, PathBuf) {
    let dir = lite_core::paths::data_dir("contacts");
    crypto::set_key_file(dir.join("contacts.key"));
    let path = dir.join("contacts.db");
    let db = Db::open_file(&path).unwrap_or_else(|e| {
        eprintln!("{APP}: {}: {e}", path.display());
        std::process::exit(1);
    });
    if let Err(e) = db.migrate(MIGRATIONS) {
        eprintln!("{APP}: migrations: {e}");
    }
    (db, path)
}

fn main() {
    // `lite-contacts --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `lite-contacts [open <id> | new | show | --widgets]`: a running window
    // takes the command; otherwise this one starts and carries it out. Widgets
    // start the app as `lite-contacts "open <id>"`: one argument or two.
    let line = args.join(" ");
    let cmd = match line.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["--widgets"] => {
            let (db, _) = open_db();
            return widget::run(db);
        }
        // Run by lite-notifications every hour: today's birthdays.
        ["--check-birthdays"] => {
            let (db, _) = open_db();
            std::process::exit(announce::run(&db));
        }
        [] | ["show"] => "show".to_string(),
        ["new"] => "new".to_string(),
        ["open", id] => format!("open {id}"),
        // A vCard, from Files.
        _ if args.first().is_some_and(|a| a.starts_with("file://") || Path::new(a.as_str()).is_file()) => {
            format!("import {}", lite_core::open::arg_path(&args[0]).display())
        }
        _ => {
            eprintln!("usage: {APP} [<file.vcf> | open <contact id> | new | show | --widgets | --check-birthdays]");
            std::process::exit(2);
        }
    };
    if app::send(APP, &cmd) {
        return;
    }
    let (db, db_path) = open_db();
    app::run(APP, |cx: &mut Cx<Contacts>| {
        let title = t("plugin.contacts.appName").to_string();
        let id = cx.open_window(WindowSpec { app_id: APP, title, size: (900, 560), min_size: (320, 400) });
        cx.set_window_controls(id, Some(HEADER / 2.0));
        let mut search = TextField::new("");
        search.max_len = 200;
        let bar = |align| {
            let mut b = Toolbar::new(align);
            (b.gap, b.icon_w, b.icon_size) = (2.0, 32.0, 19.0);
            b
        };
        let mut tags = Pinned::new(APP, false);
        tags.extras = vec![("group:", RENAME_GROUP, t("lite.contacts.renameGroup"), "ui/pencil")];
        let mut me = Contacts {
            id,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            db,
            db_path,
            settings: store::Settings { birthday_reminders: true, sort_order: "family".into() },
            vcard4: load_vcard4(),
            rows: Vec::new(),
            accounts: Vec::new(),
            loaded: false,
            search,
            filter: Filter::All,
            shown: Vec::new(),
            list: list::ListLay::default(),
            tags,
            list_scroll: Scroll::default(),
            selecting: false,
            selection: HashSet::new(),
            selected: None,
            detail: None,
            dlay: detail::DetailLay::default(),
            mode: Mode::View,
            editor: None,
            detail_scroll: Scroll::default(),
            panes: PaneStack::new(&[Pane::List, Pane::Detail]),
            head_bar: bar(Align::End),
            detail_bar: bar(Align::End),
            sel_bar: bar(Align::End),
            lay: Lay::default(),
            hits: Vec::new(),
            modal_from: 0,
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
            drag: Drag::None,
            focus: Focus::None,
            dialogs: Vec::new(),
            chooser: None,
            popup: None,
            toast: Toast::default(),
            toast_new: false,
            photos: photos::Photos::default(),
            worker: None,
            sync_queue: Vec::new(),
            clip: Clipboard::connect(),
            open_later: None,
            import_later: cmd.strip_prefix("import ").map(PathBuf::from),
            empty: lite_ui::feedback::Empty::default(),
        };
        me.reload();
        if let Some(id) = cmd.strip_prefix("open ") {
            me.open_later = Some(id.to_string());
        } else if cmd == "new" {
            me.mode = Mode::New;
            me.editor = Some(editor::Editor::new_contact(&me));
            me.panes.show(Pane::Detail);
        }
        me
    });
}
