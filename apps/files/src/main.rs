//! lite-files: the file browser.
//!
//! Ported from LiteAura's Files plugin: the same core (lite-files-core:
//! listing rules, the `~/.Trash`, archives, bookmarks in SQLite, drives
//! through udisks2), the same translations (`i18n/`, read with
//! `lite_ui::i18n`), in the window all Lite apps share (`lite_ui::top`): the places
//! at the side (Home, Recent, the classic folders, the Trash, the bookmarks, the
//! drives with eject) with the disk's free space under them; the folder as a grid
//! (`gallery`) or as a list with sortable columns; at the top Back, the search over
//! the home, the view switch, and More with the rest. Inside a folder that is no
//! place its path stands over it: each crumb opens its folder, the last one the path
//! menu. The window is sober: it takes no colour from what it shows. A right click opens the entry menu: open, open with, preview,
//! copy, cut, paste, rename, compress, extract, add to sidebar, move to
//! Trash (restore and delete for good in the Trash), properties.
//!
//! At 640 px and under the window is a stack of two panes, like the other
//! apps: the places are the floor and the folder slides over them.
//!
//! Everything slow runs off the UI thread: copies, moves, deletions,
//! archives, the search and the drive list in one worker (`jobs`), the
//! thumbnails in another (`thumbs`, cached on disk). The folder on
//! screen is watched with inotify (`watch`): a change elsewhere shows up.
//! Painting covers only the rows in view, from a layout made once per folder
//! and width.
//!
//! Keyboard (LiteAura's): Ctrl+1 list, Ctrl+2 grid, Ctrl+F or Ctrl+L
//! search, Ctrl+H hidden files, Ctrl+D bookmark, Ctrl+Shift+N new folder,
//! Ctrl+A select all, Ctrl+C, Ctrl+X and Ctrl+V copy, cut and paste, Enter
//! opens, Space previews, the arrows move (Left goes up a folder in the
//! list, Alt+Up everywhere), Alt+Left and Alt+Right go back and forward, F2
//! renames, Delete moves to the Trash, letters jump to a name.

mod gallery;
mod input;
mod jobs;
mod look;
mod mcp;
mod model;
mod open;
mod ops;
mod share;
mod share_daemon;
mod share_ui;
mod share_win;
mod tailscale;
mod thumbs;
mod view;
mod watch;
mod widget;

use std::collections::{HashMap, HashSet};
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_files_core::{bookmarks, fs_util, volumes, MIGRATIONS};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::clipboard::Clipboard;
use lite_ui::dialog::{Confirm, Prompt};
use lite_ui::feedback::{Empty, Toast};
use lite_ui::field::TextField;
use lite_ui::geom::inflate;
use lite_ui::menu::ContextMenu;
use lite_ui::overlay::Modal;
use lite_ui::panes::PaneStack;
use lite_ui::scroll::Scroll;
use lite_ui::top::{self, Top};
use lite_ui::{chrome, data::KeyValue, i18n, parts, Canvas, Key, Text, R};
use serde_json::{json, Value};

use model::{Clip, Entry, History, Selection, SortKey, TypeFilter, RECENT, TRASH};

/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";
pub const APP: &str = "lite-files";

pub const HEADER: f32 = top::H;
pub const ROW: f32 = parts::ROW_ONE;
pub const COLHEAD: f32 = 34.0;
/// The path over a folder that is no place.
pub const CRUMBS: f32 = 40.0;
pub const SIDE_OPEN: f32 = 210.0;
pub const SIDE_RAIL: f32 = 60.0;
pub const DOUBLE_CLICK: Duration = Duration::from_millis(420);
pub const SEARCH_DELAY: Duration = Duration::from_millis(250);
const WATCH_DELAY: Duration = Duration::from_millis(150);

