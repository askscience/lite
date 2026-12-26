//! lite-editor: a plain text and code editor.
//!
//! Ported from LiteAura's Editor plugin: the same core (lite-editor-core: the
//! home sandbox, text decoding with line endings and encodings, atomic saves,
//! the assistant's edits, recent files and the session in SQLite), the same
//! translations (`i18n/`) and the same window: a strip of open files (a dot
//! marks unsaved ones, + makes a new file), a toolbar (open, save, save as,
//! recent files, find, go to line, word wrap, text size, Markdown preview),
//! the find bar (match case, whole word, regular expression, replace), a
//! banner when a file changes outside the editor, the text with line numbers
//! and syntax colours (lite-ui's `code` view; the tokenizer in [`syntax`] is
//! LiteAura's, in Rust), and a status line (line and column, the language,
//! line endings, encoding and text size). A right click opens the edit menu.
//!
//! Open tabs, their cursors and the drafts of unsaved ones are kept in the
//! database, so they come back with the window; files the assistant opens
//! (`lite-editor --mcp`) arrive through the same database. The folders of open
//! files are watched with inotify: a clean tab reloads when its file changes,
//! a tab with unsaved changes shows the banner.
//!
//! Big files stay light: lite-ui keeps the text in chunks of lines and paints
//! only the rows in the damaged area; colours are worked out for those rows
//! only ([`highlight`]); find scans the chunks without copying the text.
//!
//! Keyboard (LiteAura's): Ctrl+S save, Ctrl+Shift+S save as, Ctrl+O open,
//! Ctrl+F find, Ctrl+H replace, Ctrl+G go to line, F3 and Shift+F3 next and
//! previous match, Ctrl+= and Ctrl+- text size (Ctrl+0 resets), Alt+Z word
//! wrap, Ctrl+Shift+M Markdown preview, Escape closes find; and, as a desktop
//! app, Ctrl+N new file, Ctrl+W close the tab, Ctrl+Tab and Ctrl+Shift+Tab
//! switch tabs. The text itself takes lite-ui's code keys (undo, redo,
//! indent, comment, word moves).

mod files;
mod find;
mod icons;
mod input;
mod mcp;
mod preview;
mod tab;
mod view;
mod watch;
mod widget;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_editor_core::fsx::{Encoding, Eol};
use lite_editor_core::{store, MIGRATIONS};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::clipboard::Clipboard;
use lite_ui::code::{Reveal, SpanStyle};
use lite_ui::compact::Toolbar;
use lite_ui::dialog::{Confirm, Prompt};
use lite_ui::feedback::{Empty, Toast};
use lite_ui::field::TextField;
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Options};
use lite_ui::geom::inflate;
use lite_ui::menu::ContextMenu;
use lite_ui::tabs::OpenPages;
use lite_ui::{i18n, Canvas, Key, Text, R};
use serde_json::{json, Value};

use lite_ui::code::highlight::{self, Matches};
use lite_ui::code::syntax;
use tab::{Disk, Tab};

pub const APP: &str = "lite-editor";
/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";

/// LiteAura's limits.
pub const MAX_TABS: usize = 30;
pub const FONT_MIN: f32 = 10.0;
pub const FONT_MAX: f32 = 28.0;
pub const FONT_DEFAULT: f32 = 14.0;
/// Drafts of unsaved tabs bigger than this are not kept in the session (the
/// window asks before closing instead): a netbook writes them in time.
pub const DRAFT_MAX: usize = 2 * 1024 * 1024;

const SYNC_DELAY: Duration = Duration::from_millis(900);
const WATCH_DELAY: Duration = Duration::from_millis(250);
const FLASH_TIME: Duration = Duration::from_millis(1600);

pub fn t(key: &'static str) -> &'static str {
    i18n::t(key)
}

/// The widgets show the recent files: tell them something changed.
pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    Open,
    Save,
    SaveAs,
    Recent,
    Find,
    GoTo,
    Wrap,
    Smaller,
    Bigger,
    Preview,
    New,
    SaveAll,
    Replace,
    Reveal,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Tab(usize),
    TabClose(usize),
    TabAdd,
    Act(Act),
    More,
    Search,
    SearchClear,
    Case,
    Word,
    Regex,
    Prev,
    Next,
    ReplToggle,
    FindClose,
    ReplField,
    ReplOne,
    ReplAll,
    Reload,
    Keep,
    Lang,
    New,
    Open,
    Recent(usize),
    Editor,
    Preview,
    Header,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Editor,
    Find,
    Replace,
}

/// What a confirmation does.
#[derive(Debug)]
pub enum Ask {
    CloseTab(String),
    /// Reload a tab from disk, dropping its changes.
    Discard(String),
    /// Save over a file changed on disk.
    SaveChanged(String),
    /// Close the window although big unsaved changes cannot be kept.
    CloseWindow,
}

pub enum Dialog {
    Confirm(Confirm, Ask),
    GoTo(Prompt),
}

#[derive(Debug)]
pub enum Choose {
    Open,
    SaveAs(String),
}

pub enum MenuFor {
    Context,
    Recent(Vec<String>),
    Lang,
}

/// The view preferences (LiteAura keeps them in the browser).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prefs {
    pub wrap: bool,
    pub font: f32,
    pub preview: bool,
}

impl Prefs {
    fn path() -> PathBuf {
        lite_core::paths::data_dir("editor").join("prefs.json")
    }

