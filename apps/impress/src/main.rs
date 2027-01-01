//! lite-impress: presentations. Opens and saves .odp and .pptx, presents full screen,
//! exports PDF.
//!
//! Ported from LiteAura's Impress plugin. Its core is here unchanged
//! (lite-impress-core: the slide model, both file formats); its window drew slides
//! as HTML, here one painter ([`stage`]) draws them for the stage, the thumbnails,
//! full screen, the widget and the PDF, from the description the file writers use.
//! Text is typed on the slide (`lite_ui::boxtext`), objects move by their handles
//! (`lite_ui::objects`).
//!
//! - [`doc`]: the open deck, undo, reading and writing its file; [`pdf`];
//! - [`view`]: layout and painting; [`input`]: pointer, keys, menus;
//! - [`face`]: the board of the experimental session, with [`rehearse`], the clock of a talk;
//! - [`present`]: full screen; [`mcp`]: the assistant's tools; [`widget`].

mod doc;
mod face;
mod icons;
mod input;
mod mcp;
mod pdf;
mod present;
mod rehearse;
mod view;
mod widget;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lite_impress::{foreign, stage};
use lite_office::files::{self, Recovery, Store};
use lite_office::jobs::Jobs;
use lite_office::keep::Lost;
use lite_office::shell::{Ev, Shell};
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::boxtext::Editor;
use lite_ui::dnd::Dropped;
use lite_ui::filechooser::{Filter, Options};
use lite_ui::objects::{Guide, Handle};
use lite_ui::pagestrip::PageStrip;
use lite_ui::textarea::{TaStyle, TextArea};
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{i18n, Canvas, Key, R};

use doc::{Doc, Format, Loaded};

pub const APP: &str = "lite-impress";
pub const STORE: Store = Store { app: "impress" };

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
    Save,
    Insert,
    Present,
    Export,
    Print,
    New,
    // The slide
    AddSlide,
    CopySlide,
    DropSlide,
    Layout,
    Theme,
    Transition,
    Reveal,
    ApplyAll,
    Notes,
    // The object
    Size,
    Bold,
    Italic,
    Underline,
    Bullets,
    Numbers,
    Indent,
    Outdent,
    Left,
    Center,
    Right,
    VAlign,
    Ink,
    Fill,
    Stroke,
    StrokeWidth,
    Place,
    Fit,
    Alt,
    RowAdd,
    RowDel,
    ColAdd,
    ColDel,
    Header,
    Front,
    Back,
    Behind,
    Copy,
    Drop,
}

/// What a popup was opened for.
pub mod tag {
    pub const DOCUMENTS: u32 = 1;
    pub const INSERT: u32 = 2;
    pub const LAYOUT: u32 = 3;
    pub const THEME: u32 = 4;
    pub const TRANSITION: u32 = 5;
    pub const EXPORT: u32 = 6;
    pub const SIZE: u32 = 7;
    pub const INK: u32 = 8;
    pub const FILL: u32 = 9;
    pub const STROKE: u32 = 10;
    pub const PLACE: u32 = 11;
    pub const CONTEXT: u32 = 12;
    pub const SLIDE: u32 = 13;
    pub const VALIGN: u32 = 14;
    pub const WIDTH: u32 = 15;
    pub const OPEN: u32 = 20;
    pub const SAVE_AS: u32 = 21;
    pub const PICTURE: u32 = 22;
    pub const EXPORT_TO: u32 = 23;
    pub const SIZE_OTHER: u32 = 30;
    pub const INK_CODE: u32 = 31;
    pub const FILL_CODE: u32 = 32;
    pub const STROKE_CODE: u32 = 33;
    pub const ALT: u32 = 34;
    pub const TITLE: u32 = 35;
    pub const CHANGED: u32 = 50;
    pub const LOST: u32 = 51;
    pub const DISK: u32 = 52;
    pub const RECOVER: u32 = 53;
    pub const DELETE: u32 = 54;
    pub const PASSWORD: u32 = 55;
}

