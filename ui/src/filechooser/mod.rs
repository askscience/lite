//! A file chooser drawn inside an app's window (LiteAura: `filePicker.js`):
//! open one or more files, save under a name, or choose a folder. A places
//! sidebar (home, the well-known folders, recent locations, mounted drives),
//! a path bar with crumbs, a virtualized list (folders first, natural order,
//! only the visible rows painted), a type selector, Ctrl+H for hidden files,
//! a new-folder button, and an overwrite question before replacing a file.
//! Under 700 px it fills the window like a sheet and the places move into a
//! menu. Pictures and PDFs show a thumbnail in their row, and when a file is to
//! be opened the selected one is shown large: at the side, or above the buttons
//! in a sheet ([`crate::thumbs`] makes them off the UI thread).
//!
//! The app keeps the chooser while it is open, hands it its size, pointer,
//! keys, pastes and ticks, paints it last, and acts on what it returns:
//!
//! ```ignore
//! let mut fc = FileChooser::open(Options::save("Contacts.vcf").filter(Filter::new("vCard", &["vcf"])));
//! fc.layout(&text, w, h);
//! // in paint, after the app's own content:
//! fc.paint(cv, &mut text);
//! // in pointer / key / tick:
//! match fc.pointer(&text, ev, cx.modifiers()) {
//!     Event::Chosen(paths) => { /* write paths[0] */ }
//!     Event::Cancel => { /* drop the chooser, repaint all */ }
//!     Event::Repaint(Some(r)) => cx.mark_area(id, r),
//!     Event::Repaint(None) => cx.mark(id),
//!     Event::None => {}
//! }
//! ```
//!
//! Listing uses std::fs only (lite-ui does not depend on the Files app); the
//! glyphs come from [`folder_icon`] and [`file_icon`], shared with Files. Its
//! strings are built in for LiteAura's 26 languages (`ui/i18n/filechooser`).

pub mod model;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use model::{file_icon, folder_icon, Entry, Filter};
use model::{Crumb, SaveCheck, Selection};

use crate::anim::Fades;
use crate::app::{Pointer, BTN_LEFT};
use crate::button::{icon_button, tool_button, Button, ButtonKind};
use crate::canvas::{clipped, fill_rect, fill_rrect, Canvas};
use crate::color::fade;
use crate::compact::is_compact;
use crate::data;
use crate::dialog::{self, Confirm, DialogEvent, Prompt};
use crate::feedback::Tone;
use crate::field::{FieldEvent, TextField};
use crate::geom::{contains, inflate, inside, union, R};
use crate::i18n::{self, t, tf};
use crate::icon;
use crate::icons;
use crate::keys::{code, Key};
use crate::menu::{Menu, Select};
use crate::overlay::veil;
use crate::scroll::Scroll;
use crate::text::{Text, Weight};
use crate::thumbs::{self, Fit, Thumb, Thumbs, Want};
use crate::{theme, widgets};

// ---------- Strings ----------

const EN: &str = include_str!("../../i18n/filechooser/en.json");
const CATALOGS: &[(&str, &str)] = &[
    ("bg", include_str!("../../i18n/filechooser/bg.json")),
    ("cs", include_str!("../../i18n/filechooser/cs.json")),
    ("da", include_str!("../../i18n/filechooser/da.json")),
    ("de", include_str!("../../i18n/filechooser/de.json")),
    ("el", include_str!("../../i18n/filechooser/el.json")),
    ("es", include_str!("../../i18n/filechooser/es.json")),
    ("et", include_str!("../../i18n/filechooser/et.json")),
    ("fi", include_str!("../../i18n/filechooser/fi.json")),
    ("fr", include_str!("../../i18n/filechooser/fr.json")),
    ("ga", include_str!("../../i18n/filechooser/ga.json")),
    ("hr", include_str!("../../i18n/filechooser/hr.json")),
    ("hu", include_str!("../../i18n/filechooser/hu.json")),
    ("it", include_str!("../../i18n/filechooser/it.json")),
    ("lt", include_str!("../../i18n/filechooser/lt.json")),
    ("lv", include_str!("../../i18n/filechooser/lv.json")),
    ("mt", include_str!("../../i18n/filechooser/mt.json")),
    ("nl", include_str!("../../i18n/filechooser/nl.json")),
    ("pl", include_str!("../../i18n/filechooser/pl.json")),
    ("pt", include_str!("../../i18n/filechooser/pt.json")),
    ("ro", include_str!("../../i18n/filechooser/ro.json")),
    ("ru", include_str!("../../i18n/filechooser/ru.json")),
    ("sk", include_str!("../../i18n/filechooser/sk.json")),
    ("sl", include_str!("../../i18n/filechooser/sl.json")),
    ("sv", include_str!("../../i18n/filechooser/sv.json")),
    ("uk", include_str!("../../i18n/filechooser/uk.json")),
];

thread_local! {
    static LOADED: Cell<bool> = const { Cell::new(false) };
}

/// Loads the chooser's strings once per process (the first chooser does it).
pub(crate) fn load_strings() {
    if LOADED.with(|l| l.replace(true)) {
        return;
    }
    let lang = i18n::language();
    let active = CATALOGS.iter().find(|(c, _)| *c == lang).map(|(_, s)| *s);
    i18n::load_str(EN, active);
}

// ---------- Options and events ----------

/// What the chooser is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Open an existing file; `multiple` lets Ctrl and Shift pick several.
    Open { multiple: bool },
    /// Save under a name (the field starts with `name`).
    Save { name: String },
    /// Choose a folder: only folders show; the answer is the open folder.
    Folder,
}

/// How to open a chooser. Build with [`Options::open`], [`Options::save`] or
/// [`Options::folder`] and the setters.
#[derive(Clone, Debug)]
pub struct Options {
    pub mode: Mode,
    /// The title; the mode's own ("Open a file", "Save as", "Choose a folder") when `None`.
    pub title: Option<String>,
    /// Type choices; "All files" is added after them. None shows every file.
    pub filters: Vec<Filter>,
    /// The folder it opens in: else the most recent location, else home.
    pub start: Option<PathBuf>,
    /// Formats a change time (seconds since the epoch) for the date column; no
    /// date shows without it (lite-ui has no time zones).
    pub date: Option<fn(i64) -> String>,
}

impl Options {
    pub fn open(multiple: bool) -> Options {
        Options { mode: Mode::Open { multiple }, title: None, filters: Vec::new(), start: None, date: None }
    }

    pub fn save(name: &str) -> Options {
        Options { mode: Mode::Save { name: name.to_string() }, ..Options::open(false) }
    }

    pub fn folder() -> Options {
        Options { mode: Mode::Folder, ..Options::open(false) }
    }

    pub fn title(mut self, title: &str) -> Options {
        self.title = Some(title.to_string());
        self
    }

    pub fn filter(mut self, f: Filter) -> Options {
        self.filters.push(f);
        self
    }

    pub fn start(mut self, dir: impl Into<PathBuf>) -> Options {
        self.start = Some(dir.into());
        self
    }

    pub fn dates(mut self, f: fn(i64) -> String) -> Options {
        self.date = Some(f);
        self
    }
}

/// What a pointer event, a key, a paste or a tick did.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    None,
    /// Repaint this area of the window (`None`: all of it).
    Repaint(Option<R>),
    /// The user chose: the files to open, the one path to save to (its folder
    /// exists; a file there may be replaced, the user agreed) or the folder.
    Chosen(Vec<PathBuf>),
    /// Closed without a choice.
    Cancel,
}

// ---------- Layout ----------

const PAD: f32 = 16.0;
const TITLE_H: f32 = 48.0;
const PATH_H: f32 = 42.0;
const SIDE_W: f32 = 190.0;
const SIDE_ROW: f32 = 34.0;
const SIDE_HEAD: f32 = 30.0;
const ROW_WIDE: f32 = 34.0;
const ROW_COMPACT: f32 = 46.0;
/// Rows of a folder with pictures.
const ROW_PICTURE: f32 = 42.0;
/// The preview at the side, and the one above the buttons of a sheet.
const PREVIEW_W: f32 = 250.0;
const PREVIEW_H: f32 = 160.0;
const BTN: f32 = 32.0;
const CRUMB_SEP: f32 = 14.0;
const CRUMB_ELL: f32 = 26.0;
const NAME_TEXT: f32 = 13.5;
const DOUBLE: Duration = Duration::from_millis(400);
const TYPE_AHEAD: Duration = Duration::from_millis(900);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Close,
    Up,
    Places,
    Crumb(usize),
    Hidden,
    NewFolder,
    Place(usize),
    Row(usize),
    Name,
    Filter,
    Cancel,
    Ok,
    MenuRow(usize),
    ConfirmOk,
    ConfirmCancel,
    PromptOk,
    PromptCancel,
    PromptField,
    /// The card of an open question (presses there do nothing).
    Inert,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MenuFor {
    Filter,
    Places,
}