    fn load() -> Prefs {
        let v: Value = std::fs::read_to_string(Prefs::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        Prefs {
            wrap: v["wrap"].as_bool().unwrap_or(false),
            font: v["fontSize"].as_f64().map(|f| f as f32).unwrap_or(FONT_DEFAULT).clamp(FONT_MIN, FONT_MAX),
            preview: v["preview"].as_bool().unwrap_or(true),
        }
    }

    fn save(&self) {
        let v = json!({ "wrap": self.wrap, "fontSize": self.font, "preview": self.preview });
        let _ = lite_core::paths::write_atomic(&Prefs::path(), v.to_string().as_bytes());
    }
}

/// The find bar's state.
pub struct FindBar {
    pub open: bool,
    pub replace: bool,
    pub query: TextField,
    pub with: TextField,
    pub opts: find::Opts,
    pub re: Option<regex::Regex>,
    pub found: Matches,
}

/// Where everything is (worked out on resize and when the chrome changes).
#[derive(Default)]
pub struct Lay {
    pub compact: bool,
    pub strip: R,
    pub bar: R,
    pub find: R,
    pub parts: Vec<(R, Hit)>,
    pub banner: R,
    pub body: R,
    pub edit: R,
    pub preview: R,
    pub status: R,
    pub lang: R,
    pub empty: R,
}

pub struct Editor {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    pub db: Db,
    pub home: PathBuf,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub untitled_seq: u32,
    pub prefs: Prefs,
    pub styles: Vec<SpanStyle>,
    pub strip: OpenPages,
    /// Which files the strip shows as not saved.
    pub shown_dirty: Vec<bool>,
    pub bar: Toolbar<Act>,
    pub lay: Lay,
    pub fx: Fades<Hit>,
    pub find: FindBar,
    pub focus: Focus,
    pub has_focus: bool,
    pub menu: Option<(ContextMenu, MenuFor)>,
    /// The language list: long, so a scrolling select menu.
    pub lang_menu: Option<lite_ui::menu::Menu>,
    pub dialog: Option<Dialog>,
    pub chooser: Option<(FileChooser, Choose)>,
    pub toast: Toast,
    pub empty: Empty,
    pub recent: Vec<String>,
    pub clip: Option<Clipboard>,
    pub clip_local: String,
    pub paste_to: Option<Focus>,
    pub watch: Option<watch::Watch>,
    pub watch_due: Option<Instant>,
    pub sync_due: Option<Instant>,
    pub find_due: Option<Instant>,
    /// Lines of a tab that flash after an outside change: tab id, lines, until.
    pub flash: Option<(String, usize, usize, Instant)>,
    pub status_key: String,
    pub preview: preview::Preview,
    pub pointer: (f32, f32),
}

impl Editor {
    fn new(id: Id, db: Db, home: PathBuf) -> Editor {
        let prefs = Prefs::load();
        let bar = Toolbar::new(lite_ui::compact::Align::End);
        Editor {
            id,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            db,
            home,
            tabs: Vec::new(),
            active: 0,
            untitled_seq: 0,
            prefs,
            styles: highlight::styles(),
            strip: OpenPages::default(),
            shown_dirty: Vec::new(),
            bar,
            lay: Lay::default(),
            fx: Fades::default(),
            find: FindBar { open: false, replace: false, query: TextField::new(""), with: TextField::new(""), opts: find::Opts::default(), re: None, found: Matches::default() },
            focus: Focus::Editor,
            has_focus: true,
            menu: None,
            lang_menu: None,
            dialog: None,
            chooser: None,
            toast: Toast::default(),
            empty: Empty::default(),
            recent: Vec::new(),
            clip: None,
            clip_local: String::new(),
            paste_to: None,
            watch: None,
            watch_due: None,
            sync_due: None,
            find_due: None,
            flash: None,
            status_key: String::new(),
            preview: preview::Preview::default(),
            pointer: (0.0, 0.0),
        }
    }

    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    // ---------- Messages ----------

    pub fn toast(&mut self, cx: &mut Cx<Self>, msg: String, error: bool) {
        if let Some(r) = self.toast.rect {
            cx.mark_area(self.id, inflate(r, lite_ui::widgets::CARD_MARGIN));
        }
        self.toast.show(msg, error);
        let r = self.toast.place(&self.text, self.w, self.h);
        cx.mark_area(self.id, inflate(r, lite_ui::widgets::CARD_MARGIN));
    }

    // ---------- Tabs ----------

    /// A new empty file (LiteAura's `newTab`).
    pub fn new_tab(&mut self, cx: &mut Cx<Self>) {
        if self.tabs.len() >= MAX_TABS {
            return self.toast(cx, t("plugin.editor.toast.tooManyTabs").into(), true);
        }
        self.untitled_seq += 1;
        let mut tab = Tab::new(None, self.untitled_seq, "plain", self.prefs.font);
        self.prepare(&mut tab);
        tab.load_text("", &self.text);
        self.tabs.push(tab);
        self.activate(cx, self.tabs.len() - 1);
        self.schedule_sync();
    }

    /// Sets a new tab's view up with the window's preferences.
    fn prepare(&self, tab: &mut Tab) {
        tab.view.set_wrap(self.prefs.wrap, &self.text);
        tab.view.compact = self.lay.compact;
        if self.lay.edit.2 > 0.0 {
            tab.view.set_rect(self.lay.edit, &self.text);
        }
    }

    /// Opens `display` (home-relative or absolute) in a tab, or shows the tab
    /// that has it; `line` (1-based) is selected.
    pub fn open_path(&mut self, cx: &mut Cx<Self>, display: &str, line: Option<usize>) -> bool {
        if let Some(i) = self.tabs.iter().position(|t| t.path.as_deref() == Some(display)) {
            self.activate(cx, i);
            if let Some(l) = line {
                let tab = &mut self.tabs[i];
                tab.view.go_to_line(l, 1, true, &self.text);
            }
            return true;
        }
        if self.tabs.len() >= MAX_TABS {
            self.toast(cx, t("plugin.editor.toast.tooManyTabs").into(), true);
            return false;
        }
        let abs = files::abs_of(&self.home, display);
        let file = match files::read(&abs) {
            Ok(f) => f,
            Err(e) => {
                let msg = i18n::tf("plugin.editor.toast.openFailed", &[("error", &e)]);
                self.toast(cx, msg, true);
                return false;
            }
        };
        let lang = tab::detect_lang(display, &file.decoded.content);
        let mut tab = Tab::new(Some(display.to_string()), 0, lang, self.prefs.font);
        tab.eol = file.decoded.eol;
        tab.encoding = file.decoded.encoding;
        tab.base_mtime = Some(file.mtime);
        self.prepare(&mut tab);
        tab.load_text(&file.decoded.content, &self.text);
        drop(file);
        // An untouched new file gives its place to the opened one.
        let replace = self.tab().is_some_and(|t| t.path.is_none() && !t.dirty() && t.view.buffer().is_empty());
        if replace {
            self.tabs[self.active] = tab;
            let i = self.active;
            self.activate(cx, i);
        } else {
            self.tabs.push(tab);
            self.activate(cx, self.tabs.len() - 1);
        }
        if let Some(l) = line {
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.view.go_to_line(l, 1, true, &self.text);
            }
        }
        let _ = store::touch_recent(&self.db, USER, display);
        notify_widgets();
        self.watch_folders();
        self.schedule_sync();
        true
    }