/// A protected file waiting for its password.
pub struct Locked {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    pub recovered: Option<Recovery>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Next {
    Close,
    Open(PathBuf),
    New,
}

pub enum Answer {
    Loaded { path: PathBuf, result: Result<Box<Loaded>, String>, recovered: Option<Recovery> },
    /// The file needs a password: its bytes as they are, and whether one was tried.
    Locked { file: Locked, wrong: bool },
    Saved { path: PathBuf, format: Format, rev: u64, result: Result<Vec<u8>, String> },
    /// Saving would lose this: nothing was written.
    Asks { path: PathBuf, format: Format, lost: Vec<Lost> },
    Exported { path: PathBuf, result: Result<(), String> },
    Picture { result: Result<lite_impress_core::package::Picture, String>, name: String, at: Option<(f32, f32)> },
    Printed(Result<(), String>),
    /// The recovery copy is written; how long it took.
    /// A picture for the window.
    Made(stage::Made),
    Recovered(Duration),
}

/// What is being typed in.
#[derive(Clone, PartialEq, Debug)]
pub enum Place {
    Field(&'static str),
    Text(usize),
    Cell(usize, usize, usize),
}

pub enum Drag {
    /// Object, where the press was, its box then, whether it moved.
    Move(usize, (f32, f32), R, bool),
    Size(usize, Handle, R),
    Select,
    Thumb(usize),
}

pub struct Impress {
    /// The other face, of the experimental session.
    pub face: Option<Box<face::Face>>,
    /// There is one, also while it paints.
    pub board: bool,
    pub sh: Shell<Act>,
    pub d: Doc,
    pub stage: stage::Stage,
    pub at: usize,
    /// The chosen object.
    pub object: Option<usize>,
    pub edit: Option<(Place, Editor)>,
    pub drag: Option<Drag>,
    pub guides: Vec<Guide>,
    pub strip: PageStrip,
    pub thumbs: std::collections::HashMap<usize, (u64, Pixmap)>,
    /// When the thumbnail of the slide being typed on follows.
    pub thumb_due: Option<Instant>,
    /// The slide without what is being typed.
    pub back: Option<(u64, Pixmap)>,
    /// Where the text being typed was painted last.
    pub typed_in: Option<R>,
    /// The formatting row as it was painted last.
    pub shown: Option<view::Look>,
    /// The looks the next letters take, chosen before they are typed.
    pub pen: Option<lite_impress_core::foreign::Chars>,
    /// What the last key did to the text: keys that do the same are one step.
    pub typing: u8,
    pub notes: TextArea,
    pub notes_on: bool,
    pub notes_focus: bool,
    pub lay_strip: R,
    pub lay_stage: R,
    pub lay_notes: R,
    /// The slide on the stage.
    pub page: R,
    pub show: Option<present::Present>,
    pub copied: Option<lite_impress_core::model::Element>,
    pub jobs: Jobs<Answer>,
    pub locked: Option<Locked>,
    pub recover: Vec<Recovery>,
    pub next: Option<Next>,
    pub pending: Option<(PathBuf, Format)>,
    pub recover_due: Option<Instant>,
    /// How long the last recovery copy took to write.
    recovery_took: Duration,
    pub status: (String, String),
    pub saved_at: Option<i64>,
    pub loading: bool,
    pub started: Instant,
    pub traced: bool,
}

pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

pub fn filter() -> Filter {
    Filter::new(t("plugin.impress.toolbar.presentations"), &["odp", "pptx"])
}

impl Impress {
    fn new(id: Id, started: Instant) -> Impress {
        let face = face::Face::wanted().map(Box::new);
        Impress {
            board: face.is_some(),
            face,
            sh: Shell::new(id, widget::KIND, Act::New, None, Act::Open),
            d: Doc::new(""),
            stage: stage::Stage::patient(),
            at: 0,
            object: None,
            edit: None,
            drag: None,
            guides: Vec::new(),
            strip: PageStrip::new(112.0),
            thumbs: Default::default(),
            thumb_due: None,
            back: None,
            typed_in: None,
            shown: None,
            pen: None,
            typing: 0,
            notes: TextArea::new(TaStyle::field(13.0)),
            notes_on: false,
            notes_focus: false,
            lay_strip: R::default(),
            lay_stage: R::default(),
            lay_notes: R::default(),
            page: R::default(),
            show: None,
            copied: None,
            jobs: Jobs::new().expect("a socket pair"),
            locked: None,
            recover: Vec::new(),
            next: None,
            pending: None,
            recover_due: None,
            recovery_took: Duration::ZERO,
            status: Default::default(),
            saved_at: None,
            loading: false,
            started,
            traced: false,
        }
    }

