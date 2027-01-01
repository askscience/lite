//! lite-photos: the photo and video library.
//!
//! Ported from LiteAura's Photos plugin: the same core (lite-photos-core:
//! the index in SQLite, EXIF, places, albums, the app's own trash), the same
//! translations (`i18n/`, read with `lite_ui::i18n`) in Lite's look: the top
//! with its pages (Library, Places, Albums), the search and the tools (select,
//! fewer or more details, tags, look for new photos, import, settings), the
//! library's sections on the left (All, Favourites, Videos, Recently added,
//! Trash), the newest photo as the page's head, and a virtual grid of square
//! cells grouped by year, month or day with their headers.
//! A photo opens in the viewer (zoom and pan, previous and next, the info
//! panel with the EXIF data, a slideshow, rotate, favourite, trash); the
//! editor adjusts it with eight dials, crops, turns and flips it, keeps
//! the recipe per photo (the file is never changed) and saves an edited copy.
//!
//! In a narrow window the sections become a line of chips and the bars fold
//! their tools into a More menu.
//!
//! Everything slow runs off the UI thread: the indexer (`indexer`, nice 19,
//! paced, inotify on the library's folders, nothing while idle) and the
//! pictures (`thumbs`: grid thumbnails from the disk cache Lite's Files
//! keeps, the viewer's screen-sized decode, the editor's preview). A frame
//! paints only the rows in view, found by binary search in a layout made
//! once per listing and width.

mod board;
mod editor;
mod face;
mod indexer;
mod input;
mod mcp;
mod model;
mod thumbs;
mod view;
mod viewer;
mod widget;

use std::collections::{HashMap, HashSet};
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_photos_core::library::{self, ScanStatus};
use lite_photos_core::store::{self, Filter, Row};
use lite_photos_core::thumbs::Source;
use lite_photos_core::{ops, paths, MIGRATIONS};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::backdrop::Backdrops;
use lite_ui::chipstrip::ChipStrip;
use lite_ui::dialog::{Confirm, Prompt};
use lite_ui::feedback::{Empty, Toast};
use lite_ui::field::{TextField, ToggleRow};
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Filter as FileFilter, Options};
use lite_ui::geom::inflate;
use lite_ui::head::Head;
use lite_ui::menu::ContextMenu;
use lite_ui::overlay::Modal;
use lite_ui::parts::PageTitle;
use lite_ui::pinned::{TagGroup, Pinned, Tag, TagEvent, Took};
use lite_ui::scroll::Scroll;
use lite_ui::sidecolumn::SideColumn;
use lite_ui::top::{self, Top};
use lite_ui::{i18n, Canvas, Key, Text, R};
use serde_json::{json, Value};

use model::{Grid, Group, Level};

/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";
pub const APP: &str = "lite-photos";

pub const DOUBLE_CLICK: Duration = Duration::from_millis(420);
pub const SEARCH_DELAY: Duration = Duration::from_millis(300);
const LONG_PRESS: Duration = Duration::from_millis(520);
/// While a first scan runs, the grid reloads at most this often.
const RELOAD_EVERY: Duration = Duration::from_secs(3);

pub fn t(key: &'static str) -> &'static str {
    i18n::t(key)
}

/// The widgets show the photos: tell them something changed.
pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

// ---------- views ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    All,
    Favorites,
    Videos,
    Recent,
    Places,
    Albums,
    Trash,
    Album(i64),
    Results,
    Search,
}

/// The rail (LiteAura's `SECTIONS`): kind, icon, label key.
pub const SECTIONS: [(Kind, &str, &str); 7] = [
    (Kind::All, "ui/image", "plugin.photos.section.library"),
    (Kind::Favorites, "ui/star", "plugin.photos.section.favorites"),
    (Kind::Videos, "ui/video", "plugin.photos.section.videos"),
    (Kind::Recent, "ui/history", "plugin.photos.section.recent"),
    (Kind::Places, "ui/pin", "plugin.photos.section.places"),
    (Kind::Albums, "ui/layers", "plugin.photos.section.albums"),
    (Kind::Trash, "ui/trash", "plugin.photos.section.trash"),
];

#[derive(Clone, Debug)]
pub struct View {
    pub kind: Kind,
    /// An album's name, a result set's title, the search text.
    pub title: String,
    /// The filter of a result set (`photos_show`, a place).
    pub filter: Filter,
    pub prev: Option<Box<View>>,
}

impl View {
    pub fn section(kind: Kind) -> View {
        View { kind, title: String::new(), filter: Filter::default(), prev: None }
    }

    pub fn is_grid(&self) -> bool {
        !matches!(self.kind, Kind::Places | Kind::Albums)
    }

    /// Named content (an album, results, a search) rather than a section.
    pub fn is_content(&self) -> bool {
        matches!(self.kind, Kind::Album(_) | Kind::Results | Kind::Search)
    }

    /// The listing's filter.
    pub fn params(&self) -> Filter {
        let v = |s: &str| Filter { view: Some(s.into()), ..Filter::default() };
        match self.kind {
            Kind::Favorites => v("favorites"),
            Kind::Videos => v("videos"),
            Kind::Recent => v("recent"),
            Kind::Trash => v("trash"),
            Kind::Album(id) => Filter { album_id: Some(id), ..Filter::default() },
            Kind::Results => self.filter.clone(),
            Kind::Search => Filter { q: Some(self.title.clone()), ..Filter::default() },
            _ => Filter::default(),
        }
    }

    /// The rail's section for this view.
    pub fn rail_kind(&self) -> Kind {
        match self.kind {
            Kind::Album(_) => Kind::Albums,
            Kind::Results | Kind::Search => match &self.prev {
                Some(p) => p.rail_kind(),
                None => Kind::All,
            },
            k => k,
        }
    }
}

// ---------- actions ----------

/// A command of a bar or a menu.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    ZoomOut,
    ZoomIn,
    Select,
    Scan,
    Import,
    Settings,
    Slideshow,
    RenameAlbum,
    DeleteAlbum,
    NewAlbum,
    EmptyTrash,
    SelectAll,
    Favorite,
    Unfavorite,
    AddToAlbum,
    RemoveFromAlbum,
    Export,
    Trash,
    Restore,
    DeleteForever,
    Done,
    Open,
    Download,
    CopyTo,
    Cover,
    Background,
    Info,
    StopSlideshow,
    RotateLeft,
    RotateRight,
    Edit,
    Share,
    More,
    Play,
    Undo,
    Redo,
    Revert,
    SaveCopy,
    FlipH,
    FlipV,
}

impl Act {
    pub fn label(self) -> &'static str {
        t(match self {
            Act::ZoomOut => "plugin.photos.zoom.out",
            Act::ZoomIn => "plugin.photos.zoom.in",
            Act::Select => "plugin.photos.select.title",
            Act::Scan => "plugin.photos.action.scan",
            Act::Import => "plugin.photos.action.import",
            Act::Settings => "plugin.photos.settings.title",
            Act::Slideshow => "plugin.photos.action.slideshow",
            Act::RenameAlbum => "plugin.photos.album.rename",
            Act::DeleteAlbum => "plugin.photos.album.delete",
            Act::NewAlbum => "plugin.photos.album.new",
            Act::EmptyTrash => "plugin.photos.trash.empty",
            Act::SelectAll => "plugin.photos.select.all",
            Act::Favorite => "plugin.photos.action.favorite",
            Act::Unfavorite => "plugin.photos.action.unfavorite",
            Act::AddToAlbum => "plugin.photos.action.addToAlbum",
            Act::RemoveFromAlbum => "plugin.photos.action.removeFromAlbum",
            Act::Export => "plugin.photos.action.export",
            Act::Trash => "plugin.photos.action.trash",
            Act::Restore => "plugin.photos.action.restore",
            Act::DeleteForever => "plugin.photos.action.deleteForever",
            Act::Done => "plugin.photos.select.done",
            Act::Open => "plugin.photos.action.open",
            Act::Download => "plugin.photos.action.download",
            Act::CopyTo => "plugin.photos.action.copyTo",
            Act::Cover => "plugin.photos.album.useAsCover",
            Act::Background => "lite.background.set",
            Act::Info => "plugin.photos.viewer.info",
            Act::StopSlideshow => "plugin.photos.viewer.stopSlideshow",
            Act::RotateLeft => "plugin.photos.viewer.rotateLeft",
            Act::RotateRight => "plugin.photos.viewer.rotateRight",
            Act::Edit => "plugin.photos.viewer.edit",
            Act::Share => "plugin.photos.viewer.share",
            Act::More => "plugin.photos.viewer.more",
            Act::Play => "plugin.photos.action.play",
            Act::Undo => "plugin.image.toolbar.undo",
            Act::Redo => "plugin.image.toolbar.redo",
            Act::Revert => "plugin.image.oneClick.revert",
            Act::SaveCopy => "plugin.image.menu.saveCopy",
            Act::FlipH => "plugin.image.menu.flipH",
            Act::FlipV => "plugin.image.menu.flipV",
        })
    }

    pub fn icon(self) -> &'static str {
        match self {
            Act::ZoomOut => "ui/zoom-out",
            Act::ZoomIn => "ui/zoom-in",
            Act::Select | Act::SelectAll => "ui/select-all",
            Act::Scan => "ui/refresh",
            Act::Import => "ui/upload",
            Act::Settings => "ui/settings",
            Act::Slideshow | Act::StopSlideshow => "ui/present",
            Act::RenameAlbum => "ui/pencil",
            Act::DeleteAlbum | Act::EmptyTrash | Act::Trash | Act::DeleteForever => "ui/trash",
            Act::NewAlbum => "ui/plus",
            Act::Favorite | Act::Unfavorite => "ui/star",
            Act::AddToAlbum => "ui/layers",
            Act::RemoveFromAlbum => "ui/minus",
            Act::Export | Act::Download => "ui/download",
            Act::Restore | Act::Undo => "ui/undo",
            Act::Redo => "ui/redo",
            Act::Done => "ui/check",
            Act::Open => "ui/expand",
            Act::CopyTo => "ui/folder",
            Act::Cover => "ui/image",
            Act::Background => "ui/monitor",
            Act::Info => "ui/info",
            Act::RotateLeft => "ui/rotate-left",
            Act::RotateRight => "ui/rotate-right",
            Act::Edit => "ui/brush",
            Act::Share => "ui/send",
            Act::More => "ui/more",
            Act::Play => "ui/play",
            Act::Revert => "ui/history",
            Act::SaveCopy => "ui/save",
            Act::FlipH => "ui/flip-h",
            Act::FlipV => "ui/flip-v",
        }
    }

    pub fn danger(self) -> bool {
        matches!(self, Act::DeleteAlbum | Act::EmptyTrash | Act::Trash | Act::DeleteForever)
    }
}