    /// Shows tab `i` (reading it first when it was restored lazily).
    pub fn activate(&mut self, cx: &mut Cx<Self>, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        self.lang_menu = None;
        let changed = i != self.active;
        self.active = i;
        if !self.tabs[i].loaded {
            self.load_restored(i);
        }
        if changed {
            self.find.found = Matches::default();
            self.schedule_sync();
        }
        if self.find.open {
            self.run_find(false);
        }
        if !self.find.open {
            self.focus = Focus::Editor;
        }
        self.preview.stale();
        self.relayout(cx);
    }

    /// Reads a tab restored from the session (its draft, or the file).
    fn load_restored(&mut self, i: usize) {
        let (id, path, dirty) = {
            let t = &self.tabs[i];
            (t.id.clone(), t.path.clone(), t.restore_dirty)
        };
        let draft = if dirty { store::draft_for(&self.db, USER, Some(&id), None).ok().flatten().map(|d| d.0) } else { None };
        let file = path.as_deref().map(|p| files::read(&files::abs_of(&self.home, p)));
        let tab = &mut self.tabs[i];
        tab.loaded = true;
        match (&draft, &file) {
            (Some(d), f) => {
                tab.load_text(d, &self.text);
                tab.view.mark_unsaved();
                match f {
                    Some(Ok(f)) => {
                        if tab.base_mtime.is_some_and(|m| m != f.mtime) {
                            tab.disk = Disk::Changed;
                        }
                        if tab.base_mtime.is_none() {
                            tab.base_mtime = Some(f.mtime);
                        }
                    }
                    Some(Err(_)) => tab.disk = Disk::Deleted,
                    None => {}
                }
            }
            (None, Some(Ok(f))) => {
                tab.eol = f.decoded.eol;
                tab.encoding = f.decoded.encoding;
                tab.base_mtime = Some(f.mtime);
                tab.load_text(&f.decoded.content, &self.text);
            }
            (None, Some(Err(_))) => {
                tab.load_text("", &self.text);
                tab.disk = Disk::Deleted;
            }
            (None, None) => tab.load_text("", &self.text),
        }
        if let Some(c) = tab.restore_cursor.take() {
            let c = c.min(tab.view.buffer().len());
            tab.view.select(c, c, Reveal::Center, &self.text);
        }
        tab.synced = Some((tab.view.revision(), tab.dirty()));
    }

    /// Closes tab `i`, asking first when it has unsaved changes.
    pub fn close_tab(&mut self, cx: &mut Cx<Self>, i: usize, force: bool) {
        self.lang_menu = None;
        let Some(tab) = self.tabs.get(i) else { return };
        if !force && tab.dirty() {
            let msg = i18n::tf("plugin.editor.confirm.closeUnsaved", &[("name", &tab.title())]);
            let id = tab.id.clone();
            self.ask(cx, Confirm::new(msg, t("plugin.editor.ctx.closeTab"), t("plugin.editor.action.cancel"), true), Ask::CloseTab(id));
            return;
        }
        self.tabs.remove(i);
        if self.active > i || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.find.found = Matches::default();
        if !self.tabs.is_empty() {
            let a = self.active;
            self.activate(cx, a);
        } else {
            self.find.open = false;
            self.focus = Focus::Editor;
            self.load_recent();
            self.relayout(cx);
        }
        self.watch_folders();
        self.schedule_sync();
    }

    pub fn ask(&mut self, cx: &mut Cx<Self>, mut c: Confirm, what: Ask) {
        c.layout(&self.text, self.w, self.h);
        self.menu = None;
        self.lang_menu = None;
        self.dialog = Some(Dialog::Confirm(c, what));
        self.fx.reset();
        cx.mark(self.id);
    }

    // ---------- Saving ----------

    /// Saves tab `i` (LiteAura's `saveTab`): a new file or `as_` asks where.
    pub fn save(&mut self, cx: &mut Cx<Self>, i: usize, as_: bool, force: bool) -> bool {
        let Some(tab) = self.tabs.get(i) else { return false };
        let Some(path) = tab.path.clone().filter(|_| !as_) else {
            let name = tab.path.as_deref().map(files::base_name).map(str::to_string).unwrap_or_else(|| format!("{}.txt", tab.title()));
            let start = tab.path.as_deref().map(|p| files::abs_of(&self.home, p)).and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(|| documents(&self.home));
            let id = tab.id.clone();
            let opts = Options::save(&name).title(t("plugin.editor.action.saveAs")).start(start).dates(files::date_label);
            self.choose(cx, opts, Choose::SaveAs(id));
            return false;
        };
        let abs = files::abs_of(&self.home, &path);
        if !force && tab.disk != Disk::Deleted {
            if let (Some(now), Some(base)) = (files::mtime(&abs), tab.base_mtime) {
                if now != base {
                    let msg = i18n::tf("plugin.editor.confirm.changedOnDisk", &[("name", &tab.title())]);
                    let id = tab.id.clone();
                    self.ask(cx, Confirm::new(msg, t("plugin.editor.action.save"), t("plugin.editor.action.cancel"), false), Ask::SaveChanged(id));
                    return false;
                }
            }
        }
        self.write_to(cx, i, &abs, &path)
    }

