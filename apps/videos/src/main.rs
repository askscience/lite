//! lite-videos: your own videos, free and legal streaming and YouTube in one
//! player (LiteAura's Videos plugin with its YouTube part inside).
//!
//! One binary, three roles:
//! - the window (no argument, or files to play): Home (what to go on with in
//!   the head, shelves), the Library with its lists, the source chosen among
//!   the free ones and YouTube, and the player page, which plays in the window (`player.rs`, lite-video);
//! - `--widgets`: the Continue watching widget;
//! - `--mcp`: the MCP server.
//!
//! Playback: ffmpeg decodes in a supervised child, the frames go to a
//! subsurface the compositor scales (lite-ui's `video` module), the sound
//! through lite-audio (docs/video.md). Nothing runs while nothing plays;
//! while a video plays, the window repaints only the progress, at most four
//! times a second, and only while the controls show.

mod art;
mod input;
mod mcp;
mod mini;
mod model;
mod net;
mod player;
mod told;
mod view;
mod widget;

use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_ui::anim::Fades;
use lite_ui::backdrop::Backdrops;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::chipstrip::ChipStrip;
use lite_ui::pinned::Pinned;
use lite_ui::dialog::{Confirm, Prompt};
use lite_ui::feedback::Toast;
use lite_ui::field::TextField;
use lite_ui::filechooser::FileChooser;
use lite_ui::geom::inflate;
use lite_ui::head::Head;
use lite_ui::menu::ContextMenu;
use lite_ui::overlay::Modal;
use lite_ui::scroll::Scroll;
use lite_ui::sidecolumn::SideColumn;
use lite_ui::top::{self, Top};
use lite_ui::{i18n, Canvas, Key, Text, R};
use lite_videos_core::discover::youtube::VideoResult;
use lite_videos_core::discover::youtube_suggest as suggest;
use lite_videos_core::discover::DVideo;
use lite_videos_core::library::{self, Item, ScanStatus};
use lite_videos_core::MIGRATIONS;
use serde::{Deserialize, Serialize};

use lite_video as engine;
use model::Block;
use player::{PHit, Player};

/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";
pub const APP: &str = "lite-videos";

pub const SEARCH_DELAY: Duration = Duration::from_millis(350);
/// The progress bar moves at most this often.
pub const PROGRESS_EVERY: Duration = Duration::from_millis(250);
pub const DISCOVER_PAGE: usize = 24;

pub fn t(key: &'static str) -> &'static str {
    i18n::t(key)
}

pub fn home_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()))
}

pub fn db_path() -> PathBuf {
    lite_core::paths::data_dir("videos").join("videos.db")
}

/// The store, migrated (the window, the MCP server and the widget share it).
pub fn open_db() -> Result<Db, String> {
    let path = db_path();
    let db = Db::open_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    db.migrate(MIGRATIONS).map_err(|e| format!("migrations: {e}"))?;
    Ok(db)
}

/// What the window plays, for the MCP server (`videos_now_playing`).
pub fn state_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    dir.join("lite").join("videos-state.json")
}

/// The widget shows the library: tell it something changed.
pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

/// nice 19 and the idle I/O class for this thread (scans, thumbnails).
pub fn low_priority() {
    // SAFETY: plain syscalls on this thread's own id.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 19);
        // ioprio_set(IOPRIO_WHO_PROCESS, tid, IOPRIO_CLASS_IDLE << 13)
        libc::syscall(libc::SYS_ioprio_set, 1, tid, 3 << 13);
    }
}

/// Gives freed pages back to the system (glibc keeps them).
pub fn trim_heap() {
    #[cfg(target_env = "gnu")]
    // SAFETY: malloc_trim only walks the allocator's own arenas.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Opens a link in the desktop's browser.
pub fn open_link(url: &str) {
    if url.starts_with("https://") || url.starts_with("http://") {
        lite_core::open::later(url);
    }
}

// ---------- navigation ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    #[default]
    Home,
    #[serde(alias = "lists")]
    Library,
    /// YouTube and the free sources, one at a time.
    Discover,
}