pub fn t(key: &'static str) -> &'static str {
    i18n::t(key)
}

/// The widgets show recent files: tell them something changed.
pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Pane {
    Places,
    Folder,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewMode {
    List,
    Grid,
}

/// A row of the places.
#[derive(Clone, Debug)]
pub struct Place {
    pub label: String,
    pub path: String,
    pub icon: &'static str,
    pub kind: PlaceKind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlaceKind {
    Fixed,
    /// A bookmark of the user (an unpin button).
    Bookmark,
    /// Drive `i` of `volumes` (an eject button when it can).
    Volume(usize),
    Sep,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Back,
    Crumb(u16),
    /// The path menu (the current crumb with its chevron, or "…").
    PathMenu,
    Search,
    SearchClear,
    ViewToggle,
    More,
    Done,
    PaneBack,
    Place(u16),
    Unpin(u16),
    Eject(u16),
    Col(u8),
    Entry(u32),
    /// The empty part of the folder.
    Content,
    Dlg(DHit),
    /// A part of the preview (the side panel's or the quick look's).
    Look(look::PHit),
    /// A part of a share dialog.
    Share(share_ui::SHit),
    /// A card that takes the clicks hitting nothing in it.
    Modal,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DHit {
    ConfirmCancel,
    ConfirmOk,
    PromptField,
    PromptCancel,
    PromptOk,
    PropsClose,
}

/// What a confirmation does.
#[derive(Debug)]
pub enum ConfirmFor {
    /// Move to the Trash (false) or delete for good (true).
    Delete(Vec<String>, bool),
    EmptyTrash,
    /// Revoke the share link with this Gokapi id.
    Revoke(String),
}

#[derive(Debug)]
pub enum PromptFor {
    NewFolder,
    Rename(String),
    Compress(Vec<String>, &'static str),
    RenameBookmark(String),
}

pub struct Props {
    pub modal: Modal,
    pub kv: KeyValue,
    pub rows: Vec<(String, String)>,
    pub title: String,
    pub gen: u64,
    /// The row that shows the folder size while it is counted.
    pub size_row: Option<usize>,
}

pub enum Dialog {
    Confirm(Confirm, ConfirmFor),
    Prompt(Prompt, PromptFor),
    Props(Box<Props>),
    /// The quick look over the window, of the entry with this path (`Files::preview`).
    Look(String),
    /// Share link…, Shared links, File sharing (`share_ui`).
    Share(Box<share_ui::ShareUi>),
}

/// What the open menu is about.
#[derive(Clone, Debug)]
pub enum MenuFor {
    /// Entries (the targets), or the folder when empty.
    Entries(Vec<String>),
    App,
    Path,
    Bookmark(String),
    Volume(usize),
}

/// What the held button does.
#[derive(Clone, Debug, PartialEq)]
pub enum Drag {
    None,
    /// Pressed on an entry: a drag starts past a few pixels.
    Pressed { idx: usize, x: f32, y: f32 },
    /// Moving the selection onto a folder or a place.
    Move { x: f32, y: f32, target: Option<String> },
    /// A rubber band, in content coordinates.
    Band { x0: f32, y0: f32, x1: f32, y1: f32, base: HashSet<String> },
    /// In the preview: along the seek bar or the volume, or a zoomed picture.
    Preview(look::PDrag),
}

/// Window geometry, from `view::layout`.
#[derive(Default, Debug)]
pub struct Lay {
    pub stacked: bool,
    /// Whether the window has room for the preview at the side.
    pub panel_fits: bool,
    /// The path bar: (label, path) from the root to the folder on screen.
    pub crumb_items: Vec<(String, String)>,
    /// Crumb rectangles shown and their index in `crumb_items`; none in a place.
    pub crumbs: Vec<(R, usize)>,
    /// "…" for the collapsed crumbs, or the current crumb's chevron.
    pub path_menu: R,
    pub panel: R,
    /// The ground of the places, the part of it they scroll in, their rows, and the
    /// disk's tile under them.
    pub side: R,
    pub side_view: R,
    pub places: Vec<R>,
    pub disk: R,
    /// The folder area: column heads (list), the scrolled body, what is selected.
    pub main: R,
    pub cols: R,
    pub body: R,
    pub status: R,
    /// From the sides of the folder area to what is in it.
    pub pad: f32,
    pub col_size: f32,
    pub col_when: f32,
    pub show_when: bool,
}

pub struct Files {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    pub home: PathBuf,
    pub db: Option<Db>,
    pub cwd: String,
    pub entries: Vec<Entry>,
    /// What shows, in order (indices into `entries`).
    pub order: Vec<usize>,
    /// Bumped on every new listing.
    pub gen: u64,
    pub loaded: bool,
    pub history: History,
    pub sel: Selection,
    pub select_mode: bool,
    pub clip: Option<Clip>,
    pub view: ViewMode,
    pub hidden: bool,
    pub sort: SortKey,
    pub desc: bool,
    pub filter: TypeFilter,
    pub places_open: bool,
    pub search: TextField,
    /// Search results on screen instead of the folder.
    pub searching: bool,
    pub search_due: Option<Instant>,
    pub search_gen: u64,
    /// (path, name, exists).
    pub bookmarks: Vec<(String, String, bool)>,
    pub volumes: Vec<volumes::Volume>,
    pub can_mount: bool,
    pub automount: bool,
    pub places: Vec<Place>,
    pub top: Top<Hit>,
    pub lay: Lay,
    /// (free, total) bytes of the disk of the folder on screen.
    pub space: Option<(u64, u64)>,
    pub gallery: gallery::Layout,
    pub gallery_key: (u64, u32),
    pub scroll: Scroll,
    /// The top stands on the page's tone and names the folder: it is scrolled.
    pub barred: bool,
    pub side_scroll: Scroll,
    pub thumbs: Option<thumbs::Thumbs>,
    /// A hash of the thumbnails asked for last (not asked again while the same).
    pub wanted: u64,
    pub jobs: Option<jobs::Jobs>,
    /// Outputs of jobs run inline (tests, or no worker).
    pub pending_out: Vec<jobs::Out>,
    pub watch: Option<watch::Watch>,
    pub watch_due: Option<Instant>,
    pub apps: open::Apps,
    pub hits: Vec<(R, Hit)>,
    /// The hit list of the paint before (`lite_ui::geom::keep_hits`).
    pub prev_hits: Vec<(R, Hit)>,
    pub modal_from: usize,
    pub fx: Fades<Hit>,
    pub fx_running: bool,
    pub pointer: (f32, f32),
    pub drag: Drag,
    pub last_click: Option<(Instant, usize)>,
    pub menu: Option<(ContextMenu, MenuFor)>,
    /// Open-with apps of the open menu, by item id.
    pub menu_apps: Vec<open::DesktopApp>,
    pub dialogs: Vec<Dialog>,
    pub look_gen: u64,
    /// The preview, at the side or over the window.
    pub preview: look::Preview,
    /// The user wants the side panel (it shows when the window is wide enough).
    pub panel: bool,
    pub toast: Toast,
    pub toast_new: bool,
    pub panes: PaneStack<Pane>,
    pub clipboard: Option<Clipboard>,
    pub typeahead: (String, Instant),
    pub empty: Empty,
    /// Paths to select once their folder is listed.
    pub reveal: Vec<String>,
    /// Time of the last listing, for `LITE_UI_TRACE`.
    pub list_ms: f32,
    /// The list's size and date texts by entry, made when a row first shows
    /// (dropped with every listing and at midnight).
    pub labels: Vec<Option<(String, String)>>,
    pub labels_day: chrono::NaiveDate,
    /// Blank page sheets of the gallery, by size.
    pub sheets: HashMap<(u32, u32), lite_ui::tiny_skia::Pixmap>,
    /// The share worker, made by the first share dialog.
    pub share: Option<share::Worker>,
}

// ---------- settings ----------

fn settings_path() -> PathBuf {
    lite_core::paths::data_dir("files").join("settings.json")
}

fn load_settings(f: &mut Files) {
    let Some(v) = std::fs::read_to_string(settings_path()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { return };
    f.view = if v["view"] == "list" { ViewMode::List } else { ViewMode::Grid };
    f.hidden = v["hidden"].as_bool().unwrap_or(false);
    f.sort = SortKey::parse(v["sort"].as_str().unwrap_or("name"));
    f.desc = v["dir"] == "desc";
    f.places_open = v["side"] != "rail";
    f.panel = v["preview"].as_bool().unwrap_or(false);
}

impl Files {
    pub fn new(id: Id, home: PathBuf, db: Option<Db>) -> Files {
        let mut search = TextField::new("");
        search.max_len = 200;
        let mut f = Files {
            id,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            preview: look::Preview::new(home.clone()),
            panel: false,
            home,
            db,
            cwd: String::new(),
            entries: Vec::new(),
            order: Vec::new(),
            gen: 0,
            loaded: false,
            history: History::default(),
            sel: Selection::default(),
            select_mode: false,
            clip: None,
            view: ViewMode::Grid,
            hidden: false,
            sort: SortKey::Name,
            desc: false,
            filter: TypeFilter::All,
            places_open: true,
            search,
            searching: false,
            search_due: None,
            search_gen: 0,
            bookmarks: Vec::new(),
            volumes: Vec::new(),
            can_mount: false,
            automount: true,
            places: Vec::new(),
            top: Top::default(),
            lay: Lay::default(),
            space: None,
            gallery: gallery::Layout::default(),
            gallery_key: (u64::MAX, 0),
            scroll: Scroll::default(),
            barred: false,
            side_scroll: Scroll::default(),
            thumbs: None,
            wanted: 0,
            jobs: None,
            pending_out: Vec::new(),
            watch: None,
            watch_due: None,
            apps: open::Apps::default(),
            hits: Vec::new(),
            prev_hits: Vec::new(),
            modal_from: 0,
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
            drag: Drag::None,
            last_click: None,
            menu: None,
            menu_apps: Vec::new(),
            dialogs: Vec::new(),
            look_gen: 0,
            toast: Toast::default(),
            toast_new: false,
            panes: PaneStack::new(&[Pane::Places, Pane::Folder]).max_width(chrome::NARROW),
            clipboard: None,
            typeahead: (String::new(), Instant::now()),
            empty: Empty::default(),
            reveal: Vec::new(),
            list_ms: 0.0,
            labels: Vec::new(),
            labels_day: gallery::today(),
            sheets: HashMap::new(),
            share: None,
        };
        load_settings(&mut f);
        f.panes.show(Pane::Folder);
        f.build_places();
        f
    }

    pub fn save_settings(&self) {
        let v = json!({
            "view": if self.view == ViewMode::List { "list" } else { "grid" },
            "hidden": self.hidden,
            "sort": self.sort.id(),
            "dir": if self.desc { "desc" } else { "asc" },
            "side": if self.places_open { "open" } else { "rail" },
            "preview": self.panel,
        });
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

    pub fn home_label(&self) -> &'static str {
        t("plugin.files.place.home")
    }

    // ---------- the folder ----------

    pub fn entry_by_rel(&self, rel: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.rel == rel)
    }

    /// Where new things go: Recent is not a folder.
    pub fn target_dir(&self) -> String {
        if self.cwd == RECENT {
            String::new()
        } else {
            self.cwd.clone()
        }
    }

    /// Lists the folder on screen again (`keep`: the selection and the scroll stay).
    pub fn load(&mut self, keep: bool) {
        let t0 = Instant::now();
        self.gen += 1;
        if !keep {
            self.sel.clear();
            self.scroll.reset();
            if let Some(th) = &mut self.thumbs {
                th.clear_queue();
            }
        }
        if self.searching {
            // A reload during a search runs the search again.
            self.search_gen += 1;
            let gen = self.search_gen;
            let query = self.search.text().trim().to_string();
            self.send(jobs::Job::Search { query, gen });
        } else if self.cwd == RECENT {
            if !keep {
                self.entries.clear();
            }
            self.loaded = false;
            let gen = self.gen;
            self.send(jobs::Job::Recent { gen });
            if let Some(w) = &mut self.watch {
                w.folder(None);
            }
        } else {
            match model::abs(&self.home, &self.cwd) {
                Some(dir) => match model::list(&dir, &self.cwd) {
                    Ok(list) => {
                        self.entries = list;
                        self.loaded = true;
                        if let Some(w) = &mut self.watch {
                            w.folder(Some(&dir));
                        }
                    }
                    Err(e) => {
                        self.entries.clear();
                        self.loaded = true;
                        self.fail("plugin.files.toast.openFailed", e);
                    }
                },
                None => {
                    // A drive that went away.
                    self.entries.clear();
                    self.loaded = true;
                }
            }
        }
        self.after_listing();
        if !self.searching {
            let at = model::abs(&self.home, &self.target_dir()).filter(|_| !model::is_trash(&self.cwd));
            self.space = fs_util::disk_space(at.as_deref().unwrap_or(&self.home)).filter(|(total, _)| *total > 0).map(|(total, free)| (free, total));
        }
        self.list_ms = t0.elapsed().as_secs_f32() * 1000.0;
        if std::env::var_os("LITE_UI_TRACE").is_some() {
            eprintln!("{APP}: listed {} entries in {:.1} ms", self.entries.len(), self.list_ms);
        }
    }

    /// After new entries: the order, the selection.
    pub fn after_listing(&mut self) {
        // The entry held may be another one now: a drag would take the wrong file.
        if matches!(self.drag, Drag::Pressed { .. }) {
            self.drag = Drag::None;
        }
        self.labels.clear();
        let listed: HashSet<&str> = self.entries.iter().map(|e| e.rel.as_str()).collect();
        self.sel.retain(&listed);
        if !self.reveal.is_empty() {
            let found: Vec<String> = self.reveal.iter().filter(|r| listed.contains(r.as_str())).cloned().collect();
            if !found.is_empty() {
                self.sel.clear();
                self.sel.set.extend(found.iter().cloned());
                self.sel.anchor = found.first().cloned();
                self.reveal.clear();
            } else if self.loaded {
                self.reveal.clear();
            }
        }
        self.reorder();
    }

    /// The order on screen after a change of view, sort, filter or entries.
    pub fn reorder(&mut self) {
        let keep = self.cwd == RECENT || self.searching;
        self.order = model::visible(&self.entries, self.hidden, self.filter, keep, self.sort, self.desc);
        self.gallery_key = (u64::MAX, 0);
        self.layout_content();
        if let Some(a) = self.sel.anchor.clone() {
            self.reveal_rel(&a);
        }
    }

    pub fn navigate(&mut self, cx: &mut Cx<Self>, rel: &str) {
        if self.searching || !self.search.is_empty() {
            self.search.set("");
            self.searching = false;
            self.search_due = None;
        }
        if rel != self.cwd {
            let from = self.cwd.clone();
            self.history.went(&from);
        }
        self.go(cx, rel);
    }

    /// Opens `rel` without touching the history.
    pub fn go(&mut self, cx: &mut Cx<Self>, rel: &str) {
        self.cwd = rel.to_string();
        self.close_menu();
        self.load(false);
        if self.panes.is_stacked() {
            self.panes.show(Pane::Folder);
        }
        self.relayout(cx);
    }

    pub fn go_back(&mut self, cx: &mut Cx<Self>) {
        let cur = self.cwd.clone();
        if let Some(to) = self.history.go_back(&cur) {
            self.go(cx, &to);
        }
    }

    pub fn go_forward(&mut self, cx: &mut Cx<Self>) {
        let cur = self.cwd.clone();
        if let Some(to) = self.history.go_forward(&cur) {
            self.go(cx, &to);
        }
    }

    pub fn go_up(&mut self, cx: &mut Cx<Self>) {
        if model::can_go_up(&self.cwd) && !self.searching {
            let child = self.cwd.clone();
            let up = model::parent_of(&self.cwd);
            self.navigate(cx, &up);
            // The folder we came from is selected, as in GNOME.
            self.select_only(&child);
        }
    }

    pub fn select_only(&mut self, rel: &str) {
        if self.entries.iter().any(|e| e.rel == rel) {
            self.sel.only(rel);
            self.reveal_rel(rel);
        }
    }

    /// Shows a path: a folder opens, a file's folder opens with it selected.
    pub fn reveal_path(&mut self, cx: &mut Cx<Self>, rel: &str) {
        let is_dir = model::abs(&self.home, rel).is_some_and(|p| p.is_dir());
        if is_dir {
            self.navigate(cx, rel);
        } else {
            let dir = model::parent_of(rel);
            self.navigate(cx, &dir);
            self.select_only(rel);
            self.relayout(cx);
        }
    }

    // ---------- places ----------

    pub fn load_bookmarks(&mut self) {
        if let Some(db) = &self.db {
            match bookmarks::list(db, USER) {
                Ok(list) => {
                    self.bookmarks = list
                        .into_iter()
                        .map(|b| {
                            let exists = model::abs(&self.home, &b.path).is_some_and(|p| p.is_dir());
                            let name = if b.name.is_empty() { bookmarks::default_name(&b.path) } else { b.name };
                            (b.path, name, exists)
                        })
                        .collect();
                }
                Err(e) => eprintln!("{APP}: bookmarks: {e}"),
            }
        }
        self.build_places();
    }

    pub fn build_places(&mut self) {
        let place = |(k, p, icon): (&'static str, &str, &'static str)| Place { label: t(k).to_string(), path: p.to_string(), icon: view::place_icon(icon), kind: PlaceKind::Fixed };
        let sep = || Place { label: String::new(), path: String::new(), icon: "", kind: PlaceKind::Sep };
        // The desktop, the public folder and the templates show once something is in
        // them: every home has them and few use them.
        let used = |p: &str| std::fs::read_dir(self.home.join(p)).is_ok_and(|mut d| d.next().is_some());
        let mut out: Vec<Place> = [
            ("plugin.files.place.home", "", "ui/home"),
            ("plugin.files.place.recent", RECENT, "ui/history"),
            ("plugin.files.place.documents", "Documents", "ui/folder-documents"),
            ("plugin.files.place.pictures", "Pictures", "ui/folder-pictures"),
            ("plugin.files.place.music", "Music", "ui/folder-music"),
            ("plugin.files.place.videos", "Videos", "ui/folder-videos"),
            ("plugin.files.place.downloads", "Downloads", "ui/folder-downloads"),
        ]
        .into_iter()
        .map(place)
        .collect();
        let more = [
            ("plugin.files.place.desktop", "Desktop", "ui/folder-desktop"),
            ("plugin.files.place.public", "Public", "ui/folder-public"),
            ("plugin.files.place.templates", "Templates", "ui/folder-templates"),
        ];
        out.extend(more.into_iter().filter(|(_, p, _)| used(p)).map(place));
        out.push(place(("plugin.files.place.trash", TRASH, "ui/trash")));
        if !self.bookmarks.is_empty() {
            out.push(sep());
            for (path, name, _) in &self.bookmarks {
                let icon = if model::is_volume(path) { "ui/usb-drive" } else { view::place_icon(view::folder_icon(model::base_name(path))) };
                let label = if path.is_empty() { self.home_label().to_string() } else { name.clone() };
                out.push(Place { label, path: path.clone(), icon, kind: PlaceKind::Bookmark });
            }
        }
        if !self.volumes.is_empty() {
            out.push(sep());
            for (i, v) in self.volumes.iter().enumerate() {
                out.push(Place { label: v.label.clone(), path: model::volume_root(&v.id), icon: "ui/usb-drive", kind: PlaceKind::Volume(i) });
            }
        }
        self.places = out;
    }

    pub fn is_bookmarked(&self, rel: &str) -> bool {
        self.bookmarks.iter().any(|(p, _, _)| p == rel)
    }

    pub fn toggle_bookmark(&mut self, rel: &str, on: bool) {
        let Some(db) = &self.db else { return };
        let r = if on { bookmarks::add(db, USER, rel, "").map(|_| ()) } else { bookmarks::remove(db, USER, rel).map(|_| ()) };
        match r {
            Ok(()) => {
                let name = if rel.is_empty() { self.home_label().to_string() } else { model::base_name(rel).to_string() };
                let key = if on { "plugin.files.bookmark.added" } else { "plugin.files.bookmark.removed" };
                self.info(i18n::tf(key, &[("name", &name)]));
                self.load_bookmarks();
            }
            Err(e) => self.fail("plugin.files.bookmark.failed", e),
        }
    }

    pub fn apply_volumes(&mut self, cx: &mut Cx<Self>, list: volumes::VolumeList) {
        let before: Vec<(String, bool, String)> = self.volumes.iter().map(|v| (v.id.clone(), v.mounted, v.label.clone())).collect();
        self.volumes = list.volumes;
        self.can_mount = list.can_mount;
        self.automount = list.automount;
        let after: Vec<(String, bool, String)> = self.volumes.iter().map(|v| (v.id.clone(), v.mounted, v.label.clone())).collect();
        if before == after {
            return;
        }
        self.build_places();
        // The drive on screen went away: home.
        if let Some(id) = model::volume_id(&self.cwd) {
            if !self.volumes.iter().any(|v| v.id == id && v.mounted) {
                self.go(cx, "");
                return;
            }
        }
        self.relayout(cx);
    }

    // ---------- jobs ----------

    pub fn send(&mut self, job: jobs::Job) {
        match &mut self.jobs {
            Some(j) => j.send(job),
            None => {
                let out = jobs::run(&self.home, job);
                self.pending_out.push(out);
            }
        }
    }

    pub fn take_outputs(&mut self) -> Vec<jobs::Out> {
        let mut out = std::mem::take(&mut self.pending_out);
        if let Some(j) = &mut self.jobs {
            out.extend(j.take());
        }
        out
    }

    // ---------- layout ----------

    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn layout(&mut self) {
        if self.w < 1.0 {
            return;
        }
        view::layout(self);
        self.layout_content();
    }

    /// Lays out the folder's body (the gallery, the scroll range).
    pub fn layout_content(&mut self) {
        if self.w < 1.0 {
            return;
        }
        let body = self.lay.body;
        let content_h = match self.view {
            ViewMode::List => self.order.len() as f32 * ROW + 24.0,
            ViewMode::Grid => {
                let grouped = !self.searching && (self.sort == SortKey::Modified || self.cwd == RECENT);
                let key = (self.gen.wrapping_mul(31).wrapping_add(self.order.len() as u64), body.2 as u32);
                if self.gallery_key != key {
                    let pad = self.lay.pad;
                    let min = if self.w <= chrome::NARROW { 138.0 } else { 128.0 };
                    let area = gallery::Area { x: body.0 + pad, top: view::BODY_TOP, w: body.2 - 2.0 * pad, min };
                    let text = &self.text;
                    self.gallery = gallery::layout(&self.entries, &self.order, area, grouped.then(gallery::today), |s| text.width(s, gallery::NAME, lite_ui::Weight::Regular));
                    self.gallery_key = key;
                }
                self.gallery.height
            }
        };
        self.scroll.layout(content_h, body.3);
    }

    /// Scrolls so `rel` shows.
    pub fn reveal_rel(&mut self, rel: &str) {
        let Some(k) = self.order.iter().position(|&i| self.entries[i].rel == rel) else { return };
        let idx = self.order[k];
        let (top, bottom) = match self.view {
            ViewMode::List => (k as f32 * ROW, k as f32 * ROW + ROW + 8.0),
            ViewMode::Grid => match self.gallery.cells.iter().find(|c| c.idx == idx) {
                Some(c) => {
                    let (_, y, _, h) = c.bounds();
                    (y - 8.0, y + h + 8.0)
                }
                None => return,
            },
        };
        self.scroll.reveal(top, bottom);
    }

    pub fn close_menu(&mut self) -> bool {
        self.menu_apps.clear();
        self.menu.take().is_some()
    }

    pub fn mark_hit(&self, cx: &mut Cx<Self>, h: Hit) {
        match h {
            Hit::Entry(_) => cx.mark_area(self.id, self.lay.body),
            _ => {
                if let Some(r) = self.hits.iter().find(|(_, x)| *x == h).map(|(r, _)| *r) {
                    cx.mark_area(self.id, inflate(r, 4.0));
                }
            }
        }
    }
}

/// `files.db`: the pinned folders and the share links.
pub fn db_path() -> PathBuf {
    lite_core::paths::data_dir("files").join("files.db")
}

fn open_db() -> Option<Db> {
    let path = db_path();
    match Db::open_file(&path) {
        Ok(db) => {
            if let Err(e) = db.migrate(MIGRATIONS) {
                eprintln!("{APP}: migrations: {e}");
            }
            bookmarks::ensure_schema(&db);
            Some(db)
        }
        Err(e) => {
            eprintln!("{APP}: {}: {e}", path.display());
            None
        }
    }
}

fn home_dir() -> PathBuf {
    let os_home = std::env::var("HOME").unwrap_or_default();
    lite_files_core::actions::block_on(fs_util::ensure_home_for(USER, Some(&os_home))).unwrap_or_else(|_| PathBuf::from(os_home))
}

/// A path given on the command line or in `open <path>` (absolute, `~/…`,
/// or home-relative) as the window's path, when it is in the home or on a drive.
pub fn to_rel(home: &Path, arg: &str) -> Option<String> {
    let arg = arg.trim();
    let p = if let Some(rest) = arg.strip_prefix("~/") {
        home.join(rest)
    } else if arg == "~" {
        home.to_path_buf()
    } else if arg.starts_with('/') {
        PathBuf::from(arg)
    } else {
        return Some(arg.trim_matches('/').to_string());
    };
    let p = p.canonicalize().unwrap_or(p);
    let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    if p.starts_with(&home) || volumes::root_containing(&p).is_some() {
        Some(fs_util::rel_display(&home, &p))
    } else {
        // Elsewhere: the path itself (`model::abs` takes it as it is).
        Some(p.to_string_lossy().into_owned())
    }
}

fn main() {
    // `lite-files --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    // `lite-files --share-daemon`: the owner of the share server, no window.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some(share_daemon::FLAG) {
        std::process::exit(share_daemon::run(&args[1..]));
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    if args.first().map(String::as_str) == Some("--widgets") {
        return widget::run();
    }
    let home = home_dir();
    // `lite-files [path]`: a running window opens the path; otherwise this one starts there.
    let cmd = match args.first() {
        // A widget starting the app passes its message (`open <rel>`, `look <rel>`).
        Some(m) if ["open ", "look ", "debug "].iter().any(|c| m.starts_with(c)) => m.clone(),
        // A folder opens; a file (an archive or a font this is the app of) shows
        // its preview in its folder.
        Some(p) if p != "show" => {
            let p = if p.starts_with("file://") { lite_core::open::arg_path(p).to_string_lossy().into_owned() } else { p.clone() };
            let rel = to_rel(&home, &p).unwrap_or_default();
            let what = if model::abs(&home, &rel).is_some_and(|p| p.is_file()) { "look" } else { "open" };
            format!("{what} {rel}")
        }
        _ => "show".into(),
    };
    if app::send(APP, &cmd) {
        return;
    }
    let db = open_db();
    app::run(APP, |cx: &mut Cx<Files>| {
        let id = cx.open_window(WindowSpec { app_id: APP, title: t("plugin.files.appName").to_string(), size: (1000, 660), min_size: (320, 360) });
        cx.set_window_controls(id, Some(top::CY));
        let mut me = Files::new(id, home.clone(), db);
        me.thumbs = thumbs::Thumbs::start();
        me.jobs = jobs::Jobs::start(home.clone());
        me.watch = watch::Watch::new();
        me.clipboard = Clipboard::connect();
        me.load_bookmarks();
        me.send(jobs::Job::Volumes);
        if let Some(rel) = cmd.strip_prefix("open ").or_else(|| cmd.strip_prefix("look ")) {
            if model::abs(&home, rel).is_some_and(|p| p.is_dir()) {
                me.cwd = rel.to_string();
            } else {
                me.cwd = model::parent_of(rel);
                me.reveal = vec![rel.to_string()];
            }
        }
        me.load(false);
        if let Some(rel) = cmd.strip_prefix("look ") {
            if let Some(i) = me.entries.iter().position(|e| e.rel == rel) {
                me.open_look(cx, i);
            }
        }
        me
    });
}

// ---------- the App ----------

impl App for Files {
    fn window_menu(&self, _id: Id) -> Vec<lite_ui::chrome::MenuEntry> {
        self.window_menu_entries()
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        self.window_menu_do(cx, action);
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
        self.close_menu();
        self.panes.resize(self.w);
        self.layout();
        self.layout_dialogs();
        cx.mark(self.id);
    }

    /// `show`, `refresh` (the MCP server or another app changed files),
    /// `open <path>`, and `debug …` commands for the screenshot tests.
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        let msg = msg.trim();
        if msg == "refresh" {
            self.load_bookmarks();
            self.load(true);
            self.send(jobs::Job::Volumes);
            self.relayout(cx);
        } else if let Some(p) = msg.strip_prefix("open ") {
            if let Some(rel) = to_rel(&self.home, p) {
                self.reveal_path(cx, &rel);
            }
        } else if let Some(p) = msg.strip_prefix("look ") {
            // A widget's file with no app for its type: the quick look.
            if let Some(rel) = to_rel(&self.home, p) {
                self.reveal_path(cx, &rel);
                if let Some(i) = self.entries.iter().position(|e| e.rel == rel) {
                    self.open_look(cx, i);
                }
            }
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
        if self.panes.tick() {
            cx.mark(self.id);
        }
        if self.search_due.is_some_and(|due| now >= due) {
            self.search_due = None;
            self.run_search(cx);
        }
        if self.watch_due.is_some_and(|due| now >= due) {
            self.watch_due = None;
            self.load(true);
            self.relayout(cx);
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
        // In a narrow window both have the same place: the one that shows.
        if self.folder_live() {
            cx.mark_scroll(self.id, self.lay.body, &self.scroll);
        }
        let barred = view::barred(self);
        if barred != self.barred {
            self.barred = barred;
            cx.mark_area(self.id, self.top.area());
        }
        if !self.panes.is_stacked() || self.panes.top() == Pane::Places {
            cx.mark_scroll(self.id, self.lay.side_view, &self.side_scroll);
        }
        if !self.pending_out.is_empty() {
            self.jobs_done(cx);
        }
        self.preview_turn(cx);
    }

    fn animating(&self, _id: Id) -> bool {
        self.panes.running() || self.fx_running || self.scroll.running() || self.side_scroll.running() || !self.pending_out.is_empty() || self.preview.animating()
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        [self.toast.deadline().map(|t| t + Duration::from_millis(5)), self.search_due, self.watch_due].into_iter().flatten().map(|t| t.saturating_duration_since(now)).chain(self.preview.wake_in()).min()
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = Vec::new();
        if let Some(t) = &self.thumbs {
            v.push(t.fd());
        }
        if let Some(j) = &self.jobs {
            v.push(j.fd());
        }
        if let Some(w) = &self.watch {
            v.push(w.fd());
        }
        if let Some(s) = &self.share {
            v.push(s.fd());
        }
        if let Some(c) = &self.clipboard {
            v.push(c.fd());
            v.extend(c.paste_fd());
        }
        // Last: how many there are changes as things play.
        v.extend(self.preview.fds());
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
        if self.jobs.is_some() {
            if i == 0 {
                return self.jobs_done(cx);
            }
            i -= 1;
        }
        if let Some(w) = &mut self.watch {
            if i == 0 {
                let ch = w.read();
                if ch.folder {
                    self.watch_due = Some(Instant::now() + WATCH_DELAY);
                }
                if ch.drives {
                    volumes::invalidate();
                    self.send(jobs::Job::Volumes);
                }
                return;
            }
            i -= 1;
        }
        if self.share.is_some() {
            if i == 0 {
                return self.share_ready(cx);
            }
            i -= 1;
        }
        if let Some(c) = self.clipboard.as_mut() {
            if i == 0 {
                c.dispatch();
                return;
            }
            i -= 1;
            if c.paste_fd().is_some() {
                if i == 0 {
                    if let Some(s) = c.paste_ready() {
                        self.paste_text(cx, &s);
                    }
                    return;
                }
            }
        }
        if self.preview.ready(&self.text) {
            if let Some(f) = self.preview.frame {
                cx.mark_area(self.id, f.card);
            }
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.build_places();
        self.preview.theme_changed();
        self.relayout(cx);
    }
}
