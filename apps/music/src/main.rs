//! lite-music: your music library, internet radio and free streaming.
//!
//! One binary, four roles:
//! - the window (no argument): Home, Library, Radio and Discover, the player
//!   bar, the queue and the now-playing page;
//! - `--player`: the player (`player.rs`), which outlives the window and
//!   plays through lite-audio; the window, the widgets, the MCP server and
//!   other apps drive it over the bus (`proto.rs`);
//! - `--widgets`: the Now playing widget;
//! - `--mcp`: the MCP server.
//!
//! The window never plays anything itself: it sends commands and draws the
//! `player <json>` states the player publishes. While something plays, only
//! the progress bar's few pixels are repainted, at most four times a second;
//! when paused or closed, nothing runs.

mod bar;
mod covers;
mod indexer;
mod input;
mod mcp;
mod model;
mod net;
mod player;
mod proto;
mod view;
mod widget;

use std::collections::HashSet;
use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_music_core::discover::{DCollection, DTrack};
use lite_music_core::library::{self, ScanStatus};
use lite_music_core::store::StationInfo;
use lite_music_core::MIGRATIONS;
use lite_ui::anim::Fades;
use lite_ui::backdrop::Backdrops;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::dialog::{Confirm, Prompt};
use lite_ui::feedback::{Empty, Toast};
use lite_ui::field::{TextField, ToggleRow};
use lite_ui::filechooser::FileChooser;
use lite_ui::geom::inflate;
use lite_ui::head::Head;
use lite_ui::menu::ContextMenu;
use lite_ui::chipstrip::ChipStrip;
use lite_ui::pinned::Pinned;
use lite_ui::playerbar::PlayerBar;
use lite_ui::overlay::Modal;
use lite_ui::scroll::Scroll;
use lite_ui::sidecolumn::SideColumn;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Top};
use lite_ui::{i18n, Canvas, Key, Text, R};
use serde::{Deserialize, Serialize};

use model::Block;
use proto::{PlayerState, QueueFile};

/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";
pub const APP: &str = "lite-music";

pub const SEARCH_DELAY: Duration = Duration::from_millis(300);
/// The progress bar moves at most this often.
pub const PROGRESS_EVERY: Duration = Duration::from_millis(250);
pub const RADIO_PAGE: u32 = 36;
pub const DISCOVER_PAGE: usize = 30;

pub fn t(key: &'static str) -> &'static str {
    i18n::t(key)
}

/// Pictures (covers) get their own mappings, given back when freed: glibc
/// would otherwise raise its threshold after the first free and keep them in
/// a fragmented heap (musl returns memory by itself).
fn picture_friendly_malloc() {
    #[cfg(target_env = "gnu")]
    // SAFETY: mallopt only sets a tunable of the allocator.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 256 * 1024);
        // The workers (covers, network, indexer) share two arenas.
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

/// Gives freed pages back to the system (glibc keeps them, in every thread's
/// arena).
pub fn trim_heap() {
    #[cfg(target_env = "gnu")]
    // SAFETY: malloc_trim only walks the allocator's own arenas.
    unsafe {
        libc::malloc_trim(0);
    }
}

pub fn home_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()))
}

pub fn db_path() -> PathBuf {
    lite_core::paths::data_dir("music").join("music.db")
}

/// The store, migrated (the window, the player, the MCP server and the widgets share it).
pub fn open_db() -> Result<Db, String> {
    let path = db_path();
    let db = Db::open_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    db.migrate(MIGRATIONS).map_err(|e| format!("migrations: {e}"))?;
    Ok(db)
}

/// Tells the window (when open) something changed.
pub fn notify_window(msg: &str) {
    lite_core::bus::send(APP, msg);
}

/// The widgets show the player and the library: tell them something changed.
pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

// ---------- navigation ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    #[default]
    Home,
    Library,
    Radio,
    Discover,
}