    fn write_to(&mut self, cx: &mut Cx<Self>, i: usize, abs: &std::path::Path, display: &str) -> bool {
        let tab = &mut self.tabs[i];
        let content = tab.view.text();
        match files::write(abs, &content, tab.eol, tab.encoding) {
            Ok((mtime, enc)) => {
                drop(content);
                tab.base_mtime = Some(mtime);
                tab.encoding = enc;
                tab.disk = Disk::Fine;
                tab.view.mark_saved();
                let old = tab.path.replace(display.to_string());
                let name = tab.title();
                match old.as_deref() {
                    Some(o) if o != display => {
                        let _ = store::rename_path(&self.db, USER, o, display);
                    }
                    _ => {
                        let _ = store::touch_recent(&self.db, USER, display);
                    }
                }
                if old.as_deref() != Some(display) && tab.lang() == "plain" {
                    let lang = tab::detect_lang(display, tab.view.buffer().line(0));
                    tab.set_lang(lang, &self.text);
                }
                self.toast(cx, i18n::tf("plugin.editor.toast.saved", &[("name", &name)]), false);
                notify_widgets();
                self.watch_folders();
                self.schedule_sync();
                self.relayout(cx);
                true
            }
            Err(e) => {
                self.toast(cx, i18n::tf("plugin.editor.toast.saveFailed", &[("error", &e)]), true);
                false
            }
        }
    }

