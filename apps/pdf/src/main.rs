//! lite-pdf: read any PDF, comment on it (highlight, underline, strike,
//! notes, text boxes, drawing, shapes, links), add a header and footer or a
//! watermark, organise its pages, undo every change.
//!
//! Ported from LiteAura's PDF plugin: the same core (lite-pdf-core: PdfCraft's
//! annotations, page marks and page organisation, the plugin's find and
//! replace), the same translations (`i18n/`) and the same window, drawn with
//! lite-ui instead of pdf.js: a bar (the documents menu, the title, page
//! arrows, zoom, find, the markup tools, the Comments panel, undo and redo,
//! save), the pages in one scrolling column ([`lite_ui::pages`]), the page
//! rail with thumbnails or the bookmarks beside it ([`lite_ui::pagestrip`]),
//! and the Comments panel. Narrow (700 px or less) the rail runs across the
//! top and the panels slide over the pages ([`lite_ui::panes`]).
//!
//! Pages are drawn by PdfCraft's renderer on worker threads ([`render`]):
//! the thumbnail of each visible page first, standing in for it, then the page
//! sharp at the zoom (in tiles at deep zooms); nothing else is drawn, and the
//! pixels live in a bounded LRU. Opening a 300-page file reads only the page
//! sizes before the first page is asked for; bookmarks, links and comments
//! come after, from a worker ([`jobs`]). Edits run on a worker too and keep
//! the old version for Undo ([`doc`]); Save writes the file.
//!
//! Keyboard: Ctrl+O open, Ctrl+S save, Ctrl+Shift+S save a copy, Ctrl+F find
//! (Enter, F3 and Shift+F3 step), Ctrl+Z and Ctrl+Y (Ctrl+Shift+Z) undo and
//! redo, Ctrl+= and Ctrl+- zoom, Ctrl+0 fit the width, Page Up and Down, Home
//! and End, the arrows, Ctrl+C copies the selected text, C, T, D, R and L arm
//! the markup tools (LiteAura's keys), Escape steps back.

mod doc;
mod edit;
mod icons;
mod input;
mod jobs;
mod mcp;
mod render;
mod search;
mod store;
mod view;
mod widget;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::clipboard::Clipboard;
use lite_ui::compact::Toolbar;
use lite_ui::dialog::{Confirm, Form, Prompt};
use lite_ui::feedback::{Empty, Toast};
use lite_ui::field::TextField;
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Filter, Options};
use lite_ui::geom::inflate;
use lite_ui::menu::ContextMenu;
use lite_ui::pages::PageView;
use lite_ui::pagestrip::PageStrip;
use lite_ui::panes::PaneStack;
use lite_ui::scroll::Scroll;
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{i18n, Canvas, Key, Text, R};

use doc::Doc;
use edit::Op;
use jobs::{Answer, Jobs};
use render::{Done, Key as RKey, Renderer};
use search::Search;

pub const APP: &str = "lite-pdf";

/// LiteAura's zoom steps (percent; 100 % is one pixel per point).
pub const ZOOMS: [f32; 7] = [50.0, 75.0, 100.0, 120.0, 150.0, 200.0, 300.0];
const POLL: Duration = Duration::from_millis(8);
pub const FIND_DELAY: Duration = Duration::from_millis(250);

pub fn t(key: &'static str) -> &'static str {
    i18n::t(key)
}

/// The widgets show the recent PDFs: tell them something changed.
pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

/// Gives the heap pages freed by the workers (parsing, rendering) back to the
/// system: glibc keeps them otherwise, and a big document leaves tens of MB.
pub fn trim_heap() {
    #[cfg(target_env = "gnu")]
    // SAFETY: malloc_trim only walks glibc's own arenas.
    unsafe {
        libc::malloc_trim(0);
    }
}

fn timing() -> bool {
    std::env::var_os("LITE_PDF_TIMING").is_some()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    Side,
    Prev,
    PageBox,
    Next,
    ZoomOut,
    ZoomBox,
    ZoomIn,
    Fit,
    Find,
    Note,
    TextBox,
    Draw,
    Shape,
    Link,
    Comments,
    Outline,
    Undo,
    Redo,
    Save,
    SaveAs,
    Print,
    Open,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Act(Act),
    More,
    MoreRow(u8),
    DocMenu,
    PageBox,
    ZoomBox,
    SideTab(Side),
    Thumb(usize),
    Row(usize),
    Comment(usize),
    CommentEdit(usize),
    CommentReply(usize),
    CommentDelete(usize),
    MarkRemove(usize),
    Back,
    FindField,
    FindClear,
    FindPrev,
    FindNext,
    FindClose,
    ModeDone,
    ShapeBox,
    ShapeOval,
    Color(usize),
    SelAct(SelAct),
    InkSave,
    InkDiscard,
    EmptyOpen,
    Recent(usize),
    Page,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Side {
    Pages,
    Outline,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Pane {
    Doc,
    Comments,
    Outline,
}

/// What a click on the page does (LiteAura's markup tools).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Select,
    Note,
    Text,
    Draw,
    Shape,
    Link,
}

/// The selection bar's actions.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SelAct {
    Highlight,
    Underline,
    Strike,
    Comment,
    Link,
    Copy,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Zoom {
    Width,
    Page,
    Fixed(f32),
}

/// Selected text: glyphs `anchor..=head` (either order) of a page's text layer.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sel {
    pub page: usize,
    pub anchor: usize,
    pub head: usize,
}

impl Sel {
    pub fn range(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head) + 1
    }
}

/// A press being dragged.
#[derive(Clone, Debug, PartialEq)]
pub enum Drag {
    /// Selecting text from a point (page points; the text layer may still be coming).
    Text { page: usize, from: (f32, f32) },
    /// A rectangle for a shape or a link (page points).
    Rect { page: usize, from: (f32, f32), to: (f32, f32) },
    /// A freehand stroke.
    Ink,
    /// A thumbnail in the rail.
    Thumb,
    /// Panning the page with the middle button.
    Pan { last: (f32, f32) },
}

pub enum Ask {
    /// Drop the unsaved changes, then open this file (or close the window: `None`).
    Discard(Option<PathBuf>),
}

pub enum Dialog {
    Confirm(Confirm, Ask),
    Prompt(Prompt, PromptFor),
    Form(Form, FormFor),
}

#[derive(Clone, Debug)]
pub enum PromptFor {
    /// A comment at a point (page points) or on a selection.
    Note { page: usize, at: (f32, f32) },
    SelComment { page: usize, rects: Vec<[f32; 4]> },
    TextBox { page: usize, at: (f32, f32) },
    /// A link over a rectangle (page view points).
    Link { page: usize, rect: [f32; 4] },
    Watermark,
    GoTo,
    EditComment(usize),
    Reply(usize),
}

#[derive(Clone, Copy, Debug)]
pub enum FormFor {
    HeaderFooter,
    Replace,
}