pub const SECTIONS: [(Section, &str, &str); 4] = [
    (Section::Home, "ui/home", "plugin.music.section.home"),
    (Section::Library, "ui/music", "plugin.music.section.library"),
    (Section::Radio, "ui/broadcast", "plugin.music.section.radio"),
    (Section::Discover, "ui/compass", "plugin.music.section.discover"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LibView {
    #[default]
    Albums,
    Artists,
    Songs,
    Genres,
    Folders,
    Playlists,
    Favorites,
    Recent,
}

/// The library's rail (LiteAura's `LIB_VIEWS`).
pub const LIB_VIEWS: [(LibView, &str, &str); 8] = [
    (LibView::Albums, "ui/grid", "plugin.music.view.albums"),
    (LibView::Artists, "ui/user", "plugin.music.view.artists"),
    (LibView::Songs, "ui/music", "plugin.music.view.songs"),
    (LibView::Genres, "ui/list", "plugin.music.view.genres"),
    (LibView::Folders, "ui/folder", "plugin.music.view.folders"),
    (LibView::Playlists, "ui/list-ordered", "plugin.music.view.playlists"),
    (LibView::Favorites, "ui/heart", "plugin.music.view.favorites"),
    (LibView::Recent, "ui/history", "plugin.music.view.recent"),
];

/// A page opened from a card or a row (Back leaves it).
#[derive(Clone, Debug, PartialEq)]
pub enum Detail {
    Album { name: String, artist: String },
    Artist(String),
    Genre(String),
    Playlist { id: String, name: String },
    Folder(String),
    /// A Discover collection (an album, a playlist, a concert).
    Collection { id: String, title: String },
}

/// The radio's list.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RadioList {
    #[default]
    Popular,
    Favorites,
    Recent,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RadioState {
    pub list: RadioList,
    pub tag: Option<String>,
    /// ISO code, `*` for worldwide, empty for the desktop language's country.
    pub country: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoverState {
    pub source: String,
    pub view: String,
    pub genre: Option<String>,
    pub mood: Option<String>,
}

impl Default for DiscoverState {
    fn default() -> Self {
        DiscoverState { source: "audius".into(), view: "trending".into(), genre: None, mood: None }
    }
}

/// What the window keeps between runs (`window.json`).
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Saved {
    pub section: Section,
    pub lib: LibView,
    pub radio: RadioState,
    pub discover: DiscoverState,
}

fn saved_path() -> PathBuf {
    lite_core::paths::data_dir("music").join("window.json")
}

// ---------- actions ----------

/// A command of a bar, a menu or a page.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    Rescan,
    FullRescan,
    Settings,
    Queue,
    PlayAll,
    ShuffleAll,
    NewPlaylist,
    RenamePlaylist,
    DeletePlaylist,
    Play,
    PlayNext,
    AddToQueue,
    AddToPlaylist,
    GoAlbum,
    GoArtist,
    Favorite,
    Unfavorite,
    RemoveFromPlaylist,
    Download,
    SourcePage,
    QueueRemove,
    QueueUp,
    QueueDown,
    QueueClear,
    /// The tags of the page shown.
    Tags,
    /// What else can be done with all the songs of the page.
    PageMore,
}

impl Act {
    pub fn label(self) -> &'static str {
        t(match self {
            Act::Rescan => "plugin.music.action.rescan",
            Act::FullRescan => "plugin.music.action.fullRescan",
            Act::Settings => "plugin.music.settings.page",
            Act::Queue => "plugin.music.action.queue",
            Act::PlayAll => "plugin.music.action.playAll",
            Act::ShuffleAll => "plugin.music.action.shuffleAll",
            Act::NewPlaylist => "plugin.music.playlist.new",
            Act::RenamePlaylist => "plugin.music.playlist.rename",
            Act::DeletePlaylist => "plugin.music.playlist.delete",
            Act::Play => "plugin.music.action.play",
            Act::PlayNext => "plugin.music.action.playNext",
            Act::AddToQueue => "plugin.music.action.addToQueue",
            Act::AddToPlaylist => "plugin.music.action.addToPlaylist",
            Act::GoAlbum => "plugin.music.action.goToAlbum",
            Act::GoArtist => "plugin.music.action.goToArtist",
            Act::Favorite => "plugin.music.action.favorite",
            Act::Unfavorite => "plugin.music.action.unfavorite",
            Act::RemoveFromPlaylist => "plugin.music.playlist.removeTrack",
            Act::Download => "plugin.music.discover.download",
            Act::SourcePage => "plugin.music.discover.sourcePage",
            Act::QueueRemove => "plugin.music.queue.remove",
            Act::QueueUp => "plugin.music.queue.moveUp",
            Act::QueueDown => "plugin.music.queue.moveDown",
            Act::QueueClear => "plugin.music.queue.clear",
            Act::Tags => "plugin.music.view.genres",
            Act::PageMore => "plugin.music.action.more",
        })
    }

    pub fn icon(self) -> &'static str {
        match self {
            Act::Rescan | Act::FullRescan => "ui/refresh",
            Act::Settings => "ui/settings",
            Act::Queue => "ui/list",
            Act::PlayAll | Act::Play => "ui/play",
            Act::ShuffleAll => "ui/shuffle",
            Act::NewPlaylist | Act::AddToPlaylist => "ui/plus",
            Act::RenamePlaylist => "ui/pencil",
            Act::DeletePlaylist | Act::RemoveFromPlaylist | Act::QueueRemove | Act::QueueClear => "ui/trash",
            Act::PlayNext => "ui/skip-next",
            Act::AddToQueue => "ui/list",
            Act::GoAlbum => "ui/grid",
            Act::GoArtist => "ui/user",
            Act::Favorite | Act::Unfavorite => "ui/heart",
            Act::Download => "ui/download",
            Act::SourcePage => "ui/link",
            Act::QueueUp => "ui/chevron-up",
            Act::QueueDown => "ui/chevron-down",
            Act::Tags => "ui/filter",
            Act::PageMore => "ui/more",
        }
    }

    pub fn danger(self) -> bool {
        matches!(self, Act::DeletePlaylist)
    }
}

