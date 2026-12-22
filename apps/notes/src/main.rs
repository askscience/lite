//! lite-notes: Markdown notes with checklists, tags and full-text search.
//!
//! Ported from LiteAura's Notes plugin: the same store (the crate lite-notes-core,
//! detached from the plugin), the same SQLite tables with their FTS5 index, and
//! the same translations (`i18n/`, read with `lite_ui::i18n`). The window has up
//! to three panes: the sidebar (views and tags with their counts), the list
//! (search hits with the matching words marked) and the open note: its bar
//! (Write | Read, pin, colour, archive, export, delete; restore and delete for
//! good in the trash), the formatting row, the title and the Markdown source. Read
//! shows the rendered note, whose checklist boxes tick the item in the source; a
//! pane wide enough shows it beside the source while writing.
//!
//! A narrow window (700 px and under) shows one pane at a time with lite-ui's
//! pane stack: the note slides in over the list and its bar has a Back button;
//! the toolbars are compact and fold what does not fit into a "More" menu.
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
use lite_ui::button::{Button, ButtonKind};
use lite_ui::compact::{self, Action, Align, Toolbar};
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Filter as FileFilter, Options};
use lite_ui::pinned::{TagGroup, Pinned, Tag, TagEvent, Took};
use lite_ui::panes::{self, Frame, PaneStack};
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect};
use lite_ui::color::{fade, mix, rgba};
use lite_ui::geom::inflate;
use lite_ui::scroll::Scroll;
use lite_ui::theme::{self, Entry};
use lite_ui::tiny_skia::Color;
use lite_ui::icons::IconFn;
use lite_ui::{chrome, i18n, icons as uicons, inside, keys, widgets, Canvas, Key, Text, Weight, R};

use lite_ui::clipboard::Clipboard;
use edit::Prefix;
use lite_ui::textarea::{TaEvent, TaStyle, TextArea};

const APP: &str = "lite-notes";
/// The one user of a Lite desktop, where LiteAura's code takes a user id.
const USER: &str = "local";

const HEADER: f32 = 50.0;
const SIDE_W: f32 = 188.0;
const LIST_W: f32 = 290.0;
const BAR_H: f32 = 46.0;
const FMT_H: f32 = 36.0;
const SIDE_ROW: f32 = 34.0;
/// From this width the sidebar always shows.
const WIDE: f32 = 900.0;
/// From this note pane width the rendered note sits beside the source.
const SIDE_BY_SIDE: f32 = 860.0;
const ROW_PAD: f32 = 18.0;
const SUB_LH: f32 = 17.0;

const SAVE_DELAY: Duration = Duration::from_millis(700);
const SEARCH_DELAY: Duration = Duration::from_millis(220);
const PREVIEW_DELAY: Duration = Duration::from_millis(150);
const TOAST_TIME: Duration = Duration::from_millis(2600);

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
    Entry::color("notes.row_active", "@accent/16%"),
    Entry::color("notes.mark", "@accent/30%"),
    Entry::color("notes.tag", "@veil/9%"),
    Entry::color("notes.link", "@accent"),
    Entry::color("notes.code_background", "@shade/25%"),
    Entry::color("notes.inline_code", "@veil/9%"),
    Entry::color("notes.quote_bar", "@veil/18%"),
    Entry::color("notes.toast", "@background"),
];

fn c(key: &str) -> Color {
    theme::current().color(key)
}

fn note_color(name: &str) -> Option<Color> {
    COLORS.iter().find(|(n, _)| !n.is_empty() && *n == name).map(|(_, (r, g, b))| rgba(*r, *g, *b, 1.0))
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

/// The panes: in a narrow window (lite_ui::compact::COMPACT_MAX) one shows at
/// a time, the list under the note.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pane {
    List,
    Note,
}

/// The note's toolbars.
const BAR: u8 = 0;
const FMT: u8 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Close,
    New,
    Import,
    SideToggle,
    SearchClear,
    View(ViewId),
    Row(u16),
    EmptyTrash,
    Back,
    Mode(bool),
    Pin,
    Color,
    Archive,
    Export,
    Delete,
    Restore,
    Purge,
    Format(Fmt),
    Swatch(u8),
    MenuItem(u8),
    ConfirmOk,
    ConfirmCancel,
    /// The More button of a toolbar (BAR or FMT), and a row of its menu.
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

struct MenuItem {
    label: &'static str,
    act: Act,
    danger: bool,
}

enum Confirm {
    Purge(String),
    EmptyTrash,
}