/// The pages of the window's strip. The third is called after the source it shows.
pub const SECTIONS: [(Section, &str, &str); 3] = [
    (Section::Home, "ui/home", "plugin.videos.section.home"),
    (Section::Library, "ui/video", "plugin.videos.section.library"),
    (Section::Discover, "ui/compass", "plugin.videos.section.discover"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LibView {
    #[default]
    Overview,
    Continue,
    Shows,
    Films,
    Folders,
    Recent,
    Favorites,
    Lists,
}

/// The library's rail (LiteAura's `LIB_VIEWS`).
pub const LIB_VIEWS: [(LibView, &str, &str); 8] = [
    (LibView::Overview, "ui/grid", "plugin.videos.view.overview"),
    (LibView::Continue, "ui/history", "plugin.videos.view.continue"),
    (LibView::Shows, "ui/layers", "plugin.videos.view.shows"),
    (LibView::Films, "ui/video", "plugin.videos.view.films"),
    (LibView::Folders, "ui/folder", "plugin.videos.view.folders"),
    (LibView::Recent, "ui/rotate-left", "plugin.videos.view.recent"),
    (LibView::Favorites, "ui/star", "plugin.videos.view.favorites"),
    (LibView::Lists, "ui/list-ordered", "plugin.videos.section.lists"),
];

/// A page opened from a card or a row (Back leaves it).
#[derive(Clone, Debug, PartialEq)]
pub enum Detail {
    Show(String),
    Folder(String),
    List { id: String, name: String },
    /// One video: all there is to know and to do.
    Video(String),
    /// A YouTube topic of the home's chips.
    Topic(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoverState {
    pub source: String,
    pub view: String,
}

impl Default for DiscoverState {
    fn default() -> Self {
        DiscoverState { source: "youtube".into(), view: String::new() }
    }
}

/// What the window keeps between runs (`window.json`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub section: Section,
    pub lib: LibView,
    /// Under a new name since the page opens on YouTube.
    #[serde(rename = "web")]
    pub discover: DiscoverState,
    /// 0 to 1.
    pub volume: f32,
    /// The subtitle language last picked (empty: off).
    pub sub_lang: String,
    /// Where the floating player rests.
    pub corner: mini::Corner,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { section: Section::Home, lib: LibView::Overview, discover: DiscoverState::default(), volume: 0.8, sub_lang: String::new(), corner: Default::default() }
    }
}

fn saved_path() -> PathBuf {
    lite_core::paths::data_dir("videos").join("window.json")
}

// ---------- actions ----------

/// A command of the top bar, a menu or a page.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    Rescan,
    Settings,
    OpenFiles,
    PlayAll,
    NewList,
    RenameList,
    DeleteList,
    Play,
    PlayFromStart,
    Watched,
    Unwatched,
    Favorite,
    Unfavorite,
    Later,
    AddToList,
    RemoveFromList,
    OpenShow,
    SourcePage,
    Tags,
}

pub const ACTS: [Act; 19] = [
    Act::Rescan,
    Act::Settings,
    Act::OpenFiles,
    Act::PlayAll,
    Act::NewList,
    Act::RenameList,
    Act::DeleteList,
    Act::Play,
    Act::PlayFromStart,
    Act::Watched,
    Act::Unwatched,
    Act::Favorite,
    Act::Unfavorite,
    Act::Later,
    Act::AddToList,
    Act::RemoveFromList,
    Act::OpenShow,
    Act::SourcePage,
    Act::Tags,
];

impl Act {
    pub fn label(self) -> &'static str {
        t(match self {
            Act::Rescan => "plugin.videos.action.rescan",
            Act::Settings => "plugin.videos.settings.page",
            Act::OpenFiles => "plugin.videos.action.openFiles",
            Act::PlayAll => "plugin.videos.action.playAll",
            Act::NewList => "plugin.videos.lists.new",
            Act::RenameList => "plugin.videos.lists.rename",
            Act::DeleteList => "plugin.videos.lists.delete",
            Act::Play => "plugin.videos.action.play",
            Act::PlayFromStart => "plugin.videos.action.playFromStart",
            Act::Watched => "plugin.videos.action.markWatched",
            Act::Unwatched => "plugin.videos.action.markUnwatched",
            Act::Favorite => "plugin.videos.action.favorite",
            Act::Unfavorite => "plugin.videos.action.unfavorite",
            Act::Later => "plugin.videos.lists.addLater",
            Act::AddToList => "plugin.videos.lists.addTo",
            Act::RemoveFromList => "plugin.videos.lists.remove",
            Act::OpenShow => "plugin.videos.action.openShow",
            Act::SourcePage => "plugin.videos.discover.details",
            Act::Tags => "lite.videos.topics",
        })
    }

    pub fn icon(self) -> &'static str {
        match self {
            Act::Rescan => "ui/refresh",
            Act::Settings => "ui/settings",
            Act::OpenFiles => "ui/folder-open",
            Act::PlayAll | Act::Play => "ui/play",
            Act::PlayFromStart => "ui/rotate-left",
            Act::NewList | Act::AddToList | Act::Later => "ui/plus",
            Act::RenameList => "ui/pencil",
            Act::DeleteList | Act::RemoveFromList => "ui/trash",
            Act::Watched | Act::Unwatched => "ui/check",
            Act::Favorite | Act::Unfavorite => "ui/star",
            Act::OpenShow => "ui/layers",
            Act::SourcePage => "ui/link",
            Act::Tags => "ui/filter",
        }
    }

    pub fn danger(self) -> bool {
        matches!(self, Act::DeleteList)
    }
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
    /// The library's views in one line (a narrow window).
    ViewStrip,
    Card(u16, u32),
    /// The play button of a card that a press opens.
    CardPlay(u16, u32),
    ShelfPrev(u16),
    ShelfNext(u16),
    HeroAct(u16, u8),
    HeroDot(u16, u8),
    Folder(u16, u32),
    /// A button of a page's action row.
    PageAct(u16, u8),
    LoadMore,
    P(PHit),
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
    Reset,
    /// yt-dlp: install, or update the copy Videos keeps.
    Tool,
}