#[derive(Debug)]
pub enum Choose {
    Open,
    SaveAs,
    Extract(usize),
    Merge,
}

pub enum MenuFor {
    Doc(Vec<PathBuf>),
    Page(usize),
    Selection,
    Zoom,
}

/// Menu item ids.
pub mod cmd {
    pub const OPEN: u32 = 1;
    pub const SAVE: u32 = 2;
    pub const SAVE_AS: u32 = 3;
    pub const MERGE: u32 = 4;
    pub const HEADER_FOOTER: u32 = 5;
    pub const WATERMARK: u32 = 6;
    pub const REPLACE: u32 = 7;
    pub const OUTLINE: u32 = 8;
    pub const PRINT: u32 = 9;
    pub const ROT_LEFT: u32 = 20;
    pub const ROT_RIGHT: u32 = 21;
    pub const DUPLICATE: u32 = 22;
    pub const INSERT: u32 = 23;
    pub const EARLIER: u32 = 24;
    pub const LATER: u32 = 25;
    pub const EXTRACT: u32 = 26;
    pub const DELETE_PAGE: u32 = 27;
    pub const PREV: u32 = 28;
    pub const NEXT: u32 = 29;
    pub const COPY: u32 = 30;
    pub const HIGHLIGHT: u32 = 31;
    pub const ZOOM_WIDTH: u32 = 40;
    pub const ZOOM_PAGE: u32 = 41;
    /// LiteAura's zoom steps, `ZOOM + i`.
    pub const ZOOM: u32 = 50;
    pub const RECENT: u32 = 100;
}

/// LiteAura's markup colours (the plugin's swatches).
pub const COLORS: [[f32; 3]; 5] = [[0.898, 0.282, 0.302], [0.961, 0.651, 0.137], [0.188, 0.643, 0.424], [0.231, 0.510, 0.965], [0.086, 0.098, 0.114]];

/// Where everything is (worked out on resize and when the chrome changes).
#[derive(Default)]
pub struct Lay {
    pub compact: bool,
    pub header: R,
    pub doc_btn: R,
    pub title: R,
    pub bar: R,
    pub page_box: R,
    pub zoom_box: R,
    pub strip: R,
    pub find: R,
    pub mode: R,
    pub body: R,
    pub side: R,
    pub side_tabs: R,
    pub pages: R,
    pub panel: R,
    pub parts: Vec<(R, Hit)>,
    pub empty: R,
}

pub struct FindBar {
    pub open: bool,
    pub field: TextField,
    pub search: Search,
    pub due: Option<Instant>,
}

pub struct Pdf {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    pub doc: Option<Doc>,
    /// A file being read: its path, since when, the page to show.
    pub loading: Option<(PathBuf, Instant, usize)>,
    pub error: Option<String>,
    pub render: Renderer,
    pub jobs: Jobs,
    pub view: PageView,
    pub strip: PageStrip,
    pub zoom: Zoom,
    pub side: Side,
    pub side_open: bool,
    pub panel_open: bool,
    pub nav: PaneStack<Pane>,
    pub outline_scroll: Scroll,
    pub panel_scroll: Scroll,
    pub bar: Toolbar<Act>,
    pub lay: Lay,
    pub fx: Fades<Hit>,
    pub mode: Mode,
    pub oval: bool,
    pub color: usize,
    pub sel: Option<Sel>,
    pub drag: Option<Drag>,
    /// Strokes being drawn (page points) and their page.
    pub ink: Vec<Vec<[f32; 2]>>,
    pub ink_page: usize,
    pub find: FindBar,
    pub menu: Option<(ContextMenu, MenuFor)>,
    pub dialog: Option<Dialog>,
    pub chooser: Option<(FileChooser, Choose)>,
    pub toast: Toast,
    pub empty: Empty,
    pub clip: Option<Clipboard>,
    /// An edit or a save is running: its label (the spinner shows).
    pub busy: Option<(String, Instant)>,
    /// Edits asked for while another ran: they follow in order.
    pub queue: std::collections::VecDeque<Op>,
    /// Old pictures of the pages, standing in after an edit until the new ones come.
    pub stale: HashMap<RKey, Rc<Pixmap>>,
    /// The comment the panel points at (its index in the list).
    pub focus_comment: Option<usize>,
    pub page_label: String,
    pub zoom_label: String,
    pub recent: Vec<store::Recent>,
    pub has_focus: bool,
    pub started: Instant,
    /// First frame and first sharp page, logged once.
    pub timing: (bool, bool),
    pub pointer: (f32, f32),
    pub last_click: Option<(Instant, f32, f32, u8)>,
    pub author: String,
}

impl Pdf {
    fn new(id: Id, started: Instant) -> Pdf {
        let mut bar = Toolbar::new(lite_ui::compact::Align::End);
        bar.gap = 2.0;
        Pdf {
            id,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            doc: None,
            loading: None,
            error: None,
            render: Renderer::default(),
            jobs: Jobs::new().expect("a socket pair"),
            view: PageView::default(),
            strip: PageStrip::new(render::THUMB_PX),
            zoom: Zoom::Width,
            side: Side::Pages,
            side_open: true,
            panel_open: false,
            nav: PaneStack::new(&[Pane::Doc, Pane::Comments, Pane::Outline]),
            outline_scroll: Scroll::default(),
            panel_scroll: Scroll::default(),
            bar,
            lay: Lay::default(),
            fx: Fades::default(),
            mode: Mode::Select,
            oval: false,
            color: 0,
            sel: None,
            drag: None,
            ink: Vec::new(),
            ink_page: 0,
            find: FindBar { open: false, field: TextField::new(""), search: Search::default(), due: None },
            menu: None,
            dialog: None,
            chooser: None,
            toast: Toast::default(),
            empty: Empty::default(),
            clip: None,
            busy: None,
            queue: std::collections::VecDeque::new(),
            stale: HashMap::new(),
            focus_comment: None,
            page_label: String::new(),
            zoom_label: String::new(),
            recent: Vec::new(),
            has_focus: true,
            started,
            timing: (false, false),
            pointer: (0.0, 0.0),
            last_click: None,
            author: edit::author(),
        }
    }

    // ---------- Messages ----------

    pub fn toast(&mut self, cx: &mut Cx<Self>, msg: String, error: bool) {
        if let Some(r) = self.toast.rect {
            cx.mark_area(self.id, inflate(r, 16.0));
        }
        self.toast.show(msg, error);
        let r = self.toast.place(&self.text, self.w, self.h);
        cx.mark_area(self.id, inflate(r, 16.0));
    }

    // ---------- Opening ----------