    pub fn slide(&self) -> &lite_impress_core::model::DeckSlide {
        &self.d.st.slides[self.at]
    }

    pub fn title(&self) -> String {
        if self.d.title.is_empty() {
            t("plugin.impress.toolbar.titlePlaceholder").to_string()
        } else {
            self.d.title.clone()
        }
    }

    // ---------- The document ----------

    fn show_deck(&mut self, cx: &mut Cx<Self>, d: Doc) {
        self.sh.go(cx, false);
        face::plain(self, cx);
        self.d = d;
        self.d.named = self.board;
        face::fresh(self);
        self.at = 0;
        self.object = None;
        self.edit = None;
        // Its parts are in the file that goes.
        self.copied = None;
        self.back = None;
        self.stage.clear();
        self.thumbs.clear();
        self.saved_at = None;
        self.recover_due = None;
        self.load_notes();
        self.relayout(cx);
        cx.set_title(self.sh.id, &format!("{} – Impress", self.title()));
        files::trim_heap();
    }

    pub fn new_document(&mut self, cx: &mut Cx<Self>) {
        self.show_deck(cx, Doc::new(""));
    }

    fn load_notes(&mut self) {
        let n = self.slide().base.notes.clone();
        self.notes.set_text(&n, &self.sh.text);
    }

    pub fn load(&mut self, cx: &mut Cx<Self>, path: PathBuf, recovered: Option<Recovery>) {
        self.loading = true;
        self.busy(cx);
        // The same file again, written by someone else: the password is known.
        let lock = self.d.lock.clone().filter(|_| self.d.path.as_ref() == Some(&path));
        self.jobs.spawn(move || {
            let bytes = match std::fs::read(&path) {
                Ok(b) => b,
                Err(e) => return Answer::Loaded { path, result: Err(e.to_string()), recovered },
            };
            let again = lock.and_then(|l| doc::unlock_again(&bytes, &l).ok());
            match again.map_or_else(|| doc::load(bytes.clone()), Ok) {
                Err(e) if e == doc::LOCKED => Answer::Locked { file: Locked { path, bytes, recovered }, wrong: false },
                r => Answer::Loaded { path, result: r.map(Box::new), recovered },
            }
        });
    }

    /// Tries `password` on the file that waits for one.
    pub fn unlock(&mut self, cx: &mut Cx<Self>, password: lite_office::crypt::Secret) {
        let Some(file) = self.locked.take() else { return };
        self.loading = true;
        self.busy(cx);
        self.jobs.spawn(move || match doc::unlock(&file.bytes, &password) {
            Ok(l) => Answer::Loaded { path: file.path, result: Ok(Box::new(l)), recovered: file.recovered },
            Err(lite_office::crypt::Closed::Wrong) => Answer::Locked { file, wrong: true },
            Err(e) => Answer::Loaded { path: file.path, result: Err(e.to_string()), recovered: file.recovered },
        });
    }

    pub fn busy(&mut self, cx: &mut Cx<Self>) {
        self.sh.busy = Some(Instant::now());
        cx.mark_area(self.sh.id, self.sh.lay.title);
    }

    pub fn leave(&mut self, cx: &mut Cx<Self>, next: Next) {
        input::commit(self, cx);
        if self.d.dirty() {
            self.next = Some(next);
            let name = self.title();
            self.sh.ask_changed(cx, &name, tag::CHANGED);
        } else {
            self.go(cx, next);
        }
    }

    pub fn go(&mut self, cx: &mut Cx<Self>, next: Next) {
        STORE.drop_recovery(&self.d.slot());
        match next {
            Next::Close => cx.quit(),
            Next::Open(p) => self.load(cx, p, None),
            Next::New => self.new_document(cx),
        }
    }