/// The player bar's and the now-playing page's controls.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PHit {
    Play,
    Prev,
    Next,
    Shuffle,
    Repeat,
    Favorite,
    Seek,
    Volume,
    Mute,
    Queue,
    /// The volume button of the bar: opens the slider over it.
    Loud,
    /// The cover and titles: open the now-playing page.
    Open,
    Close,
    /// The bar or the volume's card itself: takes the presses that hit nothing in it.
    Ground,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Section(u8),
    LibView(u8),
    Search,
    SearchClear,
    Act(Act),
    More,
    Back,
    Chip(u16, u16),
    /// A chip row (a press there may start a sideways drag).
    Strip(u16),
    /// The library's views in one line.
    ViewStrip,
    Card(u16, u32),
    /// The play button of a card.
    CardPlay(u16, u32),
    ShelfPrev(u16),
    ShelfNext(u16),
    HeroAct(u16, u8),
    HeroDot(u16, u8),
    Row(u16, u32),
    RowFav(u16, u32),
    RowMenu(u16, u32),
    Folder(u16, u32),
    /// A button of a page's action row.
    PageAct(u16, u8),
    LoadMore,
    P(PHit),
    QRow(u32),
    QRemove(u32),
    QClear,
    QClose,
    Dlg(DHit),
    /// A card that takes the clicks hitting nothing in it.
    Modal,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DHit {
    Cancel,
    Ok,
    Close,
    FolderRemove(u16),
    AddFolder,
    Online,
    JamendoField,
    JamendoSave,
        Outside,
}

pub enum ConfirmFor {
    DeletePlaylist(String),
}

pub enum PromptFor {
    /// A new playlist, with these tracks in it.
    NewPlaylist(Vec<String>),
    RenamePlaylist(String),
}

pub struct FolderRow {
    pub path: String,
    pub display: String,
    pub missing: bool,
}

pub struct Settings {
    pub modal: Modal,
    pub folders: Vec<FolderRow>,
    pub online: bool,
    pub online_row: ToggleRow,
    pub jamendo: TextField,
}

pub enum Dialog {
    Confirm(Confirm, ConfirmFor),
    Prompt(Prompt, PromptFor),
    Settings(Box<Settings>),
}

/// What the open menu is about.
#[derive(Clone, Debug)]
pub enum MenuFor {
    Song(u16, u32),
    Card(u16, u32),
    Queue(u32),
    Country,
    Source,
    /// All the songs of the page.
    Page,
    /// The views of a narrow window's chip row.
    Views(Vec<model::ChipAct>),
}

/// Window geometry, from `view::layout`.
#[derive(Default, Debug)]
pub struct Lay {
    pub compact: bool,
    pub search: R,
    /// Where the line of tags is in the page.
    pub tags_y: f32,
    pub rail: R,
    pub views: Vec<R>,
    pub status: R,
    /// Where the line of the library's views is in the page.
    pub views_y: f32,
    pub body: R,
    /// Each block's top and height, in content coordinates.
    pub blocks: Vec<(f32, f32)>,
    /// Chips and buttons of the blocks that have them (content coordinates).
    pub parts: Vec<Vec<R>>,
    pub content_h: f32,
    pub cols: usize,
    pub card_w: f32,
    pub player: R,
    pub queue: R,
}

/// The held button on a slider.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drag {
    /// Seeking: the fraction shown while dragging.
    Seek(f32),
    Volume,
}

pub struct Music {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    pub home: PathBuf,
    pub db: Db,
    pub db_path: PathBuf,
    pub saved: Saved,
    pub trail: Vec<Detail>,
    pub query: String,
    pub blocks: Vec<Block>,
    /// Network answers awaited for the blocks shown (stale tickets are dropped).
    pub waiting: Vec<u64>,
    pub radio_offset: u32,
    pub disc_offset: usize,
    pub fav_stations: HashSet<String>,
    pub hero: usize,
    pub ps: PlayerState,
    pub queue: QueueFile,
    pub queue_open: bool,
    /// The queue's titles and subtitles (read when the queue changes).
    pub qrows: Vec<(String, String)>,
    pub qrows_gen: Option<u64>,
    pub now_open: bool,
    pub scan: ScanStatus,
    pub search: TextField,
    pub search_due: Option<Instant>,
    pub lay: Lay,
    pub scroll: Scroll,
    /// The library's rail.
    pub side: SideColumn,
    pub qscroll: Scroll,
    pub top: Top<Hit>,
    /// The head of the page and its picture, which gives the window its tint.
    pub head: Head,
    pub backs: Option<Backdrops>,
    head_shown: String,
    /// The tint of the playing cover, by its URL.
    pub now_tint: Option<(String, Tint)>,
    /// Whether the top was a bar at the last repaint of a scroll.
    pub barred: bool,
    pub bar: PlayerBar,
    pub vol_open: bool,
    /// The library's views in a narrow window.
    pub views: ChipStrip,
    pub covers: Option<covers::Covers>,
    pub wanted: u64,
    pub indexer: Option<indexer::Indexer>,
    pub net: Option<net::Net>,
    pub hits: Vec<(R, Hit)>,
    pub fx: Fades<Hit>,
    pub fx_running: bool,
    pub pointer: (f32, f32),
    pub drag: Option<Drag>,
    pub menu: Option<(ContextMenu, MenuFor)>,
    pub dialog: Option<Dialog>,
    pub chooser: Option<FileChooser>,
    /// The chip rows of the page, by block (sideways offset, drag).
    pub strips: Vec<ChipStrip>,
    /// The genres and moods behind the button beside the search, and the ones
    /// the user pinned.
    pub tags: Pinned,
    /// A press held on a chip row: block, chip (none: between chips).
    pub strip_press: Option<(u16, Option<u16>)>,
    pub toast: Toast,
    pub toast_new: bool,
    pub empty: Empty,
    pub progress_due: Option<Instant>,
    /// The player was asked how it is (once, when messages reach the window).
    pub asked: bool,
    /// Discover's last lists, for the menus.
    pub dtracks: Vec<DTrack>,
    pub dcolls: Vec<DCollection>,
    pub stations: Vec<StationInfo>,
}