    /// Opens `path` (asking first when the open document has unsaved changes).
    pub fn open_path(&mut self, cx: &mut Cx<Self>, path: PathBuf, force: bool) {
        if !force && self.doc.as_ref().is_some_and(|d| d.dirty() && d.path != path) {
            let name = self.doc.as_ref().map(|d| d.name()).unwrap_or_default();
            let msg = i18n::tf("plugin.pdf.dialog.discard", &[("name", &name)]);
            self.ask(cx, Confirm::new(msg, t("plugin.pdf.dialog.discardOk"), t("plugin.pdf.edit.cancel"), true), Ask::Discard(Some(path)));
            return;
        }
        let page = if self.doc.as_ref().is_some_and(|d| d.path == path) { self.view.current() } else { 0 };
        self.loading = Some((path.clone(), Instant::now(), page));
        self.jobs.open(path);
        cx.mark(self.id);
    }

    fn opened(&mut self, cx: &mut Cx<Self>, path: PathBuf, result: Result<(Arc<Vec<u8>>, Vec<pdfcraft_render::PageInfo>), String>, millis: u128) {
        let Some((want, since, page)) = self.loading.take() else { return };
        if want != path {
            self.loading = Some((want, since, page));
            return;
        }
        match result {
            Err(e) => {
                let name = store::title_of(&path);
                self.toast(cx, format!("{} ({name}: {e})", t("plugin.pdf.toast.openFailed")), true);
                if self.doc.is_none() {
                    self.error = Some(e);
                }
            }
            Ok((bytes, pages)) => {
                if timing() {
                    eprintln!("{APP}: read and scanned {} pages in {millis} ms", pages.len());
                }
                let same = self.doc.as_ref().is_some_and(|d| d.path == path);
                let n = pages.len();
                self.render.open(bytes.clone());
                self.stale.clear();
                self.queue.clear();
                self.doc = Some(Doc::new(path.clone(), bytes, pages));
                self.error = None;
                self.sel = None;
                self.ink.clear();
                self.focus_comment = None;
                if !same {
                    self.view.jump(0.0, 0.0);
                    self.panel_scroll.reset();
                    self.outline_scroll.reset();
                }
                self.after_pages(cx, if same { Some(page) } else { None });
                self.load_extras();
                store::touch(&path, n);
                self.recent = store::recent();
                notify_widgets();
                let title = format!("{} – PDF", store::title_of(&path));
                cx.set_title(self.id, &title);
                if self.find.search.active() {
                    let q = self.find.field.text().to_string();
                    self.find.search.start(&q, n, 0);
                }
            }
        }
        self.relayout(cx);
    }

    /// The structure, comments and marks of the present version, from workers.
    fn load_extras(&mut self) {
        let Some(d) = &self.doc else { return };
        self.jobs.info(d.gen, d.bytes.clone());
        self.jobs.comments(d.gen, d.bytes.clone());
    }

    /// The page list changed (opened, edited): the view, the rail, the zoom.
    fn after_pages(&mut self, cx: &mut Cx<Self>, keep_page: Option<usize>) {
        let Some(d) = &self.doc else { return };
        let (x, y) = self.view.offset();
        let last = d.pages.len().saturating_sub(1);
        self.view.set_pages(d.sizes());
        self.strip.set_pages(d.sizes(), d.pages.iter().map(|p| p.label.clone()).collect());
        self.apply_zoom(None);
        if let Some(p) = keep_page {
            self.view.jump(x, y);
            if self.view.current() != p.min(last) {
                self.view.go_to(p.min(last), 0.0);
            }
        }
        self.sync_page(cx);
        cx.mark(self.id);
    }

    // ---------- Zoom and pages ----------

    pub fn zoom_value(&self) -> f32 {
        match self.zoom {
            Zoom::Width => self.view.fit_width().min(2.0),
            Zoom::Page => self.view.fit_page(self.view.current()),
            Zoom::Fixed(z) => z,
        }
    }

    pub fn apply_zoom(&mut self, anchor: Option<(f32, f32)>) {
        let z = self.zoom_value();
        self.view.set_zoom(z, anchor);
        self.zoom_label = format!("{}%", (self.view.zoom() * 100.0).round());
    }

    pub fn set_zoom(&mut self, cx: &mut Cx<Self>, zoom: Zoom, anchor: Option<(f32, f32)>) {
        self.zoom = zoom;
        self.apply_zoom(anchor);
        self.relayout(cx);
    }

    /// One step in LiteAura's zoom list.
    pub fn zoom_by(&mut self, cx: &mut Cx<Self>, dir: i32, anchor: Option<(f32, f32)>) {
        let pct = self.view.zoom() * 100.0;
        let next = if dir > 0 { ZOOMS.iter().copied().find(|&z| z > pct + 0.5).unwrap_or(400.0) } else { ZOOMS.iter().rev().copied().find(|&z| z < pct - 0.5).unwrap_or(25.0) };
        self.set_zoom(cx, Zoom::Fixed((next / 100.0).clamp(0.25, 4.0)), anchor);
    }

    pub fn go_page(&mut self, cx: &mut Cx<Self>, page: usize, y: f32) {
        let n = self.view.len();
        if n == 0 {
            return;
        }
        self.view.go_to(page.min(n - 1), y);
        self.sync_page(cx);
        cx.mark_area(self.id, self.lay.pages);
    }

    /// The page shown changed: the rail and the bar follow.
    pub fn sync_page(&mut self, cx: &mut Cx<Self>) {
        let n = self.view.len();
        let cur = self.view.current();
        let label = if n == 0 { String::new() } else { format!("{} / {n}", cur + 1) };
        if label != self.page_label {
            self.page_label = label;
            cx.mark_area(self.id, self.lay.header);
        }
        if self.strip.active != cur {
            let old = self.strip.active;
            self.strip.active = cur;
            for p in [old, cur] {
                if let Some(r) = self.strip.slot(p) {
                    cx.mark_area(self.id, inflate(r, 16.0));
                }
            }
            if self.strip.reveal(cur) {
                cx.mark_area(self.id, self.lay.strip);
            }
        }
        self.want();
    }

