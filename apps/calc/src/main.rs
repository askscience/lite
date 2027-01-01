//! lite-calc: spreadsheets. Opens and saves .xlsx, .ods and CSV.
//!
//! Ported from LiteAura's Calc plugin. Its core is here unchanged (lite-calc-core:
//! the formula engine, the workbook, both file formats); what its window worked out
//! in JavaScript is Rust now: numbers and dates in the user's language
//! (`lite_calc_core::locale`), undo, selections and charts ([`doc`]), the virtual
//! grid (`lite_ui::grid`) and the charts (`lite_ui::plot`).
//!
//! - [`doc`]: the open workbook, undo, reading and writing its file;
//! - [`view`]: layout and painting; [`input`]: pointer, keys, menus;
//! - [`mcp`]: the assistant's tools; [`widget`]: Recent spreadsheets.

mod args;
mod doc;
mod face;
mod facts;
mod floats;
mod icons;
mod input;
mod marks;
mod mcp;
mod print;
mod splice;
mod view;
mod widget;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lite_calc_core::engine::Pos;
use lite_calc_core::locale::Locale;
use lite_calc_core::workbook::{Sheet, Workbook};
use lite_impress::stage::Stage;
use lite_office::files::{self, Recovery, Store};
use lite_office::jobs::Jobs;
use lite_office::keep::Lost;
use lite_office::shell::{Ev, Shell};
use lite_ui::autocomplete::Autocomplete;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::dnd::Dropped;
use lite_ui::field::TextField;
use lite_ui::filechooser::{Filter, Options};
use lite_ui::grid::{Axis, Block, Grid};
use lite_ui::tip::Tip;
use lite_ui::{i18n, Canvas, Key, R};

use doc::{Doc, Format, Loaded};

pub const APP: &str = "lite-calc";
pub const STORE: Store = Store { app: "calc" };
pub const COL_W: f32 = 100.0;
pub const ROW_H: f32 = 24.0;

pub fn t(key: &str) -> &str {
    i18n::t(key)
}

