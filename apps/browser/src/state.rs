//! The browser's state: tabs, the address bar, popups, settings, downloads,
//! and what every event from the shell does to them.
//!
//! The chrome (bar.rs), the start page (home.rs) and the popups (popups.rs)
//! read and draw this state; the pages themselves are Qt WebEngine views the
//! shell owns, named by the tab id.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lite_browser_core::host::PluginCtx;
use lite_browser_core::news::HomeNews;
use lite_browser_core::preview::Preview;
use lite_browser_core::settings::Settings;
use lite_browser_core::target::{normalize_input, Target};
use lite_browser_core::{bookmarks, downloads, settings, suggest, zoom, USER};
use lite_ui::anim::Fades;
use lite_ui::autocomplete::{AcKey, Autocomplete, Suggestion};
use lite_ui::backdrop::Backdrops;
use lite_ui::feedback::Toast;
use lite_ui::hosted::Hosted;
use lite_ui::keys::code;
use lite_ui::scroll::Scroll;
use lite_ui::tabs::OpenPages;
use lite_ui::textarea::{TaEvent, TaStyle, TextArea};
use lite_ui::{i18n, theme, Key, Text, Tint, R};
use serde_json::Value as Json;

use crate::bar::{self, Hit};
use crate::ffi::{self, a, v};
use crate::popups::{Panel, PanelKind, Popup};
use crate::worker::{Done, Worker};

/// What the shell delivered.
pub enum Event {
    Pointer { surface: i32, kind: i32, x: f32, y: f32, button: u32 },
    Key { surface: i32, key: Key },
    Focus { surface: i32, on: bool },
    Resize { w: f32, h: f32, scale: f32, framed: bool },
    View { id: u32, kind: i32, text: String, num: f64 },
    Download(String),
    Js { token: u64, text: String },
    Fd(i32),
    Tick,
    Closing,
    Started,
}

/// The descriptors the shell watches for us.
pub const FD_WORKER: i32 = 0;
pub const FD_BUS: i32 = 1;
pub const FD_THEME: i32 = 2;
pub const FD_WALLPAPER: i32 = 3;
pub const FD_PICTURES: i32 = 4;

pub struct Tab {
    pub id: u32,
    /// The page's address; empty on the start page.
    pub url: String,
    pub title: String,
    pub incognito: bool,
    /// The shell has a page view for this tab.
    pub view: bool,
    pub loading: bool,
    pub progress: f32,
    pub back: bool,
    pub forward: bool,
    /// Percent, remembered per site.
    pub zoom: i64,
    pub icon: Option<lite_ui::tiny_skia::Pixmap>,
    /// The color the site gives itself, and the one of its icon.
    site_tint: Option<Tint>,
    icon_tint: Option<Tint>,
    /// The page was asked for its color and has not answered yet.
    asked: bool,
    pub audio: bool,
    /// An address to load when the tab is first shown (a restored session).
    pub pending: Option<String>,
    /// What the address bar navigated to, so the history row keeps the typed
    /// search phrase.
    pub typed: Option<(String, Option<String>)>,
    pub crashed: bool,
    /// The page is frozen (hidden for a while).
    pub frozen: bool,
    pub hidden_at: Option<Instant>,
    /// The last address the history recorded for this tab.
    pub recorded: String,
}

impl Tab {
    fn new(id: u32, incognito: bool) -> Tab {
        Tab {
            id,
            url: String::new(),
            title: String::new(),
            incognito,
            view: false,
            loading: false,
            progress: 0.0,
            back: false,
            forward: false,
            zoom: 100,
            icon: None,
            site_tint: None,
            icon_tint: None,
            asked: false,
            audio: false,
            pending: None,
            typed: None,
            crashed: false,
            frozen: false,
            hidden_at: None,
            recorded: String::new(),
        }
    }

    pub fn is_home(&self) -> bool {
        self.url.is_empty() && self.pending.is_none()
    }

    /// What the tab strip shows.
    pub fn label(&self) -> String {
        if self.is_home() {
            return i18n::t("lite.browser.startPage").to_string();
        }
        if !self.title.trim().is_empty() {
            return self.title.clone();
        }
        let u = self.pending.as_deref().unwrap_or(&self.url);
        suggest::display(u)
    }
}

/// One download, as the shell reports it.
#[derive(Clone, Debug)]
pub struct Download {
    pub id: u32,
    pub json: Json,
}

impl Download {
    pub fn state(&self) -> &str {
        self.json.get("state").and_then(Json::as_str).unwrap_or("")
    }
    pub fn name(&self) -> &str {
        self.json.get("file_name").and_then(Json::as_str).unwrap_or("")
    }
    pub fn path(&self) -> &str {
        self.json.get("file_path").and_then(Json::as_str).unwrap_or("")
    }
    pub fn received(&self) -> f64 {
        self.json.get("received").and_then(Json::as_f64).unwrap_or(0.0)
    }
    pub fn total(&self) -> f64 {
        self.json.get("total").and_then(Json::as_f64).unwrap_or(0.0)
    }
    pub fn active(&self) -> bool {
        matches!(self.state(), "downloading" | "requested")
    }
}

/// Find in page.
pub struct Find {
    pub field: TextArea,
    pub count: i32,
    pub index: i32,
}

/// What is under the address bar while the user types.
pub struct Suggest {
    pub ac: Autocomplete,
    pub items: Vec<suggest::Item>,
    /// The text the user typed (the field may hold a completion after it).
    pub typed: String,
}

pub struct Browser {
    pub ctx: Arc<PluginCtx>,
    pub data: PathBuf,
    pub downloads_dir: PathBuf,
    pub text: Text,
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    pub bufs: [Hosted; 4],
    /// The window draws its own card and shadow (no SwayFX, not full screen):
    /// the toolbar's top corners are rounded.
    pub framed: bool,
    pub tile: Option<Hosted>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    next_id: u32,
    pub address: TextArea,
    pub strip: OpenPages,
    pub fx: Fades<Hit>,
    pub hits: Vec<(R, Hit)>,
    pub home_hits: Vec<(R, Hit)>,
    pub popup_hits: Vec<(R, Hit)>,
    pub popup: Option<Popup>,
    /// Where the popup surface sits, in window coordinates.
    pub popup_at: R,
    pub suggest: Option<Suggest>,
    pub find: Option<Find>,
    pub settings: Settings,
    pub bookmarks: Vec<bookmarks::Bookmark>,
    /// Sites of the latest visits not in the bookmarks, `(host, address)`: one
    /// row on the start page.
    pub recent: Vec<(String, String)>,
    pub downloads: Vec<Download>,
    pub news: Option<HomeNews>,
    pub news_loading: bool,
    pub home_scroll: Scroll,
    pub home_h: f32,
    pub worker: Worker,
    /// The desktop's picture behind the time, and which it is.
    pub backs: Backdrops,
    pub wallpaper: usize,
    /// The pictures of the news, and the files they were made of.
    pub news_backs: Backdrops,
    pub news_bytes: Arc<Mutex<HashMap<String, Arc<[u8]>>>>,
    /// The tone of the window: what the tab shown gives.
    tint: Option<Tint>,
    tones: crate::tone::Watchers,
    /// The minute the start page shows.
    minute: i64,
    /// The cell that adds a bookmark (window coordinates), and its panel's field.
    pub add_at: R,
    pub mark_field: lite_ui::field::TextField,
    pub mark_error: Option<String>,
    pub toast: Toast,
    /// The link under the pointer in the page, since when, and its preview.
    pub hover_link: Option<(String, Instant)>,
    pub preview: Option<(String, Option<Preview>)>,
    pub previews: HashMap<String, Option<Preview>>,
    pub page_fullscreen: bool,
    pub minimal: bool,
    pub filter_rules: usize,
    bus: Option<std::os::unix::net::UnixDatagram>,
    /// Who follows the menus (the top bar, the Touch Bar), what each was sent last, and
    /// whether something changed since.
    menu_to: Vec<(String, String)>,
    menu_dirty: bool,
    theme: Option<lite_ui::theme::Watcher>,
    /// The chrome had the keyboard (the address bar or the find field).
    pub chrome_focus: bool,
    /// The pointer is pressed on the address bar (drag selects).
    pub addr_drag: bool,
    pub press: Option<Hit>,
    dirty_session: bool,
    js_next: u64,
    js_wait: HashMap<u64, JsFor>,
    /// URLs to open once the window is up (command line, messages before start).
    pub startup: Vec<String>,
    pub vault_field: lite_ui::field::TextField,
    pub vault_error: Option<String>,
    pub vault_busy: bool,
    pub import_sources: Vec<lite_browser_core::import::Source>,
    pub import_busy: bool,
    pub warned_memory: bool,
}

