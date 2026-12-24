//! lite-terminal: a real terminal for the user's shell.
//!
//! Ported from LiteAura's Terminal plugin, which drew xterm.js in the browser
//! over a PTY in its server. Here one process owns the PTYs and draws them
//! with lite-ui: the emulator, the PTY and the shell integration are the core
//! (`lite-terminal-core`); this crate is the window. LiteAura's window is kept:
//! tabs in the header next to the window controls, each tab split into panes
//! side by side or top and bottom, the `⋯` menu (the same as a right click),
//! search in the scrollback with a match count, font size and colour palettes
//! (the desktop theme or a fixed one), the shell integration's marks, links
//! that open, and the Command widget.
//!
//! One process serves every Terminal window: `lite-terminal` while one runs
//! opens a new window there, sharing the glyph cache and the fonts.
//!
//! Nothing runs while the shells are idle: the PTYs are polled in lite-ui's
//! loop, output is applied as it comes and painted once per frame, only the
//! rows that changed.

mod input;
mod mcp;
mod pane;
mod render;
mod view;
mod widget;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use lite_terminal_core::panes::{Dir, Layout};
use lite_terminal_core::settings::{self, Settings};
use lite_terminal_core::term::select::{Point, Query};
use lite_terminal_core::term::{events, Cell};
use lite_terminal_core::widget::{self as cmds, LastRun};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::clipboard::Clipboard;
use lite_ui::dialog::{Confirm, Form};
use lite_ui::feedback::Toast;
use lite_ui::field::TextField;
use lite_ui::geom::inflate;
use lite_ui::menu::ContextMenu;
use lite_ui::tabs::OpenPages;
use lite_ui::{i18n, theme, Canvas, Key, Text, R};
use serde_json::{json, Value};

use pane::Pane;
use render::{Cells, Colors};

pub const APP: &str = "lite-terminal";
/// LiteAura's cap: shells per user, across tabs and panes.
pub const MAX_PANES: usize = 8;
/// A run from the Command widget is done once its shell is quiet this long.
const RUN_QUIET: Duration = Duration::from_millis(1200);
const RUN_LIMIT: Duration = Duration::from_secs(15);
/// Output this recent keeps frames paced by the display: a flood is drawn
/// once per frame, not once per read.
const BUSY: Duration = Duration::from_millis(60);
/// Typed text for a new tab waits for its shell to be quiet this long (its
/// prompt is up), or [`TYPE_LATEST`] at most.
const TYPE_QUIET: Duration = Duration::from_millis(250);
const TYPE_LATEST: Duration = Duration::from_secs(3);

pub fn t(key: &'static str) -> &'static str {
    i18n::t(key)
}

pub fn data_dir() -> PathBuf {
    lite_core::paths::data_dir("terminal")
}

pub fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

/// Where the Command widget's last run is kept (LiteAura: localStorage).
pub fn last_run_path() -> PathBuf {
    data_dir().join("last-run.json")
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Tab(usize),
    TabClose(usize),
    TabAdd,
    More,
    Search,
    SearchClear,
    Case,
    Regex,
    Prev,
    Next,
    FindClose,
    Dialog(u8),
}

/// The menu's actions (ids of the right-click, `⋯` and window menus).
pub mod act {
    pub const COPY: u32 = 1;
    pub const PASTE: u32 = 2;
    pub const FIND: u32 = 3;
    pub const NEW_TAB: u32 = 4;
    pub const SPLIT_RIGHT: u32 = 5;
    pub const SPLIT_DOWN: u32 = 6;
    pub const NEXT_PANE: u32 = 7;
    pub const BIGGER: u32 = 8;
    pub const SMALLER: u32 = 9;
    pub const RESET: u32 = 10;
    pub const CLEAR: u32 = 11;
    pub const CLOSE_PANE: u32 = 12;
    pub const CLOSE_TAB: u32 = 13;
    pub const OPEN_LINK: u32 = 14;
    pub const COPY_LINK: u32 = 15;
    pub const NEW_WINDOW: u32 = 16;
    pub const SELECT_ALL: u32 = 17;
    /// + the palette's index in `settings::PALETTES`.
    pub const PALETTE: u32 = 100;
    /// + the tab's index (the top bar's window menu).
    pub const TAB: u32 = 1000;
}

/// One tab: its panes.
pub struct Tab {
    pub layout: Layout,
    pub focus: u32,
    /// Its number in "Terminal 3".
    pub seq: usize,
}

/// What a confirmation is about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ask {
    ClosePane(u32),
    CloseTab(usize),
    CloseWindow,
}

#[allow(clippy::large_enum_variant)]
pub enum Dialog {
    Confirm(Confirm, Ask),
    /// A Command widget's command: the widget item and the command's index
    /// (`None`: a new one).
    Command(Form, String, Option<usize>),
}

/// The find bar.
#[derive(Default)]
pub struct Find {
    pub open: bool,
    pub field: TextField,
    pub case: bool,
    pub regex: bool,
    pub error: bool,
    pub count: usize,
}

/// The laid out parts of a window.
#[derive(Default)]
pub struct Lay {
    pub compact: bool,
    pub strip: R,
    pub body: R,
    pub find: R,
    pub status: R,
    pub parts: Vec<(R, Hit)>,
    /// Whether the shown tab is split (panes get a frame).
    pub split: bool,
}

/// A press in a pane that may become a selection drag.
#[derive(Clone, Copy)]
pub struct Drag {
    pub pane: u32,
    pub moved: bool,
    /// The cell pressed.
    pub at: Point,
}

