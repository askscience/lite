//! Everything that opens over the page: the address bar's suggestions, the
//! browser menu, the page's right-click menu, the panels (history, bookmarks,
//! downloads, passwords, tabs, import) and the link preview.
//!
//! Each is a real Wayland popup the shell places over the window (the page is
//! a native surface under it, so nothing of the page is pictured). The popup
//! is painted in window coordinates, shifted to its own place; its pointer
//! events come back in window coordinates too.

use lite_browser_core::target::{normalize_input, Target};
use lite_browser_core::{bookmarks, downloads, history, import, settings, suggest, vault, USER};
use lite_ui::chrome::{MenuEntry, Spot, Title};
use lite_ui::geom::{inflate, inside};
use lite_ui::button::{Button, ButtonKind, IconButton};
use lite_ui::color::fade;
use lite_ui::keys::code;
use lite_ui::menu::{Click, ContextMenu, Entry, Item};
use lite_ui::text::baseline;
use lite_ui::{data, glass, i18n, icon, parts, theme, Canvas, Key, Weight, R};
use serde_json::Value as Json;

use crate::bar::{self, Hit};
use crate::ffi::{self, a};
use crate::state::Browser;
use crate::worker::VaultDone;

/// Where the tabs' rows in the top bar's menus start.
const TAB: u32 = 1 << 16;

/// Room around a popup's card for its shadow.
const MARGIN: f32 = 14.0;
const PANEL_W: f32 = 360.0;
/// A panel: its padding, its corners, the line of its title, a row of one line and of two.
const PAD: f32 = 10.0;
const RADIUS: f32 = 18.0;
const TITLE_H: f32 = 40.0;
const ROW_ONE: f32 = 42.0;
const ROW_TWO: f32 = 54.0;
const NOTE_LINE: f32 = 18.0;
const ROW_ICON: f32 = 17.0;
const ROW_BUTTON: f32 = 28.0;
/// The field and the button of a panel that asks for something.
const ASK_H: f32 = 94.0;

pub enum Popup {
    Suggest,
    Menu { menu: ContextMenu, page: Option<PageMenu> },
    Panel(Panel),
}

