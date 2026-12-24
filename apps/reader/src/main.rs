//! lite-reader: EPUB e-books, plain text, markdown, comics and reflowed PDFs,
//! with bookmarks, highlights and notes. Ported from LiteAura's Reader plugin.
//!
//! The same core (lite-reader-core: the book formats, the library store, the
//! PDF reflow, Discover), the same translations (`i18n/`) and the same window,
//! drawn with lite-ui: the library (the book being read in the head, the others
//! as cards, with filters, search, sort, import and the book menu), the Store
//! ([`shop`]: free books from the sources the user chooses) and the reading view
//! (the top with contents, search, bookmark, highlights, appearance, reading
//! aloud and the assistant, the pages in one or two columns or one scrolling column, the footer with the
//! chapter, the page and a seekable progress line, the side panel with
//! contents, bookmarks, highlights and search).
//!
//! A chapter is converted from its sanitized HTML ([`convert`], with the
//! publisher's CSS: [`css`]) and laid out on a worker ([`typeset`]); the
//! window keeps the chapter on screen and the two beside it, so turning a
//! page, even into the next chapter, is only painting. Covers and pictures
//! are decoded on another worker at the size they are drawn ([`pictures`]),
//! the library work (scans, imports, saving the place) on a third ([`jobs`]).
//!
//! Keyboard: the arrows, Page Up and Down, Space and Shift+Space turn pages,
//! Home and End go to the chapter's start and end, Ctrl+F searches the book
//! (the library in the library), Ctrl+D bookmarks the page, Ctrl+O imports,
//! Ctrl+C copies the selection, Escape steps back.

mod convert;
mod css;
mod data;
mod icons;
mod input;
mod jobs;
mod mcp;
mod pictures;
mod reading;
mod shop;
mod typeset;
mod view;
mod widget;
mod worker;

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_reader_core::book::Format;
use lite_reader_core::store::{self, BookRow, ListQuery, Position};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::clipboard::Clipboard;
use lite_ui::backdrop::Backdrops;
use lite_ui::dialog::{Confirm, Form, Prompt};
use lite_ui::feedback::{Empty, Toast};
use lite_ui::field::TextField;
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Filter, Options};
use lite_ui::geom::inflate;
use lite_ui::head::Head;
use lite_ui::menu::ContextMenu;
use lite_ui::panes::PaneStack;
use lite_ui::scroll::Scroll;
use lite_ui::top::{self, Top};
use lite_ui::{i18n, Canvas, Key, Text, Tint};

use data::{Settings, USER};
use reading::Open;
use typeset::{Answer as TAnswer, Job as TJob};
use worker::Worker;

pub const APP: &str = "lite-reader";
/// The voice daemon, which reads aloud.
const VOICE: &str = "lite-voice";
/// The place is saved this long after the page settles (LiteAura: 800 ms).
const SAVE_DELAY: Duration = Duration::from_millis(800);
pub const FIND_DELAY: Duration = Duration::from_millis(300);
pub const LIB_FIND_DELAY: Duration = Duration::from_millis(150);

pub fn t(key: &'static str) -> &'static str {
    i18n::t(key)
}

/// Gives the heap pages freed by the workers back to the system.
pub fn trim_heap() {
    #[cfg(target_env = "gnu")]
    // SAFETY: malloc_trim only walks glibc's own arenas.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// The window's own color, where no cover gives one.
const OWN: Tint = Tint::new(45.0, 0.06);
/// Characters read aloud at a time: the voice starts soon and stops soon.
const PASSAGE: usize = 260;

fn timing() -> bool {
    std::env::var_os("LITE_READER_TIMING").is_some()
}

/// Starts a program on its own (it outlives the window).
pub fn spawn_detached(prog: &str, arg: &Path) {
    let _ = std::process::Command::new("sh").arg("-c").arg(r#"setsid "$0" "$1" >/dev/null 2>&1 &"#).arg(prog).arg(arg).status();
}

/// The window's pages.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Page {
    Library,
    Store,
}

/// The book is read aloud by the voice daemon, a passage at a time.
#[derive(Default)]
pub struct Aloud {
    /// Where the next passage begins.
    at: u32,
    /// A passage is being spoken; else it waits for its chapter to be laid out.
    speaking: bool,
}

impl Aloud {
    /// From the page the book opens at.
    pub fn later() -> Aloud {
        Aloud { at: u32::MAX, speaking: false }
    }
}

/// The bar's actions.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    Import,
    Rescan,
    Sort,
    Contents,
    Search,
    Bookmark,
    Highlights,
    Appearance,
    Assistant,
    Original,
    Aloud,
    AddCatalog,
}

/// The side panel's tabs (LiteAura's order).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Tab {
    Contents,
    Bookmarks,
    Highlights,
    Search,
}

pub const TABS: [Tab; 4] = [Tab::Contents, Tab::Bookmarks, Tab::Highlights, Tab::Search];

/// The appearance popover's controls.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Look {
    Theme(u8),
    Font(u8),
    Smaller,
    Larger,
    Tighter,
    Looser,
    Margins(u8),
    Layout(u8),
    Justify,
    BookStyles,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Act(Act),
    More,
    MoreRow(u8),
    Back,
    Go(Page),
    /// The search button of the top.
    Find,
    HeadAct(u8),
    /// The head of the library, beside its actions.
    HeadArea,
    /// The filters and the order (the lists, in the Store).
    View,
    ShopSource(u8),
    ShopNav(u16),
    ShopItem(u32),
    ShopMore,
    LibSearch,
    LibSearchClear,
    Card(usize),
    EmptyImport,
    Page,
    Track,
    NoteClose,
    PanelTab(u8),
    PanelClose,
    Row(usize),
    RowDelete(usize),
    Export,
    FindField,
    FindClear,
    Look(Look),
    SelColor(u8),
    SelNote,
    SelCopy,
    SelAsk,
    FootGo,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Book,
    Panel,
}

/// A note shown over the page (a footnote): its lines and where its link goes.
pub struct Footnote {
    pub lines: Vec<String>,
    pub chapter: usize,
    pub anchor: String,
    pub card: lite_ui::R,
    pub go: lite_ui::R,
}

pub enum Ask {
    Remove { id: String, file: bool },
    Catalog(String),
    /// A PDF not reflowed yet: reflow it, or open it in the PDF app.
    Reflow(Box<BookRow>),
}

