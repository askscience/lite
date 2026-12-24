//! lite-notes: Markdown notes with checklists, tags and full-text search.
//!
//! Ported from LiteAura's Notes plugin: the same store (the crate lite-notes-core,
//! detached from the plugin), the same SQLite tables with their FTS5 index, and
//! the same translations (`i18n/`, read with `lite_ui::i18n`).
//!
//! The window has the look of every app (docs/lite-ui.md): the notes in the column at
//! the side, each with a bar of its colour (a search marks the words it found), and the
//! open note as a page: its title, when it changed and its tags, and the note rendered.
//! A checklist box ticks the item in the source; a press on the text writes there, with
//! the formatting row over the Markdown source, and Escape goes back to reading. Who
//! prefers to write from the start says so once (Write, under More). A page wide enough
//! shows the rendered note beside the source. The page wears the note's colour.
//!
//! The top has the note's pin and colour, a new note, and under More all the rest: the
//! archive, export and delete, the views (notes, pinned, archive, trash), the tags,
//! import, and the search, which has a field in the column once there are many notes.
//!
//! A narrow window ([`chrome::NARROW`]) shows one pane at a time with lite-ui's pane
//! stack: the note slides in over the list and the top has a Back button.
//!
//! Every change saves itself after a short pause, and when the note changes or
//! the window closes; a note left empty is removed.
//!
//! Keyboard: Ctrl+N new note, Ctrl+F search, Ctrl+S save now, Up and Down move
//! through the list; in the text, Ctrl+B, Ctrl+I, Ctrl+K and Ctrl+Shift+X format,
//! Ctrl+Enter makes a checklist item, Enter continues a list, Tab and Shift+Tab
//! indent list items, Ctrl+Z and Ctrl+Shift+Z undo and redo, Ctrl+A, C, X, V.

mod edit;
mod icons;
mod mcp;
mod md;
mod desktop;

use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local};
use lite_compat::db::Value;
use lite_compat::Db;
use lite_notes_core::store::{self, ListQuery, NewNote, Note, Patch};
use lite_notes_core::{text as ntext, MIGRATIONS};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT, BTN_RIGHT};
use lite_ui::button::{ButtonKind, IconButton};
use lite_ui::compact::{Action, Align, Toolbar};
use lite_ui::dialog;
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Filter as FileFilter, Options};
use lite_ui::pinned::{TagGroup, Pinned, Tag, TagEvent, Took};
use lite_ui::panes::{self, Frame, PaneStack};
use lite_ui::canvas::{clipped, fill_rect, fill_rrect};
use lite_ui::color::{fade, oklch, rgba, to_oklch};
use lite_ui::feedback::{Empty, Toast};
use lite_ui::field;
use lite_ui::geom::inflate;
use lite_ui::head::{still_tone, tone_down};
use lite_ui::menu::{self, Click, ContextMenu, Nav};
use lite_ui::parts::{self, PageTitle};
use lite_ui::scroll::Scroll;
use lite_ui::theme::{self, Entry};
use lite_ui::tiny_skia::Color;
use lite_ui::icons::IconFn;
use lite_ui::text::baseline;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::{access, chrome, data, i18n, icons as uicons, inside, keys, widgets, Canvas, Key, Text, Weight, R};

use lite_ui::clipboard::Clipboard;
use edit::Prefix;
use lite_ui::textarea::{TaEvent, TaStyle, TextArea};

const APP: &str = "lite-notes";
/// The one user of a Lite desktop, where LiteAura's code takes a user id.
const USER: &str = "local";

/// The app's own tint: of a note without a colour.
const OWN: Tint = Tint::new(90.0, 0.06);

/// The page of a note: the widest its text gets, the line that says when it changed, and
/// the spaces over it and over the text.
const NOTE_W: f32 = 560.0;
const META_GAP: f32 = 6.0;
const META_H: f32 = 26.4;
const BODY_GAP: f32 = 16.0;
/// How far the page's tone goes down.
const TONE_H: f32 = 320.0;
/// The formatting row, and the space between the source and the rendered note.
const FMT_H: f32 = 34.0;
const HALF_GAP: f32 = 32.0;
/// From this note pane width the rendered note sits beside the source.
const SIDE_BY_SIDE: f32 = 860.0;
/// With this many notes the search has its field in the column all the time.
const FIND_FROM: i64 = 8;
const FIND_H: f32 = 40.0;
const FIND_X: f32 = 16.0;
/// The bar of a note's colour in its row, and where the row's text starts.
const BAR: R = (12.0, 12.3, 10.0, 34.0);
const ROW_TEXT: f32 = 36.0;

const SAVE_DELAY: Duration = Duration::from_millis(700);
const SEARCH_DELAY: Duration = Duration::from_millis(220);
const PREVIEW_DELAY: Duration = Duration::from_millis(150);

/// Note colours: the names the store keeps and their swatches (LiteAura's).
const COLORS: [(&str, (u8, u8, u8)); 10] = [
    ("", (0, 0, 0)),
    ("red", (0xe5, 0x48, 0x4d)),
    ("orange", (0xf7, 0x6b, 0x15)),
    ("yellow", (0xe2, 0xb2, 0x03)),
    ("green", (0x30, 0xa4, 0x6c)),
    ("teal", (0x12, 0xa5, 0x94)),
    ("blue", (0x3e, 0x63, 0xdd)),
    ("purple", (0x8e, 0x4e, 0xc6)),
    ("pink", (0xd6, 0x40, 0x9f)),
    ("gray", (0x8b, 0x8d, 0x98)),
];

/// The app's theme keys.
const THEME: &[Entry] = &[
    Entry::color("notes.line", "@veil/9%"),
    Entry::color("notes.mark", "@accent/30%"),
    Entry::color("notes.tag", "@veil/9%"),
    Entry::color("notes.link", "@accent"),
    Entry::color("notes.code_background", "@shade/25%"),
    Entry::color("notes.inline_code", "@veil/9%"),
    Entry::color("notes.quote_bar", "@veil/18%"),
];

fn c(key: &str) -> Color {
    theme::current().color(key)
}

fn note_color(name: &str) -> Option<Color> {
    COLORS.iter().find(|(n, _)| !n.is_empty() && *n == name).map(|(_, (r, g, b))| rgba(*r, *g, *b, 1.0))
}

