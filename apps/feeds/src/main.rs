//! lite-feeds: news and podcasts from RSS, Atom and JSON feeds.
//!
//! Ported from LiteAura's Feeds plugin: the same logic (the crate
//! lite-feeds-core, detached from the plugin: parsing, the allow-list HTML
//! sanitizer, conditional fetches with ETag and Last-Modified, discovery,
//! OPML, full-text extraction, the SQLite tables and their full-text index)
//! and the same translations (`i18n/`, read with `lite_ui::i18n`).
//!
//! Three pages in the strip of the window: For you (what is not read yet, or the newest
//! when all is), Sources (a column with the smart views and their counts, folders that
//! fold and feeds with their icon and unread count, and the articles of the chosen one)
//! and Saved. The first article stands in the head of For you and Saved, the others are
//! rows; more load at the end. An article opens as a page over them, with a Back button
//! (its HTML as `lite_ui::richtext`: headings, paragraphs, lists, quotes, code, links and
//! pictures). In a narrow window the column of Sources is a page before its articles.
//!
//! Nothing runs while idle but the refresh timer: feeds are fetched on a
//! worker thread (see `net`) when their time comes, pictures on another one
//! started on demand (see `images`), and the window only repaints what changed.
//!
//! Keyboard (LiteAura's): j and k (or Down and Up) the next or previous
//! article, s star, m read or unread, o or v open the original, r refresh,
//! Shift+A mark all as read, / search; Escape closes what is open.

mod article;
mod dialogs;
mod icons;
mod images;
mod list;
mod mcp;
mod model;
mod net;
mod reader;
mod side;
mod widget;

use std::collections::HashSet;
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_feeds_core::store::{self, ItemQuery, Mark};
use lite_feeds_core::{service, MIGRATIONS};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT, BTN_RIGHT};
use lite_ui::backdrop::Backdrops;
use lite_ui::clipboard::Clipboard;
use lite_ui::compact::Action;
use lite_ui::feedback::{Empty, Toast};
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Filter as FileFilter, Options};
use lite_ui::geom::inflate;
use lite_ui::head::Head;
use lite_ui::keys::code;
use lite_ui::menu::{Click, ContextMenu, Entry, Item as MenuItem};
use lite_ui::pinned::{Pinned, Tag, TagEvent, Took};
use lite_ui::scroll::Scroll;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::{chrome, i18n, inside, parts, theme, Canvas, Key, Text, R};
use serde_json::{json, Value};

use dialogs::Dialog;
use model::{Group, Scope, SideFeed};

pub const APP: &str = "lite-feeds";
/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";

/// The app's own tint, while nothing shown has a picture.
const OWN: Tint = Tint::new(150.0, 0.06);
/// Articles read from the database at a time (LiteAura's page).
const PAGE: i64 = 50;
/// Rows scrolled past are marked read in one write after this pause.
const READ_DELAY: Duration = Duration::from_millis(1200);
/// Typing in the search waits this long before the list follows.
const SEARCH_DELAY: Duration = Duration::from_millis(250);
/// When another process is refreshing, look again after this.
const BUSY_RETRY: Duration = Duration::from_secs(60);

/// A page of the strip.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Tab {
    ForYou,
    Sources,
    Saved,
}

const TABS: [Tab; 3] = [Tab::ForYou, Tab::Sources, Tab::Saved];

/// A command of a bar.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    Add,
    MarkAll,
    Refresh,
    Settings,
    Star,
    Read,
    Open,
    Full,
    Play,
    Queue,
    Download,
    /// Pinned feeds, folders and topics.
    Tags,
    Page(Tab),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Search,
    SearchClear,
    Act(Act),
    More,
    MoreRow(u8),
    /// Action `n` of the head.
    HeadAct(u8),
    /// Row `n` of the rail.
    Side(u16),
    /// The chevron of folder row `n` of the rail.
    Fold(u16),
    /// Article `n` of the list.
    Row(u32),
    /// The play button of episode row `n`.
    RowPlay(u32),
    /// The download button of episode row `n`.
    RowDownload(u32),
    Back,
    /// The article's text (a link or a picture may be under the press).
    ArtText,
    /// The subscribe button of welcome suggestion `n`.
    Suggest(u16),
    Dlg(dialogs::DHit),
    Popup(u16),
    /// A card or veil that takes the clicks hitting nothing in it.
    Modal,
}

/// Where the keyboard goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    None,
    Search,
    /// A text field of the top dialog.
    Dlg(u8),
}

/// What an open context menu is about.
#[derive(Clone, Debug)]
pub enum CtxFor {
    View(&'static str),
    Feed(String),
    Folder(String),
    Item(String),
    Window,
}

/// What the open file chooser is for.
pub enum ChooseFor {
    Import,
    Export,
}

/// Where a subscription was asked from (jobs answer in order).
#[derive(Clone, Debug)]
pub enum SubFrom {
    Add,
    Suggestion(String),
}

/// A starter feed of the welcome and the Add dialog.
#[derive(Clone, Debug)]
pub struct Suggestion {
    pub title: String,
    pub url: String,
    pub podcast: bool,
    pub subscribed: bool,
    pub busy: bool,
}

/// Context menu actions.
mod cm {
    pub const MARK_ALL: u32 = 1;
    pub const REFRESH: u32 = 2;
    pub const FEED_SETTINGS: u32 = 3;
    pub const OPEN_SITE: u32 = 4;
    pub const UNSUBSCRIBE: u32 = 5;
    pub const RENAME_FOLDER: u32 = 6;
    pub const DELETE_FOLDER: u32 = 7;
    pub const TOGGLE_READ: u32 = 8;
    pub const TOGGLE_STAR: u32 = 9;
    pub const OPEN_ORIGINAL: u32 = 10;
    pub const MARK_OLDER: u32 = 11;
    pub const PLAY_NEXT: u32 = 12;
    pub const QUEUE: u32 = 13;
    pub const UNQUEUE: u32 = 14;
    pub const TOGGLE_PLAYED: u32 = 15;
    pub const ADD: u32 = 16;
    pub const IMPORT: u32 = 17;
    pub const EXPORT: u32 = 18;
    pub const SETTINGS: u32 = 19;
}

/// Window geometry, computed in `layout`.
#[derive(Default)]
pub struct Lay {
    /// A page is one column (the sources are a page of their own).
    pub narrow: bool,
    /// Whether the column of sources and the articles are there (no article is open).
    pub rail: bool,
    pub list: bool,
    /// The page takes the line of tags.
    pub tags: bool,
    /// The ground of the column, its entries, the articles and an open one. The top of
    /// the window floats over them.
    pub ground: R,
    pub side: R,
    pub body: R,
    pub art: R,
}

pub struct Feeds {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    pub db: Db,
    pub db_path: PathBuf,
    pub settings: store::Settings,
    pub feeds: Vec<SideFeed>,
    pub folders: Vec<(String, String)>,
    pub groups: Vec<Group>,
    pub loose: Vec<usize>,
    /// The smart views' counts (`store::view_counts`).
    pub counts: Value,
    pub collapsed: HashSet<String>,
    pub tab: Tab,
    /// What the page lists, and what Sources had last.
    pub scope: Scope,
    pub source: Scope,
    /// Nothing is unread: For you has the newest.
    pub newest: bool,
    /// In a narrow window: the articles of a source, over the column.
    pub listing: bool,
    pub rows: Vec<list::Row>,
    pub has_more: bool,
    pub loaded: bool,
    /// The search the list shows (the field's text after a pause).
    pub query: String,
    pub search: TextField,
    /// Folders, feeds and the topics the user saved, behind the button beside
    /// the search.
    pub tags: Pinned,
    pub search_due: Option<Instant>,
    pub art: Option<reader::Article>,
    pub side: side::SideLay,
    pub side_scroll: Scroll,
    pub list: list::ListLay,
    pub list_scroll: Scroll,
    pub art_scroll: Scroll,
    /// The top of the window, the head of the page and its picture.
    pub top: Top<Hit>,
    pub head: Head,
    pub hero_h: f32,
    pub backs: Option<Backdrops>,
    head_shown: String,
    was_barred: bool,
    pub lay: Lay,
    pub hits: Vec<(R, Hit)>,
    pub modal_from: usize,
    pub fx: Fades<Hit>,
    pub fx_running: bool,
    pub pointer: (f32, f32),
    pub focus: Focus,
    pub dialogs: Vec<Dialog>,
    pub chooser: Option<(FileChooser, ChooseFor)>,
    pub popup: Option<dialogs::Popup>,
    pub ctx: Option<(ContextMenu, CtxFor)>,
    pub toast: Toast,
    pub toast_new: bool,
    pub net: net::Net,
    pub images: images::Images,
    /// The pictures last asked for.
    pub wanted: Vec<images::Key>,
    /// Articles marked read on screen, written at `read_due`.
    pub pending_read: Vec<String>,
    pub read_due: Option<Instant>,
    /// When the next scheduled refresh runs.
    pub refresh_at: Option<Instant>,
    /// A refresh the user asked for runs: the Refresh button is lit.
    pub spinning: bool,
    pub subs: std::collections::VecDeque<SubFrom>,
    pub suggestions: Vec<Suggestion>,
    pub clip: Option<Clipboard>,
    /// An article to open once the window has its size (`open <id>`).
    pub open_later: Option<String>,
    pub empty: Empty,
}

pub fn t(key: &'static str) -> &'static str {
    i18n::t(key)
}

/// The id of the article the window opened last; its age is the file's mtime.
pub fn opened_file() -> PathBuf {
    lite_core::paths::data_dir("feeds").join("opened")
}

/// Tells the desktop widgets the feeds changed (nothing is sent when no
/// widget is placed).
pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

/// Opens a web address or a file with its app. False when nothing opens it.
pub fn open_external(target: &str) -> bool {
    let ok = target.starts_with("http://") || target.starts_with("https://") || target.starts_with("mailto:") || target.starts_with('/');
    ok && lite_core::open::target(target)
}

/// Plays an audio episode in Lite's music player (`lite-music --player`, which
/// keeps playing with the windows closed), from where it was left unless
/// `from_start`. False for a video, or when Music is not installed.
pub fn play_in_music(it: &store::Item, from_start: bool) -> bool {
    const PLAYER: &str = "lite-music-player";
    if it.is_video() {
        return false;
    }
    let at = if from_start || it.played { 0.0 } else { it.position };
    let cover = if it.image_url.is_empty() { &it.feed_icon } else { &it.image_url };
    let msg = format!("url {}", serde_json::json!({ "url": it.play_url(), "title": it.title, "artist": it.feed_title, "album": it.feed_title, "cover": cover, "at": at }));
    // One datagram (the player's limit is 8 KB).
    if msg.len() > 7000 {
        return false;
    }
    if lite_core::bus::send(PLAYER, &msg) {
        return true;
    }
    let found = std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join("lite-music")).find(|f| f.is_file()));
    let Some(exe) = found else { return false };
    std::process::Command::new("setsid").arg(exe).arg("--player").arg(msg).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().is_ok()
}

fn opml_filter() -> FileFilter {
    FileFilter::new("OPML", &["opml", "xml"])
}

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
fn tilde(p: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    match p.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => p.display().to_string(),
    }
}

/// The window's own settings (LiteAura keeps them in the browser): the scope
/// shown and the folded folders.
fn prefs_path() -> PathBuf {
    lite_core::paths::data_dir("feeds").join("settings.json")
}