pub enum ConfirmFor {
    DeleteList(String),
}

pub enum PromptFor {
    /// A new list, with these videos in it.
    NewList(Vec<String>),
    RenameList(String),
}

pub struct FolderRow {
    pub path: String,
    pub display: String,
    pub missing: bool,
}

/// The yt-dlp line of the settings.
#[derive(Clone, Debug, PartialEq)]
pub enum ToolState {
    Missing,
    /// Found: its version, whether Videos keeps it (and can update it).
    Found { version: String, own: bool },
    Working,
}

pub struct Settings {
    pub modal: Modal,
    pub folders: Vec<FolderRow>,
    pub tool: ToolState,
}

pub enum Dialog {
    Confirm(Confirm, ConfirmFor),
    Prompt(Prompt, PromptFor),
    Settings(Box<Settings>),
}

/// What the open menu is about.
#[derive(Clone, Debug)]
pub enum MenuFor {
    Card(u16, u32),
    /// Discover's source chip.
    Source,
}

/// Window geometry, from `view::layout`.
#[derive(Default, Debug)]
pub struct Lay {
    pub compact: bool,
    pub search: R,
    /// Where the line of tags is in the page, and the line of the library's views.
    pub tags_y: f32,
    pub views_y: f32,
    pub rail: R,
    pub views: Vec<R>,
    pub status: R,
    pub body: R,
    /// Each block's top and height, in content coordinates.
    pub blocks: Vec<(f32, f32)>,
    /// Chips and buttons of the blocks that have them (content coordinates).
    pub parts: Vec<Vec<R>>,
    pub content_h: f32,
}

pub struct Videos {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    /// Full screen as last laid out.
    pub full: bool,
    /// The first scan waits for the files given on the command line.
    pub scan_after_open: bool,
    pub text: Text,
    pub home: PathBuf,
    pub db: Db,
    pub db_path: PathBuf,
    pub saved: Saved,
    pub trail: Vec<Detail>,
    pub query: String,
    pub blocks: Vec<Block>,
    pub empty: lite_ui::feedback::Empty,
    /// Network answers awaited for the blocks shown (stale tickets are dropped).
    pub waiting: Vec<u64>,
    pub disc_offset: usize,
    pub hero: usize,
    pub scan: ScanStatus,
    pub search: TextField,
    pub search_due: Option<Instant>,
    pub lay: Lay,
    pub scroll: Scroll,
    /// The library's rail.
    pub side: SideColumn,
    pub top: Top<Hit>,
    /// The head of the page and its picture, which gives the window its tint.
    pub head: Head,
    pub backs: Option<Backdrops>,
    pub head_shown: String,
    /// The top was a bar at the last paint.
    pub barred: bool,
    /// The library's views in one line (a narrow window).
    pub views: ChipStrip,
    pub covers: Option<art::Covers>,
    pub wanted: u64,
    pub net: Option<net::Net>,
    pub hits: Vec<(R, Hit)>,
    pub fx: Fades<Hit>,
    pub fx_running: bool,
    pub pointer: (f32, f32),
    pub menu: Option<(ContextMenu, MenuFor)>,
    pub dialog: Option<Dialog>,
    pub chooser: Option<FileChooser>,
    pub strips: Vec<ChipStrip>,
    /// The topics and categories behind the button beside the search, and the
    /// ones the user pinned.
    pub tags: Pinned,
    pub strip_press: Option<(u16, Option<u16>)>,
    pub toast: Toast,
    pub toast_new: bool,
    pub progress_due: Option<Instant>,
    /// The YouTube home's last answer (kept while the page is rebuilt).
    pub yt_chips: Vec<String>,
    pub yt_shelves: Vec<net::YtShelf>,
    /// Discover's shelves of the home, by source key.
    pub home_disc: Vec<(String, Vec<DVideo>)>,
    /// The page shown: Discover's or a YouTube search's results.
    pub dvideos: Vec<DVideo>,
    pub ytvideos: Vec<VideoResult>,
    pub player: Player,
    /// A ticket for the YouTube "up next" of the video playing.
    pub next_ticket: Option<u64>,
    /// The time the player state was last written for the MCP server.
    pub state_written: Option<Instant>,
    /// What plays, for the dock, the lock screen and the media keys.
    told: told::Told,
}

impl Videos {
    fn new(id: Id, home: PathBuf, db: Db, db_path: PathBuf) -> Videos {
        let saved: Saved = std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let mut player = Player::new(saved.volume.clamp(0.0, 1.0), saved.sub_lang.clone());
        player.corner = saved.corner;
        Videos {
            id,
            full: false,
            scan_after_open: false,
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
            empty: Default::default(),
            waiting: Vec::new(),
            disc_offset: 0,
            hero: 0,
            scan: ScanStatus::default(),
            search: TextField::new(""),
            search_due: None,
            lay: Lay::default(),
            scroll: Scroll::default(),
            side: SideColumn::default(),
            top: Top::default(),
            head: Head::default(),
            backs: Backdrops::new().ok(),
            head_shown: String::new(),
            barred: false,
            views: ChipStrip::default(),
            covers: art::Covers::new(),
            wanted: 0,
            net: None,
            hits: Vec::new(),
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
            menu: None,
            dialog: None,
            chooser: None,
            strips: Vec::new(),
            tags: Pinned::new(APP, true),
            strip_press: None,
            toast: Toast::default(),
            toast_new: false,
            progress_due: None,
            yt_chips: Vec::new(),
            yt_shelves: Vec::new(),
            home_disc: Vec::new(),
            dvideos: Vec::new(),
            ytvideos: Vec::new(),
            player,
            next_ticket: None,
            state_written: None,
            told: told::Told::default(),
        }
    }