enum JsFor {
    ReadLogin,
    Fill,
    /// The color a site gives itself.
    SiteColor(u32),
    /// The page's classes and ids, for its cosmetic rules.
    Cosmetic { id: u32, url: String },
}

pub const ADDRESS_SIZE: f32 = 14.0;

fn address_field() -> TextArea {
    let mut f = TextArea::new(TaStyle { size: ADDRESS_SIZE, line_h: 20.0, pad: (0.0, 8.0), single_line: true, framed: false, ..TaStyle::default() });
    f.max_len = 8192;
    f
}

impl Browser {
    pub fn new(ctx: Arc<PluginCtx>, data: PathBuf, downloads_dir: PathBuf, minimal: bool, startup: Vec<String>) -> Browser {
        let settings = settings::get(&ctx, USER);
        lite_browser_core::filter::set_enabled(settings.adblock);
        crate::page::set_filter_scripts(settings.adblock);
        let worker = Worker::new(if minimal { 1 } else { 2 });
        let bus = {
            let path = lite_ui::app::socket_path(crate::APP);
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::remove_file(&path);
            std::os::unix::net::UnixDatagram::bind(&path).ok().inspect(|s| {
                let _ = s.set_nonblocking(true);
            })
        };
        let mut secret = lite_ui::field::TextField::new("");
        secret.secret = true;
        Browser {
            ctx,
            data,
            downloads_dir,
            text: Text::new(),
            w: 1024.0,
            h: 640.0,
            scale: 1.0,
            bufs: [Hosted::new(), Hosted::new(), Hosted::new(), Hosted::new()],
            framed: false,
            tile: None,
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            address: address_field(),
            strip: OpenPages::default(),
            fx: Fades::default(),
            hits: Vec::new(),
            home_hits: Vec::new(),
            popup_hits: Vec::new(),
            popup: None,
            popup_at: (0.0, 0.0, 0.0, 0.0),
            suggest: None,
            find: None,
            settings,
            bookmarks: Vec::new(),
            recent: Vec::new(),
            downloads: Vec::new(),
            news: None,
            news_loading: false,
            home_scroll: Scroll::default(),
            home_h: 0.0,
            worker,
            backs: Backdrops::new().expect("pictures"),
            wallpaper: lite_core::Settings::load().wallpaper,
            news_backs: Backdrops::new().expect("pictures"),
            news_bytes: Default::default(),
            tint: None,
            tones: Default::default(),
            minute: 0,
            add_at: R::default(),
            mark_field: lite_ui::field::TextField::new(""),
            mark_error: None,
            toast: Toast::default(),
            hover_link: None,
            preview: None,
            previews: HashMap::new(),
            page_fullscreen: false,
            minimal,
            filter_rules: 0,
            bus,
            menu_to: Vec::new(),
            menu_dirty: false,
            theme: lite_ui::theme::Watcher::new(),
            chrome_focus: false,
            addr_drag: false,
            press: None,
            dirty_session: false,
            js_next: 1,
            js_wait: HashMap::new(),
            startup,
            vault_field: secret,
            vault_error: None,
            vault_busy: false,
            import_sources: Vec::new(),
            import_busy: false,
            warned_memory: false,
        }
    }

    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    fn index_of(&self, id: u32) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    pub fn compact(&self) -> bool {
        self.w <= lite_ui::chrome::NARROW
    }

    // ---------------------------------------------------------------- events

    pub fn event(&mut self, ev: Event) {
        match ev {
            Event::Started => self.started(),
            Event::Resize { w, h, scale, framed } => {
                let changed = (w, h, scale, framed) != (self.w, self.h, self.scale, self.framed);
                self.framed = framed;
                self.w = w;
                self.h = h;
                self.scale = scale;
                self.page_fullscreen = self.page_fullscreen && ffi::is_fullscreen();
                if changed {
                    self.relayout();
                    self.close_popup();
                }
            }
            Event::Pointer { surface, kind, x, y, button } => match surface {
                ffi::CHROME => bar::pointer(self, kind, x, y, button),
                ffi::HOME => crate::home::pointer(self, kind, x, y, button),
                ffi::POPUP => crate::popups::pointer(self, kind, x + self.popup_at.0, y + self.popup_at.1, button),
                _ => {}
            },
            Event::Key { surface, key } => {
                if surface == ffi::POPUP && crate::popups::key(self, key) {
                    return;
                }
                if !bar::key(self, key) {
                    self.page_key(key);
                }
            }
            Event::Focus { surface, on } => match surface {
                ffi::CHROME => {
                    self.chrome_focus = on;
                    if !on && !matches!(self.popup, Some(Popup::Suggest)) {
                        self.blur_address();
                    }
                    self.mark_chrome();
                }
                ffi::POPUP if !on => {
                    // Qt closed the menu (a click outside it).
                    self.popup = None;
                    self.popup_hits.clear();
                    self.mark_chrome();
                }
                _ => {}
            },
            Event::View { id, kind, text, num } => self.view_event(id, kind, text, num),
            Event::Download(json) => self.download_event(&json),
            Event::Js { token, text } => self.js_result(token, &text),
            Event::Fd(i) => self.fd_ready(i),
            Event::Tick => {}
            Event::Closing => self.save_session(),
        }
    }