/// The bar of a note in the column: its colour as light as every other's.
fn bar_color(name: &str) -> Color {
    match note_color(name) {
        Some(col) => {
            let (_, chroma, hue) = to_oklch(col);
            oklch(0.72, chroma.min(0.11), hue)
        }
        None => fade(c("palette.muted"), 0.35),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum ViewId {
    Notes,
    Pinned,
    Archive,
    Trash,
}

impl ViewId {
    const ALL: [ViewId; 4] = [ViewId::Notes, ViewId::Pinned, ViewId::Archive, ViewId::Trash];

    fn icon(self) -> &'static str {
        match self {
            ViewId::Notes => "ui/doc",
            ViewId::Pinned => "ui/pin",
            ViewId::Archive => "ui/archive",
            ViewId::Trash => "ui/trash",
        }
    }

    fn name(self) -> &'static str {
        match self {
            ViewId::Notes => "notes",
            ViewId::Pinned => "pinned",
            ViewId::Archive => "archive",
            ViewId::Trash => "trash",
        }
    }

    fn label(self) -> &'static str {
        i18n::t(match self {
            ViewId::Notes => "plugin.notes.view.notes",
            ViewId::Pinned => "plugin.notes.view.pinned",
            ViewId::Archive => "plugin.notes.view.archive",
            ViewId::Trash => "plugin.notes.view.trash",
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Fmt {
    H2,
    Bold,
    Italic,
    Strike,
    Task,
    Bullet,
    Number,
    Quote,
    Code,
    Link,
}

const FORMATS: [Fmt; 10] = [Fmt::H2, Fmt::Bold, Fmt::Italic, Fmt::Strike, Fmt::Task, Fmt::Bullet, Fmt::Number, Fmt::Quote, Fmt::Code, Fmt::Link];

/// The panes: in a narrow window (lite_ui::chrome::NARROW) one shows at
/// a time, the list under the note.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pane {
    List,
    Note,
}

/// The bars with a More menu: the window's top and the formatting row.
const TOP: u8 = 0;
const FMT: u8 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    New,
    Import,
    Search,
    SearchClear,
    Tags,
    View(ViewId),
    Row(u16),
    EmptyTrash,
    Back,
    Mode(bool),
    Pin,
    Color,
    Archive,
    ExportMd,
    CopyMd,
    Delete,
    Restore,
    Purge,
    Format(Fmt),
    Swatch(u8),
    ConfirmOk,
    ConfirmCancel,
    /// The More button of a bar (TOP or FMT), and a row of its menu.
    More(u8),
    MoreRow(u8, u8),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Focus {
    None,
    Search,
    Title,
    Body,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    None,
    Saved,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    ExportMd,
    CopyMd,
    Pin,
    Archive,
    Delete,
    Restore,
    Purge,
}

impl Act {
    const ALL: [Act; 7] = [Act::ExportMd, Act::CopyMd, Act::Pin, Act::Archive, Act::Delete, Act::Restore, Act::Purge];
}

enum Confirm {
    Purge(String),
    EmptyTrash,
}

enum Popup {
    None,
    /// The colour swatches under the button at this rectangle.
    Color(R),
    /// The right-click menu of the note `target`.
    Menu { menu: ContextMenu, target: String },
    Confirm { ask: dialog::Confirm, act: Confirm },
}

/// The open note as the store has it; its text lives in the editors.
struct Cur {
    /// `None` for a draft not stored yet.
    id: Option<String>,
    color: String,
    pinned: bool,
    archived: bool,
    trashed: bool,
    tags: Vec<String>,
    updated_at: String,
}

impl Cur {
    fn of(n: &Note) -> Cur {
        Cur {
            id: (!n.id.is_empty()).then(|| n.id.clone()),
            color: n.color.clone(),
            pinned: n.pinned,
            archived: n.archived,
            trashed: n.trashed_at.is_some(),
            tags: n.tags.clone(),
            updated_at: n.updated_at.clone(),
        }
    }
}

/// A row of the column.
struct Row {
    id: String,
    title: String,
    color: String,
    pinned: bool,
    archived: bool,
    /// The excerpt, or the words around what a search found.
    small: String,
    /// Byte ranges of the search hits in `small`.
    marks: Vec<(usize, usize)>,
}

struct Preview {
    lines: Vec<md::Line>,
    links: Vec<String>,
    tags: Vec<String>,
    height: f32,
}

enum PreviewHit {
    Task(u32),
    Link(String),
    Tag(String),
}

#[derive(Default, Clone, Copy)]
struct Lay {
    list: R,
    /// The search field in the column, while it shows.
    search: Option<R>,
    rows: R,
    note: Option<R>,
    title: R,
    meta: R,
    fmt: Option<R>,
    body: Option<R>,
    /// Where the rendered note shows (the whole page while reading), and where its first
    /// line starts and how wide it is with nothing scrolled.
    preview: Option<R>,
    text: (f32, f32),
    text_w: f32,
}

struct Notes {
    id: Id,
    w: f32,
    h: f32,
    text: Text,
    db: Db,
    view: ViewId,
    tag: Option<String>,
    search: TextArea,
    /// The empty list's and the empty editor's words.
    empty: Empty,
    empty_note: Empty,
    search_at: Option<Instant>,
    rows: Vec<Row>,
    list_scroll: Scroll,
    counts: [i64; 4],
    count_labels: [String; 4],
    /// Every tag of the notes; they are under More, and the pinned ones over the rows.
    tags: Vec<String>,
    pinned: Pinned,
    cur: Option<Cur>,
    title: TextArea,
    body: TextArea,
    title_ph: String,
    meta: String,
    dirty: bool,
    save_at: Option<Instant>,
    status: Status,
    read_mode: bool,
    /// How a note opens: a press on the text writes in this one only.
    opens_read: bool,
    preview: Option<Preview>,
    preview_key: (u64, f32),
    preview_at: Option<Instant>,
    preview_scroll: Scroll,
    focus: Focus,
    panes: PaneStack<Pane>,
    top: Top<Hit>,
    /// Whether the note is scrolled under the top.
    barred: bool,
    head: PageTitle,
    fmt_bar: Toolbar<Hit>,
    lay: Lay,
    hits: Vec<(R, Hit)>,
    /// The hits of an open menu or dialog start here.
    modal_from: usize,
    fx: Fades<Hit>,
    fx_running: bool,
    pointer: (f32, f32),
    drag: Focus,
    popup: Popup,
    toast: Toast,
    clip: Option<Clipboard>,
    clip_local: String,
    paste_to: Focus,
    /// The file chooser, while it is open (over everything but the toast).
    chooser: Option<(FileChooser, ChooseFor)>,
}

/// What the open file chooser is for.
enum ChooseFor {
    Import,
    /// Saving this Markdown text.
    Export(String),
}

/// A file's change time in the file chooser, in local time.
fn file_date(secs: i64) -> String {
    DateTime::from_timestamp(secs, 0).map(|d| d.with_timezone(&Local).format("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// `~/Documents`, or home when it has none: where the file chooser starts.
fn documents() -> std::path::PathBuf {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_else(|| "/".into());
    let docs = home.join("Documents");
    if docs.is_dir() {
        docs
    } else {
        home
    }
}

/// `path` with the home folder written `~`.
fn tilde(path: &std::path::Path) -> String {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    lite_ui::filechooser::tilde(path, &home)
}

/// What can be done with the open note: pin and colour in the top, the rest under More.
fn note_actions_of(cur: Option<&Cur>, read: bool) -> Vec<Action<'static, Hit>> {
    let t = i18n::t;
    let Some(cur) = cur else { return Vec::new() };
    if cur.trashed {
        return vec![
            Action::named(Hit::Restore, "ui/undo", t("plugin.notes.action.restore")),
            Action::named(Hit::Purge, "ui/trash", t("plugin.notes.action.purge")).kind(ButtonKind::Danger),
        ];
    }
    let mode = if read { Action::named(Hit::Mode(false), "ui/pencil", t("plugin.notes.mode.write")) } else { Action::named(Hit::Mode(true), "ui/eye", t("plugin.notes.mode.read")) };
    vec![
        Action::named(Hit::Pin, "ui/pin", t(if cur.pinned { "plugin.notes.action.unpin" } else { "plugin.notes.action.pin" })).active(cur.pinned),
        Action::named(Hit::Color, "ui/palette", t("plugin.notes.action.color")),
        mode.in_menu(),
        Action::named(Hit::Archive, "ui/archive", t(if cur.archived { "plugin.notes.action.unarchive" } else { "plugin.notes.action.archive" })).in_menu(),
        Action::named(Hit::ExportMd, "ui/download", t("plugin.notes.export.markdown")).in_menu(),
        Action::named(Hit::CopyMd, "ui/copy", t("plugin.notes.export.copy")).in_menu(),
        Action::named(Hit::Delete, "ui/trash", t("plugin.notes.action.delete")).kind(ButtonKind::Danger).in_menu(),
    ]
}

/// The formatting row, in bar order, with LiteAura's glyphs.
fn format_actions() -> [Action<'static, Hit>; 10] {
    FORMATS.map(|f| {
        let (key, icon): (&str, IconFn) = match f {
            Fmt::H2 => ("plugin.notes.format.heading", icons::heading),
            Fmt::Bold => ("plugin.notes.format.bold", icons::bold),
            Fmt::Italic => ("plugin.notes.format.italic", icons::italic),
            Fmt::Strike => ("plugin.notes.format.strike", icons::strike),
            Fmt::Task => ("plugin.notes.format.checklist", icons::checklist),
            Fmt::Bullet => ("plugin.notes.format.bullets", icons::bullets),
            Fmt::Number => ("plugin.notes.format.numbers", icons::numbers),
            Fmt::Quote => ("plugin.notes.format.quote", icons::quote),
            Fmt::Code => ("plugin.notes.format.code", icons::code),
            Fmt::Link => ("plugin.notes.format.link", icons::link),
        };
        Action::icon(Hit::Format(f), icon, i18n::t(key))
    })
}

// ---------- Text helpers ----------

/// A UTC timestamp of the store as the list shows it: the time today, else the
/// day and month (and the year when it is not this one).
fn fmt_date(iso: &str) -> String {
    let Ok(d) = DateTime::parse_from_rfc3339(iso) else { return String::new() };
    let d = d.with_timezone(&Local);
    let now = Local::now();
    if d.date_naive() == now.date_naive() {
        return d.format("%H:%M").to_string();
    }
    let m = i18n::t("plugin.notes.date.months").split(',').nth(d.month0() as usize).unwrap_or("");
    if d.year() == now.year() {
        format!("{} {m}", d.day())
    } else {
        format!("{} {m} {}", d.day(), d.year())
    }
}

/// When a note changed, as its page says it.
fn edited(iso: &str) -> String {
    let today = DateTime::parse_from_rfc3339(iso).is_ok_and(|d| d.with_timezone(&Local).date_naive() == Local::now().date_naive());
    let date = fmt_date(iso);
    if today {
        i18n::tf("lite.notes.edited.today", &[("time", &date)])
    } else {
        i18n::tf("plugin.notes.doc.edited", &[("date", &date)])
    }
}

/// The search snippet without its hit markers (`\u{2}`..`\u{3}`), and the hits.
fn snippet_parts(s: &str) -> (String, Vec<(usize, usize)>) {
    let mut out = String::with_capacity(s.len());
    let mut hits = Vec::new();
    let mut open = None;
    for ch in s.chars() {
        match ch {
            '\u{2}' => open = Some(out.len()),
            '\u{3}' => {
                if let Some(a) = open.take() {
                    hits.push((a, out.len()));
                }
            }
            '\n' => out.push(' '),
            _ => out.push(ch),
        }
    }
    (out, hits)
}

/// The part of a search's snippet that a row shows: from a few words before the first hit.
fn around_hit(s: &str, hits: &[(usize, usize)]) -> (String, Vec<(usize, usize)>) {
    const BEFORE: usize = 12;
    let Some(&(first, _)) = hits.first() else { return (s.to_string(), Vec::new()) };
    let Some((back, _)) = s[..first].char_indices().rev().nth(BEFORE) else { return (s.to_string(), hits.to_vec()) };
    // From the start of a word.
    let from = s[back..first].find(' ').map_or(first, |i| back + i + 1);
    let lead = "…".len();
    (format!("…{}", &s[from..]), hits.iter().map(|&(a, b)| (a - from + lead, b - from + lead)).collect())
}

/// Opens a link with its app (web, mail and phone links only).
fn open_link(url: &str) {
    let url = url.trim();
    let url = if url.starts_with("www.") { format!("https://{url}") } else { url.to_string() };
    let lower = url.to_ascii_lowercase();
    if !["http://", "https://", "mailto:", "tel:"].iter().any(|p| lower.starts_with(p)) {
        return;
    }
    lite_core::open::later(url);
}

fn settings_path() -> std::path::PathBuf {
    lite_core::paths::data_dir("notes").join("settings.json")
}

/// How a note opens: to read, unless the user chose Write.
fn load_read_mode() -> bool {
    let v: serde_json::Value = std::fs::read_to_string(settings_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    v.get("mode").and_then(|m| m.as_str()) != Some("write")
}

/// Whether the canvas paints only inside `r` (nothing drawn can spill out of it).
fn clip_within(cv: &Canvas, r: R) -> bool {
    let c = cv.clip();
    c.0 >= r.0 && c.1 >= r.1 && c.0 + c.2 <= r.0 + r.2 && c.1 + c.3 <= r.1 + r.3
}

impl Notes {
    // ---------- Messages ----------

    fn toast(&mut self, cx: &mut Cx<Self>, msg: String, error: bool) {
        for _ in 0..2 {
            // What it covered before, and what it covers now.
            if let Some(r) = self.toast.rect {
                cx.mark_area(self.id, inflate(r, 14.0));
            }
            self.toast.show(msg.clone(), error);
            self.toast.place(&self.text, self.w, self.h);
        }
    }

    fn toast_key(&mut self, cx: &mut Cx<Self>, key: &str, error: bool) {
        let msg = i18n::t(key).to_string();
        self.toast(cx, msg, error);
    }

    // ---------- The list ----------

    fn pinned_count(&self) -> i64 {
        let rows = self.db.query(
            "SELECT COUNT(*) FROM notes WHERE user_id = ?1 AND trashed_at IS NULL AND archived = 0 AND pinned = 1",
            &[Value::text(USER)],
        );
        match rows.ok().and_then(|r| r.into_iter().next()).and_then(|r| r.into_iter().next()) {
            Some(Value::Int(n)) => n,
            _ => 0,
        }
    }

    /// Reads the list, the counts and the tags again (what `GET /api/notes` and
    /// `GET /api/notes/tags` did).
    fn load_list(&mut self, cx: &mut Cx<Self>) {
        // Housekeeping that needs no timer: old trash goes when listed.
        let _ = store::purge_expired(&self.db);
        let q = self.search.text();
        let q = q.trim();
        let query = ListQuery { view: Some(self.view.name().into()), tag: self.tag.clone(), q: (!q.is_empty()).then(|| q.to_string()), limit: None };
        match store::list(&self.db, USER, &query) {
            Ok(hits) => {
                self.rows = hits
                    .into_iter()
                    .map(|h| {
                        let n = &h.note;
                        let (small, marks) = match &h.snippet {
                            Some(s) => {
                                let (s, hits) = snippet_parts(s);
                                around_hit(&s, &hits)
                            }
                            None => (ntext::excerpt(&n.title, &n.body, 160), Vec::new()),
                        };
                        let title = n.display_title();
                        Row {
                            id: n.id.clone(),
                            title: if title.is_empty() { i18n::t("plugin.notes.untitled").to_string() } else { title },
                            color: n.color.clone(),
                            pinned: n.pinned,
                            archived: n.archived,
                            small,
                            marks,
                        }
                    })
                    .collect();
            }
            Err(_) => self.toast_key(cx, "plugin.notes.toast.loadFailed", true),
        }
        if let Ok(v) = store::view_counts(&self.db, USER) {
            let n = |k: &str| v.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
            self.counts = [n("notes"), self.pinned_count(), n("archive"), n("trash")];
            for ((label, view), n) in self.count_labels.iter_mut().zip(ViewId::ALL).zip(self.counts) {
                *label = if n > 0 { format!("{}  {n}", view.label()) } else { view.label().to_string() };
            }
        }
        let tags = store::tag_counts(&self.db, USER).unwrap_or_default();
        if let Some(t) = &self.tag {
            if !tags.iter().any(|(x, _)| x == t) {
                // The tag is gone: drop the filter.
                self.tag = None;
                return self.load_list(cx);
            }
        }
        self.tags = tags.into_iter().map(|(t, _)| t).collect();
        self.pinned.know(&tag_groups(&self.tags));
        self.relayout(cx);
    }

    // ---------- The open note ----------

    fn set_current(&mut self, cx: &mut Cx<Self>, note: Option<&Note>) {
        self.cur = note.map(Cur::of);
        let (title, body) = note.map_or(("", ""), |n| (n.title.as_str(), n.body.as_str()));
        self.title.set_text(title, &self.text);
        self.body.set_text(body, &self.text);
        let trashed = self.cur.as_ref().is_some_and(|c| c.trashed);
        self.title.read_only = trashed;
        self.body.read_only = trashed;
        self.dirty = false;
        self.save_at = None;
        self.status = Status::None;
        self.read_mode = self.opens_read;
        if matches!(self.focus, Focus::Title | Focus::Body) {
            self.set_focus(cx, Focus::None);
        }
        self.preview = None;
        self.preview_key = (u64::MAX, 0.0);
        self.preview_at = None;
        self.preview_scroll.reset();
        self.refresh_meta();
        self.refresh_title_ph();
        self.relayout(cx);
    }

    fn refresh_meta(&mut self) {
        self.meta.clear();
        let Some(c) = &self.cur else { return };
        if !c.updated_at.is_empty() {
            self.meta = edited(&c.updated_at);
        }
        if !c.tags.is_empty() {
            if !self.meta.is_empty() {
                self.meta.push_str(" · ");
            }
            let tags: Vec<String> = c.tags.iter().map(|t| format!("#{t}")).collect();
            self.meta.push_str(&tags.join(" "));
        }
    }

    /// The title's placeholder: the body's first line, else "New note". True when
    /// it changed.
    fn refresh_title_ph(&mut self) -> bool {
        let mut ph = String::new();
        for i in 0..self.body.line_count() {
            let p = ntext::plain_line(self.body.line(i));
            if !p.is_empty() {
                ph = p.chars().take(80).collect();
                break;
            }
        }
        if ph.is_empty() {
            ph = i18n::t("plugin.notes.untitled").to_string();
        }
        let changed = ph != self.title_ph;
        self.title_ph = ph;
        changed
    }

    /// The text changed: save soon and refresh what depends on it.
    fn on_edit(&mut self, cx: &mut Cx<Self>) {
        if self.cur.as_ref().is_none_or(|c| c.trashed) {
            return;
        }
        self.dirty = true;
        self.save_at = Some(Instant::now() + SAVE_DELAY);
        if self.status != Status::None {
            self.status = Status::None;
            cx.mark_area(self.id, self.lay.meta);
        }
        if self.title.is_empty() && self.refresh_title_ph() {
            cx.mark_area(self.id, self.lay.title);
        }
        if self.lay.preview.is_some() {
            self.preview_at = Some(Instant::now() + PREVIEW_DELAY);
        }
    }

    /// Saves now if anything changed (what `POST /api/notes` and `PUT
    /// /api/notes/:id` did).
    fn flush(&mut self, cx: &mut Cx<Self>) {
        self.save_at = None;
        if !self.dirty {
            return;
        }
        let Some(cur) = self.cur.as_ref() else { return };
        let (title, body) = (self.title.text(), self.body.text());
        self.dirty = false;
        let res = match &cur.id {
            None => {
                // A draft is stored once something is written in it.
                if title.trim().is_empty() && body.trim().is_empty() {
                    return;
                }
                store::create(&self.db, USER, NewNote { title, body, extra_tags: Vec::new(), color: cur.color.clone(), pinned: cur.pinned })
            }
            Some(id) => store::update(&self.db, USER, id, Patch { title: Some(title), body: Some(body), ..Patch::default() }),
        };
        match res {
            Ok(n) => {
                notify_widgets();
                if let Some(c) = self.cur.as_mut() {
                    c.id = Some(n.id.clone());
                    c.tags = n.tags.clone();
                    c.updated_at = n.updated_at.clone();
                }
                self.status = Status::Saved;
                self.refresh_meta();
                self.load_list(cx);
            }
            Err(_) => {
                self.dirty = true;
                self.status = Status::Error;
                self.toast_key(cx, "plugin.notes.toast.saveFailed", true);
            }
        }
        cx.mark_area(self.id, self.lay.meta);
    }

    /// Leaving a note: one that holds nothing at all is removed.
    fn drop_if_empty(&mut self, id: Option<String>) {
        let Some(id) = id else { return };
        if let Ok(Some(n)) = store::get(&self.db, USER, &id) {
            if n.trashed_at.is_none() && n.title.trim().is_empty() && n.body.trim().is_empty() && store::purge(&self.db, USER, &id).is_ok() {
                notify_widgets();
            }
        }
    }

    fn cur_id(&self) -> Option<String> {
        self.cur.as_ref().and_then(|c| c.id.clone())
    }

    fn is_current(&self, id: &str) -> bool {
        self.cur.as_ref().and_then(|c| c.id.as_deref()) == Some(id)
    }

    fn open_note(&mut self, cx: &mut Cx<Self>, id: &str) {
        self.flush(cx);
        if self.is_current(id) {
            self.panes.show(Pane::Note);
            return self.relayout(cx);
        }
        let prev = self.cur_id();
        match store::get(&self.db, USER, id) {
            Ok(Some(n)) => {
                self.panes.show(Pane::Note);
                self.set_current(cx, Some(&n));
                if prev.is_some() {
                    self.drop_if_empty(prev);
                    self.load_list(cx);
                }
            }
            _ => self.toast_key(cx, "plugin.notes.toast.openFailed", true),
        }
    }

    fn new_note(&mut self, cx: &mut Cx<Self>) {
        self.flush(cx);
        let prev = self.cur_id();
        self.view = if self.view == ViewId::Pinned { ViewId::Pinned } else { ViewId::Notes };
        let body = self.tag.as_ref().map(|t| format!("\n\n#{t}")).unwrap_or_default();
        let draft = Note {
            id: String::new(),
            title: String::new(),
            body,
            tags: Vec::new(),
            extra_tags: Vec::new(),
            color: String::new(),
            pinned: self.view == ViewId::Pinned,
            archived: false,
            trashed_at: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        self.panes.show(Pane::Note);
        self.set_current(cx, Some(&draft));
        self.read_mode = false;
        self.drop_if_empty(prev);
        self.load_list(cx);
        self.set_focus(cx, Focus::Body);
    }

    /// Changes the open note (pin, colour, archive). A draft keeps the change until
    /// it is stored.
    fn patch_current(&mut self, cx: &mut Cx<Self>, p: Patch, ok: Option<&str>) {
        self.flush(cx);
        let Some(cur) = self.cur.as_mut() else { return };
        let Some(id) = cur.id.clone() else {
            if let Some(v) = p.pinned {
                cur.pinned = v;
            }
            if let Some(v) = &p.color {
                cur.color = v.clone();
            }
            return self.relayout(cx);
        };
        match store::update(&self.db, USER, &id, p) {
            Ok(n) => {
                notify_widgets();
                if let Some(c) = self.cur.as_mut() {
                    c.pinned = n.pinned;
                    c.archived = n.archived;
                    c.color = n.color.clone();
                    c.updated_at = n.updated_at.clone();
                }
                self.refresh_meta();
                self.load_list(cx);
                if let Some(k) = ok {
                    self.toast_key(cx, k, false);
                }
                self.leave_if_out_of_view(cx);
            }
            Err(_) => self.toast_key(cx, "plugin.notes.toast.saveFailed", true),
        }
        self.relayout(cx);
    }

    /// Changes a note of the list that is not open.
    fn patch_other(&mut self, cx: &mut Cx<Self>, id: &str, p: Patch, ok: Option<&str>) {
        match store::update(&self.db, USER, id, p) {
            Ok(_) => {
                notify_widgets();
                self.load_list(cx);
                if let Some(k) = ok {
                    self.toast_key(cx, k, false);
                }
            }
            Err(_) => self.toast_key(cx, "plugin.notes.toast.saveFailed", true),
        }
    }

    /// After archiving, restoring or unpinning the open note: close it when this
    /// view no longer holds it.
    fn leave_if_out_of_view(&mut self, cx: &mut Cx<Self>) {
        let Some(c) = &self.cur else { return };
        let in_view = match self.view {
            ViewId::Trash => c.trashed,
            ViewId::Archive => !c.trashed && c.archived,
            ViewId::Pinned => !c.trashed && !c.archived && c.pinned,
            ViewId::Notes => !c.trashed && !c.archived,
        };
        if !in_view && c.id.is_some() {
            self.panes.reset();
            self.set_current(cx, None);
        }
    }

    /// The note an action is for: `target` when it is not the open one.
    fn other(&self, target: Option<String>) -> Option<String> {
        target.filter(|id| !self.is_current(id))
    }

    fn toggle_pin(&mut self, cx: &mut Cx<Self>, target: Option<String>) {
        match self.other(target) {
            Some(id) => {
                let pinned = self.rows.iter().find(|r| r.id == id).is_some_and(|r| r.pinned);
                self.patch_other(cx, &id, Patch { pinned: Some(!pinned), ..Patch::default() }, None);
            }
            None => {
                let Some(pinned) = self.cur.as_ref().map(|c| c.pinned) else { return };
                self.patch_current(cx, Patch { pinned: Some(!pinned), ..Patch::default() }, None);
            }
        }
    }

    fn toggle_archive(&mut self, cx: &mut Cx<Self>, target: Option<String>) {
        let other = self.other(target);
        let archived = match &other {
            Some(id) => self.rows.iter().find(|r| r.id == *id).is_some_and(|r| r.archived),
            None => match &self.cur {
                Some(c) if c.id.is_some() => c.archived,
                _ => return,
            },
        };
        let key = if archived { "plugin.notes.toast.unarchived" } else { "plugin.notes.toast.archived" };
        let p = Patch { archived: Some(!archived), ..Patch::default() };
        match other {
            Some(id) => self.patch_other(cx, &id, p, Some(key)),
            None => self.patch_current(cx, p, Some(key)),
        }
    }

    fn trash_note(&mut self, cx: &mut Cx<Self>, target: Option<String>) {
        let id = match self.other(target) {
            Some(id) => id,
            None => {
                self.flush(cx);
                match self.cur_id() {
                    Some(id) => id,
                    None => {
                        // A draft: nothing stored to delete.
                        self.panes.reset();
                        return self.set_current(cx, None);
                    }
                }
            }
        };
        match store::trash(&self.db, USER, &id) {
            Ok(_) => {
                notify_widgets();
                if self.is_current(&id) {
                    self.panes.reset();
                    self.set_current(cx, None);
                }
                self.load_list(cx);
                self.toast_key(cx, "plugin.notes.toast.trashed", false);
            }
            Err(_) => self.toast_key(cx, "plugin.notes.toast.deleteFailed", true),
        }
    }

    fn restore_note(&mut self, cx: &mut Cx<Self>, target: Option<String>) {
        let Some(id) = target.or_else(|| self.cur_id()) else { return };
        match store::restore(&self.db, USER, &id) {
            Ok(n) => {
                notify_widgets();
                if self.is_current(&id) {
                    self.set_current(cx, Some(&n));
                }
                self.load_list(cx);
                self.leave_if_out_of_view(cx);
                self.toast_key(cx, "plugin.notes.toast.restored", false);
            }
            Err(_) => self.toast_key(cx, "plugin.notes.toast.saveFailed", true),
        }
    }

    fn ask_purge(&mut self, cx: &mut Cx<Self>, target: Option<String>) {
        let Some(id) = target.or_else(|| self.cur_id()) else { return };
        let name = match self.rows.iter().find(|r| r.id == id) {
            Some(r) => r.title.as_str(),
            _ => i18n::t("plugin.notes.untitled"),
        };
        let msg = i18n::tf("plugin.notes.confirm.purge", &[("title", name)]);
        self.ask(cx, msg, "plugin.notes.action.purge", Confirm::Purge(id));
    }

    /// Asks before something that cannot be undone.
    fn ask(&mut self, cx: &mut Cx<Self>, msg: String, ok: &str, act: Confirm) {
        let mut ask = dialog::Confirm::new(msg, i18n::t(ok), i18n::t("plugin.notes.confirm.cancel"), true);
        ask.layout(&self.text, self.w, self.h);
        self.popup = Popup::Confirm { ask, act };
        self.fx.reset();
        cx.mark(self.id);
    }

    fn purge_note(&mut self, cx: &mut Cx<Self>, id: &str) {
        match store::purge(&self.db, USER, id) {
            Ok(_) => {
                notify_widgets();
                if self.is_current(id) {
                    self.panes.reset();
                    self.set_current(cx, None);
                }
                self.load_list(cx);
                self.toast_key(cx, "plugin.notes.toast.purged", false);
            }
            Err(_) => self.toast_key(cx, "plugin.notes.toast.deleteFailed", true),
        }
    }

    fn empty_trash(&mut self, cx: &mut Cx<Self>) {
        match store::empty_trash(&self.db, USER) {
            Ok(_) => {
                notify_widgets();
                if self.cur.as_ref().is_some_and(|c| c.trashed) {
                    self.panes.reset();
                    self.set_current(cx, None);
                }
                self.load_list(cx);
                self.toast_key(cx, "plugin.notes.toast.trashEmptied", false);
            }
            Err(_) => self.toast_key(cx, "plugin.notes.toast.deleteFailed", true),
        }
    }

    /// The note `target` (or the open one, saved first) as a Markdown file: its
    /// name and text.
    fn markdown_of(&mut self, cx: &mut Cx<Self>, target: Option<String>) -> Option<(String, String)> {
        let id = match target {
            Some(id) => id,
            None => {
                self.flush(cx);
                self.cur_id()?
            }
        };
        let n = store::get(&self.db, USER, &id).ok()??;
        let md = store::export_markdown(&self.db, USER, &n).ok()?;
        Some((store::export_name(&n), md))
    }

    /// Asks where to save the note as `.md` (LiteAura's download), in ~/Documents first.
    fn export_md(&mut self, cx: &mut Cx<Self>, target: Option<String>) {
        let Some((name, md)) = self.markdown_of(cx, target) else { return };
        let opts = Options::save(&name).title(i18n::t("plugin.notes.export.markdown")).filter(FileFilter::new("Markdown", &["md", "markdown"]));
        self.choose(cx, opts, ChooseFor::Export(md));
    }

    /// Asks for Markdown or text files to import (several at once, as in LiteAura).
    fn ask_import(&mut self, cx: &mut Cx<Self>) {
        self.flush(cx);
        let opts = Options::open(true).title(i18n::t("plugin.notes.action.import")).filter(FileFilter::new("Markdown", &["md", "markdown", "txt", "text"]));
        self.choose(cx, opts, ChooseFor::Import);
    }

    fn choose(&mut self, cx: &mut Cx<Self>, opts: Options, what: ChooseFor) {
        let mut fc = FileChooser::open(opts.start(documents()).dates(file_date));
        fc.layout(&self.text, self.w, self.h);
        self.popup = Popup::None;
        self.close_more(cx);
        self.fx.reset();
        self.chooser = Some((fc, what));
        cx.mark(self.id);
    }

    /// What the file chooser answered.
    fn chooser_event(&mut self, cx: &mut Cx<Self>, ev: ChooserEvent) {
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
                    ChooseFor::Export(md) => match paths.first().map(|p| (p, lite_core::paths::write_atomic(p, md.as_bytes()))) {
                        Some((p, Ok(()))) => self.toast(cx, i18n::tf("plugin.notes.toast.exported", &[("path", &tilde(p))]), false),
                        Some((_, Err(_))) => self.toast_key(cx, "plugin.notes.toast.exportFailed", true),
                        None => {}
                    },
                    ChooseFor::Import => self.import_files(cx, &paths),
                }
            }
        }
    }

    /// Makes a note of each file (`.md` or `.txt`, 2 MB at most), then opens the last one.
    fn import_files(&mut self, cx: &mut Cx<Self>, paths: &[std::path::PathBuf]) {
        let mut last = None;
        let mut done = 0;
        for p in paths {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let res = match std::fs::metadata(p) {
                Ok(m) if m.len() > 2 * 1024 * 1024 => Err(i18n::t("plugin.notes.toast.importTooLarge").to_string()),
                Ok(_) => std::fs::read(p)
                    .map_err(|e| e.to_string())
                    .and_then(|b| store::import_text(&self.db, USER, &name, &String::from_utf8_lossy(&b)).map_err(|e| e.to_string())),
                Err(e) => Err(e.to_string()),
            };
            match res {
                Ok(n) => {
                    last = Some(n.id);
                    done += 1;
                }
                Err(_) => {
                    let msg = format!("{name}: {}", i18n::t("plugin.notes.toast.importFailed"));
                    self.toast(cx, msg, true);
                }
            }
        }
        if done == 0 {
            return;
        }
        if self.view != ViewId::Notes {
            self.set_view(cx, ViewId::Notes);
        }
        self.load_list(cx);
        if let Some(id) = last {
            self.open_note(cx, &id);
        }
        self.toast(cx, i18n::tp("plugin.notes.toast.imported", done, &[("count", &done.to_string())]), false);
    }

    fn copy_md(&mut self, cx: &mut Cx<Self>, target: Option<String>) {
        let text = match self.other(target) {
            Some(id) => match store::get(&self.db, USER, &id) {
                Ok(Some(n)) => n.body,
                _ => return,
            },
            None => self.body.text(),
        };
        self.set_clipboard(text);
        self.toast_key(cx, "plugin.notes.toast.copied", false);
    }

    fn set_color(&mut self, cx: &mut Cx<Self>, i: usize) {
        let color = COLORS[i].0.to_string();
        self.popup = Popup::None;
        self.patch_current(cx, Patch { color: Some(color), ..Patch::default() }, None);
        cx.mark(self.id);
    }

    fn set_view(&mut self, cx: &mut Cx<Self>, v: ViewId) {
        self.flush(cx);
        self.view = v;
        self.tag = None;
        self.list_scroll.reset();
        self.panes.reset();
        self.load_list(cx);
    }

    /// What the tags control says: opens its menu, sets or clears the filter.
    fn tags_did(&mut self, cx: &mut Cx<Self>, took: Took) -> bool {
        if let Some(r) = took.mark {
            cx.mark_area(self.id, r);
        }
        match took.event {
            Some(TagEvent::Open) => {
                self.set_focus(cx, Focus::None);
                let at = self.more_rect();
                self.pinned.open(&self.text, (self.w, self.h), at, tag_groups(&self.tags), "");
                cx.mark(self.id);
            }
            Some(TagEvent::Apply(t)) => self.set_tag(cx, t.id.strip_prefix("tag:").map(str::to_string)),
            Some(TagEvent::Clear(t)) if t.id.starts_with(VIEW_TAG) => self.set_view(cx, ViewId::Notes),
            Some(TagEvent::Clear(_)) => self.set_tag(cx, None),
            Some(TagEvent::Changed) => self.relayout(cx),
            Some(TagEvent::Extra(..)) | None => {}
        }
        took.used
    }

    fn set_tag(&mut self, cx: &mut Cx<Self>, tag: Option<String>) {
        self.flush(cx);
        self.tag = tag;
        if self.tag.is_some() && self.view == ViewId::Trash {
            self.view = ViewId::Notes;
        }
        self.list_scroll.reset();
        self.panes.reset();
        self.load_list(cx);
    }

    /// Reads or writes the open note; with `keep` the next ones open like this too.
    fn set_mode(&mut self, cx: &mut Cx<Self>, read: bool, keep: bool) {
        if keep && read != self.opens_read {
            self.opens_read = read;
            let v = serde_json::json!({ "mode": if read { "read" } else { "write" } });
            let _ = lite_core::paths::write_atomic(&settings_path(), v.to_string().as_bytes());
        }
        if read == self.read_mode {
            return;
        }
        self.read_mode = read;
        self.preview_scroll.reset();
        if read && matches!(self.focus, Focus::Title | Focus::Body) {
            self.set_focus(cx, Focus::None);
        }
        self.relayout(cx);
        if !read {
            self.set_focus(cx, Focus::Body);
        }
    }

    /// Writes where the rendered text was pressed.
    fn write_at(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        let Some(p) = &self.preview else { return };
        let (ox, oy) = self.text_origin();
        let text = &self.text;
        let source = self.body.text();
        let at = md::source_at(&p.lines, &source, x - ox, y - oy, &md::PAGE, &mut |s: &str, size: f32, w: Weight| text.width(s, size, w));
        self.set_mode(cx, false, false);
        self.body.set_selection_offsets(at, at, &self.text);
        self.body.reveal(&self.text);
        cx.mark(self.id);
    }

    // ---------- Commands from other apps ----------

    /// `open <id>`, `new`, `show` and `refresh` (from the command line, the
    /// desktop widgets or another app).
    fn command(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg.split_once(' ') {
            Some(("open", id)) => self.open_id(cx, id.trim()),
            _ => match msg.trim() {
                "new" => self.new_note(cx),
                "refresh" => self.refresh(cx),
                "pins" => {
                    self.pinned.reload();
                    self.relayout(cx);
                }
                // The window is there already: nothing to raise it with.
                _ => {}
            },
        }
    }

    /// Shows note `id` in the view that holds it.
    fn open_id(&mut self, cx: &mut Cx<Self>, id: &str) {
        let Ok(Some(n)) = store::get(&self.db, USER, id) else {
            return self.toast_key(cx, "plugin.notes.toast.openFailed", true);
        };
        self.flush(cx);
        self.view = if n.trashed_at.is_some() {
            ViewId::Trash
        } else if n.archived {
            ViewId::Archive
        } else if self.view == ViewId::Pinned && n.pinned {
            ViewId::Pinned
        } else {
            ViewId::Notes
        };
        self.tag = None;
        self.search.set_text("", &self.text);
        self.search_at = None;
        self.load_list(cx);
        self.open_note(cx, id);
        self.panes.show(Pane::Note);
        self.reveal_row(id);
        self.relayout(cx);
    }

    /// The notes changed elsewhere (a ticked item in a desktop widget): read the
    /// list again, and the open note when it has no unsaved typing.
    fn refresh(&mut self, cx: &mut Cx<Self>) {
        self.load_list(cx);
        let Some(id) = self.cur_id() else { return };
        if self.dirty {
            return;
        }
        match store::get(&self.db, USER, &id) {
            Ok(Some(n)) => {
                let was_trashed = self.cur.as_ref().is_some_and(|c| c.trashed);
                if was_trashed != n.trashed_at.is_some() {
                    return self.set_current(cx, Some(&n));
                }
                if let Some(c) = self.cur.as_mut() {
                    let keep_id = c.id.clone();
                    *c = Cur::of(&n);
                    c.id = keep_id;
                }
                for (ta, value) in [(&mut self.title, &n.title), (&mut self.body, &n.body)] {
                    if ta.text() != *value {
                        let (a, b) = ta.selection_offsets();
                        let fix = |o: usize| {
                            let mut o = o.min(value.len());
                            while !value.is_char_boundary(o) {
                                o -= 1;
                            }
                            o
                        };
                        ta.apply(value, (fix(a), fix(b)), &self.text);
                        ta.take_damage();
                    }
                }
                self.refresh_meta();
                self.refresh_title_ph();
                self.relayout(cx);
            }
            Ok(None) => {
                self.panes.reset();
                self.set_current(cx, None);
            }
            Err(_) => {}
        }
    }

    // ---------- Formatting ----------

    fn format(&mut self, cx: &mut Cx<Self>, f: Fmt) {
        if self.cur.as_ref().is_none_or(|c| c.trashed) {
            return;
        }
        if self.read_mode {
            self.set_mode(cx, false, false);
        }
        let value = self.body.text();
        let (s, e) = self.body.selection_offsets();
        let sample = i18n::t("plugin.notes.format.sampleText");
        let next = match f {
            Fmt::Bold => edit::wrap_selection(&value, s, e, "**", "**", sample),
            Fmt::Italic => edit::wrap_selection(&value, s, e, "*", "*", sample),
            Fmt::Strike => edit::wrap_selection(&value, s, e, "~~", "~~", sample),
            Fmt::Code if value[s..e].contains('\n') => edit::wrap_selection(&value, s, e, "```\n", "\n```", ""),
            Fmt::Code => edit::wrap_selection(&value, s, e, "`", "`", "code"),
            Fmt::Link => {
                let sel = &value[s..e];
                let is_url = sel.starts_with("http://") || sel.starts_with("https://");
                let sample = i18n::t("plugin.notes.format.sampleLink");
                let (label, url) = if is_url { (sample, sel) } else { (if sel.is_empty() { sample } else { sel }, "https://") };
                let md = format!("[{label}]({url})");
                let v = format!("{}{}{}", &value[..s], md, &value[e..]);
                // Select what to type next: the address, or the text for an address.
                if is_url {
                    edit::Ed { value: v, start: s + 1, end: s + 1 + label.len() }
                } else {
                    edit::Ed { value: v, start: s + label.len() + 3, end: s + md.len() - 1 }
                }
            }
            Fmt::H2 => edit::toggle_line_prefix(&value, s, e, Prefix::H2),
            Fmt::Task => edit::toggle_line_prefix(&value, s, e, Prefix::Task),
            Fmt::Bullet => edit::toggle_line_prefix(&value, s, e, Prefix::Bullet),
            Fmt::Number => edit::toggle_line_prefix(&value, s, e, Prefix::Number),
            Fmt::Quote => edit::toggle_line_prefix(&value, s, e, Prefix::Quote),
        };
        self.apply_body(cx, next);
        self.set_focus(cx, Focus::Body);
    }

    fn apply_body(&mut self, cx: &mut Cx<Self>, e: edit::Ed) {
        self.body.apply(&e.value, (e.start, e.end), &self.text);
        self.after_body_change(cx);
    }

    fn after_body_change(&mut self, cx: &mut Cx<Self>) {
        if let Some(r) = self.body.take_damage() {
            cx.mark_area(self.id, r);
        }
        self.on_edit(cx);
    }

    /// Ticks or unticks the checklist item on source line `line` (a box of the
    /// rendered note).
    fn toggle_task(&mut self, cx: &mut Cx<Self>, line: u32) {
        if self.cur.as_ref().is_none_or(|c| c.trashed) {
            return;
        }
        let body = self.body.text();
        if let Some((a, b, s)) = edit::toggle_task_line(&body, line as usize, None) {
            let keep = self.body.selection_offsets();
            self.body.replace_range(a, b, s, &self.text);
            self.body.set_selection_offsets(keep.0, keep.1, &self.text);
            self.after_body_change(cx);
            // The rendered note follows at once.
            self.preview_at = None;
            self.ensure_preview();
            if let Some(r) = self.lay.preview {
                cx.mark_area(self.id, r);
            }
        }
    }

    // ---------- Preview ----------

    /// Lays the rendered note out again when the text or the width changed.
    fn ensure_preview(&mut self) {
        let Some(r) = self.lay.preview else {
            self.preview = None;
            return;
        };
        let key = (self.body.revision(), self.lay.text_w);
        if key != self.preview_key || self.preview.is_none() {
            self.preview_key = key;
            let doc = md::parse(&self.body.text());
            let text = &self.text;
            let mut m = |s: &str, size: f32, w: Weight| text.width(s, size, w);
            let (lines, height) = md::layout(&doc, self.lay.text_w.max(60.0), &md::PAGE, &mut m);
            self.preview = Some(Preview { lines, links: doc.links, tags: doc.tags, height });
        }
        let height = self.preview.as_ref().map_or(0.0, |p| p.height);
        self.preview_scroll.layout(self.lay.text.1 - r.1 + height + 40.0, r.3);
    }

    /// Whether the open note shows as a page to read (a deleted one always does).
    fn reading(&self) -> bool {
        self.lay.body.is_none()
    }

    /// How far the page is scrolled while reading; writing, its title stays.
    fn page_off(&self) -> f32 {
        if self.reading() {
            self.preview_scroll.offset()
        } else {
            0.0
        }
    }

    /// Where the first rendered line is now.
    fn text_origin(&self) -> (f32, f32) {
        let (x, y) = self.lay.text;
        (x, y - self.preview_scroll.offset())
    }

    fn is_barred(&self) -> bool {
        self.pane_live(Pane::Note) && self.cur.is_some() && self.reading() && top::scrolled(self.page_off())
    }

    /// Repaints the note after a scroll, and the top when its bar comes or goes.
    fn mark_scrolled(&mut self, cx: &mut Cx<Self>) {
        if let Some(r) = self.lay.preview {
            cx.mark_scroll(self.id, r, &self.preview_scroll);
        }
        let bar = self.is_barred();
        if std::mem::replace(&mut self.barred, bar) != bar {
            cx.mark_area(self.id, (0.0, 0.0, self.w, top::H));
        }
    }

    // ---------- Clipboard ----------

    fn set_clipboard(&mut self, text: String) {
        if let Some(c) = self.clip.as_mut() {
            c.set(text.clone());
        }
        self.clip_local = text;
    }

    fn paste(&mut self, cx: &mut Cx<Self>) {
        let target = self.focus;
        let got = match self.clip.as_mut() {
            Some(c) => c.request(),
            None => Some(self.clip_local.clone()),
        };
        match got {
            Some(t) => self.insert_into(cx, target, &t),
            None => self.paste_to = target,
        }
    }

    fn insert_into(&mut self, cx: &mut Cx<Self>, target: Focus, s: &str) {
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.paste(s);
            return self.chooser_event(cx, ev);
        }
        let ta = match target {
            Focus::Search => &mut self.search,
            Focus::Title => &mut self.title,
            Focus::Body => &mut self.body,
            Focus::None => return,
        };
        if ta.insert(s, &self.text) {
            if let Some(r) = ta.take_damage() {
                cx.mark_area(self.id, r);
            }
            self.changed(cx, target);
        }
    }

    // ---------- Focus ----------

    fn ta(&mut self, f: Focus) -> Option<&mut TextArea> {
        match f {
            Focus::Search => Some(&mut self.search),
            Focus::Title => Some(&mut self.title),
            Focus::Body => Some(&mut self.body),
            Focus::None => None,
        }
    }

    fn set_focus(&mut self, cx: &mut Cx<Self>, f: Focus) {
        if f == self.focus {
            return;
        }
        let id = self.id;
        let old = std::mem::replace(&mut self.focus, f);
        for (g, on) in [(old, false), (f, true)] {
            if let Some(ta) = self.ta(g) {
                ta.focused = on;
                cx.mark_area(id, inflate(ta.rect(), 3.0));
            }
        }
        if f == Focus::Title {
            self.preview_scroll.reset();
        }
        // The field of the search comes and goes, and the title is laid out at rest.
        if [old, f].iter().any(|f| matches!(f, Focus::Search | Focus::Title)) {
            self.relayout(cx);
        }
    }

    /// Shows the search's field and writes in it.
    fn find(&mut self, cx: &mut Cx<Self>) {
        self.panes.reset();
        self.set_focus(cx, Focus::Search);
        self.relayout(cx);
    }

    // ---------- Layout ----------

    fn layout(&mut self) {
        let (w, h) = (self.w, self.h);
        let mut l = Lay::default();
        if self.panes.is_stacked() {
            // Both panes at rest fill the window; the stack shows one at a time.
            l.list = (0.0, 0.0, w, h);
            l.note = self.cur.is_some().then_some(l.list);
        } else {
            l.list = (0.0, 0.0, parts::SIDE_W, h);
            l.note = Some((parts::SIDE_W, 0.0, w - parts::SIDE_W, h));
        }
        // The column: the search, the tags in use and the pinned ones, the notes.
        let mut y = parts::SIDE_TOP;
        let (x, room) = (l.list.0 + FIND_X, l.list.2 - 2.0 * FIND_X);
        if self.focus == Focus::Search || !self.search.is_empty() || self.counts[0] >= FIND_FROM {
            l.search = Some((x, y, room, FIND_H));
            y += FIND_H + 10.0;
        }
        let view = (self.view != ViewId::Notes).then(|| Tag::new(format!("{VIEW_TAG}{}", self.view.name()), self.view.label(), self.view.icon()));
        self.pinned.set_active(view.into_iter().chain(self.tag.iter().map(|t| note_tag(t))).collect());
        let row = self.pinned.row_h();
        self.pinned.place(&self.text, if row > 0.0 { (x, y, room, row) } else { R::default() });
        y += row;
        l.rows = (l.list.0, y, l.list.2, (h - y).max(0.0));
        self.list_scroll.layout(self.rows.len() as f32 * parts::ROW_TWO + 12.0, l.rows.3);
        if let (Some(n), Some(cur)) = (l.note, self.cur.as_ref()) {
            let narrow = w <= chrome::NARROW;
            let (pad, over) = if narrow { (22.0, 76.0) } else { (40.0, 86.0) };
            let write = !self.read_mode && !cur.trashed;
            let both = write && n.2 >= SIDE_BY_SIDE;
            let (x, all) = (n.0 + pad, n.2 - 2.0 * pad);
            let dw = if both { all } else { all.min(NOTE_W) };
            let size = parts::title_size(w);
            self.head.layout(&self.text, (x, n.1 + over, dw), size, self.title.line(0), "", 0);
            l.title = (x, n.1 + over, dw, self.head.h);
            l.meta = (x, l.title.1 + l.title.3 + META_GAP, dw, theme::line(META_H));
            let mut y = l.meta.1 + l.meta.3;
            if write {
                let f = (x - 7.0, y + 6.0, dw + 14.0, FMT_H);
                self.fmt_bar.layout(&self.text, &format_actions(), f, true);
                l.fmt = Some(f);
                y = f.1 + f.3 + 6.0;
            } else {
                y += BODY_GAP;
            }
            let bottom = n.1 + n.3;
            (l.text, l.text_w) = ((x, y), dw);
            if write {
                let bw = if both { ((dw - HALF_GAP) / 2.0).round() } else { dw };
                l.body = Some((x, y, bw, bottom - y));
                if both {
                    let px = x + bw + HALF_GAP;
                    l.preview = Some((px, y, bw, bottom - y));
                    (l.text, l.text_w) = ((px, y), bw);
                }
            } else {
                l.preview = Some(n);
            }
            if self.title.style.size != size || self.title.style.line_h != self.head.h {
                (self.title.style.size, self.title.style.line_h) = (size, self.head.h);
                self.title.relayout(&self.text);
            }
        }
        if l.fmt.is_none() {
            self.fmt_bar.layout(&self.text, &[], R::default(), true);
        }
        self.lay = l;
        let find = l.search.map(|r| field::search_parts(r, !self.search.is_empty()).field).unwrap_or_default();
        self.search.set_rect((find.0 + field::INSET, find.1 + 5.0, (find.2 - 2.0 * field::INSET).max(0.0), (find.3 - 10.0).max(0.0)), &self.text);
        self.title.set_rect(l.title, &self.text);
        self.body.set_rect(l.body.unwrap_or_default(), &self.text);
        self.ensure_preview();
        self.barred = self.is_barred();
        self.layout_top();
    }

    fn layout_top(&mut self) {
        let views = self.count_labels.clone();
        let fill = self.fill(&views);
        self.top.layout(&self.text, self.w, &fill);
    }

    /// What the top has: the open note's actions, the notebook's under More, a new note.
    fn fill<'a>(&self, views: &'a [String; 4]) -> Fill<'a, Hit> {
        let t = i18n::t;
        let covers = self.panes.is_stacked() && self.panes.top() == Pane::Note;
        let mut actions: Vec<Action<'a, Hit>> = Vec::with_capacity(16);
        if self.pane_live(Pane::Note) {
            actions.extend(note_actions_of(self.cur.as_ref(), self.read_mode));
        }
        if !covers {
            let act = |h, icon, label| Action::named(h, icon, label).in_menu();
            actions.push(act(Hit::Search, "ui/search", t("plugin.notes.search")));
            if !self.tags.is_empty() {
                actions.push(act(Hit::Tags, "ui/filter", t("plugin.notes.tags")).active(self.tag.is_some()));
            }
            actions.extend(ViewId::ALL.into_iter().zip(views).map(|(v, label)| act(Hit::View(v), v.icon(), label.as_str()).active(self.view == v)));
            if self.view == ViewId::Trash {
                actions.push(act(Hit::EmptyTrash, "ui/trash", t("plugin.notes.action.emptyTrash")).kind(ButtonKind::Danger).disabled(self.counts[3] == 0));
            }
            actions.push(act(Hit::Import, "ui/upload", t("plugin.notes.action.import")));
        }
        Fill {
            back: covers.then(|| (Hit::Back, t("lite.notes.back"))),
            actions,
            new: Some((Hit::New, "ui/plus", t("plugin.notes.action.new"))),
            ..Fill::default()
        }
    }

    /// Whether pane `p` takes input now: always while wide; stacked, only the top one.
    fn pane_live(&self, p: Pane) -> bool {
        !self.panes.is_stacked() || self.panes.top() == p
    }

    /// The top's More button: what is under it opens there.
    fn more_rect(&self) -> Option<R> {
        self.top.hits().find(|(_, h)| h.is_none()).map(|(r, _)| r)
    }

    fn menu_open(&self) -> bool {
        self.top.bar.menu_open() || self.fmt_bar.menu_open()
    }

    /// Opens or closes the More menu of bar `which`.
    fn toggle_more(&mut self, cx: &mut Cx<Self>, which: u8) {
        let bounds = (self.w, self.h);
        if which == FMT {
            self.top.bar.close_menu();
            self.fmt_bar.toggle_menu(&self.text, &format_actions(), bounds);
        } else {
            self.fmt_bar.close_menu();
            let views = self.count_labels.clone();
            let fill = self.fill(&views);
            self.top.toggle_menu(&self.text, &fill, bounds);
        }
        self.fx.reset();
        cx.mark(self.id);
    }

    /// Closes an open More menu; true when one was open.
    fn close_more(&mut self, cx: &mut Cx<Self>) -> bool {
        let closed = self.top.bar.close_menu().or(self.fmt_bar.close_menu()).is_some();
        if closed {
            self.fx.reset();
            cx.mark(self.id);
        }
        closed
    }

    /// The page wears the open note's colour.
    fn retint(&self, cx: &mut Cx<Self>) {
        let color = self.cur.as_ref().filter(|_| self.pane_live(Pane::Note)).and_then(|c| note_color(&c.color));
        cx.set_tint(self.id, Some(color.map_or(OWN, Tint::of_color)));
    }

    fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        self.retint(cx);
        self.fx.reset();
        cx.mark(self.id);
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        let from = if matches!(self.popup, Popup::None) && !self.menu_open() { 0 } else { self.modal_from.min(self.hits.len()) };
        self.hits[from..].iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn rect_of(&self, h: Hit) -> Option<R> {
        self.hits.iter().find(|(_, x)| *x == h).map(|(r, _)| *r)
    }

    // ---------- Painting ----------

    fn paint_all(&mut self, cv: &mut Canvas) {
        lite_ui::glass::fill_window(cv, c("palette.panel"));
        self.hits.clear();
        if self.panes.is_stacked() {
            let area = self.lay.list;
            match self.panes.frame(self.w) {
                Frame::Still(p) => self.paint_pane(cv, p),
                Frame::Slide { under, over, dx } => {
                    self.paint_pane(cv, under);
                    panes::edge(cv, area, dx);
                    cv.shifted(dx, 0.0, |cv| {
                        fill_rect(cv, area.0, area.1, area.2, area.3, c("palette.panel"));
                        self.paint_pane(cv, over);
                    });
                }
            }
        } else {
            self.paint_pane(cv, Pane::Note);
            self.paint_pane(cv, Pane::List);
        }
        self.paint_top(cv);
        self.modal_from = self.hits.len();
        self.paint_more(cv);
        self.paint_popup(cv);
        self.pinned.paint_menu(cv, &mut self.text);
        if let Some((fc, _)) = &mut self.chooser {
            fc.paint(cv, &mut self.text);
        }
        self.toast.paint(cv, &mut self.text);
    }

    fn paint_pane(&mut self, cv: &mut Canvas, p: Pane) {
        match p {
            Pane::List => self.paint_list(cv),
            Pane::Note => {
                if let Some(r) = self.lay.note {
                    self.paint_note(cv, r);
                }
            }
        }
    }

    fn paint_top(&mut self, cv: &mut Canvas) {
        let views = self.count_labels.clone();
        let fill = self.fill(&views);
        let Notes { top, hits, fx, text, title, title_ph, .. } = self;
        hits.extend(top.hits().map(|(r, h)| (r, h.unwrap_or(Hit::More(TOP)))));
        let title = if title.is_empty() { title_ph.as_str() } else { title.line(0) };
        top.paint(cv, text, &fill, Some(Mini { picture: None, title }), self.barred, |h| fx.get(h), fx.get(Hit::More(TOP)));
    }

    /// The open More menu, over everything.
    fn paint_more(&mut self, cv: &mut Canvas) {
        if self.top.bar.menu_open() {
            let views = self.count_labels.clone();
            let fill = self.fill(&views);
            let Notes { top, hits, fx, text, .. } = self;
            hits.extend(top.bar.menu_rows().map(|(r, i)| (r, Hit::MoreRow(TOP, i as u8))));
            top.paint_menu(cv, text, &fill, |i| fx.get(Hit::MoreRow(TOP, i as u8)));
        }
        if self.fmt_bar.menu_open() {
            let Notes { fmt_bar, hits, fx, text, .. } = self;
            hits.extend(fmt_bar.menu_rows().map(|(r, i)| (r, Hit::MoreRow(FMT, i as u8))));
            fmt_bar.paint_menu(cv, text, &format_actions(), |i| fx.get(Hit::MoreRow(FMT, i as u8)));
        }
    }

    /// The column of the notes.
    fn paint_list(&mut self, cv: &mut Canvas) {
        let l = self.lay.list;
        if self.panes.is_stacked() {
            still_tone(cv, (l.0, l.1, l.2, 190.0));
        } else {
            parts::side_ground(cv, l);
        }
        if let Some(s) = self.lay.search {
            self.paint_search(cv, s);
        }
        self.pinned.paint_row(cv, &mut self.text);
        let area = self.lay.rows;
        if self.rows.is_empty() {
            let (title, body) = if !self.search.is_blank() || self.tag.is_some() {
                ("plugin.notes.empty.noMatch", "plugin.notes.empty.noMatchBody")
            } else {
                match self.view {
                    ViewId::Archive => ("plugin.notes.empty.archive", "plugin.notes.empty.archiveBody"),
                    ViewId::Trash => ("plugin.notes.empty.trash", "plugin.notes.empty.trashBody"),
                    _ => ("plugin.notes.empty.notes", "plugin.notes.empty.notesBody"),
                }
            };
            self.empty.paint_in(cv, &mut self.text, area, self.view.icon(), i18n::t(title), i18n::t(body));
            return;
        }
        self.list_scroll.pane(cv, area);
        let off = self.list_scroll.offset();
        let first = (off / parts::ROW_TWO) as usize;
        let row = |i: usize| (area.0 + parts::SIDE_PAD, area.1 + i as f32 * parts::ROW_TWO - off, area.2 - 2.0 * parts::SIDE_PAD, parts::ROW_TWO);
        // Row hits, for the rows on screen.
        for i in first..self.rows.len() {
            let r = row(i);
            if r.1 > area.1 + area.3 {
                break;
            }
            let top = r.1.max(area.1);
            let bottom = (r.1 + r.3).min(area.1 + area.3);
            if bottom > top {
                self.hits.push(((r.0, top, r.2, bottom - top), Hit::Row(i as u16)));
            }
        }
        let cur = self.cur.as_ref().and_then(|c| c.id.as_deref());
        let (mark, muted) = (c("notes.mark"), c("palette.muted"));
        let trash = self.view == ViewId::Trash;
        let Notes { rows, text, fx, .. } = self;
        let mut draw = |cv: &mut Canvas| {
            for (i, rw) in rows.iter().enumerate().skip(first) {
                let r = row(i);
                if r.1 > area.1 + area.3 {
                    break;
                }
                if !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let on = cur == Some(rw.id.as_str());
                data::row_ground(cv, r, on, fx.get(Hit::Row(i as u16)));
                fill_rrect(cv, r.0 + BAR.0, r.1 + BAR.1, BAR.2, BAR.3, theme::current().round(BAR.2 / 2.0).min(BAR.2 / 2.0), bar_color(&rw.color));
                let x = r.0 + ROW_TEXT;
                let mut room = r.2 - ROW_TEXT - parts::ROW_PAD;
                if rw.pinned && !trash {
                    room -= 18.0;
                    uicons::pin(cv, r.0 + r.2 - parts::ROW_PAD - 6.0, r.1 + r.3 / 2.0, 14.0, muted);
                }
                let line = theme::line(20.3);
                let y = r.1 + r.3 / 2.0;
                for &(a, b) in &rw.marks {
                    let hx = x + text.width(&rw.small[..a], parts::SMALL, Weight::Regular);
                    let hw = text.width(&rw.small[a..b], parts::SMALL, Weight::Regular).min(x + room - hx);
                    if hw > 0.0 {
                        fill_rrect(cv, hx - 1.0, y + 2.0, hw + 2.0, line - 4.0, 4.0, mark);
                    }
                }
                parts::row_text(cv, text, r, x, room, &rw.title, &rw.small, on);
            }
        };
        if clip_within(cv, area) {
            draw(cv);
        } else {
            clipped(cv, area, draw);
        }
        self.list_scroll.paint_bar(cv, area);
    }

    /// The search in the column.
    fn paint_search(&mut self, cv: &mut Canvas, s: R) {
        let clear = field::search_parts(s, !self.search.is_empty()).clear;
        if let Some(r) = clear {
            self.hits.push((r, Hit::SearchClear));
        }
        if !cv.visible(s.0 - 2.0, s.1 - 2.0, s.2 + 4.0, s.3 + 4.0) {
            return;
        }
        let focus = self.focus == Focus::Search;
        let hint = i18n::t("plugin.notes.search");
        access::add(cv, s, || access::Info::new(access::Role::Field, hint).on(focus));
        field::search_ground(cv, s, focus && !access::elsewhere(), 0.0);
        {
            let _parts = access::quiet(cv);
            let hint = if self.search.is_empty() { self.text.fit(hint, 13.5, Weight::Regular, self.search.rect().2) } else { String::new() };
            self.search.paint(cv, &mut self.text, &hint);
        }
        if let Some(r) = clear {
            IconButton::new("ui/close").size(16.0).color(c("palette.muted")).paint(cv, r, self.fx.get(Hit::SearchClear));
        }
    }

    fn paint_note(&mut self, cv: &mut Canvas, n: R) {
        // The tone goes with the page; under a note that is written it stays.
        if self.reading() {
            tone_down(cv, (n.0, n.1 - self.page_off(), n.2, TONE_H));
        } else {
            still_tone(cv, (n.0, n.1, n.2, TONE_H));
        }
        if self.cur.is_none() {
            let area = (n.0, n.1 + top::H, n.2, n.3 - top::H);
            self.empty_note.paint_in(cv, &mut self.text, area, "ui/pencil", i18n::t("plugin.notes.empty.noNote"), i18n::t("plugin.notes.empty.noNoteBody"));
            return;
        }
        let dy = -self.page_off();
        // The title as every page has it; written, in its field.
        if self.focus == Focus::Title || self.title.is_empty() {
            let at = self.lay.title;
            cv.shifted(0.0, dy, |cv| {
                if cv.visible(at.0, at.1, at.2, at.3) {
                    self.title.paint(cv, &mut self.text, &self.title_ph);
                }
            });
        } else {
            self.head.paint(cv, &mut self.text, dy);
        }
        self.paint_meta(cv, dy);
        if let Some(f) = self.lay.fmt {
            let Notes { fmt_bar, text, fx, hits, .. } = self;
            hits.extend(fmt_bar.hits().map(|(r, h)| (r, h.unwrap_or(Hit::More(FMT)))));
            if cv.visible(f.0, f.1, f.2, f.3) {
                fmt_bar.paint(cv, text, &format_actions(), |h| fx.get(h), fx.get(Hit::More(FMT)));
            }
        }
        if self.lay.body.is_some() {
            self.body.paint(cv, &mut self.text, i18n::t("plugin.notes.editor.placeholder"));
        }
        if let Some(p) = self.lay.preview {
            self.paint_preview(cv, p);
        }
    }

    /// When the note changed and its tags; while it is written, whether it is saved.
    fn paint_meta(&mut self, cv: &mut Canvas, dy: f32) {
        let m = self.lay.meta;
        let y = m.1 + dy;
        if !cv.visible(m.0, y, m.2, m.3) {
            return;
        }
        let muted = c("palette.muted");
        let (status, ink) = match self.status {
            Status::Saved if !self.reading() => (i18n::t("plugin.notes.status.saved"), muted),
            Status::Error => (i18n::t("plugin.notes.status.error"), c("palette.danger")),
            _ => ("", muted),
        };
        let base = baseline(y, m.3, parts::SMALL);
        let kept = if status.is_empty() { 0.0 } else { self.text.width(status, parts::SMALL, Weight::Regular) + 16.0 };
        let s = self.text.fit(&self.meta, parts::SMALL, Weight::Regular, (m.2 - kept).max(0.0));
        let end = self.text.draw(cv, &s, m.0, base, parts::SMALL, Weight::Regular, muted);
        if !status.is_empty() {
            let mut x = m.0;
            if !s.is_empty() {
                x = self.text.draw(cv, " · ", end, base, parts::SMALL, Weight::Regular, muted);
            }
            self.text.draw(cv, status, x, base, parts::SMALL, Weight::Regular, ink);
        }
    }

    fn paint_preview(&mut self, cv: &mut Canvas, r: R) {
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        self.preview_scroll.pane(cv, r);
        let at = self.text_origin();
        let maxw = self.lay.text_w.max(60.0);
        let Notes { preview, text, .. } = self;
        let Some(p) = preview.as_ref() else { return };
        let mut draw = |cv: &mut Canvas| {
            if p.lines.is_empty() {
                text.draw(cv, i18n::t("plugin.notes.editor.emptyPreview"), at.0, baseline(at.1, theme::line(md::PAGE.lh), md::PAGE.size), md::PAGE.size, Weight::Regular, c("palette.muted"));
            } else {
                md::paint(cv, text, &p.lines, at, r, maxw, &md::Colors::current(), &md::PAGE);
            }
        };
        if clip_within(cv, r) {
            draw(cv);
        } else {
            clipped(cv, r, draw);
        }
        self.preview_scroll.paint_bar(cv, r);
    }

    /// What the rendered note has at window point (x, y).
    fn preview_hit(&self, x: f32, y: f32) -> Option<PreviewHit> {
        let r = self.lay.preview?;
        let p = self.preview.as_ref()?;
        if !inside(r, x, y) {
            return None;
        }
        let (ox, oy) = self.text_origin();
        match md::hit(&p.lines, x - ox, y - oy, &md::PAGE)? {
            md::Hit::Task(line) => Some(PreviewHit::Task(line)),
            md::Hit::Link(l) => p.links.get(l as usize).map(|u| PreviewHit::Link(u.clone())),
            md::Hit::Tag(t) => p.tags.get(t as usize).map(|t| PreviewHit::Tag(t.clone())),
        }
    }

    fn paint_popup(&mut self, cv: &mut Canvas) {
        let Notes { popup, hits, fx, text, cur, .. } = self;
        match popup {
            Popup::None => {}
            Popup::Color(anchor) => {
                let (cols, size, gap) = (5usize, 28.0, 8.0);
                let pw = cols as f32 * size + (cols - 1) as f32 * gap + 24.0;
                let ph = 2.0 * size + gap + 24.0;
                let x = (anchor.0 + anchor.2 - pw).clamp(8.0, self.w - pw - 8.0).round();
                let r = (x, anchor.1 + anchor.3 + 4.0, pw, ph);
                widgets::card(cv, r, 14.0, c("control.menu"));
                let cur = cur.as_ref().map_or("", |n| n.color.as_str());
                for (i, (name, rgb)) in COLORS.iter().enumerate() {
                    let (col, row) = (i % cols, i / cols);
                    let sr = (r.0 + 12.0 + col as f32 * (size + gap), r.1 + 12.0 + row as f32 * (size + gap), size, size);
                    hits.push((sr, Hit::Swatch(i as u8)));
                    let color = (!name.is_empty()).then(|| rgba(rgb.0, rgb.1, rgb.2, 1.0));
                    lite_ui::swatches::dot(cv, sr, color, *name == cur, fx.get(Hit::Swatch(i as u8)));
                }
            }
            Popup::Menu { menu, .. } => menu.paint(cv, text),
            Popup::Confirm { ask, .. } => {
                hits.push((ask.cancel_r, Hit::ConfirmCancel));
                hits.push((ask.ok_r, Hit::ConfirmOk));
                ask.paint(cv, text, (0.0, 0.0, self.w, self.h), [fx.get(Hit::ConfirmCancel), fx.get(Hit::ConfirmOk)]);
            }
        }
    }

    // ---------- Input ----------

    /// The right-click menu of a row.
    fn row_menu(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(row) = self.rows.get(i) else { return };
        let item = |act: Act, icon: &'static str, key: &str| {
            let id = Act::ALL.iter().position(|a| *a == act).unwrap_or(0) as u32;
            menu::Entry::Item(menu::Item { danger: matches!(act, Act::Delete | Act::Purge), ..menu::Item::new(id, i18n::t(key), icon) })
        };
        let entries = if self.view == ViewId::Trash {
            vec![item(Act::Restore, "ui/undo", "plugin.notes.action.restore"), item(Act::Purge, "ui/trash", "plugin.notes.action.purge")]
        } else {
            vec![
                item(Act::Pin, "ui/pin", if row.pinned { "plugin.notes.action.unpin" } else { "plugin.notes.action.pin" }),
                item(Act::Archive, "ui/archive", if row.archived { "plugin.notes.action.unarchive" } else { "plugin.notes.action.archive" }),
                item(Act::ExportMd, "ui/download", "plugin.notes.export.markdown"),
                item(Act::CopyMd, "ui/copy", "plugin.notes.export.copy"),
                menu::Entry::Separator,
                item(Act::Delete, "ui/trash", "plugin.notes.action.delete"),
            ]
        };
        let (x, y) = self.pointer;
        let menu = ContextMenu::at(&self.text, entries, x, y, (self.w, self.h));
        self.popup = Popup::Menu { menu, target: row.id.clone() };
        self.fx.reset();
        cx.mark(self.id);
    }

    /// What was chosen in the right-click menu.
    fn menu_chose(&mut self, cx: &mut Cx<Self>, id: u32) {
        cx.mark(self.id);
        if let Popup::Menu { target, .. } = std::mem::replace(&mut self.popup, Popup::None) {
            if let Some(act) = Act::ALL.get(id as usize) {
                self.menu_act(cx, *act, Some(target));
            }
        }
    }

    fn menu_act(&mut self, cx: &mut Cx<Self>, act: Act, target: Option<String>) {
        match act {
            Act::ExportMd => self.export_md(cx, target),
            Act::CopyMd => self.copy_md(cx, target),
            Act::Pin => self.toggle_pin(cx, target),
            Act::Archive => self.toggle_archive(cx, target),
            Act::Delete => self.trash_note(cx, target),
            Act::Restore => self.restore_note(cx, target),
            Act::Purge => self.ask_purge(cx, target),
        }
    }

    fn quit(&mut self, cx: &mut Cx<Self>) {
        self.flush(cx);
        let id = self.cur_id();
        self.drop_if_empty(id);
        cx.quit();
    }

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        match hit {
            Hit::New => self.new_note(cx),
            Hit::Import => self.ask_import(cx),
            Hit::Search => self.find(cx),
            Hit::Tags => {
                self.tags_did(cx, Took { used: true, event: Some(TagEvent::Open), mark: None });
            }
            Hit::SearchClear => {
                self.search.set_text("", &self.text);
                self.search_at = None;
                self.load_list(cx);
                self.set_focus(cx, Focus::Search);
            }
            Hit::View(v) => self.set_view(cx, v),
            Hit::Row(i) => {
                if let Some(id) = self.rows.get(i as usize).map(|r| r.id.clone()) {
                    self.set_focus(cx, Focus::None);
                    self.open_note(cx, &id);
                }
            }
            Hit::EmptyTrash => {
                if self.counts[3] > 0 {
                    self.ask(cx, i18n::t("plugin.notes.confirm.emptyTrash").to_string(), "plugin.notes.action.emptyTrash", Confirm::EmptyTrash);
                }
            }
            Hit::Back => {
                self.flush(cx);
                let id = self.cur_id();
                self.panes.back();
                self.set_focus(cx, Focus::None);
                self.drop_if_empty(id);
                self.load_list(cx);
            }
            Hit::Mode(read) => self.set_mode(cx, read, true),
            Hit::Pin => self.toggle_pin(cx, None),
            Hit::Color => {
                if let Some(r) = self.top.rect_of(Hit::Color).or(self.more_rect()) {
                    self.popup = Popup::Color(r);
                    self.fx.reset();
                    cx.mark(self.id);
                }
            }
            Hit::Archive => self.toggle_archive(cx, None),
            Hit::ExportMd => self.export_md(cx, None),
            Hit::CopyMd => self.copy_md(cx, None),
            Hit::Delete => self.trash_note(cx, None),
            Hit::Restore => self.restore_note(cx, None),
            Hit::Purge => self.ask_purge(cx, None),
            Hit::Format(f) => self.format(cx, f),
            Hit::Swatch(i) => self.set_color(cx, i as usize),
            Hit::ConfirmOk => {
                let popup = std::mem::replace(&mut self.popup, Popup::None);
                cx.mark(self.id);
                if let Popup::Confirm { act, .. } = popup {
                    match act {
                        Confirm::Purge(id) => self.purge_note(cx, &id),
                        Confirm::EmptyTrash => self.empty_trash(cx),
                    }
                }
            }
            Hit::ConfirmCancel => {
                self.popup = Popup::None;
                cx.mark(self.id);
            }
            Hit::More(which) => self.toggle_more(cx, which),
            Hit::MoreRow(which, i) => {
                let act = if which == FMT {
                    self.fmt_bar.menu_action(&format_actions(), i as usize)
                } else {
                    let views = self.count_labels.clone();
                    self.top.menu_action(&self.fill(&views), i as usize)
                };
                self.close_more(cx);
                if let Some(h) = act {
                    self.press(cx, h);
                }
            }
        }
    }

    /// Opens the previous or next note of the list (`d` = 0: the open one or the first).
    fn step_row(&mut self, cx: &mut Cx<Self>, d: i32) {
        if self.rows.is_empty() {
            return;
        }
        let at = self.rows.iter().position(|r| self.is_current(&r.id));
        let i = match at {
            Some(i) => (i as i32 + d).clamp(0, self.rows.len() as i32 - 1) as usize,
            None => 0,
        };
        let id = self.rows[i].id.clone();
        self.open_note(cx, &id);
        if self.reveal_row(&id) {
            cx.mark_area(self.id, self.lay.list);
        }
    }

    /// Scrolls the column to note `id`; whether it moved.
    fn reveal_row(&mut self, id: &str) -> bool {
        let Some(i) = self.rows.iter().position(|r| r.id == id) else { return false };
        let y = i as f32 * parts::ROW_TWO;
        self.list_scroll.reveal(y, y + parts::ROW_TWO)
    }

    /// A key for the body: list and formatting keys first, then the editor.
    fn body_key(&mut self, cx: &mut Cx<Self>, k: Key) {
        let ro = self.body.read_only;
        let letter = k.letter.map(|c| c.to_ascii_lowercase());
        if k.ctrl && !k.alt && !ro {
            let f = match letter {
                Some('b') => Some(Fmt::Bold),
                Some('i') => Some(Fmt::Italic),
                Some('k') => Some(Fmt::Link),
                Some('x') if k.shift => Some(Fmt::Strike),
                _ if k.code == keys::code::ENTER => Some(Fmt::Task),
                _ => None,
            };
            if let Some(f) = f {
                return self.format(cx, f);
            }
        }
        if !ro && !k.ctrl && !k.alt && !k.shift && k.code == keys::code::ENTER {
            let (s, e) = self.body.selection_offsets();
            if let Some(next) = edit::continue_list(&self.body.text(), s, e) {
                return self.apply_body(cx, next);
            }
        }
        if !ro && !k.ctrl && k.code == keys::code::TAB {
            let (s, e) = self.body.selection_offsets();
            match edit::indent_lines(&self.body.text(), s, e, k.shift) {
                Some(next) => self.apply_body(cx, next),
                None if !k.shift => {
                    self.body.insert("  ", &self.text);
                    self.after_body_change(cx);
                }
                None => {}
            }
            return;
        }
        if k.code == keys::code::ESC {
            // Back to the page it was written from.
            return if self.opens_read { self.set_mode(cx, true, false) } else { self.set_focus(cx, Focus::None) };
        }
        let ev = self.body.key(k, &self.text);
        self.ta_event(cx, Focus::Body, ev);
    }

    /// Acts on what an editor answered to a key.
    fn ta_event(&mut self, cx: &mut Cx<Self>, f: Focus, ev: TaEvent) {
        let id = self.id;
        if let Some(r) = self.ta(f).and_then(|ta| ta.take_damage()) {
            cx.mark_area(id, r);
        }
        match ev {
            TaEvent::Changed => self.changed(cx, f),
            TaEvent::Cut(t) => {
                self.set_clipboard(t);
                self.changed(cx, f);
            }
            TaEvent::Copy(t) => self.set_clipboard(t),
            TaEvent::Paste => self.paste(cx),
            TaEvent::Moved | TaEvent::Submit | TaEvent::Ignored => {}
        }
    }

    fn changed(&mut self, cx: &mut Cx<Self>, f: Focus) {
        match f {
            Focus::Search => {
                self.search_at = Some(Instant::now() + SEARCH_DELAY);
                // The clear button comes and goes.
                self.relayout(cx);
            }
            Focus::Title | Focus::Body => self.on_edit(cx),
            Focus::None => {}
        }
    }

    fn editor_mut(&mut self, f: Focus) -> &mut TextArea {
        match f {
            Focus::Search => &mut self.search,
            Focus::Title => &mut self.title,
            _ => &mut self.body,
        }
    }
}