#[derive(Clone, Debug)]
struct Place {
    label: String,
    icon: &'static str,
    path: PathBuf,
    /// 0 places, 1 recent, 2 drives.
    section: u8,
}

#[derive(Clone, Debug, Default)]
struct Lay {
    win: (f32, f32),
    sheet: bool,
    card: R,
    close: R,
    up: R,
    places: Option<R>,
    /// Where the crumbs go.
    path: R,
    /// Shown crumbs: rectangle, crumb index, and whether it is the "…" one.
    crumbs: Vec<(R, usize, bool)>,
    hidden: R,
    new_folder: Option<R>,
    side: Option<R>,
    /// Sidebar rows in content coordinates: y, height, the place (`None`: a heading of section `.3`).
    side_rows: Vec<(f32, f32, Option<usize>, u8)>,
    list: R,
    body_top: f32,
    row_h: f32,
    foot: R,
    summary: Option<R>,
    name: Option<R>,
    filter: Option<R>,
    /// Where the selected file is shown.
    preview: Option<R>,
    cancel: R,
    ok: R,
}

/// The chooser. See the module docs.
pub struct FileChooser {
    mode: Mode,
    title: String,
    filters: Vec<Filter>,
    /// The type chosen: an index into `filters`, `filters.len()` for all files.
    filter: usize,
    date: Option<fn(i64) -> String>,
    home: PathBuf,
    dir: PathBuf,
    crumbs: Vec<Crumb>,
    entries: Vec<Entry>,
    /// Size and date text of the rows painted so far.
    meta: Vec<Option<(String, String)>>,
    error: bool,
    hidden: bool,
    sel: Selection,
    scroll: Scroll,
    side_scroll: Scroll,
    name: TextField,
    /// The name's stem is still "selected": typing replaces it, keeping the extension.
    name_fresh: bool,
    places: Vec<Place>,
    recent: Vec<PathBuf>,
    recent_file: Option<PathBuf>,
    lay: Lay,
    hits: Vec<(R, Hit)>,
    fx: Fades<Hit>,
    fx_live: bool,
    menu: Option<(MenuFor, Menu)>,
    confirm: Option<(Confirm, PathBuf)>,
    confirm_laid: bool,
    prompt: Option<Prompt>,
    last_click: Option<(usize, Instant)>,
    typed: String,
    typed_at: Instant,
    pointer: (f32, f32),
    /// Makes the thumbnails; none when choosing a folder.
    thumbs: Option<Thumbs>,
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn config_dir(home: &Path) -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".config"))
}

/// `path` with the home folder written `~`.
pub fn tilde(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if home != Path::new("/") => {
            if rest.as_os_str().is_empty() {
                "~".into()
            } else {
                format!("~/{}", rest.display())
            }
        }
        _ => path.display().to_string(),
    }
}

impl FileChooser {
    /// A chooser for `opts`, listing its first folder. Call [`FileChooser::layout`] before painting.
    pub fn open(opts: Options) -> FileChooser {
        load_strings();
        let home = home_dir();
        let recent_file = model::recent_file();
        let recent = recent_file.as_deref().map(model::load_recent).unwrap_or_default();
        let dir = opts
            .start
            .clone()
            .filter(|d| d.is_dir())
            .or_else(|| recent.first().cloned())
            .unwrap_or_else(|| home.clone());
        let title = opts.title.clone().unwrap_or_else(|| {
            t(match opts.mode {
                Mode::Open { .. } => "files.pickerTitle",
                Mode::Save { .. } => "files.pickerSaveTitle",
                Mode::Folder => "files.pickerFolderTitle",
            })
            .to_string()
        });
        let mut name = TextField::new(match &opts.mode {
            Mode::Save { name } => name,
            _ => "",
        });
        name.focused = matches!(opts.mode, Mode::Save { .. });
        name.max_len = 255;
        let name_fresh = !name.is_empty();
        if name_fresh {
            // The cursor goes before the extension, as the stem is replaced on typing.
            let ext = name.text().chars().count() - name.text()[..model::stem_len(name.text())].chars().count();
            for _ in 0..ext {
                name.key(Key { code: code::LEFT, ch: None, letter: None, ctrl: false, shift: false, alt: false });
            }
        }
        let mut fc = FileChooser {
            mode: opts.mode,
            title,
            filters: opts.filters,
            filter: 0,
            date: opts.date,
            home: home.clone(),
            dir: dir.clone(),
            crumbs: Vec::new(),
            entries: Vec::new(),
            meta: Vec::new(),
            error: false,
            hidden: false,
            sel: Selection::default(),
            scroll: Scroll::default(),
            side_scroll: Scroll::default(),
            name,
            name_fresh,
            places: Vec::new(),
            recent,
            recent_file,
            lay: Lay::default(),
            hits: Vec::new(),
            fx: Fades::default(),
            fx_live: false,
            menu: None,
            confirm: None,
            confirm_laid: false,
            prompt: None,
            last_click: None,
            typed: String::new(),
            typed_at: Instant::now(),
            pointer: (-1.0, -1.0),
            thumbs: None,
        };
        if !fc.folders_only() {
            fc.thumbs = Thumbs::new().ok();
        }
        fc.build_places();
        fc.go(&dir);
        fc
    }

    /// The folder shown.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The rows shown, in order.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The text of the name field (saving).
    pub fn name(&self) -> &str {
        self.name.text()
    }

    fn folders_only(&self) -> bool {
        self.mode == Mode::Folder
    }

    fn multiple(&self) -> bool {
        matches!(self.mode, Mode::Open { multiple: true })
    }

    fn saving(&self) -> bool {
        matches!(self.mode, Mode::Save { .. })
    }

    fn active_filter(&self) -> Option<&Filter> {
        self.filters.get(self.filter)
    }