    /// After every burst of events: timers for what is still moving.
    pub fn after_event(&mut self) {
        self.follow_menu();
        self.follow_tint();
        let now = Instant::now();
        let mut wake: Option<Duration> = None;
        let mut soon = |d: Duration| wake = Some(wake.map_or(d, |w| w.min(d)));
        if self.tab().is_some_and(|t| t.is_home()) {
            // The start page shows the time.
            use chrono::Timelike;
            let time = chrono::Local::now();
            let minute = time.timestamp() / 60;
            if std::mem::replace(&mut self.minute, minute) != minute {
                ffi::update(ffi::HOME, crate::home::clock_rect(self));
            }
            soon(Duration::from_millis(60_050 - (time.second() as u64 * 1000 + time.timestamp_subsec_millis() as u64).min(60_000)));
        }
        for k in self.fx.running() {
            self.mark_hit(k);
            soon(Duration::from_millis(16));
        }
        if self.home_scroll.running() {
            ffi::update_all(ffi::HOME);
            soon(Duration::from_millis(16));
        }
        if self.toast.expire(now) {
            ffi::update_all(ffi::HOME);
            self.mark_chrome();
        }
        if let Some(t) = self.toast.deadline() {
            soon(t.saturating_duration_since(now));
        }
        if self.tabs.iter().any(|t| t.loading) {
            soon(Duration::from_millis(250));
        }
        // A link hovered long enough shows its preview.
        if let Some((url, since)) = self.hover_link.clone() {
            let wait = Duration::from_millis(600);
            let at = since + wait;
            if now >= at {
                if self.preview.as_ref().map(|p| &p.0) != Some(&url) {
                    self.show_preview(&url);
                }
            } else {
                soon(at - now);
            }
        }
        // Hidden pages are frozen after a minute, so they use no CPU; on a
        // small machine they are discarded after five (reloaded when shown).
        let mut next_freeze: Option<Duration> = None;
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if i == self.active || !t.view || t.audio {
                continue;
            }
            let Some(at) = t.hidden_at else { continue };
            let age = now.saturating_duration_since(at);
            let freeze = Duration::from_secs(60);
            if !t.frozen && age >= freeze {
                ffi::view_state(t.id, 1);
                t.frozen = true;
            }
            let discard = Duration::from_secs(300);
            if self.minimal && t.frozen && age >= discard {
                ffi::view_state(t.id, 2);
                t.hidden_at = None;
            }
            let left = if !t.frozen { freeze.saturating_sub(age) } else if self.minimal { discard.saturating_sub(age) } else { continue };
            next_freeze = Some(next_freeze.map_or(left, |n| n.min(left)));
        }
        if let Some(d) = next_freeze {
            soon(d + Duration::from_millis(50));
        }
        if self.dirty_session {
            self.dirty_session = false;
            self.save_session();
        }
        ffi::timer(wake.map_or(-1, |d| d.as_millis().min(i32::MAX as u128) as i32));
    }

    fn started(&mut self) {
        ffi::watch_fd(self.worker.fd(), FD_WORKER);
        if let Some(b) = &self.bus {
            use std::os::fd::AsRawFd;
            ffi::watch_fd(b.as_raw_fd(), FD_BUS);
        }
        if let Some(t) = &self.theme {
            use std::os::fd::{AsFd, AsRawFd};
            ffi::watch_fd(t.fd().as_fd().as_raw_fd(), FD_THEME);
        }
        {
            use std::os::fd::AsRawFd;
            ffi::watch_fd(self.backs.fd().as_raw_fd(), FD_WALLPAPER);
            ffi::watch_fd(self.news_backs.fd().as_raw_fd(), FD_PICTURES);
        }
        // The cached engine loads before the first page (a quarter second in a
        // release build), so no page starts unfiltered; the lists are fetched
        // and compiled on the worker only when there is no cache or it is old.
        let dir = lite_browser_core::filter::cache_dir(&self.data);
        match lite_browser_core::filter::from_cache(&lite_browser_core::filter::config_for(&dir)) {
            Some(f) => {
                self.filter_rules = f.rule_count();
                lite_browser_core::filter::install(f);
                let age = std::fs::metadata(dir.join("engine.json")).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
                if age.is_some_and(|a| a > std::time::Duration::from_secs(4 * 86_400)) {
                    self.worker.filter(dir, true);
                }
            }
            None => self.worker.filter(dir, false),
        }
        if crate::drm_enabled() {
            self.worker.widevine();
        }
        self.reload_bookmarks();
        self.downloads = downloads::list(&self.ctx, USER, 50)
            .into_iter()
            .filter_map(|j| Some(Download { id: j.get("id")?.as_str()?.parse().ok()?, json: j }))
            .map(|mut d| {
                // A download that was running when the browser closed did not finish.
                if d.active() {
                    d.json["state"] = Json::from("interrupted");
                }
                d
            })
            .collect();
        self.restore_session();
        let startup = std::mem::take(&mut self.startup);
        for u in startup {
            // A page already restored is shown, not opened twice.
            let same = |t: &Tab| t.pending.as_deref() == Some(u.as_str()) || t.url == u;
            match self.tabs.iter().position(same) {
                Some(i) => self.active = i,
                None => self.open_url(&u, true),
            }
        }
        if self.tabs.is_empty() {
            self.new_tab(false);
        }
        self.show_active();
        if self.minimal && !self.warned_memory {
            self.warned_memory = true;
            self.toast.show(i18n::t("lite.browser.lowMemory").to_string(), false);
        }
    }

    // ---------------------------------------------------------------- tabs

    fn alloc(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn new_tab(&mut self, incognito: bool) {
        let id = self.alloc();
        let at = (self.active + 1).min(self.tabs.len());
        self.tabs.insert(at, Tab::new(id, incognito));
        self.activate(at);
        self.focus_address();
        self.dirty_session = true;
    }

    /// A tab the page asked for (a link with a target, window.open): the
    /// shell creates its view and tells us with `CREATED`.
    pub fn new_tab_for_page(&mut self, opener: u32, url: &str, background: bool) -> u32 {
        let id = self.alloc();
        let incognito = self.index_of(opener).map(|i| self.tabs[i].incognito).unwrap_or(false);
        let mut t = Tab::new(id, incognito);
        t.url = url.to_string();
        t.view = true;
        t.loading = true;
        let at = self.index_of(opener).map(|i| i + 1).unwrap_or(self.tabs.len()).min(self.tabs.len());
        self.tabs.insert(at, t);
        if at <= self.active && !self.tabs.is_empty() && at != self.active + 1 {
            self.active += 1;
        }
        if !background {
            self.active = at;
        }
        self.dirty_session = true;
        self.relayout();
        id
    }

    pub fn activate(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        if let Some(old) = self.tabs.get_mut(self.active) {
            if self.active != i {
                old.hidden_at = Some(Instant::now());
            }
        }
        self.active = i;
        self.close_find();
        self.show_active();
        self.dirty_session = true;
    }

    /// Shows the active tab's page (or the start page) and its address.
    pub fn show_active(&mut self) {
        // Every start page opens at its top: a private one is not even as long.
        self.home_scroll.reset();
        let Some(t) = self.tabs.get_mut(self.active) else { return };
        t.hidden_at = None;
        if t.frozen {
            ffi::view_state(t.id, 0);
            t.frozen = false;
        }
        if let Some(url) = t.pending.take() {
            if !t.view {
                ffi::view_create(t.id, t.incognito);
                t.view = true;
            }
            t.url = url.clone();
            t.loading = true;
            ffi::view_load(t.id, &url);
        }
        let (id, home, url) = (t.id, t.url.is_empty(), t.url.clone());
        ffi::view_show(if home { None } else { Some(id) });
        if home {
            self.reload_recent();
            ffi::update_all(ffi::HOME);
        }
        let shown = if home { String::new() } else { url };
        self.address.set_text(&shown, &self.text);
        self.address.damage_all();
        if home {
            self.load_home();
        }
        let title = self.tab().map(|t| t.label()).unwrap_or_default();
        ffi::set_title(&format!("{title} - {}", i18n::t("lite.browser.name")));
        self.relayout();
    }

    pub fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        let t = self.tabs.remove(i);
        if t.view {
            ffi::view_close(t.id);
        }
        if self.tabs.is_empty() {
            self.save_session();
            ffi::window(ffi::W_CLOSE);
            return;
        }
        if self.active > i || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.show_active();
        self.dirty_session = true;
    }

    // ---------------------------------------------------------------- navigation

    /// Goes where the address bar's text says, in the active tab.
    pub fn go(&mut self, input: &str) {
        // A page of this computer (Files, the address bar). Never through the MCP
        // server: its addresses are normalized before they get here.
        let target = if input.starts_with("file:///") { Target::Url(input.to_string()) } else { normalize_input(input) };
        let query = match &target {
            Target::Search(q) if !q.trim().is_empty() => Some(q.trim().to_string()),
            Target::Search(_) => return,
            _ => None,
        };
        let searxng = std::env::var("SEARXNG_URL").ok();
        let url = target.into_url(searxng.as_deref(), &self.settings.search_engine);
        self.load_in_active(&url, query);
    }

    fn load_in_active(&mut self, url: &str, query: Option<String>) {
        if self.tabs.is_empty() {
            self.new_tab(false);
        }
        let t = &mut self.tabs[self.active];
        if !t.view {
            ffi::view_create(t.id, t.incognito);
            t.view = true;
        }
        t.url = url.to_string();
        t.typed = Some((url.to_string(), query));
        t.loading = true;
        t.crashed = false;
        let id = t.id;
        ffi::view_load(id, url);
        ffi::view_show(Some(id));
        self.close_suggest();
        self.blur_address();
        self.address.set_text(url, &self.text);
        ffi::focus(true);
        self.dirty_session = true;
        self.relayout();
    }

    /// Opens `url` in a new tab, or in the active tab when it is a blank start
    /// page (LiteAura's `openInNewTab`).
    pub fn open_url(&mut self, url: &str, raise: bool) {
        let reuse = self.tab().is_some_and(|t| t.is_home() && !t.incognito);
        if !reuse {
            let id = self.alloc();
            let at = (self.active + 1).min(self.tabs.len());
            self.tabs.insert(at, Tab::new(id, false));
            self.active = at;
        }
        self.go(url);
        if raise {
            ffi::window(ffi::W_RAISE);
        }
    }

    pub fn act(&mut self, action: i32) {
        if let Some(t) = self.tab() {
            if t.view {
                ffi::view_act(t.id, action);
            }
        }
    }

    pub fn reload(&mut self) {
        let Some(t) = self.tab() else { return };
        if t.is_home() {
            self.load_home();
            return;
        }
        if t.loading {
            self.act(a::STOP);
        } else {
            self.act(a::RELOAD);
        }
    }

    pub fn go_home(&mut self) {
        let Some(t) = self.tabs.get_mut(self.active) else { return };
        if t.view {
            ffi::view_close(t.id);
        }
        let incognito = t.incognito;
        let id = t.id;
        *t = Tab::new(id, incognito);
        self.show_active();
        self.dirty_session = true;
    }

    // ---------------------------------------------------------------- address bar

    pub fn focus_address(&mut self) {
        self.address.focused = true;
        self.address.select_all(&self.text);
        self.address.damage_all();
        ffi::focus(false);
        self.chrome_focus = true;
        self.mark_chrome();
    }

    pub fn blur_address(&mut self) {
        if self.address.focused {
            self.address.focused = false;
            self.address.damage_all();
            let shown = self.tab().filter(|t| !t.is_home()).map(|t| t.url.clone()).unwrap_or_default();
            self.address.set_text(&shown, &self.text);
            self.mark_chrome();
        }
        self.close_suggest();
    }

    /// A key in the address bar.
    pub fn address_key(&mut self, key: Key) {
        if let Some(s) = self.suggest.as_mut() {
            match s.ac.key(&key) {
                AcKey::Pick(i) => {
                    if let Some(item) = s.items.get(i).cloned() {
                        self.pick_suggestion(&item);
                    }
                    return;
                }
                AcKey::Moved => {
                    // The field shows the row the arrows are on.
                    if let Some(item) = s.items.get(s.ac.active) {
                        let v = item.value.clone();
                        self.address.set_text(&v, &self.text);
                        let n = self.address.char_count();
                        self.address.set_selection_offsets(n, n, &self.text);
                    }
                    self.mark_popup();
                    self.mark_chrome();
                    return;
                }
                AcKey::Closed => {
                    self.close_suggest();
                    return;
                }
                AcKey::Ignored => {}
            }
        }
        match key.code {
            code::ENTER => {
                let t = self.address.text();
                self.go(&t);
                return;
            }
            code::ESC => {
                self.blur_address();
                ffi::focus(true);
                return;
            }
            _ => {}
        }
        let before = self.address.text();
        let ev = self.address.key(key, &self.text);
        match ev {
            TaEvent::Copy(s) | TaEvent::Cut(s) => ffi::clip_set(&s),
            TaEvent::Paste => {
                let clip = ffi::clip_get();
                let line = clip.replace(['\n', '\r'], " ");
                self.address.insert(line.trim(), &self.text);
            }
            _ => {}
        }
        let after = self.address.text();
        if after != before {
            // Typing a letter completes; deleting or pasting never does.
            let typed_char = key.text().is_some() && after.chars().count() > before.chars().count();
            self.update_suggestions(typed_char);
        }
        self.mark_chrome();
    }

    /// Asks the history and bookmarks for suggestions (a few SQLite reads:
    /// fast enough on the netbook to run as the user types).
    pub fn update_suggestions(&mut self, complete: bool) {
        let (sel_a, sel_b) = self.address.selection_offsets();
        let full = self.address.text();
        // What was typed: the text before a selected completion tail.
        let typed: String = if sel_a != sel_b && sel_b.max(sel_a) == full.chars().count() { full.chars().take(sel_a.min(sel_b)).collect() } else { full.clone() };
        if typed.trim().is_empty() {
            self.close_suggest();
            return;
        }
        let s = suggest::suggest(&self.ctx, USER, &typed, 8);
        if complete {
            if let Some(c) = &s.completion {
                // Only the tail is added, so the letters keep their case.
                let tail: String = c.chars().skip(typed.chars().count()).collect();
                if c.to_lowercase().starts_with(&typed.to_lowercase()) && !tail.is_empty() {
                    let n = typed.chars().count();
                    self.address.set_text(&format!("{typed}{tail}"), &self.text);
                    self.address.set_selection_offsets(n + tail.chars().count(), n, &self.text);
                }
            }
        }
        let rows: Vec<Suggestion> = s
            .items
            .iter()
            .map(|it| {
                let title = it.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| it.value.clone());
                Suggestion::new(&title, &it.display)
            })
            .collect();
        if rows.is_empty() {
            self.close_suggest();
            return;
        }
        let field = bar::address_rect(self);
        let sug = self.suggest.get_or_insert_with(|| Suggest { ac: Autocomplete::new(""), items: Vec::new(), typed: String::new() });
        sug.items = s.items;
        sug.typed = typed;
        sug.ac.set(rows);
        let mut ac = std::mem::replace(&mut sug.ac, Autocomplete::new(""));
        ac.place(&self.text, field, (self.w, self.h));
        self.suggest.as_mut().unwrap().ac = ac;
        self.open_popup(Popup::Suggest);
    }

    fn pick_suggestion(&mut self, item: &suggest::Item) {
        self.go(&item.value.clone());
    }

    pub fn close_suggest(&mut self) {
        if self.suggest.take().is_some() && matches!(self.popup, Some(Popup::Suggest)) {
            self.close_popup();
        }
    }

    // ---------------------------------------------------------------- find

    pub fn open_find(&mut self) {
        if self.tab().is_none_or(|t| t.is_home()) {
            return;
        }
        if self.find.is_none() {
            let mut f = address_field();
            f.focused = true;
            self.find = Some(Find { field: f, count: 0, index: 0 });
        } else if let Some(f) = self.find.as_mut() {
            f.field.focused = true;
            f.field.select_all(&self.text);
        }
        self.blur_address();
        ffi::focus(false);
        self.relayout();
    }

    pub fn close_find(&mut self) {
        if self.find.take().is_some() {
            self.act(a::FIND_CLEAR);
            self.relayout();
            ffi::focus(true);
        }
    }

    pub fn find_step(&mut self, backwards: bool) {
        let (Some(f), Some(t)) = (self.find.as_ref(), self.tab()) else {
            self.open_find();
            return;
        };
        let q = f.field.text();
        if !q.is_empty() {
            ffi::view_find(t.id, &q, backwards);
        }
    }

    pub fn find_key(&mut self, key: Key) {
        match key.code {
            code::ESC => return self.close_find(),
            code::ENTER => return self.find_step(key.shift),
            _ => {}
        }
        let Some(f) = self.find.as_mut() else { return };
        let before = f.field.text();
        match f.field.key(key, &self.text) {
            TaEvent::Copy(s) | TaEvent::Cut(s) => ffi::clip_set(&s),
            TaEvent::Paste => {
                let c = ffi::clip_get();
                f.field.insert(c.trim(), &self.text);
            }
            _ => {}
        }
        let after = f.field.text();
        if after != before {
            if after.is_empty() {
                f.count = 0;
                f.index = 0;
                self.act(a::FIND_CLEAR);
            } else if let Some(t) = self.tab() {
                ffi::view_find(t.id, &after, false);
            }
        }
        self.mark_chrome();
    }

    // ---------------------------------------------------------------- zoom

    pub fn zoom(&mut self, dir: i32) {
        let Some(t) = self.tabs.get_mut(self.active) else { return };
        if t.is_home() {
            return;
        }
        let level = if dir == 0 { 100 } else { zoom::step(t.zoom, dir) };
        t.zoom = level;
        ffi::view_zoom(t.id, level as f64 / 100.0);
        if !t.incognito {
            if let Some(host) = zoom::host_key(&t.url) {
                zoom::set(&self.ctx, USER, &host, level);
            }
        }
        self.toast.show(i18n::tf("plugin.browser.zoom.level", &[("level", &level.to_string())]), false);
        ffi::update_all(ffi::HOME);
        self.mark_chrome();
    }

    pub fn set_zoom_level(&mut self, level: i64) {
        let Some(t) = self.tabs.get_mut(self.active) else { return };
        let level = zoom::clamp(level);
        t.zoom = level;
        ffi::view_zoom(t.id, level as f64 / 100.0);
        if let Some(host) = zoom::host_key(&t.url) {
            if !t.incognito {
                zoom::set(&self.ctx, USER, &host, level);
            }
        }
    }

    /// Every open tab takes its site's stored level again.
    pub fn apply_zoom_all(&mut self) {
        for t in self.tabs.iter_mut().filter(|t| t.view && !t.incognito) {
            if let Some(host) = zoom::host_key(&t.url) {
                let z = zoom::get(&self.ctx, USER, &host);
                if z != t.zoom {
                    t.zoom = z;
                    ffi::view_zoom(t.id, z as f64 / 100.0);
                }
            }
        }
    }

    // ---------------------------------------------------------------- page keys

    /// The browser's shortcuts, wherever the keyboard is. True when used.
    pub fn page_key(&mut self, key: Key) -> bool {
        let l = key.letter;
        if key.ctrl && !key.alt {
            match (l, key.shift) {
                (Some('l'), _) => self.focus_address(),
                (Some('t'), false) => self.new_tab(false),
                (Some('n'), true) | (Some('p'), true) => self.new_tab(true),
                (Some('w'), _) => self.close_tab(self.active),
                (Some('r'), false) => self.act(a::RELOAD),
                (Some('f'), _) => self.open_find(),
                (Some('g'), s) => self.find_step(s),
                (Some('=') | Some('+'), _) => self.zoom(1),
                (Some('-'), _) => self.zoom(-1),
                (Some('0'), _) => self.zoom(0),
                (Some('p'), false) => self.print(),
                (Some('d'), _) => self.toggle_bookmark(),
                (Some('h'), _) => self.open_panel(PanelKind::History),
                (Some('j'), _) => self.open_panel(PanelKind::Downloads),
                (Some(c @ '1'..='9'), _) => {
                    let n = c as usize - '1' as usize;
                    let i = if c == '9' { self.tabs.len().saturating_sub(1) } else { n };
                    self.activate(i.min(self.tabs.len().saturating_sub(1)));
                }
                _ if key.code == code::TAB => {
                    let n = self.tabs.len();
                    if n > 1 {
                        let i = if key.shift { (self.active + n - 1) % n } else { (self.active + 1) % n };
                        self.activate(i);
                    }
                }
                _ => return false,
            }
            return true;
        }
        if key.alt && !key.ctrl {
            match key.code {
                code::LEFT => self.act(a::BACK),
                code::RIGHT => self.act(a::FORWARD),
                _ if l == Some('d') => self.focus_address(),
                _ => return false,
            }
            return true;
        }
        match key.code {
            158 => self.act(a::BACK),
            159 => self.act(a::FORWARD),
            code::F5 => self.act(a::RELOAD),
            code::F6 => self.focus_address(),
            code::F11 => ffi::window(ffi::W_FULLSCREEN),
            code::F3 => self.find_step(key.shift),
            code::ESC if self.find.is_some() => self.close_find(),
            code::ESC if self.page_fullscreen => ffi::window(ffi::W_FULLSCREEN),
            code::ESC if self.tab().is_some_and(|t| t.loading) => self.act(a::STOP),
            _ => return false,
        }
        true
    }

    // ---------------------------------------------------------------- page events

    fn view_event(&mut self, id: u32, kind: i32, text: String, num: f64) {
        let Some(i) = self.index_of(id) else { return };
        let active = i == self.active;
        match kind {
            v::CREATED => {
                if active {
                    self.show_active();
                }
            }
            v::URL => {
                let t = &mut self.tabs[i];
                let old_host = zoom::host_key(&t.url);
                if lite_browser_core::news::host_of(&t.url) != lite_browser_core::news::host_of(&text) {
                    (t.site_tint, t.icon_tint, t.icon) = (None, None, None);
                }
                t.url = text.clone();
                let host = zoom::host_key(&text);
                if host != old_host {
                    t.zoom = match (&host, t.incognito) {
                        (Some(h), false) => zoom::get(&self.ctx, USER, h),
                        _ => 100,
                    };
                    ffi::view_zoom(id, t.zoom as f64 / 100.0);
                }
                if active && !self.address.focused {
                    self.address.set_text(&text, &self.text);
                    self.address.damage_all();
                }
                self.dirty_session = true;
                self.mark_chrome();
            }
            v::TITLE => {
                self.tabs[i].title = text;
                if active {
                    let title = self.tabs[i].label();
                    ffi::set_title(&format!("{title} - {}", i18n::t("lite.browser.name")));
                }
                self.dirty_session = true;
                self.relayout();
            }
            v::LOAD_START => {
                let t = &mut self.tabs[i];
                t.loading = true;
                t.progress = 0.0;
                t.crashed = false;
                self.mark_chrome();
            }
            v::LOAD_PROGRESS => {
                self.tabs[i].progress = (num as f32 / 100.0).clamp(0.0, 1.0);
                if active {
                    self.mark_progress();
                }
            }
            v::LOAD_DONE => {
                let ok = num > 0.0;
                let t = &mut self.tabs[i];
                t.loading = false;
                t.progress = 1.0;
                if ok && !t.incognito && t.url.starts_with("http") && t.recorded != t.url {
                    t.recorded = t.url.clone();
                    let (mode, query) = match t.typed.take() {
                        Some((u, q)) if u == t.url || q.is_some() => ("page", q),
                        _ => ("visit", None),
                    };
                    self.worker.record(self.ctx.clone(), t.url.clone(), query, mode);
                }
                if ok && !self.tabs[i].incognito && text.starts_with("http") {
                    let token = self.js_next;
                    self.js_next += 1;
                    self.js_wait.insert(token, JsFor::SiteColor(id));
                    self.tabs[i].asked = true;
                    ffi::view_js(id, crate::page::SITE_COLOR, token);
                }
                if ok && lite_browser_core::filter::enabled() && text.starts_with("http") {
                    // Site rules and the generic rules for the classes the page uses.
                    let token = self.js_next;
                    self.js_next += 1;
                    self.js_wait.insert(token, JsFor::Cosmetic { id, url: text.to_string() });
                    ffi::view_js(id, crate::page::CLASS_IDS, token);
                }
                self.mark_chrome();
            }
            v::NAV => {
                let bits = num as i32;
                let t = &mut self.tabs[i];
                t.back = bits & 1 != 0;
                t.forward = bits & 2 != 0;
                self.mark_chrome();
            }
            v::HOVER => {
                if !active {
                    return;
                }
                let incognito = self.tabs[i].incognito;
                if text.is_empty() || incognito || !text.starts_with("http") {
                    self.hover_link = None;
                    self.hide_preview();
                } else {
                    self.hover_link = Some((text, Instant::now()));
                }
            }
            v::FIND => {
                if let Some(f) = self.find.as_mut() {
                    f.count = num as i32;
                    f.index = text.parse().unwrap_or(0);
                    self.mark_chrome();
                }
            }
            v::FULLSCREEN => {
                self.page_fullscreen = num > 0.0;
                self.close_popup();
            }
            v::CLOSE => self.close_tab(i),
            v::ICON => {
                let icon = crate::page::load_icon(&text);
                self.tabs[i].icon_tint = icon.as_ref().and_then(|pm| crate::page::colored(Tint::of_picture(pm)));
                self.tabs[i].icon = icon;
                self.mark_chrome();
            }
            v::AUDIO => self.tabs[i].audio = num > 0.0,
            v::CRASH => {
                self.tabs[i].crashed = true;
                self.tabs[i].loading = false;
                if active {
                    self.toast.show(i18n::t("lite.browser.crashed").to_string(), true);
                    self.mark_chrome();
                }
            }
            v::CONTEXT => crate::popups::open_page_menu(self, id, &text),
            v::PRINTED => {
                let name = std::path::Path::new(&text).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let msg = if num > 0.0 { i18n::tf("plugin.browser.print.saved", &[("name", &name)]) } else { i18n::t("plugin.browser.print.failed").to_string() };
                self.toast.show(msg, num <= 0.0);
                self.mark_chrome();
            }
            _ => {}
        }
    }

    fn download_event(&mut self, json: &str) {
        let Ok(j) = serde_json::from_str::<Json>(json) else { return };
        let Some(id) = j.get("id").and_then(Json::as_str).and_then(|s| s.parse().ok()) else { return };
        let incognito = j.get("incognito").and_then(Json::as_bool).unwrap_or(false);
        let first = !self.downloads.iter().any(|d| d.id == id);
        match self.downloads.iter_mut().find(|d| d.id == id) {
            Some(d) => d.json = j.clone(),
            None => self.downloads.insert(0, Download { id, json: j.clone() }),
        }
        let state = j.get("state").and_then(Json::as_str).unwrap_or("");
        if !incognito && (first || !matches!(state, "downloading")) {
            downloads::upsert(&self.ctx, USER, &j);
        }
        if first {
            // A tab opened only for this file (a link to it, an address typed)
            // has nothing to show: it goes, as in other browsers.
            let url = j.get("url").and_then(Json::as_str).unwrap_or("");
            if let Some(i) = self.tabs.iter().position(|t| !url.is_empty() && t.url == url && !t.back) {
                if self.tabs.len() > 1 {
                    self.close_tab(i);
                } else {
                    self.go_home();
                }
            }
            self.open_panel(PanelKind::Downloads);
        }
        if matches!(self.popup, Some(Popup::Panel(ref p)) if p.kind == PanelKind::Downloads) {
            crate::popups::refresh_panel(self);
        }
        self.mark_chrome();
    }

    fn js_result(&mut self, token: u64, text: &str) {
        match self.js_wait.remove(&token) {
            Some(JsFor::ReadLogin) => crate::popups::login_read(self, text),
            Some(JsFor::Fill) => {
                if text.trim() != "ok" {
                    self.toast.show(i18n::t("plugin.browser.passwords.noForm").to_string(), true);
                    self.mark_chrome();
                }
            }
            Some(JsFor::SiteColor(id)) => {
                if let Some(i) = self.index_of(id) {
                    self.tabs[i].site_tint = crate::page::site_tint(text);
                    self.tabs[i].asked = false;
                }
            }
            Some(JsFor::Cosmetic { id, url }) => {
                let j: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
                let list = |k: &str| -> Vec<String> {
                    j.get(k).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default()
                };
                let css = lite_browser_core::filter::cosmetic_css_for(&url, &list("c"), &list("i"));
                if !css.is_empty() && self.index_of(id).is_some() {
                    ffi::view_js(id, &crate::page::inject_css(&css), 0);
                }
            }
            None => {}
        }
    }

    pub fn run_js_read_login(&mut self) {
        let Some(id) = self.tab().map(|t| t.id) else { return };
        let token = self.js_next;
        self.js_next += 1;
        self.js_wait.insert(token, JsFor::ReadLogin);
        ffi::view_js(id, crate::page::READ_LOGIN, token);
    }

    pub fn run_js_fill(&mut self, username: &str, password: &str) {
        let Some(id) = self.tab().map(|t| t.id) else { return };
        let token = self.js_next;
        self.js_next += 1;
        self.js_wait.insert(token, JsFor::Fill);
        ffi::view_js(id, &crate::page::fill_login(username, password), token);
    }

    // ---------------------------------------------------------------- fds

    fn fd_ready(&mut self, i: i32) {
        match i {
            FD_WORKER => {
                for d in self.worker.drain() {
                    self.done(d);
                }
            }
            FD_BUS => {
                let mut msgs = Vec::new();
                if let Some(b) = &self.bus {
                    let mut buf = [0u8; 8192];
                    while let Ok(n) = b.recv(&mut buf) {
                        msgs.push(String::from_utf8_lossy(&buf[..n]).trim().to_string());
                    }
                }
                for m in msgs {
                    self.message(&m);
                }
            }
            FD_WALLPAPER => {
                if self.backs.take() {
                    ffi::update_all(ffi::HOME);
                }
            }
            FD_PICTURES => {
                if self.news_backs.take() {
                    ffi::update_all(ffi::HOME);
                }
            }
            FD_THEME => {
                self.read_wallpaper();
                if self.theme.as_ref().is_some_and(|w| w.changed()) && lite_ui::theme::reload() {
                    for s in 0..4 {
                        self.bufs[s] = Hosted::new();
                        ffi::update_all(s as i32);
                    }
                    self.tile = None;
                    ffi::update_all(ffi::FRAME);
                    self.address.damage_all();
                }
            }
            _ => {}
        }
    }

    fn done(&mut self, d: Done) {
        match d {
            Done::News(r) => {
                self.news_loading = false;
                match r {
                    Ok(n) => self.news = Some(n),
                    Err(e) => {
                        let mut n = self.news.take().unwrap_or(HomeNews { cards: Vec::new(), topics: Vec::new(), personalized: false, error: None, sites: Vec::new(), disabled: false });
                        n.error = Some(e);
                        self.news = Some(n);
                    }
                }
                self.home_scroll.reset();
                if let (Some(n), Ok(mut kept)) = (&self.news, self.news_bytes.lock()) {
                    kept.retain(|url, _| n.cards.iter().any(|c| c.image.as_deref() == Some(url.as_str())));
                }
                self.news_backs.retry();
                ffi::update_all(ffi::HOME);
            }
            Done::Preview { url, preview } => {
                self.previews.insert(url.clone(), preview.clone());
                if self.hover_link.as_ref().is_some_and(|h| h.0 == url) {
                    self.preview = Some((url, preview));
                    crate::popups::place_status(self);
                }
            }
            Done::FilterReady { rules } => {
                self.filter_rules = rules;
                self.mark_chrome();
            }
            Done::Imported(r) => {
                self.import_busy = false;
                let msg = match r {
                    Ok((b, h)) => i18n::tf("plugin.browser.import.profileDone", &[("bookmarks", &b.to_string()), ("history", &h.to_string())]),
                    Err(_) => i18n::t("plugin.browser.import.failed").to_string(),
                };
                self.toast.show(msg, false);
                self.reload_bookmarks();
                self.close_popup();
                ffi::update_all(ffi::HOME);
                self.mark_chrome();
            }
            Done::Vault(v) => crate::popups::vault_done(self, v),
            Done::Logins => crate::popups::refresh_panel(self),
        }
    }

    /// Sends the menus to the bar when they changed.
    fn follow_menu(&mut self) {
        if !std::mem::take(&mut self.menu_dirty) {
            return;
        }
        if self.menu_to.is_empty() {
            return;
        }
        let now = lite_ui::chrome::reply(crate::APP, &crate::popups::bar_menu(self));
        // One that is not there any more has nothing to follow.
        self.menu_to.retain_mut(|(to, sent)| {
            *sent == now || {
                sent.clone_from(&now);
                lite_ui::app::send(to, sent)
            }
        });
    }

    /// The top bar's messages (`app-menu ...`, `lite_ui::chrome`).
    fn menu_message(&mut self, req: lite_ui::chrome::Request) {
        use lite_ui::chrome::{reply, Request};
        match req {
            Request::Ask { reply_to } => {
                lite_ui::app::send(reply_to, &reply(crate::APP, &crate::popups::bar_menu(self)));
            }
            Request::Watch { reply_to } => {
                self.menu_to.retain(|w| w.0 != reply_to);
                self.menu_to.push((reply_to.to_string(), String::new()));
                self.menu_dirty = true;
            }
            Request::Unwatch { who } => self.menu_to.retain(|w| w.0 != who),
            Request::Run(id) => crate::popups::run_bar_menu(self, id),
        }
    }

    /// A message on the socket: `open <url>`, `search <words>`, `find <text>`,
    /// `zoom <in|out|reset|percent>`, `print`, `refresh`, `raise`.
    pub fn message(&mut self, msg: &str) {
        if self.tones.message(msg, self.tint) {
            return;
        }
        if let Some(req) = lite_ui::chrome::request(msg) {
            return self.menu_message(req);
        }
        let (cmd, arg) = msg.split_once(' ').map(|(c, a)| (c, a.trim())).unwrap_or((msg, ""));
        match cmd {
            "open" if !arg.is_empty() => self.open_url(arg, true),
            "search" if !arg.is_empty() => {
                let searxng = std::env::var("SEARXNG_URL").ok();
                let url = Target::Search(arg.to_string()).into_url(searxng.as_deref(), &self.settings.search_engine);
                self.open_url(&url, true);
            }
            "find" | "find-back" => {
                if arg.is_empty() {
                    self.close_find();
                } else {
                    self.open_find();
                    if let Some(f) = self.find.as_mut() {
                        f.field.set_text(arg, &self.text);
                    }
                    self.find_step(cmd == "find-back");
                }
            }
            // A site's level was stored by the MCP tool: open tabs follow.
            "zoom-refresh" => self.apply_zoom_all(),
            "zoom" => match arg {
                "in" => self.zoom(1),
                "out" => self.zoom(-1),
                "reset" => self.zoom(0),
                n => {
                    if let Ok(p) = n.parse::<i64>() {
                        self.set_zoom_level(p);
                    }
                }
            },
            "print" => self.print(),
            "refresh" => {
                self.reload_bookmarks();
                self.worker.share_logins(self.ctx.clone());
                self.mark_chrome();
                ffi::update_all(ffi::HOME);
            }
            // The bar says when sway tiles the window: Qt does not tell.
            "tiled" => ffi::window(if arg == "on" { ffi::W_TILED } else { ffi::W_FLOATS }),
            "raise" | "" => ffi::window(ffi::W_RAISE),
            _ => {}
        }
    }

    // ---------------------------------------------------------------- home

    /// Which picture the desktop has now.
    fn read_wallpaper(&mut self) {
        let now = lite_core::Settings::load().wallpaper;
        if std::mem::replace(&mut self.wallpaper, now) != now {
            ffi::update_all(ffi::HOME);
        }
    }

    pub fn wallpaper_id(&self) -> String {
        format!("wallpaper-{}", self.wallpaper)
    }

    /// The tone of the tab shown: of the start page its picture's, of a site its own; none
    /// in a private tab and in plain greys.
    fn page_tint(&self) -> Option<Tint> {
        let t = self.tab().filter(|t| !t.incognito && !lite_ui::tint::grey())?;
        if t.is_home() {
            self.backs.tint(0)
        } else {
            t.site_tint.or(t.icon_tint)
        }
    }

    /// Takes the tone of the tab shown, and tells who stands beside the window.
    fn follow_tint(&mut self) {
        let now = self.page_tint();
        if now == self.tint {
            return;
        }
        // A page on its way keeps the tone it had: no flash of the plain one between two.
        if now.is_none() && self.tab().is_some_and(|t| !t.incognito && (t.loading || t.asked)) && !lite_ui::tint::grey() {
            return;
        }
        self.tint = now;
        self.tile = None;
        for s in [ffi::CHROME, ffi::HOME, ffi::POPUP, ffi::STATUS, ffi::FRAME] {
            ffi::update_all(s);
        }
        self.tones.update(now);
    }

    pub fn load_home(&mut self) {
        self.read_wallpaper();
        self.reload_bookmarks();
        if self.settings.news && !self.news_loading && self.tab().is_some_and(|t| !t.incognito) {
            self.news_loading = true;
            self.worker.news(self.ctx.clone(), false);
        }
        ffi::update_all(ffi::HOME);
    }

    pub fn refresh_news(&mut self) {
        if !self.news_loading {
            self.news_loading = true;
            self.worker.news(self.ctx.clone(), true);
            ffi::update_all(ffi::HOME);
        }
    }

    pub fn reload_bookmarks(&mut self) {
        self.bookmarks = bookmarks::list(&self.ctx, USER, 200);
        self.reload_recent();
    }

    /// The recent sites of the start page (a small query: the latest 200 visits).
    pub fn reload_recent(&mut self) {
        let rows = lite_browser_core::history::recent_rows(&self.ctx, USER, 200).unwrap_or_default();
        let marked: Vec<String> = self.bookmarks.iter().map(|b| lite_browser_core::news::host_of(&b.url)).collect();
        self.recent = lite_browser_core::sites::recent_sites(&rows, 16).into_iter().filter(|(h, _)| !marked.contains(h)).collect();
    }

    pub fn is_bookmarked(&self) -> bool {
        self.tab().is_some_and(|t| !t.is_home() && self.bookmarks.iter().any(|b| b.url == t.url))
    }

    pub fn toggle_bookmark(&mut self) {
        let Some(t) = self.tab() else { return };
        if t.is_home() {
            return;
        }
        let (url, title) = (t.url.clone(), t.title.clone());
        if let Some(b) = self.bookmarks.iter().find(|b| b.url == url) {
            let id = b.id.clone();
            bookmarks::remove(&self.ctx, USER, &id);
        } else if bookmarks::add(&self.ctx, USER, &url, Some(&title).filter(|t| !t.is_empty()).map(|s| s.as_str())).is_some() {
            self.toast.show(i18n::t("plugin.browser.bookmarks.saved").to_string(), false);
        } else {
            self.toast.show(i18n::t("plugin.browser.bookmarks.saveFailed").to_string(), true);
        }
        self.reload_bookmarks();
        crate::bus_refresh_widgets();
        crate::bus_changed("bookmarks");
        self.mark_chrome();
    }

    // ---------------------------------------------------------------- settings

    pub fn set_adblock(&mut self, on: bool) {
        self.settings.adblock = on;
        lite_browser_core::filter::set_enabled(on);
        crate::page::set_filter_scripts(on);
        self.save_settings();
        // The cosmetic rules and the page's scripts apply to a new document.
        self.act(a::RELOAD);
    }

    pub fn save_settings(&mut self) {
        let s = self.settings.clone();
        let _ = settings::set(&self.ctx, USER, Some(s.adblock), Some(s.incognito), Some(&s.search_engine), Some(s.news));
        self.mark_chrome();
    }

    pub fn print(&mut self) {
        let Some(t) = self.tab() else { return };
        if t.is_home() || !t.view {
            return;
        }
        let base = if t.title.trim().is_empty() { "page".to_string() } else { t.title.clone() };
        let safe: String = base.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '_' }).take(80).collect();
        let _ = std::fs::create_dir_all(&self.downloads_dir);
        let mut path = self.downloads_dir.join(format!("{}.pdf", safe.trim()));
        let mut n = 2;
        while path.exists() {
            path = self.downloads_dir.join(format!("{} ({n}).pdf", safe.trim()));
            n += 1;
        }
        let id = t.id;
        self.toast.show(i18n::t("plugin.browser.print.working").to_string(), false);
        ffi::view_print(id, &path.to_string_lossy());
        self.mark_chrome();
    }

    // ---------------------------------------------------------------- popups

    pub fn open_popup(&mut self, p: Popup) {
        let (kind, area) = crate::popups::area(self, &p);
        self.popup = Some(p);
        self.popup_hits.clear();
        self.popup_at = area;
        self.bufs[2] = Hosted::new();
        ffi::popup(kind, Some(area));
    }

    pub fn close_popup(&mut self) {
        if self.popup.take().is_some() {
            ffi::popup(0, None);
            self.popup_hits.clear();
            self.mark_chrome();
        }
        self.suggest = None;
    }

    pub fn open_panel(&mut self, kind: PanelKind) {
        let p = Panel::new(self, kind);
        self.close_popup();
        self.open_popup(Popup::Panel(p));
    }

    pub fn mark_popup(&mut self) {
        ffi::update_all(ffi::POPUP);
    }

    pub fn show_preview(&mut self, url: &str) {
        match self.previews.get(url) {
            Some(p) => self.preview = Some((url.to_string(), p.clone())),
            None => {
                self.preview = Some((url.to_string(), None));
                if lite_browser_core::preview::is_allowed(url) {
                    self.worker.preview(url.to_string());
                }
            }
        }
        crate::popups::place_status(self);
    }

    pub fn hide_preview(&mut self) {
        if self.preview.take().is_some() {
            ffi::status(None);
        }
    }

    // ---------------------------------------------------------------- painting

    pub fn relayout(&mut self) {
        let h = bar::layout(self);
        let find = if self.find.is_some() && !self.page_fullscreen { bar::FIND_H } else { 0.0 };
        ffi::layout(h, find);
        self.address.damage_all();
        self.mark_chrome();
        ffi::update_all(ffi::HOME);
    }

    pub fn mark_chrome(&mut self) {
        self.menu_dirty = true;
        ffi::update_all(ffi::CHROME);
    }

    fn mark_progress(&mut self) {
        let y = bar::CHROME_H + if self.find.is_some() { bar::FIND_H } else { 0.0 };
        ffi::update(ffi::CHROME, (0.0, y - 3.0, self.w, 3.0));
    }

    fn mark_hit(&mut self, k: Hit) {
        for (r, h) in &self.hits {
            if *h == k {
                ffi::update(ffi::CHROME, lite_ui::geom::inflate(*r, 2.0));
            }
        }
        for (r, h) in &self.home_hits {
            if *h == k {
                ffi::update(ffi::HOME, lite_ui::geom::inflate(*r, 4.0));
            }
        }
        if self.popup_hits.iter().any(|(_, h)| *h == k) {
            ffi::update_all(ffi::POPUP);
        }
    }

    pub fn paint(&mut self, surface: i32, size: (u32, u32), scale: f32, r: R) -> &Hosted {
        let _worn = theme::wear(self.tint);
        let s = surface.clamp(0, 3) as usize;
        let mut buf = std::mem::take(&mut self.bufs[s]);
        let full = buf.resize(size.0, size.1, scale);
        let area = if full { (0.0, 0.0, size.0 as f32, size.1 as f32) } else { r };
        let tile = if surface == ffi::CHROME && self.framed {
            self.frame_tile(scale);
            self.tile.take()
        } else {
            None
        };
        buf.paint(area, |cv| match surface {
            ffi::CHROME => {
                bar::paint(self, cv);
                if let Some(t) = &tile {
                    lite_ui::hosted::round_top_corners(cv, size.0, t);
                }
            }
            ffi::HOME => crate::home::paint(self, cv),
            ffi::POPUP => {
                let (ox, oy) = (self.popup_at.0, self.popup_at.1);
                cv.shifted(-ox, -oy, |cv| crate::popups::paint(self, cv));
            }
            _ => crate::popups::paint_status(self, cv),
        });
        self.bufs[s] = buf;
        if tile.is_some() {
            self.tile = tile;
        }
        &self.bufs[s]
    }

    /// The frame tile at `scale`, made again after a theme or scale change.
    pub fn frame_tile(&mut self, scale: f32) -> &Hosted {
        if self.tile.as_ref().is_none_or(|t| t.scale() != scale) {
            let _worn = theme::wear(self.tint);
            self.tile = Some(lite_ui::hosted::frame_tile(scale));
        }
        self.tile.as_ref().expect("tile")
    }

    // ---------------------------------------------------------------- session

    fn session_path(&self) -> PathBuf {
        self.data.join("session.json")
    }

    /// Writes the open tabs (not the incognito ones) for the next start.
    pub fn save_session(&mut self) {
        let tabs: Vec<Json> = self
            .tabs
            .iter()
            .filter(|t| !t.incognito)
            .map(|t| serde_json::json!({ "url": t.pending.clone().unwrap_or_else(|| t.url.clone()), "title": t.title }))
            .collect();
        let active = self.tabs.iter().take(self.active).filter(|t| !t.incognito).count();
        let doc = serde_json::json!({ "tabs": tabs, "active": active });
        let _ = lite_core::paths::write_atomic(&self.session_path(), doc.to_string().as_bytes());
    }

    /// Opens the tabs of the last session: only the active one loads now, the
    /// others when they are shown.
    fn restore_session(&mut self) {
        let Ok(raw) = std::fs::read_to_string(self.session_path()) else { return };
        let Ok(doc) = serde_json::from_str::<Json>(&raw) else { return };
        let Some(list) = doc.get("tabs").and_then(Json::as_array) else { return };
        for t in list {
            let id = self.alloc();
            let mut tab = Tab::new(id, false);
            let url = t.get("url").and_then(Json::as_str).unwrap_or("").to_string();
            tab.title = t.get("title").and_then(Json::as_str).unwrap_or("").to_string();
            if !url.is_empty() {
                tab.pending = Some(url);
            }
            self.tabs.push(tab);
        }
        self.active = doc.get("active").and_then(Json::as_u64).unwrap_or(0) as usize;
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
    }
}