/// The bars over an open photo, whose tools fold into a More menu.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum BarId {
    Viewer,
    Editor,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    /// A tool of the top, or its More.
    Act(Act),
    More,
    /// The pinned tags' menu.
    Tags,
    /// A page of the strip.
    Page(u8),
    /// An action of the page's head.
    HeadAct(Act),
    /// The sections of a narrow window, beside the chips.
    ChipStrip,
    Bar(BarId, Act),
    BarMore(BarId),
    Search,
    SearchClear,
    Section(u8),
    Back,
    /// A group header's "Select these".
    Group(u32),
    Cell(u32),
    Album(u32),
    Place(u32),
    EmptyAction,
    VPrev,
    VNext,
    VStage,
    VInfoClose,
    VPlay,
    EMode(u8),
    EDial(u8),
    /// The aspect ratio of the crop, a select.
    ERatio,
    EHandle(u8),
    ECanvas,
    /// What only the board has.
    Board(face::Bd),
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
    Drives,
    Places,
    Rescan,
    Pick(u16),
    PickNew,
}

#[derive(Debug)]
pub enum ConfirmFor {
    DeleteForever(Vec<i64>),
    EmptyTrash,
    DeleteAlbum(i64),
}

#[derive(Debug)]
pub enum PromptFor {
    /// A new album, with these photos in it.
    NewAlbum(Vec<i64>),
    RenameAlbum(i64),
}

/// A folder of the library, in the settings.
pub struct FolderRow {
    pub path: String,
    pub display: String,
    pub kind: String,
}

pub struct Settings {
    pub modal: Modal,
    pub folders: Vec<FolderRow>,
    pub drives: bool,
    pub places: bool,
    pub drives_row: ToggleRow,
    pub places_row: ToggleRow,
}

/// The album picker ("Add to album").
pub struct Pick {
    pub modal: Modal,
    pub ids: Vec<i64>,
}

pub enum Dialog {
    Confirm(Confirm, ConfirmFor),
    Prompt(Prompt, PromptFor),
    Settings(Box<Settings>),
    Pick(Box<Pick>),
}

/// What the open menu is about.
#[derive(Clone, Debug)]
pub enum MenuFor {
    /// The crop's aspect ratios.
    Ratio,
    /// Photos (a cell's menu): the grid index pressed and the photos.
    Photos(usize, Vec<i64>),
    /// The folded tools of a bar.
    Folded(BarId),
    /// The export choices for these photos.
    Export(Vec<i64>),
    /// The viewer's More.
    Viewer,
}

/// What the open file chooser is for.
#[derive(Clone, Debug)]
pub enum ChooseFor {
    Import,
    AddFolder,
    CopyTo(Vec<i64>),
    /// Save one photo's file, or a zip of several.
    Download(Vec<i64>),
    /// The editor's edited copy.
    SaveCopy,
}

#[derive(Clone, Debug)]
pub struct AlbumInfo {
    pub id: i64,
    pub name: String,
    pub count: i64,
    pub cover: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct PlaceInfo {
    pub name: String,
    pub count: i64,
    pub cover: Option<i64>,
    pub keys: String,
}

/// Window geometry, from `view::layout`.
#[derive(Default, Debug)]
pub struct Lay {
    pub compact: bool,
    pub search: R,
    /// The side column with the sections: no width when they are chips or not there.
    pub rail: R,
    pub sections: Vec<R>,
    /// The scan's progress: on screen in the column, on the page under the chips.
    pub status: R,
    /// The page, which scrolls from the top of the window.
    pub body: R,
    /// Where the chips, the tags and the photos begin, from the page's top.
    pub chips_y: f32,
    pub tags_y: f32,
    pub grid_y: f32,
    /// Album or place cards, from the page's top.
    pub cards: Vec<R>,
}

/// The held button in the grid.
#[derive(Clone, Debug, PartialEq)]
pub enum Press {
    None,
    /// On a cell: a click on release, selecting after a long press.
    Cell { idx: usize, x: f32, y: f32, at: Instant, long: bool },
}

pub struct Photos {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    pub home: PathBuf,
    pub db: Db,
    pub db_path: PathBuf,
    pub view: View,
    pub level: Level,
    pub rows: Vec<Row>,
    pub groups: Vec<Group>,
    pub grid: Grid,
    /// (listing generation, width) the grid was laid out for.
    pub grid_key: (u64, u32),
    pub gen: u64,
    pub loaded: bool,
    pub sources: HashMap<i64, Source>,
    pub albums: Vec<AlbumInfo>,
    pub places: Vec<PlaceInfo>,
    pub selecting: bool,
    pub sel: HashSet<i64>,
    pub anchor: Option<usize>,
    pub search: TextField,
    pub search_due: Option<Instant>,
    /// Albums, places and saved searches, behind the button beside the search.
    pub tags: Pinned,
    pub scan: ScanStatus,
    pub naming: bool,
    pub last_reload: Instant,
    pub reload_due: Option<Instant>,
    pub lay: Lay,
    pub scroll: Scroll,
    /// The rail's sections.
    pub side: SideColumn,
    pub top: Top<Hit>,
    /// Whether the top is a bar now.
    pub barred: bool,
    pub head: Head,
    /// The title of a page with no head.
    pub page_title: PageTitle,
    /// The photo in the head, and where it was taken.
    pub head_id: Option<i64>,
    pub head_place: Option<(i64, String)>,
    pub backs: Option<Backdrops>,
    /// The sections of a narrow window, and the one under the pointer's press.
    pub chips: ChipStrip,
    pub chip_press: Option<Option<u8>>,
    pub empty_h: f32,
    pub thumbs: Option<thumbs::Thumbs>,
    pub wanted: u64,
    pub indexer: Option<indexer::Indexer>,
    pub hits: Vec<(R, Hit)>,
    /// The hit list of the paint before (`lite_ui::geom::keep_hits`).
    pub prev_hits: Vec<(R, Hit)>,
    pub modal_from: usize,
    pub fx: Fades<Hit>,
    pub fx_running: bool,
    pub pointer: (f32, f32),
    pub press: Press,
    pub menu: Option<(ContextMenu, MenuFor)>,
    pub dialog: Option<Dialog>,
    pub chooser: Option<(FileChooser, ChooseFor)>,
    pub toast: Toast,
    pub toast_new: bool,
    pub empty: Empty,
    pub viewer: Option<viewer::Viewer>,
    pub editor: Option<editor::Editor>,
    /// A `view <json>` given at start, shown once the window has a size.
    pub pending: Option<Value>,
    /// The other face, of the experimental session.
    pub face: Option<face::Face>,
    /// It is there, also while it is being painted.
    pub on_board: bool,
    /// The last number of a picture asked for the editor of the board.
    pub wanted_base: u64,
    /// Time of the last listing, for `LITE_UI_TRACE`.
    pub list_ms: f32,
}

// ---------- settings ----------

fn settings_path() -> PathBuf {
    lite_core::paths::data_dir("photos").join("settings.json")
}

fn place_tag(name: &str) -> Tag {
    let name = if name.is_empty() { t("plugin.photos.places.unnamed") } else { name };
    Tag::new(format!("place:{name}"), name, "ui/pin")
}

/// The menu of the tags button: the albums, then the places.
pub fn tag_groups(albums: &[AlbumInfo], places: &[PlaceInfo]) -> Vec<TagGroup> {
    vec![
        TagGroup::new(t("plugin.photos.section.albums"), albums.iter().map(|a| Tag::new(format!("album:{}", a.id), &*a.name, "ui/layers")).collect()),
        TagGroup::new(t("plugin.photos.section.places"), places.iter().map(|p| place_tag(&p.name)).collect()),
    ]
    .into_iter()
    .filter(|g| !g.tags.is_empty())
    .collect()
}

pub fn albums_of(db: &Db) -> Vec<AlbumInfo> {
    store::albums(db, USER)
            .unwrap_or_default()
            .iter()
            .map(|a| AlbumInfo { id: a["id"].as_i64().unwrap_or(0), name: a["name"].as_str().unwrap_or("").to_string(), count: a["count"].as_i64().unwrap_or(0), cover: a["cover_id"].as_i64() })
            .collect()
}

pub fn places_of(db: &Db) -> Vec<PlaceInfo> {
    let v = store::places(db, USER).unwrap_or(Value::Null);
    v["places"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|g| {
                        let mut name = [g["name"].as_str().unwrap_or(""), g["country"].as_str().unwrap_or("")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
                        if name.is_empty() {
                            // Not named yet (or names offline): where it is.
                            name = model::format_coords(g["lat"].as_f64().unwrap_or(0.0), g["lon"].as_f64().unwrap_or(0.0));
                        }
                        let keys = match &g["keys"] {
                            Value::Array(k) => k.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(";"),
                            Value::String(s) => s.clone(),
                            _ => String::new(),
                        };
                        PlaceInfo { name, count: g["count"].as_i64().unwrap_or(0), cover: g["cover_id"].as_i64(), keys }
                    })
                    .collect()
            })
            .unwrap_or_default()
}