impl Notes {
    /// The top bar's window menu: the views, New and Import, then
    /// the open note's actions.
    fn menu_list(&self) -> Vec<(Hit, chrome::MenuEntry)> {
        let mut v: Vec<(Hit, chrome::MenuEntry)> = ViewId::ALL
            .into_iter()
            .map(|id| (Hit::View(id), chrome::MenuEntry::section(0, id.label(), None, self.view == id && self.tag.is_none())))
            .collect();
        v.push((Hit::New, chrome::MenuEntry::action(0, i18n::t("plugin.notes.action.new"), Some("ui/plus"))));
        v.push((Hit::Import, chrome::MenuEntry::action(0, i18n::t("plugin.notes.action.import"), Some("ui/upload"))));
        v.push((Hit::Search, chrome::MenuEntry::action(0, i18n::t("plugin.notes.search"), Some("ui/search"))));
        if self.view == ViewId::Trash {
            v.push((Hit::EmptyTrash, chrome::MenuEntry::action(0, i18n::t("plugin.notes.action.emptyTrash"), Some("ui/trash")).disabled(self.counts[3] == 0)));
        }
        v.extend(chrome::from_actions(&note_actions_of(self.cur.as_ref(), self.read_mode)));
        // The formatting row, while a note can be written.
        if self.cur.as_ref().is_some_and(|c| !c.trashed) {
            v.extend(chrome::from_actions(&format_actions()));
        }
        use chrome::{Spot, Title};
        chrome::arrange(v, |h| match h {
            Hit::View(_) => Spot::new(Title::View),
            Hit::New => Spot::new(Title::File).keys("Ctrl+N"),
            Hit::Import => Spot::new(Title::File).line(),
            Hit::ExportMd | Hit::CopyMd => Spot::new(Title::File),
            Hit::Mode(_) => Spot::new(Title::View).line(),
            Hit::Search => Spot::new(Title::Edit).keys("Ctrl+F"),
            Hit::Delete | Hit::Purge | Hit::EmptyTrash => Spot::new(Title::Edit).line(),
            Hit::Format(f) => {
                let s = Spot::new(Title::Format);
                match f {
                    Fmt::Bold => s.keys("Ctrl+B"),
                    Fmt::Italic => s.keys("Ctrl+I"),
                    Fmt::Strike => s.keys("Ctrl+Shift+X"),
                    Fmt::Link => s.keys("Ctrl+K").line(),
                    Fmt::Task => s.keys("Ctrl+Enter").line(),
                    _ => s,
                }
            }
            _ => Spot::new(Title::Edit),
        })
    }
}