    fn build_places(&mut self) {
        let home = self.home.clone();
        let mut v = vec![Place { label: t("files.pickerHome").to_string(), icon: "ui/home", path: home.clone(), section: 0 }];
        for (key, path) in model::user_dirs(&home, &config_dir(&home)) {
            let label = i18n::tn("files.pickerPlace", key).to_string();
            v.push(Place { label, icon: folder_icon(key), path, section: 0 });
        }
        for p in &self.recent {
            // A folder already in the places shows there only.
            if v.iter().any(|q| q.path == *p) {
                continue;
            }
            let label = if *p == home { t("files.pickerHome").to_string() } else { p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string()) };
            v.push(Place { label, icon: "ui/history", path: p.clone(), section: 1 });
        }
        for (name, path) in model::drives_in(&model::drive_bases()) {
            v.push(Place { label: name, icon: "ui/usb-drive", path, section: 2 });
        }
        self.places = v;
    }

    /// Lists `dir` (kept when it cannot be read: the list says so).
    fn go(&mut self, dir: &Path) {
        self.dir = dir.to_path_buf();
        self.crumbs = model::crumbs(&self.dir, &self.home);
        self.reload();
        self.scroll.reset();
        self.last_click = None;
        self.fx.reset();
    }

    fn reload(&mut self) {
        match model::list(&self.dir, self.hidden, self.folders_only()) {
            Ok(mut v) => {
                if let Some(f) = self.filters.get(self.filter) {
                    v.retain(|e| e.dir || f.matches(&e.name));
                }
                self.entries = v;
                self.error = false;
            }
            Err(_) => {
                self.entries.clear();
                self.error = true;
            }
        }
        self.meta.clear();
        self.meta.resize(self.entries.len(), None);
        self.sel.reset(self.entries.len());
        self.layout_scroll();
    }

    /// Whether the folder has files a thumbnail stands for.
    fn has_pictures(&self) -> bool {
        self.entries.iter().any(|e| !e.dir && matches!(thumbs::kind(&e.name), Some(thumbs::Kind::Picture | thumbs::Kind::Pdf)))
    }

    fn has_previews(&self) -> bool {
        self.entries.iter().any(|e| !e.dir && thumbs::kind(&e.name).is_some())
    }

    /// The list's height and the preview follow what the folder holds.
    fn layout_scroll(&mut self) {
        let pictures = self.has_pictures();
        let previews = matches!(self.mode, Mode::Open { .. }) && self.has_previews();
        let l = &mut self.lay;
        if l.win.0 <= 0.0 {
            return;
        }
        l.row_h = if l.sheet { ROW_COMPACT } else if pictures { ROW_PICTURE } else { ROW_WIDE };
        let (cx, _, cw, _) = l.card;
        let top = l.body_top;
        let mut list = if l.sheet { (cx, top, cw, (l.foot.1 - top).max(0.0)) } else { (cx + SIDE_W + 9.0, top, cw - SIDE_W - 9.0, (l.foot.1 - top).max(0.0)) };
        l.preview = None;
        if previews {
            if !l.sheet && list.2 >= PREVIEW_W + 340.0 {
                list.2 -= PREVIEW_W;
                l.preview = Some((list.0 + list.2, list.1, PREVIEW_W, list.3));
            } else if pictures && list.3 >= PREVIEW_H + 4.0 * ROW_COMPACT {
                list.3 -= PREVIEW_H;
                l.preview = Some((list.0, list.1 + list.3, list.2, PREVIEW_H));
            }
        }
        l.list = list;
        self.scroll.layout(self.entries.len() as f32 * l.row_h, l.list.3);
    }

    fn select_named(&mut self, name: &str) {
        if let Some(i) = self.entries.iter().position(|e| e.name == name) {
            self.sel.only(i);
            self.reveal(i);
        }
    }

    fn reveal(&mut self, i: usize) -> bool {
        let h = self.lay.row_h;
        self.scroll.reveal(i as f32 * h, (i + 1) as f32 * h)
    }

    // ---------- Layout ----------

    /// Places everything in a `w`×`h` window. Call when the window changes size.
    pub fn layout(&mut self, text: &Text, w: f32, h: f32) {
        let sheet = is_compact(w) || h < 440.0;
        let wide = if matches!(self.mode, Mode::Open { .. }) { 1040.0 } else { 820.0 };
        let card = if sheet { (0.0, 0.0, w, h) } else { dialog::place((w, h), wide, 600.0) };
        let mut l = Lay { win: (w, h), sheet, card, row_h: if sheet { ROW_COMPACT } else { ROW_WIDE }, ..Lay::default() };
        let (cx, cy, cw, ch) = card;
        l.close = (cx + cw - 12.0 - BTN, cy + (TITLE_H - BTN) / 2.0, BTN, BTN);
        // Path row: Up, [places], crumbs, [new folder], hidden.
        let py = cy + TITLE_H + (PATH_H - BTN) / 2.0 - 4.0;
        let mut x = cx + 10.0;
        l.up = (x, py, BTN, BTN);
        x += BTN + 4.0;
        if sheet {
            l.places = Some((x, py, BTN, BTN));
            x += BTN + 4.0;
        }
        let mut right = cx + cw - 10.0;
        l.hidden = (right - BTN, py, BTN, BTN);
        right -= BTN + 4.0;
        if !matches!(self.mode, Mode::Open { .. }) {
            l.new_folder = Some((right - BTN, py, BTN, BTN));
            right -= BTN + 4.0;
        }
        l.path = (x + 4.0, py, right - 8.0 - (x + 4.0), BTN);
        l.crumbs = layout_crumbs(text, &self.crumbs, x + 4.0, right - 8.0, py);
        // Footer.
        let saving = self.saving();
        let foot_h = if sheet && saving { 108.0 } else { 64.0 };
        l.foot = (cx, cy + ch - foot_h, cw, foot_h);
        let by = l.foot.1 + foot_h - 14.0 - 36.0;
        let ok_label = self.ok_label();
        let ok_w = Button::new(ok_label, ButtonKind::Primary).width(text).max(88.0);
        let cancel_w = Button::new(t("files.pickerCancel"), ButtonKind::Secondary).width(text).max(88.0);
        l.ok = (cx + cw - PAD - ok_w, by, ok_w, 36.0);
        l.cancel = (l.ok.0 - 8.0 - cancel_w, by, cancel_w, 36.0);
        let mut left_end = l.cancel.0 - 12.0;
        if !self.filters.is_empty() && !self.folders_only() {
            let widest = self.filter_labels().iter().map(|s| text.width(s, 13.5, Weight::Regular)).fold(0.0, f32::max);
            let fw = (widest + 44.0).clamp(120.0, 200.0).min(left_end - cx - PAD);
            if fw >= 90.0 {
                let fx = if sheet { cx + PAD } else { left_end - fw };
                let f = (fx, by, if sheet { fw.max(left_end - cx - PAD) } else { fw }, 36.0);
                l.filter = Some(f);
                if !sheet {
                    left_end = f.0 - 10.0;
                }
            }
        }
        if saving {
            l.name = Some(if sheet { (cx + PAD, l.foot.1 + 12.0, cw - 2.0 * PAD, 36.0) } else { (cx + PAD, by, (left_end - cx - PAD).max(80.0), 36.0) });
        } else if !(sheet && l.filter.is_some()) {
            l.summary = Some((cx + PAD, by, (left_end - cx - PAD).max(0.0), 36.0));
        }
        // Body.
        let top = cy + TITLE_H + PATH_H;
        let bottom = l.foot.1;
        l.body_top = top;
        if !sheet {
            let side = (cx + 8.0, top + 6.0, SIDE_W - 8.0, (bottom - top - 12.0).max(0.0));
            l.side = Some(side);
            let mut y = 0.0;
            let mut section = 0u8;
            for (i, p) in self.places.iter().enumerate() {
                if p.section != section {
                    section = p.section;
                    l.side_rows.push((y, SIDE_HEAD, None, section));
                    y += SIDE_HEAD;
                }
                l.side_rows.push((y, SIDE_ROW, Some(i), p.section));
                y += SIDE_ROW;
            }
            self.side_scroll.layout(y, side.3);
        }
        self.lay = l;
        self.layout_scroll();
        self.hits = self.static_hits();
        if let Some((c, _)) = &mut self.confirm {
            c.layout(text, w, h);
        }
        if let Some(p) = &mut self.prompt {
            p.layout(text, w, h);
        }
        self.menu = None;
    }

    fn static_hits(&self) -> Vec<(R, Hit)> {
        let l = &self.lay;
        let mut v = vec![(l.close, Hit::Close), (l.up, Hit::Up), (l.hidden, Hit::Hidden), (l.cancel, Hit::Cancel), (l.ok, Hit::Ok)];
        if let Some(r) = l.places {
            v.push((r, Hit::Places));
        }
        if let Some(r) = l.new_folder {
            v.push((r, Hit::NewFolder));
        }
        for &(r, i, _) in &l.crumbs {
            v.push((r, Hit::Crumb(i)));
        }
        if let Some(r) = l.name {
            v.push((r, Hit::Name));
        }
        if let Some(r) = l.filter {
            v.push((r, Hit::Filter));
        }
        v
    }

    fn ok_label(&self) -> &'static str {
        t(match self.mode {
            Mode::Open { .. } => "files.pickerOpen",
            Mode::Save { .. } => "files.pickerSave",
            Mode::Folder => "files.pickerUseFolder",
        })
    }

    fn filter_labels(&self) -> Vec<String> {
        let mut v: Vec<String> = self.filters.iter().map(|f| f.label.clone()).collect();
        v.push(t("files.pickerAllFiles").to_string());
        v
    }

    /// The whole card with its shadow: the damage of most changes.
    fn card_area(&self) -> R {
        if self.lay.sheet {
            self.lay.card
        } else {
            inflate(self.lay.card, 14.0)
        }
    }

    fn row_rect(&self, i: usize) -> R {
        let l = &self.lay;
        (l.list.0, l.list.1 + i as f32 * l.row_h - self.scroll.offset(), l.list.2, l.row_h)
    }

    fn side_rect(&self, k: usize) -> Option<R> {
        let side = self.lay.side?;
        let &(y, h, _, _) = self.lay.side_rows.get(k)?;
        Some((side.0, side.1 + y - self.side_scroll.offset(), side.2, h))
    }

    fn row_at(&self, y: f32) -> Option<usize> {
        let l = &self.lay;
        if l.row_h <= 0.0 {
            return None;
        }
        let i = ((y - l.list.1 + self.scroll.offset()) / l.row_h).floor();
        (i >= 0.0 && (i as usize) < self.entries.len()).then_some(i as usize)
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some((c, _)) = &self.confirm {
            return if inside(c.ok_r, x, y) {
                Some(Hit::ConfirmOk)
            } else if inside(c.cancel_r, x, y) {
                Some(Hit::ConfirmCancel)
            } else {
                Some(Hit::Inert)
            };
        }
        if let Some(p) = &self.prompt {
            return if inside(p.ok_r, x, y) {
                Some(Hit::PromptOk)
            } else if inside(p.cancel_r, x, y) {
                Some(Hit::PromptCancel)
            } else if inside(p.field_r, x, y) {
                Some(Hit::PromptField)
            } else {
                Some(Hit::Inert)
            };
        }
        if let Some((_, m)) = &self.menu {
            if !m.contains(x, y) {
                return None;
            }
            return (0..m.items.len()).find(|&i| m.row_rect(i).is_some_and(|r| inside(r, x, y))).map(Hit::MenuRow).or(Some(Hit::Inert));
        }
        if let Some(&(_, h)) = self.hits.iter().find(|(r, _)| inside(*r, x, y)) {
            return Some(h);
        }
        if inside(self.lay.list, x, y) {
            return self.row_at(y).map(Hit::Row);
        }
        if let Some(side) = self.lay.side {
            if inside(side, x, y) {
                let cy = y - side.1 + self.side_scroll.offset();
                return self.lay.side_rows.iter().find(|r| cy >= r.0 && cy < r.0 + r.1).and_then(|r| r.2).map(Hit::Place);
            }
        }
        None
    }

    /// The area a hit's look covers.
    fn rect_of(&self, h: Hit) -> R {
        let full = (0.0, 0.0, self.lay.win.0, self.lay.win.1);
        let r = match h {
            // Rows stay inside their list: a damage inside it paints directly.
            Hit::Row(i) => return clip_to(self.row_rect(i), self.lay.list),
            Hit::Place(i) => {
                let k = self.lay.side_rows.iter().position(|r| r.2 == Some(i));
                if let Some((r, s)) = k.and_then(|k| self.side_rect(k)).zip(self.lay.side) {
                    return clip_to(r, s);
                }
                None
            }
            Hit::MenuRow(i) => self.menu.as_ref().and_then(|(_, m)| m.row_rect(i)),
            Hit::ConfirmOk => self.confirm.as_ref().map(|c| c.0.ok_r),
            Hit::ConfirmCancel => self.confirm.as_ref().map(|c| c.0.cancel_r),
            Hit::PromptOk => self.prompt.as_ref().map(|p| p.ok_r),
            Hit::PromptCancel => self.prompt.as_ref().map(|p| p.cancel_r),
            Hit::PromptField | Hit::Inert => None,
            _ => self.hits.iter().find(|(_, x)| *x == h).map(|(r, _)| *r),
        };
        r.map(|r| inflate(r, 2.0)).unwrap_or(full)
    }

    fn hover_damage(&mut self, h: Option<Hit>) -> Event {
        let changed = self.fx.hover(h);
        if changed.is_empty() {
            return Event::None;
        }
        self.fx_live = true;
        let r = changed.into_iter().map(|h| self.rect_of(h)).reduce(union);
        Event::Repaint(r)
    }

    // ---------- Input ----------

    /// A pointer event; `mods` is (Ctrl, Shift) held, from `Cx::modifiers`.
    pub fn pointer(&mut self, text: &Text, ev: Pointer, mods: (bool, bool)) -> Event {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.pointer = (x, y);
                let h = self.hit_at(x, y).filter(|h| *h != Hit::Inert);
                self.hover_damage(h)
            }
            Pointer::Leave => {
                self.pointer = (-1.0, -1.0);
                self.hover_damage(None)
            }
            Pointer::Press { button, x, y } => {
                self.pointer = (x, y);
                if button != BTN_LEFT {
                    // A right press selects the row under it, nothing more.
                    if self.menu.is_none() && self.confirm.is_none() && self.prompt.is_none() {
                        if let Some(Hit::Row(i)) = self.hit_at(x, y) {
                            if !self.sel.is(i) {
                                self.sel.only(i);
                                return Event::Repaint(Some(self.card_area()));
                            }
                        }
                    }
                    return Event::None;
                }
                self.press(text, x, y, mods)
            }
            Pointer::Scroll { dy } => self.scroll_at(dy),
            Pointer::Release { .. } => Event::None,
        }
    }

    fn scroll_at(&mut self, dy: f32) -> Event {
        let (x, y) = self.pointer;
        if let Some((_, m)) = &mut self.menu {
            if m.contains(x, y) && m.scroll(dy) {
                return Event::Repaint(Some(inflate(m.rect, 14.0)));
            }
            return Event::None;
        }
        if self.confirm.is_some() || self.prompt.is_some() {
            return Event::None;
        }
        if let Some(side) = self.lay.side {
            if inside(side, x, y) {
                return if self.side_scroll.by(dy) { Event::Repaint(Some(side)) } else { Event::None };
            }
        }
        if self.scroll.by(dy) {
            self.fx.reset();
            return Event::Repaint(Some(self.lay.list));
        }
        Event::None
    }

    fn press(&mut self, text: &Text, x: f32, y: f32, (ctrl, shift): (bool, bool)) -> Event {
        let hit = self.hit_at(x, y);
        if self.menu.is_some() {
            let (what, m) = self.menu.take().expect("menu");
            let area = union(self.card_area(), inflate(m.rect, 14.0));
            self.fx.reset();
            if let Some(Hit::MenuRow(i)) = hit {
                match what {
                    MenuFor::Filter => self.set_filter(i),
                    MenuFor::Places => {
                        if let Some(p) = self.places.get(i).map(|p| p.path.clone()) {
                            self.go(&p);
                        }
                    }
                }
            }
            return Event::Repaint(Some(area));
        }
        let Some(hit) = hit else { return Event::None };
        match hit {
            Hit::Inert => Event::None,
            Hit::Close | Hit::Cancel => Event::Cancel,
            Hit::Ok => self.accept(),
            Hit::Up => self.up(),
            Hit::Crumb(i) => match self.crumbs.get(i).map(|c| c.path.clone()) {
                Some(p) if p != self.dir => {
                    self.go(&p);
                    self.full()
                }
                _ => Event::None,
            },
            Hit::Place(i) => match self.places.get(i).map(|p| p.path.clone()) {
                Some(p) => {
                    self.go(&p);
                    self.full()
                }
                None => Event::None,
            },
            Hit::Hidden => self.toggle_hidden(),
            Hit::NewFolder => self.ask_new_folder(text),
            Hit::Places => {
                let items: Vec<String> = self.places.iter().map(|p| p.label.clone()).collect();
                let anchor = self.lay.places.unwrap_or(self.lay.up);
                let m = Menu::open_with_icons(text, &items, anchor, self.lay.win);
                let r = inflate(m.rect, 14.0);
                self.menu = Some((MenuFor::Places, m));
                Event::Repaint(Some(r))
            }
            Hit::Filter => {
                let anchor = self.lay.filter.unwrap_or(self.lay.ok);
                let m = Menu::open(text, &self.filter_labels(), Some(self.filter), anchor, self.lay.win);
                let r = inflate(m.rect, 14.0);
                self.menu = Some((MenuFor::Filter, m));
                Event::Repaint(Some(r))
            }
            Hit::Name => {
                if let Some(r) = self.lay.name {
                    self.name.click(text, r, x, NAME_TEXT);
                    self.name_fresh = false;
                    return Event::Repaint(Some(r));
                }
                Event::None
            }
            Hit::Row(i) => self.click_row(i, ctrl, shift),
            Hit::MenuRow(_) => Event::None,
            Hit::ConfirmOk => self.replace_confirmed(),
            Hit::ConfirmCancel => {
                self.confirm = None;
                self.fx.reset();
                self.full()
            }
            Hit::PromptOk => self.new_folder_submit(),
            Hit::PromptCancel => {
                self.prompt = None;
                self.fx.reset();
                self.full()
            }
            Hit::PromptField => {
                if let Some(p) = &mut self.prompt {
                    p.press(text, x, y);
                    return Event::Repaint(Some(p.field_r));
                }
                Event::None
            }
        }
    }

    fn full(&self) -> Event {
        Event::Repaint(Some(self.card_area()))
    }

    fn click_row(&mut self, i: usize, ctrl: bool, shift: bool) -> Event {
        let now = Instant::now();
        let double = matches!(self.last_click, Some((j, at)) if j == i && now.duration_since(at) < DOUBLE) && !ctrl && !shift;
        self.last_click = if double { None } else { Some((i, now)) };
        if double {
            return self.activate(i);
        }
        let multiple = self.multiple();
        self.sel.click(i, ctrl, shift, multiple);
        self.picked_for_save(i);
        self.full()
    }

    /// Saving: picking a file puts its name in the field.
    fn picked_for_save(&mut self, i: usize) {
        if self.saving() {
            if let Some(e) = self.entries.get(i).filter(|e| !e.dir) {
                self.name.set(&e.name.clone());
                self.name_fresh = false;
            }
        }
    }

    /// Double-click or Enter on row `i`: a folder opens, a file is chosen.
    fn activate(&mut self, i: usize) -> Event {
        let Some(e) = self.entries.get(i) else { return Event::None };
        if e.dir {
            let p = self.dir.join(&e.name);
            self.go(&p);
            return self.full();
        }
        match self.mode {
            Mode::Open { .. } => {
                let p = self.dir.join(&e.name);
                self.chosen(vec![p])
            }
            Mode::Save { .. } => {
                let n = e.name.clone();
                self.name.set(&n);
                self.name_fresh = false;
                self.accept()
            }
            Mode::Folder => Event::None,
        }
    }

    fn up(&mut self) -> Event {
        let Some(parent) = self.dir.parent().map(Path::to_path_buf) else { return Event::None };
        let child = self.dir.file_name().map(|n| n.to_string_lossy().into_owned());
        self.go(&parent);
        if let Some(c) = child {
            self.select_named(&c);
        }
        self.full()
    }

    fn toggle_hidden(&mut self) -> Event {
        self.hidden = !self.hidden;
        let keep: std::collections::HashSet<String> = self.sel.indices().filter_map(|i| self.entries.get(i).map(|e| e.name.clone())).collect();
        self.reload();
        for (i, e) in self.entries.iter().enumerate() {
            if keep.contains(&e.name) {
                self.sel.click(i, true, false, true);
            }
        }
        self.full()
    }

    fn set_filter(&mut self, i: usize) {
        if i == self.filter || i > self.filters.len() {
            return;
        }
        self.filter = i;
        self.reload();
        self.scroll.reset();
    }

    /// The main button or Enter.
    fn accept(&mut self) -> Event {
        match self.mode {
            Mode::Open { .. } => {
                let picked: Vec<&Entry> = self.sel.indices().filter_map(|i| self.entries.get(i)).collect();
                let files: Vec<PathBuf> = picked.iter().filter(|e| !e.dir).map(|e| self.dir.join(&e.name)).collect();
                if !files.is_empty() {
                    return self.chosen(files);
                }
                match picked.as_slice() {
                    [one] if one.dir => {
                        let p = self.dir.join(&one.name);
                        self.go(&p);
                        self.full()
                    }
                    _ => Event::None,
                }
            }
            Mode::Folder => {
                let d = self.dir.clone();
                self.chosen(vec![d])
            }
            Mode::Save { .. } => match model::check_save(&self.dir, self.name.text(), self.active_filter()) {
                SaveCheck::Free(p) => self.chosen(vec![p]),
                SaveCheck::Folder(p) => {
                    self.go(&p);
                    self.name.set("");
                    self.full()
                }
                SaveCheck::Exists(p) => {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let msg = tf("files.pickerExists", &[("name", &name)]);
                    let c = Confirm::new(msg, t("files.pickerReplace"), t("files.pickerCancel"), true);
                    // Laid out in paint, the first time (no text metrics here).
                    self.confirm = Some((c, p));
                    self.confirm_laid = false;
                    self.fx.reset();
                    Event::Repaint(None)
                }
                SaveCheck::Empty | SaveCheck::Invalid => Event::None,
            },
        }
    }

    fn replace_confirmed(&mut self) -> Event {
        match self.confirm.take() {
            Some((_, p)) => self.chosen(vec![p]),
            None => Event::None,
        }
    }

    fn chosen(&mut self, paths: Vec<PathBuf>) -> Event {
        let dir = if self.mode == Mode::Folder { paths.first().cloned().unwrap_or_else(|| self.dir.clone()) } else { self.dir.clone() };
        model::push_recent(&mut self.recent, &dir);
        if let Some(f) = &self.recent_file {
            model::save_recent(f, &self.recent);
        }
        Event::Chosen(paths)
    }

    fn ask_new_folder(&mut self, text: &Text) -> Event {
        let mut p = Prompt::new(t("files.pickerFolderName").to_string(), "", t("files.pickerCreate"), t("files.pickerCancel"));
        let (w, h) = self.lay.win;
        p.layout(text, w, h);
        self.prompt = Some(p);
        self.fx.reset();
        Event::Repaint(None)
    }

    fn new_folder_submit(&mut self) -> Event {
        let Some(p) = &self.prompt else { return Event::None };
        let name = p.value().trim().to_string();
        if !model::new_folder_ok(&self.dir, &name) || std::fs::create_dir(self.dir.join(&name)).is_err() {
            return Event::None;
        }
        self.prompt = None;
        self.fx.reset();
        self.reload();
        self.select_named(&name);
        Event::Repaint(None)
    }

    /// A key press (the chooser has the keyboard while it is open).
    pub fn key(&mut self, k: Key) -> Event {
        if self.confirm.is_some() {
            return match k.code {
                code::ENTER => self.replace_confirmed(),
                code::ESC => {
                    self.confirm = None;
                    Event::Repaint(None)
                }
                _ => Event::None,
            };
        }
        if let Some(p) = &mut self.prompt {
            let r = p.field_r;
            return match p.key(k) {
                DialogEvent::Submit => self.new_folder_submit(),
                DialogEvent::Cancel => {
                    self.prompt = None;
                    Event::Repaint(None)
                }
                DialogEvent::Changed => Event::Repaint(Some(r)),
                DialogEvent::None => Event::Repaint(Some(r)),
            };
        }
        if self.menu.is_some() {
            if k.code != code::ESC {
                return Event::None;
            }
            let r = self.menu.take().map(|(_, m)| inflate(m.rect, 14.0)).unwrap_or(self.lay.card);
            self.fx.reset();
            return Event::Repaint(Some(union(self.card_area(), r)));
        }
        if k.code == code::ESC {
            return Event::Cancel;
        }
        if k.ctrl && !k.alt {
            match k.letter {
                Some('h') => return self.toggle_hidden(),
                Some('a') if self.multiple() => {
                    self.sel.all();
                    return self.full();
                }
                _ => {}
            }
        }
        if k.alt && k.code == code::UP {
            return self.up();
        }
        let page = ((self.lay.list.3 / self.lay.row_h.max(1.0)).floor() as isize - 1).max(1);
        let step = match k.code {
            code::UP => Some(-1),
            code::DOWN => Some(1),
            code::PAGE_UP => Some(-page),
            code::PAGE_DOWN => Some(page),
            code::HOME if !self.saving() => Some(-(self.entries.len() as isize)),
            code::END if !self.saving() => Some(self.entries.len() as isize),
            _ => None,
        };
        if let Some(d) = step {
            let multiple = self.multiple();
            if let Some(i) = self.sel.step(d, k.shift, multiple) {
                self.reveal(i);
                self.picked_for_save(i);
            }
            return self.full();
        }
        if k.code == code::ENTER {
            // Enter on a folder row opens it; otherwise the main button.
            if let Some(c) = self.sel.cursor.filter(|&c| self.sel.count() == 1 && self.sel.is(c)) {
                if self.entries.get(c).is_some_and(|e| e.dir) {
                    return self.activate(c);
                }
            }
            return self.accept();
        }
        if self.saving() {
            return self.key_name(k);
        }
        if k.code == code::BACKSPACE {
            return self.up();
        }
        // Typing a name's first letters goes to it.
        if let Some(c) = k.text().filter(|c| !c.is_control()) {
            let now = Instant::now();
            if now.duration_since(self.typed_at) > TYPE_AHEAD {
                self.typed.clear();
            }
            self.typed_at = now;
            self.typed.push(c);
            let from = if self.typed.chars().count() == 1 { self.sel.cursor.map(|c| c + 1).unwrap_or(0) } else { self.sel.cursor.unwrap_or(0) };
            if let Some(i) = model::type_ahead(&self.entries, &self.typed, from) {
                self.sel.only(i);
                self.reveal(i);
                return self.full();
            }
        }
        Event::None
    }

    fn key_name(&mut self, k: Key) -> Event {
        let r = self.lay.name.unwrap_or(self.lay.foot);
        if self.name_fresh {
            let replaces = k.code == code::BACKSPACE || k.code == code::DELETE || (k.text().is_some_and(|c| !c.is_control()) && k.code == 0);
            if replaces {
                let ext = self.name.text()[model::stem_len(self.name.text())..].to_string();
                self.name.set(&ext);
                self.name.key(Key { code: code::HOME, ch: None, letter: None, ctrl: false, shift: false, alt: false });
                self.name_fresh = false;
                if k.code == code::BACKSPACE || k.code == code::DELETE {
                    return Event::Repaint(Some(r));
                }
            } else if k.code != 0 {
                self.name_fresh = false;
            }
        }
        match self.name.key(k) {
            FieldEvent::Changed | FieldEvent::Moved => Event::Repaint(Some(r)),
            _ => Event::None,
        }
    }

    /// Pasted text: into the name field (saving) or the new-folder question.
    pub fn paste(&mut self, s: &str) -> Event {
        let line = s.replace(['\n', '\r'], " ");
        if let Some(p) = &mut self.prompt {
            p.field.insert(&line);
            return Event::Repaint(Some(p.field_r));
        }
        if self.saving() && self.confirm.is_none() {
            self.name_fresh = false;
            self.name.insert(&line);
            return Event::Repaint(self.lay.name);
        }
        Event::None
    }

    /// Advances hover fades and scrolling; call from the app's tick.
    pub fn tick(&mut self) -> Event {
        let mut area: Option<R> = None;
        let running = self.fx.running();
        self.fx_live = !running.is_empty();
        for h in running {
            let r = self.rect_of(h);
            area = Some(area.map_or(r, |a| union(a, r)));
        }
        if self.scroll.running() {
            let r = self.lay.list;
            area = Some(area.map_or(r, |a| union(a, r)));
        }
        if self.side_scroll.running() {
            if let Some(r) = self.lay.side {
                area = Some(area.map_or(r, |a| union(a, r)));
            }
        }
        if self.thumbs.as_mut().is_some_and(Thumbs::take) {
            let r = self.lay.preview.map_or(self.lay.list, |p| union(self.lay.list, p));
            area = Some(area.map_or(r, |a| union(a, r)));
        }
        match area {
            Some(r) => Event::Repaint(Some(r)),
            None => Event::None,
        }
    }

    /// Whether [`FileChooser::tick`] still has work: the app keeps frames coming.
    pub fn animating(&self) -> bool {
        self.fx_live || self.scroll.running() || self.side_scroll.running() || self.thumbs.as_ref().is_some_and(Thumbs::pending)
    }

    // ---------- Painting ----------

    /// Paints the chooser over the app's window (call last).
    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text) {
        let th = theme::current();
        // The folder may have changed since the layout.
        let p = self.lay.path;
        self.lay.crumbs = layout_crumbs(text, &self.crumbs, p.0, p.0 + p.2, p.1);
        self.hits = self.static_hits();
        let l = self.lay.clone();
        let (cx, cy, cw, ch) = l.card;
        let panel = th.color("palette.panel");
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        let faint = th.color("palette.faint");
        let accent = th.color("palette.accent");
        let sep = th.color("control.separator");
        if l.sheet {
            fill_rect(cv, cx, cy, cw, ch, panel);
        } else {
            veil(cv, (0.0, 0.0, l.win.0, l.win.1));
            widgets::card(cv, l.card, th.num("style.radius"), panel);
        }
        // Title.
        text.draw_fit(cv, &self.title, cx + PAD + 2.0, (cy + TITLE_H / 2.0 + 16.0 * 0.36).round(), 16.0, Weight::Medium, fg, l.close.0 - cx - PAD - 8.0);
        tool_button(cv, l.close.0 + BTN / 2.0, l.close.1 + BTN / 2.0, BTN, icons::close, muted, self.fx.get(Hit::Close));
        // Path row.
        let up_ok = self.dir.parent().is_some();
        tool_button(cv, l.up.0 + BTN / 2.0, l.up.1 + BTN / 2.0, BTN, icons::arrow_up, if up_ok { fg } else { faint }, self.fx.get(Hit::Up));
        if let Some(r) = l.places {
            icon_button(cv, r.0 + BTN / 2.0, r.1 + BTN / 2.0, BTN, self.fx.get(Hit::Places));
            icon::draw(cv, "ui/compass", r.0 + BTN / 2.0, r.1 + BTN / 2.0, 19.0, fg);
        }
        let last = self.crumbs.len().saturating_sub(1);
        for (k, &(r, i, ell)) in l.crumbs.iter().enumerate() {
            if k > 0 {
                icons::chevron_right(cv, r.0 - CRUMB_SEP / 2.0, r.1 + r.3 / 2.0, 12.0, faint);
            }
            let current = i == last && !ell;
            if !current {
                widgets::highlight(cv, r, 6.0, 0.08, self.fx.get(Hit::Crumb(i)));
            }
            let color = if current { fg } else { muted };
            let base = (r.1 + r.3 / 2.0 + 13.5 * 0.36).round();
            if ell {
                text.draw_center(cv, "…", r.0 + r.2 / 2.0, base, 13.5, Weight::Medium, color);
            } else if self.crumbs.get(i).is_none_or(|c| c.label.is_empty()) {
                icon::draw(cv, "ui/home", r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 17.0, color);
            } else {
                text.draw_fit(cv, &self.crumbs[i].label, r.0 + 6.0, base, 13.5, Weight::Medium, color, r.2 - 12.0);
            }
        }
        if let Some(r) = l.new_folder {
            tool_button(cv, r.0 + BTN / 2.0, r.1 + BTN / 2.0, BTN, icons::folder_plus, fg, self.fx.get(Hit::NewFolder));
        }
        {
            let r = l.hidden;
            if self.hidden {
                fill_rrect(cv, r.0 + 2.0, r.1 + 2.0, r.2 - 4.0, r.3 - 4.0, (r.2 - 4.0) / 2.0, th.color("control.row_selected"));
            }
            tool_button(cv, r.0 + BTN / 2.0, r.1 + BTN / 2.0, BTN, icons::eye, if self.hidden { accent } else { muted }, self.fx.get(Hit::Hidden));
        }
        fill_rect(cv, cx, cy + TITLE_H + PATH_H - 1.0, cw, 1.0, sep);
        // Sidebar.
        if let Some(side) = l.side {
            fill_rect(cv, cx + SIDE_W + 8.0, l.list.1, 1.0, l.list.3, sep);
            let off = self.side_scroll.offset();
            let FileChooser { places, fx, dir, .. } = &*self;
            let direct = contains(side, cv.clip());
            let mut draw = |cv: &mut Canvas| {
                for &(y, h, place, section) in &l.side_rows {
                    let r = (side.0, side.1 + y - off, side.2, h);
                    if r.1 + r.3 < side.1 || r.1 > side.1 + side.3 {
                        continue;
                    }
                    match place {
                        None => {
                            let label = t(if section == 1 { "files.pickerRecent" } else { "files.pickerDevices" });
                            text.draw_fit(cv, label, r.0 + 12.0, (r.1 + r.3 - 9.0).round(), 12.0, Weight::Medium, faint, r.2 - 20.0);
                        }
                        Some(i) => {
                            let p = &places[i];
                            let active = p.path == *dir;
                            let label = text.fit(&p.label, 13.5, Weight::Medium, r.2 - data::NAV_LABEL_X - 8.0);
                            let row = (r.0, r.1 + 1.0, r.2, r.3 - 2.0);
                            let c = data::nav_row(cv, text, row, &label, "", Tone::Neutral, active, fx.get(Hit::Place(i)));
                            icon::draw(cv, p.icon, r.0 + data::NAV_ICON_X, r.1 + r.3 / 2.0, 18.0, if active { accent } else { c });
                        }
                    }
                }
            };
            if direct {
                draw(cv);
            } else {
                clipped(cv, side, draw);
            }
            self.side_scroll.paint_bar(cv, side);
        }
        self.paint_list(cv, text, &l);
        if let Some(r) = l.preview {
            self.paint_preview(cv, text, r, l.sheet || r.2 != PREVIEW_W);
        }
        // Footer.
        fill_rect(cv, cx, l.foot.1, cw, 1.0, sep);
        if let Some(r) = l.summary {
            let s = match self.mode {
                Mode::Folder => tilde(&self.dir, &self.home),
                _ if self.sel.count() > 0 => tf("files.pickerSelected", &[("count", &self.sel.count().to_string())]),
                _ => t("files.pickerNoSelection").to_string(),
            };
            text.draw_fit(cv, &s, r.0, (r.1 + r.3 / 2.0 + 13.0 * 0.36).round(), 13.0, Weight::Regular, muted, r.2);
        }
        if let Some(r) = l.name {
            self.name.paint(cv, text, r, NAME_TEXT, t("files.pickerName"));
            if self.name_fresh && self.name.focused {
                let stem = &self.name.text()[..model::stem_len(self.name.text())];
                let w = text.width(stem, NAME_TEXT, Weight::Regular).min(r.2 - 20.0);
                fill_rrect(cv, r.0 + 9.0, r.1 + 8.0, w + 2.0, r.3 - 16.0, 3.0, fade(accent, 0.28));
            }
        }
        if let Some(r) = l.filter {
            let labels = self.filter_labels();
            let open = matches!(self.menu, Some((MenuFor::Filter, _)));
            Select::new(&labels[self.filter.min(labels.len() - 1)]).open(open).paint(cv, text, r, self.fx.get(Hit::Filter));
        }
        Button::new(t("files.pickerCancel"), ButtonKind::Secondary).paint(cv, text, l.cancel, self.fx.get(Hit::Cancel));
        Button::new(self.ok_label(), ButtonKind::Primary).disabled(!self.can_accept()).paint(cv, text, l.ok, self.fx.get(Hit::Ok));
        // On top: a menu or a question.
        if let Some((what, m)) = &self.menu {
            let hover = |i: usize| self.fx.get(Hit::MenuRow(i));
            match what {
                MenuFor::Filter => m.paint(cv, text, hover),
                MenuFor::Places => {
                    let places = &self.places;
                    m.paint_actions(cv, text, hover, |_| fg, |cv, _, i, x, y, c| {
                        if let Some(p) = places.get(i) {
                            icon::draw(cv, p.icon, x, y, 16.0, c);
                        }
                    });
                }
            }
        }
        if let Some((c, _)) = &mut self.confirm {
            if !self.confirm_laid {
                c.layout(text, l.win.0, l.win.1);
                self.confirm_laid = true;
            }
        }
        if let Some((c, _)) = &self.confirm {
            c.paint(cv, text, (0.0, 0.0, l.win.0, l.win.1), [self.fx.get(Hit::ConfirmCancel), self.fx.get(Hit::ConfirmOk)]);
        }
        if let Some(p) = &self.prompt {
            p.paint(cv, text, (0.0, 0.0, l.win.0, l.win.1), [self.fx.get(Hit::PromptCancel), self.fx.get(Hit::PromptOk)]);
        }
    }

    fn can_accept(&self) -> bool {
        match self.mode {
            Mode::Open { .. } => self.sel.count() > 0,
            Mode::Save { .. } => !self.name.text().trim().is_empty(),
            Mode::Folder => !self.error,
        }
    }

    /// The selected file, large: its picture or first lines, its name and size.
    fn paint_preview(&mut self, cv: &mut Canvas, text: &mut Text, r: R, below: bool) {
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted, faint, sep) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.faint"), th.color("control.separator"));
        if below {
            fill_rect(cv, r.0, r.1, r.2, 1.0, sep);
        } else {
            fill_rect(cv, r.0, r.1, 1.0, r.3, sep);
        }
        let selected = self.sel.cursor.filter(|&c| self.sel.is(c)).or_else(|| self.sel.indices().next());
        let Some(e) = selected.and_then(|i| self.entries.get(i)).filter(|e| !e.dir) else { return };
        let inner = (r.0 + 14.0, r.1 + 12.0, (r.2 - 28.0).max(0.0), (r.3 - 24.0).max(0.0));
        // Below the list the words stand beside the picture, at the side under it.
        let (pic, mut words) = if below {
            let pw = (inner.2 * 0.45).round();
            ((inner.0, inner.1, pw, inner.3), (inner.0 + pw + 12.0, inner.1 + inner.3 / 2.0 - 14.0, inner.2 - pw - 12.0))
        } else {
            let ph = (inner.3 - 52.0).clamp(0.0, (inner.2 * 1.25).max(0.0));
            ((inner.0, inner.1, inner.2, ph), (inner.0, inner.1 + ph + 10.0, inner.2))
        };
        let scale = cv.scale();
        let kind = thumbs::kind(&e.name);
        let want = kind.map(|_| Want {
            path: self.dir.join(&e.name),
            stamp: (e.modified, e.size),
            w: (pic.2 * scale).round() as u32,
            h: (pic.3 * scale).round() as u32,
            fit: Fit::Contain,
            radius: (8.0 * scale) as u32,
        });
        let made = want.and_then(|w| self.thumbs.as_mut()?.get(&w));
        let mut size = model::human_size(e.size);
        match made.as_deref() {
            Some(Thumb::Picture(pm, natural)) => {
                let (w, h) = (pm.width() as f32 / scale, pm.height() as f32 / scale);
                // At the side the words stay close under the picture.
                let top = if below { (pic.1 + (pic.3 - h) / 2.0).round() } else { pic.1 };
                crate::image::blend_scaled(cv, pm.as_ref(), ((pic.0 + (pic.2 - w) / 2.0).round(), top, w, h), 1.0);
                if !below {
                    words.1 = pic.1 + h + 10.0;
                }
                if natural.0 > 0 {
                    size = format!("{} × {} · {size}", natural.0, natural.1);
                }
            }
            Some(Thumb::Text(lines)) => {
                fill_rrect(cv, pic.0, pic.1, pic.2, pic.3, 8.0, th.color("palette.tone"));
                clipped(cv, (pic.0 + 8.0, pic.1 + 6.0, (pic.2 - 16.0).max(0.0), (pic.3 - 12.0).max(0.0)), |cv| {
                    for (k, line) in lines.iter().enumerate() {
                        let y = pic.1 + 18.0 + k as f32 * 15.0;
                        if y > pic.1 + pic.3 {
                            break;
                        }
                        text.draw(cv, line, pic.0 + 8.0, y, 11.0, Weight::Regular, muted);
                    }
                });
            }
            None => {
                icon::draw(cv, file_icon(&e.name), pic.0 + pic.2 / 2.0, pic.1 + pic.3 / 2.0, 40.0, faint);
            }
        }
        text.draw_fit(cv, &e.name, words.0, (words.1 + 13.0).round(), 13.0, Weight::Medium, fg, words.2);
        text.draw_fit(cv, &size, words.0, (words.1 + 32.0).round(), 12.0, Weight::Regular, muted, words.2);
    }

    fn paint_list(&mut self, cv: &mut Canvas, text: &mut Text, l: &Lay) {
        let th = theme::current();
        let (fg, muted, faint, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.faint"), th.color("palette.accent"));
        let body = l.list;
        if self.entries.is_empty() {
            let msg = t(if self.error {
                "files.pickerUnavailable"
            } else if self.folders_only() {
                "files.pickerNoFolders"
            } else {
                "files.pickerEmpty"
            });
            let cy = body.1 + (body.3 / 2.0).min(140.0);
            icon::draw(cv, if self.error { "ui/warning" } else { "ui/folder-open" }, body.0 + body.2 / 2.0, cy - 22.0, 34.0, faint);
            text.draw_center(cv, msg, body.0 + body.2 / 2.0, (cy + 22.0).round(), 13.5, Weight::Medium, muted);
            return;
        }
        let off = self.scroll.offset();
        let rh = l.row_h;
        let first = (off / rh).floor().max(0.0) as usize;
        let shown = (body.3 / rh).ceil() as usize + 1;
        let end = (first + shown).min(self.entries.len());
        let wide = body.2 >= 460.0;
        let two_lines = l.sheet;
        let selected = data::selected_fill();
        let scale = cv.scale();
        let FileChooser { entries, meta, sel, fx, date, thumbs, dir, .. } = self;
        // The pictures of the rows on screen, asked for where missing.
        let icon_side = if two_lines { 34.0 } else { rh - 8.0 };
        let pictures: Vec<Option<std::rc::Rc<Thumb>>> = (first..end)
            .map(|i| {
                let e = &entries[i];
                let shown = !e.dir && rh >= ROW_PICTURE && matches!(thumbs::kind(&e.name), Some(thumbs::Kind::Picture | thumbs::Kind::Pdf));
                let px = (icon_side * scale).round() as u32;
                let want = shown.then(|| Want { path: dir.join(&e.name), stamp: (e.modified, e.size), w: px, h: px, fit: Fit::Cover, radius: (5.0 * scale) as u32 });
                want.and_then(|w| thumbs.as_mut()?.get(&w))
            })
            .collect();
        for i in first..end {
            if meta[i].is_none() {
                let e = &entries[i];
                let size = if e.dir { String::new() } else { model::human_size(e.size) };
                let when = match date {
                    Some(f) if e.modified > 0 => f(e.modified),
                    _ => String::new(),
                };
                meta[i] = Some((size, when));
            }
        }
        // The damage inside the list (a scroll, a hover) is clip enough;
        // a wider repaint draws through a layer cut to the list.
        let direct = contains(body, cv.clip());
        let mut draw = |cv: &mut Canvas| {
            for i in first..end {
                let e = &entries[i];
                let r = (body.0, body.1 + i as f32 * rh - off, body.2, rh);
                let inner = (r.0 + 6.0, r.1 + 1.0, r.2 - 12.0, r.3 - 2.0);
                if sel.is(i) {
                    fill_rrect(cv, inner.0, inner.1, inner.2, inner.3, 6.0, selected);
                }
                data::row_hover(cv, inner, fx.get(Hit::Row(i)));
                let cy = r.1 + r.3 / 2.0;
                let isz = if two_lines { 22.0 } else { 18.0 };
                // A folder with pictures keeps their column, so the names line up.
                let column = if rh >= ROW_PICTURE && !two_lines { icon_side } else { isz };
                let mid = r.0 + 17.0 + column / 2.0;
                match pictures.get(i - first).and_then(|t| t.as_deref()) {
                    Some(Thumb::Picture(pm, _)) => crate::image::blend_scaled(cv, pm.as_ref(), (mid - icon_side / 2.0, cy - icon_side / 2.0, icon_side, icon_side), 1.0),
                    _ => {
                        let (glyph, color) = if e.dir { (folder_icon(&e.name), accent) } else { (file_icon(&e.name), muted) };
                        icon::draw(cv, glyph, mid, cy, isz, color);
                    }
                }
                let nx = mid + column.max(isz) / 2.0 + 12.0;
                let (size, when) = meta[i].as_ref().map(|(a, b)| (a.as_str(), b.as_str())).unwrap_or(("", ""));
                if two_lines {
                    let line2 = match (size.is_empty(), when.is_empty()) {
                        (false, false) => format!("{size} · {when}"),
                        (false, true) => size.to_string(),
                        (true, false) => when.to_string(),
                        _ => String::new(),
                    };
                    let room = r.0 + r.2 - 18.0 - nx;
                    if line2.is_empty() {
                        text.draw_fit(cv, &e.name, nx, (cy + NAME_TEXT * 0.36).round(), NAME_TEXT + 0.5, Weight::Regular, fg, room);
                    } else {
                        text.draw_fit(cv, &e.name, nx, (cy - 3.0).round(), NAME_TEXT + 0.5, Weight::Regular, fg, room);
                        text.draw_fit(cv, &line2, nx, (cy + 14.0).round(), 12.0, Weight::Regular, muted, room);
                    }
                } else {
                    let base = (cy + NAME_TEXT * 0.36).round();
                    let mut right = r.0 + r.2 - 20.0;
                    if wide {
                        if !when.is_empty() {
                            text.draw_right(cv, when, right, base, 12.5, Weight::Regular, muted);
                            right -= 118.0;
                        }
                        if !size.is_empty() {
                            text.draw_right(cv, size, right, base, 12.5, Weight::Regular, muted);
                        }
                        right -= 76.0;
                    }
                    text.draw_fit(cv, &e.name, nx, base, NAME_TEXT, Weight::Regular, fg, right - nx - 8.0);
                }
            }
        };
        if direct {
            draw(cv);
        } else {
            clipped(cv, body, draw);
        }
        self.scroll.paint_bar(cv, body);
    }
}