/// What a page's right-click menu was opened on.
pub struct PageMenu {
    pub link: String,
    pub selection: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PanelKind {
    History,
    Bookmarks,
    Downloads,
    Passwords,
    Tabs,
    Import,
    /// Asks for the address of a new bookmark.
    AddBookmark,
}

pub enum RowAct {
    Url(String),
    Tab(usize),
    Download(u32),
    Login(String),
    Import(usize),
    SaveLogin,
}

pub struct PanelRow {
    pub icon: &'static str,
    pub title: String,
    pub sub: Option<String>,
    pub value: Option<String>,
    pub buttons: Vec<&'static str>,
    pub act: RowAct,
    pub selected: bool,
}

pub struct Panel {
    pub kind: PanelKind,
    pub rect: R,
    pub rows: Vec<PanelRow>,
    pub scroll: lite_ui::scroll::Scroll,
    pub note: Option<String>,
    note_lines: Vec<(usize, usize)>,
    pub head_button: Option<&'static str>,
    /// The vault is locked: the panel asks for the password.
    pub locked: bool,
}

// Menu item ids.
const NEW_TAB: u32 = 1;
const NEW_INCOGNITO: u32 = 2;
const HISTORY: u32 = 3;
const BOOKMARKS: u32 = 4;
const DOWNLOADS: u32 = 5;
const PASSWORDS: u32 = 6;
const FIND: u32 = 7;
const ZOOM_IN: u32 = 8;
const ZOOM_OUT: u32 = 9;
const ZOOM_RESET: u32 = 10;
const PRINT: u32 = 11;
const ADBLOCK: u32 = 12;
const NEWS: u32 = 13;
const DRM: u32 = 14;
const IMPORT: u32 = 15;
const COPY_ADDRESS: u32 = 16;
const PASTE_GO: u32 = 17;
const FORWARD: u32 = 18;
const RELOAD: u32 = 19;
const BOOKMARK: u32 = 20;
const HOME: u32 = 21;
const TABS: u32 = 22;
const ENGINE: u32 = 100;
// The page menu.
const P_BACK: u32 = 200;
const P_FORWARD: u32 = 201;
const P_RELOAD: u32 = 202;
const P_COPY: u32 = 203;
const P_CUT: u32 = 204;
const P_PASTE: u32 = 205;
const P_SELECT_ALL: u32 = 206;
const P_OPEN_LINK: u32 = 207;
const P_COPY_LINK: u32 = 208;
const P_SAVE_LINK: u32 = 209;
const P_SEARCH: u32 = 210;

fn t(k: &str) -> String {
    i18n::t(k).to_string()
}

fn col(k: &str) -> lite_ui::tiny_skia::Color {
    theme::current().color(k)
}

/// The popup's kind for the shell and its surface's rectangle (window coordinates).
pub fn area(b: &Browser, p: &Popup) -> (i32, R) {
    match p {
        Popup::Suggest => {
            let r = b.suggest.as_ref().map(|s| s.ac.area()).unwrap_or_default();
            (ffi::P_LIST, inflate(r, MARGIN))
        }
        Popup::Menu { menu, .. } => (ffi::P_MENU, menu_area(menu)),
        Popup::Panel(panel) => (ffi::P_MENU, inflate(panel.rect, MARGIN)),
    }
}

/// A menu's surface: room for a submenu at either side.
fn menu_area(m: &ContextMenu) -> R {
    let r = m.area();
    inflate(r, MARGIN)
}

// ---------------------------------------------------------------- menus

/// Opens the menu of `button`: More has what is done with pages, the gear the browser's
/// choices. A narrow window has only the gear, with both.
pub fn open_menu(b: &mut Browser, button: Hit, anchor: R) {
    let compact = b.compact();
    let mut e = Vec::new();
    if compact || button == Hit::Menu {
        page_entries(b, compact, &mut e);
    }
    if compact {
        e.push(Entry::Separator);
    }
    if compact || button == Hit::Settings {
        choice_entries(b, &mut e);
    }
    let menu = ContextMenu::open(&b.text, e, anchor, (b.w, b.h));
    b.close_popup();
    b.open_popup(Popup::Menu { menu, page: None });
}

fn page_entries(b: &Browser, compact: bool, e: &mut Vec<Entry>) {
    let home = b.tab().is_none_or(|t| t.is_home());
    let zoom = b.tab().map(|t| t.zoom).unwrap_or(100);
    e.push(Entry::Item(Item::new(NEW_TAB, t("plugin.browser.tabs.newTab"), "ui/plus")));
    e.push(Entry::Item(Item::new(NEW_INCOGNITO, t("plugin.browser.tabs.newIncognito"), "ui/incognito")));
    if compact {
        e.push(Entry::Item(Item::new(TABS, t("plugin.browser.tabs.label"), "ui/layers")));
    }
    e.push(Entry::Separator);
    e.push(Entry::Item(Item::new(HOME, t("lite.browser.startPage"), "ui/home").disabled(home)));
    e.push(Entry::Item(Item::new(HISTORY, t("plugin.browser.history.title"), "ui/history")));
    e.push(Entry::Item(Item::new(BOOKMARKS, t("plugin.browser.bookmarks.title"), "ui/star")));
    e.push(Entry::Item(Item::new(PASSWORDS, t("plugin.browser.passwords.title"), "ui/lock")));
    if compact {
        e.push(Entry::Item(Item::new(DOWNLOADS, t("plugin.browser.downloads.title"), "ui/download")));
    }
    e.push(Entry::Separator);
    e.push(Entry::Item(Item::new(FIND, t("plugin.browser.find.title"), "ui/search").disabled(home)));
    e.push(Entry::Submenu(
        Item::new(0, i18n::tf("plugin.browser.zoom.level", &[("level", &zoom.to_string())]), "ui/zoom-in").disabled(home),
        vec![
            Entry::Item(Item::new(ZOOM_IN, t("plugin.browser.zoom.in"), "ui/plus")),
            Entry::Item(Item::new(ZOOM_OUT, t("plugin.browser.zoom.out"), "ui/minus")),
            Entry::Item(Item::new(ZOOM_RESET, t("plugin.browser.zoom.reset"), "ui/refresh")),
        ],
    ));
    e.push(Entry::Item(Item::new(PRINT, t("plugin.browser.print.menu"), "ui/printer").disabled(home)));
    e.push(Entry::Item(Item::new(COPY_ADDRESS, t("plugin.browser.ctx.copyAddress"), "ui/copy").disabled(home)));
    e.push(Entry::Item(Item::new(PASTE_GO, t("plugin.browser.ctx.pasteAndGo"), "ui/clipboard")));
}

fn choice_entries(b: &Browser, e: &mut Vec<Entry>) {
    let engines: Vec<Entry> = settings::SEARCH_ENGINES
        .iter()
        .enumerate()
        .map(|(i, name)| Entry::Item(Item::new(ENGINE + i as u32, engine_name(name), "ui/search").checked(b.settings.search_engine == *name)))
        .collect();
    e.push(Entry::Submenu(Item::new(0, t("plugin.browser.menu.searchEngine"), "ui/search"), engines));
    e.push(Entry::Item(Item::new(ADBLOCK, t("plugin.browser.shield.label"), "ui/shield").checked(b.settings.adblock)));
    e.push(Entry::Item(Item::new(NEWS, t("plugin.browser.menu.news"), "ui/globe").checked(b.settings.news)));
    e.push(Entry::Item(Item::new(DRM, t("plugin.browser.menu.drm"), "ui/play").checked(crate::drm_enabled())));
    e.push(Entry::Item(Item::new(IMPORT, t("plugin.browser.import.menu"), "ui/folder-open")));
}

/// The menus in the top bar: what the browser menu and the shortcuts do, and the
/// open tabs (after `TAB`).
pub fn bar_menu(b: &Browser) -> Vec<MenuEntry> {
    use Title::{App, Edit, File, Go, Tools, View};
    let at = Spot::new;
    let row = |id, key: &'static str, icon| MenuEntry::action(id, t(key), Some(icon));
    let home = b.tab().is_none_or(|t| t.is_home());
    let zoom = b.tab().map(|t| t.zoom).unwrap_or(100);
    let (back, fwd) = b.tab().map(|t| (t.back, t.forward)).unwrap_or_default();
    let zoomed = || at(View).sub(&i18n::tf("plugin.browser.zoom.level", &[("level", &zoom.to_string())]));
    let mark = if b.is_bookmarked() { "plugin.browser.bookmarks.remove" } else { "plugin.browser.bookmarks.add" };
    let mut v = vec![
        row(ADBLOCK, "plugin.browser.shield.label", "ui/shield").on(b.settings.adblock).at(at(App)),
        row(NEWS, "plugin.browser.menu.news", "ui/globe").on(b.settings.news).at(at(App)),
        row(DRM, "plugin.browser.menu.drm", "ui/play").on(crate::drm_enabled()).at(at(App)),
        row(NEW_TAB, "plugin.browser.tabs.newTab", "ui/plus").at(at(File).keys("Ctrl+T")),
        row(NEW_INCOGNITO, "plugin.browser.tabs.newIncognito", "ui/incognito").at(at(File).keys("Ctrl+Shift+N")),
        row(PRINT, "plugin.browser.print.menu", "ui/printer").disabled(home).at(at(File).keys("Ctrl+P").line()),
        row(IMPORT, "plugin.browser.import.menu", "ui/folder-open").at(at(File)),
        row(COPY_ADDRESS, "plugin.browser.ctx.copyAddress", "ui/copy").disabled(home).at(at(Edit)),
        row(PASTE_GO, "plugin.browser.ctx.pasteAndGo", "ui/clipboard").at(at(Edit)),
        row(FIND, "plugin.browser.find.title", "ui/search").disabled(home).at(at(Edit).keys("Ctrl+F").line()),
        row(RELOAD, "plugin.browser.toolbar.reload", "ui/refresh").at(at(View).keys("Ctrl+R")),
        row(ZOOM_IN, "plugin.browser.zoom.in", "ui/plus").disabled(home).at(zoomed().keys("Ctrl++")),
        row(ZOOM_OUT, "plugin.browser.zoom.out", "ui/minus").disabled(home).at(zoomed().keys("Ctrl+-")),
        row(ZOOM_RESET, "plugin.browser.zoom.reset", "ui/refresh").disabled(home).at(zoomed().keys("Ctrl+0")),
        row(P_BACK, "plugin.browser.toolbar.back", "ui/chevron-left").disabled(!back).at(at(Go).keys("Alt+←")),
        row(FORWARD, "plugin.browser.toolbar.forward", "ui/chevron-right").disabled(!fwd).at(at(Go).keys("Alt+→")),
        row(HOME, "lite.browser.startPage", "ui/home").disabled(home).at(at(Go)),
        row(HISTORY, "plugin.browser.history.title", "ui/history").at(at(Go).keys("Ctrl+H").line()),
        row(BOOKMARKS, "plugin.browser.bookmarks.title", "ui/star").at(at(Go)),
        row(BOOKMARK, mark, "ui/star").on(b.is_bookmarked()).disabled(home).at(at(Go).keys("Ctrl+D")),
        row(DOWNLOADS, "plugin.browser.downloads.title", "ui/download").at(at(Tools).keys("Ctrl+J")),
        row(PASSWORDS, "plugin.browser.passwords.title", "ui/lock").at(at(Tools)),
    ];
    for (i, name) in settings::SEARCH_ENGINES.iter().enumerate() {
        v.push(MenuEntry::action(ENGINE + i as u32, engine_name(name), None).on(b.settings.search_engine == *name).at(at(App).sub(&t("plugin.browser.menu.searchEngine"))));
    }
    for (i, tab) in b.tabs.iter().enumerate() {
        v.push(MenuEntry::section(TAB + i as u32, tab.label(), None, i == b.active).at(at(Title::Own(t("plugin.browser.tabs.label").to_string()))));
    }
    v
}

/// Runs a row of [`bar_menu`].
pub fn run_bar_menu(b: &mut Browser, id: u32) {
    if id >= TAB {
        b.activate((id - TAB) as usize);
        b.mark_chrome();
    } else {
        run_menu(b, id, None);
    }
}

fn engine_name(n: &str) -> String {
    match n {
        "duckduckgo" => "DuckDuckGo".into(),
        "brave" => "Brave Search".into(),
        "google" => "Google".into(),
        "bing" => "Bing".into(),
        o => o.into(),
    }
}

/// The page's right-click menu (the shell sends where and on what).
pub fn open_page_menu(b: &mut Browser, _id: u32, json: &str) {
    let Ok(j) = serde_json::from_str::<Json>(json) else { return };
    let x = j.get("x").and_then(Json::as_f64).unwrap_or(0.0) as f32;
    let y = j.get("y").and_then(Json::as_f64).unwrap_or(0.0) as f32;
    let link = j.get("link").and_then(Json::as_str).unwrap_or("").to_string();
    let selection = j.get("selection").and_then(Json::as_str).unwrap_or("").trim().to_string();
    let editable = j.get("editable").and_then(Json::as_bool).unwrap_or(false);
    let tab = b.tab();
    let (back, fwd) = tab.map(|t| (t.back, t.forward)).unwrap_or_default();
    let mut e = Vec::new();
    if !link.is_empty() {
        e.push(Entry::Item(Item::new(P_OPEN_LINK, t("lite.browser.openLinkTab"), "ui/plus")));
        e.push(Entry::Item(Item::new(P_COPY_LINK, t("plugin.browser.pageMenu.copyLink"), "ui/link")));
        e.push(Entry::Item(Item::new(P_SAVE_LINK, t("lite.browser.downloadLink"), "ui/download")));
        e.push(Entry::Separator);
    }
    if editable {
        e.push(Entry::Item(Item::new(P_CUT, t("plugin.browser.pageMenu.cut"), "ui/copy").disabled(selection.is_empty())));
    }
    if editable || !selection.is_empty() {
        e.push(Entry::Item(Item::new(P_COPY, t("plugin.browser.pageMenu.copy"), "ui/copy").disabled(selection.is_empty())));
    }
    if editable {
        e.push(Entry::Item(Item::new(P_PASTE, t("plugin.browser.pageMenu.paste"), "ui/clipboard")));
        e.push(Entry::Item(Item::new(P_SELECT_ALL, t("plugin.browser.pageMenu.selectAll"), "ui/select-all")));
    }
    if !selection.is_empty() {
        let short: String = selection.chars().take(30).collect();
        e.push(Entry::Item(Item::new(P_SEARCH, i18n::tf("plugin.browser.history.search", &[("query", &short)]), "ui/search")));
    }
    if !e.is_empty() && !matches!(e.last(), Some(Entry::Separator)) {
        e.push(Entry::Separator);
    }
    e.push(Entry::Item(Item::new(P_BACK, t("plugin.browser.toolbar.back"), "ui/chevron-left").disabled(!back)));
    e.push(Entry::Item(Item::new(P_FORWARD, t("plugin.browser.toolbar.forward"), "ui/chevron-right").disabled(!fwd)));
    e.push(Entry::Item(Item::new(P_RELOAD, t("plugin.browser.toolbar.reload"), "ui/refresh")));
    let menu = ContextMenu::at(&b.text, e, x, y, (b.w, b.h));
    b.close_popup();
    b.open_popup(Popup::Menu { menu, page: Some(PageMenu { link, selection }) });
}

fn run_menu(b: &mut Browser, id: u32, page: Option<PageMenu>) {
    b.close_popup();
    match id {
        NEW_TAB => b.new_tab(false),
        NEW_INCOGNITO => b.new_tab(true),
        HISTORY => b.open_panel(PanelKind::History),
        BOOKMARKS => b.open_panel(PanelKind::Bookmarks),
        DOWNLOADS => b.open_panel(PanelKind::Downloads),
        PASSWORDS => b.open_panel(PanelKind::Passwords),
        IMPORT => b.open_panel(PanelKind::Import),
        TABS => b.open_panel(PanelKind::Tabs),
        FIND => b.open_find(),
        ZOOM_IN => b.zoom(1),
        ZOOM_OUT => b.zoom(-1),
        ZOOM_RESET => b.zoom(0),
        PRINT => b.print(),
        HOME => b.go_home(),
        FORWARD => b.act(a::FORWARD),
        RELOAD => b.reload(),
        BOOKMARK => b.toggle_bookmark(),
        ADBLOCK => {
            let on = !b.settings.adblock;
            b.set_adblock(on);
        }
        NEWS => {
            b.settings.news = !b.settings.news;
            b.save_settings();
            b.load_home();
        }
        DRM => {
            let on = !crate::drm_enabled();
            lite_browser_core::widevine::set_enabled(&lite_browser_core::widevine::base_dir(), on);
            b.toast.show(t("plugin.browser.drm.nextStart"), false);
        }
        COPY_ADDRESS => {
            if let Some(t) = b.tab() {
                ffi::clip_set(&t.url);
            }
        }
        PASTE_GO => {
            let c = ffi::clip_get();
            let c = c.trim().to_string();
            if !c.is_empty() {
                b.go(&c);
            }
        }
        i if (ENGINE..ENGINE + 10).contains(&i) => {
            if let Some(name) = settings::SEARCH_ENGINES.get((i - ENGINE) as usize) {
                b.settings.search_engine = name.to_string();
                b.save_settings();
            }
        }
        P_BACK => b.act(a::BACK),
        P_FORWARD => b.act(a::FORWARD),
        P_RELOAD => b.act(a::RELOAD),
        P_COPY => b.act(a::COPY),
        P_CUT => b.act(a::CUT),
        P_PASTE => b.act(a::PASTE),
        P_SELECT_ALL => b.act(a::SELECT_ALL),
        P_OPEN_LINK => {
            if let Some(p) = page {
                b.open_url_background(&p.link);
            }
        }
        P_COPY_LINK => {
            if let Some(p) = page {
                ffi::clip_set(&p.link);
            }
        }
        P_SAVE_LINK => b.act(a::SAVE_LINK),
        P_SEARCH => {
            if let Some(p) = page {
                b.open_url(&p.selection, false);
            }
        }
        _ => {}
    }
    b.mark_chrome();
}

// ---------------------------------------------------------------- panels

fn fmt_size(bytes: f64) -> String {
    let (v, k) = if bytes >= 1e9 {
        (bytes / 1e9, "gb")
    } else if bytes >= 1e6 {
        (bytes / 1e6, "mb")
    } else if bytes >= 1e3 {
        (bytes / 1e3, "kb")
    } else {
        (bytes, "b")
    };
    let value = if k == "b" { format!("{v:.0}") } else { format!("{v:.1}") };
    i18n::tf(&format!("plugin.browser.downloads.size.{k}"), &[("value", &value)])
}

impl Panel {
    pub fn new(b: &mut Browser, kind: PanelKind) -> Panel {
        let mut p = Panel { kind, rect: (0.0, 0.0, 0.0, 0.0), rows: Vec::new(), scroll: Default::default(), note: None, note_lines: Vec::new(), head_button: None, locked: false };
        p.fill(b);
        p.place(b);
        p
    }