/// The view that shows, when it is not the notes, is a tag over the rows like the others:
/// its cross goes back.
const VIEW_TAG: &str = "view:";

fn note_tag(t: &str) -> Tag {
    Tag::new(format!("tag:{t}"), format!("#{t}"), "")
}

/// The menu of the tags button.
pub fn tag_groups(tags: &[String]) -> Vec<TagGroup> {
    vec![TagGroup::new("", tags.iter().map(|t| note_tag(t)).collect())]
}

impl App for Notes {
    fn window_menu(&self, _id: Id) -> Vec<chrome::MenuEntry> {
        chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        if let Some(hit) = chrome::pick(self.menu_list(), action) {
            self.press(cx, hit);
            cx.mark(self.id);
        }
    }

    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.hits);
    }

    /// Tab goes from the title to the text and indents there; F6 goes to the buttons.
    fn own_key(&self, _id: Id, k: &Key) -> bool {
        k.code == lite_ui::keys::code::TAB && matches!(self.popup, Popup::None) && self.chooser.is_none() && ((self.focus == Focus::Title && !k.shift) || (self.focus == Focus::Body && !self.body.read_only))
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn configured(&mut self, cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        let first = self.w < 1.0;
        self.w = w as f32;
        self.h = h as f32;
        self.panes.resize(self.w);
        self.close_more(cx);
        // Where there is room beside the list, its first note is there from the start.
        if first && !self.panes.is_stacked() && self.cur.is_none() {
            let note = self.rows.first().and_then(|r| store::get(&self.db, USER, &r.id).ok().flatten());
            if note.is_some() {
                self.set_current(cx, note.as_ref());
            }
        }
        self.relayout(cx);
        self.toast.place(&self.text, self.w, self.h);
        match &mut self.popup {
            Popup::Confirm { ask, .. } => ask.layout(&self.text, self.w, self.h),
            p => *p = Popup::None,
        }
        self.pinned.resize((self.w, self.h));
        if let Some((fc, _)) = &mut self.chooser {
            fc.layout(&self.text, self.w, self.h);
        }
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        self.quit(cx);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.pointer(&self.text, ev, cx.modifiers());
            return self.chooser_event(cx, ev);
        }
        if let Pointer::Enter { x, y } | Pointer::Motion { x, y } = ev {
            self.pointer = (x, y);
        }
        let free = matches!(self.popup, Popup::None) && !self.menu_open() && !self.panes.running() && self.drag == Focus::None;
        if self.pinned.is_open() || free {
            // The row belongs to the list: not there while a note covers it.
            self.pinned.view = if self.pane_live(Pane::List) { R::default() } else { (0.0, 0.0, 1.0, 1.0) };
            let took = self.pinned.pointer(&self.text, ev, Some(self.pointer), (self.w, self.h));
            if self.tags_did(cx, took) {
                return;
            }
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if self.drag != Focus::None {
                    let f = self.drag;
                    let Notes { search, title, body, text, .. } = self;
                    let ta = match f {
                        Focus::Search => search,
                        Focus::Title => title,
                        _ => body,
                    };
                    if ta.drag(x, y, text) {
                        if let Some(r) = ta.take_damage() {
                            cx.mark_area(id, r);
                        }
                    }
                    return;
                }
                if let Popup::Menu { menu, .. } = &mut self.popup {
                    if menu.pointer(&self.text, x, y) {
                        cx.mark_area(id, inflate(menu.area(), 14.0));
                    }
                    return;
                }
                let h = self.hit_at(x, y);
                self.fx.hover(h);
            }
            Pointer::Leave => {
                self.fx.hover(None);
            }
            Pointer::Release { button: BTN_LEFT, .. } => {
                if self.drag != Focus::None {
                    let f = std::mem::replace(&mut self.drag, Focus::None);
                    self.editor_mut(f).release();
                }
            }
            Pointer::Press { button, x, y } if button == BTN_LEFT || button == BTN_RIGHT => {
                self.pointer = (x, y);
                // A press during a slide ends it; the panes at rest take the next one.
                if self.panes.running() {
                    self.panes.settle();
                    cx.mark(id);
                    return;
                }
                if self.menu_open() {
                    match self.hit_at(x, y) {
                        Some(h @ Hit::MoreRow(..)) if button == BTN_LEFT => self.press(cx, h),
                        _ => {
                            self.close_more(cx);
                        }
                    }
                    return;
                }
                if let Popup::Menu { menu, .. } = &mut self.popup {
                    match menu.click(&self.text, x, y) {
                        Click::Item(i) => self.menu_chose(cx, i),
                        Click::Inside => {}
                        Click::Outside => {
                            self.popup = Popup::None;
                            cx.mark(id);
                        }
                    }
                    return;
                }
                if !matches!(self.popup, Popup::None) {
                    match self.hit_at(x, y) {
                        Some(h @ (Hit::Swatch(_) | Hit::ConfirmOk | Hit::ConfirmCancel)) if button == BTN_LEFT => self.press(cx, h),
                        _ => {
                            self.popup = Popup::None;
                            cx.mark(id);
                        }
                    }
                    return;
                }
                if button == BTN_RIGHT {
                    if let Some(Hit::Row(i)) = self.hit_at(x, y) {
                        self.row_menu(cx, i as usize);
                    }
                    return;
                }
                let note_open = self.cur.is_some() && self.lay.note.is_some() && self.pane_live(Pane::Note);
                let off = self.page_off();
                let t = self.lay.title;
                // The editors take the presses inside them.
                let editors = [
                    (Focus::Search, self.lay.search.unwrap_or_default(), self.pane_live(Pane::List)),
                    (Focus::Title, (t.0, t.1 - off, t.2, t.3), note_open),
                    (Focus::Body, self.lay.body.unwrap_or_default(), note_open),
                ];
                let hit = self.hit_at(x, y);
                if let Some(&(f, _, _)) = editors.iter().find(|(_, r, ok)| *ok && r.2 > 0.0 && inside(*r, x, y)) {
                    if hit.is_none() {
                        self.set_focus(cx, f);
                        let Notes { search, title, body, text, .. } = self;
                        let ta = match f {
                            Focus::Search => search,
                            Focus::Title => title,
                            _ => body,
                        };
                        // The page went back to its top for the title.
                        let y = if f == Focus::Title { y + off } else { y };
                        ta.press(x, y, false, text);
                        if let Some(r) = ta.take_damage() {
                            cx.mark_area(id, r);
                        }
                        self.drag = f;
                        return;
                    }
                }
                if hit.is_none() && note_open {
                    match self.preview_hit(x, y) {
                        Some(PreviewHit::Task(line)) => return self.toggle_task(cx, line),
                        Some(PreviewHit::Link(url)) => return open_link(&url),
                        Some(PreviewHit::Tag(t)) => return self.set_tag(cx, Some(t)),
                        None => {}
                    }
                    let (ox, oy) = self.text_origin();
                    let trashed = self.cur.as_ref().is_some_and(|c| c.trashed);
                    if self.reading() && !trashed && y >= oy.max(top::H) && x >= ox && x <= ox + self.lay.text_w {
                        return self.write_at(cx, x, y);
                    }
                }
                match hit {
                    Some(h) => self.press(cx, h),
                    // The top stands for a title bar: dragging it moves the window.
                    None if y < top::H => cx.begin_move(id),
                    None if self.focus == Focus::Search => self.set_focus(cx, Focus::None),
                    None => {}
                }
            }
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                if let Popup::Menu { menu, .. } = &mut self.popup {
                    if menu.scroll(x, y, dy) {
                        cx.mark_area(id, inflate(menu.area(), 14.0));
                    }
                    return;
                }
                if self.menu_open() {
                    if self.top.bar.scroll_menu(dy) || self.fmt_bar.scroll_menu(dy) {
                        cx.mark(id);
                    }
                    return;
                }
                if !matches!(self.popup, Popup::None) {
                    return;
                }
                if inside(self.lay.list, x, y) && self.pane_live(Pane::List) {
                    if self.list_scroll.by(dy) {
                        cx.mark_scroll(id, self.lay.rows, &self.list_scroll);
                    }
                    return;
                }
                if !self.pane_live(Pane::Note) || self.cur.is_none() {
                    return;
                }
                if let Some(b) = self.lay.body.filter(|r| inside(*r, x, y)) {
                    if self.body.scroll_by(dy) {
                        cx.mark_area(id, b);
                    }
                } else if self.lay.preview.is_some_and(|r| inside(r, x, y)) && self.preview_scroll.by(dy) {
                    if self.reading() && self.focus == Focus::Title {
                        self.set_focus(cx, Focus::None);
                    }
                    self.mark_scrolled(cx);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if let Some((fc, _)) = &mut self.chooser {
            if k.ctrl && k.letter.map(|c| c.to_ascii_lowercase()) == Some('v') {
                return self.paste(cx);
            }
            let ev = fc.key(k);
            return self.chooser_event(cx, ev);
        }
        if let Some(took) = self.pinned.key(k) {
            self.tags_did(cx, took);
            return;
        }
        // Escape closes what is on top first: a menu, a popup, then a pane.
        if k.code == keys::code::ESC && self.close_more(cx) {
            return;
        }
        if let Popup::Menu { menu, .. } = &mut self.popup {
            match menu.key(&self.text, &k) {
                Nav::Item(i) => self.menu_chose(cx, i),
                Nav::Moved => cx.mark(self.id),
                Nav::Close => {
                    self.popup = Popup::None;
                    cx.mark(self.id);
                }
                Nav::Before | Nav::After | Nav::None => {}
            }
            return;
        }
        if !matches!(self.popup, Popup::None) {
            match k.code {
                keys::code::ESC => {
                    self.popup = Popup::None;
                    cx.mark(self.id);
                }
                keys::code::ENTER if matches!(self.popup, Popup::Confirm { .. }) => self.press(cx, Hit::ConfirmOk),
                _ => {}
            }
            return;
        }
        let letter = k.letter.map(|c| c.to_ascii_lowercase());
        if k.ctrl && !k.alt {
            match letter {
                Some('n') if !k.shift => return self.new_note(cx),
                Some('f') => {
                    self.find(cx);
                    self.search.select_all(&self.text);
                    if let Some(r) = self.search.take_damage() {
                        cx.mark_area(self.id, r);
                    }
                    return;
                }
                Some('s') => return self.flush(cx),
                _ => {}
            }
        }
        match self.focus {
            Focus::Search => {
                match k.code {
                    keys::code::ESC => {
                        if self.search.is_empty() {
                            self.set_focus(cx, Focus::None);
                        } else {
                            self.press(cx, Hit::SearchClear);
                        }
                        return;
                    }
                    keys::code::ENTER => {
                        self.search_at = None;
                        return self.load_list(cx);
                    }
                    keys::code::DOWN => {
                        self.set_focus(cx, Focus::None);
                        return self.step_row(cx, 0);
                    }
                    _ => {}
                }
                let ev = self.search.key(k, &self.text);
                self.ta_event(cx, Focus::Search, ev);
            }
            Focus::Title => {
                let at_end = self.title.cursor().col == self.title.line(0).len();
                if k.code == keys::code::ENTER || k.code == keys::code::TAB || (k.code == keys::code::DOWN && at_end) {
                    if self.lay.body.is_some() {
                        self.set_focus(cx, Focus::Body);
                        self.body.set_selection_offsets(0, 0, &self.text);
                        if let Some(r) = self.body.take_damage() {
                            cx.mark_area(self.id, r);
                        }
                    }
                    return;
                }
                if k.code == keys::code::ESC {
                    return self.set_focus(cx, Focus::None);
                }
                let ev = self.title.key(k, &self.text);
                self.ta_event(cx, Focus::Title, ev);
            }
            Focus::Body => self.body_key(cx, k),
            Focus::None => match k.code {
                keys::code::UP => self.step_row(cx, -1),
                keys::code::DOWN => self.step_row(cx, 1),
                keys::code::ESC if self.panes.is_stacked() && self.panes.top() == Pane::Note => self.press(cx, Hit::Back),
                keys::code::ENTER if self.cur.as_ref().is_some_and(|c| !c.trashed) && self.pane_live(Pane::Note) => {
                    self.set_mode(cx, false, false);
                    self.set_focus(cx, Focus::Body);
                }
                _ => {
                    // Typing outside the editors searches.
                    if let Some(ch) = k.text().filter(|_| !k.alt) {
                        self.find(cx);
                        let mut b = [0u8; 4];
                        self.insert_into(cx, Focus::Search, ch.encode_utf8(&mut b));
                    }
                }
            },
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        // A pane sliding: the body repaints each frame until it rests.
        if self.panes.tick() {
            cx.mark(self.id);
        }
        if self.save_at.is_some_and(|t| now >= t) {
            self.flush(cx);
        }
        if self.search_at.is_some_and(|t| now >= t) {
            self.search_at = None;
            self.list_scroll.reset();
            self.panes.reset();
            self.load_list(cx);
        }
        if self.preview_at.is_some_and(|t| now >= t) {
            self.preview_at = None;
            self.ensure_preview();
            if let Some(r) = self.lay.preview {
                cx.mark_area(self.id, r);
            }
        }
        if self.toast.expire(now) {
            if let Some(r) = self.toast.rect {
                cx.mark_area(self.id, inflate(r, 14.0));
            }
        }
        if let Some(r) = self.pinned.tick(&self.text, (self.w, self.h)) {
            cx.mark_area(self.id, r);
        }
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            if let Some(r) = self.rect_of(h) {
                cx.mark_area(self.id, inflate(r, 2.0));
            }
        }
        if self.pane_live(Pane::List) {
            cx.mark_scroll(self.id, self.lay.rows, &self.list_scroll);
        }
        if self.pane_live(Pane::Note) {
            self.mark_scrolled(cx);
        }
        let id = self.id;
        for f in [Focus::Search, Focus::Title, Focus::Body] {
            let ta = self.editor_mut(f);
            if ta.scrolling() {
                ta.damage_all();
            }
            if let Some(r) = ta.take_damage() {
                cx.mark_area(id, r);
            }
        }
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.tick();
            self.chooser_event(cx, ev);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.panes.running()
            || self.fx_running
            || self.pinned.animating()
            || self.list_scroll.running()
            || self.preview_scroll.running()
            || self.body.scrolling()
            || self.chooser.as_ref().is_some_and(|(fc, _)| fc.animating())
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        [self.save_at, self.search_at, self.preview_at, self.toast.deadline(), self.pinned.wake_in().map(|d| now + d)]
            .into_iter()
            .flatten()
            .map(|t| t.saturating_duration_since(now))
            .min()
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        let mut v = Vec::new();
        if let Some(c) = &self.clip {
            v.push(c.fd());
            v.extend(c.paste_fd());
        }
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        let Some(c) = self.clip.as_mut() else { return };
        if index == 0 {
            c.dispatch();
        } else if let Some(t) = c.paste_ready() {
            let target = std::mem::replace(&mut self.paste_to, Focus::None);
            if target == self.focus {
                self.insert_into(cx, target, &t);
            }
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        self.command(cx, msg);
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        // The text size may have changed: measure everything again.
        self.search.relayout(&self.text);
        self.title.relayout(&self.text);
        self.body.relayout(&self.text);
        self.preview_key = (u64::MAX, 0.0);
        self.relayout(cx);
        cx.mark_all();
    }
}

fn main() {
    // `lite-notes --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    lite_core::theme::init();
    theme::register(THEME);
    i18n::load(APP, include_str!("../i18n/en.json"));
    // `lite-notes [open <id> | new | show]`: a running window takes the command;
    // otherwise this one starts and carries it out.
    // Widgets start the app as `lite-notes "open <id>"`: one argument or two.
    let line = args.join(" ");
    let cmd = match line.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["--widgets"] => return desktop::run(open_db()),
        [] => None,
        ["show"] => Some("show".to_string()),
        ["new"] => Some("new".to_string()),
        ["open", id] => Some(format!("open {id}")),
        _ => {
            eprintln!("usage: {APP} [open <note id> | new | show | --widgets]");
            std::process::exit(2);
        }
    };
    if app::send(APP, cmd.as_deref().unwrap_or("show")) {
        return;
    }
    let db = open_db();
    let read_mode = load_read_mode();
    app::run(APP, |cx: &mut Cx<Notes>| {
        let title = i18n::t("plugin.notes.widget.notes").to_string();
        let id = cx.open_window(WindowSpec { app_id: APP, title, size: (1000, 660), min_size: (360, 420) });
        cx.set_window_controls(id, Some(top::CY));
        let style = |size: f32, weight: Weight, line_h: f32, single_line: bool| TaStyle { size, weight, line_h, pad: (0.0, if single_line { 0.0 } else { 2.0 }), single_line, framed: false };
        let mut me = Notes {
            id,
            w: 1000.0,
            h: 660.0,
            text: Text::new(),
            db,
            view: ViewId::Notes,
            tag: None,
            search: TextArea::new(style(13.5, Weight::Regular, 30.0, true)),
            empty: Empty::default(),
            empty_note: Empty::default(),
            search_at: None,
            rows: Vec::new(),
            list_scroll: Scroll::default(),
            counts: [0; 4],
            count_labels: Default::default(),
            tags: Vec::new(),
            pinned: Pinned::new(APP, false),
            cur: None,
            title: TextArea::new(style(40.0, Weight::Bold, 43.0, true)),
            body: TextArea::new(style(md::PAGE.size, Weight::Regular, md::PAGE.lh, false)),
            title_ph: String::new(),
            meta: String::new(),
            dirty: false,
            save_at: None,
            status: Status::None,
            read_mode,
            opens_read: read_mode,
            preview: None,
            preview_key: (u64::MAX, 0.0),
            preview_at: None,
            preview_scroll: Scroll::default(),
            focus: Focus::None,
            panes: PaneStack::new(&[Pane::List, Pane::Note]).max_width(chrome::NARROW),
            top: Top::default(),
            barred: false,
            head: PageTitle::default(),
            fmt_bar: {
                let mut b = Toolbar::new(Align::Start);
                (b.gap, b.icon_w, b.icon_size) = (4.0, FMT_H, 20.0);
                b
            },
            lay: Lay::default(),
            hits: Vec::new(),
            modal_from: 0,
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
            drag: Focus::None,
            popup: Popup::None,
            toast: Toast::default(),
            clip: Clipboard::connect(),
            clip_local: String::new(),
            paste_to: Focus::None,
            chooser: None,
        };
        me.load_list(cx);
        if let Some(cmd) = cmd {
            me.command(cx, &cmd);
        }
        me
    });
}