    pub fn save(&mut self, cx: &mut Cx<Self>) {
        input::commit(self, cx);
        let Some(path) = self.d.path.clone() else { return self.save_as(cx) };
        if self.d.mtime.is_some() && files::mtime(&path).is_some_and(|m| Some(m) != self.d.mtime) {
            let name = self.title();
            return self.sh.ask_disk(cx, &name, tag::DISK);
        }
        self.write(cx, path, self.d.format);
    }

    pub fn save_as(&mut self, cx: &mut Cx<Self>) {
        input::commit(self, cx);
        let o = self.save_options(self.d.format).filter(Filter::new(".odp, .pptx", &["odp", "pptx"]));
        self.sh.files(cx, o, tag::SAVE_AS);
    }

    pub fn save_options(&self, f: Format) -> Options {
        let dir = self.d.path.as_deref().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(files::documents);
        Options::save(&files::file_name(&self.title(), f.ext())).start(dir)
    }

    pub fn write(&mut self, cx: &mut Cx<Self>, path: PathBuf, format: Format) {
        let (snap, rev, accepted) = (self.d.snap(), self.d.rev(), self.d.accepted);
        self.busy(cx);
        self.jobs.spawn(move || {
            let result = match snap.written(format) {
                Ok(w) if !w.lost.is_empty() && !accepted => return Answer::Asks { path, format, lost: w.lost },
                Ok(w) => snap.sealed(w.bytes.clone(), format, false).and_then(|b| STORE.write(&path, &b).map_err(|e| e.to_string())).map(|_| w.bytes),
                Err(e) => Err(e),
            };
            Answer::Saved { path, format, rev, result }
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
                    match (result, recovered) {
                        (Err(e), _) => self.sh.say(cx, format!("{}: {e}", t("lite.office.openFailed")), true),
                        (Ok(l), Some(r)) => {
                            let mut d = Doc::opened(*l, r.path.clone(), &r.title);
                            d.set_dirty();
                            self.show_deck(cx, d);
                            self.recover_due = Some(Instant::now());
                            STORE.drop_recovered(&r);
                        }
                        (Ok(l), None) => {
                            let d = Doc::opened(*l, Some(path.clone()), &files::title_of(&path));
                            if d.path.is_none() {
                                self.show_deck(cx, d);
                                self.sh.say(cx, t("lite.office.damaged"), true);
                                continue;
                            }
                            self.show_deck(cx, d);
                            STORE.touch(&path);
                            notify_widgets();
                        }
                    }
                }
                Answer::Locked { file, wrong } => {
                    self.loading = false;
                    let name = file.recovered.as_ref().map_or_else(|| files::title_of(&file.path), |r| r.title.clone());
                    self.locked = Some(file);
                    self.sh.ask_password(cx, &name, wrong, tag::PASSWORD);
                }
                Answer::Asks { path, format, lost } => {
                    let name = self.title();
                    self.sh.ask_lost(cx, &name, &lost, tag::LOST);
                    self.pending = Some((path, format));
                }
                Answer::Saved { path, format, rev, result } => match result {
                    Ok(bytes) => {
                        STORE.drop_recovery(&self.d.slot());
                        self.d.saved(&path, format, bytes, rev);
                        self.saved_at = Some(files::now());
                        STORE.touch(&path);
                        notify_widgets();
                        cx.set_title(self.sh.id, &format!("{} – Impress", self.title()));
                        self.sync(cx);
                        if let Some(n) = self.next.take() {
                            self.go(cx, n);
                        }
                    }
                    Err(e) => {
                        self.next = None;
                        self.sh.say(cx, format!("{}: {e}", t("lite.office.saveFailed")), true);
                    }
                },
                Answer::Exported { path, result } => match result {
                    Ok(()) => self.sh.say(cx, format!("{}: {}", t("lite.office.saved"), path.file_name().unwrap_or_default().to_string_lossy()), false),
                    Err(e) => self.sh.say(cx, format!("{}: {e}", t("plugin.impress.toast.exportFailed")), true),
                },
                Answer::Picture { result, name, at } => match result {
                    Ok(p) => input::add_picture(self, cx, p, &name, at),
                    Err(e) => self.sh.say(cx, format!("{}: {e}", t("plugin.impress.toast.pictureFailed")), true),
                },
                Answer::Printed(Ok(())) => {}
                Answer::Printed(Err(e)) => self.sh.say(cx, format!("{} {e}", t("lite.office.print")), true),
                Answer::Recovered(took) => self.recovery_took = took,
                Answer::Made(m) => {
                    self.back = None;
                    if self.stage.put(m) && self.show.is_none() {
                        cx.mark_area(self.sh.id, self.lay_strip);
                        cx.mark_area(self.sh.id, self.lay_stage);
                    }
                    self.fetch();
                }
            }
        }
    }

