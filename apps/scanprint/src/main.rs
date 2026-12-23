//! lite-scanprint: printers, the print queue and scanning (LiteAura's
//! `scanprint` plugin, with the print dialog and service of its server).
//!
//! No drivers: printers are spoken to in IPP (IPP Everywhere, AirPrint),
//! scanners in eSCL, both found by announcement; CUPS queues and SANE scanners
//! show too where those run (`lite-scanprint-core`). Everything slow runs on a
//! thread per task that answers through a channel, so an idle window sleeps;
//! only a job under way is asked about, every few seconds.
//!
//! **Nothing prints without a click**: a file always opens the print dialog,
//! the test page and "Print again" ask first, and so does every request of the
//! assistant, for scans too.
//!
//! Commands (also the messages a running window takes):
//!
//! | Command | Does |
//! |---|---|
//! | (none), `show` | the window |
//! | `print FILE` | the print dialog for a file (how other apps print) |
//! | `devices`, `queue`, `scan` | that section |
//! | `ask-print JSON`, `ask-scan JSON` | the assistant's request, to confirm |
//! | `refresh` | read the printers and the queue again |

mod dialog;
mod input;
mod mcp;
mod panel;
mod scanner;
mod text;
mod view;
mod widget;

use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_scanprint_core::discover::{self, Found};
use lite_scanprint_core::jobs::Jobs;
use lite_scanprint_core::printers::{self, Book, Device};
use lite_scanprint_core::sane::ScanError;
use lite_scanprint_core::scan::{Ready, Scanner};
use lite_scanprint_core::{admin, testpage, Error, Job, PrintOptions, Printer, PrinterState};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::chrome::{self, MenuEntry};
use lite_ui::column::Column;
use lite_ui::compact::{Align, Toolbar};
use lite_ui::dialog::{Confirm, Prompt};
use lite_ui::feedback::Toast;
use lite_ui::menu::Menu;
use lite_ui::panes::PaneStack;
use lite_ui::{i18n, Canvas, Key, Text, R};
use serde_json::Value;

use dialog::PrintDialog;
use scanner::ScanView;

pub const APP: &str = "lite-scanprint";
/// The queue is asked this often while a job is under way, then less.
const POLL: Duration = Duration::from_secs(3);
const POLL_LATER: Duration = Duration::from_secs(15);

pub fn t(key: &str) -> &'static str {
    i18n::tn("plugin.scanprint", key)
}

pub mod icons {
    use lite_ui::icon;
    use lite_ui::tiny_skia::Color;
    use lite_ui::Canvas;

    macro_rules! named {
        ($($f:ident = $n:literal),* $(,)?) => {
            $(pub fn $f(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) { icon::draw(cv, $n, x, y, s, c); })*
        };
    }
    named!(
        printer = "ui/printer", scanner = "ui/scanner", queue = "ui/list", refresh = "ui/refresh", plus = "ui/plus", star = "ui/star", pause = "ui/pause",
        play = "ui/play", globe = "ui/globe", pencil = "ui/pencil", pin = "ui/pin", trash = "ui/trash", close = "ui/close", eye = "ui/eye", save = "ui/save",
        expand = "ui/expand", folder = "ui/folder-open", file = "ui/file", warning = "ui/warning",
    );
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Section(u8),
    Refresh,
    More,
    MoreRow(u8),
    Back,
    // Devices.
    Printer(u16),
    Add(u16),
    Scanner(u16),
    Test,
    Default,
    Pause,
    Resume,
    Web,
    Rename,
    Place,
    Remove,
    // Queue.
    JobPause(u16),
    JobResume(u16),
    JobCancel(u16),
    JobAgain(u16),
    // Scan.
    PickScanner,
    Source(u8),
    Mode(u8),
    Dpi,
    Format(u8),
    Preview,
    Scan,
    Save,
    CancelScan,
    Whole,
    Glass,
    Page(u16),
    PageBack,
    PageForward,
    PageDelete,
    PagesClear,
    ShowFiles,
    // The print dialog.
    Destination,
    Copies(i8),
    AllPages,
    SomePages,
    PagesField,
    Colour(bool),
    TwoSided,
    Paper,
    Print,
    CancelPrint,
    CloseDialog,
    PrevPage,
    NextPage,
    MenuRow(u16),
    DlgOk,
    DlgCancel,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    List,
    Detail,
}