    pub fn save_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.tabs.len() {
            if self.tabs[i].dirty() && self.tabs[i].path.is_some() {
                self.save(cx, i, false, false);
                if self.dialog.is_some() {
                    return;
                }
            }
        }
    }

    // ---------- File chooser ----------

    pub fn choose(&mut self, cx: &mut Cx<Self>, opts: Options, what: Choose) {
        let mut fc = FileChooser::open(opts);
        fc.layout(&self.text, self.w, self.h);
        self.menu = None;
        self.lang_menu = None;
        self.bar.close_menu();
        self.fx.reset();
        self.chooser = Some((fc, what));
        cx.mark(self.id);
    }

    pub fn open_dialog(&mut self, cx: &mut Cx<Self>) {
        let start = self.tab().and_then(|t| t.path.as_deref()).map(|p| files::abs_of(&self.home, p)).and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(|| documents(&self.home));
        let opts = Options::open(true).title(t("plugin.editor.action.open")).start(start).dates(files::date_label);
        self.choose(cx, opts, Choose::Open);
    }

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
                match what {
                    Choose::Open => {
                        for p in paths {
                            let d = files::display_of(&self.home, &p);
                            self.open_path(cx, &d, None);
                        }
                    }
                    Choose::SaveAs(id) => {
                        let Some(p) = paths.first() else { return };
                        let d = files::display_of(&self.home, p);
                        // Another tab with that file goes: this one is it now.
                        if let Some(j) = self.tabs.iter().position(|t| t.path.as_deref() == Some(&d) && t.id != id) {
                            self.tabs.remove(j);
                            if self.active > j {
                                self.active -= 1;
                            }
                        }
                        if let Some(i) = self.index_of(&id) {
                            self.write_to(cx, i, p, &d);
                        }
                    }
                }
            }
        }
    }

    // ---------- Outside changes ----------

    /// Watches the folders of the open files.
    pub fn watch_folders(&mut self) {
        let Some(w) = self.watch.as_mut() else { return };
        let mut dirs: Vec<PathBuf> = self.tabs.iter().filter_map(|t| t.path.as_deref()).filter_map(|p| files::abs_of(&self.home, p).parent().map(|d| d.to_path_buf())).collect();
        dirs.sort();
        dirs.dedup();
        w.set(dirs.iter().map(|d| d.as_path()));
    }

    /// Compares every open file with the disk (LiteAura's `pollExternal`): a
    /// clean tab reloads, a dirty one shows the banner. `flash`: the file an
    /// assistant tool changed and the lines it changed.
    pub fn check_disk(&mut self, cx: &mut Cx<Self>, flash: Option<(&str, &[(usize, usize)])>) {
        let mut changed = Vec::new();
        for i in 0..self.tabs.len() {
            let (path, base, loaded) = {
                let t = &self.tabs[i];
                (t.path.clone(), t.base_mtime, t.loaded)
            };
            let Some(path) = path else { continue };
            if !loaded {
                continue;
            }
            let abs = files::abs_of(&self.home, &path);
            let now = files::mtime(&abs);
            let tab = &mut self.tabs[i];
            match now {
                None => {
                    if tab.disk != Disk::Deleted {
                        tab.disk = Disk::Deleted;
                        changed.push((i, false));
                    }
                }
                Some(m) if Some(m) != base => {
                    if tab.dirty() {
                        if tab.disk != Disk::Changed {
                            tab.disk = Disk::Changed;
                            changed.push((i, false));
                        }
                    } else if let Ok(f) = files::read(&abs) {
                        tab.view.reload(&f.decoded.content, &self.text);
                        tab.hl.reset();
                        tab.eol = f.decoded.eol;
                        tab.encoding = f.decoded.encoding;
                        tab.base_mtime = Some(f.mtime);
                        tab.disk = Disk::Fine;
                        changed.push((i, true));
                    }
                }
                Some(_) if tab.disk == Disk::Deleted => {
                    tab.disk = Disk::Fine;
                    changed.push((i, false));
                }
                _ => {}
            }
        }
        if changed.is_empty() {
            return;
        }
        for &(i, reloaded) in &changed {
            if !reloaded {
                continue;
            }
            let title = self.tabs[i].title();
            let by_tool = flash.filter(|(p, _)| self.tabs[i].path.as_deref() == Some(*p));
            match by_tool {
                Some((_, ranges)) if !ranges.is_empty() => {
                    let a = ranges.iter().map(|r| r.0).min().unwrap_or(1);
                    let b = ranges.iter().map(|r| r.1).max().unwrap_or(a);
                    let tab = &mut self.tabs[i];
                    tab.view.go_to_line(a, 1, false, &self.text);
                    self.flash = Some((tab.id.clone(), a.saturating_sub(1), b.saturating_sub(1), Instant::now() + FLASH_TIME));
                }
                Some(_) => {}
                None if i == self.active => {
                    let msg = i18n::tf("plugin.editor.toast.reloaded", &[("name", &title)]);
                    self.toast(cx, msg, false);
                }
                None => {}
            }
        }
        if self.find.open {
            self.run_find(false);
        }
        self.preview.stale();
        self.schedule_sync();
        self.relayout(cx);
    }

    // ---------- Find ----------

    pub fn open_find(&mut self, cx: &mut Cx<Self>, replace: bool) {
        if self.tab().is_none() {
            return;
        }
        self.find.open = true;
        if replace {
            self.find.replace = true;
        }
        if let Some(sel) = self.tab().and_then(|t| t.view.selected_text()) {
            if !sel.contains('\n') && sel.chars().count() < 200 {
                self.find.query.set(&sel);
            }
        }
        self.focus = Focus::Find;
        self.run_find(true);
        self.relayout(cx);
    }

    pub fn close_find(&mut self, cx: &mut Cx<Self>) {
        self.find.open = false;
        self.find.found = Matches::default();
        self.focus = Focus::Editor;
        if let Some(t) = self.tab_mut() {
            t.view.damage_all();
        }
        self.relayout(cx);
    }

    /// Searches the tab on screen again (LiteAura's `runFind`).
    pub fn run_find(&mut self, from_caret: bool) {
        self.find_due = None;
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        if !self.find.open {
            return;
        }
        self.find.re = find::build(self.find.query.text(), self.find.opts);
        let ranges = match &self.find.re {
            Some(re) => find::find_all(tab.view.buffer(), re, find::MATCH_CAP),
            None => Vec::new(),
        };
        let f = &mut self.find.found;
        let caret = tab.view.selection().0;
        f.current = if ranges.is_empty() {
            None
        } else if from_caret {
            find::first_from(&ranges, caret)
        } else {
            Some(f.current.unwrap_or(0).min(ranges.len() - 1))
        };
        f.ranges = ranges;
        if from_caret {
            if let Some(i) = f.current {
                let (a, b) = f.ranges[i];
                tab.view.select(a, b, Reveal::Center, &self.text);
            }
        }
        tab.view.damage_all();
    }

    /// The next or previous match (LiteAura's `step`).
    pub fn step(&mut self, cx: &mut Cx<Self>, dir: i32) {
        if !self.find.open {
            return self.open_find(cx, false);
        }
        if self.find.found.ranges.is_empty() {
            self.run_find(false);
        }
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let Some(i) = find::step(&self.find.found.ranges, tab.view.selection(), dir) else {
            return self.mark_find(cx);
        };
        self.find.found.current = Some(i);
        let (a, b) = self.find.found.ranges[i];
        tab.view.select(a, b, Reveal::Center, &self.text);
        tab.view.damage_all();
        self.mark_find(cx);
    }

    pub fn replace_one(&mut self, cx: &mut Cx<Self>) {
        let Some(re) = self.find.re.clone() else { return };
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let (s, e) = tab.view.selection();
        if !self.find.found.ranges.contains(&(s, e)) {
            return self.step(cx, 1);
        }
        let matched = tab.view.buffer().slice(s, e);
        let repl = find::replacement_for(&matched, &re, self.find.with.text(), self.find.opts.regex);
        let end = s + repl.len();
        tab.view.replace_range(s, e, &repl, Some((end, end)), &self.text);
        self.after_edit(cx);
        self.run_find(false);
        self.step(cx, 1);
    }

    pub fn replace_all(&mut self, cx: &mut Cx<Self>) {
        let Some(re) = self.find.re.clone() else { return };
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let (Some(&(first, _)), Some(&(_, last))) = (self.find.found.ranges.first(), self.find.found.ranges.last()) else {
            return self.toast(cx, t("plugin.editor.find.none").into(), false);
        };
        // Only the stretch from the first match to the last one changes (a
        // capped search ends early: then up to the end of the text).
        let end = if self.find.found.ranges.len() >= find::MATCH_CAP { tab.view.buffer().len() } else { last };
        let part = tab.view.buffer().slice(first, end);
        let (next, n) = find::replace_all(&part, &re, self.find.with.text(), self.find.opts.regex);
        if n == 0 {
            return self.toast(cx, t("plugin.editor.find.none").into(), false);
        }
        let caret = tab.view.selection().0.min(first + next.len());
        tab.view.replace_range(first, end, &next, Some((caret, caret)), &self.text);
        self.after_edit(cx);
        self.run_find(false);
        self.toast(cx, i18n::tf("plugin.editor.toast.replaced", &[("n", &n.to_string())]), false);
        self.relayout(cx);
    }

    pub fn mark_find(&mut self, cx: &mut Cx<Self>) {
        if self.lay.find.3 > 0.0 {
            cx.mark_area(self.id, self.lay.find);
        }
        self.mark_view(cx);
    }

    // ---------- Edits ----------

    /// After the text of the tab on screen changed: colours, find, the dot, the session.
    pub fn after_edit(&mut self, cx: &mut Cx<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        if let Some(line) = tab.view.take_edit() {
            let below = tab.hl.changes_below(tab.view.buffer(), line);
            tab.hl.invalidate(line);
            if below {
                tab.view.damage_all();
            }
        }
        if self.find.open {
            let big = tab.view.buffer().len() > 500_000;
            self.find_due = Some(Instant::now() + Duration::from_millis(if big { 300 } else { 80 }));
        }
        let dirty = tab.dirty();
        if self.shown_dirty.get(self.active).is_some_and(|d| *d != dirty) {
            self.relayout(cx);
        }
        if self.tab().is_some_and(|t| t.lang() == "markdown") {
            self.preview.stale();
        }
        self.schedule_sync();
        self.mark_view(cx);
    }

    /// Repaints what the code view changed, and the status line when it says something new.
    pub fn mark_view(&mut self, cx: &mut Cx<Self>) {
        if let Some(t) = self.tabs.get_mut(self.active) {
            t.view.mark(cx, self.id);
        }
        if self.lay.status.3 > 0.0 {
            let key = view::status_text(self).0;
            if key != self.status_key {
                self.status_key = key;
                cx.mark_area(self.id, self.lay.status);
            }
        }
    }

    pub fn set_font(&mut self, cx: &mut Cx<Self>, size: f32) {
        self.prefs.font = size.clamp(FONT_MIN, FONT_MAX);
        self.prefs.save();
        for t in &mut self.tabs {
            t.view.set_font_size(self.prefs.font, &self.text);
        }
        self.preview.stale();
        self.relayout(cx);
    }

    pub fn set_wrap(&mut self, cx: &mut Cx<Self>, on: bool) {
        self.prefs.wrap = on;
        self.prefs.save();
        for t in &mut self.tabs {
            t.view.set_wrap(on, &self.text);
        }
        self.relayout(cx);
    }

    pub fn toggle_preview(&mut self, cx: &mut Cx<Self>) {
        if self.tab().is_none_or(|t| t.lang() != "markdown") {
            return;
        }
        self.prefs.preview = !self.prefs.preview;
        self.prefs.save();
        self.preview.stale();
        self.relayout(cx);
    }

    // ---------- Session ----------

    pub fn schedule_sync(&mut self) {
        self.sync_due = Some(Instant::now() + SYNC_DELAY);
    }

    /// Stores the open tabs, their cursors and the drafts that changed.
    pub fn sync_session(&mut self) {
        self.sync_due = None;
        let mut list = Vec::with_capacity(self.tabs.len());
        for t in &mut self.tabs {
            let dirty = t.unsaved();
            let draft = if !t.loaded {
                None
            } else if !dirty {
                Some(None)
            } else if t.synced.is_some_and(|(rev, d)| d && rev == t.view.revision()) {
                None
            } else if t.view.buffer().len() <= DRAFT_MAX {
                Some(Some(t.view.text()))
            } else {
                Some(None)
            };
            if t.loaded {
                t.synced = Some((t.view.revision(), dirty));
            }
            list.push(store::TabIn {
                id: t.id.clone(),
                path: t.path.clone(),
                title: Some(t.title()),
                language: Some(t.lang().to_string()),
                dirty,
                base_mtime: t.base_mtime,
                cursor: if t.loaded { Some(t.view.anchor_cursor().1 as i64) } else { t.restore_cursor.map(|c| c as i64) },
                eol: Some(t.eol.as_str().to_string()),
                encoding: Some(t.encoding.as_str().to_string()),
                draft,
            });
        }
        let active = self.tab().map(|t| t.id.clone());
        if let Err(e) = store::save_session(&self.db, USER, &list, active.as_deref()) {
            eprintln!("{APP}: session: {e}");
        }
    }

    /// Brings back the tabs of the last session; only the active one is read now.
    fn restore(&mut self) {
        let rows = store::load_session(&self.db, USER, false).unwrap_or_default();
        let mut active = None;
        for r in rows {
            let path = r["path"].as_str().map(str::to_string);
            let has_draft = r["dirty"].as_bool().unwrap_or(false) && r["has_draft"].as_bool().unwrap_or(false);
            if let Some(p) = &path {
                if !has_draft && files::mtime(&files::abs_of(&self.home, p)).is_none() {
                    continue;
                }
            }
            let lang = r["language"].as_str().map(syntax::by_id).map(|l| l.id).unwrap_or("plain");
            let untitled = if path.is_none() {
                self.untitled_seq += 1;
                self.untitled_seq
            } else {
                0
            };
            let mut tab = Tab::new(path, untitled, lang, self.prefs.font).with_id(r["id"].as_str().unwrap_or(""));
            tab.loaded = false;
            tab.restore_dirty = has_draft;
            tab.restore_cursor = r["cursor"].as_i64().map(|c| c.max(0) as usize);
            tab.base_mtime = r["base_mtime"].as_i64();
            tab.eol = Eol::parse(r["eol"].as_str().unwrap_or("lf"));
            tab.encoding = Encoding::parse(r["encoding"].as_str().unwrap_or("utf-8"));
            self.prepare(&mut tab);
            if r["active"].as_bool().unwrap_or(false) {
                active = Some(self.tabs.len());
            }
            self.tabs.push(tab);
        }
        self.active = active.unwrap_or(self.tabs.len().saturating_sub(1));
        if !self.tabs.is_empty() {
            self.load_restored(self.active);
        }
    }

    /// Opens what the assistant queued (`editor_open`).
    pub fn drain_pending(&mut self, cx: &mut Cx<Self>) {
        let list = store::drain_pending(&self.db, USER).unwrap_or_default();
        for p in list {
            let Some(path) = p["path"].as_str() else { continue };
            let line = p["line"].as_u64().map(|l| l as usize);
            self.open_path(cx, path, line);
        }
    }

    pub fn load_recent(&mut self) {
        self.recent = store::recent(&self.db, USER, 15).unwrap_or_default().iter().filter_map(|r| r["path"].as_str().map(str::to_string)).collect();
    }

    // ---------- Clipboard ----------

    pub fn set_clipboard(&mut self, s: String) {
        if let Some(c) = self.clip.as_mut() {
            c.set(s.clone());
        }
        self.clip_local = s;
    }

    pub fn paste(&mut self, cx: &mut Cx<Self>) {
        let target = self.focus;
        let got = match self.clip.as_mut() {
            Some(c) => c.request(),
            None => Some(self.clip_local.clone()),
        };
        match got {
            Some(s) => self.insert_text(cx, target, &s),
            None => self.paste_to = Some(target),
        }
    }

    pub fn insert_text(&mut self, cx: &mut Cx<Self>, target: Focus, s: &str) {
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.paste(s);
            return self.chooser_event(cx, ev);
        }
        if let Some(Dialog::GoTo(p)) = &mut self.dialog {
            p.field.insert(s);
            cx.mark(self.id);
            return;
        }
        match target {
            Focus::Editor => {
                if let Some(t) = self.tabs.get_mut(self.active) {
                    if t.view.insert(s, &self.text) {
                        self.after_edit(cx);
                    }
                }
            }
            Focus::Find => {
                if self.find.query.insert(s.lines().next().unwrap_or("")) {
                    self.find_due = Some(Instant::now());
                }
                self.mark_find(cx);
            }
            Focus::Replace => {
                self.find.with.insert(s.lines().next().unwrap_or(""));
                self.mark_find(cx);
            }
        }
    }

    // ---------- Commands ----------

    /// A message from another process or the command line.
    pub fn command(&mut self, cx: &mut Cx<Self>, msg: &str) {
        let msg = msg.trim();
        if msg == "new" {
            self.new_tab(cx);
        } else if msg == "pending" {
            self.drain_pending(cx);
        } else if msg == "refresh" {
            self.check_disk(cx, None);
        } else if let Some(rest) = msg.strip_prefix("changed ") {
            // `changed <start>-<end>,… <path>` from `editor_write` and `editor_patch`.
            let (ranges, path) = rest.split_once(' ').unwrap_or(("-", rest));
            let ranges: Vec<(usize, usize)> = ranges
                .split(',')
                .filter_map(|r| {
                    let (a, b) = r.split_once('-')?;
                    Some((a.parse().ok()?, b.parse().ok()?))
                })
                .collect();
            self.check_disk(cx, Some((path, &ranges)));
        } else if let Some(rest) = msg.strip_prefix("open ") {
            let (p, line) = match rest.rsplit_once('\t') {
                Some((p, l)) => (p, l.trim().parse().ok()),
                None => (rest, None),
            };
            let d = files::arg_to_display(&self.home, None, p);
            self.open_path(cx, &d, line);
        } else if let Some(d) = msg.strip_prefix("debug ") {
            input::debug(self, cx, d);
        }
    }

    pub fn close_window(&mut self, cx: &mut Cx<Self>, force: bool) {
        if !force {
            if let Some(i) = self.tabs.iter().position(|t| t.loaded && t.dirty() && t.view.buffer().len() > DRAFT_MAX) {
                self.activate(cx, i);
                let msg = i18n::tf("plugin.editor.confirm.closeUnsaved", &[("name", &self.tabs[i].title())]);
                self.ask(cx, Confirm::new(msg, t("plugin.editor.action.close"), t("plugin.editor.action.cancel"), true), Ask::CloseWindow);
                return;
            }
        }
        self.sync_session();
        cx.quit();
    }
}