    /// Tells the renderer what is wanted now (most urgent first).
    pub fn want(&mut self) {
        let Some(d) = &self.doc else { return };
        let z = self.view.zoom();
        let sk = render::scale_key(z);
        let mut px: Vec<(RKey, f32, Option<pdfcraft_render::Tile>)> = Vec::new();
        let vis = self.view.visible();
        let v = self.view.view();
        let thumb = |i: usize| (RKey::Thumb(i), render::thumb_scale(d.pages[i].width), None);
        for i in vis.clone() {
            if !self.render.has(RKey::Page(i, sk)) {
                px.push(thumb(i));
            }
        }
        for i in vis.clone() {
            let p = &d.pages[i];
            if render::tiled(p.width, p.height, z) {
                let Some(r) = self.view.page_rect(i) else { continue };
                let vis_r = (v.0 - r.0, v.1 - r.1, v.2, v.3);
                for (c, row, tile) in render::tiles_in(p.width, p.height, z, vis_r) {
                    px.push((RKey::Tile(i, sk, c, row), z, Some(tile)));
                }
            } else {
                px.push((RKey::Page(i, sk), z, None));
            }
        }
        if self.side_shown() {
            for i in self.strip.visible() {
                px.push(thumb(i));
            }
        }
        // The pages just after and before, for reading on, while they fit beside
        // the visible ones: one that does not would push another out.
        let mut room = render::pages_kept();
        for i in vis.clone() {
            let p = &d.pages[i];
            if !render::tiled(p.width, p.height, z) {
                room = room.saturating_sub(render::page_bytes(p.width, p.height, z));
            }
        }
        for i in [vis.end, vis.start.wrapping_sub(1)] {
            if let Some(p) = d.pages.get(i) {
                let size = render::page_bytes(p.width, p.height, z);
                if !render::tiled(p.width, p.height, z) && size <= room {
                    room -= size;
                    px.push((RKey::Page(i, sk), z, None));
                }
            }
        }
        let mut texts: Vec<usize> = Vec::new();
        if matches!(self.mode, Mode::Select | Mode::Link) {
            texts.extend(vis.clone());
        }
        texts.extend_from_slice(self.find.search.wanted());
        self.render.want(&px, &texts);
    }

    pub fn side_shown(&self) -> bool {
        self.doc.is_some() && self.side_open && (self.side == Side::Pages || self.lay.compact)
    }

    // ---------- Edits ----------

    /// Runs `op` on the document on a worker; the window goes on.
    pub fn edit(&mut self, cx: &mut Cx<Self>, op: Op) {
        let Some(d) = &self.doc else { return };
        if self.busy.is_some() {
            self.queue.push_back(op);
            return;
        }
        self.busy = Some((t(op.label_key()).to_string(), Instant::now()));
        self.jobs.edit(d.gen, d.bytes.clone(), op, self.author.clone());
        cx.mark_area(self.id, self.lay.header);
    }

    fn edited(&mut self, cx: &mut Cx<Self>, gen: u64, op: Op, result: jobs::EditResult) {
        self.busy = None;
        cx.mark_area(self.id, self.lay.header);
        self.edited_one(cx, gen, op, result);
        if let Some(next) = self.queue.pop_front() {
            self.edit(cx, next);
        }
    }

    fn edited_one(&mut self, cx: &mut Cx<Self>, gen: u64, op: Op, result: jobs::EditResult) {
        let Some(d) = &mut self.doc else { return };
        if d.gen != gen {
            return;
        }
        match result {
            Err(e) => {
                let msg = if e.is_empty() { t("plugin.pdf.toast.editFailed").to_string() } else { format!("{}: {e}", t("plugin.pdf.toast.editFailed")) };
                self.toast(cx, msg, true);
            }
            Ok((bytes, pages, replaced)) => {
                if let Op::Replace { old, .. } = &op {
                    if replaced == 0 {
                        let msg = i18n::tf("plugin.pdf.toast.notFound", &[("text", old)]);
                        self.toast(cx, msg, true);
                        return;
                    }
                }
                let label = t(op.label_key()).to_string();
                let keep = op.keeps_pages() && pages.len() == d.pages.len();
                d.commit(label, bytes.clone(), pages);
                self.new_bytes(cx, bytes, keep);
                let msg = match &op {
                    Op::Replace { .. } => i18n::tp("plugin.pdf.toast.replaced", replaced as i64, &[("count", &replaced.to_string())]),
                    Op::DeletePages(p) if p.len() == 1 => i18n::tf("plugin.pdf.toast.pageDeleted", &[("page", &(p[0] + 1).to_string())]),
                    Op::InsertBlank { .. } => t("plugin.pdf.toast.pageAdded").to_string(),
                    Op::Merge(_) => t("plugin.pdf.toast.merged").to_string(),
                    Op::Watermark { .. } => t("plugin.pdf.toast.watermarkApplied").to_string(),
                    Op::HeaderFooter(_) => t("plugin.pdf.toast.hfApplied").to_string(),
                    Op::Ink { .. } => t("plugin.pdf.toast.drawingSaved").to_string(),
                    Op::DeleteComment { .. } => t("plugin.pdf.toast.commentDeleted").to_string(),
                    Op::RemoveMarks(_) => t("plugin.pdf.toast.markRemoved").to_string(),
                    Op::Annotate { kind, .. } => i18n::tf("plugin.pdf.toast.annotAdded", &[("kind", &kind_label(kind))]),
                    _ => String::new(),
                };
                if !msg.is_empty() {
                    self.toast(cx, msg, false);
                }
            }
        }
    }

    /// The document has new bytes (an edit, undo, redo): pictures and what was
    /// read from the old bytes are made again.
    fn new_bytes(&mut self, cx: &mut Cx<Self>, bytes: Arc<Vec<u8>>, keep: bool) {
        if keep {
            self.stale = self.render.reopen_keep(bytes);
        } else {
            self.stale.clear();
            self.render.open(bytes);
        }
        self.sel = None;
        self.focus_comment = None;
        let page = self.view.current();
        self.after_pages(cx, Some(page));
        self.load_extras();
        if self.find.search.active() {
            let q = self.find.field.text().to_string();
            self.find.search.start(&q, self.view.len(), page);
        }
        self.relayout(cx);
    }

    /// Undo (or redo) one step of the window's history.
    pub fn step(&mut self, cx: &mut Cx<Self>, redo: bool) {
        if self.busy.is_some() {
            return;
        }
        let Some(d) = &mut self.doc else { return };
        let Some((label, bytes)) = d.step(redo) else { return };
        match doc::scan(&bytes) {
            Ok(pages) => {
                let keep = pages.len() == d.pages.len() && pages.iter().zip(&d.pages).all(|(a, b)| a.width == b.width && a.height == b.height && a.rotation == b.rotation);
                d.changed(pages);
                self.new_bytes(cx, bytes, keep);
                let msg = i18n::tf(if redo { "plugin.pdf.toast.redone" } else { "plugin.pdf.toast.undone" }, &[("what", &label)]);
                self.toast(cx, msg, false);
            }
            Err(e) => self.toast(cx, e, true),
        }
    }

    // ---------- Saving ----------

    pub fn save(&mut self, cx: &mut Cx<Self>) {
        let Some(d) = &self.doc else { return };
        if !d.dirty() || self.busy.is_some() {
            return;
        }
        self.busy = Some((t("plugin.pdf.status.saving").to_string(), Instant::now()));
        self.jobs.save(d.path.clone(), d.bytes.clone(), false);
        cx.mark_area(self.id, self.lay.header);
    }