/// The user's way of writing numbers and dates.
pub fn locale() -> Locale {
    Locale::of(i18n::language(), i18n::tn("plugin.calc.value", "true"), i18n::tn("plugin.calc.value", "false"))
        .names(["months", "monthsShort"].map(|k| i18n::tn("lite.office", k)), ["weekdays", "weekdaysShort"].map(|k| i18n::tn("lite.office", k)))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Act {
    Undo,
    Redo,
    Open,
    Delete,
    Save,
    Export,
    Print,
    New,
    Bold,
    Italic,
    Underline,
    Strike,
    Ink,
    Fill,
    Left,
    Center,
    Right,
    Wrap,
    Size,
    Borders,
    Number,
    Clear,
    Sort,
    Filter,
    Freeze,
    Chart,
}

/// What a popup was opened for.
pub mod tag {
    pub const DOCUMENTS: u32 = 1;
    pub const INK: u32 = 2;
    pub const FILL: u32 = 3;
    pub const BORDERS: u32 = 4;
    pub const NUMBER: u32 = 5;
    pub const SORT: u32 = 6;
    pub const FILTER: u32 = 7;
    pub const FREEZE: u32 = 8;
    pub const EXPORT: u32 = 9;
    pub const CONTEXT: u32 = 10;
    pub const TAB: u32 = 11;
    pub const ZOOM: u32 = 12;
    pub const CHART: u32 = 13;
    pub const SIZE: u32 = 14;
    pub const OPEN: u32 = 20;
    pub const SAVE_AS: u32 = 21;
    pub const INK_CODE: u32 = 30;
    pub const FILL_CODE: u32 = 31;
    pub const RENAME: u32 = 32;
    pub const CONDITION: u32 = 33;
    pub const CHART_TITLE: u32 = 34;
    pub const CHART_RANGE: u32 = 35;
    pub const TITLE: u32 = 36;
    pub const CHANGED: u32 = 50;
    pub const LOST: u32 = 51;
    pub const DISK: u32 = 52;
    pub const RECOVER: u32 = 53;
    pub const DELETE: u32 = 54;
    pub const DELETE_SHEET: u32 = 55;
    pub const PASSWORD: u32 = 56;
    pub const CHECK: u32 = 57;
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
    Saved { path: PathBuf, format: Format, rev: u64, result: Result<Box<doc::Written>, String> },
    /// The file would have to be written anew and lose this: nothing was written.
    Asks { path: PathBuf, format: Format, lost: Vec<Lost> },
    Printed(Result<(), String>),
    /// The recovery copy is written; how long it took.
    Recovered(Duration),
}

/// The cell being edited: one text, shown in the cell and in the formula bar.
pub struct Edit {
    pub at: (usize, usize),
    pub field: TextField,
    pub in_bar: bool,
    /// Arrows leave the cell (it was typed over, not opened).
    pub quick: bool,
    /// Where a reference picked with the pointer stands in the text.
    pub pick: Option<(usize, usize, (usize, usize))>,
}

pub enum Drag {
    Select,
    Cols(usize),
    Rows(usize),
    /// Column or row, its size before, where the press was.
    ColSize(usize, f32, f32),
    RowSize(usize, f32, f32),
    /// Chart, offset of the press from its corner.
    Chart(usize, f32, f32),
    ChartSize(usize),
    Pick,
    /// The corner of these cells, to go on with them.
    Fill(Block),
}

/// How far the window zooms out and in.
const ZOOM: (f32, f32) = (0.5, 2.0);

pub struct Calc {
    pub sh: Shell<Act>,
    pub d: Doc,
    pub grid: Grid,
    pub zoom: f32,
    /// The sheet that `zoom` is for, and the zoom set by hand on the others.
    zoomed: (usize, String),
    zooms: HashMap<String, f32>,
    pub anchor: (usize, usize),
    pub active: (usize, usize),
    pub edit: Option<Edit>,
    pub chart: Option<usize>,
    /// The pictures and shapes on the sheet: which, the cell each is anchored to, and its
    /// box from there.
    pub floats: Vec<(usize, Pos, [f64; 4])>,
    pub stage: Stage,
    /// A chart as it is dragged: its rectangle.
    pub ghost: Option<R>,
    pub drag: Option<Drag>,
    pub look: lite_calc_core::workbook::CellFormat,
    /// The filter and freeze tools are lit.
    lit: (bool, bool),
    pub hidden: std::collections::BTreeSet<u32>,
    pub lay_bar: R,
    pub lay_grid: R,
    pub lay_tabs: R,
    pub parts: Vec<(R, view::Hit)>,
    pub hover: Option<view::Hit>,
    pub tabs_from: usize,
    /// The filter column or the sheet a popup is about.
    pub about: usize,
    pub header_row: bool,
    /// Further columns to sort by after the first, and whether down from the last.
    pub then: Vec<(usize, bool)>,
    /// Functions and names that begin with the word being typed in a formula, where that
    /// word is in it, and whether the arrows went to one.
    pub hints: Autocomplete,
    pub hint: (usize, usize, bool),
    /// What each of `hints` puts in the cell, when they are what the cell takes.
    pub picks: Option<Vec<String>>,
    /// Notes, links and what a cell takes, beside the cells they are of.
    pub tips: Vec<Tip>,
    /// The button that opens the list of the active cell.
    pub arrow: Option<R>,
    /// The pointer is on the window.
    pub over: bool,
    pub copied: Option<input::Copied>,
    pub jobs: Jobs<Answer>,
    pub recover: Vec<Recovery>,
    pub next: Option<Next>,
    pub pending: Option<(PathBuf, Format)>,
    pub locked: Option<Locked>,
    pub recover_due: Option<Instant>,
    /// How long the last recovery copy took to write.
    recovery_took: Duration,
    pub status: (String, String),
    pub saved_at: Option<i64>,
    pub loading: bool,
    pub started: Instant,
    pub traced: bool,
    /// The other face, of the experimental session.
    pub face: Option<Box<face::Face>>,
    /// The grid is a widget that has not grown: the table alone, as wide as there is room.
    pub small: bool,
}

pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

pub fn filter() -> Filter {
    Filter::new(t("plugin.calc.bar.spreadsheets"), &["ods", "xlsx", "xlsm", "csv", "tsv"])
}

fn blank() -> Doc {
    let name = format!("{} 1", t("plugin.calc.tabs.base"));
    Doc::new(Workbook { sheets: vec![Sheet::named(&name)], ..Default::default() }, "", locale())
}

impl Calc {
    fn new(id: Id, started: Instant) -> Calc {
        let mut grid = Grid::new();
        grid.handle = true;
        Calc {
            sh: Shell::new(id, widget::KIND, Act::New, None, Act::Open),
            d: blank(),
            grid,
            zoom: 1.0,
            zoomed: (usize::MAX, String::new()),
            zooms: HashMap::new(),
            anchor: (0, 0),
            active: (0, 0),
            edit: None,
            chart: None,
            floats: Vec::new(),
            stage: Stage::default(),
            ghost: None,
            drag: None,
            look: Default::default(),
            lit: (false, false),
            hidden: Default::default(),
            lay_bar: R::default(),
            lay_grid: R::default(),
            lay_tabs: R::default(),
            parts: Vec::new(),
            hover: None,
            tabs_from: 0,
            about: 0,
            header_row: true,
            then: Vec::new(),
            hints: Autocomplete::new(""),
            hint: (0, 0, false),
            picks: None,
            tips: Vec::new(),
            arrow: None,
            over: false,
            copied: None,
            jobs: Jobs::new().expect("a socket pair"),
            recover: Vec::new(),
            next: None,
            pending: None,
            locked: None,
            recover_due: None,
            recovery_took: Duration::ZERO,
            status: Default::default(),
            saved_at: None,
            loading: false,
            started,
            traced: false,
            face: face::Face::wanted().map(Box::new),
            small: false,
        }
    }

    pub fn sel(&self) -> Block {
        let b = Block::of(self.anchor, self.active);
        if b.is_cell() { b } else { self.grid.spread(b) }
    }

    // ---------- The document ----------

    pub fn title(&self) -> String {
        if self.d.title.is_empty() {
            t("plugin.calc.sheet.untitled").to_string()
        } else {
            self.d.title.clone()
        }
    }

    fn show(&mut self, cx: &mut Cx<Self>, d: Doc) {
        self.sh.go(cx, false);
        face::plain(self, cx);
        self.d = d;
        self.d.named = self.face.is_some();
        face::fresh(self);
        self.zooms.clear();
        self.zoomed.0 = usize::MAX;
        self.stage.clear();
        (self.anchor, self.active) = ((0, 0), (0, 0));
        self.edit = None;
        self.hints.close();
        self.picks = None;
        self.then.clear();
        self.chart = None;
        self.copied = None;
        self.saved_at = None;
        self.recover_due = None;
        self.tabs_from = 0;
        self.relayout(cx);
        self.first();
        self.grid.jump(0.0, 0.0);
        cx.set_title(self.sh.id, &format!("{} – Calc", self.title()));
        files::trim_heap();
    }

    pub fn new_document(&mut self, cx: &mut Cx<Self>) {
        self.show(cx, blank());
    }

    pub fn load(&mut self, cx: &mut Cx<Self>, path: PathBuf, recovered: Option<Recovery>) {
        self.loading = true;
        self.busy(cx);
        // The same file again, written by someone else: the password is known.
        let lock = self.d.lock.clone().filter(|_| self.d.path.as_ref() == Some(&path));
        self.jobs.spawn(move || {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let bytes = match std::fs::read(&path) {
                Ok(b) => b,
                Err(e) => return Answer::Loaded { path, result: Err(e.to_string()), recovered },
            };
            let again = lock.and_then(|l| doc::unlock_again(&name, &bytes, &l).ok());
            match again.map_or_else(|| doc::load(&name, bytes.clone()), Ok) {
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
        self.jobs.spawn(move || {
            let name = file.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match doc::unlock(&name, &file.bytes, &password) {
                Ok(l) => Answer::Loaded { path: file.path, result: Ok(Box::new(l)), recovered: file.recovered },
                Err(lite_office::crypt::Closed::Wrong) => Answer::Locked { file, wrong: true },
                Err(e) => Answer::Loaded { path: file.path, result: Err(e.to_string()), recovered: file.recovered },
            }
        });
    }

    fn busy(&mut self, cx: &mut Cx<Self>) {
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
        let Some(path) = self.d.path.clone() else { return self.save_as(cx, Format::Ods) };
        if self.d.mtime.is_some() && files::mtime(&path).is_some_and(|m| Some(m) != self.d.mtime) {
            let name = self.title();
            return self.sh.ask_disk(cx, &name, tag::DISK);
        }
        self.save_to(cx, path, self.d.format);
    }

    pub fn save_as(&mut self, cx: &mut Cx<Self>, format: Format) {
        input::commit(self, cx);
        let name = files::file_name(&self.title(), format.ext());
        let dir = self.d.path.as_deref().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(files::documents);
        self.sh.files(cx, Options::save(&name).filter(Filter::new(".ods, .xlsx, .csv", &["ods", "xlsx", "csv"])).start(dir), tag::SAVE_AS);
    }

    /// Saves, asking first when the format holds less.
    pub fn save_to(&mut self, cx: &mut Cx<Self>, path: PathBuf, format: Format) {
        let lost = if self.d.accepted { Vec::new() } else { self.d.format_loses(format) };
        if !lost.is_empty() {
            self.sh.ask_lost(cx, &files::title_of(&path), &lost, tag::LOST);
            self.pending = Some((path, format));
            return;
        }
        self.write(cx, path, format);
    }

    pub fn write(&mut self, cx: &mut Cx<Self>, path: PathBuf, format: Format) {
        let (snap, rev, accepted) = (self.d.snap(), self.d.rev(), self.d.accepted);
        self.busy(cx);
        self.jobs.spawn(move || {
            let result = match snap.encode(format) {
                Ok(w) if !w.lost.is_empty() && !accepted => return Answer::Asks { path, format, lost: w.lost },
                Ok(w) => snap.sealed(&w.bytes, format, false).and_then(|b| STORE.write(&path, &b).map_err(|e| e.to_string())).map(|_| Box::new(w)),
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
                            let mut d = Doc::opened(*l, r.path.clone(), &r.title, locale());
                            d.set_dirty();
                            self.show(cx, d);
                            self.recover_due = Some(Instant::now());
                            STORE.drop_recovered(&r);
                        }
                        (Ok(l), None) => {
                            let d = Doc::opened(*l, Some(path.clone()), &files::title_of(&path), locale());
                            if d.path.is_none() {
                                self.show(cx, d);
                                self.sh.say(cx, t("lite.office.damaged"), true);
                                continue;
                            }
                            self.show(cx, d);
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
                    Ok(w) => {
                        STORE.drop_recovery(&self.d.slot());
                        self.d.saved(&path, format, *w, rev);
                        self.saved_at = Some(files::now());
                        STORE.touch(&path);
                        notify_widgets();
                        cx.set_title(self.sh.id, &format!("{} – Calc", self.title()));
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
                Answer::Printed(Ok(())) => {}
                Answer::Printed(Err(e)) => self.sh.say(cx, format!("{} {e}", t("lite.office.print")), true),
                Answer::Recovered(took) => self.recovery_took = took,
            }
        }
    }

    fn write_recovery(&mut self) {
        self.recover_due = None;
        if !self.d.dirty() {
            return;
        }
        let (snap, slot, path, title) = (self.d.snap(), self.d.slot(), self.d.path.clone(), self.title());
        let format = if self.d.format == Format::Xlsx { Format::Xlsx } else { Format::Ods };
        self.jobs.spawn(move || {
            let start = Instant::now();
            if let Some(b) = snap.encode(format).ok().and_then(|w| snap.sealed(&w.bytes, format, true).ok()) {
                STORE.write_recovery(&slot, path.as_deref(), &title, format.ext(), &b);
            }
            Answer::Recovered(start.elapsed())
        });
    }

    // ---------- Layout ----------

    /// The sheet's sizes changed (or another sheet shows): the grid's axes anew.
    pub fn axes(&mut self) {
        let (rows, hidden) = self.d.heights();
        self.floats = self.d.sheet().extras.floats.iter().filter_map(|f| Some((f.id, f.at, f.now(self.d.sheet(), &hidden)?.map(f64::from)))).collect();
        self.hidden = hidden;
        let mut cols = self.d.widths();
        // On a board a small table has the whole width.
        let more = self.face.as_ref().map_or(1.0, |f| f.stretch);
        cols.values_mut().for_each(|w| *w *= more);
        let s = self.d.sheet();
        self.grid.cols = Axis::new(s.cols as usize, COL_W * more, cols);
        self.grid.rows = Axis::new(s.rows as usize, ROW_H, rows);
        self.grid.frozen = ((s.freeze.rows).min(s.rows) as usize, (s.freeze.cols).min(s.cols) as usize);
        self.grid.merged = s.merged.iter().map(|(a, b)| Block { r0: a.row as usize - 1, c0: a.col as usize, r1: b.row as usize - 1, c1: b.col as usize }).collect();
        self.grid.zoom = self.zoom;
        self.grid.barless = self.face.is_some();
        if self.face.is_some() && self.grid.rows.even() {
            // No row is cut in two at the foot of a board.
            let row = ROW_H * self.zoom;
            self.lay_grid.3 = ((self.lay_grid.3 - face::BARS) / row + 0.01).floor().max(1.0) * row + face::BARS;
        }
        (self.grid.leftward, self.grid.plain, self.grid.bare) = (s.setup.leftward, s.setup.no_grid || self.small, s.setup.no_heads || self.small);
        // The bars of a board stand beside the cells: what scrolls is only what shows.
        let (v, bars) = (self.lay_grid, if self.face.is_some() { face::BARS } else { 0.0 });
        self.grid.layout((v.0, v.1, v.2 - bars, v.3 - bars));
    }

    /// The grid went on: its pixels move, unless a row of another height is covered at its foot.
    pub fn scrolled(&mut self, cx: &mut Cx<Self>, across: bool) {
        if self.grid.running() && self.face.is_some() && !self.grid.rows.even() {
            cx.mark_area(self.sh.id, self.lay_grid);
        }
        self.grid.mark_scrolled(cx, self.sh.id, across);
    }

    fn place_shell(&mut self) {
        let acts = view::actions(self);
        let tools = view::tools(self);
        self.sh.layout(&acts, &tools);
        face::lay_out(self);
    }

    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        if self.sh.w <= 0.0 {
            return;
        }
        let last = (self.d.sheet().rows as usize - 1, self.d.sheet().cols as usize - 1);
        for p in [&mut self.anchor, &mut self.active] {
            *p = (p.0.min(last.0), p.1.min(last.1));
        }
        self.look = self.d.look(self.active.0, self.active.1);
        (self.sh.title, self.sh.dirty) = (self.title(), self.d.dirty());
        self.own_zoom();
        self.place_shell();
        view::place(self);
        face::fit(self);
        self.axes();
        self.status = view::status(self);
        cx.mark(self.sh.id);
    }

    /// After a change of cells: repaints the grid's rows that differ, or all of it.
    pub fn changed(&mut self, cx: &mut Cx<Self>, sizes: bool) {
        if self.d.dirty() && self.recover_due.is_none() {
            self.recover_due = Some(Instant::now() + lite_office::files::recovery_after(self.recovery_took));
        }
        let grown = self.grid.rows.len() != self.d.sheet().rows as usize || self.grid.cols.len() != self.d.sheet().cols as usize;
        if sizes || grown || self.d.sheet().filter.is_some() {
            self.axes();
        }
        cx.mark_area(self.sh.id, self.lay_grid);
        self.sync(cx);
    }

    /// The bars and the status follow the selection and the document.
    pub fn sync(&mut self, cx: &mut Cx<Self>) {
        let look = self.d.look(self.active.0, self.active.1);
        let s = self.d.sheet();
        let lit = (s.filter.is_some(), s.freeze != Default::default());
        if look != self.look || lit != self.lit {
            (self.look, self.lit) = (look, lit);
            cx.mark_area(self.sh.id, self.sh.lay.format);
        }
        let title = self.title();
        let named = self.sh.dirty != self.d.dirty() || self.sh.title != title;
        if named {
            (self.sh.dirty, self.sh.title) = (self.d.dirty(), title);
            self.place_shell();
        }
        let acts = view::actions(self);
        self.sh.sync(cx, &acts, named);
        cx.mark_area(self.sh.id, self.lay_bar);
        let st = view::status(self);
        if st != self.status {
            self.status = st;
            cx.mark_area(self.sh.id, self.sh.lay.status);
        }
        face::sync(self, cx);
    }

    /// Moves the selection: only what it leaves and enters is painted again.
    pub fn select(&mut self, cx: &mut Cx<Self>, anchor: (usize, usize), active: (usize, usize), reveal: bool) {
        let was = (self.anchor, self.active);
        if self.chart.take().is_some() {
            cx.mark_area(self.sh.id, self.lay_grid);
        }
        let old = self.sel();
        (self.anchor, self.active) = (anchor, active);
        let new = self.sel();
        if was != (anchor, active) {
            for b in [old, new] {
                if let Some(r) = self.grid.shown(self.grid.spread(b)) {
                    cx.mark_area(self.sh.id, r);
                }
            }
            // The headers tell the rows and columns.
            let g = self.lay_grid;
            cx.mark_area(self.sh.id, (g.0, g.1, g.2, self.grid.heads().1 + 1.0));
            cx.mark_area(self.sh.id, (g.0, g.1, self.grid.heads().0 + 1.0, g.3));
        }
        if reveal && self.grid.reveal(active.0, active.1) {
            cx.mark_area(self.sh.id, g_rect(self));
        }
        self.retip(cx);
        self.sync(cx);
    }

    /// Whether the cell is in view: not scrolled away, nor under the frozen ones.
    pub fn on_view(&self, r: usize, c: usize) -> bool {
        let b = self.grid.merged_at(r, c).unwrap_or(Block { r0: r, c0: c, r1: r, c1: c });
        let (rows, cols) = self.grid.visible();
        let (fr, fc) = self.grid.frozen;
        (b.r0 < fr || (b.r0 < rows.end && b.r1 >= rows.start)) && (b.c0 < fc || (b.c0 < cols.end && b.c1 >= cols.start)) && self.grid.rows.size(b.r0) > 0.0 && self.grid.cols.size(b.c0) > 0.0
    }

    /// The cards beside the cells after the pointer or the selection moved.
    pub fn retip(&mut self, cx: &mut Cx<Self>) {
        let (tips, arrow) = (std::mem::take(&mut self.tips), self.arrow);
        view::place_tips(self);
        let old = tips.iter().filter(|t| !self.tips.contains(t));
        let new = self.tips.iter().filter(|t| !tips.contains(t));
        for t in old.chain(new) {
            cx.mark_area(self.sh.id, t.area());
        }
        if arrow != self.arrow {
            for r in [arrow, self.arrow].into_iter().flatten() {
                cx.mark_area(self.sh.id, r);
            }
        }
    }

    /// Begins at the first cell that shows.
    fn first(&mut self) {
        let shows = |a: &Axis| (0..a.len()).find(|i| a.size(*i) > 0.0).unwrap_or(0);
        self.active = self.grid.holder(shows(&self.grid.rows), shows(&self.grid.cols));
        self.anchor = self.active;
        self.look = self.d.look(self.active.0, self.active.1);
    }

    /// Every sheet has its zoom: the one in its file until the user changes it.
    fn own_zoom(&mut self) {
        let (at, name) = (self.d.wb.active, &self.d.sheet().name);
        if *name == self.zoomed.1 && self.zoomed.0 != usize::MAX {
            return self.zoomed.0 = at;
        }
        // The same sheet with a new name keeps its zoom.
        let renamed = at == self.zoomed.0 && !self.d.wb.sheets.iter().any(|s| s.name == self.zoomed.1);
        if renamed {
            self.zooms.insert(name.clone(), self.zoom);
        } else {
            let own = self.d.sheet().setup.zoom.map_or(1.0, |z| z as f32 / 100.0);
            self.zoom = self.zooms.get(name).copied().unwrap_or(own).clamp(ZOOM.0, ZOOM.1);
        }
        self.zoomed = (at, name.clone());
    }

    pub fn set_zoom(&mut self, cx: &mut Cx<Self>, z: f32) {
        self.zoom = z.clamp(ZOOM.0, ZOOM.1);
        self.zooms.insert(self.d.sheet().name.clone(), self.zoom);
        self.axes();
        self.status = view::status(self);
        cx.mark(self.sh.id);
    }

    pub fn show_sheet(&mut self, cx: &mut Cx<Self>, i: usize) {
        input::commit(self, cx);
        self.then.clear();
        self.d.show_sheet(i);
        (self.anchor, self.active) = ((0, 0), (0, 0));
        self.chart = None;
        self.relayout(cx);
        self.first();
        self.grid.jump(0.0, 0.0);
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

fn g_rect(me: &Calc) -> R {
    me.lay_grid
}

impl Calc {
    /// What the menu of the window has; on the board all the tools, which have no row there.
    fn offers(&self) -> Vec<(Act, lite_ui::chrome::MenuEntry)> {
        if self.face.is_some() { view::everything(self) } else { lite_ui::chrome::from_actions(&view::actions(self)) }
    }
}

impl App for Calc {
    /// Tab goes to the next cell.
    fn own_key(&self, _id: Id, k: &Key) -> bool {
        k.code == lite_ui::keys::code::TAB && self.sh.popup.is_none() && !self.sh.menu_open() && !self.sh.home
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        view::paint(self, cv);
        if !self.traced {
            self.traced = true;
            if std::env::var_os("LITE_CALC_TRACE").is_some() {
                eprintln!("{APP}: first frame {} ms after start", self.started.elapsed().as_millis());
            }
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.sh.resized(w, h);
        self.relayout(cx);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        self.leave(cx, Next::Close);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, _id: Id, ev: Pointer) {
        if face::pointer(self, cx, &ev) {
            return;
        }
        let (acts, tools) = (view::actions(self), view::tools(self));
        let e = self.sh.pointer(cx, ev, &acts, &tools);
        if !input::event(self, cx, e) {
            input::pointer(self, cx, ev);
        }
        face::beside(self, cx, Some(&ev));
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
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

    fn takes_drops(&self) -> bool {
        true
    }

    fn drag_over(&mut self, _cx: &mut Cx<Self>, _id: Id, at: Option<(f32, f32)>, picture: bool) -> bool {
        at.is_some() && !picture && self.sh.popup.is_none() && !self.loading
    }

    fn dropped(&mut self, cx: &mut Cx<Self>, _id: Id, _at: (f32, f32), what: Dropped) {
        if let Dropped::Files(f) = what {
            if let Some(p) = f.into_iter().find(|p| filter().matches(&p.to_string_lossy())) {
                self.leave(cx, Next::Open(p));
            }
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        self.command(cx, msg);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        while let Some(e) = self.sh.tick(cx) {
            input::event(self, cx, e);
        }
        self.scrolled(cx, false);
        face::tick(self, cx);
        if self.recover_due.is_some_and(|d| Instant::now() >= d) && self.jobs.running == 0 {
            self.write_recovery();
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.sh.animating() || self.grid.running() || self.face.as_ref().is_some_and(|f| f.loom.moving())
    }

    fn wake_in(&self) -> Option<Duration> {
        let due = self.recover_due.filter(|_| self.jobs.running == 0).map(|d| d.saturating_duration_since(Instant::now()));
        due.into_iter().chain(self.sh.wake_in()).chain(self.face.as_ref().map(|f| f.loom.wake_in())).min()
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
    // `lite-calc --mcp`: the assistant's tools on stdin and stdout, no window.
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
    app::run(APP, |cx: &mut Cx<Calc>| {
        let id = cx.open_window(WindowSpec { app_id: APP, title: "Calc".to_string(), size: (980, 640), min_size: (320, 320) });
        let mut me = Calc::new(id, started);
        if me.face.is_none() {
            cx.set_window_controls(id, Some(lite_ui::top::CY));
        }
        // With a file or a new document asked for, its page; else the start page.
        let home = cmds.iter().all(|c| !c.starts_with("open ") && c != "new");
        me.sh.go(cx, home);
        face::plain(&me, cx);
        me.d.named = me.face.is_some();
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