/// What the bar shows while the player is not running: the session it
/// would resume (volume, modes, place in the queue), paused.
fn resting_state() -> PlayerState {
    let v: serde_json::Value = std::fs::read_to_string(proto::session_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    PlayerState {
        state: "stopped".into(),
        position: v["position"].as_f64().unwrap_or(0.0),
        volume: v["volume"].as_u64().unwrap_or(80) as u32,
        muted: v["muted"].as_bool().unwrap_or(false),
        shuffle: v["shuffle"].as_bool().unwrap_or(false),
        repeat: v["repeat"].as_str().unwrap_or("off").into(),
        index: v["index"].as_u64().unwrap_or(0) as usize,
        ..PlayerState::default()
    }
}

impl Music {
    fn new(id: Id, home: PathBuf, db: Db, db_path: PathBuf) -> Music {
        let saved: Saved = std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Music {
            id,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            home,
            db,
            db_path,
            saved,
            trail: Vec::new(),
            query: String::new(),
            blocks: Vec::new(),
            waiting: Vec::new(),
            radio_offset: 0,
            disc_offset: 0,
            fav_stations: HashSet::new(),
            hero: 0,
            ps: PlayerState::read().unwrap_or_else(resting_state),
            queue: QueueFile::read(),
            queue_open: false,
            qrows: Vec::new(),
            qrows_gen: None,
            now_open: false,
            scan: ScanStatus::default(),
            search: TextField::new(""),
            search_due: None,
            lay: Lay::default(),
            scroll: Scroll::default(),
            side: SideColumn::default(),
            qscroll: Scroll::default(),
            top: Top::default(),
            head: Head::default(),
            backs: Backdrops::new().ok(),
            head_shown: String::new(),
            now_tint: None,
            barred: false,
            bar: PlayerBar::default(),
            vol_open: false,
            views: ChipStrip::default(),
            covers: covers::Covers::new(),
            wanted: 0,
            indexer: None,
            net: None,
            hits: Vec::new(),
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
            drag: None,
            menu: None,
            dialog: None,
            chooser: None,
            strips: Vec::new(),
            strip_press: None,
            tags: Pinned::new(APP, true),
            toast: Toast::default(),
            toast_new: false,
            empty: Empty::default(),
            progress_due: None,
            asked: false,
            dtracks: Vec::new(),
            dcolls: Vec::new(),
            stations: Vec::new(),
        }
    }

    pub fn save_state(&self) {
        if let Ok(text) = serde_json::to_string(&self.saved) {
            let _ = lite_core::paths::write_atomic(&saved_path(), text.as_bytes());
        }
    }

    pub fn toast(&mut self, msg: impl Into<String>, error: bool) {
        self.toast.show(msg.into(), error);
        self.toast_new = true;
    }

    /// Whether the player bar shows (something plays, or waits in the queue).
    pub fn has_player(&self) -> bool {
        self.ps.active() || !self.queue.items.is_empty() || !self.ps.title.is_empty()
    }

    /// Repaints the scan's progress; more when that takes or gives back room.
    pub fn mark_scan(&mut self, cx: &mut Cx<Self>) {
        if view::views_line(self) {
            // It has a line of the page.
            return if (self.lay.status.3 > 0.0) == self.scan.running { cx.mark_area(self.id, self.lay.body) } else { self.relayout(cx) };
        }
        let was = self.side.area();
        view::layout_rail(self);
        cx.mark_area(self.id, if self.side.area() == was { self.lay.status } else { self.lay.rail });
    }

    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        view::layout(self);
        self.barred = view::barred(self);
        self.retint(cx);
        cx.mark(self.id);
    }

    /// Gives the window the tint of what it shows.
    pub fn retint(&mut self, cx: &mut Cx<Self>) {
        let art = view::head_art(self);
        if art != self.head_shown {
            // Another page: its picture, not the last one while that is on its way.
            self.head_shown = art.to_string();
            if let Some(b) = &mut self.backs {
                b.forget(0);
            }
        }
        if self.now_open && self.now_tint.as_ref().is_none_or(|n| n.0 != self.ps.cover) {
            let url = self.ps.cover.clone();
            let art = view::cover(&mut self.covers, &mut Vec::new(), &url, lite_ui::playerbar::ART, lite_ui::media::Shape::Square);
            self.now_tint = art.map(|pm| (url, Tint::of_picture(&pm)));
        }
        let tint = view::tint(self);
        cx.set_tint(self.id, Some(tint));
    }

    /// Repaints the page after a scroll; all of the window when its head became a bar.
    pub fn mark_page(&mut self, cx: &mut Cx<Self>) {
        let bar = view::barred(self);
        if std::mem::replace(&mut self.barred, bar) == bar {
            cx.mark_area(self.id, self.lay.body);
        } else {
            cx.mark(self.id);
        }
    }

    /// The page scrolled, or is on its way.
    pub fn mark_scrolled(&mut self, cx: &mut Cx<Self>) {
        if view::barred(self) == self.barred {
            cx.mark_scroll(self.id, self.lay.body, &self.scroll);
        } else {
            self.mark_page(cx);
        }
    }

    /// Reads the content of the page shown again, keeping the scroll.
    pub fn reload(&mut self, cx: &mut Cx<Self>) {
        model::load(self);
        self.relayout(cx);
        // The rows read from the store were turned into the view's own.
        trim_heap();
    }

    /// Shows a section's main page.
    pub fn set_section(&mut self, cx: &mut Cx<Self>, s: Section) {
        self.vol_open = false;
        self.saved.section = s;
        self.trail.clear();
        self.query.clear();
        self.search.set("");
        self.now_open = false;
        self.radio_offset = 0;
        self.disc_offset = 0;
        self.save_state();
        self.scroll.reset();
        self.strips.clear();
        self.reload(cx);
    }

    pub fn set_lib_view(&mut self, cx: &mut Cx<Self>, v: LibView) {
        self.vol_open = false;
        self.saved.section = Section::Library;
        self.saved.lib = v;
        self.trail.clear();
        self.query.clear();
        self.search.set("");
        self.save_state();
        self.scroll.reset();
        self.reload(cx);
    }

    pub fn open_detail(&mut self, cx: &mut Cx<Self>, d: Detail) {
        self.vol_open = false;
        if !matches!(d, Detail::Collection { .. }) && self.saved.section != Section::Library {
            // Library pages open in the library.
            self.saved.section = Section::Library;
            self.trail.clear();
        }
        self.trail.push(d);
        self.now_open = false;
        self.queue_open = self.queue_open && !self.lay.compact;
        self.scroll.reset();
        self.reload(cx);
    }

    pub fn back(&mut self, cx: &mut Cx<Self>) -> bool {
        self.vol_open = false;
        if self.now_open {
            self.now_open = false;
            self.relayout(cx);
            return true;
        }
        if self.queue_open && self.lay.compact {
            self.queue_open = false;
            self.relayout(cx);
            return true;
        }
        if self.trail.pop().is_some() {
            self.scroll.reset();
            self.reload(cx);
            return true;
        }
        if !self.query.is_empty() {
            self.query.clear();
            self.search.set("");
            self.reload(cx);
            return true;
        }
        false
    }

    pub fn run_search(&mut self, cx: &mut Cx<Self>) {
        self.vol_open = false;
        let q = self.search.text().trim().to_string();
        if q == self.query {
            return;
        }
        self.query = q;
        self.trail.clear();
        self.radio_offset = 0;
        self.disc_offset = 0;
        self.scroll.reset();
        self.reload(cx);
    }

    // ---------- the player ----------

    pub fn player_state(&mut self, cx: &mut Cx<Self>, ps: PlayerState) {
        let old = std::mem::replace(&mut self.ps, ps);
        if old.queue_gen != self.ps.queue_gen {
            self.queue = QueueFile::read();
        }
        if !self.ps.error.is_empty() && self.ps.error != old.error {
            let msg = if self.ps.kind == "station" { t("plugin.music.toast.streamRefused") } else { t("plugin.music.toast.trackFailed") };
            self.toast(msg, true);
        }
        let shape_changed = self.has_player() != (old.active() || !old.title.is_empty() || !self.queue.items.is_empty());
        let current_changed = old.track_id != self.ps.track_id || old.stationuuid != self.ps.stationuuid || old.kind != self.ps.kind || old.favorite != self.ps.favorite;
        let track_changed = old.track_id != self.ps.track_id || old.kind != self.ps.kind || old.active() != self.ps.active();
        if track_changed && self.saved.section == Section::Home && self.trail.is_empty() && self.query.is_empty() {
            model::rehome(self);
            self.retint(cx);
        }
        if shape_changed || self.now_open || self.queue_open || current_changed || track_changed || old.queue_gen != self.ps.queue_gen {
            self.relayout(cx);
        } else {
            // The time may have got longer.
            bar::layout_bar(self);
            cx.mark_area(self.id, self.bar.area());
            if let Some(v) = bar::volume_parts(self) {
                cx.mark_area(self.id, inflate(v.0, 16.0));
            }
        }
        self.progress_due = self.ps.playing().then(|| Instant::now() + PROGRESS_EVERY);
    }

    /// Plays these library tracks from `start`.
    pub fn play_ids(&self, ids: &[String], start: usize, shuffle: bool) {
        if ids.is_empty() {
            return;
        }
        let mut v = serde_json::json!({ "tracks": ids, "shuffle": shuffle });
        if !shuffle || start > 0 {
            v["start"] = start.into();
        }
        proto::send_json("load", &v);
    }

    pub fn enqueue_ids(&mut self, ids: &[String], next: bool) {
        if ids.is_empty() {
            return;
        }
        proto::send_json("enqueue", &serde_json::json!({ "tracks": ids, "position": if next { "next" } else { "end" } }));
        let msg = if next { t("plugin.music.toast.playNext").to_string() } else { i18n::tf("plugin.music.toast.queued", &[("n", &ids.len().to_string())]) };
        self.toast(msg, false);
    }

    pub fn play_station(&mut self, s: &StationInfo) {
        if let Ok(v) = serde_json::to_value(s) {
            proto::send_json("station", &v);
        }
        if let Some(n) = &mut self.net {
            n.send(net::Job::Click(s.stationuuid.clone()));
        }
    }

    /// Discover tracks: stored as library rows first (on the network thread).
    pub fn resolve(&mut self, ids: Vec<String>, then: net::Then) {
        if ids.is_empty() {
            return;
        }
        if let Some(n) = &mut self.net {
            n.send(net::Job::Resolve(ids, then));
        }
    }

    pub fn set_favorite(&mut self, cx: &mut Cx<Self>, ids: &[String], on: bool) {
        if lite_music_core::store::set_favorite(&self.db, USER, ids, on).is_ok() {
            if ids.contains(&self.ps.track_id) {
                proto::send("refresh");
            }
            notify_widgets();
            model::set_fav(self, ids, on);
            if self.saved.section == Section::Library && self.saved.lib == LibView::Favorites && self.trail.is_empty() && self.query.is_empty() {
                self.reload(cx);
            } else {
                cx.mark(self.id);
            }
        }
    }

    pub fn toggle_station_favorite(&mut self, cx: &mut Cx<Self>, s: &StationInfo) {
        let on = !self.fav_stations.contains(&s.stationuuid);
        if lite_music_core::store::set_station_favorite(&self.db, USER, s, on).is_ok() {
            if on {
                self.fav_stations.insert(s.stationuuid.clone());
            } else {
                self.fav_stations.remove(&s.stationuuid);
            }
            if self.ps.stationuuid == s.stationuuid {
                proto::send("refresh");
            }
            let msg = if on { t("plugin.music.action.favorite") } else { t("plugin.music.action.unfavorite") };
            self.toast(format!("{msg}: {}", s.name), false);
            if self.saved.section == Section::Radio && self.saved.radio.list == RadioList::Favorites {
                self.reload(cx);
            } else {
                cx.mark(self.id);
            }
        }
    }

    /// The favourite star of what plays (a track or a station).
    pub fn toggle_current_favorite(&mut self, cx: &mut Cx<Self>) {
        if self.ps.kind == "station" {
            let st = lite_music_core::store::stations(&self.db, USER, "recent", 500).ok().and_then(|v| v.as_array().and_then(|a| a.iter().find(|s| s["stationuuid"] == self.ps.stationuuid.as_str()).cloned()));
            if let Some(s) = st {
                let info = StationInfo {
                    stationuuid: self.ps.stationuuid.clone(),
                    name: s["name"].as_str().unwrap_or("").into(),
                    stream_url: s["url_resolved"].as_str().unwrap_or("").into(),
                    favicon: s["favicon"].as_str().unwrap_or("").into(),
                    ..StationInfo::default()
                };
                self.toggle_station_favorite(cx, &info);
            }
        } else if !self.ps.track_id.is_empty() {
            let on = !self.ps.favorite;
            let id = self.ps.track_id.clone();
            self.set_favorite(cx, &[id], on);
        }
    }

    // ---------- background work ----------

    fn indexer_ready(&mut self, cx: &mut Cx<Self>) {
        let Some(ix) = &mut self.indexer else { return };
        let mut changed = false;
        let mut progress = false;
        for e in ix.take() {
            match e {
                indexer::Event::Progress(s) => {
                    self.scan = s;
                    progress = true;
                }
                indexer::Event::Done { changed: c, error } => {
                    self.scan = library::ScanStatus::default();
                    progress = true;
                    changed |= c;
                    if let Some(e) = error {
                        eprintln!("{APP}: scan: {e}");
                    }
                }
            }
        }
        if changed {
            if let Some(c) = &mut self.covers {
                c.retry();
            }
            if let Some(b) = &mut self.backs {
                b.retry();
            }
            notify_widgets();
            if matches!(self.saved.section, Section::Library | Section::Home) {
                self.reload(cx);
            }
        } else if progress {
            self.mark_scan(cx);
        }
    }

    fn net_ready(&mut self, cx: &mut Cx<Self>) {
        let Some(n) = &mut self.net else { return };
        let done = n.take();
        let mut dirty = false;
        for (ticket, d) in done {
            match d {
                net::Done::Resolved(r, then) => match r {
                    Ok(ids) => match then {
                        net::Then::Load { start, shuffle } => self.play_ids(&ids, start, shuffle),
                        net::Then::Enqueue(pos) => self.enqueue_ids(&ids, pos == "next"),
                        net::Then::Favorite(on) => self.set_favorite(cx, &ids, on),
                    },
                    Err(e) => {
                        eprintln!("{APP}: discover: {e}");
                        self.toast(t("plugin.music.error.discover"), true);
                    }
                },
                net::Done::Downloaded(r) => match r {
                    Ok(path) => {
                        let shown = lite_music_core::paths::display_folder(&self.home, std::path::Path::new(&path));
                        self.toast(i18n::tf("plugin.music.discover.saved", &[("path", &shown)]), false);
                        if let Some(ix) = &mut self.indexer {
                            ix.send(indexer::Cmd::Scan(false));
                        }
                    }
                    Err(e) => {
                        eprintln!("{APP}: download: {e}");
                        self.toast(t("plugin.music.toast.failed"), true);
                    }
                },
                other => {
                    if let Some(i) = self.waiting.iter().position(|t| *t == ticket) {
                        self.waiting.remove(i);
                        model::answer(self, other);
                        dirty = true;
                    }
                }
            }
        }
        if dirty {
            self.relayout(cx);
        }
        if self.waiting.is_empty() {
            // The answers' JSON and TLS buffers went in the worker's arena.
            trim_heap();
        }
    }

    fn covers_ready(&mut self, cx: &mut Cx<Self>) {
        if self.covers.as_mut().is_some_and(|c| c.take()) {
            self.wanted = 0;
            if self.now_open {
                self.retint(cx);
            }
            cx.mark(self.id);
        }
    }

    /// The picture of the head is there: the window takes its tint.
    fn head_ready(&mut self, cx: &mut Cx<Self>) {
        if self.backs.as_mut().is_some_and(Backdrops::take) {
            self.retint(cx);
            cx.mark(self.id);
        }
    }

    pub fn mark_hit(&self, cx: &mut Cx<Self>, h: Hit) {
        for (r, hh) in &self.hits {
            if *hh == h {
                cx.mark_area(self.id, inflate(*r, 4.0));
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some(lite_mcp::FLAG) => std::process::exit(mcp::run()),
        Some("--player") => std::process::exit(player::run((args.len() > 1).then(|| args[1..].join(" ")))),
        _ => {}
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    if args.first().map(String::as_str) == Some("--widgets") {
        return widget::run();
    }
    // `lite-music [open <path> | <path> | debug …]`: a running window takes it.
    let joined = args.join(" ");
    let cmd = match args.first() {
        Some(m) if m == "open" || m == "debug" || m.starts_with("open ") || m.starts_with("debug ") => joined,
        Some(p) if p != "show" => format!("open {}", lite_core::open::arg_path(p).display()),
        _ => "show".into(),
    };
    if app::send(APP, &cmd) {
        return;
    }
    let db = open_db().unwrap_or_else(|e| {
        eprintln!("{APP}: {e}");
        std::process::exit(1);
    });
    // After the database is there: two processes making a new one at once lock
    // each other out, and the player would play nothing.
    if let Some(p) = cmd.strip_prefix("open ") {
        proto::send(&format!("open {p}"));
    }
    let home = home_dir();
    picture_friendly_malloc();
    app::run(APP, |cx: &mut Cx<Music>| {
        let id = cx.open_window(WindowSpec { app_id: APP, title: t("plugin.music.title").to_string(), size: (980, 640), min_size: (320, 400) });
        cx.set_window_controls(id, Some(top::CY));
        let mut me = Music::new(id, home.clone(), db, db_path());
        me.indexer = indexer::Indexer::start(me.db_path.clone(), home.clone());
        me.net = net::Net::new(me.db_path.clone(), home.clone());
        me.fav_stations = lite_music_core::store::favorite_station_ids(&me.db, USER).unwrap_or_default().into_iter().collect();
        model::load(&mut me);
        me.progress_due = me.ps.playing().then(|| Instant::now() + PROGRESS_EVERY);
        me
    });
}

// ---------- the App ----------

/// What a row of the top bar's window menu does.
#[derive(Clone, Copy)]
enum MenuKey {
    Section(Section),
    Act(Act),
    /// A command to the player.
    Player(&'static str),
}

impl Music {
    /// The menus in the top bar: the sections, the bar's actions, the player's.
    fn menu_list(&self) -> Vec<(MenuKey, lite_ui::chrome::MenuEntry)> {
        use lite_ui::chrome::{MenuEntry, Spot, Title};
        let mut v: Vec<(MenuKey, MenuEntry)> = SECTIONS
            .iter()
            .map(|(s, icon, key)| (MenuKey::Section(*s), MenuEntry::section(0, t(key), Some(icon), self.saved.section == *s)))
            .collect();
        for (a, mut e) in lite_ui::chrome::from_actions(&view::menu_actions(self)) {
            e.icon = Some(a.icon().to_string());
            v.push((MenuKey::Act(a), e));
        }
        if self.has_player() {
            let playing = self.ps.playing();
            let mut row = |cmd, key, icon, on: bool| v.push((MenuKey::Player(cmd), MenuEntry::action(0, t(key), Some(icon)).on(on)));
            row("toggle", if playing { "plugin.music.action.pause" } else { "plugin.music.action.play" }, if playing { "ui/pause" } else { "ui/play" }, false);
            row("next", "plugin.music.action.next", "ui/skip-next", false);
            row("previous", "plugin.music.action.previous", "ui/skip-previous", false);
            row("shuffle toggle", "plugin.music.action.shuffle", "ui/shuffle", self.ps.shuffle);
            row("repeat cycle", "plugin.music.action.repeat", "ui/loop", !matches!(self.ps.repeat.as_str(), "" | "off"));
            row("mute toggle", "plugin.music.action.mute", "ui/volume", self.ps.muted);
        }
        lite_ui::chrome::arrange(v, |k| match k {
            MenuKey::Section(_) => Spot::new(Title::Go),
            MenuKey::Act(Act::Settings) => Spot::new(Title::App),
            MenuKey::Act(Act::Queue) => Spot::new(Title::View),
            MenuKey::Act(_) => Spot::new(Title::File),
            MenuKey::Player(cmd) => match *cmd {
                "toggle" => Spot::new(Title::Playback).keys("Space"),
                "next" => Spot::new(Title::Playback).keys("Ctrl+→"),
                "previous" => Spot::new(Title::Playback).keys("Ctrl+←"),
                "shuffle toggle" => Spot::new(Title::Playback).line(),
                "mute toggle" => Spot::new(Title::Playback).line(),
                _ => Spot::new(Title::Playback),
            },
        })
    }
}

impl App for Music {
    fn window_menu(&self, _id: Id) -> Vec<lite_ui::chrome::MenuEntry> {
        lite_ui::chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        match lite_ui::chrome::pick(self.menu_list(), action) {
            Some(MenuKey::Section(s)) => self.set_section(cx, s),
            Some(MenuKey::Act(a)) => self.act(cx, a),
            Some(MenuKey::Player(cmd)) => {
                proto::send(cmd);
            }
            None => return,
        }
        cx.mark(self.id);
    }

    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.hits);
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        view::paint(self, cv);
    }

    fn configured(&mut self, cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.w = w as f32;
        self.h = h as f32;
        self.menu = None;
        if let Some(fc) = &mut self.chooser {
            fc.layout(&self.text, self.w, self.h);
        }
        self.relayout(cx);
        self.tags.resize((self.w, self.h));
        self.layout_dialogs();
    }

    /// `show`, `refresh` (the MCP server changed the library), `player <json>`
    /// (the player's state), `scan`, `open <path>` and `debug …` for the
    /// screenshot tests.
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        let msg = msg.trim();
        if let Some(rest) = msg.strip_prefix("player ") {
            if let Some(ps) = PlayerState::parse(rest) {
                self.player_state(cx, ps);
            }
        } else if msg == "pins" {
            self.tags.reload();
            self.relayout(cx);
        } else if msg == "refresh" {
            self.reload(cx);
        } else if msg == "refresh recent" {
            if (self.saved.section == Section::Library && self.saved.lib == LibView::Recent && self.trail.is_empty()) || self.saved.section == Section::Home {
                self.reload(cx);
            }
        } else if msg == "scan" || msg == "scan full" || msg == "roots" {
            // `roots`: the folders changed (the MCP server): watch them again,
            // then scan.
            if let Some(ix) = &mut self.indexer {
                if msg == "roots" {
                    ix.send(indexer::Cmd::Roots);
                }
                ix.send(indexer::Cmd::Scan(msg == "scan full"));
            }
        } else if let Some(p) = msg.strip_prefix("open ") {
            proto::send(&format!("open {p}"));
        } else if let Some(d) = msg.strip_prefix("debug ") {
            self.debug(cx, d);
        }
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        cx.destroy(id);
        cx.quit();
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        self.on_pointer(cx, id, ev);
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        self.on_key(cx, k);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        if !self.asked {
            // A player started just before this window (`lite-music <file>`)
            // told its state when nobody was listening yet.
            self.asked = true;
            app::send(proto::PLAYER, "state");
        }
        if self.search_due.is_some_and(|due| now >= due) {
            self.search_due = None;
            self.run_search(cx);
        }
        if self.progress_due.is_some_and(|due| now >= due) {
            self.progress_due = self.ps.playing().then(|| now + PROGRESS_EVERY);
            for r in bar::progress_areas(self) {
                cx.mark_area(self.id, r);
            }
        }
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
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            self.mark_hit(cx, h);
        }
        if let Some(r) = self.tags.tick(&self.text, (self.w, self.h)) {
            cx.mark_area(self.id, r);
        }
        if self.side.running() {
            cx.mark_area(self.id, self.side.area());
        }
        self.mark_scrolled(cx);
        if self.views.running() {
            cx.mark_area(self.id, view::views_view(self));
        }
        for b in 0..self.strips.len() {
            if self.strips[b].running() {
                cx.mark_area(self.id, view::strip_view(self, b));
            }
        }
        if self.qscroll.running() {
            cx.mark_area(self.id, self.lay.queue);
        }
        if let Some(fc) = &mut self.chooser {
            let ev = fc.tick();
            self.chooser_event(cx, ev);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running || self.scroll.running() || self.side.running() || self.tags.animating() || self.views.running() || self.strips.iter().any(ChipStrip::running) || self.qscroll.running() || self.chooser.as_ref().is_some_and(|fc| fc.animating())
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        [self.toast.deadline().map(|t| t + Duration::from_millis(5)), self.search_due, self.progress_due, self.tags.wake_in().map(|d| now + d)].into_iter().flatten().map(|t| t.saturating_duration_since(now)).min()
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = Vec::new();
        if let Some(c) = &self.covers {
            v.push(c.fd());
        }
        if let Some(i) = &self.indexer {
            v.push(i.fd());
        }
        if let Some(n) = &self.net {
            v.push(n.fd());
        }
        if let Some(b) = &self.backs {
            v.push(b.fd());
        }
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        let mut i = index;
        if self.covers.is_some() {
            if i == 0 {
                return self.covers_ready(cx);
            }
            i -= 1;
        }
        if self.indexer.is_some() {
            if i == 0 {
                return self.indexer_ready(cx);
            }
            i -= 1;
        }
        if self.net.is_some() {
            if i == 0 {
                return self.net_ready(cx);
            }
            i -= 1;
        }
        if self.backs.is_some() && i == 0 {
            self.head_ready(cx);
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.relayout(cx);
    }
}