/// What a yes does.
pub enum Yes {
    Test(Device),
    Again(Job),
    Remove(Device),
    ClearPages,
    Scan(Value),
}

/// What a typed line is for.
pub enum Typed {
    Rename(String),
    Place(String),
}

/// What the open list chooses.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choose {
    Destination,
    Paper,
    Scanner,
    Dpi,
}

/// What a task thread answers.
pub enum Done {
    Printers(Vec<Device>),
    Found(Vec<Found>),
    Added(String, Result<String, Error>),
    /// The queue: under way, finished, and printed just now.
    Queue(Vec<Job>, Vec<Job>, Vec<lite_scanprint_core::jobs::Mine>),
    /// An administration step: what to say when it went well.
    Admin(Result<String, admin::AdminError>),
    Job(Result<(), Error>),
    /// Pages of the document made for the printer.
    Step(usize, usize),
    Printed(String, Result<i32, Error>),
    /// The document to print, its pages, or why not (an i18n key).
    Document(PathBuf, Result<(Arc<Vec<u8>>, usize), &'static str>),
    PagePicture(usize, Option<lite_ui::tiny_skia::Pixmap>),
    Scanners(Result<Vec<Scanner>, ScanError>),
    Opened(String, Result<Ready, ScanError>),
    Scanned(Result<bool, ScanError>),
    Saved(Result<Vec<PathBuf>, String>),
    Pictures(scanner::Pictures),
}

pub struct ScanPrint {
    pub win: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    /// Devices, Queue, Scan.
    pub section: usize,
    pub book: Book,
    pub devices: Option<Vec<Device>>,
    pub found: Option<Vec<Found>>,
    adding: Vec<String>,
    pub selected: Option<String>,
    pub active: Vec<Job>,
    pub finished: Vec<Job>,
    pub queue_known: bool,
    next_poll: Option<Instant>,
    poll_until: Instant,
    pub scan: ScanView,