    fn saved(&mut self, cx: &mut Cx<Self>, path: PathBuf, bytes: Arc<Vec<u8>>, copy: bool, result: Result<(), String>) {
        self.busy = None;
        match result {
            Err(e) => self.toast(cx, format!("{}: {e}", t("plugin.pdf.toast.saveFailed")), true),
            Ok(()) => {
                let name = store::title_of(&path);
                if !copy {
                    if let Some(d) = &mut self.doc {
                        d.saved = bytes;
                        d.path = path.clone();
                        d.mtime = doc::mtime(&path);
                        let title = format!("{name} – PDF");
                        cx.set_title(self.id, &title);
                    }
                }
                store::touch(&path, if copy { 1 } else { self.view.len() });
                self.recent = store::recent();
                notify_widgets();
                self.toast(cx, i18n::tf("plugin.pdf.toast.extracted", &[("title", &name)]), false);
            }
        }
        self.relayout(cx);
    }

    // ---------- Dialogs ----------

    pub fn ask(&mut self, cx: &mut Cx<Self>, mut c: Confirm, what: Ask) {
        c.layout(&self.text, self.w, self.h);
        self.dialog = Some(Dialog::Confirm(c, what));
        cx.mark(self.id);
    }

    pub fn prompt(&mut self, cx: &mut Cx<Self>, msg: &str, value: &str, what: PromptFor) {
        self.find.field.focused = false;
        let mut p = Prompt::new(msg.to_string(), value, t("plugin.pdf.edit.apply"), t("plugin.pdf.edit.cancel"));
        p.layout(&self.text, self.w, self.h);
        self.dialog = Some(Dialog::Prompt(p, what));
        cx.mark(self.id);
    }

    pub fn form(&mut self, cx: &mut Cx<Self>, mut f: Form, what: FormFor) {
        self.find.field.focused = false;
        f.layout(&self.text, self.w, self.h);
        self.dialog = Some(Dialog::Form(f, what));
        cx.mark(self.id);
    }