fn clip_to(r: R, to: R) -> R {
    let x0 = r.0.max(to.0);
    let y0 = r.1.max(to.1);
    let x1 = (r.0 + r.2).min(to.0 + to.2);
    let y1 = (r.1 + r.3).min(to.1 + to.3);
    (x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

/// Places the crumbs between `x0` and `x1`: the last ones that fit, a "…"
/// standing for the hidden ones before them (it opens the last hidden one).
fn layout_crumbs(text: &Text, crumbs: &[Crumb], x0: f32, x1: f32, y: f32) -> Vec<(R, usize, bool)> {
    if crumbs.is_empty() {
        return Vec::new();
    }
    let room = (x1 - x0).max(0.0);
    let ws: Vec<f32> = crumbs.iter().map(|c| if c.label.is_empty() { 30.0 } else { text.width(&c.label, 13.5, Weight::Medium) + 12.0 }).collect();
    let last = crumbs.len() - 1;
    let mut first = last;
    let mut used = ws[last];
    while first > 0 {
        let more = CRUMB_SEP + ws[first - 1];
        let ell = if first - 1 > 0 { CRUMB_SEP + CRUMB_ELL } else { 0.0 };
        if used + more + ell > room {
            break;
        }
        first -= 1;
        used += more;
    }
    let mut out = Vec::new();
    let mut x = x0;
    if first > 0 {
        out.push(((x, y, CRUMB_ELL, BTN), first - 1, true));
        x += CRUMB_ELL + CRUMB_SEP;
    }
    for (i, w) in ws.iter().enumerate().skip(first) {
        let w = if i == last { w.min(x1 - x).max(24.0) } else { *w };
        out.push(((x, y, w, BTN), i, false));
        x += w + CRUMB_SEP;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: u32) -> Key {
        Key { code, ch: None, letter: None, ctrl: false, shift: false, alt: false }
    }

    fn ch(c: char) -> Key {
        Key { code: 0, ch: Some(c), letter: Some(c), ctrl: false, shift: false, alt: false }
    }

    /// A temp folder with files, used as the start (HOME stays as it is).
    fn sandbox(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lite-fc-ui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Sub/inner")).unwrap();
        for f in ["a.vcf", "b.txt", "c.vcf"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        d
    }

    #[test]
    fn open_keys_and_filter() {
        let d = sandbox("open");
        let mut fc = FileChooser::open(Options::open(false).start(&d).filter(Filter::new("vCard", &["vcf"])));
        fc.recent_file = Some(d.join(".data/lite/filechooser.json"));
        fc.recent.clear();
        assert_eq!(fc.entries().iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Sub", "a.vcf", "c.vcf"]);
        assert_eq!(fc.key(key(code::ENTER)), Event::None);
        fc.key(key(code::DOWN));
        fc.key(key(code::ENTER));
        assert_eq!(fc.dir(), d.join("Sub"));
        fc.key(key(code::BACKSPACE));
        assert_eq!(fc.dir(), d);
        // Going up selects the folder we came from.
        assert_eq!(fc.sel.indices().collect::<Vec<_>>(), [0]);
        fc.key(ch('c'));
        assert_eq!(fc.key(key(code::ENTER)), Event::Chosen(vec![d.join("c.vcf")]));
        assert_eq!(fc.key(key(code::ESC)), Event::Cancel);
        fc.set_filter(1);
        assert_eq!(fc.entries().len(), 4);
        assert_eq!(model::load_recent(&d.join(".data/lite/filechooser.json")), std::slice::from_ref(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn save_replaces_stem_and_asks_before_overwriting() {
        let d = sandbox("save");
        let mut fc = FileChooser::open(Options::save("Contacts.vcf").start(&d).filter(Filter::new("vCard", &["vcf"])));
        fc.recent_file = None;
        fc.key(ch('a'));
        assert_eq!(fc.name(), "a.vcf");
        assert_eq!(fc.key(key(code::ENTER)), Event::Repaint(None));
        assert!(fc.confirm.is_some());
        assert_eq!(fc.key(key(code::ESC)), Event::Repaint(None));
        for _ in 0..5 {
            fc.key(key(code::BACKSPACE));
        }
        for c in "new".chars() {
            fc.key(ch(c));
        }
        assert_eq!(fc.key(key(code::ENTER)), Event::Chosen(vec![d.join("new.vcf")]));
        let mut fc = FileChooser::open(Options::save("x").start(&d));
        fc.recent_file = None;
        fc.key(key(code::BACKSPACE));
        for c in "Sub".chars() {
            fc.key(ch(c));
        }
        fc.key(key(code::ENTER));
        assert_eq!(fc.dir(), d.join("Sub"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn folder_mode_lists_folders_and_answers_the_open_one() {
        let d = sandbox("folder");
        let mut fc = FileChooser::open(Options::folder().start(&d));
        fc.recent_file = None;
        assert_eq!(fc.entries().iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Sub"]);
        fc.key(key(code::DOWN));
        fc.key(key(code::ENTER));
        assert_eq!(fc.dir(), d.join("Sub"));
        assert_eq!(fc.accept(), Event::Chosen(vec![d.join("Sub")]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn multiple_selection() {
        let d = sandbox("multi");
        let mut fc = FileChooser::open(Options::open(true).start(&d));
        fc.recent_file = None;
        fc.sel.click(1, false, false, true);
        fc.sel.click(3, false, true, true);
        assert_eq!(fc.accept(), Event::Chosen(vec![d.join("a.vcf"), d.join("b.txt"), d.join("c.vcf")]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn going_up_paints_the_new_path() {
        let d = sandbox("up");
        let mut text = Text::new();
        let mut pm = resvg::tiny_skia::Pixmap::new(900, 640).unwrap();
        for w in [900.0, 360.0] {
            let mut fc = FileChooser::open(Options::open(true).start(d.join("Sub/inner")));
            fc.layout(&text, w, 640.0);
            for _ in 0..4 {
                fc.go(&fc.dir().parent().unwrap().to_path_buf());
                fc.paint(&mut Canvas::new(pm.as_mut(), 0, 0, 900, 640), &mut text);
                let last = fc.lay.crumbs.last().unwrap().1;
                assert_eq!(last, fc.crumbs.len() - 1);
            }
        }
        let _ = std::fs::remove_dir_all(d);
    }
}