    /// Makes the pictures that were not there when the window was painted, one after the
    /// other: the window goes on meanwhile.
    fn fetch(&mut self) {
        if let Some(j) = self.stage.job() {
            let pictures = self.d.pictures.clone();
            self.jobs.spawn(move || Answer::Made(j.run(&pictures)));
        }
    }

    fn write_recovery(&mut self) {
        self.recover_due = None;
        if !self.d.dirty() {
            return;
        }
        let (snap, slot, path, title) = (self.d.snap(), self.d.slot(), self.d.path.clone(), self.title());
        let format = if self.d.format == Format::Pptx { Format::Pptx } else { Format::Odp };
        self.jobs.spawn(move || {
            let start = Instant::now();
            if let Ok(b) = snap.encode(format).and_then(|b| snap.sealed(b, format, true)) {
                STORE.write_recovery(&slot, path.as_deref(), &title, format.ext(), &b);
            }
            Answer::Recovered(start.elapsed())
        });
    }

    // ---------- Changes ----------

    /// Changes the slide on the stage, as one step (see [`Doc::change`]).
    pub fn change(&mut self, cx: &mut Cx<Self>, what: Option<&str>, f: impl FnOnce(&mut lite_impress_core::model::DeckSlide)) {
        self.quietly(what, f);
        self.changed(cx);
    }

    /// The change alone: what shows is not touched.
    pub fn quietly(&mut self, what: Option<&str>, f: impl FnOnce(&mut lite_impress_core::model::DeckSlide)) {
        let at = self.at;
        let text = &self.sh.text;
        self.d.change(at, what.map(|w| format!("{at}/{w}")), |st| {
            let unit = st.design.as_ref().map(|d| d.unit);
            let s = &mut st.slides[at];
            let was = unit.map(|_| s.elements.clone());
            f(s);
            if let (Some(unit), Some(was)) = (unit, was) {
                foreign::edit::refit_all(&was, &mut s.elements, unit, text);
            }
            s.base.fit = stage::fit(s, text);
        });
    }

    /// What was typed shows in its box; the rest of the stage only when it is not the
    /// `same`, the thumbnail when the typing rests.
    pub fn typed(&mut self, cx: &mut Cx<Self>, same: bool) {
        if self.d.dirty() && self.recover_due.is_none() {
            self.recover_due = Some(Instant::now() + lite_office::files::recovery_after(self.recovery_took));
        }
        self.thumb_due = Some(Instant::now() + Duration::from_millis(500));
        let now = view::typed(self).map(|t| view::to_screen(self, t.area()));
        match (self.typed_in, now) {
            (Some(a), Some(b)) if same => {
                let r = lite_ui::geom::union(a, b);
                cx.mark_area(self.sh.id, (r.0 - 12.0, r.1 - 12.0, r.2 + 24.0, r.3 + 24.0));
            }
            _ => cx.mark_area(self.sh.id, self.lay_stage),
        }
        self.typed_in = now;
    }

    /// The deck changed: the stage, the thumbnails and the bars follow.
    pub fn changed(&mut self, cx: &mut Cx<Self>) {
        if self.d.dirty() && self.recover_due.is_none() {
            self.recover_due = Some(Instant::now() + lite_office::files::recovery_after(self.recovery_took));
        }
        self.at = self.at.min(self.d.st.slides.len() - 1);
        if self.object.is_some_and(|i| i >= self.slide().elements.len()) {
            self.object = None;
        }
        if self.strip.len() != self.d.st.slides.len() {
            view::place(self);
        }
        (self.thumb_due, self.typed_in) = (None, None);
        cx.mark_area(self.sh.id, self.lay_stage);
        cx.mark_area(self.sh.id, self.lay_strip);
        self.sync(cx);
    }