/// The notes database, migrated; the process ends when it cannot be opened.
fn open_db() -> Db {
    let path = lite_core::paths::data_dir("notes").join("notes.db");
    let db = Db::open_file(&path).unwrap_or_else(|e| {
        eprintln!("lite-notes: {}: {e}", path.display());
        std::process::exit(1);
    });
    if let Err(e) = db.migrate(MIGRATIONS) {
        eprintln!("lite-notes: migrations: {e}");
    }
    let _ = store::reindex_if_needed(&db);
    db
}

/// Tells the desktop widgets that the notes changed.
fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippets_lose_their_markers() {
        let (s, hits) = snippet_parts("a \u{2}città\u{3} b \u{2}x\u{3}");
        assert_eq!(s, "a città b x");
        assert_eq!(hits, vec![(2, 8), (11, 12)]);
    }

    #[test]
    fn a_row_shows_the_words_around_a_hit() {
        let s = "prima molte altre parole e poi la fioriera lunga";
        let a = s.find("fioriera").unwrap();
        let (row, marks) = around_hit(s, &[(a, a + 8)]);
        assert!(row.starts_with('…') && row.len() < s.len(), "{row}");
        assert_eq!(&row[marks[0].0..marks[0].1], "fioriera");
        let (row, marks) = around_hit("la fioriera", &[(3, 11)]);
        assert_eq!((row.as_str(), marks), ("la fioriera", vec![(3, 11)]));
        // A hit in the middle of a long word starts the row.
        let (row, marks) = around_hit("supercalifragilistico", &[(17, 21)]);
        assert_eq!((row.as_str(), marks), ("…tico", vec![(3, 7)]));
    }

    #[test]
    fn colors_have_swatches() {
        assert!(note_color("").is_none());
        assert!(note_color("teal").is_some());
        assert_eq!(COLORS.len(), store::COLORS.len());
        for (name, _) in COLORS {
            assert!(store::COLORS.contains(&name));
        }
    }
}