    pub panes: PaneStack<Pane>,
    pub bar: Toolbar<Hit>,
    pub list: Column<Hit>,
    pub detail: Column<Hit>,
    pub tabs_r: R,
    pub tabs_labels: bool,
    pub list_r: R,
    pub detail_r: R,
    pub hits: Vec<(R, Hit)>,
    pub print: Option<PrintDialog>,
    /// The window opened only to print: it closes with the dialog.
    pub only_print: bool,
    pub confirm: Option<(Confirm, Yes)>,
    pub prompt: Option<(Prompt, Typed)>,
    pub menu: Option<(Menu, Choose)>,
    pub toast: Toast,
    pub fx: Fades<Hit>,
    pub fx_running: bool,
    /// Spinners turn from here.
    pub born: Instant,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    wake: UnixStream,
    tell: Arc<UnixStream>,
}

pub fn dir() -> PathBuf {
    lite_core::paths::data_dir("scanprint")
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn load_book() -> Book {
    Book::load(&dir().join("printers.json"))
}

pub fn load_jobs() -> Jobs {
    Jobs::load(&dir().join("jobs.json"))
}

/// Worst first: a printer's reason and the words for it.
const REASONS: [(&str, &str, bool); 13] = [
    ("offline", "print.reason.offline", true),
    ("media-jam", "print.reason.jam", true),
    ("media-empty", "print.reason.noPaper", true),
    ("media-needed", "print.reason.noPaper", true),
    ("door-open", "print.reason.door", true),
    ("cover-open", "print.reason.door", true),
    ("toner-empty", "print.reason.noInk", true),
    ("marker-supply-empty", "print.reason.noInk", true),
    ("toner-low", "print.reason.lowInk", false),
    ("marker-supply-low", "print.reason.lowInk", false),
    ("media-low", "print.reason.lowPaper", false),
    ("paused", "print.state.stopped", true),
    ("connecting-to-device", "print.reason.offline", true),
];

/// A printer's state in words, and whether it keeps it from printing.
pub fn status(p: &Printer) -> (&'static str, bool) {
    if let Some((_, key, bad)) = REASONS.iter().find(|(r, ..)| p.reasons.iter().any(|x| x == r)) {
        return (i18n::t(key), *bad);
    }
    match p.state {
        _ if !p.accepting => (i18n::t("print.state.rejecting"), true),
        PrinterState::Printing => (i18n::t("print.state.printing"), false),
        PrinterState::Stopped => (i18n::t("print.state.stopped"), true),
        PrinterState::Idle => (i18n::t("print.state.idle"), false),
    }
}

/// Widgets read their data again.
pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

/// A desktop notification, where there is something to show one.
fn notify(title: &str, body: &str) {
    let _ = std::process::Command::new("sh").args(["-c", r#"command -v notify-send >/dev/null && notify-send -a "$0" -- "$1" "$2" &"#, t("title"), title, body]).status();
}

impl ScanPrint {
    /// Runs a task on a thread of its own; its answer comes to [`App::tick`].
    pub fn spawn(&self, f: impl FnOnce(&dyn Fn(Done)) + Send + 'static) {
        let (tx, tell) = (self.tx.clone(), self.tell.clone());
        let r = std::thread::Builder::new().name("task".into()).spawn(move || {
            f(&|d| {
                let _ = tx.send(d);
                let _ = (&*tell).write_all(b"1");
            })
        });
        if let Err(e) = r {
            eprintln!("{APP}: {e}");
        }
    }

    // ---------- printers ----------

    pub fn read_printers(&mut self) {
        let book = self.book.clone();
        self.spawn(move |done| {
            let list = book.list();
            // One is offline: maybe it only has another address now.
            let lost = list.iter().any(|d| !d.is_cups() && d.printer.reasons.iter().any(|r| r == "offline"));
            done(Done::Printers(list));
            if lost {
                let mut book = book;
                if book.follow(&discover::find_printers()) {
                    let mut jobs = load_jobs();
                    book.printers.iter().for_each(|p| jobs.readdress(&p.id, &p.uri));
                    done(Done::Printers(book.list()));
                }
            }
        });
    }

    pub fn look_for_printers(&mut self) {
        self.found = None;
        self.spawn(|done| done(Done::Found(discover::find_printers())));
    }

    pub fn device(&self, id: &str) -> Option<&Device> {
        self.devices.iter().flatten().find(|d| d.id() == id)
    }

    pub fn current(&self) -> Option<&Device> {
        self.selected.as_deref().and_then(|s| self.device(s))
    }

    pub fn is_adding(&self, uri: &str) -> bool {
        self.adding.iter().any(|u| u == uri)
    }

    fn add(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(f) = self.nearby().get(i).cloned() else { return };
        if self.is_adding(&f.uri) {
            return;
        }
        self.adding.push(f.uri.clone());
        let mut book = self.book.clone();
        let taken: Vec<String> = self.devices.iter().flatten().map(|d| d.id().to_string()).collect();
        self.spawn(move |done| {
            let r = book.add(&f, &taken);
            done(Done::Added(f.uri, r));
        });
        self.relayout(cx);
    }

    /// Printers found that are not here yet.
    pub fn nearby(&self) -> Vec<Found> {
        self.book.not_added(self.found.clone().unwrap_or_default(), self.devices.as_deref().unwrap_or_default())
    }

    /// An administration step on a CUPS queue, off the UI thread.
    fn admin(&self, said: String, f: impl FnOnce() -> Result<(), admin::AdminError> + Send + 'static) {
        self.spawn(move |done| done(Done::Admin(f().map(|()| said))));
    }

    fn make_default(&mut self, d: Device) {
        let said = i18n::tf("plugin.scanprint.devices.madeDefault", &[("name", d.label())]);
        if d.is_cups() {
            self.book.default = None;
            let _ = self.book.save();
            let id = d.id().to_string();
            self.admin(said, move || admin::make_default(&id));
        } else {
            self.book.default = Some(d.id().to_string());
            let ok = self.book.save();
            self.spawn(move |done| done(Done::Admin(ok.map(|()| said).map_err(|e| admin::AdminError::Failed(e.to_string())))));
        }
    }

    fn change_details(&mut self, d: &Device, name: &str, place: &str) {
        let (id, name, place) = (d.id().to_string(), name.to_string(), place.to_string());
        if d.is_cups() {
            self.admin(String::new(), move || admin::details(&id, &name, &place));
        } else {
            let r = self.book.details(&id, &name, &place).map(|()| String::new()).map_err(|e| admin::AdminError::Failed(e.to_string()));
            self.spawn(move |done| done(Done::Admin(r)));
        }
    }

    fn remove(&mut self, d: Device) {
        let said = i18n::tf("plugin.scanprint.devices.removed", &[("name", d.label())]);
        self.selected = None;
        if d.is_cups() {
            let id = d.id().to_string();
            self.admin(said, move || admin::remove(&id));
        } else {
            self.book.remove(d.id());
            self.spawn(move |done| done(Done::Admin(Ok(said))));
        }
    }

    // ---------- printing: only ever called from a click on a yes ----------

    /// Sends a document to `d`.
    pub fn send(&mut self, d: Device, pdf: Arc<Vec<u8>>, o: PrintOptions, stop: Arc<AtomicBool>) {
        self.book.last = Some(d.id().to_string());
        let _ = self.book.save();
        self.spawn(move |done| {
            let mut jobs = load_jobs();
            let r = printers::print(&d, pdf, &o, &mut jobs, &mut |i, n| {
                done(Done::Step(i, n));
                !stop.load(std::sync::atomic::Ordering::Relaxed)
            });
            done(Done::Printed(d.label().to_string(), r));
        });
    }

    fn send_test(&mut self, d: Device) {
        let when = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        let pdf = Arc::new(testpage::pdf(d.label(), &when));
        let o = PrintOptions { title: t("action.testPage").into(), copies: 1, ..PrintOptions::default() };
        self.send(d, pdf, o, Arc::default());
    }

    // ---------- the queue ----------

    pub fn read_queue(&mut self) {
        let book = self.book.clone();
        self.next_poll = None;
        self.spawn(move |done| {
            let mut jobs = load_jobs();
            let ended = jobs.refresh();
            let active = printers::queue(&book, &mut jobs, false);
            done(Done::Queue(active, printers::queue(&book, &mut jobs, true), ended));
        });
    }

    /// Whether the queue is worth asking about again.
    fn plan_poll(&mut self) {
        let now = Instant::now();
        self.next_poll = (!self.active.is_empty()).then(|| now + if now < self.poll_until { POLL } else { POLL_LATER });
    }

    fn watch_queue(&mut self) {
        self.poll_until = Instant::now() + Duration::from_secs(300);
        self.read_queue();
    }

    /// A job's printer as people call it.
    pub fn printer_name(&self, id: &str) -> String {
        self.device(id).map(|d| d.label().to_string()).unwrap_or_else(|| id.to_string())
    }

    /// Does one thing to a job of the queue.
    pub fn job_step(&mut self, job: Job, what: Hit) {
        let direct = load_jobs().list().iter().any(|j| j.printer == job.printer && j.id == job.id);
        self.spawn(move |done| {
            let r = match what {
                Hit::JobCancel(_) if direct => load_jobs().cancel(&job.printer, job.id),
                Hit::JobCancel(_) => printers::cups().cancel(job.id),
                Hit::JobPause(_) => printers::cups().hold(job.id),
                Hit::JobResume(_) => printers::cups().release(job.id),
                _ => printers::cups().restart(job.id),
            };
            done(Done::Job(r));
        });
    }

    /// Whether a job is CUPS' (it can be held, released and printed again).
    pub fn is_cups_job(&self, j: &Job) -> bool {
        self.device(&j.printer).is_some_and(Device::is_cups)
    }

    // ---------- the window ----------

    pub fn say(&mut self, cx: &mut Cx<Self>, msg: &str, error: bool) {
        if !msg.is_empty() {
            self.toast.show(msg.to_string(), error);
        }
        cx.mark(self.win);
    }

    pub fn go(&mut self, cx: &mut Cx<Self>, section: usize) {
        self.section = section;
        self.panes.reset();
        self.list.scroll.reset();
        self.detail.scroll.reset();
        match section {
            1 => self.watch_queue(),
            2 if !self.scan.looked => self.look_for_scanners(),
            _ => {}
        }
        self.relayout(cx);
    }

    /// Asks before something that cannot be undone or spends paper.
    pub fn ask(&mut self, cx: &mut Cx<Self>, msg: String, ok: &str, danger: bool, yes: Yes) {
        let mut c = Confirm::new(msg, ok, i18n::t("common.cancel"), danger);
        c.layout(&self.text, self.w, self.h);
        self.confirm = Some((c, yes));
        cx.mark(self.win);
    }

    pub fn answer_yes(&mut self, cx: &mut Cx<Self>) {
        let Some((_, yes)) = self.confirm.take() else { return };
        match yes {
            Yes::Test(d) => self.send_test(d),
            Yes::Again(j) => self.job_step(j, Hit::JobAgain(0)),
            Yes::Remove(d) => self.remove(d),
            Yes::ClearPages => self.clear_pages(),
            Yes::Scan(v) => self.assistant_scan(&v),
        }
        self.relayout(cx);
    }

    pub fn typed(&mut self, cx: &mut Cx<Self>) {
        let Some((p, what)) = self.prompt.take() else { return };
        let v = p.value().trim().to_string();
        match what {
            Typed::Rename(id) if !v.is_empty() => {
                if let Some(d) = self.device(&id).cloned() {
                    self.change_details(&d, &v, &d.printer.location);
                }
            }
            Typed::Place(id) => {
                if let Some(d) = self.device(&id).cloned() {
                    self.change_details(&d, d.label(), &v);
                }
            }
            _ => {}
        }
        cx.mark(self.win);
    }

    fn command(&mut self, cx: &mut Cx<Self>, line: &str) {
        let line = line.trim();
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        match cmd {
            "print" => self.open_print(cx, Path::new(rest), None),
            "ask-print" => {
                let v: Value = serde_json::from_str(rest).unwrap_or(Value::Null);
                let path = PathBuf::from(v["path"].as_str().unwrap_or(""));
                self.open_print(cx, &path, Some(v));
            }
            "ask-scan" => {
                let v: Value = serde_json::from_str(rest).unwrap_or(Value::Null);
                self.section = 2;
                if !self.scan.looked {
                    self.look_for_scanners();
                }
                let name = v["scanner_name"].as_str().unwrap_or("").to_string();
                let msg = i18n::tf("lite.scanprint.confirmScan", &[("scanner", &name)]);
                self.ask(cx, msg, t("scan.scan"), false, Yes::Scan(v));
                self.relayout(cx);
            }
            "devices" => self.go(cx, 0),
            "queue" => self.go(cx, 1),
            "scan" => self.go(cx, 2),
            "refresh" => {
                self.book = load_book();
                self.read_printers();
                self.watch_queue();
            }
            _ => cx.mark(self.win),
        }
    }

    fn answer(&mut self, cx: &mut Cx<Self>, d: Done) {
        match d {
            Done::Printers(list) => {
                // Addresses may have changed while asking.
                self.book = load_book();
                if self.selected.is_none() && !self.panes.is_stacked() {
                    self.selected = list.first().map(|d| d.id().to_string());
                }
                self.devices = Some(list);
                self.dialog_printers();
                notify_widgets();
            }
            Done::Found(f) => self.found = Some(f),
            Done::Added(uri, r) => {
                self.adding.retain(|u| *u != uri);
                match r {
                    Ok(id) => {
                        self.book = load_book();
                        let name = self.book.printers.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
                        self.say(cx, &i18n::tf("plugin.scanprint.devices.added", &[("name", &name)]), false);
                        self.selected = Some(id);
                        self.read_printers();
                    }
                    Err(e) => {
                        eprintln!("{APP}: {e}");
                        self.say(cx, t("error.unreachable"), true);
                    }
                }
            }
            Done::Queue(active, finished, ended) => {
                (self.active, self.finished, self.queue_known) = (active, finished, true);
                self.plan_poll();
                for j in ended {
                    use lite_scanprint_core::JobState::*;
                    let on = i18n::tf("print.notify.jobOn", &[("title", &j.title), ("printer", &self.printer_name(&j.printer))]);
                    match j.state() {
                        Completed => notify(i18n::t("print.notify.done"), &on),
                        Aborted => notify(i18n::t("print.notify.failed"), &on),
                        _ => {}
                    }
                }
                notify_widgets();
            }
            Done::Admin(r) => {
                match r {
                    Ok(said) => self.say(cx, &said, false),
                    Err(e) => {
                        eprintln!("{APP}: {}", e.message());
                        let key = match e {
                            admin::AdminError::NotAllowed => "error.notAllowed",
                            admin::AdminError::Unreachable => "error.unreachable",
                            _ => "error.failed",
                        };
                        self.say(cx, t(key), true);
                    }
                }
                self.read_printers();
            }
            Done::Job(r) => {
                match r {
                    Err(Error::NotFound | Error::Invalid(_)) => self.say(cx, t("queue.againGone"), true),
                    Err(e) => {
                        eprintln!("{APP}: {e}");
                        self.say(cx, t("error.failed"), true);
                    }
                    Ok(()) => {}
                }
                self.watch_queue();
            }
            Done::Step(i, n) => {
                if let Some(p) = &mut self.print {
                    p.sending = Some((i, n));
                }
            }
            Done::Printed(name, r) => {
                let was_dialog = self.print.is_some();
                match r {
                    Ok(_) => {
                        self.print = None;
                        self.only_print = false;
                        if was_dialog {
                            self.section = 1;
                        }
                        self.say(cx, &i18n::tf("print.sent", &[("printer", &name)]), false);
                        self.watch_queue();
                    }
                    Err(e) => {
                        eprintln!("{APP}: {e}");
                        let stopped = self.print.as_mut().is_some_and(|p| {
                            p.sending = None;
                            p.stopped()
                        });
                        if stopped {
                            self.close_print(cx);
                        } else {
                            self.say(cx, i18n::t("print.failed"), true);
                        }
                    }
                }
            }
            Done::Document(path, r) => self.document_ready(cx, path, r),
            Done::PagePicture(i, pm) => {
                if let Some(p) = &mut self.print {
                    p.picture = pm.map(|pm| (i, pm));
                }
            }
            Done::Scanners(r) => self.scanners_found(r),
            Done::Opened(device, r) => self.scanner_opened(device, r),
            Done::Scanned(r) => self.scan_ended(cx, r),
            Done::Saved(r) => self.scan_saved(cx, r),
            Done::Pictures(p) => self.scan.pictures = p,
        }
        self.relayout(cx);
    }
}

impl App for ScanPrint {
    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.hits);
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if (self.w, self.h) != (w as f32, h as f32) {
            (self.w, self.h) = (w as f32, h as f32);
            self.layout();
        }
        cx.mark(id);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        self.scan.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        cx.quit();
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, _id: Id, ev: Pointer) {
        self.on_pointer(cx, ev);
    }

    fn key(&mut self, cx: &mut Cx<Self>, key: Key) {
        self.on_key(cx, key);
    }

    fn key_repeat(&self) -> bool {
        self.prompt.is_some() || self.print.is_some()
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        self.only_print = false;
        self.command(cx, msg);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        if self.fx_running {
            let running = self.fx.running();
            self.fx_running = !running.is_empty();
            for k in running {
                self.mark_hit(cx, k);
            }
        }
        if self.panes.running() {
            self.panes.tick();
            cx.mark(self.win);
        }
        if self.list.scroll.running() || self.detail.scroll.running() || self.print.as_ref().is_some_and(|p| p.col.scroll.running()) {
            cx.mark(self.win);
        }
        if self.toast.expire(now) {
            cx.mark(self.win);
        }
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        while let Ok(d) = self.rx.try_recv() {
            self.answer(cx, d);
        }
        for r in self.spinning() {
            cx.mark_area(self.win, r);
        }
        if self.next_poll.is_some_and(|t| now >= t) {
            self.read_queue();
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running || self.panes.running() || self.list.scroll.running() || self.detail.scroll.running() || self.print.as_ref().is_some_and(|p| p.col.scroll.running()) || !self.spinning().is_empty()
    }

    fn wake_in(&self) -> Option<Duration> {
        [self.toast.deadline(), self.next_poll].into_iter().flatten().min().map(|t| t.saturating_duration_since(Instant::now()) + Duration::from_millis(1))
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        vec![self.wake.as_fd()]
    }

    fn window_menu(&self, _id: Id) -> Vec<MenuEntry> {
        chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, n: u32) {
        if let Some(h) = chrome::pick(self.menu_list(), n) {
            self.press(cx, h, 0.0, 0.0);
        }
    }
}

fn main() {
    let first = std::env::args().nth(1);
    // `lite-scanprint --mcp`: the MCP server on stdin/stdout, no window.
    if first.as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    if first.as_deref() == Some("--widgets") {
        return widget::run();
    }
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // A file from a shell may be named from its folder.
    if args.len() >= 2 && args[0] == "print" {
        let p = args[1..].join(" ");
        let p = std::fs::canonicalize(&p).map(|p| p.display().to_string()).unwrap_or(p);
        args = vec!["print".into(), p];
    }
    let msg = if args.is_empty() { "show".to_string() } else { args.join(" ") };
    if app::send(APP, &msg) || msg == "refresh" {
        return;
    }
    let Ok((wake, tell)) = UnixStream::pair() else { return };
    let _ = wake.set_nonblocking(true);
    let _ = tell.set_nonblocking(true);
    app::run(APP, move |cx: &mut Cx<ScanPrint>| {
        let only_print = msg.starts_with("print ") || msg.starts_with("ask-print ");
        let size = if only_print { (600, 640) } else { (900, 600) };
        let win = cx.open_window(WindowSpec { app_id: APP, title: t("title").to_string(), size, min_size: (340, 420) });
        cx.set_window_controls(win, Some(view::BAR / 2.0));
        let (tx, rx) = channel();
        let mut a = ScanPrint {
            win,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            section: 0,
            book: load_book(),
            devices: None,
            found: None,
            adding: Vec::new(),
            selected: None,
            active: Vec::new(),
            finished: Vec::new(),
            queue_known: false,
            next_poll: None,
            poll_until: Instant::now(),
            scan: ScanView::load(),
            panes: PaneStack::new(&[Pane::List, Pane::Detail]),
            bar: Toolbar::new(Align::End),
            list: Column::default(),
            detail: Column::default(),
            tabs_r: (0.0, 0.0, 0.0, 0.0),
            tabs_labels: false,
            list_r: (0.0, 0.0, 0.0, 0.0),
            detail_r: (0.0, 0.0, 0.0, 0.0),
            hits: Vec::new(),
            print: None,
            only_print,
            confirm: None,
            prompt: None,
            menu: None,
            toast: Toast::default(),
            fx: Fades::default(),
            fx_running: false,
            born: Instant::now(),
            tx,
            rx,
            wake,
            tell: Arc::new(tell),
        };
        a.read_printers();
        // Printing a file needs no search of the network.
        if only_print {
            a.found = Some(Vec::new());
        } else {
            a.look_for_printers();
            a.watch_queue();
        }
        a.scan_pictures();
        a.command(cx, &msg);
        a
    });
}