impl Photos {
    pub fn new(id: Id, home: PathBuf, db: Db, db_path: PathBuf) -> Photos {
        let mut search = TextField::new("");
        search.max_len = 200;
        let level = std::fs::read_to_string(settings_path())
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v["level"].as_str().and_then(Level::parse))
            .unwrap_or(Level::Day);
        let face = face::Face::wanted();
        Photos {
            id,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            home,
            db,
            db_path,
            view: View::section(Kind::All),
            level,
            rows: Vec::new(),
            groups: Vec::new(),
            grid: Grid::default(),
            grid_key: (u64::MAX, 0),
            gen: 0,
            loaded: false,
            sources: HashMap::new(),
            albums: Vec::new(),
            places: Vec::new(),
            selecting: false,
            sel: HashSet::new(),
            anchor: None,
            search,
            search_due: None,
            tags: Pinned::new(APP, true),
            scan: ScanStatus::default(),
            naming: false,
            last_reload: Instant::now(),
            reload_due: None,
            lay: Lay::default(),
            scroll: Scroll::default(),
            side: SideColumn::default(),
            top: Top::default(),
            barred: false,
            head: Head::default(),
            page_title: PageTitle::default(),
            head_id: None,
            head_place: None,
            backs: Backdrops::new().ok(),
            chips: ChipStrip::default(),
            chip_press: None,
            empty_h: 0.0,
            thumbs: None,
            wanted: 0,
            indexer: None,
            hits: Vec::new(),
            prev_hits: Vec::new(),
            modal_from: 0,
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
            press: Press::None,
            menu: None,
            dialog: None,
            chooser: None,
            toast: Toast::default(),
            toast_new: false,
            empty: Empty::default(),
            viewer: None,
            editor: None,
            pending: None,
            on_board: face.is_some(),
            wanted_base: 0,
            face,
            list_ms: 0.0,
        }
    }

    pub fn save_settings(&self) {
        let v = json!({ "level": self.level.id() });
        let _ = lite_core::paths::write_atomic(&settings_path(), v.to_string().as_bytes());
    }

    pub fn info(&mut self, msg: String) {
        self.toast.show(msg, false);
        self.toast_new = true;
    }

    pub fn error(&mut self, msg: String) {
        self.toast.show(msg, true);
        self.toast_new = true;
    }

    /// A failure: the translated message (the core's own is English), logged.
    pub fn fail(&mut self, key: &'static str, e: impl std::fmt::Display) {
        eprintln!("{APP}: {}: {e}", t(key));
        self.error(t(key).to_string());
    }

    // ---------- the listing ----------

    /// The grouping of the view on screen: none for Recent and the Trash.
    pub fn view_level(&self) -> Option<Level> {
        match self.view.kind {
            Kind::Recent | Kind::Trash => None,
            _ => Some(self.level),
        }
    }

    pub fn title(&self) -> String {
        match self.view.kind {
            Kind::Album(id) => self.albums.iter().find(|a| a.id == id).map(|a| a.name.clone()).unwrap_or_else(|| t("plugin.photos.section.albums").to_string()),
            Kind::Results => {
                if self.view.title.is_empty() {
                    t("plugin.photos.results").to_string()
                } else {
                    self.view.title.clone()
                }
            }
            Kind::Search => i18n::tf("plugin.photos.search.title", &[("query", &self.view.title)]),
            k => SECTIONS.iter().find(|s| s.0 == k).map(|s| t(s.2).to_string()).unwrap_or_default(),
        }
    }

    /// Reads the view's listing again (`keep`: the scroll and the selection stay).
    pub fn load(&mut self, keep: bool) {
        let t0 = Instant::now();
        self.gen += 1;
        self.sources.clear();
        if !keep {
            self.scroll.reset();
            self.sel.clear();
            self.anchor = None;
        }
        match self.view.kind {
            Kind::Albums => {
                self.rows.clear();
                self.load_albums();
            }
            Kind::Places => {
                self.rows.clear();
                self.load_places();
            }
            _ => {
                if matches!(self.view.kind, Kind::Album(_)) && self.albums.is_empty() {
                    self.load_albums();
                }
                let mut f = self.view.params();
                if f.place.is_some() && f.bbox.is_none() && library::online_places(&self.db, USER) {
                    // A place by name: the core looks up its box (known names first).
                    lite_photos_core::places::prepare(&self.db, USER, &mut f, &mut |u| indexer::fetch_json(u));
                }
                match store::rows(&self.db, USER, &f) {
                    Ok(rows) => self.rows = rows,
                    Err(e) => {
                        self.rows.clear();
                        self.fail("plugin.photos.toast.loadFailed", e);
                    }
                }
                let ids: HashSet<i64> = self.rows.iter().map(|r| r.id).collect();
                self.sel.retain(|id| ids.contains(id));
            }
        }
        self.groups = model::group(&self.rows, self.view_level());
        self.grid_key = (u64::MAX, 0);
        self.loaded = true;
        self.last_reload = Instant::now();
        self.face_loaded();
        self.list_ms = t0.elapsed().as_secs_f32() * 1000.0;
        if std::env::var_os("LITE_UI_TRACE").is_some() {
            eprintln!("{APP}: listed {} items in {:.1} ms", self.rows.len(), self.list_ms);
        }
    }

    pub fn load_albums(&mut self) {
        self.albums = albums_of(&self.db);
    }

    pub fn load_places(&mut self) {
        self.places = places_of(&self.db);
    }

    /// Lays the grid out again for the page's width when the listing or the width changed.
    pub fn layout_grid(&mut self) {
        let width = view::column(self).1;
        let key = (self.gen, width as u32);
        if key != self.grid_key {
            self.grid_key = key;
            let lvl = self.view_level();
            let phone = self.lay.compact;
            let gap = if lvl == Some(Level::Year) { 4.0 } else { 8.0 };
            let cols = model::columns_for(width + gap, lvl.unwrap_or(Level::Day).target(phone) + gap, if phone { 3 } else { 2 });
            self.grid = model::layout_rows(&self.groups, width, cols, gap);
        }
        self.scroll.layout(view::content_h(self), self.lay.body.3);
    }

    /// Repaints the scan's progress; the whole window when that takes or gives back room.
    pub fn mark_scan(&mut self, cx: &mut Cx<Self>) {
        let was = (self.lay.status, self.side.area());
        view::layout(self);
        self.layout_grid();
        if (self.lay.status, self.side.area()) == was {
            cx.mark_area(self.id, view::status_area(self));
        } else {
            cx.mark(self.id);
        }
    }

    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.head_place();
        view::layout(self);
        self.layout_grid();
        self.barred = view::barred(self);
        if self.face.is_none() {
            cx.set_tint(self.id, view::tint(self));
        }
        cx.mark(self.id);
    }

    /// Reads where the photo of the head was taken, when it is another one.
    fn head_place(&mut self) {
        let id = view::head_photo(self);
        if id != self.head_id {
            // Another page: its picture, not the last one while that is on its way.
            if let Some(b) = &mut self.backs {
                b.forget(0);
            }
        }
        let known = self.head_place.as_ref().map(|p| p.0);
        if id.is_some() && id != known {
            let place = id.and_then(|id| store::item(&self.db, USER, id).ok().flatten()).map(|i| i.place_label()).unwrap_or_default();
            self.head_place = id.map(|id| (id, place));
        }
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

    /// Source of the pictures of `ids`, read from the store in one query for
    /// those not known yet.
    pub fn ensure_sources(&mut self, ids: &[i64]) {
        let missing: Vec<i64> = ids.iter().copied().filter(|id| !self.sources.contains_key(id)).collect();
        if missing.is_empty() {
            return;
        }
        if let Ok(list) = store::sources(&self.db, USER, &self.home, &missing) {
            self.sources.extend(list);
        }
    }

    pub fn set_view(&mut self, cx: &mut Cx<Self>, mut next: View, remember: bool) {
        self.close_viewer(cx);
        self.selecting = false;
        if remember && next.is_content() && next.prev.is_none() {
            let prev = if self.view.kind == Kind::Search { self.view.prev.as_deref().cloned().unwrap_or(View::section(Kind::All)) } else { self.view.clone() };
            next.prev = Some(Box::new(prev));
        }
        if next.kind != Kind::Search && !self.search.is_empty() {
            self.search.set("");
        }
        self.view = next;
        self.face_seen();
        self.fx.reset();
        self.menu = None;
        self.load(false);
        self.relayout(cx);
    }

    pub fn go_back(&mut self, cx: &mut Cx<Self>) {
        let prev = self.view.prev.take().map(|b| *b).unwrap_or(View::section(Kind::All));
        if self.view.kind == Kind::Search {
            self.search.set("");
        }
        self.set_view(cx, prev, false);
    }

    pub fn set_level(&mut self, cx: &mut Cx<Self>, next: Level) {
        if next == self.level {
            return;
        }
        // Keep the first visible item at the top.
        let off = self.scroll.offset();
        let under = self.lay.grid_y - view::over(self);
        let first = self.grid.rows.get(model::first_row_at(&self.grid.rows, off - under)).map(|r| r.start);
        self.level = next;
        self.save_settings();
        self.groups = model::group(&self.rows, self.view_level());
        self.grid_key = (u64::MAX, 0);
        self.relayout(cx);
        if off <= under {
            // The head still shows: the page stays where it is.
            self.scroll.jump(off);
        } else if let Some(r) = first.and_then(|i| model::row_of_item(&self.grid.rows, i)) {
            // The group's date stays in view when the item opens its group.
            let k = model::first_row_at(&self.grid.rows, r.top);
            let top = match k.checked_sub(1).and_then(|p| self.grid.rows.get(p)) {
                Some(h) if h.header && r.start == self.groups.get(r.group).map_or(usize::MAX, |g| g.start) => h.top,
                _ => r.top,
            };
            self.scroll.jump(top + under);
        }
        self.mark_page(cx);
        cx.mark(self.id);
    }

    // ---------- tags ----------

    /// The album, place or saved search shown.
    pub fn active_tags(&self) -> Vec<Tag> {
        let t = match self.view.kind {
            Kind::Album(id) => Some(Tag::new(format!("album:{id}"), self.title(), "ui/layers")),
            Kind::Results => self.view.filter.place_key.is_some().then(|| place_tag(&self.view.title)),
            Kind::Search => Some(Tag::saved(&self.view.title)).filter(|t| self.tags.pins.has(&t.id)),
            _ => None,
        };
        t.into_iter().collect()
    }

    /// What the tags control says: opens its menu, applies or clears a tag.
    pub fn tags_did(&mut self, cx: &mut Cx<Self>, took: Took) -> bool {
        if let Some(r) = took.mark {
            cx.mark_area(self.id, r);
        }
        match took.event {
            Some(TagEvent::Open) => {
                self.load_albums();
                self.load_places();
                let groups = tag_groups(&self.albums, &self.places);
                let at = self.top.rect_of(Hit::Tags).or_else(|| self.top.bar.hits().find(|(_, k)| k.is_none()).map(|(r, _)| r)).unwrap_or((self.w - 60.0, 10.0, 34.0, 34.0));
                self.tags.open(&self.text, (self.w, self.h), Some(at), groups, self.search.text());
                cx.mark(self.id);
            }
            Some(TagEvent::Apply(t)) => self.use_tag(cx, &t),
            Some(TagEvent::Clear(_)) => self.go_back(cx),
            Some(TagEvent::Changed) => self.relayout(cx),
            Some(TagEvent::Extra(..)) | None => {}
        }
        took.used
    }

    fn use_tag(&mut self, cx: &mut Cx<Self>, tag: &Tag) {
        // One tag instead of another: Back leads to where the user was before.
        if matches!(self.view.kind, Kind::Album(_) | Kind::Results) && self.view.prev.is_some() {
            self.view = *self.view.prev.take().expect("just seen");
        }
        if let Some(q) = tag.text() {
            self.search.set(q);
            self.run_search(cx);
        } else if let Some(id) = tag.id.strip_prefix("album:").and_then(|s| s.parse::<i64>().ok()) {
            self.set_view(cx, View { kind: Kind::Album(id), title: tag.label.clone(), filter: Default::default(), prev: None }, true);
        } else {
            self.load_places();
            if let Some(p) = self.places.iter().find(|p| place_tag(&p.name).id == tag.id) {
                let filter = Filter { place_key: Some(p.keys.clone()), ..Default::default() };
                self.set_view(cx, View { kind: Kind::Results, title: p.name.clone(), filter, prev: None }, true);
            }
        }
    }

    pub fn run_search(&mut self, cx: &mut Cx<Self>) {
        let q = self.search.text().trim().to_string();
        if q.is_empty() {
            if self.view.kind == Kind::Search {
                self.go_back(cx);
            }
            return;
        }
        if self.view.kind == Kind::Search {
            self.view.title = q;
            self.face_seen();
            self.load(false);
            self.relayout(cx);
        } else {
            let next = View { kind: Kind::Search, title: q, filter: Filter::default(), prev: None };
            self.set_view(cx, next, true);
        }
    }

    // ---------- selection ----------

    pub fn set_selecting(&mut self, cx: &mut Cx<Self>, on: bool) {
        self.selecting = on;
        if !on {
            self.sel.clear();
        }
        self.anchor = None;
        self.relayout(cx);
    }

    pub fn toggle_select(&mut self, cx: &mut Cx<Self>, idx: usize, shift: bool) {
        let Some(r) = self.rows.get(idx) else { return };
        let id = r.id;
        match (shift, self.anchor) {
            (true, Some(a)) => {
                for i in model::range(a, idx) {
                    if let Some(r) = self.rows.get(i) {
                        self.sel.insert(r.id);
                    }
                }
            }
            _ => {
                if !self.sel.remove(&id) {
                    self.sel.insert(id);
                }
            }
        }
        self.anchor = Some(idx);
        self.relayout(cx);
    }

    /// The photos an action is about: the selection, in listing order.
    pub fn selected(&self) -> Vec<i64> {
        self.rows.iter().filter(|r| self.sel.contains(&r.id)).map(|r| r.id).collect()
    }

    // ---------- changes ----------

    /// After a change to photos: the listing again, the widgets told.
    pub fn changed(&mut self, cx: &mut Cx<Self>, ids: &[i64]) {
        if let Some(th) = &mut self.thumbs {
            for id in ids {
                th.forget(*id);
            }
        }
        self.load(true);
        self.load_albums();
        if self.viewer.is_some() {
            self.viewer_after_change(cx);
        }
        self.relayout(cx);
        notify_widgets();
    }

    pub fn set_favorite(&mut self, cx: &mut Cx<Self>, ids: Vec<i64>, on: bool) {
        if ids.is_empty() {
            return;
        }
        if let Err(e) = store::set_favorite(&self.db, USER, &ids, on) {
            return self.fail("plugin.photos.toast.saveFailed", e);
        }
        self.changed(cx, &[]);
    }

    pub fn trash(&mut self, cx: &mut Cx<Self>, ids: Vec<i64>) {
        if ids.is_empty() {
            return;
        }
        match ops::trash(&self.db, USER, &self.home, &ids) {
            Ok(n) => {
                self.info(i18n::tp("plugin.photos.toast.trashed", n as i64, &[("count", &n.to_string())]));
                self.sel.clear();
                self.changed(cx, &ids);
            }
            Err(e) => self.fail("plugin.photos.toast.saveFailed", e),
        }
    }

    pub fn restore(&mut self, cx: &mut Cx<Self>, ids: Vec<i64>) {
        match ops::restore(&self.db, USER, &self.home, &ids) {
            Ok(failed) => {
                let n = ids.len().saturating_sub(failed.len());
                self.info(i18n::tp("plugin.photos.toast.restored", n as i64, &[("count", &n.to_string())]));
                self.sel.clear();
                self.changed(cx, &ids);
            }
            Err(e) => self.fail("plugin.photos.toast.saveFailed", e),
        }
    }

    pub fn delete_forever(&mut self, cx: &mut Cx<Self>, ids: Vec<i64>) {
        if let Err(e) = ops::delete_forever(&self.db, USER, &self.home, &ids) {
            return self.fail("plugin.photos.toast.saveFailed", e);
        }
        self.sel.clear();
        self.changed(cx, &ids);
    }

    pub fn empty_trash(&mut self, cx: &mut Cx<Self>) {
        if let Err(e) = ops::empty_trash(&self.db, USER, &self.home) {
            return self.fail("plugin.photos.toast.saveFailed", e);
        }
        self.changed(cx, &[]);
    }

    pub fn rotate(&mut self, cx: &mut Cx<Self>, id: i64, turns: i64) {
        match ops::rotate(&self.db, USER, &self.home, id, turns) {
            Ok(_) => self.changed(cx, &[id]),
            Err(e) => self.fail("plugin.photos.toast.saveFailed", e),
        }
    }

    pub fn add_to_album(&mut self, cx: &mut Cx<Self>, album: i64, ids: &[i64]) {
        match store::album_add(&self.db, USER, album, ids) {
            Ok(_) => {
                let name = self.albums.iter().find(|a| a.id == album).map(|a| a.name.clone()).unwrap_or_default();
                let n = ids.len();
                self.info(i18n::tp("plugin.photos.toast.addedTo", n as i64, &[("count", &n.to_string()), ("name", &name)]));
                self.selecting = false;
                self.sel.clear();
                self.changed(cx, &[]);
            }
            Err(e) => self.fail("plugin.photos.toast.saveFailed", e),
        }
    }

    pub fn remove_from_album(&mut self, cx: &mut Cx<Self>, ids: Vec<i64>) {
        let Kind::Album(album) = self.view.kind else { return };
        if let Err(e) = store::album_remove(&self.db, USER, album, &ids) {
            return self.fail("plugin.photos.toast.saveFailed", e);
        }
        self.sel.clear();
        self.changed(cx, &[]);
    }

    pub fn set_cover(&mut self, cx: &mut Cx<Self>, id: i64) {
        let Kind::Album(album) = self.view.kind else { return };
        match store::set_cover(&self.db, USER, album, Some(id)) {
            Ok(()) => {
                self.info(t("plugin.photos.toast.coverSet").to_string());
                self.load_albums();
                notify_widgets();
                cx.mark(self.id);
            }
            Err(e) => self.fail("plugin.photos.toast.saveFailed", e),
        }
    }

    pub fn scan_now(&mut self, cx: &mut Cx<Self>, full: bool) {
        if let Some(ix) = &mut self.indexer {
            ix.send(indexer::Cmd::Scan(full));
            self.info(t("plugin.photos.toast.scanning").to_string());
        }
        cx.mark(self.id);
    }

    // ---------- the file chooser ----------

    pub fn choose(&mut self, cx: &mut Cx<Self>, opts: Options, what: ChooseFor) {
        let mut fc = FileChooser::open(opts.dates(file_date));
        fc.layout(&self.text, self.w, self.h);
        self.menu = None;
        self.fx.reset();
        self.chooser = Some((fc, what));
        cx.mark(self.id);
    }

    pub fn ask_import(&mut self, cx: &mut Cx<Self>) {
        let mut exts: Vec<&str> = lite_photos_core::media::PHOTO_EXTS.to_vec();
        exts.extend_from_slice(lite_photos_core::media::VIDEO_EXTS);
        let opts = Options::open(true).title(t("plugin.photos.action.import")).filter(FileFilter::new(t("plugin.photos.section.library"), &exts));
        self.choose(cx, opts, ChooseFor::Import);
    }

    pub fn ask_add_folder(&mut self, cx: &mut Cx<Self>) {
        let opts = Options::folder().title(t("plugin.photos.settings.addFolder")).start(self.home.clone());
        self.choose(cx, opts, ChooseFor::AddFolder);
    }

    pub fn ask_copy_to(&mut self, cx: &mut Cx<Self>, ids: Vec<i64>) {
        if ids.is_empty() {
            return;
        }
        let opts = Options::folder().title(t("plugin.photos.prompt.copyTo")).start(self.home.join("Desktop"));
        self.choose(cx, opts, ChooseFor::CopyTo(ids));
    }

    pub fn ask_download(&mut self, cx: &mut Cx<Self>, ids: Vec<i64>) {
        let name = match ids.as_slice() {
            [] => return,
            [one] => store::item(&self.db, USER, *one).ok().flatten().map(|i| i.name).unwrap_or_else(|| "photo.jpg".into()),
            _ => format!("{}.zip", t("plugin.photos.exportName")),
        };
        let opts = Options::save(&name).title(t("plugin.photos.action.download")).start(self.home.join("Downloads"));
        self.choose(cx, opts, ChooseFor::Download(ids));
    }

    pub fn chooser_event(&mut self, cx: &mut Cx<Self>, ev: ChooserEvent) {
        match ev {
            ChooserEvent::None => {}
            ChooserEvent::Repaint(Some(r)) => cx.mark_area(self.id, r),
            ChooserEvent::Repaint(None) => cx.mark(self.id),
            ChooserEvent::Cancel => {
                self.chooser = None;
                self.fx.reset();
                cx.mark(self.id);
            }
            ChooserEvent::Chosen(paths) => {
                let Some((_, what)) = self.chooser.take() else { return };
                self.fx.reset();
                self.chosen(cx, what, paths);
                cx.mark(self.id);
            }
        }
    }

    fn chosen(&mut self, cx: &mut Cx<Self>, what: ChooseFor, chosen: Vec<PathBuf>) {
        match what {
            ChooseFor::Import => self.import(cx, &chosen),
            ChooseFor::AddFolder => {
                let Some(dir) = chosen.first() else { return };
                match library::add_folder(&self.db, USER, &self.home, &dir.to_string_lossy()) {
                    Ok(_) => {
                        self.info(t("plugin.photos.toast.folderAdded").to_string());
                        if let Some(ix) = &mut self.indexer {
                            ix.send(indexer::Cmd::Roots);
                        }
                        if matches!(self.dialog, Some(Dialog::Settings(_))) {
                            self.open_settings(cx);
                        }
                    }
                    Err(e) => self.fail("plugin.photos.toast.saveFailed", e),
                }
            }
            ChooseFor::CopyTo(ids) => {
                let Some(dir) = chosen.first() else { return };
                let items = self.items(&ids);
                match ops::export_to_folder(&self.home, &items, &dir.to_string_lossy()) {
                    Ok((folder, n)) => self.info(i18n::tp("plugin.photos.toast.copied", n as i64, &[("count", &n.to_string()), ("folder", &folder)])),
                    Err(e) => self.fail("plugin.photos.toast.exportFailed", e),
                }
            }
            ChooseFor::Download(ids) => {
                let Some(to) = chosen.first() else { return };
                let items = self.items(&ids);
                let res = if let [one] = items.as_slice() {
                    std::fs::copy(one.file_path(), to).map(|_| ()).map_err(|e| e.to_string())
                } else {
                    ops::export_zip(&items).map_err(|e| e.to_string()).and_then(|bytes| std::fs::write(to, bytes).map_err(|e| e.to_string()))
                };
                match res {
                    Ok(()) => self.info(lite_ui::filechooser::tilde(to, &self.home)),
                    Err(e) => self.fail("plugin.photos.toast.exportFailed", e),
                }
            }
            ChooseFor::SaveCopy => {
                if let Some(to) = chosen.first() {
                    self.save_copy(cx, to.clone());
                }
            }
        }
    }

    pub fn items(&self, ids: &[i64]) -> Vec<store::Item> {
        ids.iter().filter_map(|id| store::item(&self.db, USER, *id).ok().flatten()).collect()
    }

    /// Copies photos and videos into an `Imported` folder of Pictures, where
    /// the indexer finds them.
    pub fn import(&mut self, cx: &mut Cx<Self>, files: &[PathBuf]) {
        let pictures = paths::default_folders(&self.home).into_iter().next().unwrap_or_else(|| self.home.join("Pictures"));
        let dest = pictures.join(t("plugin.photos.importFolder"));
        if let Err(e) = std::fs::create_dir_all(&dest) {
            return self.fail("plugin.photos.toast.saveFailed", e);
        }
        let mut n = 0;
        for f in files {
            let Some(name) = f.file_name() else { continue };
            if lite_photos_core::media::kind_of(f).is_none() {
                continue;
            }
            let to = ops::unique_path(&dest, &name.to_string_lossy());
            if std::fs::copy(f, &to).is_ok() {
                n += 1;
            }
        }
        self.info(i18n::tp("plugin.photos.toast.imported", n as i64, &[("count", &n.to_string())]));
        // The folder may be new to the watch: the indexer looks again.
        if let Some(ix) = &mut self.indexer {
            ix.send(indexer::Cmd::Roots);
        }
        cx.mark(self.id);
    }

    // ---------- dialogs ----------

    pub fn ask_confirm(&mut self, cx: &mut Cx<Self>, what: ConfirmFor) {
        let (msg, ok) = match &what {
            ConfirmFor::DeleteForever(ids) => (i18n::tp("plugin.photos.confirm.deleteForever", ids.len() as i64, &[("count", &ids.len().to_string())]), t("plugin.photos.action.deleteForever")),
            ConfirmFor::EmptyTrash => (t("plugin.photos.confirm.emptyTrash").to_string(), t("plugin.photos.trash.empty")),
            ConfirmFor::DeleteAlbum(id) => {
                let name = self.albums.iter().find(|a| a.id == *id).map(|a| a.name.clone()).unwrap_or_default();
                (i18n::tf("plugin.photos.confirm.deleteAlbum", &[("name", &name)]), t("plugin.photos.album.delete"))
            }
        };
        let mut c = Confirm::new(msg, ok, t("plugin.photos.cancel"), true);
        c.layout(&self.text, self.w, self.h);
        self.menu = None;
        self.dialog = Some(Dialog::Confirm(c, what));
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn ask_prompt(&mut self, cx: &mut Cx<Self>, what: PromptFor) {
        let (msg, value) = match &what {
            PromptFor::NewAlbum(_) => (t("plugin.photos.prompt.albumName"), String::new()),
            PromptFor::RenameAlbum(id) => (t("plugin.photos.prompt.renameAlbum"), self.albums.iter().find(|a| a.id == *id).map(|a| a.name.clone()).unwrap_or_default()),
        };
        let mut p = Prompt::new(msg.to_string(), &value, t("plugin.photos.ok"), t("plugin.photos.cancel"));
        p.layout(&self.text, self.w, self.h);
        self.menu = None;
        self.dialog = Some(Dialog::Prompt(p, what));
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn confirmed(&mut self, cx: &mut Cx<Self>, what: ConfirmFor) {
        match what {
            ConfirmFor::DeleteForever(ids) => self.delete_forever(cx, ids),
            ConfirmFor::EmptyTrash => self.empty_trash(cx),
            ConfirmFor::DeleteAlbum(id) => {
                if let Err(e) = store::delete_album(&self.db, USER, id) {
                    return self.fail("plugin.photos.toast.saveFailed", e);
                }
                self.load_albums();
                if self.view.kind == Kind::Album(id) {
                    self.go_back(cx);
                } else {
                    self.load(true);
                    self.relayout(cx);
                }
                notify_widgets();
            }
        }
    }

    pub fn prompted(&mut self, cx: &mut Cx<Self>, what: PromptFor, value: String) {
        let name = value.trim().to_string();
        if name.is_empty() {
            return;
        }
        match what {
            PromptFor::NewAlbum(ids) => match store::create_album(&self.db, USER, &name) {
                Ok(id) => {
                    self.load_albums();
                    if ids.is_empty() {
                        self.load(true);
                        self.relayout(cx);
                    } else {
                        self.add_to_album(cx, id, &ids);
                    }
                }
                Err(e) => self.fail("plugin.photos.toast.saveFailed", e),
            },
            PromptFor::RenameAlbum(id) => match store::rename_album(&self.db, USER, id, &name) {
                Ok(()) => {
                    self.load_albums();
                    self.relayout(cx);
                }
                Err(e) => self.fail("plugin.photos.toast.saveFailed", e),
            },
        }
        notify_widgets();
    }

    pub fn open_settings(&mut self, cx: &mut Cx<Self>) {
        let v = library::folders_json(&self.db, USER, &self.home);
        let mut folders = Vec::new();
        for key in ["defaults", "folders", "drives"] {
            for f in v[key].as_array().into_iter().flatten() {
                folders.push(FolderRow { path: f["path"].as_str().unwrap_or("").to_string(), display: f["display"].as_str().unwrap_or("").to_string(), kind: f["kind"].as_str().unwrap_or("").to_string() });
            }
        }
        let mut s = Settings {
            modal: Modal::place((self.w, self.h), true, 0.0),
            folders,
            drives: library::include_drives(&self.db, USER),
            places: library::online_places(&self.db, USER),
            drives_row: ToggleRow::new(t("plugin.photos.settings.drives"), ""),
            places_row: ToggleRow::new(t("plugin.photos.settings.places"), t("plugin.photos.settings.placesHint")),
        };
        view::place_settings(&self.text, (self.w, self.h), &mut s);
        self.menu = None;
        self.dialog = Some(Dialog::Settings(Box::new(s)));
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn open_pick(&mut self, cx: &mut Cx<Self>, ids: Vec<i64>) {
        if ids.is_empty() {
            return;
        }
        self.load_albums();
        let content = (self.albums.len() as f32 + 1.0) * view::PICK_ROW;
        let p = Pick { modal: Modal::place((self.w, self.h), false, content), ids };
        self.menu = None;
        self.dialog = Some(Dialog::Pick(Box::new(p)));
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn layout_dialogs(&mut self) {
        let (w, h) = (self.w, self.h);
        let n = self.albums.len();
        match &mut self.dialog {
            Some(Dialog::Confirm(c, _)) => c.layout(&self.text, w, h),
            Some(Dialog::Prompt(p, _)) => p.layout(&self.text, w, h),
            Some(Dialog::Settings(s)) => view::place_settings(&self.text, (w, h), s),
            Some(Dialog::Pick(p)) => p.modal = Modal::place((w, h), false, (n as f32 + 1.0) * view::PICK_ROW),
            None => {}
        }
        if let Some((fc, _)) = &mut self.chooser {
            fc.layout(&self.text, w, h);
        }
    }

    // ---------- the editor ----------

    pub fn open_editor(&mut self, cx: &mut Cx<Self>, id: i64) {
        let Some(item) = store::item(&self.db, USER, id).ok().flatten() else { return };
        let Some(src) = store::source(&self.db, USER, &self.home, id) else { return };
        if item.is_video() || !lite_photos_core::media::is_decodable(&item.ext) {
            return;
        }
        let recipe = lite_photos_core::edit::load(&self.db, USER, id).unwrap_or_default();
        let mut e = editor::Editor::new(item, src, recipe);
        e.layout(&self.text, self.w, self.h);
        if let Some(th) = &mut self.thumbs {
            e.gen += 1;
            let (bw, bh) = e.base_box();
            th.want_base(e.gen, e.src.clone(), bw, bh);
        }
        if let Some(v) = &mut self.viewer {
            v.stop_slideshow();
        }
        self.editor = Some(e);
        self.menu = None;
        self.fx.reset();
        cx.mark(self.id);
    }

    /// Leaves the editor, keeping its recipe.
    pub fn close_editor(&mut self, cx: &mut Cx<Self>) {
        let Some(e) = self.editor.take() else { return };
        if let Err(err) = lite_photos_core::edit::save(&self.db, USER, e.item.id, &e.recipe) {
            self.fail("plugin.photos.toast.saveFailed", err);
        }
        drop(e);
        self.fx.reset();
        trim_heap();
        cx.mark(self.id);
    }

    pub fn ask_save_copy(&mut self, cx: &mut Cx<Self>) {
        let Some(e) = &self.editor else { return };
        let png = e.item.ext.eq_ignore_ascii_case("png");
        let name = lite_photos_core::edit::copy_name(&e.item.name, png);
        let dir = Path::new(&e.item.path).parent().map(Path::to_path_buf).unwrap_or_else(|| self.home.join("Pictures"));
        let opts = Options::save(&name).title(t("plugin.image.menu.saveCopy")).start(dir);
        self.choose(cx, opts, ChooseFor::SaveCopy);
    }

    /// Renders the recipe on the original at full size in a thread, then writes it.
    pub fn save_copy(&mut self, cx: &mut Cx<Self>, to: PathBuf) {
        let Some(e) = &mut self.editor else { return };
        let _ = lite_photos_core::edit::save(&self.db, USER, e.item.id, &e.recipe);
        let (src, recipe) = (e.src.clone(), e.recipe.clone());
        let png = to.extension().is_some_and(|x| x.eq_ignore_ascii_case("png"));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let res = (|| {
                let img = lite_photos_core::thumbs::decode_for_box(&src, u32::MAX / 4, u32::MAX / 4).ok_or_else(|| "decode".to_string())?;
                let out = lite_photos_core::edit::render(img.to_rgba8(), &recipe, 1.0);
                let bytes = lite_photos_core::edit::encode(&out, png, 90).map_err(|e| e.to_string())?;
                std::fs::write(&to, bytes).map_err(|e| e.to_string())?;
                Ok(to)
            })();
            let _ = tx.send(res);
        });
        e.saving = Some(rx);
        cx.mark(self.id);
    }

    pub fn editor_tick(&mut self, cx: &mut Cx<Self>) {
        let Some(e) = &mut self.editor else { return };
        let Some(rx) = &e.saving else { return };
        let Ok(res) = rx.try_recv() else { return };
        e.saving = None;
        match res {
            Ok(path) => {
                let shown = lite_ui::filechooser::tilde(&path, &self.home);
                self.info(i18n::tf("plugin.photos.toast.savedCopy", &[("path", &shown)]));
                if let Some(ix) = &mut self.indexer {
                    ix.send(indexer::Cmd::Scan(false));
                }
            }
            Err(err) => self.fail("plugin.image.toast.saveFailed", err),
        }
        cx.mark(self.id);
    }

    // ---------- menus ----------

    pub fn close_menu(&mut self) -> Option<R> {
        self.menu.take().map(|(m, _)| inflate(m.rect, 12.0))
    }

    /// `view {json}` from the MCP server (`photos_show`): a filtered view.
    pub fn show_json(&mut self, cx: &mut Cx<Self>, v: &Value) {
        let f = mcp::filter_of(v);
        let has_filter = f.ids.is_some() || f.q.is_some() || f.from.is_some() || f.to.is_some() || f.place.is_some() || f.album.is_some() || f.camera.is_some() || f.kind.is_some() || f.favorites.is_some() || f.day.is_some();
        let next = if has_filter {
            View { kind: Kind::Results, title: v["title"].as_str().unwrap_or("").to_string(), filter: f, prev: None }
        } else {
            match f.view.as_deref() {
                Some("favorites") => View::section(Kind::Favorites),
                Some("videos") => View::section(Kind::Videos),
                Some("recent") => View::section(Kind::Recent),
                Some("trash") => View::section(Kind::Trash),
                _ => View::section(Kind::All),
            }
        };
        let remember = next.is_content();
        self.set_view(cx, next, remember);
        if v["slideshow"].as_bool() == Some(true) {
            self.open_viewer(cx, 0, true);
        } else if v["viewer"].as_bool() == Some(true) || self.rows.len() == 1 {
            self.open_viewer(cx, 0, false);
        }
    }

    pub fn open_id(&mut self, cx: &mut Cx<Self>, id: i64) {
        if self.editor.is_some() {
            self.close_editor(cx);
        }
        if let Some(i) = self.rows.iter().position(|r| r.id == id) {
            return self.open_viewer(cx, i, false);
        }
        self.set_view(cx, View::section(Kind::All), false);
        if let Some(i) = self.rows.iter().position(|r| r.id == id) {
            self.open_viewer(cx, i, false);
        }
    }

    // ---------- worker output ----------

    pub fn thumbs_ready(&mut self, cx: &mut Cx<Self>) {
        let Some(th) = &mut self.thumbs else { return };
        let made = th.take();
        let (mut grid, mut drawn) = (false, false);
        let (mut whole, mut based) = (false, false);
        for m in made {
            match m {
                thumbs::Made::Thumb(_) => grid = true,
                thumbs::Made::Full(key) => {
                    if self.viewer.as_ref().is_some_and(|v| v.id == key.0) {
                        whole = true;
                    }
                }
                thumbs::Made::Base(gen, img) => {
                    if let Some(e) = &mut self.editor {
                        if e.gen == gen {
                            e.set_base(img);
                            e.request_render(th);
                            whole = true;
                            based = true;
                        }
                    }
                }
                thumbs::Made::Render(gen, pm) => {
                    if let Some(e) = &mut self.editor {
                        if gen >= e.shown_gen {
                            e.shown_gen = gen;
                            if let Some(pm) = pm {
                                e.set_preview(pm);
                            }
                            cx.mark_area(self.id, e.lay.stage);
                            drawn = true;
                        }
                    }
                }
            }
        }
        if self.face.is_some() && (based || drawn) {
            self.face_rendered(cx);
        }
        if whole || (grid && (self.viewer.is_some() || self.editor.is_some())) {
            cx.mark(self.id);
        } else if grid {
            cx.mark(self.id);
        }
    }

    pub fn indexer_ready(&mut self, cx: &mut Cx<Self>) {
        let Some(ix) = &mut self.indexer else { return };
        for ev in ix.take() {
            match ev {
                indexer::Event::Progress(s) => {
                    let grew = s.added > self.scan.added;
                    self.scan = s;
                    // A first scan fills the grid as it goes.
                    if grew && self.reload_due.is_none() {
                        self.reload_due = Some(self.last_reload + RELOAD_EVERY);
                    }
                    self.mark_scan(cx);
                }
                indexer::Event::Done { changed, error } => {
                    self.scan = library::scan_status(USER);
                    if let Some(e) = error {
                        self.fail("plugin.photos.toast.scanFailed", e);
                    }
                    if changed {
                        self.reload_due = Some(Instant::now());
                        notify_widgets();
                    }
                    cx.mark(self.id);
                }
                indexer::Event::Naming(on) => {
                    self.naming = on;
                    self.mark_scan(cx);
                }
            }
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

/// A file's change time in the file chooser, in local time.
fn file_date(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// Gives the pages the decodes freed back to the system after the viewer or
/// the editor closes (glibc keeps them otherwise; musl returns them itself).
/// Pictures (pixmaps, decodes) always get their own mapping, given back
/// when freed: glibc would otherwise raise its threshold after the first
/// free and keep later pictures in the heap, where they fragment it.
fn picture_friendly_malloc() {
    #[cfg(target_env = "gnu")]
    // SAFETY: mallopt only sets a tunable of the allocator.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 256 * 1024);
    }
}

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
    lite_core::paths::data_dir("photos").join("photos.db")
}

/// The store, migrated (the window, the MCP server and the widgets share it).
pub fn open_db() -> Result<Db, String> {
    let path = db_path();
    let db = Db::open_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    db.migrate(MIGRATIONS).map_err(|e| format!("migrations: {e}"))?;
    Ok(db)
}

fn main() {
    // `lite-photos --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    picture_friendly_malloc();
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--widgets") {
        return widget::run();
    }
    // `lite-photos [open <id> | view <json> | <file>]`: a running window takes it.
    let cmd = match args.first() {
        Some(m) if m.starts_with("open ") || m.starts_with("view ") => m.clone(),
        Some(m) if m != "show" => format!("file {}", lite_core::open::arg_path(m).display()),
        _ => "show".into(),
    };
    if app::send(APP, &cmd) {
        return;
    }
    let db = open_db().unwrap_or_else(|e| {
        eprintln!("{APP}: {e}");
        std::process::exit(1);
    });
    let home = home_dir();
    app::run(APP, |cx: &mut Cx<Photos>| {
        let id = cx.open_window(WindowSpec { app_id: APP, title: t("plugin.photos.title").to_string(), size: (980, 620), min_size: (320, 360) });
        let mut me = Photos::new(id, home.clone(), db, db_path());
        if me.face.is_none() {
            cx.set_window_controls(id, Some(top::CY));
            cx.set_tint(id, Some(view::OWN));
        } else {
            // The board has no picture behind it.
            me.backs = None;
        }
        me.thumbs = thumbs::Thumbs::start();
        me.indexer = indexer::Indexer::start(me.db_path.clone(), home.clone());
        me.load_albums();
        me.load(false);
        if let Some(rest) = cmd.strip_prefix("open ") {
            if let Ok(pid) = rest.trim().parse::<i64>() {
                me.pending = Some(json!({ "ids": [pid], "viewer": true }));
            }
        } else if let Some(rest) = cmd.strip_prefix("view ") {
            me.pending = serde_json::from_str(rest).ok();
        } else if let Some(p) = cmd.strip_prefix("file ") {
            me.pending = Some(json!({ "file": p }));
        }
        me
    });
}

// ---------- the App ----------

/// What a row of the top bar's window menu does.
#[derive(Clone, Copy)]
enum MenuKey {
    Section(Kind),
    Act(Act),
}

impl Photos {
    /// The top bar's window menu: the rail's sections and the bars' actions,
    /// or the open photo's (viewer or editor).
    fn menu_list(&self) -> Vec<(MenuKey, lite_ui::chrome::MenuEntry)> {
        use lite_ui::chrome::{MenuEntry, Spot, Title};
        let single = self.editor.is_some() || self.viewer.is_some();
        let acts = if let Some(e) = &self.editor {
            let mut a = e.actions();
            // On the board one photo has the editor's tools and its own at the same time.
            if let Some(v) = self.viewer.as_ref().filter(|_| self.face.is_some()) {
                a.extend(v.actions().into_iter().filter(|x| x.id != Act::Edit));
            }
            a
        } else if let Some(v) = &self.viewer {
            v.actions()
        } else {
            let mut a = view::top_actions(self);
            a.extend(view::head_actions(self));
            if self.selecting {
                a.extend(view::sel_actions(self));
            }
            if self.view.kind == Kind::Albums {
                a.push(lite_ui::compact::Action::named(Act::NewAlbum, Act::NewAlbum.icon(), Act::NewAlbum.label()));
            }
            a.push(lite_ui::compact::Action::named(Act::Settings, Act::Settings.icon(), Act::Settings.label()));
            a
        };
        let mut v: Vec<(MenuKey, MenuEntry)> = Vec::new();
        if self.editor.is_none() && self.viewer.is_none() {
            v.extend(SECTIONS.iter().map(|(k, icon, key)| (MenuKey::Section(*k), MenuEntry::section(0, t(key), Some(icon), self.view.kind == *k))));
        }
        for (a, mut e) in lite_ui::chrome::from_actions(&acts) {
            e.icon = Some(a.icon().to_string());
            v.push((MenuKey::Act(a), e));
        }
        let image = || Spot::own(t("plugin.image.menu.image"));
        lite_ui::chrome::arrange(v, |k| match k {
            MenuKey::Section(_) => Spot::new(Title::Go),
            MenuKey::Act(a) => match a {
                Act::Settings => Spot::new(Title::App),
                Act::Import | Act::Scan | Act::NewAlbum | Act::Export | Act::Share => Spot::new(Title::File),
                Act::SaveCopy => Spot::new(Title::File).keys("Ctrl+S"),
                Act::Undo => Spot::new(Title::Edit).keys("Ctrl+Z"),
                Act::Redo => Spot::new(Title::Edit).keys("Ctrl+Shift+Z"),
                Act::Revert => Spot::new(Title::Edit).line(),
                Act::SelectAll => Spot::new(Title::Edit).keys("Ctrl+A"),
                Act::RenameAlbum => Spot::new(Title::Edit).line(),
                Act::ZoomIn => Spot::new(Title::View).keys("+"),
                Act::ZoomOut => Spot::new(Title::View).keys("-"),
                Act::Info => Spot::new(Title::View).keys("I"),
                Act::Slideshow | Act::StopSlideshow => Spot::new(Title::View).line(),
                Act::Trash if single => image().keys("Del").line(),
                _ if single => image(),
                Act::Trash => Spot::new(Title::Edit).keys("Del").line(),
                _ => Spot::new(Title::Edit),
            },
        })
    }
}

impl App for Photos {
    fn window_menu(&self, _id: Id) -> Vec<lite_ui::chrome::MenuEntry> {
        lite_ui::chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        match lite_ui::chrome::pick(self.menu_list(), action) {
            Some(MenuKey::Section(k)) => self.set_view(cx, View::section(k), false),
            // Popups an action opens sit under the top bar's middle.
            Some(MenuKey::Act(a)) => self.act(cx, a, self.w / 2.0, top::H),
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
        self.relayout(cx);
        self.tags.resize((self.w, self.h));
        self.layout_dialogs();
        self.layout_viewer();
        if let Some(v) = self.pending.take() {
            match v["file"].as_str() {
                Some(p) => self.open_file(cx, std::path::Path::new(p)),
                None => self.show_json(cx, &v),
            }
        }
        cx.mark(self.id);
    }

    /// `show`, `refresh` (the MCP server changed the library), `scan`, `open <id>`,
    /// `view <json>` (`photos_show`) and `debug …` for the screenshot tests.
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        let msg = msg.trim();
        if msg == "pins" {
            self.tags.reload();
            self.relayout(cx);
        } else if msg == "refresh" {
            self.load_albums();
            self.load(true);
            if self.viewer.is_some() {
                self.viewer_after_change(cx);
            }
            if let Some(ix) = &mut self.indexer {
                ix.send(indexer::Cmd::Roots);
            }
            self.relayout(cx);
        } else if msg == "scan" {
            if let Some(ix) = &mut self.indexer {
                ix.send(indexer::Cmd::Scan(false));
            }
        } else if let Some(rest) = msg.strip_prefix("open ") {
            if let Ok(id) = rest.trim().parse::<i64>() {
                self.open_id(cx, id);
            }
        } else if let Some(p) = msg.strip_prefix("file ") {
            self.open_file(cx, std::path::Path::new(p));
        } else if let Some(rest) = msg.strip_prefix("view ") {
            if let Ok(v) = serde_json::from_str::<Value>(rest) {
                self.show_json(cx, &v);
            }
        } else if let Some(d) = msg.strip_prefix("debug ") {
            self.debug(cx, d);
        }
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        if self.editor.is_some() {
            self.close_editor(cx);
        }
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
        if self.reload_due.is_some_and(|due| now >= due) {
            self.reload_due = None;
            self.load(true);
            self.load_albums();
            if self.viewer.is_some() {
                self.viewer_after_change(cx);
            }
            self.relayout(cx);
        }
        if let Press::Cell { idx, at, long: false, x, y } = self.press.clone() {
            if now.duration_since(at) >= LONG_PRESS {
                // A long press starts selecting (no shift key on a touch screen).
                self.press = Press::Cell { idx, at, long: true, x, y };
                self.selecting = true;
                self.toggle_select(cx, idx, false);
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
        if let Some(r) = self.tags.tick(&self.text, (self.w, self.h)) {
            cx.mark_area(self.id, r);
        }
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            self.mark_hit(cx, h);
        }
        self.side.mark(cx, self.id);
        self.mark_scrolled(cx);
        if self.chips.running() {
            cx.mark_area(self.id, view::chips_view(self));
        }
        self.viewer_tick(cx, now);
        self.editor_tick(cx);
        self.face_tick(cx);
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.tick();
            self.chooser_event(cx, ev);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running
            || self.face.as_ref().is_some_and(|f| f.loom.moving())
            || self.tags.animating()
            || self.scroll.running()
            || self.side.running()
            || self.chips.running()
            || matches!(self.press, Press::Cell { long: false, .. })
            || self.viewer.as_ref().is_some_and(|v| v.animating())
            || self.editor.as_ref().is_some_and(|e| e.saving.is_some())
            || self.chooser.as_ref().is_some_and(|(fc, _)| fc.animating())
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let slide = self.viewer.as_ref().and_then(|v| v.next_at);
        [self.toast.deadline().map(|t| t + Duration::from_millis(5)), self.search_due, self.reload_due, slide, self.tags.wake_in().map(|d| now + d)].into_iter().flatten().map(|t| t.saturating_duration_since(now)).chain(self.face_wake()).min()
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = Vec::new();
        if let Some(t) = &self.thumbs {
            v.push(t.fd());
        }
        if let Some(i) = &self.indexer {
            v.push(i.fd());
        }
        if let Some(b) = &self.backs {
            v.push(b.fd());
        }
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        let mut i = index;
        if self.thumbs.is_some() {
            if i == 0 {
                return self.thumbs_ready(cx);
            }
            i -= 1;
        }
        if self.indexer.is_some() {
            if i == 0 {
                return self.indexer_ready(cx);
            }
            i -= 1;
        }
        // The picture of the head is there: the window takes its tint.
        if i == 0 && self.backs.as_mut().is_some_and(Backdrops::take) {
            cx.set_tint(self.id, view::tint(self));
            cx.mark(self.id);
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.relayout(cx);
    }
}