    pub fn save_state(&mut self) {
        self.saved.volume = self.player.volume;
        self.saved.sub_lang = self.player.sub_lang.clone();
        self.saved.corner = self.player.corner;
        if let Ok(text) = serde_json::to_string(&self.saved) {
            let _ = lite_core::paths::write_atomic(&saved_path(), text.as_bytes());
        }
    }

    pub fn toast(&mut self, msg: impl Into<String>, error: bool) {
        self.toast.show(msg.into(), error);
        self.toast_new = true;
    }

    /// The player page shows (something was opened to play, and does not float).
    pub fn playing_page(&self) -> bool {
        self.player.active() && !self.player.mini
    }

    /// The window's shadow margin (none tiled or in full screen), where subsurfaces start.
    pub fn margin(&self, cx: &Cx<Self>) -> f32 {
        cx.window_margin(self.id)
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
        let full = cx.is_fullscreen(self.id);
        view::layout(self, full);
        self.barred = view::barred(self);
        self.retint(cx);
        self.place_video(cx);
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
        cx.set_tint(self.id, Some(view::tint(self)));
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

    /// The page scrolled, or is on its way: its pixels move.
    pub fn mark_scrolled(&mut self, cx: &mut Cx<Self>) {
        if view::barred(self) == self.barred {
            cx.mark_scroll(self.id, self.lay.body, &self.scroll);
        } else {
            self.mark_page(cx);
        }
    }

    /// The picture of the head is there: the window takes its tint.
    fn head_ready(&mut self, cx: &mut Cx<Self>) {
        if self.backs.as_mut().is_some_and(Backdrops::take) {
            self.retint(cx);
            cx.mark(self.id);
        }
    }

    /// Puts the picture and the overlay where the layout says; the window
    /// commits when a subsurface moved (their place applies on its commit).
    pub fn place_video(&mut self, cx: &mut Cx<Self>) {
        let margin = self.margin(cx);
        let scale = cx.win(self.id).map(|w| w.ui.scale()).unwrap_or(1.0);
        if self.player.place(&self.text, margin, scale) {
            cx.mark_area(self.id, (0.0, 0.0, 1.0, 1.0));
        }
        let fx = &self.fx;
        self.player.draw_overlay(&mut self.text, margin, &|h| fx.get(Hit::P(h)));
    }

    /// Reads the content of the page shown again, keeping the scroll.
    pub fn reload(&mut self, cx: &mut Cx<Self>) {
        model::load(self);
        self.relayout(cx);
        trim_heap();
    }

    pub fn set_section(&mut self, cx: &mut Cx<Self>, s: Section) {
        self.saved.section = s;
        self.trail.clear();
        self.query.clear();
        self.search.set("");
        self.disc_offset = 0;
        self.save_state();
        self.scroll.reset();
        self.strips.clear();
        self.reload(cx);
    }

    pub fn set_lib_view(&mut self, cx: &mut Cx<Self>, v: LibView) {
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
        match d {
            Detail::Show(_) | Detail::Folder(_) | Detail::List { .. } if self.saved.section != Section::Library => {
                self.saved.section = Section::Library;
                self.trail.clear();
            }
            _ => {}
        }
        self.trail.push(d);
        self.scroll.reset();
        self.strips.clear();
        self.reload(cx);
    }

    pub fn back(&mut self, cx: &mut Cx<Self>) -> bool {
        if self.playing_page() {
            if cx.is_fullscreen(self.id) {
                cx.set_fullscreen(self.id, false);
            } else {
                self.minimize(cx);
            }
            return true;
        }
        if self.trail.pop().is_some() {
            self.scroll.reset();
            self.strips.clear();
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
        let q = self.search.text().trim().to_string();
        if q == self.query {
            return;
        }
        self.query = q;
        self.trail.clear();
        self.disc_offset = 0;
        self.scroll.reset();
        self.strips.clear();
        self.reload(cx);
    }

    // ---------- the player ----------

    /// Plays `items` from `index` (at `start` seconds, else where it was left).
    pub fn play_items(&mut self, cx: &mut Cx<Self>, items: Vec<Item>, index: usize, start: Option<f64>) {
        if items.is_empty() {
            return;
        }
        self.menu = None;
        self.player.menu = None;
        // Music pauses while a video plays.
        lite_core::bus::send("lite-music-player", "pause");
        self.player.mini = false;
        self.player.hold = None;
        self.player.open(items, index, start);
        self.after_start();
        self.fx.reset();
        if !cx.is_fullscreen(self.id) {
            cx.set_window_controls(self.id, Some(player::HEADER / 2.0));
        }
        self.relayout(cx);
        self.write_state();
    }

    /// What follows a new current video: the YouTube ranker learns from it
    /// and "up next" is asked for.
    fn after_start(&mut self) {
        self.next_ticket = None;
        let Some(it) = self.player.current().cloned() else { return };
        if it.source == "youtube" {
            let seed = suggest::Seed { video_id: it.source_id.clone(), title: it.title.clone(), channel: it.author.clone() };
            suggest::ensure_loaded(&self.db, USER);
            suggest::record_watch(&self.db, USER, &seed);
            if !self.player.has_next() {
                if let Some(n) = &mut self.net {
                    self.next_ticket = Some(n.send(net::Job::YtSuggest(seed)));
                }
            }
        }
    }

    /// Back to the pages, the video going on in a corner (one that failed ends).
    pub fn minimize(&mut self, cx: &mut Cx<Self>) {
        if matches!(self.player.st.state, engine::State::Error | engine::State::Idle) {
            return self.close_player(cx);
        }
        self.player.save(&self.db);
        self.player.menu = None;
        self.player.seek_drag = None;
        self.player.vol_drag = false;
        self.player.mini = true;
        if cx.is_fullscreen(self.id) {
            cx.set_fullscreen(self.id, false);
        }
        cx.set_window_controls(self.id, Some(top::CY));
        self.fx.reset();
        self.save_state();
        notify_widgets();
        self.write_state();
        self.pages_again(cx);
    }

    /// The pages show again after the player. What was watched moved the shelves of the
    /// home and the library; results of the network stay as they are, where one was.
    fn pages_again(&mut self, cx: &mut Cx<Self>) {
        let web = self.saved.section == Section::Discover || !self.query.is_empty() || matches!(self.trail.last(), Some(Detail::Topic(_)));
        if web && !self.blocks.is_empty() {
            self.relayout(cx);
        } else {
            self.reload(cx);
        }
    }

    /// The floating player fills the window again.
    pub fn expand(&mut self, cx: &mut Cx<Self>) {
        self.player.mini = false;
        self.player.hold = None;
        self.player.covered = false;
        self.menu = None;
        self.search.focused = false;
        self.player.show_controls();
        if !cx.is_fullscreen(self.id) {
            cx.set_window_controls(self.id, Some(player::HEADER / 2.0));
        }
        self.fx.reset();
        self.relayout(cx);
        self.write_state();
    }

    /// Whether something the window paints lies over the floating player.
    fn mini_covered(&self) -> bool {
        let b = self.player.lay.bar;
        let over = |r: R| lite_ui::geom::overlaps(inflate(r, 10.0), b);
        self.dialog.is_some() || self.chooser.is_some() || self.tags.is_open() || self.menu.as_ref().is_some_and(|(m, _)| over(m.area())) || self.top.bar.menu_rows().any(|(r, _)| over(r))
    }

    pub fn close_player(&mut self, cx: &mut Cx<Self>) {
        self.player.stop(&self.db);
        self.next_ticket = None;
        if cx.is_fullscreen(self.id) {
            cx.set_fullscreen(self.id, false);
        }
        cx.set_window_controls(self.id, Some(top::CY));
        self.fx.reset();
        self.save_state();
        notify_widgets();
        self.write_state();
        self.pages_again(cx);
    }

    pub fn toggle_full(&mut self, cx: &mut Cx<Self>) {
        let on = !cx.is_fullscreen(self.id);
        cx.set_fullscreen(self.id, on);
    }

    /// Writes what plays for the MCP server (on changes, and every few
    /// seconds while playing).
    pub fn write_state(&mut self) {
        self.state_written = Some(Instant::now());
        self.told.tell(&self.player);
        let path = state_path();
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let mut v = self.player.state_json();
        v["kind"] = if self.player.active() { "video" } else { "none" }.into();
        let _ = lite_core::paths::write_atomic(&path, v.to_string().as_bytes());
    }

    fn player_ready(&mut self, cx: &mut Cx<Self>) {
        let was = self.player.st.state;
        let had = self.player.st.size;
        let changed = self.player.take(&self.db);
        let st = self.player.st.state;
        if st == engine::State::Ended && was != engine::State::Ended {
            self.player.save(&self.db);
            if self.player.next(&self.db) {
                self.after_start();
            } else if let Some(v) = self.player.youtube_next.first().cloned() {
                // A YouTube video ends: the first of "up next" follows.
                let rows = model::youtube_rows(self, std::slice::from_ref(&v));
                if !rows.is_empty() {
                    let mut list = self.player.items.clone();
                    let i = list.len();
                    list.extend(rows);
                    self.player.open(list, i, Some(0.0));
                    self.after_start();
                }
            }
            notify_widgets();
        }
        if changed {
            // The play button and the time on the full-screen bar too.
            self.player.mark_overlay_all();
            if had != self.player.st.size || was != self.player.st.state {
                self.relayout(cx);
            } else {
                cx.mark(self.id);
                self.place_video(cx);
            }
            self.write_state();
        }
        self.progress_due = (self.player.st.state == engine::State::Playing).then(|| Instant::now() + PROGRESS_EVERY);
    }

    // ---------- background work ----------

    fn net_ready(&mut self, cx: &mut Cx<Self>) {
        let Some(n) = &mut self.net else { return };
        let done = n.take();
        let mut dirty = false;
        for (ticket, d) in done {
            match d {
                net::Done::Resolved(r, then) => match r {
                    Ok(items) if !items.is_empty() => self.resolved(cx, items, then),
                    Ok(_) => self.toast(t("plugin.videos.discover.unavailable"), true),
                    Err(e) => {
                        eprintln!("{APP}: discover: {e}");
                        self.toast(t("plugin.videos.discover.unavailable"), true);
                    }
                },
                net::Done::YtSuggest(v) => {
                    if Some(ticket) == self.next_ticket {
                        self.next_ticket = None;
                        self.player.youtube_next = v;
                    }
                }
                net::Done::Scanned(r) => {
                    self.scan = ScanStatus::default();
                    if let Err(e) = r {
                        eprintln!("{APP}: scan: {e}");
                    }
                    if let Some(c) = &mut self.covers {
                        c.retry();
                    }
                    notify_widgets();
                    if !self.playing_page() && matches!(self.saved.section, Section::Library | Section::Home) {
                        self.reload(cx);
                    } else {
                        self.mark_scan(cx);
                    }
                }
                net::Done::Opened(r) => match {
                    engine::mark("file opened");
                    if std::mem::take(&mut self.scan_after_open) {
                        self.start_scan(false);
                    }
                    r
                } {
                    Ok(items) if !items.is_empty() => self.play_items(cx, items, 0, None),
                    Ok(_) => self.toast(t("plugin.videos.toast.openFailed"), true),
                    Err(e) => {
                        eprintln!("{APP}: open: {e}");
                        self.toast(t("plugin.videos.toast.openFailed"), true);
                    }
                },
                net::Done::Tool(r) => {
                    match r {
                        Ok(_) => self.toast(t("plugin.videos.youtube.ready"), false),
                        Err(e) => {
                            eprintln!("{APP}: yt-dlp: {e}");
                            self.toast(t("plugin.videos.youtube.toolFailed"), true);
                        }
                    }
                    if let Some(Dialog::Settings(s)) = &mut self.dialog {
                        s.tool = input::tool_state();
                        cx.mark(self.id);
                    }
                }
                other => {
                    if let Some(i) = self.waiting.iter().position(|t| *t == ticket) {
                        self.waiting.remove(i);
                        model::answer(self, other);
                        dirty = true;
                    }
                }
            }
        }
        if dirty && !self.playing_page() {
            self.relayout(cx);
        }
        if self.waiting.is_empty() {
            trim_heap();
        }
    }

    fn resolved(&mut self, cx: &mut Cx<Self>, items: Vec<Item>, then: net::Then) {
        let ids: Vec<String> = items.iter().map(|i| i.id.clone()).collect();
        match then {
            net::Then::Play => self.play_items(cx, items, 0, None),
            net::Then::Later => input::add_to_later(self, &ids),
            net::Then::AddTo(list) => input::add_to_list(self, &list, &ids),
        }
    }

    fn covers_ready(&mut self, cx: &mut Cx<Self>) {
        if self.covers.as_mut().is_some_and(|c| c.take()) {
            self.wanted = 0;
            cx.mark(self.id);
        }
    }

    pub fn mark_hit(&mut self, cx: &mut Cx<Self>, h: Hit) {
        let margin = self.margin(cx);
        let rects: Vec<R> = self.hits.iter().filter(|(_, hh)| *hh == h).map(|(r, _)| *r).collect();
        for r in rects {
            cx.mark_area(self.id, inflate(r, 4.0));
            if let Hit::P(_) = h {
                self.player.mark_overlay(inflate(r, 4.0), margin);
            }
        }
    }

    pub fn start_scan(&mut self, full: bool) {
        if let Some(n) = &mut self.net {
            n.send(net::Job::Scan(full));
            self.scan.running = true;
        }
    }
}

fn main() {
    engine::started();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    if args.first().map(String::as_str) == Some("--widgets") {
        return widget::run();
    }
    // `lite-videos [<file>... | play <json> | control <json> | show | debug …]`:
    // a running window takes it.
    // (`lite_core::bus::send_or_start` passes the whole message as one argument.)
    let joined = args.join(" ");
    let cmd = match joined.split(' ').next().unwrap_or("") {
        "" => "show".to_string(),
        "play" | "control" | "debug" | "show" | "refresh" | "scan" | "open" => joined,
        _ => {
            // Files as paths, from here or as `file://`; web addresses as they are.
            let web = |a: &String| a.starts_with("http://") || a.starts_with("https://");
            let list: Vec<String> = args.iter().map(|a| if web(a) { a.clone() } else { lite_core::open::arg_path(a).to_string_lossy().into_owned() }).collect();
            format!("open {}", serde_json::to_string(&list).unwrap_or_default())
        }
    };
    if app::send(APP, &cmd) {
        return;
    }
    let db = open_db().unwrap_or_else(|e| {
        eprintln!("{APP}: {e}");
        std::process::exit(1);
    });
    let home = home_dir();
    app::run(APP, move |cx: &mut Cx<Videos>| {
        let id = cx.open_window(WindowSpec { app_id: APP, title: t("plugin.videos.title").to_string(), size: (980, 640), min_size: (320, 360) });
        cx.set_window_controls(id, Some(top::CY));
        cx.set_tint(id, Some(view::OWN));
        let mut me = Videos::new(id, home.clone(), db, db_path());
        me.net = net::Net::new(me.db_path.clone(), home.clone());
        model::load(&mut me);
        // A first run with an empty library: scan the folders.
        // Files to play go first (the scan would race their entries).
        if library::summary(&me.db, USER).ok().and_then(|v| v["videos"].as_i64()).unwrap_or(0) == 0 {
            if cmd.starts_with("open ") {
                me.scan_after_open = true;
            } else {
                me.start_scan(false);
            }
        }
        if cmd != "show" {
            input::command(&mut me, cx, &cmd);
        }
        me
    });
}

// ---------- the App ----------

/// What a row of the top bar's window menu does.
#[derive(Clone, Copy)]
enum MenuKey {
    Section(Section),
    Act(Act),
    /// A key of the player, with Shift.
    Player(char, bool),
}

impl Videos {
    fn menu_list(&self) -> Vec<(MenuKey, lite_ui::chrome::MenuEntry)> {
        use lite_ui::chrome::{MenuEntry, Spot, Title};
        let mut v: Vec<(MenuKey, MenuEntry)> = view::pages(self)
            .into_iter()
            .zip(SECTIONS)
            .map(|((_, name, icon), (s, ..))| (MenuKey::Section(s), MenuEntry::section(0, name, Some(icon), self.saved.section == s)))
            .collect();
        for (a, mut e) in lite_ui::chrome::from_actions(&view::menu_actions(self)) {
            e.icon = Some(a.icon().to_string());
            v.push((MenuKey::Act(a), e));
        }
        if self.player.active() {
            let p = &self.player;
            let n = crate::player::SKIP_S.to_string();
            let mut row = |c, shift, label: &str, icon, on: bool, off: bool| v.push((MenuKey::Player(c, shift), MenuEntry::action(0, label, Some(icon)).on(on).disabled(off)));
            row(' ', false, t(if p.playing() { "plugin.videos.action.pause" } else { "plugin.videos.action.play" }), if p.playing() { "ui/pause" } else { "ui/play" }, false, false);
            row('j', false, &i18n::tf("plugin.videos.action.back10", &[("n", &n)]), "ui/undo", false, false);
            row('l', false, &i18n::tf("plugin.videos.action.forward10", &[("n", &n)]), "ui/redo", false, false);
            row('n', true, t("plugin.videos.action.next"), "ui/skip-next", false, !p.has_next());
            row('p', true, t("plugin.videos.action.previous"), "ui/skip-previous", false, !p.has_prev());
            row('m', false, t("plugin.videos.action.mute"), "ui/volume", p.muted, false);
        }
        lite_ui::chrome::arrange(v, |k| match k {
            MenuKey::Section(_) => Spot::new(Title::Go),
            MenuKey::Act(Act::Settings) => Spot::new(Title::App),
            MenuKey::Act(Act::OpenFiles) => Spot::new(Title::File).keys("Ctrl+O"),
            MenuKey::Act(Act::Tags) => Spot::new(Title::View),
            MenuKey::Act(_) => Spot::new(Title::File),
            MenuKey::Player(' ', _) => Spot::new(Title::Playback).keys("Space"),
            MenuKey::Player('j', _) => Spot::new(Title::Playback).keys("←"),
            MenuKey::Player('l', _) => Spot::new(Title::Playback).keys("→"),
            MenuKey::Player('n', _) => Spot::new(Title::Playback).keys("Shift+N").line(),
            MenuKey::Player('p', _) => Spot::new(Title::Playback).keys("Shift+P"),
            MenuKey::Player(..) => Spot::new(Title::Playback).keys("M").line(),
        })
    }
}

impl App for Videos {
    fn window_menu(&self, _id: Id) -> Vec<lite_ui::chrome::MenuEntry> {
        lite_ui::chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        match lite_ui::chrome::pick(self.menu_list(), action) {
            Some(MenuKey::Section(s)) => {
                if self.playing_page() {
                    self.minimize(cx);
                }
                self.set_section(cx, s)
            }
            Some(MenuKey::Act(a)) => self.act(cx, a),
            Some(MenuKey::Player(c, shift)) => self.player_key(cx, Key { code: 0, ch: Some(c), letter: Some(c), ctrl: false, shift, alt: false }),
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

    fn keeps_awake(&self) -> Option<Id> {
        (self.player.active() && self.player.playing()).then_some(self.id)
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        self.w = w as f32;
        self.h = h as f32;
        self.full = cx.is_fullscreen(id);
        engine::mark("window configured");
        self.menu = None;
        self.player.menu = None;
        if self.player.view.is_none() {
            if let Some(win) = cx.win(id) {
                let (wl, scale, frac) = (win.ui.wl.clone(), win.ui.scale(), win.ui.has_viewport());
                self.player.attach(&wl, scale, frac);
            }
        }
        // In full screen the window controls go (the picture takes it all).
        let full = cx.is_fullscreen(id);
        let controls = if full { None } else { Some(if self.playing_page() { player::HEADER / 2.0 } else { top::CY }) };
        cx.set_window_controls(id, controls);
        if let Some(fc) = &mut self.chooser {
            fc.layout(&self.text, self.w, self.h);
        }
        self.relayout(cx);
        self.tags.resize((self.w, self.h));
        self.layout_dialogs();
        if self.player.active() {
            self.write_state();
        }
    }

    /// `show`, `refresh`, `scan`, `open <json paths>`, `play <json>`,
    /// `control <json>` (the MCP server) and `debug …` for the tests.
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        input::command(self, cx, msg.trim());
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        self.player.stop(&self.db);
        self.save_state();
        let _ = std::fs::remove_file(state_path());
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
        if self.search_due.is_some_and(|due| now >= due) {
            self.search_due = None;
            self.run_search(cx);
        }
        if self.player.active() {
            let margin = self.margin(cx);
            let shown_before = self.player.controls_shown();
            let (progress, over) = self.player.tick(&self.db);
            if shown_before != self.player.controls_shown() || over {
                // The bar came or went (full screen), or the cue changed.
                self.player.mark_overlay_all();
                self.place_video(cx);
            }
            if progress && self.player.controls_shown() && self.progress_due.is_none_or(|due| now >= due) {
                self.progress_due = Some(now + PROGRESS_EVERY);
                for r in self.player.progress_areas() {
                    if self.player.lay.full {
                        self.player.mark_overlay(r, margin);
                    } else {
                        cx.mark_area(self.id, r);
                    }
                }
                let fx = &self.fx;
                self.player.draw_overlay(&mut self.text, margin, &|h| fx.get(Hit::P(h)));
            }
            if progress && self.state_written.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(5)) {
                self.write_state();
            }
        }
        if self.player.mini {
            let covered = self.mini_covered();
            if covered != self.player.covered {
                self.player.covered = covered;
                self.place_video(cx);
                cx.mark_area(self.id, self.player.mini_area());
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
            let mut r = self.toast.place(&self.text, self.w, self.h);
            let b = self.player.lay.bar;
            if self.player.mini && lite_ui::geom::overlaps(r, self.player.mini_area()) {
                // Over the floating player, whose picture would hide it.
                r = self.toast.place_in(&self.text, (0.0, 0.0, self.w, b.1 + 10.0));
            }
            cx.mark_area(self.id, inflate(r, 14.0));
        }
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        let mut overlay = false;
        for h in running {
            overlay |= matches!(h, Hit::P(_));
            self.mark_hit(cx, h);
        }
        if overlay {
            let margin = self.margin(cx);
            let fx = &self.fx;
            self.player.draw_overlay(&mut self.text, margin, &|h| fx.get(Hit::P(h)));
        }
        if let Some(r) = self.tags.tick(&self.text, (self.w, self.h)) {
            cx.mark_area(self.id, r);
        }
        self.side.mark(cx, self.id);
        self.mark_scrolled(cx);
        if self.views.running() {
            cx.mark_area(self.id, view::views_view(self));
        }
        for b in 0..self.strips.len() {
            if self.strips[b].running() {
                cx.mark_area(self.id, view::strip_view(self, b));
            }
        }
        if let Some(fc) = &mut self.chooser {
            let ev = fc.tick();
            self.chooser_event(cx, ev);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running || self.scroll.running() || self.side.running() || self.tags.animating() || self.views.running() || self.strips.iter().any(ChipStrip::running) || self.chooser.as_ref().is_some_and(|fc| fc.animating())
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let player = self.player.wake_in(PROGRESS_EVERY).map(|d| now + d);
        [self.toast.deadline().map(|t| t + Duration::from_millis(5)), self.search_due, player, self.tags.wake_in().map(|d| now + d)].into_iter().flatten().map(|t| t.saturating_duration_since(now)).min()
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = Vec::new();
        if let Some(c) = &self.covers {
            v.push(c.fd());
        }
        if let Some(b) = &self.backs {
            v.push(b.fd());
        }
        if let Some(n) = &self.net {
            v.push(n.fd());
        }
        v.extend(self.player.fds());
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
        if self.backs.is_some() {
            if i == 0 {
                return self.head_ready(cx);
            }
            i -= 1;
        }
        if self.net.is_some() {
            if i == 0 {
                return self.net_ready(cx);
            }
        }
        self.player_ready(cx);
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.relayout(cx);
    }
}