pub struct Win {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub strip: OpenPages,
    pub lay: Lay,
    /// An open menu and the link it was opened on.
    pub menu: Option<(ContextMenu, Option<String>)>,
    pub find: Find,
    pub fx: Fades<Hit>,
    pub drag: Option<Drag>,
    /// A press reported to a program: its pane (the release goes there too).
    pub reported: Option<u32>,
    pub dialog: Option<Dialog>,
    pub toast: Toast,
    pub focused: bool,
    /// For double and triple clicks: when, which cell, how many.
    pub clicks: (Instant, (u32, Point), u8),
    pub pointer: (f32, f32),
    /// The link under the pointer while Ctrl is held: pane, from, to.
    pub link: Option<(u32, Point, Point)>,
    /// The cursor as last painted per pane: (row, col, shown, solid).
    pub cursors: Vec<(u32, (usize, usize, bool, bool))>,
    pub title: String,
}

impl Win {
    fn new(id: Id) -> Win {
        Win {
            id,
            w: 0.0,
            h: 0.0,
            tabs: Vec::new(),
            active: 0,
            strip: OpenPages::default(),
            lay: Lay::default(),
            menu: None,
            find: Find::default(),
            fx: Fades::default(),
            drag: None,
            reported: None,
            dialog: None,
            toast: Toast::default(),
            focused: false,
            clicks: (Instant::now(), (0, Point::default()), 0),
            pointer: (-1.0, -1.0),
            link: None,
            cursors: Vec::new(),
            title: String::new(),
        }
    }

    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    /// The focused pane of the shown tab.
    pub fn focus(&self) -> Option<u32> {
        self.tab().map(|t| t.focus)
    }

    /// Every pane of the window.
    pub fn panes(&self) -> Vec<u32> {
        self.tabs.iter().flat_map(|t| t.layout.leaves()).collect()
    }
}

/// How a new pane starts.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Start {
    pub cwd: Option<PathBuf>,
    pub command: Option<Vec<String>>,
    /// Text typed once the shell is ready (the Command widget), and Enter.
    pub typed: Option<(String, bool)>,
}

/// Text waiting to be typed into a new shell.
struct Typed {
    pane: u32,
    text: String,
    enter: bool,
    since: Instant,
}

pub struct Main {
    pub text: Text,
    pub cells: Cells,
    pub colors: Colors,
    pub settings: Settings,
    pub panes: Vec<Pane>,
    pub wins: Vec<Win>,
    next_pane: u32,
    next_seq: usize,
    pub clip: Option<Clipboard>,
    /// A paste on its way: the pane it goes to.
    pub paste_to: Option<u32>,
    pub scratch: Vec<Cell>,
    damage: Vec<bool>,
    buf: Vec<u8>,
    typed: Vec<Typed>,
    /// The panes whose PTYs `fds` handed out, in its order.
    polled: std::cell::RefCell<Vec<u32>>,
}

impl Main {
    fn new() -> Main {
        let text = Text::new();
        let settings = Settings::load(&settings_path());
        let cells = Cells::new(&text, settings.font_size as f32);
        let colors = Colors::new(&settings.palette);
        Main {
            text,
            cells,
            colors,
            settings,
            panes: Vec::new(),
            wins: Vec::new(),
            next_pane: 1,
            next_seq: 1,
            clip: None,
            paste_to: None,
            scratch: Vec::new(),
            damage: Vec::new(),
            buf: vec![0u8; 64 * 1024],
            typed: Vec::new(),
            polled: std::cell::RefCell::new(Vec::new()),
        }
    }

    pub fn win(&self, id: Id) -> Option<usize> {
        self.wins.iter().position(|w| w.id == id)
    }

    pub fn pane(&self, id: u32) -> Option<&Pane> {
        self.panes.iter().find(|p| p.id == id)
    }