pub enum PromptFor {
    NewNote { color: &'static str },
    EditNote(String),
}

pub enum Dialog {
    Confirm(Confirm, Ask),
    Prompt(Prompt, PromptFor),
    /// A catalogue to add to the Store.
    Catalog(Box<Form>),
}

pub enum MenuFor {
    Card(String),
    /// Filters, order and the rescan.
    View,
    Sort,
    Assistant,
    ShopView,
    ShopItem(usize),
    Catalog(String, String),
    AskSel(String),
    Highlight(String),
}

/// Menu item ids.
pub mod cmd {
    pub const OPEN: u32 = 1;
    pub const FINISHED: u32 = 2;
    pub const ORIGINAL: u32 = 3;
    pub const SHOW: u32 = 4;
    pub const REMOVE: u32 = 5;
    pub const DELETE: u32 = 6;
    pub const SORT: u32 = 10;
    pub const SUMMARY: u32 = 20;
    pub const SO_FAR: u32 = 21;
    pub const PAGE: u32 = 22;
    pub const EXPLAIN: u32 = 30;
    pub const TRANSLATE: u32 = 31;
    pub const DEFINE: u32 = 32;
    pub const NOTE: u32 = 40;
    pub const COPY: u32 = 41;
    pub const DELETE_HL: u32 = 42;
    pub const COLOR: u32 = 50;
    pub const FILTER: u32 = 60;
    pub const RESCAN: u32 = 70;
    pub const LANGUAGES: u32 = 71;
    pub const LIST: u32 = 100;
}

/// LiteAura's sort keys, in its order.
pub const SORTS: [(&str, &str); 4] = [
    ("recent", "plugin.reader.sort.recent"),
    ("title", "plugin.reader.sort.title"),
    ("author", "plugin.reader.sort.author"),
    ("added", "plugin.reader.sort.added"),
];

/// LiteAura's filters.
pub const FILTERS: [&str; 4] = ["all", "reading", "finished", "papers"];

/// LiteAura's highlight colors: name, rgb, alpha.
pub const COLORS: [(&str, [u8; 3], f32); 5] = [
    ("yellow", [0xf5, 0xc5, 0x18], 0.40),
    ("green", [0x4c, 0xc3, 0x8a], 0.38),
    ("blue", [0x4f, 0x8f, 0xf7], 0.34),
    ("pink", [0xf0, 0x6f, 0xa8], 0.34),
    ("purple", [0xa7, 0x7b, 0xf3], 0.36),
];

pub struct Reader {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    pub db: Db,
    pub settings: Settings,
    pub jobs: jobs::Jobs,
    pub typeset: Worker<TJob, TAnswer>,
    pub pictures: pictures::Pictures,
    pub gen: u64,
    pub page: Page,
    // The library.
    pub books: Vec<BookRow>,
    /// The book of the head, in `books`.
    pub hero: Option<usize>,
    pub has_papers: bool,
    pub filter: usize,
    pub sort: usize,
    pub query: TextField,
    pub query_due: Option<Instant>,
    pub lib_scroll: Scroll,
    pub scanning: bool,
    pub importing: bool,
    pub shop: shop::Shop,
    // The book.
    pub open: Option<Open>,
    pub aloud: Option<Aloud>,
    /// The color of the open book's cover.
    pub book_tint: Option<Tint>,
    /// A PDF being reflowed: its row, pages done and in all, since when.
    pub reflowing: Option<(BookRow, usize, usize, Instant)>,
    pub panel: Option<Tab>,
    pub panel_scroll: Scroll,
    /// Where the text of a book in one long column is ([`Reader::flows`]).
    pub flow: Scroll,
    pub find: TextField,
    pub find_due: Option<Instant>,
    pub nav: PaneStack<Pane>,
    pub appearance: bool,
    pub footnote: Option<Footnote>,
    // Chrome.
    pub top: Top<Hit>,
    pub head: Head,
    pub backs: Option<Backdrops>,
    /// The cover the head shows: another one takes its place whole.
    pub head_shown: String,
    pub was_barred: bool,
    pub lay: view::Lay,
    pub fx: Fades<Hit>,
    pub menu: Option<(ContextMenu, MenuFor)>,
    pub dialog: Option<Dialog>,
    pub chooser: Option<FileChooser>,
    pub toast: Toast,
    pub empty: Empty,
    pub clip: Option<Clipboard>,
    pub pointer: (f32, f32),
    /// A left press on the page: where, when, and whether it became a drag.
    pub press: Option<(f32, f32, Instant, bool)>,
    /// Wheel distance gathered towards a page turn (paged mode).
    pub wheel: f32,
    /// A page turn waiting for its frame (timed with LITE_READER_TIMING).
    pub turned: Option<Instant>,
    pub has_focus: bool,
    pub started: Instant,
    pub timing: bool,
    /// Commands to run once the window has its size (the command line).
    pub pending: Vec<String>,
}

impl Reader {
    fn new(id: Id, db: Db, started: Instant) -> Reader {
        let settings = Settings::load(&db);
        Reader {
            id,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            db,
            settings,
            jobs: jobs::spawn(),
            typeset: Worker::spawn("reader-typeset", typeset::State::new, typeset::work),
            pictures: pictures::Pictures::new(),
            gen: 0,
            page: Page::Library,
            books: Vec::new(),
            hero: None,
            has_papers: false,
            filter: 0,
            sort: 0,
            query: TextField::new(""),
            query_due: None,
            lib_scroll: Scroll::default(),
            scanning: false,
            importing: false,
            shop: shop::Shop::new(),
            open: None,
            aloud: None,
            book_tint: None,
            reflowing: None,
            panel: None,
            panel_scroll: Scroll::default(),
            flow: Scroll::default(),
            find: TextField::new(""),
            find_due: None,
            nav: PaneStack::new(&[Pane::Book, Pane::Panel]),
            appearance: false,
            footnote: None,
            top: Top::default(),
            head: Head::default(),
            backs: Backdrops::new().ok(),
            head_shown: String::new(),
            was_barred: false,
            lay: view::Lay::default(),
            fx: Fades::default(),
            menu: None,
            dialog: None,
            chooser: None,
            toast: Toast::default(),
            empty: Empty::default(),
            clip: None,
            pointer: (0.0, 0.0),
            press: None,
            wheel: 0.0,
            turned: None,
            has_focus: true,
            started,
            timing: false,
            pending: Vec::new(),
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

    // ---------- The library ----------

    /// Reads the library list again (filter, search and sort as shown).
    pub fn load_library(&mut self, cx: &mut Cx<Self>) {
        let q = ListQuery { q: Some(self.query.text().to_string()).filter(|s| !s.trim().is_empty()), sort: Some(SORTS[self.sort].0.to_string()), filter: Some(FILTERS[self.filter].to_string()), limit: None };
        match store::list(&self.db, USER, &q) {
            Ok(rows) => {
                // The head has the book being read, or the one opened last.
                let plain = self.filter == 0 && self.query.is_empty();
                self.hero = plain.then(|| view::hero_of(&rows)).flatten();
                self.books = rows;
            }
            Err(e) => {
                eprintln!("{APP}: library: {e}");
                self.toast(cx, t("plugin.reader.toast.loadFailed").to_string(), true);
            }
        }
        self.has_papers = self.filter == 3 || store::list(&self.db, USER, &ListQuery { filter: Some("papers".into()), limit: Some(1), ..Default::default() }).is_ok_and(|v| !v.is_empty());
        if self.open.is_none() {
            self.relayout(cx);
        }
    }

    /// Shows one of the window's pages.
    pub fn show_page(&mut self, cx: &mut Cx<Self>, page: Page) {
        self.query.focused = false;
        self.shop.query.focused = false;
        if self.page != page {
            self.page = page;
            if page == Page::Store {
                self.open_shop();
            }
        }
        self.close_popups();
        self.load_library(cx);
    }

    /// The search field of the page.
    pub fn page_field(&mut self) -> &mut TextField {
        if self.page == Page::Store { &mut self.shop.query } else { &mut self.query }
    }

    /// Gives the window the color of what it shows.
    pub fn retint(&mut self, cx: &mut Cx<Self>) {
        let tint = if self.open.is_some() {
            self.book_tint
        } else if self.page == Page::Library {
            let shown = self.hero.and_then(|i| self.books.get(i)).filter(|b| b.has_cover).map(|b| format!("{}:{}", b.id, b.mtime)).unwrap_or_default();
            if shown != self.head_shown {
                self.head_shown = shown;
                if let Some(b) = &mut self.backs {
                    b.forget(0);
                }
            }
            self.backs.as_ref().filter(|_| !self.head_shown.is_empty()).and_then(|b| b.tint(0))
        } else {
            None
        };
        cx.set_tint(self.id, Some(tint.unwrap_or(OWN)));
    }

    /// The open book's color, as soon as its cover is here.
    fn tint_book(&mut self, cx: &mut Cx<Self>) {
        if self.book_tint.is_some() {
            return;
        }
        let Some(b) = self.open.as_ref().map(|o| o.row.clone()).filter(|b| b.has_cover) else { return };
        let key = view::mini_key(&b);
        if let Some(pm) = self.pictures.cover(&key, Path::new(&b.path)) {
            self.book_tint = Some(Tint::of_picture(&pm));
            self.retint(cx);
            cx.mark(self.id);
        }
    }

    // ---------- Reading aloud ----------

    /// Starts or stops reading aloud from the page on screen.
    pub fn toggle_aloud(&mut self, cx: &mut Cx<Self>) {
        if self.aloud.is_some() {
            self.stop_aloud();
        } else {
            let installed = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(VOICE).is_file()));
            if !installed {
                return self.toast(cx, t("plugin.reader.tts.unavailable").to_string(), true);
            }
            self.aloud = Some(Aloud { at: self.open.as_ref().map_or(0, |o| o.offset), speaking: false });
            self.speak(cx);
        }
        cx.mark_area(self.id, self.top.area());
    }

