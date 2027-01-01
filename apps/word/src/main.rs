//! lite-word: write documents. Opens and saves .odt and Word's .docx (and .rtf,
//! .md, .html, .txt), exports PDF.
//!
//! Ported from LiteAura's Word plugin. Its core is here unchanged (lite-word-core:
//! formats, designs, templates, notes); its window was a contentEditable page in a
//! browser. Here the page is WordCraft's own: an editing session with undo
//! (`wordcraft-engine`), its layout into real pages, painted by [`pagepaint`] only
//! where something changed. So the page you type on is the page that is exported,
//! with footnotes, comments and tables in place.
//!
//! - [`doc`]: the open document, reading and writing it, what a save would drop;
//! - [`pagepaint`]: pages on the canvas, what a change must repaint;
//! - [`face`]: the same as widgets on a board, in the experimental session;
//! - [`view`]: the panels, the find bar, painting; [`input`]: pointer, keys, menus;
//! - [`mcp`]: the assistant's tools; [`widget`]: Recent documents.

mod doc;
mod face;
mod icons;
mod input;
mod marks;
mod mcp;
mod odf;
mod pagepaint;
mod rule;
mod splice;
mod view;
mod widget;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_office::files::{self, Recovery, Store};
use lite_office::jobs::Jobs;
use lite_office::keep::Lost;
use lite_office::shell::{Ev, Shell};
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::field::TextField;
use lite_ui::filechooser::{Filter, Options};
use lite_ui::geom::inflate;
use lite_ui::pages::PageView;
use lite_ui::panes::PaneStack;
use lite_ui::scroll::Scroll;
use lite_ui::{compact, i18n, Canvas, Key, R};
use lite_word_core::engine::{self, Design, Format};
use lite_word_core::templates;
use serde_json::{json, Value};
use wordcraft_doc::Document;
use wordcraft_layout::{DocLayout, ViewMode};

use doc::{Doc, Thread};
use pagepaint::Painter;

pub const APP: &str = "lite-word";
pub const STORE: Store = Store { app: "word" };
/// Screen pixels per point at 100 %.
pub const FULL: f32 = 96.0 / 72.0;
const COUNT_AFTER: Duration = Duration::from_millis(600);