    fn title(&self) -> String {
        t(match self.kind {
            PanelKind::History => "plugin.browser.history.title",
            PanelKind::Bookmarks => "plugin.browser.bookmarks.title",
            PanelKind::Downloads => "plugin.browser.downloads.title",
            PanelKind::Passwords => "plugin.browser.passwords.title",
            PanelKind::Tabs => "plugin.browser.tabs.label",
            PanelKind::Import => "plugin.browser.import.title",
            PanelKind::AddBookmark => "plugin.browser.bookmarks.title",
        })
    }

    /// It has a field to fill and a button.
    fn asks(&self) -> bool {
        self.locked || self.kind == PanelKind::AddBookmark
    }

    pub fn fill(&mut self, b: &mut Browser) {
        self.rows.clear();
        self.note = None;
        self.head_button = None;
        self.locked = false;
        match self.kind {
            PanelKind::AddBookmark => b.mark_field.focused = true,
            PanelKind::History => {
                let rows = history::recent_rows(&b.ctx, USER, 200).unwrap_or_default();
                let mut seen = std::collections::HashSet::new();
                for r in rows {
                    if !seen.insert(r.url.clone()) || r.mode == "text" {
                        continue;
                    }
                    let title = match &r.query {
                        Some(q) => i18n::tf("plugin.browser.history.search", &[("query", q)]),
                        None => suggest::display(&r.url),
                    };
                    let when = chrono::NaiveDateTime::parse_from_str(r.created_at.get(..19).unwrap_or(""), "%Y-%m-%d %H:%M:%S")
                        .map(|t| t.and_utc().with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string())
                        .unwrap_or_default();
                    self.rows.push(PanelRow { icon: if r.query.is_some() { "ui/search" } else { "ui/globe" }, title, sub: Some(suggest::display(&r.url)), value: Some(when), buttons: vec![], act: RowAct::Url(r.url), selected: false });
                    if self.rows.len() >= 80 {
                        break;
                    }
                }
                if self.rows.is_empty() {
                    self.note = Some(t("plugin.browser.history.empty"));
                } else {
                    self.head_button = Some("ui/trash");
                }
            }
            PanelKind::Bookmarks => {
                b.reload_bookmarks();
                for bm in &b.bookmarks {
                    let title = bm.title.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| suggest::display(&bm.url));
                    self.rows.push(PanelRow { icon: "ui/star", title, sub: Some(suggest::display(&bm.url)), value: None, buttons: vec!["ui/trash"], act: RowAct::Url(bm.url.clone()), selected: false });
                }
                if self.rows.is_empty() {
                    self.note = Some(t("plugin.browser.bookmarks.empty"));
                }
            }
            PanelKind::Downloads => {
                for d in &b.downloads {
                    let state = d.state().to_string();
                    let name = if d.name().is_empty() { t("plugin.browser.downloads.untitled") } else { d.name().to_string() };
                    let size = if d.total() > 0.0 && state == "downloading" {
                        format!("{} / {}", fmt_size(d.received()), fmt_size(d.total()))
                    } else {
                        fmt_size(d.received().max(d.total()))
                    };
                    let state_word = i18n::t(&format!("plugin.browser.downloads.state.{state}")).to_string();
                    let buttons = match state.as_str() {
                        "downloading" => vec!["ui/close", "ui/pause"],
                        "paused" => vec!["ui/close", "ui/play"],
                        "completed" => vec!["ui/trash", "ui/folder-open"],
                        _ => vec!["ui/trash"],
                    };
                    self.rows.push(PanelRow { icon: "ui/download", title: name, sub: Some(format!("{size} \u{00b7} {state_word}")), value: None, buttons, act: RowAct::Download(d.id), selected: false });
                }
                if self.rows.is_empty() {
                    self.note = Some(t("plugin.browser.downloads.empty"));
                } else {
                    self.head_button = Some("ui/trash");
                }
            }
            PanelKind::Tabs => {
                for (i, tab) in b.tabs.iter().enumerate() {
                    let sub = if tab.is_home() { None } else { Some(suggest::display(tab.pending.as_deref().unwrap_or(&tab.url))) };
                    self.rows.push(PanelRow { icon: if tab.incognito { "ui/incognito" } else { "ui/globe" }, title: tab.label(), sub, value: None, buttons: vec!["ui/close"], act: RowAct::Tab(i), selected: i == b.active });
                }
                self.rows.push(PanelRow { icon: "ui/plus", title: t("plugin.browser.tabs.newTab"), sub: None, value: None, buttons: vec![], act: RowAct::Tab(usize::MAX), selected: false });
            }
            PanelKind::Passwords => {
                if !vault::is_unlocked(USER) {
                    self.locked = true;
                    let exists = vault::exists(&b.ctx, USER).unwrap_or(false);
                    self.note = Some(t(if exists { "plugin.browser.passwords.lockedIntro" } else { "plugin.browser.passwords.createIntro" }));
                    b.vault_field.focused = true;
                    return;
                }
                self.head_button = Some("ui/lock");
                let page = b.tab().filter(|t| !t.is_home()).map(|t| t.url.clone());
                if page.as_deref().is_some_and(|u| u.starts_with("http")) {
                    self.rows.push(PanelRow { icon: "ui/plus", title: t("plugin.browser.passwords.saveFromPage"), sub: None, value: None, buttons: vec![], act: RowAct::SaveLogin, selected: false });
                }
                let entries = vault::list(&b.ctx, USER, None).unwrap_or_default();
                let mut here: Vec<&vault::Entry> = Vec::new();
                let mut rest: Vec<&vault::Entry> = Vec::new();
                for e in &entries {
                    if page.as_deref().is_some_and(|p| vault::origin_matches(&e.origin, p)) {
                        here.push(e);
                    } else {
                        rest.push(e);
                    }
                }
                for e in here.iter().chain(rest.iter()) {
                    let user = if e.username.is_empty() { t("plugin.browser.passwords.noUsername") } else { e.username.clone() };
                    let on_page = here.iter().any(|h| h.id == e.id);
                    let buttons = if on_page { vec!["ui/copy", "ui/check"] } else { vec!["ui/copy"] };
                    self.rows.push(PanelRow { icon: "ui/lock", title: suggest::display(&e.origin), sub: Some(user), value: None, buttons, act: RowAct::Login(e.id.clone()), selected: on_page });
                }
                if entries.is_empty() {
                    self.note = Some(t("plugin.browser.passwords.empty"));
                }
            }
            PanelKind::Import => {
                if b.import_sources.is_empty() {
                    if let Some(home) = import::home() {
                        b.import_sources = import::detect(&home);
                    }
                }
                for (i, s) in b.import_sources.iter().enumerate() {
                    let what = match (s.history, s.bookmarks) {
                        (true, true) => t("plugin.browser.import.historyAndBookmarks"),
                        (true, false) => t("plugin.browser.import.historyOnly"),
                        _ => t("plugin.browser.import.bookmarksOnly"),
                    };
                    self.rows.push(PanelRow { icon: "ui/folder-open", title: format!("{} \u{00b7} {}", s.browser, s.profile), sub: Some(what), value: None, buttons: vec![], act: RowAct::Import(i), selected: false });
                }
                self.note = Some(if b.import_busy {
                    t("plugin.browser.import.working")
                } else if self.rows.is_empty() {
                    t("plugin.browser.import.noneFound")
                } else {
                    t("plugin.browser.import.thisComputer")
                });
            }
        }
    }