    pub fn stop_aloud(&mut self) {
        if self.aloud.take().is_some_and(|a| a.speaking) {
            lite_core::bus::send(VOICE, "stop");
        }
    }

    /// Hands the next passage to the voice; the page follows it.
    fn speak(&mut self, cx: &mut Cx<Self>) {
        let g = self.lay.page;
        let (Some(a), Some(o)) = (&mut self.aloud, &mut self.open) else { return };
        a.speaking = false;
        // Pages with nothing to say (a picture) are passed over; their chapter may not be
        // laid out yet, and then its coming goes on from here.
        while let Some(l) = o.cur().cloned() {
            if a.at >= l.chapter.len {
                if o.chapter + 1 >= o.chapters() {
                    self.aloud = None;
                    cx.mark(self.id);
                    return;
                }
                a.at = 0;
                let next = o.chapter + 1;
                o.go(&g, next, 0);
                o.save_due = Some(Instant::now() + SAVE_DELAY);
                self.want();
                self.mark_book(cx);
                return self.speak_when_laid(cx);
            }
            if g.paged && (a.at < l.page_offset(o.page) || l.page_of(a.at) >= o.page + g.cols.max(1)) || !g.paged && l.layout.line_of(a.at).is_some_and(|i| l.layout.lines[i].y > o.scroll + g.area.3 * 0.7) {
                let ch = o.chapter;
                o.go(&g, ch, a.at);
                o.save_due = Some(Instant::now() + SAVE_DELAY);
                cx.mark(self.id);
            }
            let page_end = if g.paged { l.pages.get(o.page + g.cols.max(1)).map(|_| l.page_offset(o.page + g.cols.max(1))) } else { None };
            let (text, next) = reading::passage(&l.layout, a.at, page_end.unwrap_or(l.chapter.len).max(a.at + 1), PASSAGE);
            a.at = next;
            if text.trim().is_empty() {
                continue;
            }
            a.speaking = true;
            lite_core::bus::send_or_start(VOICE, &format!("speak {APP} {}", text.trim()));
            return;
        }
    }

    /// The next chapter is often laid out already.
    fn speak_when_laid(&mut self, cx: &mut Cx<Self>) {
        if self.open.as_ref().is_some_and(|o| o.cur().is_some()) {
            self.speak(cx);
        }
    }

    /// A `voice ...` message of the daemon.
    fn voice(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if self.aloud.is_none() {
            return;
        }
        if msg == "spoken" {
            self.speak(cx);
        } else if let Some(e) = msg.strip_prefix("error ") {
            self.aloud = None;
            if !e.starts_with("cancelled") {
                self.toast(cx, t("plugin.reader.tts.failed").to_string(), true);
            }
        }
        cx.mark_area(self.id, self.top.area());
    }

    pub fn rescan(&mut self, force: bool) {
        if !self.jobs.queued(|j| matches!(j, jobs::Job::Scan { .. })) {
            self.scanning |= force;
            self.jobs.send(jobs::Job::Scan { force });
        }
    }