pub fn t(key: &str) -> &str {
    i18n::t(key)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    // The bar
    Undo,
    Redo,
    Open,
    SaveAs,
    Delete,
    Preview,
    Find,
    Comments,
    Outline,
    Design,
    Ai,
    Export,
    Print,
    Save,
    New,
    // The formatting row
    Style,
    Font,
    Size,
    Bold,
    Italic,
    Underline,
    Strike,
    Ink,
    Highlight,
    Left,
    Center,
    Right,
    Justify,
    Bullets,
    Numbers,
    Outdent,
    Indent,
    Link,
    Image,
    Table,
    Break,
    Footnote,
    Comment,
    Clear,
    RowAdd,
    RowDel,
    ColAdd,
    ColDel,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Pane {
    Page,
    Outline,
    Comments,
}

/// What a popup was opened for.
pub mod tag {
    pub const DOCUMENTS: u32 = 1;
    pub const STYLE: u32 = 2;
    pub const FONT: u32 = 3;
    pub const SIZE: u32 = 4;
    pub const INK: u32 = 5;
    pub const HIGHLIGHT: u32 = 6;
    pub const DESIGN: u32 = 7;
    pub const EXPORT: u32 = 8;
    pub const NEW: u32 = 9;
    pub const AI: u32 = 10;
    pub const CONTEXT: u32 = 11;
    pub const ZOOM: u32 = 12;
    pub const ACCENT: u32 = 13;
    pub const TABLE: u32 = 14;
    pub const OPEN: u32 = 20;
    pub const SAVE_AS: u32 = 21;
    pub const PICTURE: u32 = 22;
    pub const EXPORT_TO: u32 = 23;
    pub const LINK: u32 = 30;
    pub const FONT_NAME: u32 = 31;
    pub const FONT_SIZE: u32 = 32;
    pub const INK_CODE: u32 = 33;
    pub const HIGHLIGHT_CODE: u32 = 34;
    pub const ACCENT_CODE: u32 = 35;
    pub const COMMENT_NEW: u32 = 36;
    pub const COMMENT_REPLY: u32 = 37;
    pub const COMMENT_EDIT: u32 = 38;
    pub const AI_LANG: u32 = 39;
    pub const MARGINS: u32 = 40;
    pub const ABOUT: u32 = 41;
    pub const TITLE: u32 = 42;
    pub const CHANGED: u32 = 50;
    pub const LOST: u32 = 51;
    pub const DISK: u32 = 52;
    pub const RECOVER: u32 = 53;
    pub const DELETE: u32 = 54;
    pub const PASSWORD: u32 = 55;
}

/// What to do once the open document is saved, or let go.
#[derive(Clone, Debug, PartialEq)]
pub enum Next {
    Close,
    Open(PathBuf),
    New(&'static str),
}

pub enum Answer {
    Loaded { path: PathBuf, result: Result<Box<Doc>, String>, recovered: Option<Recovery> },
    /// The file needs a password: its bytes as they are, and whether one was tried.
    Locked { file: Locked, wrong: bool },
    Saved { path: PathBuf, format: Format, rev: u64, result: Result<Vec<u8>, String>, was: Box<Document> },
    /// The file would have to be written anew and lose this: nothing was written.
    Asks { path: PathBuf, format: Format, lost: Vec<Lost> },
    Exported { path: PathBuf, result: Result<(), String> },
    Preview { doc: Box<Document>, lay: Arc<DocLayout> },
    Printed(Result<(), String>),
    /// The recovery copy is written; how long it took.
    Recovered(Duration),
}

/// The formatting at the caret, as the row shows it.
#[derive(Clone, Default, PartialEq)]
pub struct Look {
    pub style: String,
    pub font: String,
    pub size: String,
    pub on: [bool; 4],
    pub ink: Option<[u8; 3]>,
    pub highlight: Option<[u8; 3]>,
    pub align: u8,
    pub bullets: bool,
    pub numbers: bool,
    pub table: bool,
}

pub struct FindBar {
    pub open: bool,
    pub replace: bool,
    pub what: TextField,
    pub with: TextField,
    pub case: bool,
    pub word: bool,
    pub count: usize,
}

pub struct Word {
    /// The other face, of the experimental session; `board` also while it is being painted.
    pub face: Option<face::Face>,
    pub board: bool,
    /// The assistant said that it wrote the file.
    by_ai: bool,
    /// What to ask the assistant once the document is saved.
    pub to_ask: Option<String>,
    pub sh: Shell<Act>,
    pub d: Doc,
    pub painter: Painter,
    pub lay: Arc<DocLayout>,
    /// The composed pages, while Preview shows them.
    pub preview: Option<(Box<Document>, Arc<DocLayout>)>,
    pub view: PageView,
    /// `None`: as wide as the window lets, up to 100 %.
    pub zoom: Option<f32>,
    pub nav: PaneStack<Pane>,
    pub outline_on: bool,
    pub comments_on: bool,
    pub outline: Vec<(usize, u8, String)>,
    pub outline_scroll: Scroll,
    pub threads: Vec<Thread>,
    pub comments_scroll: Scroll,
    /// The comment the caret is in, or the card clicked.
    pub comment: Option<u32>,
    pub find: FindBar,
    pub look: Look,
    pub parts: Vec<(R, view::Hit)>,
    pub hover: Option<view::Hit>,
    pub lay_find: R,
    pub lay_outline: R,
    pub lay_comments: R,
    pub lay_page: R,
    /// Painted last: caret and selection, to repaint where they were.
    pub marks: Vec<R>,
    pub drag: Option<u8>,
    pub locked: Option<Locked>,
    /// The rulers: on, as painted last, a marker being dragged.
    pub ruler_on: bool,
    pub rule: Option<rule::Rule>,
    pub rule_drag: Option<rule::Drag>,
    /// The caret is in a header or a footer: the text is dimmed.
    pub in_head: bool,
    /// The page of a header asked for in a menu.
    pub head_page: usize,
    /// Where files dragged over the page would go.
    pub drop_at: Option<(wordcraft_doc::Pos, usize, R)>,
    pub jobs: Jobs<Answer>,
    pub recover: Vec<Recovery>,
    pub next: Option<Next>,
    /// A name chosen for a format that holds less, waiting for the answer.
    pub pending: Option<(PathBuf, Format)>,
    pub count_due: Option<Instant>,
    pub recover_due: Option<Instant>,
    /// How long the last recovery copy took to write.
    recovery_took: Duration,
    pub words: usize,
    pub status: (String, String),
    pub saved_at: Option<i64>,
    /// A comment being answered or edited; the format being exported.
    pub about: u32,
    pub export: Format,
    pub paste_for_field: bool,
    pub loading: bool,
    /// Keys came since the last layout.
    pub stale: bool,
    pub started: Instant,
    pub traced: bool,
}

/// The document of `l`, laid out: the first time is the long one, every paragraph is shaped.
fn ready(path: PathBuf, l: doc::Loaded, recovered: Option<Recovery>) -> Answer {
    let mut d = match &recovered {
        Some(r) => Doc::opened(l, r.path.clone(), &r.title),
        None => Doc::opened(l, Some(path.clone()), &files::title_of(&path)),
    };
    d.s.layout();
    Answer::Loaded { path, result: Ok(Box::new(d)), recovered }
}

pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

/// The formats a document opens from.
pub fn filter() -> Filter {
    Filter::new(t("plugin.word.toolbar.documents"), &["odt", "docx", "docm", "dotx", "rtf", "md", "markdown", "html", "htm", "txt"])
}

/// A protected file waiting for its password.
pub struct Locked {
    pub path: PathBuf,
    pub bytes: Arc<Vec<u8>>,
    pub recovered: Option<Recovery>,
}

impl Word {
    fn new(id: Id, started: Instant) -> Word {
        let mut d = Doc::new("", Document::new(), Design::default());
        d.s.view.mode = ViewMode::Print;
        let lay = d.s.layout();
        let face = face::Face::wanted();
        let board = face.is_some();
        Word {
            face,
            board,
            by_ai: false,
            to_ask: None,
            sh: Shell::new(id, widget::KIND, Act::New, Some(Act::Find), Act::Open),
            d,
            painter: Painter::default(),
            lay,
            preview: None,
            view: PageView::default(),
            zoom: None,
            nav: PaneStack::new(&[Pane::Page, Pane::Outline, Pane::Comments]),
            outline_on: false,
            comments_on: false,
            outline: Vec::new(),
            outline_scroll: Scroll::default(),
            threads: Vec::new(),
            comments_scroll: Scroll::default(),
            comment: None,
            find: FindBar { open: false, replace: false, what: TextField::new(""), with: TextField::new(""), case: false, word: false, count: 0 },
            look: Look::default(),
            parts: Vec::new(),
            hover: None,
            lay_find: (0.0, 0.0, 0.0, 0.0),
            lay_outline: (0.0, 0.0, 0.0, 0.0),
            lay_comments: (0.0, 0.0, 0.0, 0.0),
            lay_page: (0.0, 0.0, 0.0, 0.0),
            marks: Vec::new(),
            drag: None,
            locked: None,
            ruler_on: face::ruler_on(board),
            rule: None,
            rule_drag: None,
            in_head: false,
            head_page: 0,
            drop_at: None,
            jobs: Jobs::new().expect("a socket pair"),
            recover: Vec::new(),
            next: None,
            pending: None,
            count_due: None,
            recover_due: None,
            recovery_took: Duration::ZERO,
            words: 0,
            status: (String::new(), String::new()),
            saved_at: None,
            about: 0,
            export: Format::Pdf,
            paste_for_field: false,
            loading: false,
            stale: false,
            started,
            traced: false,
        }
    }

    // ---------- The document ----------

    pub fn title(&self) -> String {
        if self.d.title.is_empty() {
            t("plugin.word.toolbar.titlePlaceholder").to_string()
        } else {
            self.d.title.clone()
        }
    }

    /// Puts `d` in the window.
    fn show(&mut self, cx: &mut Cx<Self>, d: Doc) {
        self.sh.go(cx, false);
        self.d = d;
        self.preview = None;
        self.painter = Painter::default();
        self.zoom = None;
        self.view.jump(0.0, 0.0);
        self.comment = None;
        self.find.open = false;
        self.marks.clear();
        self.saved_at = None;
        self.recover_due = None;
        self.d.run("caret.docStart", json!({}));
        self.words = self.d.s.word_count();
        self.relayout(cx);
        face::begin(self);
        self.scrolled(cx);
        cx.set_title(self.sh.id, &format!("{} – Word", self.title()));
        files::trim_heap();
    }

    pub fn new_document(&mut self, cx: &mut Cx<Self>, template: &str) {
        let lang = i18n::language();
        let (title, md) = input::template(template);
        let design = templates::find(template).map(|x| x.design(lang)).unwrap_or_default();
        let mut c = if md.is_empty() { Document::new() } else { engine::html_to_doc(&md) };
        if let (Some(_), true) = (c.styles.default_chr.lang.as_ref(), design.lang.is_empty()) {
            c.styles.default_chr.lang = Some(lang.to_string());
        }
        self.show(cx, Doc::new(&title, c, design));
    }

    pub fn open_path(&mut self, cx: &mut Cx<Self>, path: PathBuf) {
        self.load(cx, path, None);
    }

    fn load(&mut self, cx: &mut Cx<Self>, path: PathBuf, recovered: Option<Recovery>) {
        self.loading = true;
        self.sh.busy = Some(Instant::now());
        cx.mark_area(self.sh.id, self.sh.lay.title);
        // The same file again, written by someone else: the password is known.
        let lock = self.d.lock.clone().filter(|_| self.d.path.as_ref() == Some(&path));
        self.jobs.spawn(move || {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let bytes = match std::fs::read(&path) {
                Ok(b) => b,
                Err(e) => return Answer::Loaded { path, result: Err(e.to_string()), recovered },
            };
            if lite_office::crypt::protected(&bytes).is_some() {
                if let Some(l) = lock.and_then(|l| doc::unlock_again(&name, &bytes, &l).ok()) {
                    return ready(path, l, recovered);
                }
                return match doc::load(&name, bytes.clone()) {
                    Ok(l) => ready(path, l, recovered),
                    Err(e) if e == doc::LOCKED => Answer::Locked { file: Locked { path, bytes: Arc::new(bytes), recovered }, wrong: false },
                    Err(e) => Answer::Loaded { path, result: Err(e), recovered },
                };
            }
            match doc::load(&name, bytes) {
                Ok(l) => ready(path, l, recovered),
                Err(e) => Answer::Loaded { path, result: Err(e), recovered },
            }
        });
    }

    /// Tries `password` on the file that waits for one.
    pub fn unlock(&mut self, cx: &mut Cx<Self>, password: lite_office::crypt::Secret) {
        let Some(file) = self.locked.take() else { return };
        self.loading = true;
        self.sh.busy = Some(Instant::now());
        cx.mark_area(self.sh.id, self.sh.lay.title);
        self.jobs.spawn(move || {
            let name = file.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match doc::unlock(&name, &file.bytes, &password) {
                Ok(l) => ready(file.path, l, file.recovered),
                Err(lite_office::crypt::Closed::Wrong) => Answer::Locked { file, wrong: true },
                Err(e) => Answer::Loaded { path: file.path, result: Err(e.to_string()), recovered: file.recovered },
            }
        });
    }

    /// Lets go of the open document for `next`, asking first about unsaved work.
    pub fn leave(&mut self, cx: &mut Cx<Self>, next: Next) {
        if self.d.dirty() {
            self.next = Some(next);
            let name = self.title();
            self.sh.ask_changed(cx, &name, tag::CHANGED);
        } else {
            self.go(cx, next);
        }
    }

    fn go(&mut self, cx: &mut Cx<Self>, next: Next) {
        STORE.drop_recovery(&self.d.slot());
        match next {
            Next::Close => cx.quit(),
            Next::Open(p) => self.open_path(cx, p),
            Next::New(t) => self.new_document(cx, t),
        }
    }

    /// Goes on without saving: the recovery copy goes too.
    pub fn go_unsaved(&mut self, cx: &mut Cx<Self>, next: Next) {
        self.go(cx, next);
    }

    /// Writes over the document's own file, all questions answered.
    pub fn write_here(&mut self, cx: &mut Cx<Self>) {
        if let Some((p, f)) = self.pending.take().or_else(|| Some((self.d.path.clone()?, self.d.format))) {
            self.write(cx, p, f);
        }
    }

    /// Saves under a chosen name, after saying what that format would drop.
    pub fn save_to(&mut self, cx: &mut Cx<Self>, path: PathBuf, format: Format) {
        let lost = self.d.would_lose(format);
        // Another name: the file it came from stays whole. A format that holds less
        // still says so, once, after the fact.
        if !lost.is_empty() && self.d.path.as_deref() != Some(&path) {
            self.sh.ask_lost(cx, &files::title_of(&path), &lost, tag::LOST);
            self.pending = Some((path, format));
            return;
        }
        self.write(cx, path, format);
    }

    /// Opens unsaved work left by an earlier run.
    pub fn restore(&mut self, cx: &mut Cx<Self>, r: Recovery) {
        let file = r.file.clone();
        self.load(cx, file, Some(r));
    }

    /// A command that keeps the view where it is (a click, a selection).
    pub fn run_quiet(&mut self, cx: &mut Cx<Self>, id: &str, params: Value) -> Option<Value> {
        let v = self.d.run(id, params);
        self.after(cx, false);
        v
    }

    pub fn save(&mut self, cx: &mut Cx<Self>) {
        let Some(path) = self.d.path.clone() else { return self.save_as(cx) };
        if self.d.mtime.is_some() && files::mtime(&path).is_some_and(|m| Some(m) != self.d.mtime) {
            let name = self.title();
            self.sh.ask_disk(cx, &name, tag::DISK);
            return;
        }
        self.write(cx, path, self.d.format);
    }

    pub fn save_as(&mut self, cx: &mut Cx<Self>) {
        let ext = if matches!(self.d.format, Format::Docx) { "docx" } else { "odt" };
        let name = files::file_name(&self.title(), ext);
        let dir = self.d.path.as_deref().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(files::documents);
        let opts = Options::save(&name).filter(Filter::new("OpenDocument, Word", &["odt", "docx", "rtf", "md", "html", "txt"])).start(dir);
        self.sh.files(cx, opts, tag::SAVE_AS);
    }

    fn write(&mut self, cx: &mut Cx<Self>, path: PathBuf, format: Format) {
        let (snap, rev) = (self.d.snap(), self.d.rev());
        self.sh.busy = Some(Instant::now());
        cx.mark_area(self.sh.id, self.sh.lay.title);
        let accepted = self.d.accepted;
        self.jobs.spawn(move || {
            let (bytes, lost) = match snap.encode(format) {
                Ok(b) => b,
                Err(e) => return Answer::Saved { path, format, rev, result: Err(e), was: Box::new(snap.into_doc()) },
            };
            if !lost.is_empty() && !accepted {
                return Answer::Asks { path, format, lost };
            }
            let result = snap.sealed(&bytes, format, false).and_then(|b| STORE.write(&path, &b).map_err(|e| e.to_string())).map(|_| bytes);
            Answer::Saved { path, format, rev, result, was: Box::new(snap.into_doc()) }
        });
    }

    fn answers(&mut self, cx: &mut Cx<Self>) {
        for a in self.jobs.take() {
            if self.jobs.running == 0 {
                self.sh.busy = None;
                cx.mark_area(self.sh.id, self.sh.lay.title);
            }
            match a {
                Answer::Loaded { path, result, recovered } => {
                    self.loading = false;
                    match result {
                        Err(e) => self.sh.say(cx, format!("{}: {e}", t("lite.office.openFailed")), true),
                        Ok(d) => match recovered {
                            Some(r) => {
                                let mut d = *d;
                                d.set_dirty();
                                self.show(cx, d);
                                self.recover_due = Some(Instant::now());
                                STORE.drop_recovered(&r);
                            }
                            None if d.path.is_none() => {
                                self.show(cx, *d);
                                self.sh.say(cx, t("lite.office.damaged"), true);
                            }
                            // On a board what others wrote is a point one can go back from.
                            None if self.board && !self.sh.home && !self.d.dirty() && self.d.path.as_ref() == Some(&path) => {
                                self.d.follow(*d, std::mem::take(&mut self.by_ai));
                                self.after(cx, false);
                                cx.mark(self.sh.id);
                            }
                            None => {
                                self.show(cx, *d);
                                STORE.touch(&path);
                                notify_widgets();
                            }
                        },
                    }
                }
                Answer::Locked { file, wrong } => {
                    self.loading = false;
                    let name = file.recovered.as_ref().map_or_else(|| files::title_of(&file.path), |r| r.title.clone());
                    self.locked = Some(file);
                    self.sh.ask_password(cx, &name, wrong, tag::PASSWORD);
                }
                Answer::Saved { path, format, rev, result, was } => match result {
                    Ok(bytes) => {
                        STORE.drop_recovery(&self.d.slot());
                        self.d.saved(&path, format, bytes, rev, *was);
                        self.saved_at = Some(files::now());
                        if self.d.dirty() {
                            self.recover_due = Some(Instant::now() + lite_office::files::recovery_after(self.recovery_took));
                        }
                        STORE.touch(&path);
                        notify_widgets();
                        cx.set_title(self.sh.id, &format!("{} – Word", self.title()));
                        self.sync(cx);
                        if let Some(q) = self.to_ask.take() {
                            input::ask_chat(&q);
                        }
                        if let Some(n) = self.next.take() {
                            self.go(cx, n);
                        }
                    }
                    Err(e) => {
                        (self.next, self.to_ask) = (None, None);
                        self.sh.say(cx, format!("{}: {e}", t("lite.office.saveFailed")), true);
                    }
                },
                Answer::Asks { path, format, lost } => {
                    self.pending = Some((path, format));
                    let name = self.title();
                    self.sh.ask_lost(cx, &name, &lost, tag::LOST);
                }
                Answer::Exported { path, result } => match result {
                    Ok(()) => self.sh.say(cx, format!("{}: {}", t("lite.office.saved"), path.file_name().unwrap_or_default().to_string_lossy()), false),
                    Err(e) => self.sh.say(cx, format!("{}: {e}", t("plugin.word.toast.exportFailed")), true),
                },
                Answer::Preview { doc, lay } => {
                    self.preview = Some((doc, lay));
                    self.view.jump(0.0, 0.0);
                    self.relayout(cx);
                }
                Answer::Printed(Ok(())) => {}
                Answer::Printed(Err(e)) => self.sh.say(cx, format!("{} {e}", t("lite.office.print")), true),
                Answer::Recovered(took) => self.recovery_took = took,
            }
        }
    }

    pub fn toggle_preview(&mut self, cx: &mut Cx<Self>) {
        if self.preview.take().is_some() {
            return self.relayout(cx);
        }
        let snap = self.d.snap();
        self.sh.busy = Some(Instant::now());
        self.jobs.spawn(move || {
            let doc = Box::new(snap.finished());
            let lay = wordcraft_layout::layout(&doc, &mut wordcraft_layout::LayoutCache::new(), &wordcraft_layout::LayoutOptions::default());
            Answer::Preview { doc, lay: Arc::new(lay) }
        });
    }

    // ---------- After a command ----------

    /// Runs a command, then repaints what it changed.
    pub fn run(&mut self, cx: &mut Cx<Self>, id: &str, params: Value) -> Option<Value> {
        let v = self.d.run(id, params);
        self.after(cx, true);
        v
    }

    /// A typing command: laid out once before the next frame, however many keys came.
    pub fn typed(&mut self, id: &str, params: Value) {
        self.d.run(id, params);
        self.stale = true;
    }

    /// The document may have changed: lays it out, repaints the difference, keeps the caret shown.
    pub fn after(&mut self, cx: &mut Cx<Self>, reveal: bool) {
        self.stale = false;
        if self.preview.is_some() {
            return;
        }
        let was = std::mem::replace(&mut self.lay, self.d.s.layout());
        if !Arc::ptr_eq(&was, &self.lay) {
            let same_pages = was.pages.len() == self.lay.pages.len() && was.pages.iter().zip(&self.lay.pages).all(|(a, b)| (a.w, a.h) == (b.w, b.h));
            if !same_pages {
                self.view.set_pages(self.lay.pages.iter().map(|p| (p.w, p.h)).collect());
                cx.mark_area(self.sh.id, self.lay_page);
            } else {
                for i in self.view.visible() {
                    if let Some(r) = pagepaint::changed(&was, &self.lay, i) {
                        let s = self.view.rect_to_screen(i, [r.x, r.y, r.x + r.w, r.y + r.h]);
                        self.mark_page(cx, s);
                    }
                }
            }
            let now = Instant::now();
            self.count_due = Some(now + COUNT_AFTER);
            if self.d.dirty() && self.recover_due.is_none() {
                self.recover_due = Some(now + lite_office::files::recovery_after(self.recovery_took));
            }
            if self.board || self.outline_on || self.nav.is_open(Pane::Outline) {
                let o = self.d.outline();
                if o != self.outline {
                    self.outline = o;
                    cx.mark_area(self.sh.id, self.lay_outline);
                    face::mark(self, cx, "outl");
                }
            }
            let th = self.d.comments();
            if th != self.threads {
                self.threads = th;
                self.place_comments();
                face::mark(self, cx, "ai");
                cx.mark_area(self.sh.id, self.lay_comments);
            }
        }
        if reveal {
            self.reveal_caret(cx);
        }
        self.sync(cx);
    }

    pub fn mark_page(&self, cx: &mut Cx<Self>, r: R) {
        if let Some(r) = lite_ui::pages::cut(inflate(r, 1.0), self.lay_page) {
            cx.mark_area(self.sh.id, r);
        }
    }

    fn reveal_caret(&mut self, cx: &mut Cx<Self>) {
        let hint = self.d.s.page_hint;
        if let Some(c) = self.lay.caret_on(&self.d.s.sel.focus, hint) {
            self.d.s.page_hint = c.page;
            if self.view.reveal(c.page, [c.x - 8.0, c.top - 12.0, c.x + 8.0, c.top + c.height + 12.0]) {
                cx.mark_area(self.sh.id, self.lay_page);
            }
        }
    }

    /// The caret, the formatting row, the title's dot and the status follow the document.
    pub fn sync(&mut self, cx: &mut Cx<Self>) {
        let marks = view::marks(self);
        if marks != self.marks {
            for r in self.marks.iter().chain(&marks) {
                self.mark_page(cx, *r);
            }
            self.marks = marks;
        }
        let head = self.d.s.in_header_footer();
        if head != self.in_head {
            self.in_head = head;
            cx.mark_area(self.sh.id, self.lay_page);
        }
        self.turn_rule(cx, rule::now(self));
        let look = view::look(self);
        if look != self.look {
            let refit = look.table != self.look.table || look.style != self.look.style || look.font != self.look.font;
            self.look = look;
            if refit {
                self.place_shell();
            }
            cx.mark_area(self.sh.id, self.sh.lay.format);
        }
        let title = self.title();
        let named = self.sh.dirty != self.d.dirty() || self.sh.title != title;
        if named {
            (self.sh.dirty, self.sh.title) = (self.d.dirty(), title);
            self.place_shell();
        }
        let acts = view::actions(self);
        if self.board {
            face::sync(self, cx);
        } else {
            self.sh.sync(cx, &acts, named);
        }
        self.tell_status(cx);
    }

    /// The page scrolled: the document did not change, only where it is on screen.
    pub fn scrolled(&mut self, cx: &mut Cx<Self>) {
        self.marks = view::marks(self);
        self.turn_rule(cx, rule::scrolled(self));
        self.tell_status(cx);
    }

    fn turn_rule(&mut self, cx: &mut Cx<Self>, rule: Option<rule::Rule>) {
        if rule != self.rule {
            // Each ruler only when it changed: a scroll moves only the one down the side.
            let (old, new) = (self.rule.as_ref(), rule.as_ref());
            if old.map(|r| (&r.across, &r.marks)) != new.map(|r| (&r.across, &r.marks)) {
                for r in [old, new].into_iter().flatten() {
                    cx.mark_area(self.sh.id, r.across.r);
                }
            }
            if old.map(|r| &r.down) != new.map(|r| &r.down) {
                for r in [old, new].into_iter().flatten() {
                    cx.mark_area(self.sh.id, r.down.r);
                }
            }
            self.rule = rule;
        }
    }

    fn tell_status(&mut self, cx: &mut Cx<Self>) {
        let st = view::status(self);
        if st != self.status {
            self.status = st;
            cx.mark_area(self.sh.id, self.sh.lay.status);
        }
    }

    fn place_shell(&mut self) {
        if self.board {
            return face::place(self);
        }
        let acts = view::actions(self);
        let look = self.look.clone();
        let tools = view::tools(&look, self);
        self.sh.layout(&acts, &tools);
    }

    /// Places everything for the window's size.
    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        if self.sh.w <= 0.0 {
            return;
        }
        self.look = view::look(self);
        self.sh.title = self.title();
        self.sh.dirty = self.d.dirty();
        self.sh.format_on = self.preview.is_none();
        self.outline = self.d.outline();
        self.threads = self.d.comments();
        self.place_shell();
        view::place(self);
        // Narrow: the text flows in one column as wide as the window, at full size.
        let narrow = compact::is_compact(self.sh.w) && self.zoom.is_none();
        let v = &mut self.d.s.view;
        if narrow {
            v.mode = ViewMode::Web;
            v.web_width = (self.lay_page.2 / FULL).max(160.0);
        } else {
            v.mode = ViewMode::Print;
        }
        self.lay = self.d.s.layout();
        let shown = self.preview.as_ref().map_or(&self.lay, |p| &p.1);
        self.view.set_pages(shown.pages.iter().map(|p| (p.w, p.h)).collect());
        self.view.set_view(self.lay_page);
        self.view.set_zoom(self.zoom_value(narrow && self.preview.is_none()), None);
        self.place_comments();
        self.marks = view::marks(self);
        self.status = view::status(self);
        self.in_head = self.d.s.in_header_footer();
        self.rule = rule::now(self);
        cx.mark(self.sh.id);
    }

    fn zoom_value(&self, narrow: bool) -> f32 {
        match self.zoom {
            Some(z) => z * FULL,
            None if narrow => FULL,
            None => self.view.fit_width().min(face::full(self)),
        }
    }

    pub fn set_zoom(&mut self, cx: &mut Cx<Self>, z: Option<f32>, at: Option<(f32, f32)>) {
        let was = self.zoom.is_none();
        self.zoom = z.map(|z| z.clamp(0.3, 3.0));
        if was != self.zoom.is_none() && compact::is_compact(self.sh.w) {
            return self.relayout(cx);
        }
        self.view.set_zoom(self.zoom_value(false), at);
        self.marks = view::marks(self);
        self.rule = rule::now(self);
        self.status = view::status(self);
        cx.mark(self.sh.id);
    }

    pub fn place_comments(&mut self) {
        let h: f32 = view::cards(self).last().map_or(0.0, |c| c.0 .1 + c.0 .3 + 12.0);
        self.comments_scroll.layout(h, self.lay_comments.3 - view::PANE_HEAD);
        self.outline_scroll.layout(self.outline.len() as f32 * view::ROW + 16.0, self.lay_outline.3 - view::PANE_HEAD);
    }

    pub fn toggle_pane(&mut self, cx: &mut Cx<Self>, p: Pane) {
        if face::toggle(self, cx, p) {
            return;
        }
        if self.nav.is_stacked() {
            if self.nav.top() == p {
                self.nav.back();
            } else {
                self.nav.show(p);
            }
        } else if p == Pane::Outline {
            self.outline_on = !self.outline_on;
        } else {
            self.comments_on = !self.comments_on;
        }
        self.relayout(cx);
    }

    /// Writes the recovery copy, on a thread.
    fn write_recovery(&mut self) {
        self.recover_due = None;
        if !self.d.dirty() {
            return;
        }
        let (snap, slot, path, title) = (self.d.snap(), self.d.slot(), self.d.path.clone(), self.title());
        let format = if self.d.format == Format::Docx { Format::Docx } else { Format::Odt };
        self.jobs.spawn(move || {
            let start = Instant::now();
            if let Some(b) = snap.encode(format).ok().and_then(|(b, _)| snap.sealed(&b, format, true).ok()) {
                STORE.write_recovery(&slot, path.as_deref(), &title, format.ext(), &b);
            }
            Answer::Recovered(start.elapsed())
        });
    }

    // ---------- Messages ----------

    pub fn command(&mut self, cx: &mut Cx<Self>, msg: &str) {
        let msg = msg.trim();
        if let Some(p) = msg.strip_prefix("open ") {
            let p = PathBuf::from(p.trim());
            if self.d.path.as_ref() != Some(&p) || !self.d.dirty() {
                self.leave(cx, Next::Open(p));
            }
        } else if let Some(p) = msg.strip_prefix("changed ") {
            // The assistant wrote the file: a clean copy reloads.
            if self.d.path.as_deref() == Some(Path::new(p.trim())) && !self.d.dirty() {
                self.by_ai = true;
                self.open_path(cx, PathBuf::from(p.trim()));
            }
        } else if msg == "new" {
            self.leave(cx, Next::New("blank"));
        } else if let Some(d) = msg.strip_prefix("debug ") {
            input::debug(self, cx, d);
        }
    }

    fn event(&mut self, cx: &mut Cx<Self>, e: Ev<Act>) -> bool {
        input::event(self, cx, e)
    }
}

impl Word {
    /// What the menu of the window has; on the board all the tools, which have no row there.
    fn offers(&self) -> Vec<(Act, lite_ui::chrome::MenuEntry)> {
        if self.face.is_some() { view::everything(self) } else { lite_ui::chrome::from_actions(&view::actions(self)) }
    }
}

impl App for Word {
    /// Tab in the text.
    fn own_key(&self, _id: Id, k: &Key) -> bool {
        k.code == lite_ui::keys::code::TAB && self.sh.popup.is_none() && !self.sh.menu_open() && !self.sh.home
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        if self.board {
            face::paint(self, cv);
        } else {
            view::paint(self, cv);
        }
        if !self.traced {
            self.traced = true;
            if std::env::var_os("LITE_WORD_TRACE").is_some() {
                eprintln!("{APP}: first frame {} ms after start", self.started.elapsed().as_millis());
            }
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.sh.resized(w, h);
        // On a board the panels are widgets, never one over the other.
        self.nav.resize(if self.board { f32::MAX } else { self.sh.w });
        self.relayout(cx);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        self.leave(cx, Next::Close);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, _id: Id, ev: Pointer) {
        if face::pointer(self, cx, ev) {
            return;
        }
        // On a board the shell has its popups only.
        let look = self.look.clone();
        let (acts, tools) = if self.board { Default::default() } else { (view::actions(self), view::tools(&look, self)) };
        let e = self.sh.pointer(cx, ev, &acts, &tools);
        if !self.event(cx, e) {
            input::pointer(self, cx, ev);
        }
        face::beside(self, cx, Some(ev));
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if face::key(self, cx, &k) {
            return;
        }
        let e = self.sh.key(cx, k);
        if !self.event(cx, e) {
            input::key(self, cx, k);
        }
        face::beside(self, cx, None);
    }

    fn key_repeat(&self) -> bool {
        true
    }

    fn focus(&mut self, cx: &mut Cx<Self>, _id: Id, on: bool) {
        // Reload a clean copy of a file another program wrote.
        if on && !self.d.dirty() && !self.loading && !self.sh.home {
            if let (Some(p), Some(m)) = (self.d.path.clone(), self.d.mtime) {
                if files::mtime(&p).is_some_and(|n| n != m) {
                    self.open_path(cx, p);
                }
            }
        }
        if !on && self.recover_due.is_some() {
            self.write_recovery();
        }
    }

    fn takes_drops(&self) -> bool {
        true
    }

    fn drag_over(&mut self, cx: &mut Cx<Self>, _id: Id, at: Option<(f32, f32)>, _picture: bool) -> bool {
        input::drag_over(self, cx, at)
    }

    fn dropped(&mut self, cx: &mut Cx<Self>, _id: Id, at: (f32, f32), what: lite_ui::dnd::Dropped) {
        input::dropped(self, cx, at, what);
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        self.command(cx, msg);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if self.stale {
            self.after(cx, true);
        }
        let now = Instant::now();
        while let Some(e) = self.sh.tick(cx) {
            self.event(cx, e);
        }
        face::tick(self, cx);
        if self.view.running() {
            self.scrolled(cx);
        }
        self.view.mark_scrolled(cx, self.sh.id);
        if self.outline_scroll.running() {
            cx.mark_area(self.sh.id, self.lay_outline);
        }
        if self.comments_scroll.running() {
            cx.mark_area(self.sh.id, self.lay_comments);
        }
        if self.nav.tick() {
            cx.mark_area(self.sh.id, self.sh.lay.body);
        }
        if self.count_due.is_some_and(|d| now >= d) {
            self.count_due = None;
            self.words = self.d.s.word_count();
            self.sync(cx);
        }
        if self.recover_due.is_some_and(|d| now >= d) && self.jobs.running == 0 {
            self.write_recovery();
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.face.as_ref().is_some_and(|f| f.loom.moving()) || self.sh.animating() || self.view.running() || self.nav.running() || self.outline_scroll.running() || self.comments_scroll.running()
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let due = [self.count_due, self.recover_due.filter(|_| self.jobs.running == 0)].into_iter().flatten().map(|d| d.saturating_duration_since(now));
        due.chain(self.sh.wake_in()).chain(self.face.as_ref().map(|f| f.loom.wake_in())).min()
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        let mut v = vec![self.jobs.fd()];
        v.extend(self.sh.fds());
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        if index == 0 {
            return self.answers(cx);
        }
        if let Some(s) = self.sh.fd_ready(cx, index - 1) {
            input::pasted(self, cx, s);
        }
    }

    fn window_menu(&self, _id: Id) -> Vec<lite_ui::chrome::MenuEntry> {
        lite_ui::chrome::numbered(self.offers())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, n: u32) {
        if let Some(a) = lite_ui::chrome::pick(self.offers(), n) {
            input::act(self, cx, a);
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.relayout(cx);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `lite-word --mcp`: the assistant's tools on stdin and stdout, no window.
    if args.first().map(String::as_str) == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    let started = Instant::now();
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    lite_office::load_strings();
    if args.first().map(String::as_str) == Some("--widgets") {
        return widget::run();
    }
    let cmds: Vec<String> = args
        .iter()
        .map(|a| if a == "new" || a == "show" || a.starts_with("open ") || a.starts_with("debug ") { a.clone() } else { format!("open {}", lite_core::open::arg_path(a).display()) })
        .collect();
    if app::send(APP, cmds.first().map_or("show", String::as_str)) {
        for c in cmds.iter().skip(1) {
            app::send(APP, c);
        }
        return;
    }
    app::run(APP, |cx: &mut Cx<Word>| {
        let id = cx.open_window(WindowSpec { app_id: APP, title: "Word".to_string(), size: (980, 660), min_size: (320, 320) });
        let mut me = Word::new(id, started);
        if !me.board {
            cx.set_window_controls(id, Some(lite_ui::top::CY));
        }
        // With a file or a new document asked for, its page; else the start page.
        let home = cmds.iter().all(|c| !c.starts_with("open ") && c != "new");
        me.sh.go(cx, home);
        for c in &cmds {
            me.command(cx, c);
        }
        me.recover = STORE.recoverable();
        if let (Some(r), true) = (me.recover.first().cloned(), !me.loading) {
            input::offer_recovery(&mut me, cx, &r);
        }
        me
    });
}