    fn content_height(&self) -> f32 {
        2.0 * PAD + TITLE_H + self.note_lines.len() as f32 * NOTE_LINE + if self.note.is_some() { 10.0 } else { 0.0 } + if self.asks() { ASK_H } else { 0.0 } + self.rows.iter().map(row_height).sum::<f32>()
    }

    pub fn place(&mut self, b: &Browser) {
        let w = PANEL_W.min(b.w - 16.0);
        self.note_lines.clear();
        if let Some(n) = &self.note {
            b.text.wrap(n, parts::SMALL, Weight::Regular, w - 2.0 * PAD - 2.0 * parts::ROW_PAD, &mut self.note_lines);
        }
        // Under the button it comes from, or under the cell that adds a bookmark.
        let from = if self.kind == PanelKind::Downloads && !b.compact() { Hit::Downloads } else if b.compact() { Hit::Settings } else { Hit::Menu };
        let below = bar::CHROME_H + 4.0;
        let (ax, aw, top) = if self.kind == PanelKind::AddBookmark {
            let top = b.add_at.1 + b.add_at.3 + 6.0;
            let h = self.content_height();
            // Over it where there is no room under it.
            (b.add_at.0 + (b.add_at.2 - w) / 2.0, w, if top + h > b.h - 12.0 { (b.add_at.1 - h - 6.0).max(below) } else { top })
        } else {
            let r = b.hits.iter().find(|(_, x)| *x == from).map(|(r, _)| *r).unwrap_or((b.w - 40.0, 0.0, 32.0, 0.0));
            (r.0, r.2, below)
        };
        let h = self.content_height().min(b.h - top - 12.0).max(80.0);
        self.rect = ((ax + aw - w).min(b.w - 8.0 - w).max(8.0).round(), top.round(), w, h.round());
        let over = 2.0 * PAD + TITLE_H;
        self.scroll.layout(self.content_height() - over, h - over);
    }
}