    pub fn import_dialog(&mut self, cx: &mut Cx<Self>) {
        let start = lite_reader_core::paths::library_folders(&data::home()).into_iter().find(|p| p.is_dir()).unwrap_or_else(data::home);
        let opts = Options::open(true).title(t("plugin.reader.action.import")).filter(Filter::new("Books", &["epub", "pdf", "txt", "md", "markdown", "cbz"])).start(start);
        let mut fc = FileChooser::open(opts);
        fc.layout(&self.text, self.w, self.h);
        self.chooser = Some(fc);
        self.close_popups();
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
                self.chooser = None;
                cx.mark(self.id);
                if !paths.is_empty() {
                    self.importing = true;
                    self.jobs.send(jobs::Job::Import(paths));
                }
            }
        }
    }

    // ---------- Opening and closing a book ----------

    /// Opens a library row (at its saved place, or at `at`).
    pub fn open_row(&mut self, cx: &mut Cx<Self>, row: BookRow, at: Option<(usize, u32)>) {
        let path = PathBuf::from(&row.path);
        if Format::from_path(&path) == Some(Format::Pdf) && typeset::needs_reflow(&path) {
            let mut c = Confirm::new(t("plugin.reader.pdf.ask").to_string(), t("plugin.reader.pdf.reflow"), t("plugin.reader.pdf.openApp"), false);
            c.layout(&self.text, self.w, self.h);
            self.close_popups();
            self.dialog = Some(Dialog::Confirm(c, Ask::Reflow(Box::new(row))));
            cx.mark(self.id);
            return;
        }
        if self.open.as_ref().is_some_and(|o| o.row.id == row.id) {
            if let Some((c, off)) = at {
                let g = self.lay.page;
                if let Some(o) = self.open.as_mut() {
                    o.go(&g, c, off);
                }
                self.moved(cx);
            }
            return;
        }
        self.close_book(cx, false);
        self.gen += 1;
        let mut o = Open::new(row, self.gen);
        if let Some((c, off)) = at {
            o.chapter = c;
            o.offset = off;
        }
        o.bookmarks = store::bookmarks(&self.db, USER, &o.row.id).unwrap_or_default();
        o.highlights = store::highlights(&self.db, USER, Some(&o.row.id)).unwrap_or_default();
        let _ = store::touch(&self.db, USER, &o.row.id);
        self.typeset.retain(|j| !matches!(j, TJob::Lay { .. } | TJob::Open { .. } | TJob::Search { .. } | TJob::Lengths { .. }));
        self.typeset.urgent(TJob::Open { gen: self.gen, path, book_id: o.row.id.clone() });
        let title = view::row_title(&o.row);
        cx.set_title(self.id, &title);
        self.open = Some(o);
        self.book_tint = None;
        self.tint_book(cx);
        self.panel = None;
        self.nav.reset();
        self.find.set("");
        self.close_popups();
        self.relayout(cx);
        data::notify_widgets();
    }

    /// Opens a book by id (a message from the widget or the assistant).
    pub fn open_id(&mut self, cx: &mut Cx<Self>, id: &str, at: Option<(usize, u32)>) {
        match store::get(&self.db, USER, id) {
            Ok(Some(row)) => self.open_row(cx, row, at),
            _ => self.toast(cx, t("plugin.reader.toast.openFailed").to_string(), true),
        }
    }

    /// Back to the library: the place is saved, the book's memory goes.
    pub fn close_book(&mut self, cx: &mut Cx<Self>, show_library: bool) {
        self.stop_aloud();
        if self.open.is_some() {
            self.save_place(true);
            self.open = None;
            self.pictures.drop_images();
            self.typeset.retain(|j| !matches!(j, TJob::Lay { .. } | TJob::Search { .. } | TJob::Note { .. }));
            trim_heap();
        }
        self.panel = None;
        self.nav.reset();
        self.close_popups();
        if show_library {
            cx.set_title(self.id, t("plugin.reader.appName"));
            self.load_library(cx);
            self.relayout(cx);
        }
    }

    pub fn close_popups(&mut self) {
        self.appearance = false;
        self.footnote = None;
        self.menu = None;
        self.top.bar.close_menu();
        self.fx.reset();
    }

    /// The layout key for the current geometry and settings.
    pub fn lay_key(&self) -> Option<typeset::LayKey> {
        let o = self.open.as_ref()?;
        let g = &self.lay.page;
        if g.col_w < 40.0 || g.page_h < 40.0 {
            return None;
        }
        let s = &self.settings;
        let comic = o.info.as_ref().is_some_and(|i| i.format == Format::Cbz);
        let family = match s.font {
            data::Font::Serif => lite_ui::richtext::Family::Serif,
            data::Font::Mono => lite_ui::richtext::Family::Mono,
            _ => lite_ui::richtext::Family::Sans,
        };
        Some(typeset::LayKey {
            width: g.col_w.floor() as u32,
            page_h: g.page_h.floor() as u32,
            base: (view::base_size(s) * 100.0).round() as u32,
            lead: (s.line_height * 100.0).round() as u32,
            family,
            justify: s.justify,
            publisher: s.publisher_styles,
            scale: (lite_ui::theme::current().num("style.text_scale") * 1000.0).round() as u32,
            comic,
        })
    }

    /// Asks for the chapters around the place, dropping the others.
    pub fn want(&mut self) {
        let key = self.lay_key();
        let Some(o) = self.open.as_mut() else { return };
        if o.info.is_none() {
            return;
        }
        let Some(key) = key else { return };
        if o.key != Some(key) {
            o.key = Some(key);
            o.laid.clear();
            o.asked.clear();
            self.typeset.retain(|j| !matches!(j, TJob::Lay { .. }));
        }
        let wanted = o.wanted();
        o.laid.retain(|(c, _)| wanted.contains(c));
        o.asked.retain(|c| wanted.contains(c));
        let gen = o.gen;
        self.typeset.retain(|j| !matches!(j, TJob::Lay { chapter, .. } if !wanted.contains(chapter)));
        for (i, c) in wanted.iter().enumerate() {
            if o.laid(*c).is_some() || o.asked.contains(c) {
                continue;
            }
            o.asked.push(*c);
            let job = TJob::Lay { gen, key, chapter: *c };
            if i == 0 {
                self.typeset.urgent(job);
            } else {
                self.typeset.send(job);
            }
        }
    }

    /// The place moved: repaint the book, keep the neighbours laid out, save soon.
    pub fn moved(&mut self, cx: &mut Cx<Self>) {
        self.went_on();
        self.mark_book(cx);
    }

    /// Whether the open book shows as one long column; [`Reader::flow`] is where it is then.
    pub fn flows(&mut self) -> bool {
        let g = self.lay.page;
        let Some((o, l)) = self.open.as_ref().filter(|_| !g.paged).and_then(|o| Some((o, o.cur()?))) else { return false };
        self.flow.layout(l.layout.height + 2.0 * reading::VPAD, g.area.3);
        self.flow.jump(o.scroll);
        true
    }

    /// Scrolls a book in one long column: inside a chapter its pixels move.
    pub fn scroll_book(&mut self, cx: &mut Cx<Self>, dy: f32) {
        let g = self.lay.page;
        let over = self.footnote.is_some();
        let Some(o) = self.open.as_mut() else { return };
        let was = (o.chapter, o.sel.is_some());
        if !o.scroll_by(&g, dy) {
            return;
        }
        if over || was != (o.chapter, false) || !self.flows() {
            return self.moved(cx);
        }
        self.went_on();
        cx.mark_scroll(self.id, g.area, &self.flow);
        self.mark_around(cx);
    }

    /// The place in the book is another one.
    fn went_on(&mut self) {
        self.footnote = None;
        // Another page than the one read aloud: the user went on alone.
        self.stop_aloud();
        if let Some(o) = self.open.as_mut() {
            o.save_due = Some(Instant::now() + SAVE_DELAY);
        }
        self.want();
        if self.panel == Some(Tab::Contents) {
            self.relayout_panel();
        }
    }

    pub fn mark_book(&mut self, cx: &mut Cx<Self>) {
        cx.mark_area(self.id, self.lay.page.area);
        self.mark_around(cx);
    }

    /// What says where the book is: the footer, the top and the contents.
    fn mark_around(&mut self, cx: &mut Cx<Self>) {
        cx.mark_area(self.id, self.lay.footer);
        cx.mark_area(self.id, self.lay.header);
        if self.panel.is_some() {
            cx.mark_area(self.id, self.lay.panel);
        }
    }

    /// Saves the place (now, or when the delay is over); the core finishes the book at its end.
    pub fn save_place(&mut self, now: bool) {
        let g = self.lay.page;
        let Some(o) = self.open.as_mut() else { return };
        if !now && o.save_due.is_none_or(|t| Instant::now() < t) {
            return;
        }
        o.save_due = None;
        if o.info.is_none() || o.cur().is_none() || (o.chapter, o.offset) == o.saved {
            return;
        }
        o.saved = (o.chapter, o.offset);
        let pos = Position { chapter: o.chapter as i64, offset: o.offset as i64, fraction: o.fraction(&g), progress: o.progress(&g) };
        o.row.pos_chapter = pos.chapter;
        o.row.pos_offset = pos.offset;
        o.row.progress = pos.progress;
        self.jobs.send(jobs::Job::Save { id: o.row.id.clone(), pos });
    }

    // ---------- Settings ----------

    pub fn set(&mut self, cx: &mut Cx<Self>, patch: serde_json::Value) {
        self.settings = Settings::save(&self.db, &patch);
        self.relayout(cx);
    }

    // ---------- Bookmarks and highlights ----------

    pub fn toggle_bookmark(&mut self, cx: &mut Cx<Self>) {
        let g = self.lay.page;
        let Some(o) = self.open.as_ref() else { return };
        if o.cur().is_none() {
            return;
        }
        if let Some(id) = o.bookmark_here(&g) {
            let _ = store::delete_bookmark(&self.db, USER, &id);
            self.toast(cx, t("plugin.reader.toast.bookmarkRemoved").to_string(), false);
        } else {
            let label = o.chapter_title(o.chapter);
            let excerpt = o.excerpt(140);
            let r = store::add_bookmark(&self.db, USER, &o.row.id, o.chapter as i64, o.offset as i64, o.progress(&g), &label, &excerpt);
            if r.is_err() {
                return self.toast(cx, t("plugin.reader.toast.failed").to_string(), true);
            }
            self.toast(cx, t("plugin.reader.toast.bookmarkAdded").to_string(), false);
        }
        self.reload_marks(cx);
    }

    pub fn reload_marks(&mut self, cx: &mut Cx<Self>) {
        if let Some(o) = self.open.as_mut() {
            o.bookmarks = store::bookmarks(&self.db, USER, &o.row.id).unwrap_or_default();
            o.highlights = store::highlights(&self.db, USER, Some(&o.row.id)).unwrap_or_default();
        }
        self.relayout(cx);
    }

    /// The selected text (or the empty string).
    pub fn selected_text(&self) -> String {
        let Some(o) = &self.open else { return String::new() };
        let (Some(s), Some(l)) = (o.sel, o.cur()) else { return String::new() };
        let (a, b) = s.range();
        reading::text_between(&l.layout, a, b).trim().to_string()
    }

    pub fn add_highlight(&mut self, cx: &mut Cx<Self>, color: &'static str, note: &str) {
        let Some(o) = self.open.as_mut() else { return };
        let Some(s) = o.sel.take() else { return };
        let (a, b) = s.range();
        let quote = o.cur().map(|l| reading::text_between(&l.layout, a, b)).unwrap_or_default();
        let h = store::NewHighlight { chapter: s.chapter as i64, start: a as i64, end: b as i64, quote: quote.trim(), note, color };
        if store::add_highlight(&self.db, USER, &o.row.id, &h).is_err() {
            return self.toast(cx, t("plugin.reader.toast.failed").to_string(), true);
        }
        self.reload_marks(cx);
    }

    pub fn copy(&mut self, cx: &mut Cx<Self>, s: String) {
        if s.is_empty() {
            return;
        }
        if let Some(c) = &mut self.clip {
            c.set(s);
        }
        if let Some(o) = self.open.as_mut() {
            o.sel = None;
        }
        self.mark_book(cx);
    }

    /// Hands a question to the assistant (lite-chat), starting it when needed.
    pub fn ask(&mut self, cx: &mut Cx<Self>, prompt: String) {
        let line = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            return;
        }
        lite_core::bus::send_or_start("lite-chat", &format!("ask {line}"));
        if let Some(o) = self.open.as_mut() {
            o.sel = None;
        }
        self.mark_book(cx);
    }

    pub fn export_highlights(&mut self, cx: &mut Cx<Self>) {
        let Some(o) = &self.open else { return };
        let titles: Vec<String> = (0..o.chapters()).map(|c| o.chapter_title(c)).collect();
        let md = store::export_markdown(&o.row, &o.highlights, &titles);
        let home = data::home();
        let docs = home.join("Documents");
        let dir = if docs.is_dir() { docs } else { home };
        let name = lite_reader_core::paths::safe_name(&format!("{} highlights.md", view::row_title(&o.row)));
        let path = lite_reader_core::paths::unique_in(&dir, &name);
        match lite_core::paths::write_atomic(&path, md.as_bytes()) {
            Ok(()) => {
                let shown = lite_ui::filechooser::tilde(&path, &data::home());
                self.toast(cx, shown, false);
            }
            Err(_) => self.toast(cx, t("plugin.reader.toast.exportFailed").to_string(), true),
        }
    }

    // ---------- Search in the book ----------

    pub fn run_find(&mut self) {
        self.find_due = None;
        let q = self.find.text().trim().to_string();
        let Some(o) = self.open.as_mut() else { return };
        if q.chars().count() < 2 {
            o.hits.clear();
            o.searched.clear();
            o.searching = false;
            o.flash = None;
            self.relayout_panel();
            return;
        }
        if q == o.searched {
            return;
        }
        o.searching = true;
        let gen = o.gen;
        self.typeset.retain(|j| !matches!(j, TJob::Search { .. }));
        self.typeset.send(TJob::Search { gen, query: q });
    }

    pub fn show_panel(&mut self, cx: &mut Cx<Self>, tab: Tab) {
        if self.panel == Some(tab) && (!self.nav.is_stacked() || self.nav.top() == Pane::Panel) {
            return self.close_panel(cx);
        }
        self.panel = Some(tab);
        self.panel_scroll.reset();
        self.find.focused = tab == Tab::Search;
        self.nav.show(Pane::Panel);
        self.close_popups();
        self.relayout(cx);
        if tab == Tab::Contents {
            self.reveal_current_toc();
        }
    }

    pub fn close_panel(&mut self, cx: &mut Cx<Self>) {
        self.panel = None;
        self.find.focused = false;
        self.nav.reset();
        self.relayout(cx);
    }

    // ---------- Answers ----------

    fn typeset_answers(&mut self, cx: &mut Cx<Self>) {
        for a in self.typeset.take() {
            match a {
                TAnswer::Opened { gen, result, millis } => {
                    let Some(o) = self.open.as_mut().filter(|o| o.gen == gen) else { continue };
                    if timing() {
                        eprintln!("{APP}: book parsed in {millis} ms");
                    }
                    match result {
                        Ok(info) => {
                            let n = info.chapters.len();
                            if o.chapter >= n {
                                o.chapter = n.saturating_sub(1);
                                o.offset = 0;
                            }
                            o.info = Some(info);
                            self.typeset.send(TJob::Lengths { gen });
                            self.relayout(cx);
                        }
                        Err(e) => {
                            eprintln!("{APP}: {}: {e}", o.row.path);
                            o.error = Some(e);
                            self.toast(cx, t("plugin.reader.toast.openFailed").to_string(), true);
                            cx.mark(self.id);
                        }
                    }
                }
                TAnswer::Laid { gen, key, chapter, result, millis } => {
                    let g = self.lay.page;
                    let Some(o) = self.open.as_mut().filter(|o| o.gen == gen && o.key == Some(key)) else { continue };
                    o.asked.retain(|c| *c != chapter);
                    match result {
                        Ok(l) => {
                            if timing() {
                                eprintln!("{APP}: chapter {chapter} laid out in {millis} ms ({} lines, {} pages)", l.layout.lines.len(), l.pages.len());
                            }
                            if !o.wanted().contains(&chapter) {
                                continue;
                            }
                            o.laid.retain(|(c, _)| *c != chapter);
                            o.laid.push((chapter, Rc::new(*l)));
                            if chapter == o.chapter {
                                o.settle(&g);
                                let first = !o.shown;
                                o.shown = true;
                                if timing() && first {
                                    eprintln!("{APP}: first page {} ms after opening", o.started.elapsed().as_millis());
                                }
                                self.relayout_panel();
                                self.mark_book(cx);
                                if let Some(a) = self.aloud.as_mut().filter(|a| !a.speaking) {
                                    if a.at == u32::MAX {
                                        a.at = self.open.as_ref().map_or(0, |o| o.offset);
                                    }
                                    self.speak(cx);
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!("{APP}: chapter {chapter}: {e}");
                            if chapter == o.chapter {
                                o.error = Some(e);
                                self.toast(cx, t("plugin.reader.toast.chapterFailed").to_string(), true);
                                self.mark_book(cx);
                            }
                        }
                    }
                }
                TAnswer::Lengths { gen, lengths } => {
                    if let Some(o) = self.open.as_mut().filter(|o| o.gen == gen) {
                        o.lengths = lengths;
                        cx.mark_area(self.id, self.lay.footer);
                    }
                }
                TAnswer::Found { gen, query, hits } => {
                    if let Some(o) = self.open.as_mut().filter(|o| o.gen == gen) {
                        o.hits = hits;
                        o.searched = query;
                        o.searching = false;
                        self.relayout_panel();
                        cx.mark_area(self.id, self.lay.panel);
                    }
                    trim_heap();
                }
                TAnswer::Note { gen, chapter, anchor, text, from } => {
                    if self.open.as_ref().is_none_or(|o| o.gen != gen) {
                        continue;
                    }
                    match text {
                        Some(s) => {
                            self.footnote = Some(view::footnote(self, &s, chapter, anchor, from));
                            cx.mark(self.id);
                        }
                        None => self.follow_internal(cx, chapter, Some(anchor)),
                    }
                }
                TAnswer::Reflowing { path, done, total } => {
                    if let Some(r) = self.reflowing.as_mut().filter(|r| Path::new(&r.0.path) == path) {
                        r.1 = done;
                        r.2 = total;
                        cx.mark_area(self.id, self.lay.body);
                    }
                }
                TAnswer::Reflowed { path, result } => {
                    let Some(r) = self.reflowing.take() else { continue };
                    match result {
                        Ok(()) => {
                            self.pictures.forget_cover(&r.0.id);
                            self.jobs.urgent(jobs::Job::Refresh(path));
                        }
                        Err(e) => {
                            eprintln!("{APP}: reflow: {e}");
                            self.toast(cx, t("plugin.reader.pdf.failed").to_string(), true);
                        }
                    }
                    self.relayout(cx);
                }
            }
        }
    }

    fn job_answers(&mut self, cx: &mut Cx<Self>) {
        for a in self.jobs.take() {
            match a {
                jobs::Answer::Scanned(r) => {
                    let forced = std::mem::take(&mut self.scanning);
                    match r {
                        Ok(rep) => {
                            if forced {
                                let msg = if rep.added > 0 { i18n::tp("plugin.reader.toast.added", rep.added as i64, &[("count", &rep.added.to_string())]) } else { t("plugin.reader.toast.upToDate").to_string() };
                                self.toast(cx, msg, false);
                            }
                            if self.open.is_none() {
                                self.load_library(cx);
                            }
                        }
                        Err(e) => {
                            eprintln!("{APP}: scan: {e}");
                            self.toast(cx, t("plugin.reader.toast.loadFailed").to_string(), true);
                        }
                    }
                    cx.mark_area(self.id, self.lay.header);
                }
                jobs::Answer::Imported { name, result, last, open } => {
                    match result {
                        Ok(b) => {
                            let title = if b.title.trim().is_empty() { name } else { b.title.clone() };
                            self.toast(cx, i18n::tf("plugin.reader.toast.imported", &[("title", &title)]), false);
                            if open && last {
                                self.open_row(cx, b, None);
                            }
                        }
                        Err(e) => self.toast(cx, format!("{name}: {e}"), true),
                    }
                    if last {
                        self.importing = false;
                        if self.open.is_none() {
                            self.load_library(cx);
                        }
                        data::notify_widgets();
                    }
                }
                jobs::Answer::Opened(r) | jobs::Answer::Refreshed(r) => match r {
                    Ok(b) => {
                        self.open_row(cx, b, None);
                    }
                    Err(e) => {
                        eprintln!("{APP}: {e}");
                        self.toast(cx, t("plugin.reader.toast.openFailed").to_string(), true);
                    }
                },
                jobs::Answer::Saved { id, finished } => {
                    if let Some(o) = self.open.as_mut().filter(|o| o.row.id == id) {
                        o.row.finished = finished;
                    }
                    data::notify_widgets();
                }
            }
        }
    }

    // ---------- Links ----------

    /// Goes to a place in the book (a link, a contents entry).
    pub fn follow_internal(&mut self, cx: &mut Cx<Self>, chapter: usize, anchor: Option<String>) {
        let g = self.lay.page;
        let Some(o) = self.open.as_mut() else { return };
        let laid = o.laid(chapter).cloned();
        let off = match (&anchor, &laid) {
            (Some(a), Some(l)) => l.chapter.anchor(a).unwrap_or(0),
            _ => 0,
        };
        if laid.is_none() {
            o.anchor = anchor;
        }
        o.go(&g, chapter, off);
        self.moved(cx);
    }

    // ---------- Commands ----------

    pub fn command(&mut self, cx: &mut Cx<Self>, msg: &str) {
        let msg = msg.trim();
        if msg.is_empty() || msg == "show" {
            if msg == "show" && self.open.is_some() {
                self.close_book(cx, true);
            }
            return;
        }
        if let Some(rest) = msg.strip_prefix("open ") {
            let rest = rest.trim();
            if Path::new(rest).is_absolute() && Path::new(rest).exists() {
                self.jobs.urgent(jobs::Job::OpenPath(PathBuf::from(rest)));
                return;
            }
            let mut it = rest.split_whitespace();
            let id = it.next().unwrap_or("").to_string();
            let at = it.next().and_then(parse_location);
            self.open_id(cx, &id, at);
        } else if let Some(p) = msg.strip_prefix("path ") {
            self.jobs.urgent(jobs::Job::OpenPath(PathBuf::from(p.trim())));
        } else if msg == "refresh" || msg == "reload" {
            // The MCP server may have changed the look too.
            self.settings = Settings::load(&self.db);
            if self.open.is_some() {
                self.reload_marks(cx);
            } else {
                self.load_library(cx);
            }
        } else if let Some(v) = msg.strip_prefix("voice ") {
            self.voice(cx, v);
        } else if msg == "store" || msg == "library" {
            self.close_book(cx, false);
            self.show_page(cx, if msg == "store" { Page::Store } else { Page::Library });
        } else if let Some(d) = msg.strip_prefix("debug ") {
            input::debug(self, cx, d);
        } else {
            eprintln!("{APP}: unknown message {msg:?}");
        }
    }

    /// Something is loading that the user waits for (a spinner turns).
    pub fn waiting(&self) -> bool {
        self.reflowing.is_some() || self.in_shop() && self.shop.waiting() || self.open.as_ref().is_some_and(|o| o.error.is_none() && o.cur().is_none())
    }
}

/// `chapter:offset` (LiteAura's `parseLocation`).
pub fn parse_location(s: &str) -> Option<(usize, u32)> {
    let (c, o) = s.trim().split_once(':')?;
    Some((c.trim().parse().ok()?, o.trim().parse().ok()?))
}

// ---------- the App ----------

/// What a row of the top bar's window menu does.
#[derive(Clone, Copy)]
enum MenuKey {
    Go(Page),
    Filter(u8),
    Sort(u8),
    Act(Act),
}

impl Reader {
    /// The top bar's window menu: the library's filters, or the book's
    /// actions; then the bar's actions.
    fn menu_list(&self) -> Vec<(MenuKey, lite_ui::chrome::MenuEntry)> {
        use lite_ui::chrome::{MenuEntry, Spot, Title};
        let mut v: Vec<(MenuKey, MenuEntry)> = Vec::new();
        if self.open.is_none() {
            v.extend(view::pages().into_iter().map(|(p, name, icon)| (MenuKey::Go(p), MenuEntry::section(0, name, Some(icon), self.page == p))));
        }
        if self.open.is_none() && self.page == Page::Library {
            v.extend(view::filters(self).into_iter().map(|(i, name)| (MenuKey::Filter(i as u8), MenuEntry::action(0, name, None).on(i == self.filter))));
            v.extend(SORTS.iter().enumerate().map(|(i, (_, k))| (MenuKey::Sort(i as u8), MenuEntry::action(0, t(k), None).on(i == self.sort))));
        }
        v.extend(lite_ui::chrome::from_actions(&view::actions(self)).into_iter().map(|(a, e)| (MenuKey::Act(a), e)));
        lite_ui::chrome::arrange(v, |k| match k {
            MenuKey::Go(_) => Spot::new(Title::View),
            MenuKey::Filter(0) => Spot::new(Title::View).line(),
            MenuKey::Filter(_) => Spot::new(Title::View),
            MenuKey::Sort(0) => Spot::new(Title::View).line(),
            MenuKey::Sort(_) => Spot::new(Title::View),
            MenuKey::Act(a) => match a {
                Act::Import => Spot::new(Title::File).keys("Ctrl+O"),
                Act::Rescan | Act::Original | Act::AddCatalog => Spot::new(Title::File),
                Act::Search => Spot::new(Title::Edit).keys("Ctrl+F"),
                Act::Bookmark => Spot::new(Title::Edit).keys("Ctrl+D"),
                Act::Assistant | Act::Aloud => Spot::new(Title::Tools),
                Act::Contents | Act::Highlights | Act::Appearance | Act::Sort => Spot::new(Title::View),
            },
        })
    }
}

impl App for Reader {
    fn window_menu(&self, _id: Id) -> Vec<lite_ui::chrome::MenuEntry> {
        lite_ui::chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        match lite_ui::chrome::pick(self.menu_list(), action) {
            Some(MenuKey::Go(p)) => self.show_page(cx, p),
            Some(MenuKey::Filter(i)) => {
                self.filter = i as usize;
                self.lib_scroll.reset();
                self.load_library(cx);
            }
            Some(MenuKey::Sort(i)) => {
                self.sort = i as usize;
                self.lib_scroll.reset();
                self.load_library(cx);
            }
            Some(MenuKey::Act(a)) => input::act(self, cx, a),
            None => return,
        }
        cx.mark(self.id);
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        view::paint(self, cv);
        if let Some(t) = self.turned.take() {
            if timing() {
                eprintln!("{APP}: page turn painted in {:.2} ms", t.elapsed().as_secs_f64() * 1000.0);
            }
        }
        if !self.timing {
            self.timing = true;
            if timing() {
                eprintln!("{APP}: first frame {} ms after start", self.started.elapsed().as_millis());
            }
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.w = w as f32;
        self.h = h as f32;
        if let Some(fc) = &mut self.chooser {
            fc.layout(&self.text, self.w, self.h);
        }
        match &mut self.dialog {
            Some(Dialog::Confirm(c, _)) => c.layout(&self.text, self.w, self.h),
            Some(Dialog::Prompt(p, _)) => p.layout(&self.text, self.w, self.h),
            Some(Dialog::Catalog(f)) => f.layout(&self.text, self.w, self.h),
            None => {}
        }
        self.close_popups();
        self.nav.resize(self.w);
        self.relayout(cx);
        for c in std::mem::take(&mut self.pending) {
            self.command(cx, &c);
        }
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        self.stop_aloud();
        self.save_place(true);
        // The last save goes before the process ends.
        let t = Instant::now();
        while self.jobs.busy() && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        cx.quit();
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

    fn focus(&mut self, _cx: &mut Cx<Self>, _id: Id, on: bool) {
        self.has_focus = on;
        if on && self.open.is_none() {
            self.rescan(false);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if self.w <= 0.0 {
            self.pending.push(msg.to_string());
            return;
        }
        self.command(cx, msg);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        for k in self.fx.running() {
            if let Some(r) = view::rect_of(self, k) {
                cx.mark_area(self.id, inflate(r, 2.0));
            }
        }
        if self.open.is_none() {
            self.scrolled(cx);
        } else if self.panel.is_some() {
            cx.mark_scroll(self.id, self.lay.panel_list, &self.panel_scroll);
        }
        if self.nav.tick() {
            cx.mark_area(self.id, self.lay.body);
        }
        if let Some(fc) = &mut self.chooser {
            let ev = fc.tick();
            self.chooser_event(cx, ev);
        }
        if self.toast.expire(now) {
            if let Some(r) = self.toast.rect {
                cx.mark_area(self.id, inflate(r, 16.0));
            }
        }
        if self.query_due.is_some_and(|t| now >= t) {
            self.query_due = None;
            self.lib_scroll.reset();
            self.load_library(cx);
        }
        if self.find_due.is_some_and(|t| now >= t) {
            self.run_find();
            cx.mark_area(self.id, self.lay.panel);
        }
        if self.open.as_ref().is_some_and(|o| o.save_due.is_some_and(|t| now >= t)) {
            self.save_place(false);
        }
        if self.waiting() {
            cx.mark_area(self.id, self.lay.page.area);
            cx.mark_area(self.id, self.lay.body);
        }
        if self.open.as_ref().is_some_and(|o| o.searching) {
            cx.mark_area(self.id, self.lay.panel);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx.current().is_some()
            || self.lib_scroll.running()
            || self.shop.scroll.running()
            || self.panel_scroll.running()
            || self.nav.running()
            || self.chooser.as_ref().is_some_and(|fc| fc.animating())
            || self.waiting()
            || self.open.as_ref().is_some_and(|o| o.searching)
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let save = self.open.as_ref().and_then(|o| o.save_due);
        [self.query_due, self.find_due, save, self.toast.deadline()].into_iter().flatten().map(|t| t.saturating_duration_since(now)).min()
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        let mut v = vec![self.typeset.fd(), self.jobs.fd(), self.pictures.fd(), self.shop.jobs.fd(), self.shop.covers.fd()];
        v.extend(self.backs.iter().map(Backdrops::fd));
        if let Some(c) = &self.clip {
            v.push(c.fd());
            v.extend(c.paste_fd());
        }
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        // The heads' pictures stand between the workers and the clipboard.
        let index = match (index, self.backs.is_some()) {
            (5, true) => {
                if self.backs.as_mut().is_some_and(Backdrops::take) {
                    self.retint(cx);
                    cx.mark(self.id);
                }
                return;
            }
            (i, true) if i > 5 => i - 1,
            (i, _) => i,
        };
        match index {
            0 => self.typeset_answers(cx),
            1 => self.job_answers(cx),
            2 => {
                if self.pictures.take() {
                    if self.open.is_some() {
                        self.tint_book(cx);
                        cx.mark_area(self.id, self.lay.header);
                        cx.mark_area(self.id, self.lay.page.area);
                    } else {
                        cx.mark_area(self.id, self.lay.body);
                    }
                }
            }
            3 => self.shop_answers(cx),
            4 => {
                if self.shop.take_covers() && self.in_shop() {
                    cx.mark(self.id);
                }
            }
            5 => {
                if let Some(c) = self.clip.as_mut() {
                    c.dispatch();
                }
            }
            _ => {
                let Some(s) = self.clip.as_mut().and_then(|c| c.paste_ready()) else { return };
                input::paste(self, cx, &s);
            }
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.relayout(cx);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    data::core_paths();
    // `lite-reader --mcp`: the MCP server on stdin/stdout, no window.
    if args.first().map(String::as_str) == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    let started = Instant::now();
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    if args.first().map(String::as_str) == Some("--widgets") {
        return widget::run();
    }
    // `lite-reader [file …]`, or a message (`open <id> [chapter:offset]`, `show`,
    // `store`, `debug …`): a running window gets it; otherwise this one starts with it.
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut cmds: Vec<String> = Vec::new();
    for a in &args {
        let known = ["open ", "debug ", "path "].iter().any(|p| a.starts_with(p)) || ["show", "refresh", "store", "library"].contains(&a.as_str());
        if known {
            cmds.push(a.clone());
        } else {
            let p = a.strip_prefix("file://").map(lite_reader_core::book::percent_decode).unwrap_or_else(|| a.clone());
            cmds.push(format!("path {}", cwd.join(p).display()));
        }
    }
    let first = cmds.first().cloned().unwrap_or_else(|| "show".into());
    if app::send(APP, &first) {
        for c in cmds.iter().skip(1) {
            app::send(APP, c);
        }
        return;
    }
    let db = data::open_db().unwrap_or_else(|e| {
        eprintln!("{APP}: {e}");
        std::process::exit(1);
    });
    app::run(APP, |cx: &mut Cx<Reader>| {
        let id = cx.open_window(WindowSpec { app_id: APP, title: t("plugin.reader.appName").to_string(), size: (980, 640), min_size: (320, 360) });
        cx.set_window_controls(id, Some(top::CY));
        let mut me = Reader::new(id, db, started);
        me.clip = Clipboard::connect();
        me.load_library(cx);
        me.rescan(false);
        me.pending = cmds;
        me
    });
}