    pub fn choose(&mut self, cx: &mut Cx<Self>, opts: Options, what: Choose) {
        let start = self.doc.as_ref().and_then(|d| d.path.parent().map(Path::to_path_buf)).unwrap_or_else(documents);
        let mut fc = FileChooser::open(opts.filter(Filter::new("PDF", &["pdf"])).start(start));
        fc.layout(&self.text, self.w, self.h);
        self.chooser = Some((fc, what));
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
                let saving = t("plugin.pdf.status.saving").to_string();
                match what {
                    Choose::Open => self.open_path(cx, p, false),
                    Choose::SaveAs => {
                        if let Some(d) = &self.doc {
                            self.busy = Some((saving, Instant::now()));
                            self.jobs.save(p, d.bytes.clone(), false);
                        }
                    }
                    Choose::Extract(page) => {
                        if let Some(d) = &self.doc {
                            self.busy = Some((saving, Instant::now()));
                            self.jobs.extract(d.bytes.clone(), page, p);
                        }
                    }
                    Choose::Merge => self.jobs.read_other(p),
                }
            }
        }
    }

    pub fn open_dialog(&mut self, cx: &mut Cx<Self>) {
        self.choose(cx, Options::open(false).title(t("plugin.pdf.menu.importPdf")), Choose::Open);
    }

    pub fn save_as_dialog(&mut self, cx: &mut Cx<Self>) {
        let Some(d) = &self.doc else { return };
        let name = d.name();
        self.choose(cx, Options::save(&name), Choose::SaveAs);
    }

    /// Hands the document as it is on screen to the print dialog.
    pub fn print(&mut self, cx: &mut Cx<Self>) {
        let Some(d) = self.doc.as_ref().filter(|_| lite_core::print::available()) else { return };
        if !d.dirty() {
            lite_core::print::file(&d.path);
        } else if let Err(e) = lite_core::print::bytes(&d.name(), &d.bytes) {
            self.toast(cx, format!("{}: {e}", t("plugin.pdf.toast.saveFailed")), true);
        }
    }

    pub fn close_window(&mut self, cx: &mut Cx<Self>, force: bool) {
        if !force && self.doc.as_ref().is_some_and(Doc::dirty) {
            let name = self.doc.as_ref().map(|d| d.name()).unwrap_or_default();
            let msg = i18n::tf("plugin.pdf.dialog.discard", &[("name", &name)]);
            self.ask(cx, Confirm::new(msg, t("plugin.pdf.dialog.discardOk"), t("plugin.pdf.edit.cancel"), true), Ask::Discard(None));
            return;
        }
        cx.quit();
    }

    // ---------- Selection ----------

    /// The selected text (lines joined as on the page).
    pub fn selected_text(&mut self) -> Option<String> {
        let s = self.sel?;
        let t = self.render.text(s.page)?;
        Some(t.text_of(s.range()))
    }

    pub fn selection_rects(&mut self) -> Vec<[f32; 4]> {
        let Some(s) = self.sel else { return Vec::new() };
        self.render.text(s.page).map(|t| t.line_rects(s.range())).unwrap_or_default()
    }

    pub fn copy(&mut self, cx: &mut Cx<Self>) {
        let Some(s) = self.selected_text() else { return };
        if s.is_empty() {
            return;
        }
        if let Some(c) = &mut self.clip {
            c.set(s);
        }
        self.toast(cx, t("plugin.pdf.toast.copied").to_string(), false);
    }

    /// A selection bar action.
    pub fn sel_act(&mut self, cx: &mut Cx<Self>, a: SelAct) {
        let Some(s) = self.sel else { return };
        let rects = self.selection_rects();
        let Some(d) = &self.doc else { return };
        let user: Vec<[f32; 4]> = rects.iter().map(|r| d.user_rect(s.page, *r)).collect();
        let mark = |kind: &str| Op::Annotate { page: s.page, kind: kind.into(), rects: user.clone(), text: String::new(), color: None, font_size: 12.0 };
        match a {
            SelAct::Highlight => self.edit(cx, mark("highlight")),
            SelAct::Underline => self.edit(cx, mark("underline")),
            SelAct::Strike => self.edit(cx, mark("strikeout")),
            SelAct::Comment => self.prompt(cx, t("plugin.pdf.dialog.noteText"), "", PromptFor::SelComment { page: s.page, rects: user }),
            SelAct::Link => {
                let u = union(&rects);
                self.prompt(cx, t("plugin.pdf.dialog.linkUrl"), "https://", PromptFor::Link { page: s.page, rect: u });
            }
            SelAct::Copy => self.copy(cx),
        }
        if a != SelAct::Copy {
            self.sel = None;
        }
        cx.mark_area(self.id, self.lay.pages);
    }

    // ---------- Find ----------

    pub fn open_find(&mut self, cx: &mut Cx<Self>) {
        if self.doc.is_none() {
            return;
        }
        if !self.find.open {
            self.find.open = true;
            if let Some(s) = self.selected_text().filter(|s| !s.contains('\n') && s.len() < 100) {
                self.find.field.set(&s);
                self.find.due = Some(Instant::now());
            }
        }
        self.find.field.focused = true;
        self.relayout(cx);
    }

    pub fn close_find(&mut self, cx: &mut Cx<Self>) {
        self.find.open = false;
        self.find.field.focused = false;
        self.find.search.clear();
        self.find.due = None;
        self.relayout(cx);
    }

    pub fn run_find(&mut self) {
        self.find.due = None;
        let q = self.find.field.text().to_string();
        let from = self.view.current();
        self.find.search.start(&q, self.view.len(), from);
        // Pages whose text is already here count at once.
        let have: Vec<usize> = self.find.search.wanted().to_vec();
        for p in have {
            if let Some(text) = self.render.text(p) {
                self.find.search.add(p, &text);
            }
        }
        self.want();
    }

    /// Steps to the next (previous) match and shows it.
    pub fn find_step(&mut self, cx: &mut Cx<Self>, back: bool) {
        if self.find.due.is_some() {
            self.run_find();
        }
        if self.find.search.step(back).is_some() {
            self.show_match(cx);
        }
        cx.mark_area(self.id, self.lay.find);
    }

    fn show_match(&mut self, cx: &mut Cx<Self>) {
        if let Some(m) = self.find.search.current_match().cloned() {
            self.view.reveal(m.page, union(&m.rects));
            self.sync_page(cx);
            cx.mark_area(self.id, self.lay.pages);
        }
    }

    // ---------- Modes and panels ----------

    pub fn set_mode(&mut self, cx: &mut Cx<Self>, m: Mode) {
        let m = if self.mode == m { Mode::Select } else { m };
        self.mode = m;
        self.ink.clear();
        self.drag = None;
        self.sel = None;
        self.relayout(cx);
    }

    pub fn toggle_panel(&mut self, cx: &mut Cx<Self>, pane: Pane) {
        if self.nav.is_stacked() {
            if self.nav.top() == pane {
                self.nav.back();
            } else {
                self.nav.show(pane);
            }
        } else if pane == Pane::Comments {
            self.panel_open = !self.panel_open;
        } else {
            self.side_open = !(self.side_open && self.side == Side::Outline);
            self.side = Side::Outline;
        }
        self.relayout(cx);
    }

    // ---------- Background answers ----------

    fn answers(&mut self, cx: &mut Cx<Self>) {
        for a in self.jobs.take() {
            match a {
                Answer::Opened { path, result, millis } => self.opened(cx, path, result, millis),
                Answer::Info { gen, outline, links, labels } => {
                    if let Some(d) = &mut self.doc {
                        if d.gen == gen {
                            if labels.len() == d.pages.len() {
                                for (p, l) in d.pages.iter_mut().zip(labels) {
                                    p.label = l;
                                }
                                let labels = d.pages.iter().map(|p| p.label.clone()).collect();
                                self.strip.set_pages(d.sizes(), labels);
                            }
                            d.outline = Some(outline);
                            d.links = links;
                            cx.mark(self.id);
                        }
                    }
                }
                Answer::Comments { gen, comments, marks } => {
                    if let Some(d) = &mut self.doc {
                        if d.gen == gen {
                            d.comments = Some(comments);
                            d.marks = marks;
                            self.relayout(cx);
                        }
                    }
                }
                Answer::Edited { gen, op, result } => self.edited(cx, gen, op, result),
                Answer::Saved { path, bytes, copy, result } => self.saved(cx, path, bytes, copy, result),
                Answer::Other { result } => match result {
                    Ok(b) => self.edit(cx, Op::Merge(b)),
                    Err(e) => self.toast(cx, format!("{}: {e}", t("plugin.pdf.toast.mergeFailed")), true),
                },
            }
        }
        if !self.render.busy() && self.jobs.running == 0 {
            trim_heap();
        }
    }

    fn rendered(&mut self, cx: &mut Cx<Self>) {
        let done = self.render.poll();
        if done.is_empty() {
            return;
        }
        let z = render::scale_key(self.view.zoom());
        let mut find_changed = false;
        for d in done {
            match d {
                Done::Pixels(key, ms) => {
                    let page = key.page();
                    match key {
                        RKey::Page(p, s) => {
                            if s == z {
                                self.stale.retain(|k, _| k.page() != p || matches!(k, RKey::Thumb(_)));
                            }
                            if !self.timing.1 && p == 0 {
                                self.timing.1 = true;
                                if timing() {
                                    eprintln!("{APP}: page 1 sharp {} ms after start (render {ms} ms)", self.started.elapsed().as_millis());
                                }
                            }
                        }
                        RKey::Thumb(p) => {
                            self.stale.remove(&RKey::Thumb(p));
                            if let Some(r) = self.strip.picture(p) {
                                cx.mark_area(self.id, inflate(r, 16.0));
                            }
                        }
                        RKey::Tile(..) => {}
                    }
                    if let Some(r) = self.view.page_rect(page) {
                        cx.mark_area(self.id, r);
                    }
                }
                Done::Text(p) => {
                    if self.find.search.running() {
                        if let Some(text) = self.render.text(p) {
                            find_changed |= self.find.search.add(p, &text);
                        }
                    }
                    if let Some(Drag::Text { page, from }) = self.drag.clone() {
                        if page == p && self.sel.is_none() {
                            self.start_selection(page, from);
                        }
                    }
                }
                Done::Failed(key, _) => {
                    if let Some(r) = self.view.page_rect(key.page()) {
                        cx.mark_area(self.id, r);
                    }
                }
            }
        }
        // Pages without text are skipped by the search.
        let failed: Vec<usize> = self.find.search.wanted().iter().copied().filter(|&p| self.render.text_failed(p)).collect();
        for p in failed {
            self.find.search.skip(p);
            find_changed = true;
        }
        if find_changed {
            // The first match found is shown.
            if self.find.search.hits.len() == 1 && self.find.search.current == Some(0) {
                self.show_match(cx);
            }
            cx.mark_area(self.id, self.lay.find);
            cx.mark_area(self.id, self.lay.pages);
        }
        self.want();
        // Everything asked for has come: the workers' scratch memory goes back.
        if !self.render.busy() && self.jobs.running == 0 {
            trim_heap();
        }
    }

    /// A press on text: the selection starts at the nearest glyph.
    pub fn start_selection(&mut self, page: usize, at: (f32, f32)) {
        if let Some(t) = self.render.text(page) {
            if let Some(g) = t.nearest(at.0, at.1) {
                self.sel = Some(Sel { page, anchor: g, head: g });
            }
        }
    }

    // ---------- Commands ----------

    pub fn command(&mut self, cx: &mut Cx<Self>, msg: &str) {
        let msg = msg.trim();
        if let Some(p) = msg.strip_prefix("open ") {
            self.open_path(cx, PathBuf::from(p.trim()), false);
        } else if let Some(p) = msg.strip_prefix("changed ") {
            // The assistant wrote the file: a clean copy reloads.
            let p = PathBuf::from(p.trim());
            if self.doc.as_ref().is_some_and(|d| d.path == p && !d.dirty()) {
                self.open_path(cx, p, true);
            }
            self.recent = store::recent();
            cx.mark(self.id);
        } else if msg == "refresh" {
            self.recent = store::recent();
            cx.mark(self.id);
        } else if let Some(d) = msg.strip_prefix("debug ") {
            input::debug(self, cx, d);
        }
    }

    /// The file changed on disk while the window was away: reload a clean copy.
    fn check_disk(&mut self, cx: &mut Cx<Self>) {
        let Some(d) = &self.doc else { return };
        if self.loading.is_some() || d.dirty() {
            return;
        }
        let now = doc::mtime(&d.path);
        if now.is_some() && now != d.mtime {
            let p = d.path.clone();
            self.open_path(cx, p, true);
        }
    }
}