/// The folder a new file is saved in first.
fn documents(home: &std::path::Path) -> PathBuf {
    let d = home.join("Documents");
    if d.is_dir() {
        d
    } else {
        home.to_path_buf()
    }
}

// ---------- the App ----------

impl Editor {
    /// The menus in the top bar: every action of the toolbar (as a narrow window
    /// folds them), the text's own menu, the recent files and the open tabs.
    fn menu_list(&self) -> Vec<(MenuKey, lite_ui::chrome::MenuEntry)> {
        use lite_ui::chrome::{MenuEntry, Spot, Title};
        let mut v: Vec<(MenuKey, MenuEntry)> = lite_ui::chrome::from_actions(&view::actions_of(self, true)).into_iter().map(|(a, e)| (MenuKey::Act(a), e)).collect();
        // The recent files are a submenu here.
        let at = v.iter().position(|(k, _)| *k == MenuKey::Act(Act::Recent)).unwrap_or(v.len());
        v.retain(|(k, _)| *k != MenuKey::Act(Act::Recent));
        let mut recent: Vec<(MenuKey, MenuEntry)> = self.recent.iter().enumerate().map(|(i, p)| (MenuKey::Recent(i), MenuEntry::action(0, files::base_name(p), None))).collect();
        if recent.is_empty() {
            recent.push((MenuKey::Recent(usize::MAX), MenuEntry::action(0, t("plugin.editor.recent.empty"), None).disabled(true)));
        }
        v.splice(at..at, recent);
        let text = lite_ui::chrome::from_menu(&input::context_entries(self));
        v.extend(text.into_iter().filter(|e| input::context_only(e.id)).map(|e| (MenuKey::Text(e.id), e)));
        v.extend(self.tabs.iter().enumerate().map(|(i, tab)| (MenuKey::Tab(i), MenuEntry::section(0, tab.title(), None, i == self.active))));
        // New file first, though the bar has it last, and undo before find.
        v.sort_by_key(|(k, _)| match k {
            MenuKey::Act(Act::New) => 0,
            MenuKey::Text(id) if input::context_spot(*id).menu == Title::Edit => 1,
            _ => 2,
        });
        lite_ui::chrome::arrange(v, |k| match k {
            MenuKey::Recent(_) => Spot::new(Title::File).sub(t("plugin.editor.action.recent")),
            MenuKey::Tab(0) => Spot::new(Title::Go).line(),
            MenuKey::Tab(_) => Spot::new(Title::Go),
            MenuKey::Text(id) => input::context_spot(*id),
            MenuKey::Act(a) => match a {
                Act::New => Spot::new(Title::File).keys("Ctrl+N"),
                Act::Open => Spot::new(Title::File).keys("Ctrl+O"),
                Act::Save => Spot::new(Title::File).keys("Ctrl+S").line(),
                Act::SaveAs => Spot::new(Title::File).keys("Ctrl+Shift+S"),
                Act::SaveAll | Act::Reveal | Act::Recent => Spot::new(Title::File),
                Act::Find => Spot::new(Title::Edit).keys("Ctrl+F").line(),
                Act::Replace => Spot::new(Title::Edit).keys("Ctrl+H"),
                Act::GoTo => Spot::new(Title::Go).keys("Ctrl+G"),
                Act::Wrap => Spot::new(Title::View).keys("Alt+Z"),
                Act::Smaller => Spot::new(Title::View).keys("Ctrl+-"),
                Act::Bigger => Spot::new(Title::View).keys("Ctrl++"),
                Act::Preview => Spot::new(Title::View).keys("Ctrl+Shift+M").line(),
            },
        })
    }
}