    /// Shows slide `i`.
    pub fn turn(&mut self, cx: &mut Cx<Self>, i: usize) {
        input::commit(self, cx);
        let i = i.min(self.d.st.slides.len() - 1);
        if i != self.at {
            self.at = i;
            self.object = None;
            self.load_notes();
        }
        self.strip.active = i;
        self.strip.reveal(i);
        cx.mark_area(self.sh.id, self.lay_strip);
        cx.mark_area(self.sh.id, self.lay_stage);
        cx.mark_area(self.sh.id, self.lay_notes);
        self.sync(cx);
    }

    pub fn choose(&mut self, cx: &mut Cx<Self>, i: Option<usize>) {
        if self.object != i {
            self.object = i;
            cx.mark_area(self.sh.id, self.lay_stage);
            self.sync(cx);
        }
    }

    // ---------- Layout ----------

    pub fn sync(&mut self, cx: &mut Cx<Self>) {
        let title = self.title();
        let named = self.sh.dirty != self.d.dirty() || self.sh.title != title;
        (self.sh.dirty, self.sh.title) = (self.d.dirty(), title);
        let (acts, look) = (view::actions(self), view::look(self));
        let tools = view::tools(self, &look);
        self.sh.layout(&acts, &tools);
        drop(tools);
        face::lay_out(self);
        self.shown = Some(look);
        cx.mark_area(self.sh.id, self.sh.lay.format);
        self.sh.sync(cx, &acts, named);
        face::sync(self, cx);
        let st = view::status(self);
        if st != self.status {
            self.status = st;
            cx.mark_area(self.sh.id, self.sh.lay.status);
        }
    }

    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        if self.sh.w <= 0.0 {
            return;
        }
        self.sync(cx);
        view::place(self);
        cx.mark(self.sh.id);
    }

    pub fn command(&mut self, cx: &mut Cx<Self>, msg: &str) {
        let msg = msg.trim();
        if let Some(p) = msg.strip_prefix("open ") {
            let p = PathBuf::from(p.trim());
            if self.d.path.as_ref() != Some(&p) || !self.d.dirty() {
                self.leave(cx, Next::Open(p));
            }
        } else if let Some(p) = msg.strip_prefix("changed ") {
            if self.d.path.as_deref() == Some(Path::new(p.trim())) && !self.d.dirty() {
                self.load(cx, PathBuf::from(p.trim()), None);
            }
        } else if msg == "new" {
            self.leave(cx, Next::New);
        } else if let Some(d) = msg.strip_prefix("debug ") {
            input::debug(self, cx, d);
        }
    }
}

impl Impress {
    /// What the menu of the window has; on the board all the tools, which have no row there.
    fn offers(&self) -> Vec<(Act, lite_ui::chrome::MenuEntry)> {
        if self.face.is_some() { view::everything(self) } else { lite_ui::chrome::from_actions(&view::actions(self)) }
    }
}

impl App for Impress {
    /// Tab goes to the next box or cell; a running show takes every key.
    fn own_key(&self, _id: Id, k: &Key) -> bool {
        self.show.is_some() || (k.code == lite_ui::keys::code::TAB && self.sh.popup.is_none() && !self.sh.menu_open() && !self.sh.home)
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        if self.show.is_some() {
            present::paint(self, cv);
        } else {
            view::paint(self, cv);
        }
        self.fetch();
        if !self.traced {
            self.traced = true;
            if std::env::var_os("LITE_IMPRESS_TRACE").is_some() {
                eprintln!("{APP}: first frame {} ms after start", self.started.elapsed().as_millis());
            }
        }
    }

    /// The screen stays on during a presentation.
    fn keeps_awake(&self) -> Option<Id> {
        self.show.is_some().then_some(self.sh.id)
    }