/// A rectangle around all of `rects`.
pub fn union(rects: &[[f32; 4]]) -> [f32; 4] {
    rects.iter().copied().reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]).unwrap_or_default()
}

/// A markup kind as the toasts name it (LiteAura's labels).
pub fn kind_label(kind: &str) -> String {
    let key = match kind {
        "highlight" => "plugin.pdf.annot.highlight",
        "squiggly" => "plugin.pdf.annot.squiggly",
        "ink" => "plugin.pdf.annot.ink",
        "underline" => "plugin.pdf.annot.underline",
        "strikeout" | "strike" => "plugin.pdf.annot.strikeout",
        "note" | "text" => "plugin.pdf.annot.note",
        "free_text" | "freetext" => "plugin.pdf.annot.textBox",
        "link" => "plugin.pdf.annot.link",
        "box" | "square" => "plugin.pdf.annot.box",
        "oval" | "circle" => "plugin.pdf.annot.oval",
        _ => return kind.to_string(),
    };
    t(key).to_string()
}

/// Where a chooser starts with no document open.
pub fn documents() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let d = home.join("Documents");
    if d.is_dir() {
        d
    } else {
        home
    }
}

// ---------- the App ----------

impl Pdf {
    /// The top bar's window menu: the bar's actions but the page and zoom
    /// boxes, which are fields.
    fn menu_list(&self) -> Vec<(Act, lite_ui::chrome::MenuEntry)> {
        use lite_ui::chrome::{MenuEntry, Spot, Title};
        let mut v = lite_ui::chrome::from_actions(&view::actions_of(self, "", "", true));
        v.retain(|(a, _)| !matches!(a, Act::PageBox | Act::ZoomBox));
        // One press of Fit goes from the page's width to the whole page and back.
        let fit = if self.zoom == Zoom::Width { "plugin.pdf.zoom.fitPage" } else { "plugin.pdf.zoom.fitWidth" };
        v.push((Act::Fit, MenuEntry::action(0, t(fit), Some("ui/expand")).disabled(self.doc.is_none())));
        // The tools' tips are "Name: what to do (key)"; the menu shows the name, and
        // the key beside it.
        for (_, e) in v.iter_mut().filter(|(a, _)| tool_key(*a).is_some()) {
            e.label = tool_name(&e.label).to_string();
        }
        // Open comes first in its menu, the zoom before the panels, undo before find.
        v.sort_by_key(|(a, _)| match a {
            Act::Open | Act::ZoomIn | Act::Undo => 0,
            Act::Save | Act::ZoomOut | Act::Redo => 1,
            Act::SaveAs | Act::Fit => 2,
            _ => 3,
        });
        lite_ui::chrome::arrange(v, |a| match a {
            Act::Open => Spot::new(Title::File).keys("Ctrl+O"),
            Act::Save => Spot::new(Title::File).keys("Ctrl+S").line(),
            Act::SaveAs => Spot::new(Title::File).keys("Ctrl+Shift+S"),
            Act::Print => Spot::new(Title::File).keys("Ctrl+P").line(),
            Act::Undo => Spot::new(Title::Edit).keys("Ctrl+Z"),
            Act::Redo => Spot::new(Title::Edit).keys("Ctrl+Shift+Z"),
            Act::Find => Spot::new(Title::Edit).keys("Ctrl+F").line(),
            Act::Note | Act::TextBox | Act::Draw | Act::Shape | Act::Link => Spot::new(Title::Insert).keys(tool_key(*a).unwrap_or("")),
            Act::Prev => Spot::new(Title::Go).keys("←"),
            Act::Next => Spot::new(Title::Go).keys("→"),
            Act::ZoomIn => Spot::new(Title::View).keys("Ctrl++"),
            Act::ZoomOut => Spot::new(Title::View).keys("Ctrl+-"),
            Act::Side => Spot::new(Title::View).line(),
            Act::PageBox | Act::ZoomBox | Act::Fit | Act::Comments | Act::Outline => Spot::new(Title::View),
        })
    }
}

/// The key of a tool of the Insert menu.
fn tool_key(a: Act) -> Option<&'static str> {
    Some(match a {
        Act::Note => "C",
        Act::TextBox => "T",
        Act::Draw => "D",
        Act::Shape => "R",
        Act::Link => "L",
        _ => return None,
    })
}

/// The name in a tool's tip.
fn tool_name(tip: &str) -> &str {
    let end = tip.find(':').or_else(|| tip.rfind(" (")).unwrap_or(tip.len());
    tip[..end].trim_end()
}