fn load_prefs() -> (Tab, Scope, HashSet<String>) {
    let v = std::fs::read_to_string(prefs_path()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(Value::Null);
    let scope = Scope::parse(v["scope"].as_str().unwrap_or(""));
    let collapsed = v["collapsed"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let tab = match v["page"].as_str() {
        Some("sources") => Tab::Sources,
        Some("saved") => Tab::Saved,
        _ => Tab::ForYou,
    };
    (tab, scope, collapsed)
}

impl Feeds {
    // ---------- Messages ----------

    pub fn fail(&mut self, key: &'static str, e: impl std::fmt::Display) {
        eprintln!("{APP}: {}: {e}", t(key));
        self.toast.show(t(key).to_string(), true);
        self.toast_new = true;
    }

    pub fn info(&mut self, msg: String) {
        self.toast.show(msg, false);
        self.toast_new = true;
    }

    pub fn error(&mut self, msg: String) {
        self.toast.show(msg, true);
        self.toast_new = true;
    }

    fn save_prefs(&self) {
        let mut c: Vec<&String> = self.collapsed.iter().collect();
        c.sort();
        let body = json!({ "page": match self.tab { Tab::ForYou => "foryou", Tab::Sources => "sources", Tab::Saved => "saved" }, "scope": self.source.key(), "collapsed": c }).to_string();
        let _ = lite_core::paths::write_atomic(&prefs_path(), body.as_bytes());
    }

    // ---------- Data ----------

    /// Reads the subscriptions, folders, counts and settings again.
    pub fn load_overview(&mut self) {
        self.settings = store::settings(&self.db, USER);
        let folders = store::folders(&self.db, USER).unwrap_or_default();
        self.folders = folders.into_iter().map(|f| (f.id, f.name)).collect();
        let counts = store::feed_counts(&self.db, USER).unwrap_or_default();
        match store::feeds(&self.db, USER) {
            Ok(list) => {
                self.feeds = list
                    .into_iter()
                    .map(|f| SideFeed {
                        unread: counts.get(&f.id).map(|c| c.0).unwrap_or(0),
                        title: f.display_title(),
                        folder: f.folder_id.clone(),
                        icon_url: f.icon_url.clone(),
                        site_url: f.site_url.clone(),
                        url: f.url.clone(),
                        kind: f.kind.clone(),
                        failing: !f.error.is_empty() && f.error_count > 1,
                        id: f.id,
                    })
                    .collect();
            }
            Err(e) => self.fail("plugin.feeds.toast.loadFailed", e),
        }
        let (groups, loose) = model::group_feeds(&self.feeds, &self.folders);
        self.groups = groups;
        self.loose = loose;
        self.counts = store::view_counts(&self.db, USER).unwrap_or(Value::Null);
        // A scope gone (unsubscribed, folder deleted) falls back to Unread.
        let gone = match &self.source {
            Scope::Feed(id) => !self.feeds.iter().any(|f| &f.id == id),
            Scope::Folder(id) => !self.folders.iter().any(|(f, _)| f == id),
            Scope::View(_) => false,
        };
        if gone {
            self.source = Scope::View("unread");
        }
        self.scope = self.scope_of(self.tab);
        if self.feeds.is_empty() && self.suggestions.is_empty() {
            self.suggestions = self.starters();
        }
    }

    /// The starter feeds for the welcome, in the desktop's language.
    pub fn starters(&self) -> Vec<Suggestion> {
        lite_feeds_core::suggest::starters(i18n::language())
            .into_iter()
            .map(|s| {
                let url = s["url"].as_str().unwrap_or("").to_string();
                Suggestion {
                    title: s["title"].as_str().unwrap_or("").to_string(),
                    subscribed: self.feeds.iter().any(|f| f.url == url),
                    podcast: s["kind"] == "podcast",
                    url,
                    busy: false,
                }
            })
            .collect()
    }

    fn query_for(&self, offset: i64, limit: i64) -> ItemQuery {
        let (view, feed_id, folder_id) = match &self.scope {
            Scope::View(v) => (v.to_string(), None, None),
            Scope::Feed(id) => ("all".to_string(), Some(id.clone()), None),
            Scope::Folder(id) => ("all".to_string(), None, Some(id.clone())),
        };
        let q = self.query.trim();
        // For you looks in every feed, and has the newest when nothing is unread.
        let view = if self.tab == Tab::ForYou && (self.newest || !q.is_empty()) { "all".to_string() } else { view };
        ItemQuery { view, feed_id, folder_id, q: (!q.is_empty()).then(|| q.to_string()), limit, offset, since: None, oldest_first: false }
    }

    /// Reads the list again from the top (`keep`: as many rows as shown now,
    /// the scroll kept).
    pub fn load_items(&mut self, keep: bool) {
        let limit = if keep { (self.rows.len() as i64).max(PAGE) } else { PAGE };
        self.newest = false;
        let mut list = store::items(&self.db, USER, &self.query_for(0, limit));
        if self.tab == Tab::ForYou && self.query.trim().is_empty() && list.as_ref().is_ok_and(|l| l.is_empty()) {
            self.newest = true;
            list = store::items(&self.db, USER, &self.query_for(0, limit));
        }
        match list {
            Ok(list) => {
                self.has_more = list.len() as i64 >= limit;
                self.rows = list.iter().map(list::Row::from_item).collect();
                self.loaded = true;
            }
            Err(e) => self.fail("plugin.feeds.toast.loadFailed", e),
        }
        if !keep {
            self.list_scroll.reset();
        }
    }

    /// The next page, at the end of the list.
    pub fn load_more(&mut self) {
        if !self.has_more {
            return;
        }
        match store::items(&self.db, USER, &self.query_for(self.rows.len() as i64, PAGE)) {
            Ok(list) => {
                self.has_more = list.len() as i64 >= PAGE;
                let have: HashSet<String> = self.rows.iter().map(|r| r.id.clone()).collect();
                self.rows.extend(list.iter().filter(|it| !have.contains(&it.id)).map(list::Row::from_item));
            }
            Err(e) => self.fail("plugin.feeds.toast.loadFailed", e),
        }
        self.layout_list();
    }

    /// Everything again: after a change from elsewhere or a refresh.
    pub fn reload_all(&mut self, cx: &mut Cx<Self>, keep: bool) {
        self.flush_read();
        self.load_overview();
        self.load_items(keep);
        if let Some(id) = self.art.as_ref().map(|a| a.item.id.clone()) {
            match store::item(&self.db, USER, &id) {
                Ok(it) => {
                    if let Some(a) = &mut self.art {
                        a.update_item(it);
                    }
                }
                Err(_) => self.art = None,
            }
        }
        self.relayout(cx);
    }

    /// After a change saved here: read again, lay out, tell the widgets.
    pub fn changed(&mut self, cx: &mut Cx<Self>) {
        self.reload_all(cx, true);
        notify_widgets();
    }

    pub fn row_index(&self, id: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.id == id)
    }

    pub fn feed_index(&self, id: &str) -> Option<usize> {
        self.feeds.iter().position(|f| f.id == id)
    }

    /// The title of the list: the view, the folder or the feed.
    pub fn scope_title(&self) -> String {
        match &self.scope {
            Scope::View(v) => t(model::view_label(v)).to_string(),
            Scope::Feed(id) => self.feeds.iter().find(|f| &f.id == id).map(|f| f.title.clone()).unwrap_or_default(),
            Scope::Folder(id) => self.folders.iter().find(|(f, _)| f == id).map(|(_, n)| n.clone()).unwrap_or_default(),
        }
    }

    /// Unread articles in the scope.
    pub fn scope_unread(&self) -> i64 {
        match &self.scope {
            // The number the side shows for the view (All: what is unread).
            Scope::View("all") => self.counts["unread"].as_i64().unwrap_or(0),
            Scope::View(v) => self.counts[*v].as_i64().unwrap_or(0),
            Scope::Feed(id) => self.feeds.iter().find(|f| &f.id == id).map(|f| f.unread).unwrap_or(0),
            Scope::Folder(id) => self.groups.iter().find(|g| &g.id == id).map(|g| g.unread).unwrap_or(0),
        }
    }

    pub fn select_scope(&mut self, cx: &mut Cx<Self>, s: Scope) {
        if s == Scope::View("starred") {
            return self.show_tab(cx, Tab::Saved);
        }
        self.source = s;
        self.listing = true;
        self.show_page(cx, Tab::Sources);
    }

    /// What a page lists.
    fn scope_of(&self, tab: Tab) -> Scope {
        match tab {
            Tab::ForYou => Scope::View("unread"),
            Tab::Sources => self.source.clone(),
            Tab::Saved => Scope::View("starred"),
        }
    }

    /// A press on the strip: the page from its top; Sources in a narrow window at its
    /// column.
    fn show_tab(&mut self, cx: &mut Cx<Self>, tab: Tab) {
        self.listing = false;
        self.show_page(cx, tab);
    }

    fn show_page(&mut self, cx: &mut Cx<Self>, tab: Tab) {
        self.flush_read();
        self.art = None;
        self.tab = tab;
        self.scope = self.scope_of(tab);
        self.save_prefs();
        self.query.clear();
        self.search.set("");
        self.search_due = None;
        self.load_items(false);
        self.relayout(cx);
    }

    /// Opens article `id` in the reader and marks it read.
    pub fn open_item(&mut self, cx: &mut Cx<Self>, id: &str) {
        let it = match store::item(&self.db, USER, id) {
            Ok(it) => it,
            Err(e) => return self.fail("plugin.feeds.toast.openFailed", e),
        };
        service::note_opened(USER, id);
        // For `feeds_read` without an id ("this article"), in the MCP process.
        let _ = std::fs::write(opened_file(), id);
        let t0 = Instant::now();
        let mut a = reader::Article::new(it);
        let was_unread = !a.item.read;
        if was_unread {
            a.item.read = true;
        }
        self.art = Some(a);
        self.art_scroll.reset();
        if was_unread {
            self.set_read_now(&[id.to_string()], true);
        }
        self.search.focused = false;
        self.focus = Focus::None;
        self.relayout(cx);
        if std::env::var_os("LITE_FEEDS_TIMING").is_some() {
            eprintln!("{APP}: article opened in {:.1} ms", t0.elapsed().as_secs_f64() * 1000.0);
        }
        if let Some(i) = self.row_index(id) {
            if let Some((top, bottom)) = self.list.row_span(i) {
                self.list_scroll.reveal(top, bottom);
            }
        }
    }

    /// Writes read or unread for `ids` now, and adjusts the counts shown.
    fn set_read_now(&mut self, ids: &[String], read: bool) {
        if let Err(e) = store::mark(&self.db, USER, ids, &Mark { read: Some(read), ..Mark::default() }) {
            return self.fail("plugin.feeds.toast.saveFailed", e);
        }
        for id in ids {
            self.patch_read(id, read);
        }
        notify_widgets();
    }

    /// The row and the counts of article `id` as read or unread (before the
    /// next reload shows the truth).
    fn patch_read(&mut self, id: &str, read: bool) {
        let mut feed = None;
        for r in self.rows.iter_mut().filter(|r| r.id == id) {
            if r.read != read {
                r.read = read;
                feed = Some(r.feed_id.clone());
            }
        }
        if let Some(a) = &mut self.art {
            if a.item.id == id {
                if feed.is_none() && a.item.read != read {
                    feed = Some(a.item.feed_id.clone());
                }
                a.item.read = read;
            }
        }
        let Some(fid) = feed else { return };
        let d = if read { -1 } else { 1 };
        if let Some(f) = self.feeds.iter_mut().find(|f| f.id == fid) {
            f.unread = (f.unread + d).max(0);
        }
        if let Some(n) = self.counts["unread"].as_i64() {
            self.counts["unread"] = json!((n + d).max(0));
        }
        let (groups, loose) = model::group_feeds(&self.feeds, &self.folders);
        self.groups = groups;
        self.loose = loose;
    }

    pub fn set_read(&mut self, cx: &mut Cx<Self>, id: &str, read: bool) {
        self.set_read_now(&[id.to_string()], read);
        self.layout_side();
        self.relayout_rows(cx);
    }

    /// Marks a row scrolled past as read, written with the others after a pause.
    fn queue_read(&mut self, i: usize) {
        let Some(r) = self.rows.get(i) else { return };
        if r.read || self.pending_read.contains(&r.id) {
            return;
        }
        let id = r.id.clone();
        self.patch_read(&id, true);
        self.pending_read.push(id);
        self.read_due = Some(Instant::now() + READ_DELAY);
    }

    fn flush_read(&mut self) {
        self.read_due = None;
        if self.pending_read.is_empty() {
            return;
        }
        let ids = std::mem::take(&mut self.pending_read);
        if let Err(e) = store::mark(&self.db, USER, &ids, &Mark { read: Some(true), ..Mark::default() }) {
            eprintln!("{APP}: mark read: {e}");
        }
        notify_widgets();
    }

    /// Rows above the list's top are read (LiteAura: mark as read while scrolling).
    fn read_scrolled_past(&mut self, cx: &mut Cx<Self>) {
        if !self.settings.mark_on_scroll || self.rows.is_empty() {
            return;
        }
        let off = self.list_scroll.offset();
        let past: Vec<usize> = (0..self.rows.len()).take_while(|i| self.list.row_span(*i).is_some_and(|(_, y)| y <= off)).filter(|i| !self.rows[*i].read).collect();
        if past.is_empty() {
            return;
        }
        for i in past {
            self.queue_read(i);
        }
        self.layout_side();
        if self.lay.rail {
            cx.mark_area(self.id, self.lay.side);
        }
    }

    pub fn set_star(&mut self, cx: &mut Cx<Self>, id: &str, starred: bool) {
        if let Err(e) = store::mark(&self.db, USER, &[id.to_string()], &Mark { starred: Some(starred), ..Mark::default() }) {
            return self.fail("plugin.feeds.toast.saveFailed", e);
        }
        for r in self.rows.iter_mut().filter(|r| r.id == id) {
            r.starred = starred;
        }
        if let Some(a) = &mut self.art {
            if a.item.id == id {
                a.item.starred = starred;
            }
        }
        self.counts = store::view_counts(&self.db, USER).unwrap_or(Value::Null);
        notify_widgets();
        self.layout_side();
        self.relayout_rows(cx);
    }

    fn set_played(&mut self, cx: &mut Cx<Self>, id: &str, played: bool) {
        match store::mark(&self.db, USER, &[id.to_string()], &Mark { played: Some(played), ..Mark::default() }) {
            Ok(_) => self.changed(cx),
            Err(e) => self.fail("plugin.feeds.toast.saveFailed", e),
        }
    }

    fn queue_op(&mut self, cx: &mut Cx<Self>, op: &str, id: &str) {
        match store::queue_op(&self.db, USER, op, Some(id), None) {
            Ok(_) => {
                if op == "add" {
                    self.info(t("plugin.feeds.toast.queued").to_string());
                }
                self.changed(cx);
            }
            Err(e) => self.fail("plugin.feeds.toast.saveFailed", e),
        }
    }

    /// The scope's filter for Mark all as read: (feed, folder).
    fn scope_filter(&self) -> (Option<String>, Option<String>) {
        match &self.scope {
            Scope::Feed(id) => (Some(id.clone()), None),
            Scope::Folder(id) => (None, Some(id.clone())),
            Scope::View(_) => (None, None),
        }
    }

    /// Mark all as read (asks first when more than ten would change).
    pub fn mark_all_read(&mut self, cx: &mut Cx<Self>, feed: Option<String>, folder: Option<String>, before: Option<String>) {
        let n = match (&feed, &folder) {
            (Some(f), _) => self.feeds.iter().find(|x| &x.id == f).map(|x| x.unread).unwrap_or(0),
            (_, Some(g)) => self.groups.iter().find(|x| &x.id == g).map(|x| x.unread).unwrap_or(0),
            _ => self.counts["unread"].as_i64().unwrap_or(0),
        };
        if n == 0 && before.is_none() {
            return;
        }
        if before.is_none() && n > 10 {
            let msg = i18n::tp("plugin.feeds.confirm.markAll", n, &[]);
            return self.confirm(cx, msg, t("plugin.feeds.action.markAllRead"), false, dialogs::ConfirmFor::MarkAll { feed, folder });
        }
        self.do_mark_all(cx, feed.as_deref(), folder.as_deref(), before.as_deref());
    }

    pub fn do_mark_all(&mut self, cx: &mut Cx<Self>, feed: Option<&str>, folder: Option<&str>, before: Option<&str>) {
        self.flush_read();
        match store::mark_all_read(&self.db, USER, feed, folder, before) {
            Ok(_) => self.changed(cx),
            Err(e) => self.fail("plugin.feeds.toast.saveFailed", e),
        }
    }

    // ---------- Network ----------

    pub fn refresh(&mut self, cx: &mut Cx<Self>, feed: Option<String>) {
        self.net.start(net::Job::Now(feed));
        self.spinning = true;
        self.mark_hit(cx, Hit::Act(Act::Refresh));
    }

    pub fn subscribe(&mut self, url: String, folder_id: Option<String>, from: SubFrom) {
        self.subs.push_back(from);
        self.net.start(net::Job::Subscribe { url, folder_id, title: None });
    }

    /// When the next scheduled refresh is due, from the database.
    fn schedule(&mut self) {
        self.refresh_at = net::next_due(&self.db).map(|at| {
            let wait = (at - chrono::Utc::now()).to_std().unwrap_or(Duration::ZERO);
            Instant::now() + wait
        });
    }

    fn net_done(&mut self, cx: &mut Cx<Self>) {
        for done in self.net.take() {
            match done {
                net::Done::Refreshed { manual, feed, new_items, errors, busy, .. } => {
                    if manual {
                        self.spinning = false;
                        self.mark_hit(cx, Hit::Act(Act::Refresh));
                        if !busy {
                            self.info(if new_items > 0 { i18n::tp("plugin.feeds.toast.newItems", new_items as i64, &[]) } else { t("plugin.feeds.toast.noNew").to_string() });
                            if let (Some(_), Some((_, msg))) = (&feed, errors.first()) {
                                self.error(msg.clone());
                            }
                        }
                    }
                    // A scheduled run changes the list under the reader only when
                    // it is at the top; the counts follow always.
                    let keep = !manual;
                    if manual || self.list_scroll.offset() < 1.0 {
                        self.reload_all(cx, keep);
                    } else {
                        self.load_overview();
                        self.relayout(cx);
                    }
                    if new_items > 0 || manual {
                        notify_widgets();
                    }
                    self.schedule();
                    if busy {
                        self.refresh_at = Some(Instant::now() + BUSY_RETRY);
                    }
                }
                net::Done::Subscribed(res) => {
                    let from = self.subs.pop_front().unwrap_or(SubFrom::Add);
                    self.subscribed(cx, res, from);
                }
                net::Done::Extracted { id, result } => {
                    if let Some(a) = &mut self.art {
                        if a.item.id == id {
                            a.extracting = false;
                        }
                    }
                    match result {
                        Ok(()) => {
                            if self.art.as_ref().is_some_and(|a| a.item.id == id) {
                                if let Ok(it) = store::item(&self.db, USER, &id) {
                                    self.art = Some(reader::Article::new(it));
                                }
                            }
                        }
                        Err(e) => self.fail("plugin.feeds.toast.fullTextFailed", e),
                    }
                    self.relayout(cx);
                }
                net::Done::Downloaded { id, ok } => {
                    if !ok && store::item(&self.db, USER, &id).is_ok_and(|i| i.download_state == "error") {
                        self.fail("plugin.feeds.toast.downloadFailed", &id);
                    }
                    self.changed(cx);
                }
            }
        }
    }

    fn subscribed(&mut self, cx: &mut Cx<Self>, res: Result<net::SubResult, String>, from: SubFrom) {
        match (res, from) {
            (Ok(net::SubResult::Feed { id, title, existed }), from) => {
                self.suggestions.iter_mut().filter(|s| matches!(&from, SubFrom::Suggestion(u) if *u == s.url)).for_each(|s| {
                    s.subscribed = true;
                    s.busy = false;
                });
                self.dialogs_subscribed(&from, &id);
                self.load_overview();
                match from {
                    SubFrom::Add => {
                        let key = if existed { "plugin.feeds.toast.alreadySubscribed" } else { "plugin.feeds.toast.subscribed" };
                        self.info(i18n::tf(key, &[("name", &title)]));
                        self.select_scope(cx, Scope::Feed(id));
                    }
                    SubFrom::Suggestion(_) => {
                        self.load_items(true);
                        self.relayout(cx);
                    }
                }
                self.schedule();
                notify_widgets();
            }
            (Ok(net::SubResult::Choices(list)), SubFrom::Add) => {
                self.dialogs_choices(list);
                self.relayout(cx);
            }
            (Ok(net::SubResult::Choices(list)), SubFrom::Suggestion(url)) => match list.into_iter().next() {
                Some((first, _)) => self.subscribe(first, None, SubFrom::Suggestion(url)),
                None => {
                    self.unbusy_suggestion(&url);
                    self.fail("plugin.feeds.toast.subscribeFailed", "no feed");
                }
            },
            (Err(e), from) => {
                if let SubFrom::Suggestion(url) = &from {
                    self.unbusy_suggestion(url);
                }
                self.dialogs_subscribe_failed();
                self.fail("plugin.feeds.toast.subscribeFailed", e);
                self.relayout(cx);
            }
        }
    }

    fn unbusy_suggestion(&mut self, url: &str) {
        for s in self.suggestions.iter_mut().filter(|s| s.url == url) {
            s.busy = false;
        }
    }

    /// A welcome or dialog suggestion's subscribe button.
    pub fn subscribe_suggestion(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(s) = self.suggestions.get_mut(i) else { return };
        if s.subscribed || s.busy {
            return;
        }
        s.busy = true;
        let url = s.url.clone();
        self.subscribe(url.clone(), None, SubFrom::Suggestion(url));
        cx.mark(self.id);
    }

    pub fn extract(&mut self, cx: &mut Cx<Self>) {
        let Some(a) = &mut self.art else { return };
        if a.extracting || !a.item.full_content.is_empty() {
            return;
        }
        a.extracting = true;
        let id = a.item.id.clone();
        self.net.start(net::Job::Extract(id));
        self.relayout(cx);
    }

    /// Plays an episode (the downloaded file, else the publisher's address):
    /// audio in Lite's music player, video (or audio without Music) in the
    /// system's player.
    pub fn play(&mut self, id: &str) {
        let Ok(it) = store::item(&self.db, USER, id) else { return };
        let target = it.play_url();
        if !play_in_music(&it, false) && !open_external(&target) {
            self.fail("plugin.feeds.toast.playFailed", target);
        }
    }

    /// The download button of an episode: start, cancel or remove.
    pub fn download_button(&mut self, cx: &mut Cx<Self>, id: &str) {
        let Ok(it) = store::item(&self.db, USER, id) else { return };
        match it.download_state.as_str() {
            "downloading" | "queued" => self.remove_download(cx, id),
            "done" => self.confirm(cx, t("plugin.feeds.confirm.removeDownload").to_string(), t("plugin.feeds.download.remove"), true, dialogs::ConfirmFor::RemoveDownload(id.to_string())),
            _ => {
                let home = std::env::var("HOME").ok();
                match service::queue_download(&self.db, USER, id, home.as_deref()) {
                    Ok((_, Some(path))) => {
                        self.net.download(id.to_string(), path);
                        self.changed(cx);
                    }
                    Ok((_, None)) => self.changed(cx),
                    Err(e) => self.fail("plugin.feeds.toast.downloadFailed", e),
                }
            }
        }
    }

    pub fn remove_download(&mut self, cx: &mut Cx<Self>, id: &str) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
        let res = match rt {
            Ok(rt) => rt.block_on(service::delete_download(&self.db, USER, id)).map(|_| ()).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = res {
            self.fail("plugin.feeds.toast.saveFailed", e);
        }
        self.changed(cx);
    }

    /// Downloads left unfinished by a closed window start again.
    fn resume_downloads(&mut self) {
        let Ok(list) = store::unfinished_downloads(&self.db) else { return };
        for (id, _, path) in list {
            if path.is_empty() {
                let _ = store::set_download(&self.db, &id, "error", 0.0, None);
            } else {
                self.net.download(id, PathBuf::from(path));
            }
        }
    }

    /// `debug …` messages drive the window for the screenshot tests (the
    /// headless compositor has no pointer): `click X Y`, `right X Y`,
    /// `scroll X Y DY`, `type TEXT`, `key enter|esc|tab|up|down`.
    fn debug(&mut self, cx: &mut Cx<Self>, d: &str) {
        let mut w = d.split(' ');
        let verb = w.next().unwrap_or("");
        let num = |s: Option<&str>| s.and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        let id = self.id;
        match verb {
            "click" | "right" => {
                let (x, y) = (num(w.next()), num(w.next()));
                let button = if verb == "right" { BTN_RIGHT } else { BTN_LEFT };
                App::pointer(self, cx, id, Pointer::Motion { x, y });
                App::pointer(self, cx, id, Pointer::Press { button, x, y });
                App::pointer(self, cx, id, Pointer::Release { button, x, y });
            }
            "scroll" => {
                let (x, y, dy) = (num(w.next()), num(w.next()), num(w.next()));
                App::pointer(self, cx, id, Pointer::Motion { x, y });
                App::pointer(self, cx, id, Pointer::Scroll { dy });
            }
            "type" => {
                for ch in d["type".len()..].trim_start().chars() {
                    App::key(self, cx, Key { code: 0, ch: Some(ch), letter: None, ctrl: false, shift: false, alt: false });
                }
            }
            "key" => {
                let c = match w.next().unwrap_or("") {
                    "enter" => code::ENTER,
                    "esc" => code::ESC,
                    "tab" => code::TAB,
                    "up" => code::UP,
                    "down" => code::DOWN,
                    _ => return,
                };
                App::key(self, cx, Key { code: c, ch: None, letter: None, ctrl: false, shift: false, alt: false });
            }
            _ => {}
        }
    }

    // ---------- Layout ----------

    pub fn layout(&mut self) {
        let (w, h) = (self.w, self.h);
        if w < 1.0 {
            return;
        }
        let narrow = w <= chrome::NARROW;
        let whole = (0.0, 0.0, w, h);
        let sources = self.tab == Tab::Sources && !self.feeds.is_empty();
        let mut l = Lay { narrow, list: self.art.is_none(), rail: sources && self.art.is_none(), body: whole, art: whole, ..Lay::default() };
        if l.rail {
            if narrow {
                // One of the two at a time.
                l.list = self.listing || !self.query.is_empty();
                l.rail = !l.list;
                l.side = (8.0, parts::SIDE_TOP, w - 16.0, h - parts::SIDE_TOP);
            } else {
                l.ground = (0.0, 0.0, parts::SIDE_W, h);
                l.side = (0.0, parts::SIDE_TOP, parts::SIDE_W, h - parts::SIDE_TOP);
                l.body = (parts::SIDE_W, 0.0, w - parts::SIDE_W, h);
            }
        }
        l.tags = l.list && self.tab != Tab::Saved;
        self.lay = l;
        let active = self.active_tags();
        self.tags.set_active(active);
        let pages = pages();
        let fill = self.fill(&pages);
        self.top.layout(&self.text, w, &fill);
        self.layout_side();
        self.layout_list();
        self.layout_article();
        self.was_barred = self.barred();
    }

    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        self.retint(cx);
        self.fx.reset();
        cx.mark(self.id);
    }

    /// The rows changed (read, star): the page repaints.
    pub fn relayout_rows(&mut self, cx: &mut Cx<Self>) {
        self.layout_list();
        self.layout_article();
        cx.mark(self.id);
    }

    /// The room at the sides of a page.
    pub fn pad(&self) -> f32 {
        parts::page_pad(self.w)
    }

    /// The picture of the page's head: empty when it has none.
    pub fn head_art(&self) -> &str {
        if !self.settings.proxy_images {
            return "";
        }
        match &self.art {
            Some(a) if a.item.image_url.is_empty() && a.item.is_media() => &a.item.feed_icon,
            Some(a) => &a.item.image_url,
            None if self.hero() => &self.rows[0].image,
            None => "",
        }
    }

    /// Gives the window the tint of what it shows.
    fn retint(&mut self, cx: &mut Cx<Self>) {
        if self.head_art() != self.head_shown {
            // Another page: its picture, not the last one while that is on its way.
            self.head_shown = self.head_art().to_string();
            if let Some(b) = &mut self.backs {
                b.forget(0);
            }
        }
        let made = self.backs.as_ref().filter(|_| !self.head_shown.is_empty()).and_then(|b| b.tint(0));
        cx.set_tint(self.id, Some(made.unwrap_or(OWN)));
    }

    /// Paints the head of the page, or of the article, from `top` on.
    pub fn paint_head(&mut self, cv: &mut Canvas, top: f32) {
        let url = self.head_art().to_string();
        let feed = self.art.as_ref().map(|a| &a.item.feed_id).or(self.rows.first().map(|r| &r.feed_id));
        let private_ok = self.feeds.iter().find(|f| Some(&f.id) == feed).is_some_and(|f| Self::private_feed(&f.url));
        let spec = self.head.spec(cv.scale());
        let made = match &mut self.backs {
            Some(b) if !url.is_empty() => {
                let id = url.clone();
                b.head(0, &id, &spec, move || Box::new(move || images::whole(&url, private_ok)))
            }
            _ => None,
        };
        let fx = &self.fx;
        self.head.paint(cv, &mut self.text, top, made.as_deref(), |i| fx.get(Hit::HeadAct(i as u8)));
    }

    /// Whether the page is scrolled so far that the top is a bar.
    pub fn barred(&self) -> bool {
        let headed = self.art.is_some() || self.hero();
        let off = if self.art.is_some() { self.art_scroll.offset() } else if self.lay.list { self.list_scroll.offset() } else { 0.0 };
        // A page with no head has its heading right under the top.
        if headed { top::scrolled(off) } else { off > 14.0 }
    }

    /// Repaints the page after a scroll; all of the window when its head became a bar.
    fn mark_page(&mut self, cx: &mut Cx<Self>) {
        let bar = self.barred();
        if std::mem::replace(&mut self.was_barred, bar) == bar {
            cx.mark_area(self.id, if self.art.is_some() { self.lay.art } else { self.lay.body });
        } else {
            cx.mark(self.id);
        }
    }

    /// The page scrolled, or is on its way: its pixels move.
    fn mark_scrolled(&mut self, cx: &mut Cx<Self>) {
        if self.barred() != self.was_barred {
            self.mark_page(cx);
        } else if self.art.is_some() {
            cx.mark_scroll(self.id, self.lay.art, &self.art_scroll);
        } else if self.lay.list {
            cx.mark_scroll(self.id, self.lay.body, &self.list_scroll);
        }
    }

    /// All the window can do beside the open article.
    pub fn head_actions(&self) -> Vec<Action<'static, Act>> {
        vec![
            Action::named(Act::Add, "ui/plus", t("plugin.feeds.action.add")),
            Action::named(Act::MarkAll, "ui/check", t("plugin.feeds.action.markAllRead")),
            Action::named(Act::Refresh, "ui/refresh", t("plugin.feeds.action.refresh")),
            Action::named(Act::Settings, "ui/settings", t("plugin.feeds.action.settings")),
        ]
    }

    /// What the top of the window has now.
    fn fill<'a>(&self, pages: &'a [(Hit, &'static str, &'static str); 3]) -> Fill<'a, Hit> {
        let sources = self.tab == Tab::Sources && self.art.is_none();
        let act = |a: Act, icon, key| Action::named(Hit::Act(a), icon, t(key));
        let mut actions = Vec::with_capacity(3);
        if sources && !self.feeds.is_empty() {
            actions.push(act(Act::Tags, "ui/filter", "lite.feeds.topics").active(self.tags.is_open()));
            actions.push(act(Act::MarkAll, "ui/check", "plugin.feeds.action.markAllRead"));
        }
        actions.push(act(Act::Refresh, "ui/refresh", "plugin.feeds.action.refresh").active(self.spinning));
        Fill {
            pages,
            page: TABS.iter().position(|t| *t == self.tab).unwrap_or(0),
            back: (self.art.is_some() || self.lay.narrow && sources && self.lay.list && !self.feeds.is_empty()).then(|| (Hit::Back, t("lite.feeds.back"))),
            search: Some((Hit::Search, t("plugin.feeds.search"))),
            searching: self.art.is_none() && (self.search.focused || !self.search.is_empty()),
            actions,
            settings: Some((Hit::Act(Act::Settings), t("plugin.feeds.action.settings"))),
            new: (sources || self.feeds.is_empty()).then(|| (Hit::Act(Act::Add), "ui/plus", t("plugin.feeds.action.add"))),
        }
    }

    /// What can be done with the open article.
    pub fn art_actions(&self) -> Vec<Action<'static, Act>> {
        let Some(a) = &self.art else { return Vec::new() };
        let it = &a.item;
        let mut v = vec![
            Action::named(Act::Star, "ui/pin", t(if it.starred { "plugin.feeds.action.unstar" } else { "plugin.feeds.action.star" })).active(it.starred),
        ];
        if !it.url.is_empty() {
            v.push(Action::named(Act::Open, "ui/link", t("plugin.feeds.action.openOriginal")));
            if !it.is_media() {
                let loaded = !it.full_content.is_empty();
                v.push(Action::named(Act::Full, "ui/doc", t(if loaded { "plugin.feeds.action.fullTextLoaded" } else { "plugin.feeds.action.fullText" })).disabled(loaded || a.extracting).active(loaded || a.extracting));
            }
        }
        if it.is_media() {
            let queued = it.queue_pos.is_some();
            v.push(Action::named(Act::Queue, "ui/list-ordered", t(if queued { "plugin.feeds.action.unqueue" } else { "plugin.feeds.action.queue" })).active(queued));
            let (icon, key) = match it.download_state.as_str() {
                "downloading" | "queued" => ("ui/stop", "plugin.feeds.download.cancel"),
                "done" => ("ui/check", "plugin.feeds.download.remove"),
                "error" => ("ui/warning", "plugin.feeds.download.retry"),
                _ => ("ui/download", "plugin.feeds.download.start"),
            };
            v.push(Action::named(Act::Download, icon, t(key)).active(it.download_state == "done"));
        }
        v.push(Action::named(Act::Read, "ui/eye", t(if it.read { "plugin.feeds.action.markUnread" } else { "plugin.feeds.action.markRead" })));
        v
    }

    fn modal_open(&self) -> bool {
        self.popup.is_some() || !self.dialogs.is_empty() || self.any_menu() || self.ctx.is_some()
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        let from = if self.modal_open() { self.modal_from.min(self.hits.len()) } else { 0 };
        self.hits[from..].iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn any_menu(&self) -> bool {
        self.top.bar.menu_open()
    }

    fn rect_of(&self, h: Hit) -> Option<R> {
        self.hits.iter().find(|(_, x)| *x == h).map(|(r, _)| *r)
    }

    fn mark_hit(&self, cx: &mut Cx<Self>, h: Hit) {
        if let Some(r) = self.rect_of(h) {
            let r = match h {
                Hit::Row(_) => (r.0 - parts::ROW_PAD, r.1 - 1.0, r.2 + 2.0 * parts::ROW_PAD, r.3 + 2.0),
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
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        let mut hits = std::mem::take(&mut self.hits);
        hits.clear();
        if self.art.is_some() {
            self.paint_article(cv, &mut hits);
        } else {
            if self.lay.rail {
                if self.lay.narrow {
                    lite_ui::head::still_tone(cv, (0.0, 0.0, self.w, 330.0));
                }
                self.paint_side(cv, &mut hits);
            }
            if self.lay.list {
                self.paint_list(cv, &mut hits);
                self.place_tags();
                self.tags.paint_row(cv, &mut self.text);
                let b = self.lay.body;
                let y = if self.was_barred { top::H } else { 0.0 };
                self.list_scroll.paint_bar(cv, (b.0, y, b.2, b.3 - y));
            }
        }
        self.paint_top(cv, &mut hits);
        self.modal_from = hits.len();
        self.paint_menus(cv, &mut hits);
        self.tags.paint_menu(cv, &mut self.text);
        self.paint_dialogs(cv, &mut hits);
        self.paint_popup(cv, &mut hits);
        if let Some((m, _)) = &self.ctx {
            hits.push((m.rect, Hit::Modal));
            m.paint(cv, &mut self.text);
        }
        if let Some((fc, _)) = &mut self.chooser {
            fc.paint(cv, &mut self.text);
        }
        self.toast.paint(cv, &mut self.text);
        self.hits = hits;
        self.want_images(cv.scale());
    }

    fn paint_top(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let pages = pages();
        let fill = self.fill(&pages);
        hits.extend(self.top.hits().map(|(r, h)| (r, h.unwrap_or(Hit::More))));
        let field = self.top.field;
        if let Some(r) = field {
            hits.push((r, Hit::Search));
            hits.extend(field::search_parts(r, !self.search.is_empty()).clear.map(|c| (c, Hit::SearchClear)));
        }
        if !cv.visible(0.0, 0.0, self.w, top::H + lite_ui::button::KEY_REACH) {
            return;
        }
        let bar = self.barred();
        let url = self.head_art().to_string();
        let picture = if bar && !url.is_empty() { self.images.get(&(url, list::MINI_FIT.at(cv.scale()))) } else { None };
        let title = match &self.art {
            Some(a) => a.item.title.clone(),
            None if self.tab == Tab::Sources => self.scope_title(),
            None => fill.pages[fill.page].1.to_string(),
        };
        let fx = &self.fx;
        self.top.paint(cv, &mut self.text, &fill, Some(Mini { picture: picture.as_deref(), title: &title }), bar, |h| fx.get(h), fx.get(Hit::More));
        if let Some(r) = field {
            field::search_bar(cv, &mut self.text, r, &self.search, if r.2 < 90.0 { "" } else { t("plugin.feeds.search") }, fx.get(Hit::Search), fx.get(Hit::SearchClear));
        }
    }

    /// The open More menu of the top.
    fn paint_menus(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        if !self.top.bar.menu_open() {
            return;
        }
        hits.extend(self.top.bar.menu_rows().map(|(r, i)| (r, Hit::MoreRow(i as u8))));
        let pages = pages();
        let fill = self.fill(&pages);
        let fx = &self.fx;
        self.top.paint_menu(cv, &mut self.text, &fill, |i| fx.get(Hit::MoreRow(i as u8)));
    }

    /// The pictures on screen (or about to be), for scale `s`: asked for when the list changed.
    fn want_images(&mut self, s: f32) {
        let mut reqs = Vec::new();
        self.side_images(&mut reqs);
        self.list_images(&mut reqs);
        self.article_images(&mut reqs);
        let url = self.head_art();
        if self.barred() && !url.is_empty() {
            reqs.push(images::Req { url: url.to_string(), fit: list::MINI_FIT, private_ok: false });
        }
        for r in &mut reqs {
            r.fit = r.fit.at(s);
        }
        let keys: Vec<images::Key> = reqs.iter().map(|r| (r.url.clone(), r.fit)).collect();
        if keys != self.wanted {
            self.wanted = keys;
            self.images.want(reqs);
        }
    }

    /// Whether the feed `feed_url` is on a private address (its pictures may be too).
    pub fn private_feed(url: &str) -> bool {
        lite_feeds_core::fetch::check_url(url).map(|u| lite_feeds_core::fetch::is_private_host(&u)).unwrap_or(false)
    }

    // ---------- Actions ----------

    pub fn set_focus(&mut self, cx: &mut Cx<Self>, f: Focus) {
        if self.focus == f {
            return;
        }
        self.search.focused = false;
        self.dialog_blur();
        match f {
            Focus::Search => self.search.focused = true,
            Focus::Dlg(i) => self.dialog_focus(i),
            Focus::None => {}
        }
        self.focus = f;
        // The field takes the button's place, or gives it back.
        self.layout();
        cx.mark_area(self.id, self.top.area());
        if !self.dialogs.is_empty() {
            cx.mark(self.id);
        }
    }

    fn act(&mut self, cx: &mut Cx<Self>, a: Act) {
        match a {
            Act::Add => self.open_add(cx),
            Act::MarkAll => {
                let (feed, folder) = self.scope_filter();
                self.mark_all_read(cx, feed, folder, None);
            }
            Act::Refresh => self.refresh(cx, None),
            Act::Settings => self.open_settings(cx),
            Act::Tags => _ = self.tags_did(cx, Took { used: true, event: Some(TagEvent::Open), mark: None }),
            Act::Page(p) => self.show_tab(cx, p),
            Act::Star => {
                if let Some((id, s)) = self.art.as_ref().map(|a| (a.item.id.clone(), a.item.starred)) {
                    self.set_star(cx, &id, !s);
                }
            }
            Act::Read => {
                if let Some((id, r)) = self.art.as_ref().map(|a| (a.item.id.clone(), a.item.read)) {
                    self.set_read(cx, &id, !r);
                }
            }
            Act::Open => {
                if let Some(url) = self.art.as_ref().map(|a| a.item.url.clone()) {
                    if !open_external(&url) {
                        self.fail("plugin.feeds.toast.openFailed", url);
                    }
                }
            }
            Act::Full => self.extract(cx),
            Act::Play => {
                if let Some(id) = self.art.as_ref().map(|a| a.item.id.clone()) {
                    self.play(&id);
                }
            }
            Act::Queue => {
                if let Some((id, q)) = self.art.as_ref().map(|a| (a.item.id.clone(), a.item.queue_pos.is_some())) {
                    self.queue_op(cx, if q { "remove" } else { "add" }, &id);
                }
            }
            Act::Download => {
                if let Some(id) = self.art.as_ref().map(|a| a.item.id.clone()) {
                    self.download_button(cx, &id);
                }
            }
        }
    }

    pub fn confirm(&mut self, cx: &mut Cx<Self>, msg: String, ok: &str, danger: bool, what: dialogs::ConfirmFor) {
        let mut c = lite_ui::dialog::Confirm::new(msg, ok, t("plugin.feeds.action.cancel"), danger);
        c.layout(&self.text, self.w, self.h);
        self.close_menus();
        self.dialogs.push(Dialog::Confirm(c, what));
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn prompt(&mut self, cx: &mut Cx<Self>, msg: String, value: &str, what: dialogs::PromptFor) {
        let mut p = lite_ui::dialog::Prompt::new(msg, value, t("plugin.feeds.action.save"), t("plugin.feeds.action.cancel"));
        p.layout(&self.text, self.w, self.h);
        self.close_menus();
        self.dialogs.push(Dialog::Prompt(p, what));
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn choose(&mut self, cx: &mut Cx<Self>, opts: Options, what: ChooseFor) {
        let mut fc = FileChooser::open(opts.dates(file_date));
        fc.layout(&self.text, self.w, self.h);
        self.close_menus();
        self.chooser = Some((fc, what));
        self.fx.reset();
        cx.mark(self.id);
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
                let Some(p) = paths.into_iter().next() else { return };
                match what {
                    ChooseFor::Import => self.import_from(cx, &p),
                    ChooseFor::Export => self.export_to(&p),
                }
            }
        }
    }

    pub fn ask_import(&mut self, cx: &mut Cx<Self>) {
        let opts = Options::open(false).title(t("plugin.feeds.action.importOpml")).filter(opml_filter()).start(home_folder("Documents"));
        self.choose(cx, opts, ChooseFor::Import);
    }

    pub fn ask_export(&mut self, cx: &mut Cx<Self>) {
        let opts = Options::save("feeds.opml").title(t("plugin.feeds.action.exportOpml")).filter(opml_filter()).start(home_folder("Documents"));
        self.choose(cx, opts, ChooseFor::Export);
    }

    fn import_from(&mut self, cx: &mut Cx<Self>, p: &Path) {
        let text = match std::fs::read(p) {
            Ok(b) if b.len() <= 8 * 1024 * 1024 => String::from_utf8_lossy(&b).into_owned(),
            Ok(_) => return self.fail("plugin.feeds.toast.importFailed", "too large"),
            Err(e) => return self.fail("plugin.feeds.toast.importFailed", e),
        };
        match service::import_opml(&self.db, USER, &text) {
            Ok((added, _)) => {
                self.info(i18n::tp("plugin.feeds.toast.imported", added as i64, &[]));
                self.changed(cx);
                // The new feeds are due: fetched now, in the background.
                self.net.start(net::Job::Due);
            }
            Err(e) => self.fail("plugin.feeds.toast.importFailed", e),
        }
    }

    fn export_to(&mut self, p: &Path) {
        match service::export_opml(&self.db, USER) {
            Ok(text) => match lite_core::paths::write_atomic(p, text.as_bytes()) {
                Ok(()) => self.info(i18n::tf("plugin.feeds.toast.exported", &[("path", &tilde(p))])),
                Err(e) => self.fail("plugin.feeds.toast.exportFailed", e),
            },
            Err(e) => self.fail("plugin.feeds.toast.exportFailed", e),
        }
    }

    fn close_menus(&mut self) -> bool {
        let a = self.top.bar.close_menu().is_some();
        let c = self.popup.take().is_some();
        let d = self.ctx.take().is_some();
        a || c || d
    }

    // ---------- Context menus ----------

    fn open_ctx(&mut self, cx: &mut Cx<Self>, entries: Vec<Entry>, what: CtxFor, x: f32, y: f32) {
        self.close_menus();
        let m = ContextMenu::at(&self.text, entries, x, y, (self.w, self.h));
        self.ctx = Some((m, what));
        self.fx.reset();
        cx.mark(self.id);
    }

    fn danger(mut it: MenuItem) -> MenuItem {
        it.danger = true;
        it
    }

    pub fn side_menu(&mut self, cx: &mut Cx<Self>, i: usize, x: f32, y: f32) {
        let Some(row) = self.side.rows.get(i) else { return };
        let (entries, what) = match row.kind {
            side::SideKind::View(v) => {
                let id = model::VIEWS[v].id;
                if id != "unread" && id != "all" {
                    return self.window_menu(cx, x, y);
                }
                (
                    vec![
                        Entry::Item(MenuItem::new(cm::MARK_ALL, t("plugin.feeds.action.markAllRead"), "ui/check")),
                        Entry::Item(MenuItem::new(cm::REFRESH, t("plugin.feeds.action.refresh"), "ui/refresh")),
                    ],
                    CtxFor::View(id),
                )
            }
            side::SideKind::Folder(g) => {
                let Some(g) = self.groups.get(g) else { return };
                (
                    vec![
                        Entry::Heading(g.name.clone()),
                        Entry::Item(MenuItem::new(cm::MARK_ALL, t("plugin.feeds.action.markAllRead"), "ui/check")),
                        Entry::Item(MenuItem::new(cm::RENAME_FOLDER, t("plugin.feeds.action.renameFolder"), "ui/pencil")),
                        Entry::Separator,
                        Entry::Item(Self::danger(MenuItem::new(cm::DELETE_FOLDER, t("plugin.feeds.action.deleteFolder"), "ui/trash"))),
                    ],
                    CtxFor::Folder(g.id.clone()),
                )
            }
            side::SideKind::Feed(f, _) => {
                let Some(f) = self.feeds.get(f) else { return };
                (
                    vec![
                        Entry::Heading(f.title.clone()),
                        Entry::Item(MenuItem::new(cm::MARK_ALL, t("plugin.feeds.action.markAllRead"), "ui/check")),
                        Entry::Item(MenuItem::new(cm::REFRESH, t("plugin.feeds.action.refresh"), "ui/refresh")),
                        Entry::Item(MenuItem::new(cm::FEED_SETTINGS, t("plugin.feeds.action.editFeed"), "ui/settings")),
                        Entry::Item(MenuItem::new(cm::OPEN_SITE, t("plugin.feeds.action.openSite"), "ui/link").disabled(f.site_url.is_empty())),
                        Entry::Separator,
                        Entry::Item(Self::danger(MenuItem::new(cm::UNSUBSCRIBE, t("plugin.feeds.action.unsubscribe"), "ui/trash"))),
                    ],
                    CtxFor::Feed(f.id.clone()),
                )
            }
            side::SideKind::Heading => return self.window_menu(cx, x, y),
        };
        self.open_ctx(cx, entries, what, x, y);
    }

    pub fn item_menu(&mut self, cx: &mut Cx<Self>, i: usize, x: f32, y: f32) {
        let Some(r) = self.rows.get(i) else { return };
        let mut entries = vec![
            Entry::Item(MenuItem::new(cm::TOGGLE_READ, t(if r.read { "plugin.feeds.action.markUnread" } else { "plugin.feeds.action.markRead" }), "ui/eye")),
            Entry::Item(MenuItem::new(cm::TOGGLE_STAR, t(if r.starred { "plugin.feeds.action.unstar" } else { "plugin.feeds.action.star" }), "ui/star")),
            Entry::Item(MenuItem::new(cm::OPEN_ORIGINAL, t("plugin.feeds.action.openOriginal"), "ui/link").disabled(r.url.is_empty())),
            Entry::Item(MenuItem::new(cm::MARK_OLDER, t("plugin.feeds.action.markOlderRead"), "ui/check")),
        ];
        if let Some(m) = &r.media {
            entries.push(Entry::Separator);
            entries.push(Entry::Item(MenuItem::new(cm::PLAY_NEXT, t("plugin.feeds.action.playNext"), "ui/forward")));
            entries.push(if m.queue_pos.is_some() {
                Entry::Item(MenuItem::new(cm::UNQUEUE, t("plugin.feeds.action.unqueue"), "ui/minus"))
            } else {
                Entry::Item(MenuItem::new(cm::QUEUE, t("plugin.feeds.action.queue"), "ui/plus"))
            });
            entries.push(Entry::Item(MenuItem::new(cm::TOGGLE_PLAYED, t(if m.played { "plugin.feeds.action.markUnplayed" } else { "plugin.feeds.action.markPlayed" }), "ui/check")));
        }
        let id = r.id.clone();
        self.open_ctx(cx, entries, CtxFor::Item(id), x, y);
    }

    /// The window's own menu (LiteAura: the tile's context menu).
    pub fn window_menu(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        let entries = vec![
            Entry::Item(MenuItem::new(cm::ADD, t("plugin.feeds.action.add"), "ui/plus")),
            Entry::Item(MenuItem::new(cm::REFRESH, t("plugin.feeds.action.refresh"), "ui/refresh")),
            Entry::Item(MenuItem::new(cm::MARK_ALL, t("plugin.feeds.action.markAllRead"), "ui/check")),
            Entry::Separator,
            Entry::Item(MenuItem::new(cm::IMPORT, t("plugin.feeds.action.importOpml"), "ui/upload")),
            Entry::Item(MenuItem::new(cm::EXPORT, t("plugin.feeds.action.exportOpml"), "ui/download")),
            Entry::Item(MenuItem::new(cm::SETTINGS, t("plugin.feeds.action.settings"), "ui/settings")),
        ];
        self.open_ctx(cx, entries, CtxFor::Window, x, y);
    }

    fn ctx_action(&mut self, cx: &mut Cx<Self>, what: CtxFor, id: u32) {
        match (what, id) {
            (CtxFor::View(_), cm::MARK_ALL) => self.mark_all_read(cx, None, None, None),
            (CtxFor::View(_) | CtxFor::Window, cm::REFRESH) => self.refresh(cx, None),
            (CtxFor::Window, cm::MARK_ALL) => {
                let (feed, folder) = self.scope_filter();
                self.mark_all_read(cx, feed, folder, None);
            }
            (CtxFor::Window, cm::ADD) => self.open_add(cx),
            (CtxFor::Window, cm::IMPORT) => self.ask_import(cx),
            (CtxFor::Window, cm::EXPORT) => self.ask_export(cx),
            (CtxFor::Window, cm::SETTINGS) => self.open_settings(cx),
            (CtxFor::Feed(f), cm::MARK_ALL) => self.mark_all_read(cx, Some(f), None, None),
            (CtxFor::Feed(f), cm::REFRESH) => self.refresh(cx, Some(f)),
            (CtxFor::Feed(f), cm::FEED_SETTINGS) => self.open_feed_settings(cx, &f),
            (CtxFor::Feed(f), cm::OPEN_SITE) => {
                if let Some(url) = self.feeds.iter().find(|x| x.id == f).map(|x| x.site_url.clone()) {
                    open_external(&url);
                }
            }
            (CtxFor::Feed(f), cm::UNSUBSCRIBE) => self.ask_unsubscribe(cx, &f),
            (CtxFor::Folder(g), cm::MARK_ALL) => self.mark_all_read(cx, None, Some(g), None),
            (CtxFor::Folder(g), cm::RENAME_FOLDER) => {
                let name = self.folders.iter().find(|(id, _)| *id == g).map(|(_, n)| n.clone()).unwrap_or_default();
                self.prompt(cx, t("plugin.feeds.folder.namePrompt").to_string(), &name, dialogs::PromptFor::RenameFolder(g));
            }
            (CtxFor::Folder(g), cm::DELETE_FOLDER) => {
                let name = self.folders.iter().find(|(id, _)| *id == g).map(|(_, n)| n.clone()).unwrap_or_default();
                let msg = i18n::tf("plugin.feeds.confirm.deleteFolder", &[("name", &name)]);
                self.confirm(cx, msg, t("plugin.feeds.action.deleteFolder"), true, dialogs::ConfirmFor::DeleteFolder(g));
            }
            (CtxFor::Item(id), cmd) => {
                let Some(r) = self.rows.iter().find(|r| r.id == id).cloned() else { return };
                match cmd {
                    cm::TOGGLE_READ => self.set_read(cx, &id, !r.read),
                    cm::TOGGLE_STAR => self.set_star(cx, &id, !r.starred),
                    cm::OPEN_ORIGINAL => {
                        open_external(&r.url);
                    }
                    cm::MARK_OLDER => {
                        let (feed, folder) = self.scope_filter();
                        self.mark_all_read(cx, feed, folder, Some(r.sort_at.clone()));
                    }
                    cm::PLAY_NEXT => self.queue_op(cx, "next", &id),
                    cm::QUEUE => self.queue_op(cx, "add", &id),
                    cm::UNQUEUE => self.queue_op(cx, "remove", &id),
                    cm::TOGGLE_PLAYED => self.set_played(cx, &id, !r.media.as_ref().is_some_and(|m| m.played)),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub fn ask_unsubscribe(&mut self, cx: &mut Cx<Self>, feed: &str) {
        let name = self.feeds.iter().find(|f| f.id == feed).map(|f| f.title.clone()).unwrap_or_default();
        let msg = i18n::tf("plugin.feeds.confirm.unsubscribe", &[("name", &name)]);
        self.confirm(cx, msg, t("plugin.feeds.action.unsubscribe"), true, dialogs::ConfirmFor::Unsubscribe(feed.to_string()));
    }

    pub fn unsubscribe(&mut self, cx: &mut Cx<Self>, feed: &str) {
        let name = self.feeds.iter().find(|f| f.id == feed).map(|f| f.title.clone()).unwrap_or_default();
        match store::delete_feed(&self.db, USER, feed) {
            Ok(paths) => {
                for p in paths {
                    let _ = std::fs::remove_file(p);
                }
                if self.art.as_ref().is_some_and(|a| a.item.feed_id == feed) {
                    self.art = None;
                }
                if self.source == Scope::Feed(feed.to_string()) {
                    self.source = Scope::View("unread");
                    self.save_prefs();
                }
                self.info(i18n::tf("plugin.feeds.toast.unsubscribed", &[("name", &name)]));
                self.reload_all(cx, false);
                self.schedule();
                notify_widgets();
            }
            Err(e) => self.fail("plugin.feeds.toast.saveFailed", e),
        }
    }

    // ---------- Input ----------

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit, x: f32, y: f32, button: u32) {
        match hit {
            Hit::Search => {
                if self.art.take().is_some() {
                    // The search looks in the page under the article.
                    self.relayout(cx);
                }
                self.set_focus(cx, Focus::Search);
                if let Some(r) = self.top.field {
                    let parts = field::search_parts(r, !self.search.is_empty());
                    self.search.click(&self.text, parts.field, x, 13.5);
                }
                cx.mark_area(self.id, self.top.area());
            }
            Hit::SearchClear => {
                self.search.set("");
                self.set_focus(cx, Focus::Search);
                self.search_changed(cx, true);
            }
            Hit::Act(a) => {
                self.close_menus();
                self.act(cx, a);
            }
            Hit::More => {
                let pages = pages();
                let fill = self.fill(&pages);
                self.top.toggle_menu(&self.text, &fill, (self.w, self.h));
                self.fx.reset();
                cx.mark(self.id);
            }
            Hit::MoreRow(i) => {
                let pages = pages();
                let chosen = self.top.menu_action(&self.fill(&pages), i as usize);
                self.close_menus();
                cx.mark(self.id);
                if let Some(h) = chosen {
                    self.press(cx, h, x, y, button);
                }
            }
            Hit::HeadAct(i) => {
                if self.art.is_some() {
                    if let Some(a) = self.art_act(i as usize) {
                        self.act(cx, a);
                    }
                    return;
                }
                let Some(r) = self.rows.first().cloned() else { return };
                match i {
                    0 if r.media.is_some() => self.play(&r.id),
                    0 => self.open_item(cx, &r.id),
                    1 => self.set_star(cx, &r.id, !r.starred),
                    _ => _ = open_external(&r.url),
                }
            }
            Hit::Side(i) => {
                if button == BTN_RIGHT {
                    return self.side_menu(cx, i as usize, x, y);
                }
                self.press_side(cx, i as usize);
            }
            Hit::Fold(i) => self.toggle_fold(cx, i as usize),
            Hit::Row(i) => {
                if button == BTN_RIGHT {
                    return self.item_menu(cx, i as usize, x, y);
                }
                if let Some(id) = self.rows.get(i as usize).map(|r| r.id.clone()) {
                    self.open_item(cx, &id);
                }
            }
            Hit::RowPlay(i) => {
                if let Some(id) = self.rows.get(i as usize).map(|r| r.id.clone()) {
                    self.play(&id);
                }
            }
            Hit::RowDownload(i) => {
                if let Some(id) = self.rows.get(i as usize).map(|r| r.id.clone()) {
                    self.download_button(cx, &id);
                }
            }
            Hit::Back => {
                self.page_back(cx);
            }
            Hit::ArtText => {
                if button == BTN_LEFT {
                    self.press_article(x, y);
                }
            }
            Hit::Suggest(i) => self.subscribe_suggestion(cx, i as usize),
            Hit::Dlg(d) => self.press_dialog(cx, d, x, y),
            Hit::Popup(i) => self.pick_popup(cx, i as usize),
            Hit::Modal => {}
        }
    }

    fn press_side(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(row) = self.side.rows.get(i) else { return };
        let s = match row.kind {
            side::SideKind::View(v) => Scope::View(model::VIEWS[v].id),
            side::SideKind::Folder(g) => match self.groups.get(g) {
                Some(g) => Scope::Folder(g.id.clone()),
                None => return,
            },
            side::SideKind::Feed(f, _) => match self.feeds.get(f) {
                Some(f) => Scope::Feed(f.id.clone()),
                None => return,
            },
            side::SideKind::Heading => return,
        };
        self.select_scope(cx, s);
    }

    fn toggle_fold(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(side::SideKind::Folder(g)) = self.side.rows.get(i).map(|r| r.kind) else { return };
        let Some(id) = self.groups.get(g).map(|g| g.id.clone()) else { return };
        if !self.collapsed.remove(&id) {
            self.collapsed.insert(id);
        }
        self.save_prefs();
        self.layout_side();
        self.fx.reset();
        cx.mark_area(self.id, self.lay.side);
    }

    /// Out of the article, or of the articles of a source in a narrow window.
    fn page_back(&mut self, cx: &mut Cx<Self>) -> bool {
        if self.art.take().is_none() {
            if !(self.lay.narrow && self.tab == Tab::Sources && self.listing) {
                return false;
            }
            self.listing = false;
        }
        self.relayout(cx);
        true
    }

    /// The search text changed: the list follows after a pause (`now`: at once).
    fn search_changed(&mut self, cx: &mut Cx<Self>, now: bool) {
        cx.mark_area(self.id, self.top.area());
        if now {
            self.apply_search(cx);
        } else {
            self.search_due = Some(Instant::now() + SEARCH_DELAY);
        }
    }

    /// The tags in use: the feed or folder shown when it is pinned (the list's
    /// title names it already), a search kept as a tag.
    fn active_tags(&self) -> Vec<Tag> {
        let scope = Tag::new(self.scope.key(), "", "");
        let q = Tag::saved(self.query.trim());
        let groups = model::tag_groups(&self.folders, self.feeds.iter().map(|f| (f.id.as_str(), f.title.as_str(), f.kind == "podcast")));
        let known = groups.into_iter().flat_map(|g| g.tags).find(|t| t.id == scope.id);
        known.into_iter().chain((!self.query.trim().is_empty()).then_some(q)).filter(|t| self.tags.pins.has(&t.id)).collect()
    }

    /// What the tags control says: opens its menu, applies or clears a tag.
    fn tags_did(&mut self, cx: &mut Cx<Self>, took: Took) -> bool {
        if let Some(r) = took.mark {
            cx.mark_area(self.id, r);
        }
        match took.event {
            Some(TagEvent::Open) => {
                self.set_focus(cx, Focus::None);
                let groups = model::tag_groups(&self.folders, self.feeds.iter().map(|f| (f.id.as_str(), f.title.as_str(), f.kind == "podcast")));
                let at = self.top.rect_of(Hit::Act(Act::Tags)).or(self.top.bar.more);
                self.tags.open(&self.text, (self.w, self.h), at, groups, self.search.text());
                cx.mark(self.id);
            }
            Some(TagEvent::Apply(t)) => {
                if let Some(q) = t.text() {
                    // A topic is looked for in every feed.
                    self.select_scope(cx, Scope::View("all"));
                    self.search.set(q);
                    self.apply_search(cx);
                    self.relayout(cx);
                } else {
                    self.select_scope(cx, Scope::parse(&t.id));
                }
            }
            Some(TagEvent::Clear(t)) => {
                if t.text().is_some() {
                    self.search.set("");
                    self.apply_search(cx);
                } else {
                    self.select_scope(cx, Scope::View("all"));
                }
            }
            Some(TagEvent::Changed) => self.relayout(cx),
            Some(TagEvent::Extra(..)) | None => {}
        }
        took.used
    }

    fn apply_search(&mut self, cx: &mut Cx<Self>) {
        self.search_due = None;
        if self.search.text() == self.query {
            return;
        }
        self.flush_read();
        self.query = self.search.text().to_string();
        self.load_items(false);
        self.relayout(cx);
    }

    /// j and k: the next or previous article of the list.
    fn step_item(&mut self, cx: &mut Cx<Self>, step: i32) {
        let cur = self.art.as_ref().and_then(|a| self.row_index(&a.item.id));
        let Some(next) = model::step_index(cur, step, self.rows.len()) else { return };
        if Some(next) == cur {
            return;
        }
        if step > 0 && next + 3 >= self.rows.len() {
            self.load_more();
        }
        let id = self.rows[next].id.clone();
        self.open_item(cx, &id);
    }

    fn key_search(&mut self, cx: &mut Cx<Self>, k: Key) {
        match k.code {
            code::ESC => {
                if self.search.is_empty() {
                    self.set_focus(cx, Focus::None);
                } else {
                    self.search.set("");
                    self.search_changed(cx, true);
                }
            }
            code::DOWN => {
                self.set_focus(cx, Focus::None);
                self.apply_search(cx);
                self.step_item(cx, 1);
            }
            _ => match self.search.key(k) {
                FieldEvent::Changed => self.search_changed(cx, false),
                FieldEvent::Submit => {
                    self.apply_search(cx);
                    if let Some(id) = self.rows.first().map(|r| r.id.clone()) {
                        self.set_focus(cx, Focus::None);
                        self.open_item(cx, &id);
                    }
                }
                FieldEvent::Moved => cx.mark_area(self.id, self.top.area()),
                FieldEvent::Ignored => {}
            },
        }
    }

    /// Scrolls what is open: the article, or the list.
    fn scroll_page(&mut self, cx: &mut Cx<Self>, dy: f32) {
        if self.art.is_some() {
            if self.art_scroll.by(dy) {
                self.mark_scrolled(cx);
            }
        } else if self.lay.list && self.list_scroll.by(dy) {
            self.list_scrolled(cx);
        }
    }

    fn key_plain(&mut self, cx: &mut Cx<Self>, k: Key) {
        match k.code {
            code::ESC => {
                self.page_back(cx);
                return;
            }
            code::DOWN => return self.step_item(cx, 1),
            code::UP => return self.step_item(cx, -1),
            code::PAGE_DOWN => return self.scroll_page(cx, self.h * 0.85),
            code::PAGE_UP => return self.scroll_page(cx, -self.h * 0.85),
            code::HOME => {
                if self.art.is_some() {
                    self.art_scroll.jump(0.0);
                } else {
                    self.list_scroll.jump(0.0);
                }
                self.mark_page(cx);
                return;
            }
            _ => {}
        }
        if k.alt {
            return;
        }
        let cur = self.art.as_ref().map(|a| (a.item.id.clone(), a.item.starred, a.item.read, a.item.url.clone()));
        match k.text() {
            Some('j') => self.step_item(cx, 1),
            Some('k') => self.step_item(cx, -1),
            Some('s') => {
                if let Some((id, starred, _, _)) = cur {
                    self.set_star(cx, &id, !starred);
                }
            }
            Some('m') => {
                if let Some((id, _, read, _)) = cur {
                    self.set_read(cx, &id, !read);
                }
            }
            Some('o' | 'v') => {
                if let Some((_, _, _, url)) = cur.filter(|c| !c.3.is_empty()) {
                    open_external(&url);
                }
            }
            Some('r') => self.refresh(cx, None),
            Some('A') => self.act(cx, Act::MarkAll),
            Some('/') => {
                if self.art.take().is_some() {
                    self.relayout(cx);
                }
                self.set_focus(cx, Focus::Search);
            }
            Some(' ') => {
                let dy = if k.shift { -1.0 } else { 1.0 } * self.h * 0.85;
                self.scroll_page(cx, dy);
            }
            _ => {}
        }
    }

    fn paste(&mut self, cx: &mut Cx<Self>, s: &str) {
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.paste(s);
            return self.chooser_event(cx, ev);
        }
        let line: String = s.replace(['\n', '\r'], " ");
        if !self.dialogs.is_empty() {
            return self.dialog_paste(cx, &line);
        }
        if self.focus == Focus::Search {
            self.search.insert(line.trim());
            self.search_changed(cx, false);
        }
    }

    /// The list scrolled: rows scrolled past are read, the next page loads near the end.
    fn list_scrolled(&mut self, cx: &mut Cx<Self>) {
        self.mark_scrolled(cx);
        self.read_scrolled_past(cx);
        let off = self.list_scroll.offset();
        if self.has_more && off + self.lay.body.3 > self.list.height - 400.0 {
            self.load_more();
            cx.mark_area(self.id, self.lay.body);
        }
    }
}

impl Feeds {
    /// The top bar's window menu: the pages, what the window can do, then the open
    /// article's.
    fn menu_list(&self) -> Vec<(Act, chrome::MenuEntry)> {
        let mut v: Vec<(Act, chrome::MenuEntry)> = pages().into_iter().zip(TABS).map(|((_, name, icon), p)| (Act::Page(p), chrome::MenuEntry::section(0, name, Some(icon), self.tab == p))).collect();
        v.extend(chrome::from_actions(&self.head_actions()));
        v.extend(chrome::from_actions(&self.art_actions()));
        use chrome::{Spot, Title};
        chrome::arrange(v, |a| match a {
            Act::Add | Act::Download => Spot::new(Title::File),
            Act::Refresh => Spot::new(Title::File).keys("Ctrl+R"),
            Act::Settings => Spot::new(Title::App),
            Act::Star => Spot::new(Title::Edit).keys("S").line(),
            Act::Read => Spot::new(Title::Edit).keys("M"),
            Act::MarkAll => Spot::new(Title::Edit),
            Act::Open | Act::Full | Act::Tags | Act::Page(_) => Spot::new(Title::View),
            Act::Play | Act::Queue => Spot::new(Title::Playback),
        })
    }
}

impl App for Feeds {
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
        self.close_menus();
        self.layout();
        self.retint(cx);
        self.tags.resize((self.w, self.h));
        self.layout_dialogs();
        if let Some((fc, _)) = &mut self.chooser {
            fc.layout(&self.text, self.w, self.h);
        }
        if let Some(id) = self.open_later.take() {
            self.open_item(cx, &id);
        }
        if first {
            if std::env::var_os("LITE_FEEDS_TIMING").is_some() {
                eprintln!("{APP}: configured");
            }
            self.resume_downloads();
            self.schedule();
        }
    }

    /// `show` (a second start), `open <id>` (a widget), `refresh` (data
    /// changed elsewhere: the MCP server, the widgets).
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if let Some(id) = msg.strip_prefix("open ") {
            if self.w > 0.0 {
                self.open_item(cx, id.trim());
            } else {
                self.open_later = Some(id.trim().to_string());
            }
        } else if let Some(id) = msg.strip_prefix("download ") {
            // Queued by `podcasts_download`: the window downloads it.
            if let Ok(it) = store::item(&self.db, USER, id.trim()) {
                if it.download_state == "queued" && !it.download_path.is_empty() {
                    self.net.download(it.id.clone(), PathBuf::from(&it.download_path));
                    self.changed(cx);
                }
            }
        } else if msg == "pins" {
            self.tags.reload();
            self.relayout(cx);
        } else if msg == "refresh" {
            self.reload_all(cx, true);
            self.schedule();
        } else if let Some(d) = msg.strip_prefix("debug ") {
            self.debug(cx, d);
        }
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        self.flush_read();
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
        let free = self.dialogs.is_empty() && self.popup.is_none() && self.ctx.is_none() && !self.any_menu();
        if self.tags.is_open() || free {
            // The line is of the page: what went up under the bar is not there.
            let y = if self.was_barred { top::H } else { 0.0 };
            self.tags.view = (0.0, y, self.w, self.h - y);
            let took = self.tags.pointer(&self.text, ev, Some(self.pointer), (self.w, self.h));
            if self.tags_did(cx, took) {
                return;
            }
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if let Some((m, _)) = &mut self.ctx {
                    if m.pointer(&self.text, x, y) {
                        let r = m.area();
                        cx.mark_area(id, r);
                    }
                    return;
                }
                // The head opens its article, but does not light up.
                let head = self.hero();
                let h = self.hit_at(x, y).filter(|h| !matches!(h, Hit::Modal | Hit::ArtText) && !(head && *h == Hit::Row(0)));
                self.fx.hover(h);
            }
            Pointer::Leave => {
                self.fx.hover(None);
            }
            Pointer::Press { button: button @ (BTN_LEFT | BTN_RIGHT), x, y } => {
                if let Some((m, _)) = &mut self.ctx {
                    let click = m.click(&self.text, x, y);
                    match click {
                        Click::Item(cmd) => {
                            let what = self.ctx.take().map(|(_, w)| w);
                            cx.mark(id);
                            if let Some(w) = what {
                                self.ctx_action(cx, w, cmd);
                            }
                        }
                        Click::Inside => cx.mark(id),
                        Click::Outside => {
                            self.ctx = None;
                            self.fx.reset();
                            cx.mark(id);
                        }
                    }
                    return;
                }
                let in_popup = self.popup.as_ref().map(|p| p.menu.contains(x, y));
                let in_menu = self.top.bar.menu_contains(x, y);
                if in_popup == Some(false) || (self.any_menu() && !in_menu) {
                    self.close_menus();
                    self.fx.reset();
                    cx.mark(id);
                    return;
                }
                match self.hit_at(x, y) {
                    Some(h) => self.press(cx, h, x, y, button),
                    None if y < top::H && self.dialogs.is_empty() => {
                        self.set_focus(cx, Focus::None);
                        if button == BTN_LEFT {
                            cx.begin_move(id);
                        }
                    }
                    None if self.dialogs.is_empty() => {
                        self.set_focus(cx, Focus::None);
                        if button == BTN_RIGHT && self.art.is_none() {
                            self.window_menu(cx, x, y);
                        }
                    }
                    None => {}
                }
            }
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                if self.ctx.is_some() {
                    return;
                }
                if let Some(p) = &mut self.popup {
                    if p.menu.contains(x, y) && p.menu.scroll(dy) {
                        let r = p.menu.rect;
                        cx.mark_area(id, inflate(r, 14.0));
                    }
                    return;
                }
                if !self.dialogs.is_empty() {
                    return self.scroll_dialog(cx, dy);
                }
                if self.lay.rail && inside(self.lay.side, x, y) {
                    if self.side_scroll.by(dy) {
                        cx.mark_scroll(id, self.lay.side, &self.side_scroll);
                    }
                } else {
                    self.scroll_page(cx, dy);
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
        if self.ctx.is_some() || self.popup.is_some() || self.any_menu() {
            if k.code == code::ESC {
                self.close_menus();
                self.fx.reset();
                cx.mark(self.id);
            }
            return;
        }
        if !self.dialogs.is_empty() {
            return self.key_dialog(cx, k);
        }
        if k.ctrl && !k.alt {
            match k.letter {
                Some('f') => return self.set_focus(cx, Focus::Search),
                Some('r') => return self.refresh(cx, None),
                _ => {}
            }
            return;
        }
        match self.focus {
            Focus::Search => self.key_search(cx, k),
            _ => self.key_plain(cx, k),
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        if let Some(r) = self.toast.rect {
            if self.toast.expire(now) {
                cx.mark_area(self.id, inflate(r, 14.0));
            }
        }
        if self.toast_new {
            self.toast_new = false;
            if let Some(old) = self.toast.rect {
                cx.mark_area(self.id, inflate(old, 14.0));
            }
            let r = self.toast.place(&self.text, self.w, self.h);
            cx.mark_area(self.id, inflate(r, 14.0));
        }
        if self.search_due.is_some_and(|d| now >= d) {
            self.apply_search(cx);
        }
        if self.read_due.is_some_and(|d| now >= d) {
            self.flush_read();
        }
        if self.refresh_at.is_some_and(|d| now >= d) && self.w > 0.0 {
            self.refresh_at = None;
            if !self.net.refreshing() {
                self.net.start(net::Job::Due);
            }
        }
        if let Some(r) = self.tags.tick(&self.text, (self.w, self.h)) {
            cx.mark_area(self.id, r);
        }
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            self.mark_hit(cx, h);
        }
        if self.lay.rail {
            cx.mark_scroll(self.id, self.lay.side, &self.side_scroll);
        }
        if self.list_scroll.running() {
            self.list_scrolled(cx);
        }
        self.mark_scrolled(cx);
        if self.dialog_scrolling() {
            cx.mark(self.id);
        }
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.tick();
            self.chooser_event(cx, ev);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running
            || self.tags.animating()
            || self.side_scroll.running()
            || self.list_scroll.running()
            || self.art_scroll.running()
            || self.dialog_scrolling()
            || self.chooser.as_ref().is_some_and(|(fc, _)| fc.animating())
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut at: Vec<Instant> = [self.toast.deadline(), self.search_due, self.read_due, self.refresh_at].into_iter().flatten().collect();
        at.extend(self.tags.wake_in().map(|d| now + d));
        // Downloads report their progress through the database: read it each second.
        if self.net.downloading() > 0 {
            at.push(now + Duration::from_secs(1));
        }
        at.into_iter().min().map(|t| t.saturating_duration_since(now) + Duration::from_millis(5))
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = vec![self.net.fd(), self.images.fd()];
        v.extend(self.backs.iter().map(Backdrops::fd));
        if let Some(c) = &self.clip {
            v.push(c.fd());
            v.extend(c.paste_fd());
        }
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        // The pictures of the heads stand between the first two and the clipboard.
        let index = match (index, self.backs.is_some()) {
            (2, true) => {
                if self.backs.as_mut().is_some_and(Backdrops::take) {
                    self.retint(cx);
                    cx.mark(self.id);
                }
                return;
            }
            (i, true) if i > 2 => i - 1,
            (i, _) => i,
        };
        match index {
            0 => self.net_done(cx),
            1 => {
                if self.images.take() {
                    if let Some(a) = &mut self.art {
                        if a.apply_sizes(&self.images.sizes) {
                            self.layout_article();
                        }
                    }
                    cx.mark(self.id);
                }
            }
            2 => {
                if let Some(c) = self.clip.as_mut() {
                    c.dispatch();
                }
            }
            _ => {
                if let Some(s) = self.clip.as_mut().and_then(|c| c.paste_ready()) {
                    self.paste(cx, &s);
                }
            }
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.images.clear();
        self.wanted.clear();
        self.relayout(cx);
    }
}

/// The pages, for the strip of the window's top.
fn pages() -> [(Hit, &'static str, &'static str); 3] {
    [
        (Hit::Act(Act::Page(Tab::ForYou)), t("lite.feeds.foryou"), "ui/star"),
        (Hit::Act(Act::Page(Tab::Sources)), t("lite.feeds.sources"), "ui/broadcast"),
        (Hit::Act(Act::Page(Tab::Saved)), t("lite.feeds.saved"), "ui/pin"),
    ]
}

/// Opens the database (created on first use) under `~/.local/share/lite/feeds`.
pub fn open_db() -> (Db, PathBuf) {
    let dir = lite_core::paths::data_dir("feeds");
    let path = dir.join("feeds.db");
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
    // `lite-feeds --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    let t0 = Instant::now();
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let line = args.join(" ");
    let cmd = match line.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["--widgets"] => {
            let (db, path) = open_db();
            return widget::run(db, path);
        }
        [] | ["show"] => "show".to_string(),
        ["refresh"] => "refresh".to_string(),
        ["open", id] => format!("open {id}"),
        // Screenshot tests: only to a running window.
        ["debug", ..] => std::process::exit(if app::send(APP, &line) { 0 } else { 1 }),
        _ => {
            eprintln!("usage: {APP} [open <article id> | refresh | show | --widgets | --mcp]");
            std::process::exit(2);
        }
    };
    if app::send(APP, &cmd) {
        return;
    }
    let (db, db_path) = open_db();
    let net = net::Net::new(db_path.clone()).unwrap_or_else(|e| {
        eprintln!("{APP}: {e}");
        std::process::exit(1);
    });
    let images = images::Images::new().unwrap_or_else(|e| {
        eprintln!("{APP}: {e}");
        std::process::exit(1);
    });
    let (tab, scope, collapsed) = load_prefs();
    app::run(APP, |cx: &mut Cx<Feeds>| {
        let title = t("plugin.feeds.app").to_string();
        let id = cx.open_window(WindowSpec { app_id: APP, title, size: (1000, 640), min_size: (320, 400) });
        cx.set_window_controls(id, Some(top::CY));
        cx.set_tint(id, Some(OWN));
        let mut search = TextField::new("");
        search.max_len = 200;
        let mut me = Feeds {
            id,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            db,
            db_path,
            settings: store::Settings::default(),
            feeds: Vec::new(),
            folders: Vec::new(),
            groups: Vec::new(),
            loose: Vec::new(),
            counts: Value::Null,
            collapsed,
            tab,
            scope: scope.clone(),
            source: scope,
            newest: false,
            listing: false,
            rows: Vec::new(),
            has_more: false,
            loaded: false,
            query: String::new(),
            search,
            search_due: None,
            art: None,
            side: side::SideLay::default(),
            side_scroll: Scroll::default(),
            list: list::ListLay::default(),
            list_scroll: Scroll::default(),
            tags: Pinned::new(APP, true),
            art_scroll: Scroll::default(),
            top: Top::default(),
            head: Head::default(),
            hero_h: 0.0,
            backs: Backdrops::new().ok(),
            head_shown: String::new(),
            was_barred: false,
            lay: Lay::default(),
            hits: Vec::new(),
            modal_from: 0,
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
            focus: Focus::None,
            dialogs: Vec::new(),
            chooser: None,
            popup: None,
            ctx: None,
            toast: Toast::default(),
            toast_new: false,
            net,
            images,
            wanted: Vec::new(),
            pending_read: Vec::new(),
            read_due: None,
            refresh_at: None,
            spinning: false,
            subs: Default::default(),
            suggestions: Vec::new(),
            clip: Clipboard::connect(),
            open_later: None,
            empty: Empty::default(),
        };
        me.load_overview();
        me.load_items(false);
        if let Some(id) = cmd.strip_prefix("open ") {
            me.open_later = Some(id.to_string());
        }
        if std::env::var_os("LITE_FEEDS_TIMING").is_some() {
            eprintln!("{APP}: state ready in {:.1} ms", t0.elapsed().as_secs_f64() * 1000.0);
        }
        me
    });
}