fn row_height(row: &PanelRow) -> f32 {
    if row.sub.is_some() {
        ROW_TWO
    } else {
        ROW_ONE
    }
}

pub fn refresh_panel(b: &mut Browser) {
    if !matches!(b.popup, Some(Popup::Panel(_))) {
        return;
    }
    let Some(Popup::Panel(mut p)) = b.popup.take() else { return };
    p.fill(b);
    p.place(b);
    let area = inflate(p.rect, MARGIN);
    b.popup = Some(Popup::Panel(p));
    if area != b.popup_at {
        b.popup_at = area;
        b.bufs[2] = lite_ui::hosted::Hosted::new();
        ffi::popup(ffi::P_MENU, Some(area));
    }
    b.mark_popup();
}

fn paint_panel(b: &mut Browser, cv: &mut Canvas) {
    let Some(Popup::Panel(p)) = b.popup.as_ref() else { return };
    let r = p.rect;
    let radius = theme::current().round(RADIUS);
    let (fg, muted) = (col("palette.text"), col("palette.muted"));
    glass::card(cv, glass::Kind::Menu, r, radius, col("control.menu"));
    let (x, w) = (r.0 + PAD, r.2 - 2.0 * PAD);
    let mut y = r.1 + PAD;
    let mut hits: Vec<(R, Hit)> = Vec::new();
    let end = x + w - parts::ROW_PAD;
    b.text.draw_fit(cv, &p.title(), x + parts::ROW_PAD, baseline(y, TITLE_H, 16.0), 16.0, Weight::Bold, fg, w - 2.0 * parts::ROW_PAD - 34.0);
    if let Some(icon) = p.head_button {
        let br = (end - 26.0, y + 4.0, 32.0, 32.0);
        IconButton::new(icon).size(17.0).paint(cv, br, b.fx.get(Hit::HeadButton));
        hits.push((br, Hit::HeadButton));
    }
    y += TITLE_H;
    let body = (r.0, y, r.2, r.1 + r.3 - PAD - y);
    let off = p.scroll.offset();
    y -= off;
    let note_y = y;
    if p.note.is_some() {
        y += p.note_lines.len() as f32 * NOTE_LINE + 10.0;
    }
    if p.asks() {
        let fr = (x + parts::ROW_PAD, y + 2.0, w - 2.0 * parts::ROW_PAD, 38.0);
        let (busy, error) = if p.locked { (b.vault_busy, &b.vault_error) } else { (false, &b.mark_error) };
        let label = if !p.locked {
            t("plugin.browser.passwords.add")
        } else if busy {
            t("plugin.browser.passwords.unlocking")
        } else {
            t(if vault::exists(&b.ctx, USER).unwrap_or(false) { "plugin.browser.passwords.unlock" } else { "plugin.browser.passwords.create" })
        };
        if p.locked {
            b.vault_field.paint(cv, &mut b.text, fr, 14.0, i18n::t("plugin.browser.passwords.loginPassword"));
        } else {
            b.mark_field.paint(cv, &mut b.text, fr, 14.0, i18n::t("plugin.browser.passwords.site"));
        }
        hits.push((fr, Hit::PanelField));
        let button = Button::new(&label, ButtonKind::Primary).disabled(busy);
        let bw = button.width(&b.text);
        let br = (fr.0 + fr.2 - bw, fr.1 + fr.3 + 10.0, bw, 36.0);
        button.paint(cv, &mut b.text, br, b.fx.get(Hit::PanelSubmit));
        hits.push((br, Hit::PanelSubmit));
        if let Some(e) = error {
            b.text.draw_fit(cv, e, fr.0, baseline(br.1, br.3, parts::SMALL), parts::SMALL, Weight::Regular, col("palette.danger"), fr.2 - bw - 12.0);
        }
        y += ASK_H;
    }
    // The rows' hit areas come from the layout, before the clipped paint (which
    // skips its closure when the damage misses the list).
    let rows_y = y;
    let buttons = |rr: R, n: usize| (0..n).map(move |k| (rr.0 + rr.2 - 6.0 - (k + 1) as f32 * (ROW_BUTTON + 2.0), rr.1 + (rr.3 - ROW_BUTTON) / 2.0, ROW_BUTTON, ROW_BUTTON));
    for (i, row) in p.rows.iter().enumerate() {
        let rr = (x, y, w, row_height(row));
        if rr.1 + rr.3 >= body.1 && rr.1 <= body.1 + body.3 {
            hits.push((rr, Hit::Row(i)));
            hits.extend(buttons(rr, row.buttons.len()).enumerate().map(|(k, r)| (r, Hit::RowButton(i, k as u8))));
        }
        y += rr.3;
    }
    let (fx, text) = (&b.fx, &mut b.text);
    lite_ui::canvas::clipped(cv, body, |cv| {
        if let Some(n) = &p.note {
            for (k, (s, e)) in p.note_lines.iter().enumerate() {
                text.draw(cv, &n[*s..*e], x + parts::ROW_PAD, baseline(note_y + k as f32 * NOTE_LINE, NOTE_LINE, parts::SMALL), parts::SMALL, Weight::Regular, muted);
            }
        }
        let mut y = rows_y;
        for (i, row) in p.rows.iter().enumerate() {
            let rr = (x, y, w, row_height(row));
            y += rr.3;
            if rr.1 + rr.3 < body.1 || rr.1 > body.1 + body.3 {
                continue;
            }
            data::row_ground(cv, rr, row.selected, fx.get(Hit::Row(i)));
            icon::draw(cv, row.icon, rr.0 + parts::ROW_PAD + ROW_ICON / 2.0, rr.1 + rr.3 / 2.0, ROW_ICON, if row.selected { theme::current().accent_ink() } else { fade(fg, 0.8) });
            let mut end = rr.0 + rr.2 - parts::ROW_PAD;
            for (k, br) in buttons(rr, row.buttons.len()).enumerate() {
                IconButton::new(row.buttons[k]).size(16.0).color(muted).paint(cv, br, fx.get(Hit::RowButton(i, k as u8)));
                end = br.0 - 4.0;
            }
            if let Some(v) = &row.value {
                end = parts::row_note(cv, text, rr, end, v) - 8.0;
            }
            let tx = rr.0 + parts::ROW_PAD + ROW_ICON + 13.0;
            parts::row_text(cv, text, rr, tx, (end - tx).max(10.0), &row.title, row.sub.as_deref().unwrap_or(""), row.selected);
        }
    });
    if p.scroll.scrolls() {
        p.scroll.paint_bar(cv, (r.0 + r.2 - 6.0, body.1, 3.0, body.3));
    }
    // Buttons first: they sit on their row.
    hits.sort_by_key(|(_, h)| matches!(h, Hit::Row(_)));
    b.popup_hits = hits;
}