impl App for Pdf {
    fn window_menu(&self, _id: Id) -> Vec<lite_ui::chrome::MenuEntry> {
        lite_ui::chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        if let Some(a) = lite_ui::chrome::pick(self.menu_list(), action) {
            input::act(self, cx, a);
            cx.mark(self.id);
        }
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        view::paint(self, cv);
        if !self.timing.0 {
            self.timing.0 = true;
            if timing() {
                eprintln!("{APP}: first frame {} ms after start", self.started.elapsed().as_millis());
            }
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.w = w as f32;
        self.h = h as f32;
        if let Some((fc, _)) = &mut self.chooser {
            fc.layout(&self.text, self.w, self.h);
        }
        match &mut self.dialog {
            Some(Dialog::Confirm(c, _)) => c.layout(&self.text, self.w, self.h),
            Some(Dialog::Prompt(p, _)) => p.layout(&self.text, self.w, self.h),
            Some(Dialog::Form(f, _)) => f.layout(&self.text, self.w, self.h),
            None => {}
        }
        self.menu = None;
        self.bar.close_menu();
        self.nav.resize(self.w);
        self.relayout(cx);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        self.close_window(cx, false);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, _id: Id, ev: Pointer) {
        input::pointer(self, cx, ev);
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        input::key(self, cx, k);
    }

    fn key_repeat(&self) -> bool {
        true
    }

    fn focus(&mut self, cx: &mut Cx<Self>, _id: Id, on: bool) {
        self.has_focus = on;
        if on {
            self.check_disk(cx);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        self.command(cx, msg);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        for k in self.fx.running() {
            if let Some(r) = view::rect_of(self, k) {
                cx.mark_area(self.id, inflate(r, 2.0));
            }
        }
        if self.render.busy() {
            self.rendered(cx);
        }
        if self.view.running() {
            self.sync_page(cx);
        }
        self.view.mark_scrolled(cx, self.id);
        if self.side_shown() && (self.lay.compact || self.side == Side::Pages) {
            self.strip.mark_scrolled(cx, self.id);
        }
        if self.strip.running() {
            self.want();
        }
        if self.outline_scroll.running() || self.panel_scroll.running() {
            cx.mark_area(self.id, self.lay.side);
            cx.mark_area(self.id, self.lay.panel);
        }
        if self.nav.tick() {
            cx.mark_area(self.id, self.lay.body);
        }
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.tick();
            self.chooser_event(cx, ev);
        }
        if self.toast.expire(now) {
            if let Some(r) = self.toast.rect {
                cx.mark_area(self.id, inflate(r, 16.0));
            }
        }
        if self.find.due.is_some_and(|t| now >= t) {
            self.run_find();
            cx.mark_area(self.id, self.lay.find);
            cx.mark_area(self.id, self.lay.pages);
        }
        if self.busy.is_some() {
            cx.mark_area(self.id, self.lay.header);
        }
        if self.loading.is_some() && self.doc.is_none() {
            cx.mark_area(self.id, self.lay.body);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx.current().is_some()
            || self.view.running()
            || self.strip.running()
            || self.outline_scroll.running()
            || self.panel_scroll.running()
            || self.nav.running()
            || self.chooser.as_ref().is_some_and(|(fc, _)| fc.animating())
            || self.busy.is_some()
            || (self.loading.is_some() && self.doc.is_none())
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut d: Vec<Duration> = [self.find.due, self.toast.deadline()].into_iter().flatten().map(|t| t.saturating_duration_since(now)).collect();
        if self.render.busy() {
            d.push(POLL);
        }
        d.into_iter().min()
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        let mut v = vec![self.jobs.fd()];
        if let Some(c) = &self.clip {
            v.push(c.fd());
            v.extend(c.paste_fd());
        }
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        if index == 0 {
            self.answers(cx);
            return;
        }
        let Some(c) = self.clip.as_mut() else { return };
        if index == 1 {
            c.dispatch();
        } else if let Some(s) = c.paste_ready() {
            if self.find.field.focused {
                self.find.field.insert(&s);
                self.find.due = Some(Instant::now() + FIND_DELAY);
                cx.mark_area(self.id, self.lay.find);
            }
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.relayout(cx);
    }
}

fn main() {
    // `lite-pdf --mcp`: the MCP server on stdin/stdout, no window.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    if args.first().map(String::as_str) == Some("--bench") {
        std::process::exit(render_bench(&args[1..]));
    }
    // `lite-pdf --page <n from 0> <px> <file>`: one page's pixels for Files.
    if args.first().map(String::as_str) == Some("--page") {
        std::process::exit(render::print_page(&args[1..]));
    }
    let started = Instant::now();
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    if args.first().map(String::as_str) == Some("--widgets") {
        return widget::run();
    }
    // `lite-pdf [file]`: a running window opens it; otherwise this one starts with it.
    let mut cmds: Vec<String> = Vec::new();
    for a in &args {
        if a.starts_with("debug ") || a.starts_with("open ") || a == "show" {
            cmds.push(a.clone());
        } else {
            cmds.push(format!("open {}", lite_core::open::arg_path(a).display()));
        }
    }
    if cmds.is_empty() {
        cmds.push("show".into());
    }
    if app::send(APP, &cmds[0]) {
        for c in &cmds[1..] {
            app::send(APP, c);
        }
        return;
    }
    app::run(APP, |cx: &mut Cx<Pdf>| {
        let id = cx.open_window(WindowSpec { app_id: APP, title: "PDF".to_string(), size: (980, 680), min_size: (320, 360) });
        cx.set_window_controls(id, Some(lite_ui::top::CY));
        let mut me = Pdf::new(id, started);
        me.clip = Clipboard::connect();
        me.recent = store::recent();
        for c in &cmds {
            me.command(cx, c);
        }
        me
    });
}

/// `lite-pdf --bench <file> [pages]`: how long reading, the page sizes, the
/// structure and the rendering of the first pages take, on this machine.
fn render_bench(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        eprintln!("usage: lite-pdf --bench <file.pdf> [pages]");
        return 2;
    };
    let n: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(3);
    let t0 = Instant::now();
    let bytes = match std::fs::read(path) {
        Ok(b) => Arc::new(b),
        Err(e) => {
            eprintln!("{path}: {e}");
            return 1;
        }
    };
    let read = t0.elapsed();
    let t1 = Instant::now();
    let pages = match doc::scan(&bytes) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{path}: {e}");
            return 1;
        }
    };
    let scan = t1.elapsed();
    println!("file: {} bytes, {} pages; read {:.1} ms, page sizes {:.1} ms", bytes.len(), pages.len(), read.as_secs_f64() * 1e3, scan.as_secs_f64() * 1e3);
    let mut r = pdfcraft_render::PageRenderer::new(bytes.clone(), pdfcraft_render::RenderConfig::default().on_screen());
    for (i, p) in pages.iter().enumerate().take(n) {
        let mut line = format!("page {}: {:.0}x{:.0} pt", i + 1, p.width, p.height);
        for (label, scale, preview) in [("thumb", render::thumb_scale(p.width), true), ("100%", 1.0, false), ("150%", 1.5, false)] {
            let t = Instant::now();
            let out = r.render(pdfcraft_render::RenderRequest { page: i, scale, preview, ..Default::default() });
            let _ = render::to_pixmap(out.width, out.height, &out.rgba);
            line += &format!(", {label} {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
        }
        let t = Instant::now();
        let text = r.render(pdfcraft_render::RenderRequest { page: i, kind: pdfcraft_render::RequestKind::Text, ..Default::default() });
        line += &format!(", text {:.1} ms ({} glyphs)", t.elapsed().as_secs_f64() * 1e3, text.text.map_or(0, |t| t.glyphs.len()));
        println!("{line}");
    }
    let t = Instant::now();
    let info = pdfcraft_render::inspect(bytes.clone(), None);
    println!("structure (bookmarks, links, labels): {:.1} ms, {} bookmarks", t.elapsed().as_secs_f64() * 1e3, info.map_or(0, |i| i.outline.len()));
    let t = Instant::now();
    let c = lite_pdf_core::craft::comments(&bytes).map_or(0, |c| c.len());
    println!("comments: {:.1} ms, {c}", t.elapsed().as_secs_f64() * 1e3);
    0
}