/// What a row of the top bar's menus does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MenuKey {
    Act(Act),
    /// A row of the text's own menu.
    Text(u32),
    Recent(usize),
    Tab(usize),
}

impl App for Editor {
    fn window_menu(&self, _id: Id) -> Vec<lite_ui::chrome::MenuEntry> {
        lite_ui::chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        match lite_ui::chrome::pick(self.menu_list(), action) {
            Some(MenuKey::Act(a)) => input::act(self, cx, a),
            Some(MenuKey::Text(id)) => input::context_action(self, cx, id),
            Some(MenuKey::Recent(i)) => {
                if let Some(p) = self.recent.get(i).cloned() {
                    self.open_path(cx, &p, None);
                }
            }
            Some(MenuKey::Tab(i)) => self.activate(cx, i),
            None => return,
        }
        cx.mark(self.id);
    }

    /// Tab indents in the text; F6 goes to the buttons.
    fn own_key(&self, _id: Id, k: &Key) -> bool {
        k.code == lite_ui::keys::code::TAB && self.focus == Focus::Editor && !self.tabs.is_empty() && self.dialog.is_none() && self.chooser.is_none() && self.menu.is_none() && self.lang_menu.is_none() && !self.bar.menu_open()
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        view::paint(self, cv);
    }

    fn configured(&mut self, cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.w = w as f32;
        self.h = h as f32;
        if let Some((fc, _)) = &mut self.chooser {
            fc.layout(&self.text, self.w, self.h);
        }
        match &mut self.dialog {
            Some(Dialog::Confirm(c, _)) => c.layout(&self.text, self.w, self.h),
            Some(Dialog::GoTo(p)) => p.layout(&self.text, self.w, self.h),
            None => {}
        }
        self.menu = None;
        self.lang_menu = None;
        self.bar.close_menu();
        self.relayout(cx);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        self.close_window(cx, false);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, _id: Id, ev: Pointer) {
        input::pointer(self, cx, ev);
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        input::key(self, cx, k);
    }