fn panel_click(b: &mut Browser, h: Hit) {
    let Some(Popup::Panel(p)) = b.popup.as_ref() else { return };
    let kind = p.kind;
    match h {
        Hit::HeadButton => match kind {
            PanelKind::History => {
                let ctx = b.ctx.clone();
                let _ = b.worker.rt.block_on(history::clear(&ctx, USER));
                crate::bus_changed("history");
                refresh_panel(b);
                b.news = None;
            }
            PanelKind::Downloads => {
                downloads::clear_finished(&b.ctx, USER);
                b.downloads.retain(|d| d.active() || d.state() == "paused");
                refresh_panel(b);
            }
            PanelKind::Passwords => {
                vault::lock(USER);
                refresh_panel(b);
            }
            _ => {}
        },
        Hit::PanelSubmit => submit(b),
        Hit::Row(i) => {
            let act = match &p.rows.get(i).map(|r| &r.act) {
                Some(RowAct::Url(u)) => Some(RowAct::Url(u.clone())),
                Some(RowAct::Tab(t)) => Some(RowAct::Tab(*t)),
                Some(RowAct::Import(k)) => Some(RowAct::Import(*k)),
                Some(RowAct::SaveLogin) => Some(RowAct::SaveLogin),
                Some(RowAct::Login(id)) => Some(RowAct::Login(id.clone())),
                Some(RowAct::Download(_)) | None => None,
            };
            match act {
                Some(RowAct::Url(u)) => {
                    b.close_popup();
                    if kind == PanelKind::History || kind == PanelKind::Bookmarks {
                        b.open_url(&u, false);
                    }
                }
                Some(RowAct::Tab(t)) => {
                    b.close_popup();
                    if t == usize::MAX {
                        b.new_tab(false);
                    } else {
                        b.activate(t);
                    }
                }
                Some(RowAct::Import(k)) => {
                    if !b.import_busy {
                        if let Some(s) = b.import_sources.get(k).cloned() {
                            b.import_busy = true;
                            b.worker.import(b.ctx.clone(), s);
                            refresh_panel(b);
                        }
                    }
                }
                Some(RowAct::SaveLogin) => {
                    b.close_popup();
                    b.run_js_read_login();
                }
                Some(RowAct::Login(id)) => fill_login(b, &id),
                _ => {}
            }
        }
        Hit::RowButton(i, k) => {
            let row = p.rows.get(i);
            let icon = row.and_then(|r| r.buttons.get(k as usize)).copied().unwrap_or("");
            match (kind, row.map(|r| &r.act)) {
                (PanelKind::Bookmarks, Some(RowAct::Url(u))) => {
                    if let Some(bm) = b.bookmarks.iter().find(|x| &x.url == u) {
                        let id = bm.id.clone();
                        bookmarks::remove(&b.ctx, USER, &id);
                        crate::bus_refresh_widgets();
                        crate::bus_changed("bookmarks");
                    }
                    b.reload_bookmarks();
                    refresh_panel(b);
                    b.mark_chrome();
                }
                (PanelKind::Tabs, Some(RowAct::Tab(t))) => {
                    let t = *t;
                    b.close_tab(t);
                    if !b.tabs.is_empty() {
                        refresh_panel(b);
                    }
                }
                (PanelKind::Downloads, Some(RowAct::Download(id))) => {
                    let id = *id;
                    match icon {
                        "ui/close" => ffi::download(id, 0),
                        "ui/pause" => ffi::download(id, 1),
                        "ui/play" => ffi::download(id, 2),
                        "ui/folder-open" => {
                            if let Some(d) = b.downloads.iter().find(|d| d.id == id) {
                                crate::open_file(d.path());
                            }
                            b.close_popup();
                        }
                        _ => {
                            downloads::remove(&b.ctx, USER, &id.to_string());
                            b.downloads.retain(|d| d.id != id);
                            refresh_panel(b);
                        }
                    }
                }
                (PanelKind::Passwords, Some(RowAct::Login(id))) => {
                    let id = id.clone();
                    match icon {
                        "ui/copy" => {
                            if let Ok((_, pw)) = vault::reveal(&b.ctx, USER, &id) {
                                ffi::clip_set(&pw);
                                b.toast.show(t("plugin.browser.passwords.copied"), false);
                            }
                            b.close_popup();
                        }
                        _ => fill_login(b, &id),
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

fn fill_login(b: &mut Browser, id: &str) {
    let page = b.tab().map(|t| t.url.clone()).unwrap_or_default();
    let entries = vault::list(&b.ctx, USER, None).unwrap_or_default();
    let Some(e) = entries.iter().find(|e| e.id == id) else { return };
    if !vault::origin_matches(&e.origin, &page) {
        b.toast.show(t("plugin.browser.passwords.otherSite"), true);
        b.close_popup();
        return;
    }
    let user = e.username.clone();
    if let Ok((_, pw)) = vault::reveal(&b.ctx, USER, id) {
        b.run_js_fill(&user, &pw);
    }
    b.close_popup();
}

/// The button of a panel that asks for something.
fn submit(b: &mut Browser) {
    match &b.popup {
        Some(Popup::Panel(p)) if p.locked => submit_vault(b),
        Some(Popup::Panel(p)) if p.kind == PanelKind::AddBookmark => add_bookmark(b),
        _ => {}
    }
}

fn add_bookmark(b: &mut Browser) {
    let typed = b.mark_field.text().trim().to_string();
    let saved = match normalize_input(&typed) {
        Target::Url(url) => bookmarks::add(&b.ctx, USER, &url, None).is_some(),
        _ => false,
    };
    if !saved {
        b.mark_error = Some(t("plugin.browser.bookmarks.saveFailed"));
        b.mark_popup();
        return;
    }
    b.mark_error = None;
    b.mark_field.set("");
    b.close_popup();
    b.reload_bookmarks();
    crate::bus_refresh_widgets();
    crate::bus_changed("bookmarks");
    b.toast.show(t("plugin.browser.bookmarks.saved"), false);
    ffi::update_all(ffi::HOME);
}

fn submit_vault(b: &mut Browser) {
    if b.vault_busy {
        return;
    }
    let pw = b.vault_field.text().to_string();
    if pw.is_empty() {
        b.vault_error = Some(t("plugin.browser.passwords.needPassword"));
        b.mark_popup();
        return;
    }
    b.vault_busy = true;
    b.vault_error = None;
    b.worker.unlock(b.ctx.clone(), pw);
    b.mark_popup();
}

pub fn vault_done(b: &mut Browser, v: VaultDone) {
    let VaultDone::Unlock(r) = v;
    b.vault_busy = false;
    b.vault_field.set("");
    b.vault_error = match r {
        Ok(vault::Unlock::Unlocked) => None,
        Ok(vault::Unlock::WrongPassword) => Some(t("plugin.browser.passwords.wrong")),
        Ok(vault::Unlock::PasswordChanged) => Some(t("plugin.browser.passwords.previousLabel")),
        Ok(vault::Unlock::TooManyAttempts) => Some(t("plugin.browser.passwords.tooMany")),
        Err(_) => Some(t("plugin.browser.passwords.failed")),
    };
    refresh_panel(b);
}

/// The page's login form was read (Save from page).
pub fn login_read(b: &mut Browser, text: &str) {
    let j: Json = serde_json::from_str(text).unwrap_or(Json::Null);
    let username = j.get("username").and_then(Json::as_str).unwrap_or("").to_string();
    let password = j.get("password").and_then(Json::as_str).unwrap_or("").to_string();
    let site = j.get("origin").and_then(Json::as_str).unwrap_or("").to_string();
    if j.is_null() || j.get("found").and_then(Json::as_bool) == Some(false) {
        b.toast.show(t("plugin.browser.passwords.noForm"), true);
    } else if password.is_empty() {
        b.toast.show(t("plugin.browser.passwords.nothingTyped"), true);
    } else {
        let page = b.tab().map(|t| t.url.clone()).unwrap_or_default();
        if !vault::origin_matches(&vault::origin_of(&site).unwrap_or_default(), &page) {
            b.toast.show(t("plugin.browser.passwords.otherSite"), true);
        } else {
            let req = vault::SaveRequest { id: None, site, username, password, note: String::new() };
            let msg = match vault::save(&b.ctx, USER, &req) {
                Ok(_) => t("plugin.browser.passwords.saved"),
                Err(_) => t("plugin.browser.passwords.saveFailed"),
            };
            b.worker.share_logins(b.ctx.clone());
            b.toast.show(msg, false);
        }
    }
    b.mark_chrome();
    ffi::update_all(ffi::HOME);
}

// ---------------------------------------------------------------- paint and input

pub fn paint(b: &mut Browser, cv: &mut Canvas) {
    match b.popup.as_mut() {
        Some(Popup::Suggest) => {
            if let Some(s) = b.suggest.as_ref() {
                s.ac.paint(cv, &mut b.text);
            }
        }
        Some(Popup::Menu { menu, .. }) => menu.paint(cv, &mut b.text),
        Some(Popup::Panel(_)) => paint_panel(b, cv),
        None => {}
    }
}

fn popup_hit(b: &Browser, x: f32, y: f32) -> Option<Hit> {
    b.popup_hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
}

/// Pointer events on the popup, in window coordinates.
pub fn pointer(b: &mut Browser, kind: i32, x: f32, y: f32, button: u32) {
    match b.popup.as_mut() {
        Some(Popup::Suggest) => {
            let Some(s) = b.suggest.as_mut() else { return };
            match kind {
                ffi::MOTION | ffi::ENTER => {
                    if s.ac.pointer(x, y) {
                        b.mark_popup();
                    }
                }
                ffi::PRESS => {
                    if let Some(i) = s.ac.press(x, y) {
                        if let Some(item) = s.items.get(i).cloned() {
                            b.go(&item.value);
                        }
                    }
                }
                ffi::SCROLL => {
                    if s.ac.scroll(y) {
                        b.mark_popup();
                    }
                }
                _ => {}
            }
        }
        Some(Popup::Menu { menu, .. }) => match kind {
            ffi::MOTION | ffi::ENTER => {
                if menu.pointer(&b.text, x, y) {
                    let area = menu_area(menu);
                    if area != b.popup_at {
                        // A submenu opened beside: grow the popup to hold it.
                        b.popup_at = area;
                        b.bufs[2] = lite_ui::hosted::Hosted::new();
                        ffi::popup(ffi::P_MENU, Some(area));
                    }
                    b.mark_popup();
                }
            }
            ffi::RELEASE if button == 0x110 || button == 0x111 => match menu.click(&b.text, x, y) {
                Click::Item(id) => {
                    let page = match b.popup.as_mut() {
                        Some(Popup::Menu { page, .. }) => page.take(),
                        _ => None,
                    };
                    run_menu(b, id, page);
                }
                Click::Outside => b.close_popup(),
                Click::Inside => {
                    if let Some(Popup::Menu { menu, .. }) = b.popup.as_ref() {
                        let area = menu_area(menu);
                        if area != b.popup_at {
                            b.popup_at = area;
                            b.bufs[2] = lite_ui::hosted::Hosted::new();
                            ffi::popup(ffi::P_MENU, Some(area));
                        }
                    }
                    b.mark_popup();
                }
            },
            ffi::SCROLL => {}
            _ => {}
        },
        Some(Popup::Panel(p)) => match kind {
            ffi::MOTION | ffi::ENTER => {
                let h = popup_hit(b, x, y);
                if !b.fx.hover(h).is_empty() {
                    b.mark_popup();
                }
            }
            ffi::LEAVE => {
                if !b.fx.hover(None).is_empty() {
                    b.mark_popup();
                }
            }
            ffi::SCROLL => {
                if p.scroll.by(y) {
                    b.mark_popup();
                }
            }
            ffi::PRESS => {
                if !inside(p.rect, x, y) {
                    b.close_popup();
                    return;
                }
                let locked = p.locked;
                b.press = popup_hit(b, x, y);
                if b.press == Some(Hit::PanelField) {
                    if let Some((r, _)) = b.popup_hits.iter().find(|(_, h)| *h == Hit::PanelField).copied() {
                        let f = if locked { &mut b.vault_field } else { &mut b.mark_field };
                        f.focused = true;
                        f.click(&b.text, r, x, 14.0);
                    }
                    b.mark_popup();
                }
            }
            ffi::RELEASE => {
                let h = popup_hit(b, x, y);
                if h.is_some() && b.press.take() == h && button == 0x110 {
                    panel_click(b, h.unwrap());
                }
            }
            _ => {}
        },
        None => {}
    }
}

/// Keys while a popup has the keyboard (a menu or a panel grabs it).
pub fn key(b: &mut Browser, key: Key) -> bool {
    match b.popup.as_mut() {
        Some(Popup::Menu { .. }) => {
            if key.code == code::ESC {
                b.close_popup();
            }
            true
        }
        Some(Popup::Panel(p)) => {
            if key.code == code::ESC {
                b.close_popup();
                return true;
            }
            if p.asks() {
                if key.code == code::ENTER {
                    submit(b);
                    return true;
                }
                let f = if p.locked { &mut b.vault_field } else { &mut b.mark_field };
                if key.ctrl && key.letter == Some('v') {
                    let c = ffi::clip_get();
                    f.insert(c.trim());
                } else {
                    f.key(key);
                }
                b.mark_popup();
                return true;
            }
            match key.code {
                code::DOWN | code::PAGE_DOWN => {
                    if p.scroll.by(if key.code == code::DOWN { 40.0 } else { 200.0 }) {
                        b.mark_popup();
                    }
                }
                code::UP | code::PAGE_UP => {
                    if p.scroll.by(if key.code == code::UP { -40.0 } else { -200.0 }) {
                        b.mark_popup();
                    }
                }
                _ => {}
            }
            true
        }
        // The suggestions take no keyboard: typing stays in the address bar.
        _ => false,
    }
}

// ---------------------------------------------------------------- link preview

const STATUS_W: f32 = 380.0;

/// Shows the hovered link at the bottom left of the page: its address, and
/// its title and description once the preview is fetched.
pub fn place_status(b: &mut Browser) {
    let Some((_, p)) = &b.preview else {
        ffi::status(None);
        return;
    };
    let rich = p.as_ref().is_some_and(|p| p.title.is_some());
    let h = if rich { 76.0 } else { 34.0 };
    let w = STATUS_W.min(b.w - 24.0);
    ffi::status(Some((10.0, b.h - h - 10.0 - MARGIN, w + 2.0 * MARGIN, h + 2.0 * MARGIN)));
    ffi::update_all(ffi::STATUS);
}

pub fn paint_status(b: &mut Browser, cv: &mut Canvas) {
    let Some((url, p)) = &b.preview else { return };
    let (w, h) = (cv.width() as f32, cv.height() as f32);
    let r = (MARGIN, MARGIN, w - 2.0 * MARGIN, h - 2.0 * MARGIN);
    glass::card(cv, glass::Kind::Menu, r, theme::current().round(12.0), col("control.menu"));
    let (fg, muted) = (col("palette.text"), col("palette.muted"));
    let (x, tw) = (r.0 + 14.0, r.2 - 28.0);
    let mut line = |y: f32, s: &str, size: f32, w: Weight, c| _ = b.text.draw_fit(cv, s, x, baseline(r.1 + y, 20.0, size), size, w, c, tw);
    match p.as_ref().and_then(|p| p.title.clone().map(|t| (t, p.description.clone()))) {
        Some((title, desc)) => {
            line(8.0, &title, 14.0, Weight::Medium, fg);
            if let Some(d) = desc {
                line(28.0, &d, parts::SMALL, Weight::Regular, muted);
            }
            line(48.0, &suggest::display(url), parts::SMALL, Weight::Regular, muted);
        }
        None => line(7.0, &suggest::display(url), parts::SMALL, Weight::Regular, muted),
    }
}