    pub fn pane_mut(&mut self, id: u32) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|p| p.id == id)
    }

    /// The window holding pane `id`.
    pub fn win_of(&self, pane: u32) -> Option<usize> {
        self.wins.iter().position(|w| w.tabs.iter().any(|t| t.layout.contains(pane)))
    }

    /// The window a message acts on: the focused one, else the newest.
    pub fn main_win(&self) -> Option<usize> {
        self.wins.iter().position(|w| w.focused).or_else(|| self.wins.len().checked_sub(1))
    }

    pub fn toast(&mut self, cx: &mut Cx<Self>, wi: usize, msg: String, error: bool) {
        let w = &mut self.wins[wi];
        if let Some(r) = w.toast.rect {
            cx.mark_area(w.id, inflate(r, lite_ui::widgets::CARD_MARGIN));
        }
        w.toast.show(msg, error);
        let r = w.toast.place(&self.text, w.w, w.h);
        cx.mark_area(w.id, inflate(r, lite_ui::widgets::CARD_MARGIN));
    }

    /// Opens a window with one tab.
    pub fn open_window(&mut self, cx: &mut Cx<Self>, start: Start) -> Option<usize> {
        if self.panes.len() >= MAX_PANES {
            if let Some(wi) = self.main_win() {
                self.limit_toast(cx, wi);
                return Some(wi);
            }
        }
        let id = cx.open_window(WindowSpec { app_id: APP, title: t("plugin.terminal.tab.label").replace("{n}", "").trim().to_string(), size: (760, 480), min_size: (320, 220) });
        cx.set_window_controls(id, Some(lite_ui::top::CY));
        self.wins.push(Win::new(id));
        let wi = self.wins.len() - 1;
        self.new_tab(cx, wi, start);
        self.win(id)
    }

    fn limit_toast(&mut self, cx: &mut Cx<Self>, wi: usize) {
        let n = MAX_PANES.to_string();
        let msg = i18n::tp("plugin.terminal.toast.tabLimit", MAX_PANES as i64, &[("count", &n)]);
        self.toast(cx, wi, msg, true);
    }

    /// The size a new pane starts at, before the layout gives it its own.
    fn guess_size(&self, wi: usize) -> (usize, usize) {
        let b = self.wins[wi].lay.body;
        if b.2 > 0.0 {
            self.cells.fit(b.2 - render::GUTTER, b.3)
        } else {
            (80, 24)
        }
    }

    fn spawn(&mut self, cx: &mut Cx<Self>, wi: usize, start: &Start) -> Option<u32> {
        if self.panes.len() >= MAX_PANES {
            self.limit_toast(cx, wi);
            return None;
        }
        let (cols, rows) = self.guess_size(wi);
        let id = self.next_pane;
        match Pane::spawn(id, cols, rows, self.settings.scrollback, start.cwd.clone(), start.command.as_deref()) {
            Ok(mut p) => {
                self.next_pane += 1;
                let c = &self.colors;
                (p.term.report_fg, p.term.report_bg, p.term.report_cursor) = (c.rgb_fg(), c.rgb_bg(), c.rgb_cursor());
                self.panes.push(p);
                if let Some((s, enter)) = &start.typed {
                    self.typed.push(Typed { pane: id, text: s.clone(), enter: *enter, since: Instant::now() });
                }
                Some(id)
            }
            Err(e) => {
                eprintln!("{APP}: {e}");
                self.toast(cx, wi, t("plugin.terminal.toast.startFailed").to_string(), true);
                None
            }
        }
    }

    /// The focused pane's folder, where new shells start.
    fn here(&self, wi: usize) -> Option<PathBuf> {
        self.wins[wi].focus().and_then(|p| self.pane(p)).and_then(|p| p.cwd())
    }

    pub fn new_tab(&mut self, cx: &mut Cx<Self>, wi: usize, mut start: Start) {
        if start.cwd.is_none() && start.command.is_none() {
            start.cwd = self.here(wi);
        }
        let Some(id) = self.spawn(cx, wi, &start) else {
            if self.wins[wi].tabs.is_empty() {
                // Nothing could start: the window has nothing to show.
                self.close_window(cx, wi, true);
            }
            return;
        };
        let seq = self.next_seq;
        self.next_seq += 1;
        let w = &mut self.wins[wi];
        w.tabs.push(Tab { layout: Layout::Pane(id), focus: id, seq });
        w.active = w.tabs.len() - 1;
        self.relayout(cx, wi);
    }

    pub fn split(&mut self, cx: &mut Cx<Self>, wi: usize, dir: Dir) {
        let Some(focus) = self.wins[wi].focus() else { return };
        let start = Start { cwd: self.here(wi), ..Start::default() };
        let Some(id) = self.spawn(cx, wi, &start) else { return };
        let w = &mut self.wins[wi];
        let tab = &mut w.tabs[w.active];
        let layout = std::mem::replace(&mut tab.layout, Layout::Pane(0));
        tab.layout = layout.split(focus, id, dir);
        tab.focus = id;
        self.relayout(cx, wi);
    }

    pub fn focus_pane(&mut self, cx: &mut Cx<Self>, wi: usize, step: i32) {
        let w = &self.wins[wi];
        let Some(tab) = w.tab() else { return };
        if let Some(n) = tab.layout.neighbour(tab.focus, step) {
            self.set_focus(cx, wi, n);
        }
    }

    pub fn set_focus(&mut self, cx: &mut Cx<Self>, wi: usize, pane: u32) {
        let w = &mut self.wins[wi];
        let active = w.active;
        let Some(tab) = w.tabs.get_mut(active) else { return };
        if tab.focus == pane || !tab.layout.contains(pane) {
            return;
        }
        let old = tab.focus;
        tab.focus = pane;
        // Focus events for programs that asked, then the find bar follows.
        for (p, on) in [(old, false), (pane, true)] {
            if let Some(p) = self.pane_mut(p) {
                if let Some(b) = lite_terminal_core::input::focus(on, &p.term.modes) {
                    p.write(b);
                }
            }
        }
        if self.wins[wi].find.open {
            self.run_find(wi, false);
        }
        self.relayout(cx, wi);
    }

    /// Closes a pane (asking first when a command runs in it, unless `force`).
    pub fn close_pane(&mut self, cx: &mut Cx<Self>, pane: u32, force: bool) {
        let Some(wi) = self.win_of(pane) else {
            self.panes.retain(|p| p.id != pane);
            return;
        };
        if !force && self.pane(pane).is_some_and(|p| p.busy()) {
            self.ask(cx, wi, Ask::ClosePane(pane));
            return;
        }
        let w = &mut self.wins[wi];
        let Some(ti) = w.tabs.iter().position(|t| t.layout.contains(pane)) else { return };
        let tab = &mut w.tabs[ti];
        let prev = tab.layout.neighbour(pane, -1).filter(|n| *n != pane);
        let layout = std::mem::replace(&mut tab.layout, Layout::Pane(0));
        match layout.remove(pane) {
            Some(l) => {
                tab.layout = l;
                if tab.focus == pane {
                    tab.focus = prev.unwrap_or_else(|| tab.layout.leaves()[0]);
                }
            }
            None => {
                w.tabs.remove(ti);
                if w.active > ti || w.active >= w.tabs.len() {
                    w.active = w.active.saturating_sub(1);
                }
            }
        }
        w.cursors.retain(|(p, _)| *p != pane);
        self.panes.retain(|p| p.id != pane);
        self.typed.retain(|t| t.pane != pane);
        if self.wins[wi].tabs.is_empty() {
            self.close_window(cx, wi, true);
            return;
        }
        self.relayout(cx, wi);
    }

    pub fn close_tab(&mut self, cx: &mut Cx<Self>, wi: usize, ti: usize, force: bool) {
        let Some(tab) = self.wins[wi].tabs.get(ti) else { return };
        let leaves = tab.layout.leaves();
        if !force && leaves.iter().any(|p| self.pane(*p).is_some_and(|p| p.busy())) {
            self.ask(cx, wi, Ask::CloseTab(ti));
            return;
        }
        self.panes.retain(|p| !leaves.contains(&p.id));
        let w = &mut self.wins[wi];
        w.tabs.remove(ti);
        if w.active > ti || w.active >= w.tabs.len() {
            w.active = w.active.saturating_sub(1);
        }
        if w.tabs.is_empty() {
            self.close_window(cx, wi, true);
            return;
        }
        self.relayout(cx, wi);
    }

    pub fn close_window(&mut self, cx: &mut Cx<Self>, wi: usize, force: bool) {
        let ids = self.wins[wi].panes();
        if !force && ids.iter().any(|p| self.pane(*p).is_some_and(|p| p.busy())) {
            self.ask(cx, wi, Ask::CloseWindow);
            return;
        }
        self.panes.retain(|p| !ids.contains(&p.id));
        let w = self.wins.remove(wi);
        cx.destroy(w.id);
        if self.wins.is_empty() {
            cx.quit();
        }
    }

    pub fn ask(&mut self, cx: &mut Cx<Self>, wi: usize, what: Ask) {
        let msg = match what {
            Ask::ClosePane(_) => t("lite.terminal.ask.closePane"),
            Ask::CloseTab(_) => t("lite.terminal.ask.closeTab"),
            Ask::CloseWindow => t("lite.terminal.ask.closeWindow"),
        };
        let mut c = Confirm::new(msg.to_string(), t("lite.terminal.ask.close"), t("lite.terminal.ask.cancel"), true);
        let w = &mut self.wins[wi];
        c.layout(&self.text, w.w, w.h);
        w.dialog = Some(Dialog::Confirm(c, what));
        w.menu = None;
        cx.mark(w.id);
    }

    pub fn answer(&mut self, cx: &mut Cx<Self>, wi: usize, ok: bool) {
        let Some(d) = self.wins[wi].dialog.take() else { return };
        cx.mark(self.wins[wi].id);
        match d {
            Dialog::Confirm(_, what) if ok => match what {
                Ask::ClosePane(p) => self.close_pane(cx, p, true),
                Ask::CloseTab(i) => self.close_tab(cx, wi, i, true),
                Ask::CloseWindow => self.close_window(cx, wi, true),
            },
            Dialog::Command(f, item, index) if ok => {
                save_command(&item, index, f.value(0), f.value(1), f.is_on(2));
            }
            _ => {}
        }
    }

    /// The Command widget's form for a widget item's command `index` (`None`:
    /// a new one).
    pub fn edit_command(&mut self, cx: &mut Cx<Self>, item: &str, index: Option<usize>) {
        let wi = match self.main_win() {
            Some(wi) => wi,
            None => match self.open_window(cx, Start::default()) {
                Some(wi) => wi,
                None => return,
            },
        };
        let list = lite_core::widgets::Layout::load().items.into_iter().find(|i| i.id == item).map(|i| cmds::commands_of(&i.config)).unwrap_or_default();
        let cur = index.and_then(|i| list.get(i)).cloned();
        let title = t(if cur.is_some() { "plugin.terminal.widget.edit" } else { "plugin.terminal.widget.add" });
        let (command, label, enter) = cur.map(|c| (c.command, c.label, c.enter)).unwrap_or((String::new(), String::new(), true));
        let hint = if index.is_some() { t("lite.terminal.widget.emptyRemoves") } else { "" };
        let mut f = Form::new(title, t("lite.terminal.widget.save"), t("lite.terminal.ask.cancel"))
            .text(t("plugin.terminal.widget.askCommand"), &command, hint)
            .text(t("plugin.terminal.widget.askLabel"), &label, "")
            .toggle(t("plugin.terminal.widget.pressEnter"), "", enter);
        f.set_focus(Some(0));
        let w = &mut self.wins[wi];
        f.layout(&self.text, w.w, w.h);
        w.dialog = Some(Dialog::Command(f, item.to_string(), index));
        w.menu = None;
        cx.mark(w.id);
    }

    // ---------- appearance ----------

    pub fn set_font(&mut self, cx: &mut Cx<Self>, size: i64) {
        let size = settings::clamp_font(size);
        if size == self.settings.font_size {
            return;
        }
        self.settings = Settings::update(&settings_path(), Some(size), None);
        self.apply_look(cx);
    }

    pub fn set_palette(&mut self, cx: &mut Cx<Self>, name: &str) {
        self.settings = Settings::update(&settings_path(), None, Some(name));
        self.apply_look(cx);
    }

    /// Font and colours from the settings and the theme, everywhere.
    pub fn apply_look(&mut self, cx: &mut Cx<Self>) {
        self.cells = Cells::new(&self.text, self.settings.font_size as f32);
        self.colors = Colors::new(&self.settings.palette);
        let c = &self.colors;
        let (fg, bg, cur) = (c.rgb_fg(), c.rgb_bg(), c.rgb_cursor());
        for p in &mut self.panes {
            (p.term.report_fg, p.term.report_bg, p.term.report_cursor) = (fg, bg, cur);
            p.term.mark_all();
        }
        for wi in 0..self.wins.len() {
            self.relayout(cx, wi);
        }
    }

    // ---------- clipboard ----------

    pub fn copy(&mut self, cx: &mut Cx<Self>, wi: usize) -> bool {
        let Some(text) = self.wins[wi].focus().and_then(|p| self.pane(p)).and_then(|p| p.selected_text()) else { return false };
        self.copy_text(cx, wi, text)
    }

    pub fn copy_text(&mut self, cx: &mut Cx<Self>, wi: usize, text: String) -> bool {
        match self.clip.as_mut() {
            Some(c) => {
                c.set(text);
                true
            }
            None => {
                self.toast(cx, wi, t("plugin.terminal.toast.clipboardUnavailable").to_string(), true);
                false
            }
        }
    }

    pub fn paste(&mut self, cx: &mut Cx<Self>, wi: usize) {
        let Some(p) = self.wins[wi].focus() else { return };
        let Some(c) = self.clip.as_mut() else {
            self.toast(cx, wi, t("plugin.terminal.toast.clipboardUnavailable").to_string(), true);
            return;
        };
        match c.request() {
            Some(text) => self.paste_text(p, &text),
            None => self.paste_to = Some(p),
        }
    }

    pub fn paste_text(&mut self, pane: u32, text: &str) {
        if let Some(p) = self.pane_mut(pane) {
            let bytes = lite_terminal_core::input::paste(text, &p.term.modes);
            p.write(&bytes);
            p.sel = None;
            if p.term.scroll_to_bottom() {
                p.term.mark_all();
            }
        }
    }

    // ---------- find ----------

    pub fn run_find(&mut self, wi: usize, backwards: bool) {
        let w = &self.wins[wi];
        let q = Query { text: w.find.field.text().to_string(), case_sensitive: w.find.case, regex: w.find.regex };
        let Some(pid) = w.focus() else { return };
        let res = match self.pane_mut(pid) {
            Some(p) => {
                p.term.mark_all();
                if q.text.is_empty() {
                    p.matches.clear();
                    p.current = None;
                    Ok(0)
                } else {
                    p.find(&q, backwards)
                }
            }
            None => return,
        };
        let f = &mut self.wins[wi].find;
        (f.count, f.error) = match res {
            Ok(n) => (n, false),
            Err(_) => (0, true),
        };
    }

    pub fn open_find(&mut self, cx: &mut Cx<Self>, wi: usize) {
        let w = &mut self.wins[wi];
        w.find.open = true;
        w.find.field.focused = true;
        // A selection on one line is what to look for.
        if let Some(s) = w.focus().and_then(|p| self.panes.iter().find(|q| q.id == p)).and_then(|p| p.selected_text()) {
            if !s.contains('\n') {
                self.wins[wi].find.field.set(&s);
            }
        }
        self.run_find(wi, true);
        self.relayout(cx, wi);
    }

    pub fn close_find(&mut self, cx: &mut Cx<Self>, wi: usize) {
        self.wins[wi].find.open = false;
        self.wins[wi].find.field.focused = false;
        for id in self.wins[wi].panes() {
            if let Some(p) = self.pane_mut(id) {
                if !p.matches.is_empty() {
                    p.matches.clear();
                    p.current = None;
                    p.term.mark_all();
                }
            }
        }
        self.relayout(cx, wi);
    }

    pub fn step_find(&mut self, cx: &mut Cx<Self>, wi: usize, dir: i32) {
        if let Some(p) = self.wins[wi].focus().and_then(|p| self.pane_mut(p)) {
            p.step_match(dir);
        }
        let f = self.wins[wi].lay.find;
        cx.mark_area(self.wins[wi].id, f);
    }

    // ---------- labels ----------

    /// A tab's label: its focused shell's title, else "Terminal n".
    pub fn tab_label(&self, tab: &Tab) -> String {
        if let Some(t) = self.pane(tab.focus).map(|p| p.term.title()).filter(|t| !t.trim().is_empty()) {
            return t.to_string();
        }
        i18n::tf("plugin.terminal.tab.label", &[("n", &tab.seq.to_string())])
    }

    fn update_title(&mut self, cx: &mut Cx<Self>, wi: usize) {
        let title = self.wins[wi].tab().map(|t| self.tab_label(t)).unwrap_or_default();
        if title != self.wins[wi].title {
            cx.set_title(self.wins[wi].id, &title);
            self.wins[wi].title = title;
        }
    }

    // ---------- messages ----------

    pub fn command(&mut self, cx: &mut Cx<Self>, msg: &str) {
        let (verb, rest) = msg.split_once(' ').unwrap_or((msg, ""));
        let arg: Value = serde_json::from_str(rest).unwrap_or(Value::Null);
        match verb {
            "show" | "window" | "" => {
                self.open_window(cx, start_from(&arg));
            }
            "run" => {
                // The Command widget: a new tab types the command.
                let command = arg["command"].as_str().unwrap_or("").trim().to_string();
                if command.is_empty() {
                    return;
                }
                let start = Start { typed: Some((command, arg["enter"].as_bool().unwrap_or(true))), ..Start::default() };
                match self.main_win() {
                    Some(wi) => self.new_tab(cx, wi, start),
                    None => {
                        self.open_window(cx, start);
                    }
                }
            }
            "widget-edit" => {
                if let Some(item) = arg["item"].as_str() {
                    let index = arg["index"].as_u64().map(|i| i as usize);
                    self.edit_command(cx, item, index);
                }
            }
            "find" => {
                let Some(wi) = self.main_win() else { return };
                let q = arg["query"].as_str().unwrap_or("").to_string();
                if q.is_empty() {
                    self.close_find(cx, wi);
                    return;
                }
                let w = &mut self.wins[wi];
                w.find.open = true;
                w.find.field.set(&q);
                w.find.case = arg["case_sensitive"].as_bool().unwrap_or(false);
                w.find.regex = arg["regex"].as_bool().unwrap_or(false);
                self.run_find(wi, arg["backwards"].as_bool().unwrap_or(true));
                self.relayout(cx, wi);
            }
            "pane" => {
                let Some(wi) = self.main_win() else { return };
                match arg["action"].as_str().unwrap_or("") {
                    "split_right" => self.split(cx, wi, Dir::Row),
                    "split_down" => self.split(cx, wi, Dir::Col),
                    "close" => {
                        if let Some(p) = self.wins[wi].focus() {
                            self.close_pane(cx, p, false);
                        }
                    }
                    "focus_next" => self.focus_pane(cx, wi, 1),
                    "focus_previous" => self.focus_pane(cx, wi, -1),
                    _ => {}
                }
            }
            "refresh" => {
                let s = Settings::load(&settings_path());
                if s != self.settings {
                    self.settings = s;
                    self.apply_look(cx);
                }
            }
            _ => {}
        }
    }

    // ---------- layout and damage ----------

    pub fn relayout(&mut self, cx: &mut Cx<Self>, wi: usize) {
        view::layout(self, wi);
        self.update_title(cx, wi);
        let w = &mut self.wins[wi];
        w.cursors.clear();
        cx.mark(w.id);
    }

    /// Repaints the rows of shown panes that changed, and moved cursors.
    fn mark_damage(&mut self, cx: &mut Cx<Self>) {
        let ch = self.cells.h;
        for w in &mut self.wins {
            let Some(tab) = w.tabs.get(w.active) else { continue };
            let focus = tab.focus;
            for id in tab.layout.leaves() {
                let Some(p) = self.panes.iter_mut().find(|p| p.id == id) else { continue };
                p.check_sync();
                let r = p.rect;
                if r.2 <= 0.0 {
                    continue;
                }
                if p.term.take_damage(&mut self.damage) {
                    let n = self.damage.len();
                    let mut i = 0;
                    while i < n {
                        if !self.damage[i] {
                            i += 1;
                            continue;
                        }
                        let a = i;
                        while i < n && self.damage[i] {
                            i += 1;
                        }
                        let y = r.1 + a as f32 * ch;
                        // The last row takes the pane's leftover pixels too.
                        let h = if i == n { r.1 + r.3 - y } else { (i - a) as f32 * ch };
                        cx.mark_area(w.id, (r.0, y, r.2, h));
                    }
                }
                let (row, col) = p.term.cursor();
                let now = (row, col, p.term.cursor_visible() && p.term.display_offset() == 0, id == focus && w.focused);
                match w.cursors.iter_mut().find(|(c, _)| *c == id) {
                    Some((_, last)) if *last == now => {}
                    Some((_, last)) => {
                        let old = std::mem::replace(last, now);
                        cx.mark_area(w.id, (r.0, r.1 + old.0 as f32 * ch, r.2, ch));
                        cx.mark_area(w.id, (r.0, r.1 + row as f32 * ch, r.2, ch));
                    }
                    None => w.cursors.push((id, now)),
                }
            }
        }
    }

    /// Output from pane `i`'s program.
    fn pane_ready(&mut self, cx: &mut Cx<Self>, i: usize) {
        let mut buf = std::mem::take(&mut self.buf);
        let res = self.panes[i].read(&mut buf);
        self.buf = buf;
        let id = self.panes[i].id;
        let ev = match res {
            Ok(ev) => ev,
            Err(()) => {
                // The shell ended: its pane closes (and the tab with its last pane).
                self.close_pane(cx, id, true);
                return;
            }
        };
        if ev & events::CLIPBOARD != 0 {
            if let (Some(text), Some(c)) = (self.panes[i].term.take_clipboard(), self.clip.as_mut()) {
                c.set(text);
            }
        }
        if ev & events::SCREEN != 0 {
            // Entering or leaving vim: the selection and matches mean nothing now.
            let p = &mut self.panes[i];
            p.sel = None;
            p.matches.clear();
            p.current = None;
        }
        if ev & (events::TITLE | events::CWD) != 0 {
            if let Some(wi) = self.win_of(id) {
                view::layout(self, wi);
                let w = &self.wins[wi];
                let (wid, strip, status) = (w.id, w.lay.strip, w.lay.status);
                cx.mark_area(wid, strip);
                cx.mark_area(wid, status);
                self.update_title(cx, wi);
            }
        }
    }

    /// Types what the Command widget asked for, once the new shell has had a
    /// moment to show its prompt.
    fn type_pending(&mut self) {
        let mut k = 0;
        while k < self.typed.len() {
            let t = &self.typed[k];
            let quiet = self.pane(t.pane).is_some_and(|p| p.last_output.elapsed() >= TYPE_QUIET && p.term.cursor() != (0, 0));
            if !(quiet && t.since.elapsed() >= TYPE_QUIET) && t.since.elapsed() < TYPE_LATEST {
                k += 1;
                continue;
            }
            let t = self.typed.remove(k);
            if let Some(p) = self.pane_mut(t.pane) {
                p.write(t.text.as_bytes());
                if t.enter {
                    p.write(b"\r");
                    p.run = Some(pane::Run { command: t.text.clone(), bytes: Vec::new(), started: Instant::now(), last: Instant::now() });
                    save_run(&LastRun { command: t.text, output: String::new(), running: true, at: now_secs() });
                }
            }
        }
    }

    fn check_runs(&mut self) {
        for p in &mut self.panes {
            if let Some((command, output, running)) = p.finished_run(RUN_QUIET, RUN_LIMIT) {
                save_run(&LastRun { command, output, running, at: now_secs() });
            }
        }
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Writes the Command widget's last run and tells the widget.
pub fn save_run(run: &LastRun) {
    let path = last_run_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = lite_core::paths::write_atomic(&path, run.to_json().as_bytes());
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

/// Saves a command edited in the window into its widget's settings.
fn save_command(item: &str, index: Option<usize>, command: &str, label: &str, enter: bool) {
    let mut layout = lite_core::widgets::Layout::load();
    let Some(it) = layout.items.iter_mut().find(|i| i.id == item && i.app == APP) else { return };
    let mut list = cmds::commands_of(&it.config);
    cmds::edit(&mut list, index, command, label, enter);
    it.config = cmds::with_commands(&it.config, &list);
    if layout.save().is_ok() {
        lite_core::bus::send(&lite_core::widgets::bus_name(APP), "reload");
    }
}

/// A window's start from a message's JSON: `{"cwd": …, "command": […]}`.
fn start_from(arg: &Value) -> Start {
    Start {
        cwd: arg["cwd"].as_str().map(PathBuf::from),
        command: arg["command"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect::<Vec<_>>()).filter(|v| !v.is_empty()),
        typed: None,
    }
}

impl App for Main {
    /// Every key belongs to the program that runs.
    fn own_key(&self, id: Id, _k: &Key) -> bool {
        self.win(id).is_some_and(|i| self.wins[i].dialog.is_none() && self.wins[i].menu.is_none())
    }

    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if let Some(wi) = self.win(id) {
            view::paint(self, wi, cv);
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        let Some(wi) = self.win(id) else { return };
        let win = &mut self.wins[wi];
        win.w = w as f32;
        win.h = h as f32;
        win.menu = None;
        match &mut win.dialog {
            Some(Dialog::Confirm(c, _)) => c.layout(&self.text, w as f32, h as f32),
            Some(Dialog::Command(f, ..)) => f.layout(&self.text, w as f32, h as f32),
            None => {}
        }
        self.relayout(cx, wi);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        if let Some(wi) = self.win(id) {
            self.close_window(cx, wi, false);
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if let Some(wi) = self.win(id) {
            input::pointer(self, cx, wi, ev);
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        let wi = cx.keyboard_focus().and_then(|id| self.win(id)).or_else(|| self.main_win());
        if let Some(wi) = wi {
            input::key(self, cx, wi, k);
        }
    }

    fn key_repeat(&self) -> bool {
        true
    }

    fn focus(&mut self, cx: &mut Cx<Self>, id: Id, on: bool) {
        let Some(wi) = self.win(id) else { return };
        self.wins[wi].focused = on;
        if let Some(p) = self.wins[wi].focus() {
            if let Some(p) = self.pane_mut(p) {
                if let Some(b) = lite_terminal_core::input::focus(on, &p.term.modes) {
                    p.write(b);
                }
            }
        }
        if !on && self.wins[wi].link.take().is_some() {
            cx.mark(id);
        }
        // The cursor turns hollow or solid.
        self.mark_damage(cx);
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        self.command(cx, msg);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        for w in &mut self.wins {
            for k in w.fx.running() {
                if let Some(r) = view::rect_of(w, k) {
                    cx.mark_area(w.id, inflate(r, 2.0));
                }
            }
            if w.toast.expire(now) {
                if let Some(r) = w.toast.rect {
                    cx.mark_area(w.id, inflate(r, lite_ui::widgets::CARD_MARGIN));
                }
            }
        }
        if !self.typed.is_empty() {
            self.type_pending();
        }
        if self.panes.iter().any(|p| p.run.is_some()) {
            self.check_runs();
        }
        for p in &mut self.panes {
            if p.has_pending() {
                p.flush();
            }
            if p.paused_until.is_some_and(|t| now >= t) {
                p.paused_until = None;
            }
        }
        self.mark_damage(cx);
    }

    fn animating(&self, _id: Id) -> bool {
        self.panes.iter().any(|p| p.last_output.elapsed() < BUSY) || self.wins.iter().any(|w| w.fx.current().is_some())
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut due: Option<Instant> = None;
        let mut at = |t: Instant| due = Some(due.map_or(t, |d| d.min(t)));
        for w in &self.wins {
            if let Some(t) = w.toast.deadline() {
                at(t);
            }
        }
        for t in &self.typed {
            at((t.since + TYPE_QUIET).max(now + Duration::from_millis(50)).min(t.since + TYPE_LATEST));
        }
        for p in &self.panes {
            if let Some(r) = &p.run {
                at(r.last + RUN_QUIET);
            }
            if p.term.modes.sync {
                at(now + Duration::from_millis(50));
            }
            if p.has_pending() {
                at(now + Duration::from_millis(10));
            }
            if let Some(t) = p.paused_until {
                at(t);
            }
            // The last output of a burst is painted once the pacing ends.
            if p.last_output.elapsed() < BUSY {
                at(p.last_output + BUSY);
            }
        }
        // Rounded up to the next millisecond: the loop's poll counts whole
        // milliseconds, and a timeout cut to 0 would spin until the time comes.
        due.map(|t| {
            let d = t.saturating_duration_since(now);
            match d.subsec_nanos() % 1_000_000 {
                0 => d,
                r => d + Duration::from_nanos(1_000_000 - r as u64),
            }
        })
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        let mut v = Vec::with_capacity(self.panes.len() + 2);
        if let Some(c) = &self.clip {
            v.push(c.fd());
            v.extend(c.paste_fd());
        }
        let now = Instant::now();
        let mut polled = self.polled.borrow_mut();
        polled.clear();
        for p in &self.panes {
            if let (true, Some(pty)) = (p.polled(now), &p.pty) {
                v.push(pty.fd());
                polled.push(p.id);
            }
        }
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        let mut base = 0;
        if let Some(c) = self.clip.as_mut() {
            let has_paste = c.paste_fd().is_some();
            if index == 0 {
                c.dispatch();
                return;
            }
            if has_paste && index == 1 {
                if let Some(text) = c.paste_ready() {
                    if let Some(p) = self.paste_to.take() {
                        self.paste_text(p, &text);
                    }
                }
                return;
            }
            base = 1 + has_paste as usize;
        }
        // The pane of the k-th PTY handed out (it may have closed since).
        let Some(id) = index.checked_sub(base).and_then(|k| self.polled.borrow().get(k).copied()) else { return };
        if let Some(i) = self.panes.iter().position(|p| p.id == id) {
            self.pane_ready(cx, i);
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.apply_look(cx);
    }

    fn window_menu(&self, id: Id) -> Vec<lite_ui::chrome::MenuEntry> {
        let Some(wi) = self.win(id) else { return Vec::new() };
        let w = &self.wins[wi];
        let mut v = lite_ui::chrome::from_menu(&input::menu_entries(self, wi, None, false));
        v.extend(w.tabs.iter().enumerate().map(|(i, tab)| lite_ui::chrome::MenuEntry::section(act::TAB + i as u32, self.tab_label(tab), None, i == w.active)));
        v.into_iter().map(|e| { let spot = input::menu_spot(e.id, &self.settings.font_size.to_string()); e.at(spot) }).collect()
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, id: Id, action: u32) {
        let Some(wi) = self.win(id) else { return };
        if action >= act::TAB {
            let i = (action - act::TAB) as usize;
            if i < self.wins[wi].tabs.len() {
                self.wins[wi].active = i;
                self.relayout(cx, wi);
            }
            return;
        }
        input::menu_action(self, cx, wi, action, None);
    }
}

const USAGE: &str = "usage: lite-terminal [--working-directory DIR] [-e COMMAND [ARGS...]]\n       lite-terminal --mcp | --widgets";

/// `lite-terminal [--working-directory DIR] [-e command…]`, or one message
/// (as `lite_core::bus::send_or_start` starts an app).
fn parse_args(args: &[String]) -> Result<String, String> {
    const VERBS: [&str; 6] = ["run", "window", "show", "find", "pane", "widget-edit"];
    if let [one] = args {
        let verb = one.split(' ').next().unwrap_or("");
        if VERBS.contains(&verb) {
            return Ok(one.clone());
        }
    }
    let mut cwd: Option<String> = None;
    let mut command: Option<Vec<String>> = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-e" | "--command" | "-x" => {
                command = Some(args[i + 1..].to_vec()).filter(|c| !c.is_empty());
                break;
            }
            "-d" | "--working-directory" | "--dir" => {
                cwd = args.get(i + 1).cloned();
                i += 1;
            }
            "-h" | "--help" => return Err(USAGE.into()),
            _ if a.starts_with("--working-directory=") => cwd = Some(a["--working-directory=".len()..].to_string()),
            _ => return Err(format!("{APP}: unknown argument {a}\n{USAGE}")),
        }
        i += 1;
    }
    // Relative to where it was asked, not to the running instance.
    let cwd = cwd.map(|d| std::fs::canonicalize(&d).map(|p| p.to_string_lossy().into_owned()).unwrap_or(d));
    if cwd.is_none() && command.is_none() {
        return Ok("window".into());
    }
    Ok(format!("window {}", json!({ "cwd": cwd, "command": command })))
}

fn main() {
    // `lite-terminal --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    lite_core::theme::init();
    theme::register(render::THEME);
    i18n::load(APP, include_str!("../i18n/en.json"));
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--widgets") {
        return widget::run();
    }
    let msg = match parse_args(&args) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    // A running Terminal opens the window: one process for every window.
    if app::send(APP, &msg) {
        return;
    }
    app::run(APP, |cx: &mut Cx<Main>| {
        let mut me = Main::new();
        me.clip = Clipboard::connect();
        me.command(cx, &msg);
        if me.wins.is_empty() && !msg.starts_with("widget-edit") {
            me.open_window(cx, Start::default());
        }
        me
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Result<String, String> {
        parse_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn parses_the_command_line() {
        assert_eq!(args(&[]).unwrap(), "window");
        assert_eq!(args(&["run {\"command\":\"ls\"}"]).unwrap(), "run {\"command\":\"ls\"}");
        let m = args(&["-e", "htop", "-d"]).unwrap();
        let v: Value = serde_json::from_str(m.strip_prefix("window ").unwrap()).unwrap();
        assert_eq!(v["command"], json!(["htop", "-d"]));
        assert!(args(&["--working-directory", "/"]).unwrap().contains("\"cwd\":\"/\""));
        assert!(args(&["--bogus"]).is_err());
    }

    #[test]
    fn starts_from_messages() {
        let s = start_from(&json!({ "cwd": "/tmp", "command": ["vim", "x"] }));
        assert_eq!(s.cwd, Some(PathBuf::from("/tmp")));
        assert_eq!(s.command, Some(vec!["vim".to_string(), "x".to_string()]));
        assert_eq!(start_from(&Value::Null), Start::default());
        assert!(start_from(&json!({ "command": [] })).command.is_none());
    }
}