    fn configured(&mut self, cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.sh.resized(w, h);
        if let Some(p) = &mut self.show {
            p.resized();
        }
        self.relayout(cx);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        if self.show.is_some() {
            return present::stop(self, cx);
        }
        self.leave(cx, Next::Close);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, _id: Id, ev: Pointer) {
        if self.show.is_some() {
            return present::pointer(self, cx, ev);
        }
        if face::pointer(self, cx, &ev) {
            return;
        }
        let (acts, look) = (view::actions(self), view::look(self));
        let tools = view::tools(self, &look);
        let e = self.sh.pointer(cx, ev, &acts, &tools);
        if !input::event(self, cx, e) {
            input::pointer(self, cx, ev);
        }
        face::beside(self, cx, Some(&ev));
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if self.show.is_some() {
            return present::key(self, cx, k);
        }
        if face::key(self, cx, &k) {
            return;
        }
        let e = self.sh.key(cx, k);
        if !input::event(self, cx, e) {
            input::key(self, cx, k);
        }
        face::beside(self, cx, None);
    }

    fn key_repeat(&self) -> bool {
        true
    }

    fn focus(&mut self, cx: &mut Cx<Self>, _id: Id, on: bool) {
        if on && !self.d.dirty() && !self.loading && !self.sh.home {
            if let (Some(p), Some(m)) = (self.d.path.clone(), self.d.mtime) {
                if files::mtime(&p).is_some_and(|n| n != m) {
                    self.load(cx, p, None);
                }
            }
        }
        if !on && self.recover_due.is_some() {
            self.write_recovery();
        }
    }

    fn drag_over(&mut self, _cx: &mut Cx<Self>, _id: Id, at: Option<(f32, f32)>, _picture: bool) -> bool {
        at.is_some() && self.sh.popup.is_none() && !self.loading && self.show.is_none()
    }

    fn dropped(&mut self, cx: &mut Cx<Self>, _id: Id, at: (f32, f32), what: Dropped) {
        input::dropped(self, cx, at, what);
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        self.command(cx, msg);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        while let Some(e) = self.sh.tick(cx) {
            input::event(self, cx, e);
        }
        face::tick(self, cx);
        self.strip.mark_scrolled(cx, self.sh.id);
        if self.thumb_due.is_some_and(|d| Instant::now() >= d) {
            self.thumb_due = None;
            cx.mark_area(self.sh.id, self.lay_strip);
            face::sync(self, cx);
        }
        if self.show.is_some() {
            present::tick(self, cx);
        }
        if self.notes.scrolling() {
            cx.mark_area(self.sh.id, self.lay_notes);
        }
        if self.recover_due.is_some_and(|d| Instant::now() >= d) && self.jobs.running == 0 {
            self.write_recovery();
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.sh.animating() || self.strip.running() || self.notes.scrolling() || self.show.as_ref().map_or_else(|| self.face.as_ref().is_some_and(|f| f.loom.moving()), |p| p.running())
    }

    fn wake_in(&self) -> Option<Duration> {
        let due = self.recover_due.filter(|_| self.jobs.running == 0).map(|d| d.saturating_duration_since(Instant::now()));
        let thumb = self.thumb_due.map(|d| d.saturating_duration_since(Instant::now()));
        let clock = self.face.as_ref().filter(|_| self.show.is_none()).and_then(|f| f.clock.next());
        due.into_iter().chain(thumb).chain(clock).chain(self.sh.wake_in()).chain(self.face.as_ref().map(|f| f.loom.wake_in())).min()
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
    // `lite-impress --mcp`: the assistant's tools on stdin and stdout, no window.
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
    app::run(APP, |cx: &mut Cx<Impress>| {
        let id = cx.open_window(WindowSpec { app_id: APP, title: "Impress".to_string(), size: (980, 640), min_size: (320, 320) });
        let mut me = Impress::new(id, started);
        if me.face.is_none() {
            cx.set_window_controls(id, Some(lite_ui::top::CY));
        }
        // With a file or a new document asked for, its page; else the start page.
        let home = cmds.iter().all(|c| !c.starts_with("open ") && c != "new");
        me.sh.go(cx, home);
        face::plain(&me, cx);
        me.d.named = me.board;
        for c in &cmds {
            me.command(cx, c);
        }
        me.recover = STORE.recoverable();
        if let (Some(r), true) = (me.recover.first().cloned(), !me.loading) {
            me.sh.ask_recover(cx, &r.title, tag::RECOVER);
        }
        me
    });
}

/// Events the shell hands on.
pub type Event = Ev<Act>;