    fn key_repeat(&self) -> bool {
        true
    }

    fn focus(&mut self, cx: &mut Cx<Self>, _id: Id, on: bool) {
        self.has_focus = on;
        let focused = on && self.focus == Focus::Editor;
        if let Some(t) = self.tabs.get_mut(self.active) {
            t.view.focused = focused;
            if let Some(r) = t.view.line_rect(t.view.cursor().line) {
                cx.mark_area(self.id, r);
            }
        }
        if on {
            self.watch_due = Some(Instant::now());
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        self.command(cx, msg);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        for k in self.fx.running() {
            if let Some(r) = view::rect_of(self, k) {
                cx.mark_area(self.id, inflate(r, 2.0));
            }
        }
        if let Some(t) = self.tabs.get_mut(self.active) {
            if t.view.scrolling() {
                t.view.tick();
            }
        }
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.tick();
            self.chooser_event(cx, ev);
        }
        if self.toast.expire(now) {
            if let Some(r) = self.toast.rect {
                cx.mark_area(self.id, inflate(r, lite_ui::widgets::CARD_MARGIN));
            }
        }
        if self.find_due.is_some_and(|t| now >= t) {
            self.run_find(false);
            self.mark_find(cx);
        }
        if self.watch_due.is_some_and(|t| now >= t) {
            self.watch_due = None;
            self.check_disk(cx, None);
        }
        if self.flash.as_ref().is_some_and(|f| now >= f.3) {
            self.flash = None;
            cx.mark_area(self.id, self.lay.edit);
        }
        if self.sync_due.is_some_and(|t| now >= t) {
            self.sync_session();
        }
        if self.preview.tick(now) {
            cx.mark_area(self.id, self.lay.preview);
        } else if self.lay.preview.2 > 0.0 {
            cx.mark_scroll(self.id, self.lay.preview, &self.preview.scroll);
        }
        self.mark_view(cx);
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx.current().is_some()
            || self.tab().is_some_and(|t| t.view.scrolling())
            || self.chooser.as_ref().is_some_and(|(fc, _)| fc.animating())
            || self.preview.scrolling()
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        [self.sync_due, self.find_due, self.watch_due, self.toast.deadline(), self.flash.as_ref().map(|f| f.3), self.preview.deadline()]
            .into_iter()
            .flatten()
            .map(|t| t.saturating_duration_since(now))
            .min()
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        let mut v = Vec::new();
        if let Some(w) = &self.watch {
            v.push(w.fd());
        }
        if let Some(c) = &self.clip {
            v.push(c.fd());
            v.extend(c.paste_fd());
        }
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        let base = usize::from(self.watch.is_some());
        if index == 0 && base == 1 {
            if self.watch.as_mut().is_some_and(|w| w.read()) {
                self.watch_due = Some(Instant::now() + WATCH_DELAY);
            }
            return;
        }
        let Some(c) = self.clip.as_mut() else { return };
        if index == base {
            c.dispatch();
        } else if let Some(s) = c.paste_ready() {
            if let Some(target) = self.paste_to.take() {
                self.insert_text(cx, target, &s);
            }
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.styles = highlight::styles();
        for t in &mut self.tabs {
            t.view.relayout(&self.text);
        }
        self.preview.stale();
        self.relayout(cx);
    }
}

fn main() {
    // `lite-editor --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--widgets") {
        return widget::run();
    }
    let home = files::home();
    let cwd = std::env::current_dir().ok();
    // `lite-editor [file…]`: a running window opens the files; otherwise this one starts with them.
    let mut cmds: Vec<String> = Vec::new();
    for a in &args {
        match a.as_str() {
            "show" | "new" | "pending" | "refresh" => cmds.push(a.clone()),
            _ if a.starts_with("open ") || a.starts_with("debug ") => cmds.push(a.clone()),
            _ => cmds.push(format!("open {}", files::arg_to_display(&home, cwd.as_deref(), a))),
        }
    }
    if cmds.is_empty() {
        cmds.push("show".into());
    }
    if app::send(APP, &cmds[0]) {
        for c in &cmds[1..] {
            app::send(APP, c);
        }
        return;
    }
    let path = lite_core::paths::data_dir("editor").join("editor.db");
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let db = Db::open_file(&path).unwrap_or_else(|e| {
        eprintln!("{APP}: {}: {e}", path.display());
        std::process::exit(1);
    });
    if let Err(e) = db.migrate(MIGRATIONS) {
        eprintln!("{APP}: migrations: {e}");
    }
    app::run(APP, |cx: &mut Cx<Editor>| {
        let id = cx.open_window(WindowSpec { app_id: APP, title: t("plugin.editor.meta.description").to_string(), size: (900, 620), min_size: (320, 360) });
        cx.set_window_controls(id, Some(lite_ui::top::CY));
        let mut me = Editor::new(id, db, home);
        me.clip = Clipboard::connect();
        me.watch = watch::Watch::new();
        me.restore();
        for c in &cmds {
            me.command(cx, c);
        }
        me.drain_pending(cx);
        if me.tabs.is_empty() {
            me.new_tab(cx);
        }
        me.watch_folders();
        me.load_recent();
        me
    });
}