enum Popup {
    None,
    /// The colour swatches under the button at this rectangle.
    Color(R),
    /// A menu at `r` for the note `target` (the open one when `None`).
    Menu { items: Vec<MenuItem>, target: Option<String>, r: R },
    Confirm { msg: String, ok: &'static str, act: Confirm },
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

/// A list row with its text laid out for the list width.
struct Row {
    id: String,
    display: String,
    color: String,
    pinned: bool,
    archived: bool,
    /// The excerpt, or the search snippet without its markers.
    sub_src: String,
    /// Byte ranges of the search hits in `sub_src`.
    sub_hits: Vec<(usize, usize)>,
    meta_src: String,
    title: String,
    sub: Vec<(String, Vec<(usize, usize)>)>,
    meta: String,
    y: f32,
    h: f32,
}

struct Preview {
    lines: Vec<md::Line>,
    links: Vec<String>,
    tags: Vec<String>,
}

enum PreviewHit {
    Task(u32),
    Link(String),
    Tag(String),
}

#[derive(Default, Clone, Copy)]
struct Lay {
    search: R,
    side: Option<R>,
    side_over: bool,
    list: Option<R>,
    note: Option<R>,
    bar: R,
    /// The Write | Read switch (icons only on a narrow pane).
    seg: R,
    status: R,
    fmt: Option<R>,
    title: R,
    meta: R,
    body: Option<R>,
    preview: Option<R>,
    stripe: R,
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
    search_at: Option<Instant>,
    rows: Vec<Row>,
    rows_w: f32,
    list_scroll: Scroll,
    counts: [i64; 4],
    count_labels: [String; 4],
    /// Every tag of the notes; they are behind the button beside the search.
    tags: Vec<String>,
    side_scroll: Scroll,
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
    preview: Option<Preview>,
    preview_key: (u64, f32),
    preview_at: Option<Instant>,
    preview_scroll: Scroll,
    focus: Focus,
    side_open: bool,
    panes: PaneStack<Pane>,
    /// The note's actions and its formatting row.
    bar: Toolbar<Hit>,
    fmt_bar: Toolbar<Hit>,
    lay: Lay,
    hits: Vec<(R, Hit)>,
    fx: Fades<Hit>,
    fx_running: bool,
    pointer: (f32, f32),
    drag: Focus,
    popup: Popup,
    toast: Option<(String, Instant, bool)>,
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

/// The note bar's actions, in bar order (the last ones fold first), and how
/// many there are.
fn note_actions_of(cur: Option<&Cur>) -> ([Action<'static, Hit>; 5], usize) {
    let t = i18n::t;
    let none = Action::icon(Hit::Close, icons::doc, "");
    let Some(cur) = cur else { return ([none; 5], 0) };
    if cur.trashed {
        let acts = [
            Action::icon(Hit::Restore, icons::undo, t("plugin.notes.action.restore")),
            Action::icon(Hit::Purge, icons::trash, t("plugin.notes.action.purge")).kind(ButtonKind::Danger),
            none,
            none,
            none,
        ];
        return (acts, 2);
    }
    let acts = [
        Action::icon(Hit::Pin, icons::pin, t(if cur.pinned { "plugin.notes.action.unpin" } else { "plugin.notes.action.pin" })).active(cur.pinned),
        Action::icon(Hit::Color, icons::palette, t("plugin.notes.action.color")),
        Action::icon(Hit::Archive, icons::archive, t(if cur.archived { "plugin.notes.action.unarchive" } else { "plugin.notes.action.archive" })),
        Action::icon(Hit::Export, icons::download, t("plugin.notes.action.export")),
        Action::icon(Hit::Delete, icons::trash, t("plugin.notes.action.delete")).kind(ButtonKind::Danger),
    ];
    (acts, 5)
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

/// Splits `s` into at most `max_lines` lines of width `max`: byte ranges, the last
/// one cut (true: add an ellipsis) when text is left.
fn wrap_lines(text: &Text, s: &str, size: f32, w: Weight, max: f32, max_lines: usize) -> Vec<(usize, usize, bool)> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < s.len() && out.len() < max_lines {
        let mut x = 0.0;
        let mut space = None;
        let mut end = s.len();
        for (i, ch) in s[start..].char_indices() {
            let i = start + i;
            let cw = text.advance(ch, size, w);
            if ch == ' ' {
                space = Some(i);
            } else if x + cw > max && i > start {
                end = match space {
                    Some(sp) if sp > start => sp,
                    _ => i,
                };
                break;
            }
            x += cw;
        }
        if out.len() + 1 == max_lines && end < s.len() {
            let ell = text.advance('…', size, w);
            let (mut x, mut e) = (0.0, start);
            for (i, ch) in s[start..].char_indices() {
                let cw = text.advance(ch, size, w);
                if x + cw + ell > max {
                    break;
                }
                x += cw;
                e = start + i + ch.len_utf8();
            }
            out.push((start, e, true));
            break;
        }
        out.push((start, end, false));
        start = end;
        while s[start..].starts_with(' ') {
            start += 1;
        }
    }
    out
}

/// Draws `s` centered in `r`, wrapped to its width, from baseline `y`. Returns the
/// baseline after it.
#[allow(clippy::too_many_arguments)]
fn draw_centered(text: &mut Text, cv: &mut Canvas, s: &str, r: R, mut y: f32, size: f32, w: Weight, color: Color) -> f32 {
    for (a, b, cut) in wrap_lines(text, s, size, w, r.2 - 24.0, 4) {
        let line = &s[a..b];
        let lw = text.width(line, size, w) + if cut { text.advance('…', size, w) } else { 0.0 };
        let x = (r.0 + (r.2 - lw) / 2.0).round();
        let end = text.draw(cv, line, x, y, size, w, color);
        if cut {
            text.draw(cv, "…", end, y, size, w, color);
        }
        y += (size * 1.45).round();
    }
    y
}

/// Opens a link with the desktop's handler (web, mail and phone links only).
fn open_link(url: &str) {
    let url = url.trim();
    let url = if url.starts_with("www.") { format!("https://{url}") } else { url.to_string() };
    let lower = url.to_ascii_lowercase();
    if !["http://", "https://", "mailto:", "tel:"].iter().any(|p| lower.starts_with(p)) {
        return;
    }
    let _ = std::process::Command::new("sh").args(["-c", "xdg-open \"$1\" >/dev/null 2>&1 &", "sh", &url]).status();
}

fn settings_path() -> std::path::PathBuf {
    lite_core::paths::data_dir("notes").join("settings.json")
}

/// Write or Read, kept between runs (LiteAura kept it in the browser).
fn load_read_mode() -> bool {
    let v: serde_json::Value = std::fs::read_to_string(settings_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    v.get("mode").and_then(|m| m.as_str()) == Some("read")
}

/// Whether the canvas paints only inside `r` (nothing drawn can spill out of it).
fn clip_within(cv: &Canvas, r: R) -> bool {
    let c = cv.clip();
    c.0 >= r.0 && c.1 >= r.1 && c.0 + c.2 <= r.0 + r.2 && c.1 + c.3 <= r.1 + r.3
}

impl Notes {
    // ---------- Messages ----------

    fn toast(&mut self, cx: &mut Cx<Self>, msg: String, error: bool) {
        if let Some(r) = self.toast_rect() {
            cx.mark_area(self.id, inflate(r, 14.0));
        }
        self.toast = Some((msg, Instant::now() + TOAST_TIME, error));
        if let Some(r) = self.toast_rect() {
            cx.mark_area(self.id, inflate(r, 14.0));
        }
    }

    fn toast_key(&mut self, cx: &mut Cx<Self>, key: &str, error: bool) {
        let msg = i18n::t(key).to_string();
        self.toast(cx, msg, error);
    }

    fn toast_rect(&self) -> Option<R> {
        let (msg, _, _) = self.toast.as_ref()?;
        let tw = (self.text.width(msg, 13.0, Weight::Regular) + 36.0).min(self.w - 24.0).round();
        Some((((self.w - tw) / 2.0).round(), self.h - 58.0, tw, 38.0))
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
                let trash = self.view == ViewId::Trash;
                self.rows = hits
                    .into_iter()
                    .map(|h| {
                        let n = &h.note;
                        let (sub_src, sub_hits) = match &h.snippet {
                            Some(s) => snippet_parts(s),
                            None => (ntext::excerpt(&n.title, &n.body, 160), Vec::new()),
                        };
                        let mut bits = vec![fmt_date(if trash { n.trashed_at.as_deref().unwrap_or("") } else { &n.updated_at })];
                        let (done, total) = ntext::checklist_counts(&n.body);
                        if total > 0 {
                            bits.push(format!("{done}/{total}"));
                        }
                        if !n.tags.is_empty() {
                            bits.push(n.tags.iter().take(3).map(|t| format!("#{t}")).collect::<Vec<_>>().join(" "));
                        }
                        bits.retain(|b| !b.is_empty());
                        Row {
                            id: n.id.clone(),
                            display: n.display_title(),
                            color: n.color.clone(),
                            pinned: n.pinned,
                            archived: n.archived,
                            sub_src,
                            sub_hits,
                            meta_src: bits.join(" · "),
                            title: String::new(),
                            sub: Vec::new(),
                            meta: String::new(),
                            y: 0.0,
                            h: 0.0,
                        }
                    })
                    .collect();
            }
            Err(_) => self.toast_key(cx, "plugin.notes.toast.loadFailed", true),
        }
        if let Ok(v) = store::view_counts(&self.db, USER) {
            let n = |k: &str| v.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
            self.counts = [n("notes"), self.pinned_count(), n("archive"), n("trash")];
            self.count_labels = self.counts.map(|n| if n > 0 { n.to_string() } else { String::new() });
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
        self.rows_w = -1.0;
        self.layout();
        self.fx.reset();
        cx.mark(self.id);
    }

    /// Lays the rows out for the list width (titles fitted, excerpts wrapped).
    fn layout_rows(&mut self) {
        let Some(l) = self.lay.list else { return };
        let w = l.2 - 2.0 * ROW_PAD;
        if w != self.rows_w {
            self.rows_w = w;
            let untitled = i18n::t("plugin.notes.untitled");
            let trash = self.view == ViewId::Trash;
            let mut y = if trash { 52.0 } else { 0.0 };
            for r in &mut self.rows {
                let mut room = w;
                if !r.color.is_empty() {
                    room -= 16.0;
                }
                if r.pinned && !trash {
                    room -= 22.0;
                }
                let title = if r.display.is_empty() { untitled } else { &r.display };
                r.title = self.text.fit(title, 14.0, Weight::Medium, room.max(20.0));
                r.sub = wrap_lines(&self.text, &r.sub_src, 12.5, Weight::Regular, w, 2)
                    .into_iter()
                    .map(|(a, b, cut)| {
                        let mut s = r.sub_src[a..b].to_string();
                        if cut {
                            s.push('…');
                        }
                        let hits = r.sub_hits.iter().filter(|(x, y)| *y > a && *x < b).map(|&(x, y)| (x.max(a) - a, y.min(b) - a)).collect();
                        (s, hits)
                    })
                    .collect();
                r.meta = self.text.fit(&r.meta_src, 10.5, Weight::Mono, w);
                r.y = y;
                r.h = 12.0 + 20.0 + r.sub.len() as f32 * SUB_LH + 16.0 + 10.0;
                y += r.h + 1.0;
            }
            self.list_scroll.layout(y, l.3);
        }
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
            self.meta = i18n::tf("plugin.notes.doc.edited", &[("date", &fmt_date(&c.updated_at))]);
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
            cx.mark_area(self.id, self.lay.status);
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
        cx.mark_area(self.id, self.lay.status);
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
        self.read_mode = false;
        self.panes.show(Pane::Note);
        self.set_current(cx, Some(&draft));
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
            Some(r) if !r.display.is_empty() => r.display.clone(),
            _ => i18n::t("plugin.notes.untitled").to_string(),
        };
        let msg = i18n::tf("plugin.notes.confirm.purge", &[("title", &name)]);
        self.popup = Popup::Confirm { msg, ok: i18n::t("plugin.notes.action.purge"), act: Confirm::Purge(id) };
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
        if self.w < WIDE {
            self.side_open = false;
        }
        self.panes.reset();
        self.load_list(cx);
        self.relayout(cx);
    }

    /// What the tags control says: opens its menu, sets or clears the filter.
    fn tags_did(&mut self, cx: &mut Cx<Self>, took: Took) -> bool {
        if let Some(r) = took.mark {
            cx.mark_area(self.id, r);
        }
        match took.event {
            Some(TagEvent::Open) => {
                self.set_focus(cx, Focus::None);
                self.pinned.open(&self.text, (self.w, self.h), None, tag_groups(&self.tags), "");
                cx.mark(self.id);
            }
            Some(TagEvent::Apply(t)) => self.set_tag(cx, t.id.strip_prefix("tag:").map(str::to_string)),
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
        if self.w < WIDE {
            self.side_open = false;
        }
        self.panes.reset();
        self.load_list(cx);
        self.relayout(cx);
    }

    fn set_mode(&mut self, cx: &mut Cx<Self>, read: bool) {
        if read == self.read_mode {
            return;
        }
        self.read_mode = read;
        let v = serde_json::json!({ "mode": if read { "read" } else { "write" } });
        let _ = lite_core::paths::write_atomic(&settings_path(), v.to_string().as_bytes());
        if read && matches!(self.focus, Focus::Title | Focus::Body) {
            self.set_focus(cx, Focus::None);
        }
        self.relayout(cx);
        if !read {
            self.set_focus(cx, Focus::Body);
        }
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
        self.side_open = false;
        self.load_list(cx);
        self.open_note(cx, id);
        self.panes.show(Pane::Note);
        if let Some(i) = self.rows.iter().position(|r| r.id == id) {
            let (top, bottom) = (self.rows[i].y, self.rows[i].y + self.rows[i].h);
            self.list_scroll.reveal(top, bottom);
        }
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
                self.ensure_preview();
                cx.mark(self.id);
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
            self.set_mode(cx, false);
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
        let key = (self.body.revision(), r.2);
        if key == self.preview_key {
            return;
        }
        self.preview_key = key;
        let doc = md::parse(&self.body.text());
        let text = &self.text;
        let mut m = |s: &str, size: f32, w: Weight| text.width(s, size, w);
        let maxw = (r.2 - 10.0).max(60.0);
        let (lines, height) = md::layout(&doc, maxw, &mut m);
        self.preview_scroll.layout(height + 24.0, r.3);
        self.preview = Some(Preview { lines, links: doc.links, tags: doc.tags });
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
        let search = self.lay.search;
        for (g, on) in [(self.focus, false), (f, true)] {
            if let Some(ta) = self.ta(g) {
                ta.focused = on;
                cx.mark_area(id, inflate(ta.rect(), 3.0));
            }
        }
        self.focus = f;
        cx.mark_area(id, inflate(search, 3.0));
    }

    // ---------- Layout ----------

    fn layout(&mut self) {
        let (w, h) = (self.w, self.h);
        let mut l = Lay::default();
        let wide = w >= WIDE;
        let stacked = self.panes.is_stacked();
        let top = HEADER;
        let bh = h - HEADER;
        // The header: [controls] [sidebar] Notes .......... [search] [New note] [Import]
        // Between the search and New note: the tags button.
        let right = w - 12.0 - 34.0 - 8.0 - self.new_button_w() - 10.0 - lite_ui::pinned::BUTTON;
        let left = if wide { chrome::INSET } else { chrome::INSET + 36.0 } + if self.titled() { self.text.width(i18n::t("plugin.notes.widget.notes"), 16.0, Weight::Medium) + 16.0 } else { 0.0 };
        let sw = (right - left).clamp(60.0, 380.0);
        l.search = ((right - sw).round(), 9.0, sw.round(), 32.0);
        self.pinned.button = (right + 2.0, HEADER / 2.0 - 17.0, lite_ui::pinned::BUTTON, 34.0);
        let mut x = 0.0;
        if wide {
            l.side = Some((0.0, top, SIDE_W, bh));
            x = SIDE_W;
        }
        if stacked {
            // Both panes at rest fill the body; the stack shows one at a time.
            l.list = Some((0.0, top, w, bh));
            if self.cur.is_some() {
                l.note = Some((0.0, top, w, bh));
            }
        } else {
            let lw = if wide { LIST_W } else { (w * 0.4).clamp(240.0, LIST_W).round() };
            l.list = Some((x, top, lw, bh));
            l.note = Some((x + lw, top, w - x - lw, bh));
        }
        // Over the list, a line with the tag in use and the pinned ones.
        self.pinned.set_active(self.tag.iter().map(|t| note_tag(t)).collect());
        let row = self.pinned.row_h();
        if let Some(r) = l.list.as_mut().filter(|_| row > 0.0) {
            self.pinned.place(&self.text, (r.0 + 12.0, r.1 + 8.0, r.2 - 24.0, row));
            r.1 += row + 6.0;
            r.3 -= row + 6.0;
        } else {
            self.pinned.place(&self.text, R::default());
        }
        if !wide && self.side_open && l.list.is_some() && self.pane_live(Pane::List) {
            l.side = Some((0.0, top, SIDE_W.min(w), bh));
            l.side_over = true;
        }
        if let (Some(n), Some(cur)) = (l.note, self.cur.as_ref()) {
            l.bar = (n.0, n.1, n.2, BAR_H);
            let back = if stacked { 40.0 } else { 0.0 };
            // A compact window shows the Write | Read switch as icons.
            let seg_w = if cur.trashed {
                0.0
            } else if n.2 < 480.0 || compact::is_compact(w) {
                84.0
            } else {
                172.0
            };
            l.seg = (n.0 + 12.0 + back, n.1 + (BAR_H / 2.0 - 15.0).round(), seg_w, 30.0);
            l.status = (n.0 + 12.0 + back + seg_w + 12.0, n.1 + 13.0, 96.0, 20.0);
            let start = if self.status_shown(n.2) { l.status.0 + l.status.2 } else { l.seg.0 + seg_w + 8.0 };
            let right = n.0 + n.2 - 12.0;
            let (acts, k) = self.note_actions();
            self.bar.layout(&self.text, &acts[..k], (start, n.1 + (BAR_H / 2.0 - 16.0).round(), right - start, 32.0), compact::is_compact(w));
            let mut y = n.1 + BAR_H;
            let write = !self.read_mode && !cur.trashed;
            if write {
                l.fmt = Some((n.0, y, n.2, FMT_H));
                let fy = y + FMT_H / 2.0;
                let acts = format_actions();
                self.fmt_bar.layout(&self.text, &acts, (n.0 + 10.0, fy - 15.0, n.2 - 20.0, 30.0), compact::is_compact(w));
                y += FMT_H + 1.0;
            }
            let padx = (n.2 * 0.04).clamp(16.0, 44.0).round();
            let dx = n.0 + padx;
            let dw = n.2 - 2.0 * padx;
            let y0 = (y + 14.0).round();
            l.stripe = (n.0 + (padx / 2.0).round() - 2.0, y0, 3.0, n.1 + n.3 - y0 - 14.0);
            l.title = (dx, y0, dw, 38.0);
            l.meta = (dx, y0 + 40.0, dw, 18.0);
            let body_top = y0 + 66.0;
            let body = (dx, body_top, dw + 6.0, n.1 + n.3 - body_top);
            if write {
                if n.2 >= SIDE_BY_SIDE {
                    let half = ((body.2 - 32.0) / 2.0).round();
                    l.body = Some((body.0, body.1, half, body.3));
                    l.preview = Some((body.0 + half + 32.0, body.1, body.2 - half - 32.0, body.3));
                } else {
                    l.body = Some(body);
                }
            } else {
                l.preview = Some(body);
            }
        }
        if l.note.is_none() || self.cur.is_none() {
            self.bar.layout(&self.text, &[], (0.0, 0.0, 0.0, 0.0), false);
        }
        if l.fmt.is_none() {
            self.fmt_bar.layout(&self.text, &[], (0.0, 0.0, 0.0, 0.0), false);
        }
        self.lay = l;
        self.search.set_rect((l.search.0 + 32.0, l.search.1 + 1.0, l.search.2 - 62.0, l.search.3 - 2.0), &self.text);
        self.title.set_rect(l.title, &self.text);
        self.body.set_rect(l.body.unwrap_or_default(), &self.text);
        if let Some(s) = l.side {
            let content = 8.0 + 4.0 * SIDE_ROW + 8.0;
            self.side_scroll.layout(content, s.3);
        }
        self.layout_rows();
        self.ensure_preview();
    }

    /// A compact window leaves the title's room to the search.
    fn titled(&self) -> bool {
        !compact::is_compact(self.w)
    }

    /// New note: icon and label, the icon alone when compact.
    fn new_button(&self) -> Button<'static> {
        let label = if compact::is_compact(self.w) { "" } else { i18n::t("plugin.notes.action.new") };
        Button::new(label, ButtonKind::Primary).icon(uicons::plus).size(13.5)
    }

    fn new_button_w(&self) -> f32 {
        if compact::is_compact(self.w) {
            36.0
        } else {
            self.new_button().width(&self.text)
        }
    }

    /// Whether the save status shows in a note pane `w` wide: it steps back
    /// when the pane or the window is narrow.
    fn status_shown(&self, w: f32) -> bool {
        w >= 520.0 && !compact::is_compact(self.w)
    }

    /// Whether pane `p` takes input now: always while wide; stacked, only the top one.
    fn pane_live(&self, p: Pane) -> bool {
        !self.panes.is_stacked() || self.panes.top() == p
    }

    fn note_actions(&self) -> ([Action<'static, Hit>; 5], usize) {
        note_actions_of(self.cur.as_ref())
    }

    /// Where a popup of a note action opens: under its button, or under More
    /// when it folded.
    fn tool_anchor(&self, h: Hit) -> Option<R> {
        self.bar.rect_of(h).or(self.bar.more)
    }

    fn toolbar(&self, which: u8) -> &Toolbar<Hit> {
        if which == FMT {
            &self.fmt_bar
        } else {
            &self.bar
        }
    }

    /// Opens or closes the More menu of toolbar `which`.
    fn toggle_more(&mut self, cx: &mut Cx<Self>, which: u8) {
        let bounds = (self.w, self.h);
        let r = if which == FMT {
            self.bar.close_menu();
            self.fmt_bar.toggle_menu(&self.text, &format_actions(), bounds)
        } else {
            self.fmt_bar.close_menu();
            let (acts, k) = self.note_actions();
            self.bar.toggle_menu(&self.text, &acts[..k], bounds)
        };
        self.fx.reset();
        if r.is_some() {
            cx.mark(self.id);
        }
    }

    /// Closes an open More menu; true when one was open.
    fn close_more(&mut self, cx: &mut Cx<Self>) -> bool {
        let closed = self.bar.close_menu().or(self.fmt_bar.close_menu()).is_some();
        if closed {
            self.fx.reset();
            cx.mark(self.id);
        }
        closed
    }

    fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        self.fx.reset();
        cx.mark(self.id);
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn rect_of(&self, h: Hit) -> Option<R> {
        self.hits.iter().find(|(_, x)| *x == h).map(|(r, _)| *r)
    }

    // ---------- Painting ----------

    fn paint_all(&mut self, cv: &mut Canvas) {
        lite_ui::glass::fill_window(cv, c("palette.panel"));
        self.hits.clear();
        self.paint_header(cv);
        if self.panes.is_stacked() {
            let area = (0.0, HEADER, self.w, self.h - HEADER);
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
            self.paint_pane(cv, Pane::List);
            self.paint_pane(cv, Pane::Note);
        }
        if let Some(r) = self.lay.side {
            self.paint_side(cv, r);
        }
        self.paint_popup(cv);
        self.paint_more(cv);
        self.pinned.paint_menu(cv, &mut self.text);
        if let Some((fc, _)) = &mut self.chooser {
            fc.paint(cv, &mut self.text);
        }
        self.paint_toast(cv);
    }

    fn paint_pane(&mut self, cv: &mut Canvas, p: Pane) {
        match p {
            Pane::List => {
                if let Some(r) = self.lay.list {
                    self.pinned.paint_row(cv, &mut self.text);
                    self.paint_list(cv, r);
                }
            }
            Pane::Note => {
                if let Some(r) = self.lay.note {
                    self.paint_note(cv, r);
                }
            }
        }
    }

    /// The open More menu, over everything.
    fn paint_more(&mut self, cv: &mut Canvas) {
        for which in [BAR, FMT] {
            if !self.toolbar(which).menu_open() {
                continue;
            }
            let Notes { bar, fmt_bar, text, fx, cur, hits, .. } = self;
            let tb = if which == FMT { &*fmt_bar } else { &*bar };
            hits.extend(tb.menu_rows().map(|(r, i)| (r, Hit::MoreRow(which, i as u8))));
            let hover = |i: usize| fx.get(Hit::MoreRow(which, i as u8));
            if which == FMT {
                fmt_bar.paint_menu(cv, text, &format_actions(), hover);
            } else {
                let color = cur.as_ref().and_then(|c| note_color(&c.color));
                let (acts, k) = note_actions_of(cur.as_ref());
                bar.paint_menu_with(cv, text, &acts[..k], hover, |cv, _, id, x, y, _| match (id, color) {
                    (Hit::Color, Some(col)) => {
                        fill_circle(cv, x, y, 6.0, col);
                        true
                    }
                    _ => false,
                });
            }
        }
    }

    /// Registers an icon button and draws its hover; false when it is not on the canvas.
    fn icon_btn(&mut self, cv: &mut Canvas, r: R, hit: Hit) -> bool {
        self.hits.push((r, hit));
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return false;
        }
        widgets::icon_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, r.2.min(r.3), self.fx.get(hit));
        true
    }

    fn paint_header(&mut self, cv: &mut Canvas) {
        let fg = c("palette.text");
        let dim = c("palette.muted");
        let cy = HEADER / 2.0;
        // The window controls come first (lite-ui's chrome).
        let mut x = chrome::INSET;
        if self.w < WIDE {
            let r = (chrome::INSET - 6.0, cy - 17.0, 34.0, 34.0);
            if self.icon_btn(cv, r, Hit::SideToggle) {
                icons::menu(cv, r.0 + 17.0, cy, 20.0, if self.side_open { c("palette.accent") } else { fg });
            }
            x = chrome::INSET + 36.0;
        }
        if self.titled() {
            self.text.draw(cv, i18n::t("plugin.notes.widget.notes"), x, cy + 5.5, 16.0, Weight::Medium, fg);
        }
        // The search field: icon, text, clear.
        let s = self.lay.search;
        if cv.visible(s.0 - 2.0, s.1 - 2.0, s.2 + 4.0, s.3 + 4.0) {
            let focus = self.focus == Focus::Search;
            fill_rrect(cv, s.0, s.1, s.2, s.3, s.3 / 2.0, c(if focus { "control.field_focus" } else { "control.field_border" }));
            fill_rrect(cv, s.0 + 1.0, s.1 + 1.0, s.2 - 2.0, s.3 - 2.0, s.3 / 2.0 - 1.0, c("control.field"));
            icons::search(cv, s.0 + 17.0, s.1 + s.3 / 2.0, 18.0, dim);
            self.search.paint(cv, &mut self.text, i18n::t("plugin.notes.search"));
        }
        if !self.search.is_empty() {
            let r = (s.0 + s.2 - 30.0, s.1 + 2.0, 28.0, 28.0);
            if self.icon_btn(cv, r, Hit::SearchClear) {
                uicons::close(cv, r.0 + 14.0, r.1 + 14.0, 16.0, dim);
            }
        }
        self.pinned.paint_button(cv);
        // New note, then Import.
        let nw = self.new_button_w();
        let r = (self.w - 12.0 - 34.0 - 8.0 - nw, cy - 16.0, nw, 32.0);
        self.hits.push((r, Hit::New));
        self.new_button().paint(cv, &mut self.text, r, self.fx.get(Hit::New));
        let r = (self.w - 12.0 - 34.0, cy - 17.0, 34.0, 34.0);
        if self.icon_btn(cv, r, Hit::Import) {
            uicons::upload(cv, r.0 + 17.0, cy, 19.0, dim);
        }
        fill_rect(cv, 0.0, HEADER - 1.0, self.w, 1.0, c("notes.line"));
    }

    /// One sidebar row: registers its hit (the part inside the sidebar) and says
    /// whether to draw it.
    fn side_row(&mut self, cv: &Canvas, r: R, row: R, hit: Hit) -> bool {
        let top = row.1.max(r.1);
        let bottom = (row.1 + row.3).min(r.1 + r.3);
        if bottom > top {
            self.hits.push(((row.0, top, row.2, bottom - top), hit));
        }
        cv.visible(row.0, row.1, row.2, row.3)
    }

    fn paint_side(&mut self, cv: &mut Canvas, r: R) {
        if self.lay.side_over {
            // A panel over the list.
            fill_rect(cv, r.0, r.1, r.2, r.3, c("palette.panel"));
            fill_rect(cv, r.0 + r.2, r.1, 1.0, r.3, c("control.separator"));
        } else {
            fill_rect(cv, r.0 + r.2 - 1.0, r.1, 1.0, r.3, c("notes.line"));
        }
        let off = self.side_scroll.offset();
        let fg = c("palette.text");
        let dim = c("palette.muted");
        let accent = c("palette.accent");
        let active = c("notes.row_active");
        let (x0, rw) = (r.0 + 8.0, r.2 - 16.0);
        let mut y = r.1 + 8.0 - off;
        for (k, v) in ViewId::ALL.into_iter().enumerate() {
            let row = (x0, y, rw, SIDE_ROW - 2.0);
            y += SIDE_ROW;
            let hit = Hit::View(v);
            if !self.side_row(cv, r, row, hit) {
                continue;
            }
            let on = self.view == v && self.tag.is_none();
            if on {
                fill_rrect(cv, row.0, row.1, row.2, row.3, 9.0, active);
            }
            widgets::highlight(cv, row, 9.0, 0.08, self.fx.get(hit));
            let col = if self.view == v { accent } else { fg };
            let (ix, iy) = (row.0 + 18.0, row.1 + row.3 / 2.0);
            match v {
                ViewId::Notes => icons::doc(cv, ix, iy, 18.0, col),
                ViewId::Pinned => icons::pin(cv, ix, iy, 18.0, col),
                ViewId::Archive => icons::archive(cv, ix, iy, 18.0, col),
                ViewId::Trash => icons::trash(cv, ix, iy, 18.0, col),
            }
            let count = &self.count_labels[k];
            let nw = self.text.width(count, 12.0, Weight::Regular);
            let label = self.text.fit(v.label(), 13.5, Weight::Regular, row.2 - 50.0 - nw);
            self.text.draw(cv, &label, row.0 + 36.0, iy + 4.8, 13.5, Weight::Regular, fg);
            let count = &self.count_labels[k];
            self.text.draw(cv, count, row.0 + row.2 - 10.0 - nw, iy + 4.3, 12.0, Weight::Regular, dim);
        }
        self.side_scroll.paint_bar(cv, r);
    }

    fn paint_list(&mut self, cv: &mut Canvas, l: R) {
        fill_rect(cv, l.0 + l.2 - 1.0, l.1, 1.0, l.3, c("notes.line"));
        let off = self.list_scroll.offset();
        let fg = c("palette.text");
        let dim = c("palette.muted");
        let trash = self.view == ViewId::Trash;
        if trash {
            let r = (l.0 + 14.0, l.1 + 10.0 - off, l.2 - 30.0, 32.0);
            if r.1 + r.3 > l.1 {
                self.hits.push((r, Hit::EmptyTrash));
            }
            if cv.visible(r.0, r.1, r.2, r.3) {
                let enabled = self.counts[3] > 0;
                let th = theme::current();
                let radius = th.num("style.control_radius").min(16.0);
                fill_rrect(cv, r.0, r.1, r.2, r.3, radius, th.color("control.button_secondary"));
                widgets::highlight(cv, r, radius, 0.08, if enabled { self.fx.get(Hit::EmptyTrash) } else { 0.0 });
                let col = if enabled { c("palette.danger") } else { c("palette.faint") };
                let label = self.text.fit(i18n::t("plugin.notes.action.emptyTrash"), 13.0, Weight::Medium, r.2 - 50.0);
                let lw = self.text.width(&label, 13.0, Weight::Medium) + 26.0;
                let x = (r.0 + (r.2 - lw) / 2.0).round();
                icons::trash(cv, x + 9.0, r.1 + 16.0, 17.0, col);
                self.text.draw(cv, &label, x + 26.0, r.1 + 20.5, 13.0, Weight::Medium, col);
            }
        }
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
            let y = (l.1 + l.3 * 0.3).round();
            let y = draw_centered(&mut self.text, cv, i18n::t(title), l, y, 15.0, Weight::Medium, fg);
            draw_centered(&mut self.text, cv, i18n::t(body), l, y + 4.0, 13.0, Weight::Regular, dim);
            return;
        }
        // Row hits, for the rows on screen.
        let first = self.rows.partition_point(|r| r.y + r.h < off);
        for i in first..self.rows.len() {
            let y = l.1 + self.rows[i].y - off;
            if y > l.1 + l.3 {
                break;
            }
            let top = y.max(l.1);
            let bottom = (y + self.rows[i].h).min(l.1 + l.3);
            if bottom > top {
                self.hits.push(((l.0, top, l.2 - 1.0, bottom - top), Hit::Row(i as u16)));
            }
        }
        let cur = self.cur.as_ref().and_then(|c| c.id.as_deref());
        let (active, line, mark, faint, hover) = (c("notes.row_active"), c("notes.line"), c("notes.mark"), c("palette.faint"), c("control.hover"));
        let Notes { rows, text, fx, .. } = self;
        let draw = |cv: &mut Canvas| {
            for (i, rw) in rows.iter().enumerate().skip(first) {
                let y = l.1 + rw.y - off;
                if y > l.1 + l.3 {
                    break;
                }
                let rr = (l.0, y, l.2 - 1.0, rw.h);
                if !cv.visible(rr.0, rr.1, rr.2, rr.3 + 1.0) {
                    continue;
                }
                if cur == Some(rw.id.as_str()) {
                    fill_rect(cv, rr.0, rr.1, rr.2, rr.3, active);
                }
                let hv = fx.get(Hit::Row(i as u16));
                if hv > 0.0 {
                    fill_rect(cv, rr.0, rr.1, rr.2, rr.3, fade(hover, 0.06 * hv));
                }
                fill_rect(cv, rr.0, rr.1 + rr.3, rr.2, 1.0, line);
                let mut x = l.0 + ROW_PAD;
                let ty = y + 27.0;
                if let Some(col) = note_color(&rw.color) {
                    fill_circle(cv, x + 4.0, ty - 5.0, 4.0, col);
                    x += 16.0;
                }
                let end = text.draw(cv, &rw.title, x, ty, 14.0, Weight::Medium, fg);
                if rw.pinned && !trash {
                    icons::pin(cv, end + 12.0, ty - 5.0, 14.0, dim);
                }
                let mut sy = ty + SUB_LH + 1.0;
                let sx = l.0 + ROW_PAD;
                for (s, hits) in &rw.sub {
                    for &(a, b) in hits {
                        let hx = sx + text.width(&s[..a], 12.5, Weight::Regular);
                        let hw = text.width(&s[a..b], 12.5, Weight::Regular);
                        fill_rrect(cv, hx - 1.0, sy - 12.0, hw + 2.0, 16.0, 3.0, mark);
                    }
                    text.draw(cv, s, sx, sy, 12.5, Weight::Regular, dim);
                    sy += SUB_LH;
                }
                text.draw(cv, &rw.meta, sx, y + rw.h - 12.0, 10.5, Weight::Mono, faint);
            }
        };
        if clip_within(cv, l) {
            let mut draw = draw;
            draw(cv);
        } else {
            clipped(cv, l, draw);
        }
        self.list_scroll.paint_bar(cv, l);
    }

    fn paint_note(&mut self, cv: &mut Canvas, n: R) {
        let fg = c("palette.text");
        let dim = c("palette.muted");
        let Some(cur) = self.cur.as_ref() else {
            let y = (n.1 + n.3 * 0.32).round();
            let y = draw_centered(&mut self.text, cv, i18n::t("plugin.notes.empty.noNote"), n, y, 15.0, Weight::Medium, fg);
            draw_centered(&mut self.text, cv, i18n::t("plugin.notes.empty.noNoteBody"), n, y + 4.0, 13.0, Weight::Regular, dim);
            return;
        };
        let (trashed, archived, color) = (cur.trashed, cur.archived, note_color(&cur.color));
        let bar = self.lay.bar;
        let cy = bar.1 + bar.3 / 2.0;
        if self.panes.is_stacked() {
            let r = (bar.0 + 6.0, cy - 17.0, 34.0, 34.0);
            self.hits.push((r, Hit::Back));
            panes::back_button(cv, r.0 + 17.0, cy, self.fx.get(Hit::Back));
        }
        if !trashed {
            let r = self.lay.seg;
            self.hits.push(((r.0, r.1, r.2 / 2.0, r.3), Hit::Mode(false)));
            self.hits.push(((r.0 + r.2 / 2.0, r.1, r.2 / 2.0, r.3), Hit::Mode(true)));
            if cv.visible(r.0, r.1, r.2, r.3) {
                let icons_only = r.2 < 100.0;
                let labels = if icons_only { ["", ""] } else { [i18n::t("plugin.notes.mode.write"), i18n::t("plugin.notes.mode.read")] };
                let fx = &self.fx;
                widgets::segmented(cv, &mut self.text, r, &labels, self.read_mode as usize, |i| fx.get(Hit::Mode(i == 1)));
                if icons_only {
                    let th = theme::current();
                    let (on, off) = (th.color("control.button_text"), th.color("palette.text"));
                    let (wc, rc) = if self.read_mode { (off, on) } else { (on, off) };
                    icons::pencil(cv, r.0 + r.2 * 0.25, r.1 + r.3 / 2.0, 17.0, wc);
                    icons::eye(cv, r.0 + r.2 * 0.75, r.1 + r.3 / 2.0, 18.0, rc);
                }
            }
        }
        // The save status steps back when the pane is narrow.
        let st = self.lay.status;
        if cv.visible(st.0, st.1, st.2, st.3) && self.status_shown(bar.2) {
            let (s, col) = match self.status {
                Status::None => ("", dim),
                Status::Saved => (i18n::t("plugin.notes.status.saved"), dim),
                Status::Error => (i18n::t("plugin.notes.status.error"), c("palette.danger")),
            };
            if !s.is_empty() {
                let s = self.text.fit(&s.to_uppercase(), 10.5, Weight::Mono, st.2);
                self.text.draw(cv, &s, st.0, st.1 + 14.0, 10.5, Weight::Mono, col);
            }
        }
        // The actions, then the formatting row: what does not fit folds into More.
        {
            let Notes { bar, fmt_bar, hits, .. } = self;
            hits.extend(bar.hits().map(|(r, h)| (r, h.unwrap_or(Hit::More(BAR)))));
            hits.extend(fmt_bar.hits().map(|(r, h)| (r, h.unwrap_or(Hit::More(FMT)))));
        }
        {
            let accent = c("palette.accent");
            let (acts, k) = note_actions_of(self.cur.as_ref());
            let Notes { bar, text, fx, .. } = self;
            bar.paint_with(cv, text, &acts[..k], |h| fx.get(h), fx.get(Hit::More(BAR)), |cv, _, id, x, y, fg| match id {
                Hit::Color => {
                    match color {
                        Some(col) => fill_circle(cv, x, y, 8.0, col),
                        None => icons::palette(cv, x, y, 20.0, fg),
                    }
                    true
                }
                Hit::Archive => {
                    icons::archive(cv, x, y, 20.0, if archived { accent } else { fg });
                    true
                }
                _ => false,
            });
        }
        if let Some(f) = self.lay.fmt {
            let Notes { fmt_bar, text, fx, .. } = self;
            fmt_bar.paint(cv, text, &format_actions(), |h| fx.get(h), fx.get(Hit::More(FMT)));
            fill_rect(cv, n.0, f.1 + f.3, n.2, 1.0, c("notes.line"));
        }
        // The page: colour stripe, title, meta, source and rendered note.
        if let Some(col) = color {
            let s = self.lay.stripe;
            fill_rrect(cv, s.0, s.1, s.2, s.3, 1.5, col);
        }
        self.title.paint(cv, &mut self.text, &self.title_ph);
        let m = self.lay.meta;
        if cv.visible(m.0, m.1, m.2, m.3) && !self.meta.is_empty() {
            let s = self.text.fit(&self.meta, 12.0, Weight::Regular, m.2);
            self.text.draw(cv, &s, m.0, m.1 + 13.0, 12.0, Weight::Regular, dim);
        }
        if self.lay.body.is_some() {
            self.body.paint(cv, &mut self.text, i18n::t("plugin.notes.editor.placeholder"));
        }
        if let Some(p) = self.lay.preview {
            if self.lay.body.is_some() {
                fill_rect(cv, p.0 - 16.0, p.1, 1.0, p.3, c("notes.line"));
            }
            self.paint_preview(cv, p);
        }
    }

    fn paint_preview(&mut self, cv: &mut Canvas, r: R) {
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let off = self.preview_scroll.offset();
        let Notes { preview, text, .. } = self;
        let Some(p) = preview.as_ref() else { return };
        let maxw = (r.2 - 10.0).max(60.0);
        let draw = |cv: &mut Canvas| {
            if p.lines.is_empty() {
                text.draw(cv, i18n::t("plugin.notes.editor.emptyPreview"), r.0, r.1 + 16.0 - off, md::SIZE, Weight::Regular, c("palette.muted"));
            } else {
                md::paint(cv, text, &p.lines, (r.0, r.1 - off), r, maxw, &md::Colors::current());
            }
        };
        if clip_within(cv, r) {
            let mut draw = draw;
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
        match md::hit(&p.lines, x - r.0, y - r.1 + self.preview_scroll.offset())? {
            md::Hit::Task(line) => Some(PreviewHit::Task(line)),
            md::Hit::Link(l) => p.links.get(l as usize).map(|u| PreviewHit::Link(u.clone())),
            md::Hit::Tag(t) => p.tags.get(t as usize).map(|t| PreviewHit::Tag(t.clone())),
        }
    }

    fn paint_popup(&mut self, cv: &mut Canvas) {
        let panel = c("palette.panel");
        match &self.popup {
            Popup::None => {}
            Popup::Color(anchor) => {
                let (cols, size, gap) = (5usize, 28.0, 8.0);
                let pw = cols as f32 * size + (cols - 1) as f32 * gap + 24.0;
                let ph = 2.0 * size + gap + 24.0;
                let x = (anchor.0 + anchor.2 - pw).clamp(8.0, self.w - pw - 8.0).round();
                let r = (x, anchor.1 + anchor.3 + 4.0, pw, ph);
                widgets::card(cv, r, 14.0, panel);
                let cur = self.cur.as_ref().map_or("", |n| n.color.as_str());
                for (i, (name, rgb)) in COLORS.iter().enumerate() {
                    let (col, row) = (i % cols, i / cols);
                    let sr = (r.0 + 12.0 + col as f32 * (size + gap), r.1 + 12.0 + row as f32 * (size + gap), size, size);
                    self.hits.push((sr, Hit::Swatch(i as u8)));
                    let (scx, scy) = (sr.0 + size / 2.0, sr.1 + size / 2.0);
                    if *name == cur {
                        fill_circle(cv, scx, scy, size / 2.0 + 2.0, c("palette.accent"));
                        fill_circle(cv, scx, scy, size / 2.0, panel);
                    }
                    let rad = size / 2.0 - 3.0 + self.fx.get(Hit::Swatch(i as u8));
                    if name.is_empty() {
                        fill_circle(cv, scx, scy, rad, c("control.field_border"));
                        fill_circle(cv, scx, scy, rad - 1.5, panel);
                        fill_rect(cv, scx - rad * 0.6, scy - 0.6, rad * 1.2, 1.2, c("palette.muted"));
                    } else {
                        fill_circle(cv, scx, scy, rad, rgba(rgb.0, rgb.1, rgb.2, 1.0));
                    }
                }
            }
            Popup::Menu { items, r, .. } => {
                widgets::card(cv, *r, 12.0, panel);
                for (i, it) in items.iter().enumerate() {
                    let ir = (r.0 + 6.0, r.1 + 6.0 + i as f32 * 34.0, r.2 - 12.0, 32.0);
                    self.hits.push((ir, Hit::MenuItem(i as u8)));
                    widgets::highlight(cv, ir, 8.0, 0.1, self.fx.get(Hit::MenuItem(i as u8)));
                    let col = if it.danger { c("palette.danger") } else { c("palette.text") };
                    self.text.draw(cv, it.label, ir.0 + 12.0, ir.1 + 21.0, 13.5, Weight::Regular, col);
                }
            }
            Popup::Confirm { msg, ok, .. } => {
                fill_rect(cv, 0.0, 0.0, self.w, self.h, fade(c("palette.shade"), 0.35));
                let pw = (self.w - 32.0).min(380.0).round();
                let lines = wrap_lines(&self.text, msg, 14.5, Weight::Regular, pw - 40.0, 4);
                let ph = 24.0 + lines.len() as f32 * 21.0 + 24.0 + 36.0 + 20.0;
                let r = (((self.w - pw) / 2.0).round(), ((self.h - ph) / 2.0).round(), pw, ph);
                widgets::card(cv, r, 16.0, panel);
                let mut y = r.1 + 24.0 + 15.0;
                for &(a, b, _) in &lines {
                    self.text.draw(cv, &msg[a..b], r.0 + 20.0, y, 14.5, Weight::Regular, c("palette.text"));
                    y += 21.0;
                }
                let by = r.1 + r.3 - 20.0 - 36.0;
                let bw = ((pw - 40.0 - 10.0) / 2.0).round();
                let cancel = (r.0 + 20.0, by, bw, 36.0);
                let okr = (r.0 + r.2 - 20.0 - bw, by, bw, 36.0);
                self.hits.push((cancel, Hit::ConfirmCancel));
                self.hits.push((okr, Hit::ConfirmOk));
                widgets::button(cv, &mut self.text, cancel, i18n::t("plugin.notes.confirm.cancel"), widgets::ButtonKind::Secondary, self.fx.get(Hit::ConfirmCancel));
                let th = theme::current();
                let bg = mix(th.color("palette.danger"), th.color("palette.text"), 0.12 * self.fx.get(Hit::ConfirmOk));
                fill_rrect(cv, okr.0, okr.1, okr.2, okr.3, th.num("style.control_radius").min(18.0), bg);
                let label = self.text.fit(ok, 14.0, Weight::Medium, okr.2 - 16.0);
                let lw = self.text.width(&label, 14.0, Weight::Medium);
                self.text.draw(cv, &label, (okr.0 + (okr.2 - lw) / 2.0).round(), okr.1 + 23.0, 14.0, Weight::Medium, rgba(255, 255, 255, 1.0));
            }
        }
    }

    fn paint_toast(&mut self, cv: &mut Canvas) {
        let Some(r) = self.toast_rect() else { return };
        if !cv.visible(r.0 - 12.0, r.1 - 12.0, r.2 + 24.0, r.3 + 24.0) {
            return;
        }
        let Some((msg, _, error)) = &self.toast else { return };
        widgets::card(cv, r, r.3 / 2.0, c("notes.toast"));
        let col = if *error { c("palette.danger") } else { c("palette.text") };
        let s = self.text.fit(msg, 13.0, Weight::Regular, r.2 - 34.0);
        self.text.draw(cv, &s, r.0 + 18.0, r.1 + 24.0, 13.0, Weight::Regular, col);
    }

    // ---------- Input ----------

    fn open_menu(&mut self, cx: &mut Cx<Self>, items: Vec<MenuItem>, target: Option<String>, at: (f32, f32), above: f32) {
        let mw = items.iter().map(|i| self.text.width(i.label, 13.5, Weight::Regular)).fold(150.0, f32::max) + 40.0;
        let mh = items.len() as f32 * 34.0 + 12.0;
        let x = at.0.clamp(8.0, (self.w - mw - 8.0).max(8.0));
        let y = if at.1 + mh > self.h - 8.0 { (above - mh - 4.0).max(8.0) } else { at.1 };
        self.popup = Popup::Menu { items, target, r: (x.round(), y.round(), mw.round(), mh) };
        self.fx.reset();
        cx.mark(self.id);
    }

    /// The right-click menu of a row.
    fn row_menu(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(row) = self.rows.get(i) else { return };
        let id = row.id.clone();
        let t = i18n::t;
        let item = |key: &'static str, act: Act, danger: bool| MenuItem { label: t(key), act, danger };
        let items = if self.view == ViewId::Trash {
            vec![item("plugin.notes.action.restore", Act::Restore, false), item("plugin.notes.action.purge", Act::Purge, true)]
        } else {
            vec![
                item(if row.pinned { "plugin.notes.action.unpin" } else { "plugin.notes.action.pin" }, Act::Pin, false),
                item(if row.archived { "plugin.notes.action.unarchive" } else { "plugin.notes.action.archive" }, Act::Archive, false),
                item("plugin.notes.export.markdown", Act::ExportMd, false),
                item("plugin.notes.export.copy", Act::CopyMd, false),
                item("plugin.notes.action.delete", Act::Delete, true),
            ]
        };
        let (x, y) = self.pointer;
        self.open_menu(cx, items, Some(id), (x, y), y);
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
            Hit::Close => self.quit(cx),
            Hit::New => self.new_note(cx),
            Hit::Import => self.ask_import(cx),
            Hit::SideToggle => {
                // Stacked, the drawer opens over the list.
                self.panes.reset();
                self.side_open = !self.side_open;
                self.relayout(cx);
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
                    let msg = i18n::t("plugin.notes.confirm.emptyTrash").to_string();
                    self.popup = Popup::Confirm { msg, ok: i18n::t("plugin.notes.action.emptyTrash"), act: Confirm::EmptyTrash };
                    self.fx.reset();
                    cx.mark(self.id);
                }
            }
            Hit::Back => {
                self.flush(cx);
                let id = self.cur_id();
                self.panes.back();
                self.set_focus(cx, Focus::None);
                self.drop_if_empty(id);
                self.load_list(cx);
                self.relayout(cx);
            }
            Hit::Mode(read) => self.set_mode(cx, read),
            Hit::Pin => self.toggle_pin(cx, None),
            Hit::Color => {
                if let Some(r) = self.tool_anchor(Hit::Color) {
                    self.popup = Popup::Color(r);
                    self.fx.reset();
                    cx.mark(self.id);
                }
            }
            Hit::Archive => self.toggle_archive(cx, None),
            Hit::Export => {
                if let Some(r) = self.tool_anchor(Hit::Export) {
                    let t = i18n::t;
                    let items = vec![
                        MenuItem { label: t("plugin.notes.export.markdown"), act: Act::ExportMd, danger: false },
                        MenuItem { label: t("plugin.notes.export.copy"), act: Act::CopyMd, danger: false },
                    ];
                    self.open_menu(cx, items, None, (r.0 + r.2 - 220.0, r.1 + r.3 + 4.0), r.1);
                }
            }
            Hit::Delete => self.trash_note(cx, None),
            Hit::Restore => self.restore_note(cx, None),
            Hit::Purge => self.ask_purge(cx, None),
            Hit::Format(f) => self.format(cx, f),
            Hit::Swatch(i) => self.set_color(cx, i as usize),
            Hit::MenuItem(i) => {
                let popup = std::mem::replace(&mut self.popup, Popup::None);
                cx.mark(self.id);
                if let Popup::Menu { items, target, .. } = popup {
                    if let Some(it) = items.get(i as usize) {
                        self.menu_act(cx, it.act, target);
                    }
                }
            }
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
                    let (acts, k) = self.note_actions();
                    self.bar.menu_action(&acts[..k], i as usize)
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
        if let Some(i) = self.rows.iter().position(|r| r.id == id) {
            let (top, bottom) = (self.rows[i].y, self.rows[i].y + self.rows[i].h);
            if self.list_scroll.reveal(top, bottom) {
                if let Some(l) = self.lay.list {
                    cx.mark_area(self.id, l);
                }
            }
        }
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
            return self.set_focus(cx, Focus::None);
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
                cx.mark_area(self.id, self.lay.search);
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
    /// The top bar's window menu: the sidebar's views, New and Import, then
    /// the open note's actions.
    fn menu_list(&self) -> Vec<(Hit, chrome::MenuEntry)> {
        let mut v: Vec<(Hit, chrome::MenuEntry)> = ViewId::ALL
            .into_iter()
            .map(|id| (Hit::View(id), chrome::MenuEntry::section(0, id.label(), None, self.view == id && self.tag.is_none())))
            .collect();
        v.push((Hit::New, chrome::MenuEntry::action(0, i18n::t("plugin.notes.action.new"), Some("ui/plus"))));
        v.push((Hit::Import, chrome::MenuEntry::action(0, i18n::t("plugin.notes.action.import"), Some("ui/upload"))));
        let (acts, n) = note_actions_of(self.cur.as_ref());
        v.extend(chrome::from_actions(&acts[..n]));
        v
    }
}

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

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        if w as f32 != self.w {
            // The drawer belongs to the layout it was opened in.
            self.side_open = false;
        }
        self.w = w as f32;
        self.h = h as f32;
        self.panes.resize(self.w);
        self.layout();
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
        let free = matches!(self.popup, Popup::None) && !self.bar.menu_open() && !self.fmt_bar.menu_open() && !self.panes.running() && self.drag == Focus::None;
        let covered = self.lay.side.filter(|_| self.lay.side_over).is_some_and(|s| inside(s, self.pointer.0, self.pointer.1));
        if self.pinned.is_open() || free && !covered {
            // The row belongs to the list: not there while a note covers it.
            self.pinned.view = if self.pane_live(Pane::List) { R::default() } else { (0.0, 0.0, self.w, HEADER) };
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
                if self.bar.menu_open() || self.fmt_bar.menu_open() {
                    match self.hit_at(x, y) {
                        Some(h @ Hit::MoreRow(..)) if button == BTN_LEFT => self.press(cx, h),
                        _ => {
                            self.close_more(cx);
                        }
                    }
                    return;
                }
                if !matches!(self.popup, Popup::None) {
                    match self.hit_at(x, y) {
                        Some(h @ (Hit::Swatch(_) | Hit::MenuItem(_) | Hit::ConfirmOk | Hit::ConfirmCancel)) if button == BTN_LEFT => self.press(cx, h),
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
                let side_cover = self.lay.side.filter(|_| self.lay.side_over).is_some_and(|s| inside(s, x, y));
                let note_open = self.cur.is_some() && self.lay.note.is_some() && !side_cover && self.pane_live(Pane::Note);
                // The editors take the presses inside them.
                let editors = [(Focus::Search, self.lay.search, true), (Focus::Title, self.lay.title, note_open), (Focus::Body, self.lay.body.unwrap_or_default(), note_open)];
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
                        ta.press(x, y, false, text);
                        if let Some(r) = ta.take_damage() {
                            cx.mark_area(id, r);
                        }
                        self.drag = f;
                        return;
                    }
                }
                if let Some(ph) = self.lay.preview.filter(|r| inside(*r, x, y) && !side_cover && self.pane_live(Pane::Note)).and_then(|_| self.preview_hit(x, y)) {
                    match ph {
                        PreviewHit::Task(line) => self.toggle_task(cx, line),
                        PreviewHit::Link(url) => open_link(&url),
                        PreviewHit::Tag(t) => self.set_tag(cx, Some(t)),
                    }
                    return;
                }
                match hit {
                    Some(h) => self.press(cx, h),
                    // The header stands for a title bar: dragging it moves the window.
                    None if y < HEADER => cx.begin_move(id),
                    None => {
                        if self.lay.side_over && !side_cover {
                            self.side_open = false;
                            self.relayout(cx);
                        } else if self.focus == Focus::Search {
                            self.set_focus(cx, Focus::None);
                        }
                    }
                }
            }
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                if let Some(s) = self.lay.side.filter(|r| inside(*r, x, y)) {
                    if self.side_scroll.by(dy) {
                        cx.mark_area(id, s);
                    }
                } else if let Some(l) = self.lay.list.filter(|r| inside(*r, x, y) && self.pane_live(Pane::List)) {
                    if self.list_scroll.by(dy) {
                        cx.mark_area(id, l);
                    }
                } else if let Some(b) = self.lay.body.filter(|r| inside(*r, x, y)) {
                    if self.body.scroll_by(dy) {
                        cx.mark_area(id, b);
                    }
                } else if let Some(p) = self.lay.preview.filter(|r| inside(*r, x, y)) {
                    if self.preview_scroll.by(dy) {
                        cx.mark_area(id, p);
                    }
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
                    self.set_focus(cx, Focus::Search);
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
                keys::code::ESC if self.side_open => {
                    self.side_open = false;
                    self.relayout(cx);
                }
                keys::code::ESC if self.panes.is_stacked() && self.panes.top() == Pane::Note => self.press(cx, Hit::Back),
                keys::code::ENTER if self.cur.is_some() && self.lay.body.is_some() => self.set_focus(cx, Focus::Body),
                _ => {
                    // Typing outside the editors searches.
                    if let Some(ch) = k.text().filter(|_| !k.alt) {
                        self.set_focus(cx, Focus::Search);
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
            cx.mark_area(self.id, (0.0, HEADER, self.w, self.h - HEADER));
        }
        if self.save_at.is_some_and(|t| now >= t) {
            self.flush(cx);
        }
        if self.search_at.is_some_and(|t| now >= t) {
            self.search_at = None;
            self.list_scroll.reset();
            if self.panes.is_stacked() && self.panes.reset() {
                self.layout();
            }
            self.load_list(cx);
        }
        if self.preview_at.is_some_and(|t| now >= t) {
            self.preview_at = None;
            self.ensure_preview();
            if let Some(r) = self.lay.preview {
                cx.mark_area(self.id, r);
            }
        }
        if self.toast.as_ref().is_some_and(|t| now >= t.1) {
            if let Some(r) = self.toast_rect() {
                cx.mark_area(self.id, inflate(r, 14.0));
            }
            self.toast = None;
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
        for (s, r) in [(&self.list_scroll, self.lay.list), (&self.side_scroll, self.lay.side), (&self.preview_scroll, self.lay.preview)] {
            if let Some(r) = r.filter(|_| s.running()) {
                cx.mark_area(self.id, r);
            }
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
            || self.side_scroll.running()
            || self.preview_scroll.running()
            || self.body.scrolling()
            || self.chooser.as_ref().is_some_and(|(fc, _)| fc.animating())
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        [self.save_at, self.search_at, self.preview_at, self.toast.as_ref().map(|t| t.1), self.pinned.wake_in().map(|d| now + d)]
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
        self.rows_w = -1.0;
        self.preview_key = (u64::MAX, 0.0);
        self.layout();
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
        let id = cx.open_window(WindowSpec { app_id: APP, title, size: (980, 580), min_size: (360, 420) });
        cx.set_window_controls(id, Some(HEADER / 2.0));
        let style = |size: f32, weight: Weight, line_h: f32, single_line: bool| TaStyle { size, weight, line_h, pad: (0.0, if single_line { 0.0 } else { 2.0 }), single_line, framed: false };
        let mut me = Notes {
            id,
            w: 980.0,
            h: 580.0,
            text: Text::new(),
            db,
            view: ViewId::Notes,
            tag: None,
            search: TextArea::new(style(13.5, Weight::Regular, 30.0, true)),
            search_at: None,
            rows: Vec::new(),
            rows_w: -1.0,
            list_scroll: Scroll::default(),
            counts: [0; 4],
            count_labels: Default::default(),
            tags: Vec::new(),
            side_scroll: Scroll::default(),
            pinned: Pinned::new(APP, false),
            cur: None,
            title: TextArea::new(style(24.0, Weight::Medium, 38.0, true)),
            body: TextArea::new(style(13.5, Weight::Mono, 22.0, false)),
            title_ph: String::new(),
            meta: String::new(),
            dirty: false,
            save_at: None,
            status: Status::None,
            read_mode,
            preview: None,
            preview_key: (u64::MAX, 0.0),
            preview_at: None,
            preview_scroll: Scroll::default(),
            focus: Focus::None,
            side_open: false,
            panes: PaneStack::new(&[Pane::List, Pane::Note]),
            bar: {
                let mut b = Toolbar::new(Align::End);
                (b.gap, b.icon_w, b.icon_size) = (2.0, 32.0, 20.0);
                b
            },
            fmt_bar: {
                let mut b = Toolbar::new(Align::Start);
                (b.gap, b.icon_w, b.icon_size) = (2.0, 32.0, 20.0);
                b
            },
            lay: Lay::default(),
            hits: Vec::new(),
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
            drag: Focus::None,
            popup: Popup::None,
            toast: None,
            clip: Clipboard::connect(),
            clip_local: String::new(),
            paste_to: Focus::None,
            chooser: None,
        };
        me.layout();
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
    fn colors_have_swatches() {
        assert!(note_color("").is_none());
        assert!(note_color("teal").is_some());
        assert_eq!(COLORS.len(), store::COLORS.len());
        for (name, _) in COLORS {
            assert!(store::COLORS.contains(&name));
        }
    }
}
