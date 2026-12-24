//! The window around a document: Lite's top ([`lite_ui::top`]) with two pages, the start
//! page ([`crate::start`]) and the open document, and the commands; a formatting row, the
//! document, a status line, and over them the menus, dialogs, color palettes, the file
//! chooser and the toast. The app's own tint is on the start page and on the top; the
//! document lies on the theme's plain ground.
//!
//! The app describes its commands ([`Action`]) and formatting tools
//! ([`Item`]) from its state, hands pointer and key events to the shell first,
//! and acts on the [`Ev`] that comes back: a command, an answer to something it
//! asked (by the tag it gave), or the event itself when it is for the document.

use std::collections::VecDeque;
use std::hash::Hash;
use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lite_ui::anim::Fades;
use lite_ui::app::{App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::{fill_rect, Canvas};
use lite_ui::clipboard::Clipboard;
use lite_ui::compact::{self, Action};
use lite_ui::dialog::{self, DialogEvent, Form, Prompt};
use lite_ui::feedback::{self, Toast};
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Options};
use lite_ui::formatbar::{self, FormatBar, Item};
use lite_ui::geom::inflate;
use lite_ui::i18n::{t, tf};
use lite_ui::keys::code;
use lite_ui::menu::{Click, ContextMenu, Entry};
use lite_ui::swatches::{Pick, Swatches};
use lite_ui::text::Weight;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::{chrome, inside, theme, Key, Text, R};

use crate::keep::Lost;
use crate::start::{Hit, Start};
use crate::widget::Kind;

pub const HEADER: f32 = top::H;
pub const STATUS: f32 = 26.0;
/// The sizes of the strip's cells ([`lite_ui::tabs`]): one with an icon alone, and from
/// the edge of one with a name to its icon, where all have theirs and where one has.
const CELL: f32 = 38.0;
const CELL_PADS: (f32, f32) = (15.0, 11.0);

/// Something of the shell under the pointer.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Part<A> {
    /// The strip: the start page, the open document.
    Home,
    Title,
    /// Something of the start page.
    Start(Hit),
    Do(A),
    More,
    MoreRow(u8),
    Tool(A),
    ToolMore,
    /// A button of the open question.
    Answer(u8),
    /// A part of the status line, by the app's number.
    Status(u8),
}

/// What an event meant.
pub enum Ev<A> {
    /// For the document (a pointer event outside the shell, a key nobody took).
    Pass,
    /// Dealt with.
    Done,
    Do(A),
    /// The start page is asked for.
    Home,
    /// The document is, from the start page.
    Document,
    /// The open document's own menu: its tab, pressed again.
    Title,
    /// A file of the start page.
    Open(PathBuf),
    Status(u8),
    /// Item `id` of the menu opened with `tag`.
    Menu(u32, u32),
    /// Button `n` of the question asked with `tag`.
    Answer(u32, usize),
    Text(u32, String),
    Form(u32, Box<Form>),
    /// `None`: automatic.
    Color(u32, Option<[u8; 3]>),
    Files(u32, Vec<PathBuf>),
    /// The popup opened with `tag` was left.
    Cancel(u32),
}

/// A question with its own buttons, the first one the main one.
pub struct Question {
    title: String,
    lines: Vec<String>,
    body: String,
    buttons: Vec<(String, ButtonKind)>,
    r: R,
    at: Vec<R>,
}

pub enum Popup {
    Menu(ContextMenu, u32),
    Question(Question, u32),
    Prompt(Prompt, u32),
    Form(Box<Form>, u32),
    Colors(Swatches, u32),
    Files(Box<FileChooser>, u32),
}

/// Where the shell's parts are.
#[derive(Clone, Copy, Default, Debug)]
pub struct Lay {
    pub compact: bool,
    /// The document's tab.
    pub title: R,
    pub format: R,
    /// The document's room.
    pub body: R,
    pub status: R,
}

pub struct Shell<A: Copy + Eq + Hash> {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    pub top: Top<Part<A>>,
    /// What the app is; the start page.
    pub kind: Kind,
    pub start: Start,
    /// The start page shows ([`Shell::go`]).
    pub home: bool,
    /// The commands of the key button, of the search button, and the one that opens a file.
    new: A,
    find: Option<A>,
    open: A,
    /// What the commands were like when the top was painted last.
    shown: Vec<(bool, bool)>,
    /// The title, as long as the strip has room for it.
    name: String,
    pub tools: FormatBar<A>,
    pub fx: Fades<Part<A>>,
    pub lay: Lay,
    pub popup: Option<Popup>,
    pub toast: Toast,
    /// Work on a thread: the spinner by the title.
    pub busy: Option<Instant>,
    pub title: String,
    pub dirty: bool,
    pub clip: Option<Clipboard>,
    pub pointer: (f32, f32),
    /// The status line: left and right texts, and the areas the app made clickable.
    pub status: Vec<(R, u8)>,
    /// Whether the formatting row shows.
    pub format_on: bool,
    last_press: Option<(Instant, f32, f32, u8)>,
    /// Presses on one spot in a row (1, 2, 3).
    pub clicks: u8,
    later: VecDeque<Ev<A>>,
    /// The menu an item was just chosen in and how far it was scrolled: one that opens
    /// again at once (checks set one after the other) stays where it was.
    chosen: Option<(Instant, u32, f32)>,
}

/// How far a menu is scrolled, from where its first row is.
fn scrolled(m: &ContextMenu) -> f32 {
    m.row_rect(0).map_or(0.0, |r| m.rect.1 - r.1)
}

/// The two pages of the window.
fn pages<'a, A>(name: &'a str, icon: &'a str) -> [(Part<A>, &'a str, &'a str); 2] {
    [(Part::Home, t("lite.office.home"), "ui/home"), (Part::Title, name, icon)]
}

/// The app's commands in the window's top.
fn fill<'a, A: Copy + PartialEq>(pages: &'a [(Part<A>, &'a str, &'a str)], home: bool, acts: &[Action<'a, A>], new: A, find: Option<A>) -> Fill<'a, Part<A>> {
    let named = |id: A| acts.iter().find(|a| a.id == id && !a.disabled).map(|a| a.label);
    Fill {
        pages,
        page: usize::from(!home),
        search: find.and_then(|f| Some((Part::Do(f), named(f)?))),
        actions: acts.iter().filter(|a| a.id != new && Some(a.id) != find).map(|a| a.map(Part::Do)).collect(),
        new: named(new).map(|n| (Part::Do(new), "ui/plus", n)),
        ..Fill::default()
    }
}

impl<A: Copy + Eq + Hash> Shell<A> {
    /// `new`, `find` and `open`: the commands of the key button, of the search button, and
    /// of the start page's button.
    pub fn new(id: Id, kind: Kind, new: A, find: Option<A>, open: A) -> Shell<A> {
        Shell {
            id,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            top: Top::default(),
            kind,
            start: Start::default(),
            home: false,
            new,
            find,
            open,
            shown: Vec::new(),
            name: String::new(),
            tools: FormatBar::default(),
            fx: Fades::default(),
            lay: Lay::default(),
            popup: None,
            toast: Toast::default(),
            busy: None,
            title: String::new(),
            dirty: false,
            clip: Clipboard::connect(),
            pointer: (0.0, 0.0),
            status: Vec::new(),
            format_on: true,
            last_press: None,
            clicks: 1,
            later: VecDeque::new(),
            chosen: None,
        }
    }

    // ---------- Layout ----------

    /// Shows the start page, or the document. The app lays its window out again.
    pub fn go<T: App>(&mut self, cx: &mut Cx<T>, home: bool) {
        if home {
            self.start.load(&self.kind);
            self.start.scroll.reset();
        } else if self.home {
            self.start.leave();
        }
        if self.home != home {
            self.tools.close_panel();
            self.close_menu();
            self.fx.reset();
        }
        self.home = home;
        cx.set_tint(self.id, home.then_some(self.kind.tint));
        cx.mark(self.id);
    }

    /// The recent documents changed.
    pub fn refresh<T: App>(&mut self, cx: &mut Cx<T>) {
        if self.home {
            self.start.load(&self.kind);
            self.start.layout(&self.text, &self.kind, self.w, self.h);
            cx.mark(self.id);
        }
    }

    pub fn menu_open(&self) -> bool {
        self.top.bar.menu_open()
    }

    pub fn close_menu(&mut self) {
        self.top.bar.close_menu();
    }

    /// The title in the strip, with the mark of unsaved work.
    fn fit_name(&mut self) {
        let narrow = self.w <= chrome::NARROW;
        // Beside it: the window's buttons, the other tab, More, the key button, and in a
        // narrow window one command.
        let room = if narrow { self.w - chrome::inset(self.w) - 2.0 * CELL - 5.0 * 38.0 } else { self.w * 0.2 };
        let max = room.clamp(44.0, 230.0);
        let mark = if self.dirty { " \u{2022}" } else { "" };
        let room = max - if self.dirty { self.text.width(mark, 14.0, Weight::Medium) } else { 0.0 };
        self.name = self.text.fit(&self.title, 14.0, Weight::Medium, room);
        self.name.push_str(mark);
    }

    /// Places the shell for the window's size; [`Lay::body`] is the app's.
    pub fn layout(&mut self, acts: &[Action<A>], tools: &[Item<A>]) {
        let (w, h) = (self.w, self.h);
        self.fit_name();
        let pages = pages(&self.name, self.kind.glyph);
        self.top.layout(&self.text, w, &fill(&pages, self.home, acts, self.new, self.find));
        let l = &mut self.lay;
        l.compact = compact::is_compact(w);
        l.title = self.top.rect_of(Part::Title).unwrap_or_default();
        let fh = if self.format_on && !tools.is_empty() { formatbar::HEIGHT } else { 0.0 };
        l.format = (0.0, HEADER, w, fh);
        self.tools.layout(if fh > 0.0 { tools } else { &[] }, l.format);
        l.status = (0.0, h - STATUS, w, STATUS);
        l.body = (0.0, HEADER + fh, w, (h - HEADER - fh - STATUS).max(0.0));
        if self.home {
            self.start.layout(&self.text, &self.kind, w, h);
        }
        if self.toast.rect.is_some() {
            self.toast.place(&self.text, w, h);
        }
        match &mut self.popup {
            Some(Popup::Prompt(p, _)) => p.layout(&self.text, w, h),
            Some(Popup::Form(f, _)) => f.layout(&self.text, w, h),
            Some(Popup::Files(f, _)) => f.layout(&self.text, w, h),
            Some(Popup::Question(q, _)) => q.layout(&self.text, w, h),
            _ => {}
        }
    }

    /// Marks the top to be painted again when a command came on or off, or the title or its
    /// mark changed (then the app lays the shell out before).
    pub fn sync<T: App>(&mut self, cx: &mut Cx<T>, acts: &[Action<A>], named: bool) {
        let same = self.shown.iter().copied().eq(acts.iter().map(|a| (a.active, a.disabled)));
        if !same {
            self.shown.clear();
            self.shown.extend(acts.iter().map(|a| (a.active, a.disabled)));
        }
        if !same || named {
            cx.mark_area(self.id, self.top.area());
        }
    }

    /// The window has a new size: popups tied to a place close.
    pub fn resized(&mut self, w: u32, h: u32) {
        (self.w, self.h) = (w as f32, h as f32);
        if matches!(self.popup, Some(Popup::Menu(..) | Popup::Colors(..))) {
            self.popup = None;
        }
        self.close_menu();
    }

    pub fn rect_of(&self, p: Part<A>) -> Option<R> {
        match p {
            Part::Home | Part::Title | Part::Do(_) => self.top.rect_of(p),
            Part::Start(h) => self.start.rect_of(h),
            Part::More => self.top.bar.more,
            Part::MoreRow(i) => self.top.bar.menu_rows().nth(i as usize).map(|r| r.0),
            Part::Tool(a) => self.tools.rect_of(a),
            Part::ToolMore => self.tools.more,
            Part::Answer(i) => match &self.popup {
                Some(Popup::Question(q, _)) => q.at.get(i as usize).copied(),
                _ => None,
            },
            Part::Status(i) => self.status.iter().find(|s| s.1 == i).map(|s| s.0),
        }
    }

    // ---------- Opening things ----------

    /// Where the popup of command `a` hangs from.
    pub fn anchor(&self, a: A) -> R {
        self.tools.rect_of(a).filter(|_| !self.home).or_else(|| self.top.rect_of(Part::Do(a))).or(self.top.bar.more).unwrap_or((self.w / 2.0, HEADER, 1.0, 1.0))
    }

    fn open<T: App>(&mut self, cx: &mut Cx<T>, p: Popup) {
        self.close_menu();
        self.tools.close_panel();
        self.fx.reset();
        self.popup = Some(p);
        cx.mark(self.id);
    }

    pub fn menu<T: App>(&mut self, cx: &mut Cx<T>, entries: Vec<Entry>, anchor: R, tag: u32) {
        let mut m = ContextMenu::open(&self.text, entries, anchor, (self.w, self.h));
        if let Some((_, _, by)) = self.chosen.take().filter(|c| c.1 == tag && c.0.elapsed() < Duration::from_millis(500)) {
            let by = by - scrolled(&m);
            m.scroll(m.rect.0 + 1.0, m.rect.1 + 1.0, by);
        }
        self.open(cx, Popup::Menu(m, tag));
    }

    pub fn menu_at<T: App>(&mut self, cx: &mut Cx<T>, entries: Vec<Entry>, at: (f32, f32), tag: u32) {
        let m = ContextMenu::at(&self.text, entries, at.0, at.1, (self.w, self.h));
        self.open(cx, Popup::Menu(m, tag));
    }

    pub fn ask<T: App>(&mut self, cx: &mut Cx<T>, title: &str, body: &str, buttons: &[(&str, ButtonKind)], tag: u32) {
        let mut q = Question { title: title.into(), lines: Vec::new(), body: body.into(), buttons: buttons.iter().map(|(l, k)| (l.to_string(), *k)).collect(), r: (0.0, 0.0, 0.0, 0.0), at: Vec::new() };
        q.layout(&self.text, self.w, self.h);
        self.open(cx, Popup::Question(q, tag));
    }

    /// The questions every document app asks; the answers are 0 the safe way, 1 the
    /// other one, 2 leave it.
    pub fn ask_changed<T: App>(&mut self, cx: &mut Cx<T>, name: &str, tag: u32) {
        let body = tf("lite.office.changed.body", &[("name", name)]);
        self.ask(cx, t("lite.office.changed.title"), &body, &[(t("lite.office.save"), ButtonKind::Primary), (t("lite.office.dontSave"), ButtonKind::Danger), (t("lite.office.cancel"), ButtonKind::Ghost)], tag);
    }

    /// Saving would drop `lost`: a copy (0), or anyway (1)?
    pub fn ask_lost<T: App>(&mut self, cx: &mut Cx<T>, name: &str, lost: &[Lost], tag: u32) {
        let body = tf("lite.office.lost.body", &[("name", name), ("list", &crate::lost_list(lost))]);
        self.ask(cx, t("lite.office.lost.title"), &body, &[(t("lite.office.saveCopy"), ButtonKind::Primary), (t("lite.office.saveAnyway"), ButtonKind::Danger), (t("lite.office.cancel"), ButtonKind::Ghost)], tag);
    }

    /// Another program wrote the file: a copy (0), or replace it (1)?
    pub fn ask_disk<T: App>(&mut self, cx: &mut Cx<T>, name: &str, tag: u32) {
        let body = tf("lite.office.disk.body", &[("name", name)]);
        self.ask(cx, t("lite.office.disk.title"), &body, &[(t("lite.office.saveCopy"), ButtonKind::Primary), (t("lite.office.disk.replace"), ButtonKind::Danger), (t("lite.office.cancel"), ButtonKind::Ghost)], tag);
    }

    /// Unsaved work was found: restore it (0), or discard it (1)?
    pub fn ask_recover<T: App>(&mut self, cx: &mut Cx<T>, name: &str, tag: u32) {
        let body = tf("lite.office.recover.body", &[("name", name)]);
        self.ask(cx, t("lite.office.recover.title"), &body, &[(t("lite.office.recover.restore"), ButtonKind::Primary), (t("lite.office.recover.discard"), ButtonKind::Danger)], tag);
    }

    /// The password of a document that is closed with one; `wrong`: the last one was not it.
    pub fn ask_password<T: App>(&mut self, cx: &mut Cx<T>, name: &str, wrong: bool, tag: u32) {
        let mut f = Form::new(name, t("lite.office.unlock"), t("lite.office.cancel")).password(t("lite.office.password"), "");
        f.note = t("lite.office.protected").to_string();
        if wrong {
            f.error = t("lite.office.wrongPassword").to_string();
        }
        self.form(cx, f, tag);
    }

    pub fn prompt<T: App>(&mut self, cx: &mut Cx<T>, message: &str, value: &str, ok: &str, cancel: &str, tag: u32) {
        let mut p = Prompt::new(message.to_string(), value, ok, cancel);
        p.layout(&self.text, self.w, self.h);
        self.open(cx, Popup::Prompt(p, tag));
    }

    pub fn form<T: App>(&mut self, cx: &mut Cx<T>, mut f: Form, tag: u32) {
        f.layout(&self.text, self.w, self.h);
        self.open(cx, Popup::Form(Box::new(f), tag));
    }

    pub fn colors<T: App>(&mut self, cx: &mut Cx<T>, anchor: R, auto: &str, custom: &str, chosen: Option<[u8; 3]>, tag: u32) {
        let s = Swatches::open(anchor, (self.w, self.h), auto, custom, chosen);
        self.open(cx, Popup::Colors(s, tag));
    }

    pub fn files<T: App>(&mut self, cx: &mut Cx<T>, opts: Options, tag: u32) {
        let mut f = FileChooser::open(opts.dates(|s| crate::files::local_time(s, "%x")));
        f.layout(&self.text, self.w, self.h);
        self.open(cx, Popup::Files(Box::new(f), tag));
    }

    pub fn say<T: App>(&mut self, cx: &mut Cx<T>, msg: impl Into<String>, error: bool) {
        if let Some(r) = self.toast.rect {
            cx.mark_area(self.id, inflate(r, 16.0));
        }
        if error {
            self.toast.show_for(msg.into(), true, Duration::from_secs(6));
        } else {
            self.toast.show(msg.into(), false);
        }
        let r = self.toast.place(&self.text, self.w, self.h);
        cx.mark_area(self.id, inflate(r, 16.0));
    }

    // ---------- Events ----------

    /// Whether (x, y) is away from the last press: a drag, not a click.
    pub fn moved(&self, x: f32, y: f32) -> bool {
        self.last_press.is_some_and(|(_, px, py, _)| (px - x).abs() + (py - y).abs() > 3.0)
    }

    fn hover<T: App>(&mut self, cx: &mut Cx<T>, p: Option<Part<A>>) {
        for k in self.fx.hover(p) {
            if let Some(r) = self.rect_of(k) {
                cx.mark_area(self.id, inflate(r, 2.0));
            }
        }
    }

    fn part_at(&self, x: f32, y: f32) -> Option<Part<A>> {
        if let Some((_, k)) = self.top.hits().find(|(r, _)| inside(*r, x, y)) {
            return Some(k.unwrap_or(Part::More));
        }
        if self.home {
            return self.start.hit(x, y).filter(|_| y >= HEADER).map(Part::Start);
        }
        if let Some(a) = self.tools.at(x, y) {
            return Some(Part::Tool(a));
        }
        if self.tools.on_more(x, y) {
            return Some(Part::ToolMore);
        }
        self.status.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| Part::Status(*i))
    }

    /// Whether (x, y) is on the shell rather than the document.
    fn on_shell(&self, x: f32, y: f32) -> bool {
        self.home || !inside(self.lay.body, x, y) || self.tools.panel().is_some_and(|r| inside(r, x, y))
    }

    pub fn pointer<T: App>(&mut self, cx: &mut Cx<T>, ev: Pointer, acts: &[Action<A>], tools: &[Item<A>]) -> Ev<A> {
        if let Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } | Pointer::Release { x, y, .. } = ev {
            self.pointer = (x, y);
        }
        if let Pointer::Press { x, y, .. } = ev {
            let now = Instant::now();
            self.clicks = match self.last_press {
                Some((t, lx, ly, n)) if now - t < Duration::from_millis(400) && (lx - x).abs() < 5.0 && (ly - y).abs() < 5.0 => n % 3 + 1,
                _ => 1,
            };
            self.last_press = Some((now, x, y, self.clicks));
        }
        if self.popup.is_some() {
            return self.popup_pointer(cx, ev);
        }
        if self.menu_open() {
            match ev {
                Pointer::Motion { x, y } => {
                    let row = self.top.bar.menu_rows().position(|(r, _)| inside(r, x, y));
                    self.hover(cx, row.map(|i| Part::MoreRow(i as u8)));
                    return Ev::Done;
                }
                Pointer::Scroll { dy } => {
                    if self.top.bar.scroll_menu(dy) {
                        cx.mark(self.id);
                    }
                    return Ev::Done;
                }
                Pointer::Press { x, y, .. } => {
                    let row = self.top.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| i);
                    let pages = pages(&self.name, self.kind.glyph);
                    let a = row.and_then(|i| self.top.menu_action(&fill(&pages, self.home, acts, self.new, self.find), i));
                    self.close_menu();
                    self.fx.reset();
                    cx.mark(self.id);
                    return if let Some(Part::Do(a)) = a { Ev::Do(a) } else { Ev::Done };
                }
                _ => return Ev::Done,
            }
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let p = self.part_at(x, y);
                self.hover(cx, p);
                // A drag that began on the document goes on over the shell.
                if self.home { Ev::Done } else { Ev::Pass }
            }
            Pointer::Leave => {
                self.hover(cx, None);
                if self.home { Ev::Done } else { Ev::Pass }
            }
            Pointer::Release { .. } => if self.home { Ev::Done } else { Ev::Pass },
            Pointer::Scroll { dy } => {
                if self.home && self.start.scroll.by(dy) {
                    cx.mark(self.id);
                }
                if self.on_shell(self.pointer.0, self.pointer.1) {
                    Ev::Done
                } else {
                    Ev::Pass
                }
            }
            Pointer::Press { button, x, y } => {
                let p = self.part_at(x, y);
                let had_panel = self.tools.panel().is_some();
                if had_panel && !self.on_shell(x, y) {
                    self.tools.close_panel();
                    cx.mark(self.id);
                    return Ev::Done;
                }
                let Some(p) = p else {
                    if !self.on_shell(x, y) {
                        return Ev::Pass;
                    }
                    if y < HEADER && button == BTN_LEFT {
                        cx.begin_move(self.id);
                    }
                    return Ev::Done;
                };
                if button != BTN_LEFT {
                    return Ev::Done;
                }
                match p {
                    Part::Home if self.home => Ev::Done,
                    Part::Home => Ev::Home,
                    Part::Title if self.home => Ev::Document,
                    Part::Title => Ev::Title,
                    Part::Start(Hit::Open) => Ev::Do(self.open),
                    Part::Start(Hit::File(i)) => self.start.docs.get(i as usize).map_or(Ev::Done, |d| Ev::Open(d.path.clone())),
                    Part::Status(i) => Ev::Status(i),
                    Part::Do(a) => {
                        if acts.iter().any(|t| t.id == a && !t.disabled) {
                            Ev::Do(a)
                        } else {
                            Ev::Done
                        }
                    }
                    Part::More => {
                        let pages = pages(&self.name, self.kind.glyph);
                        self.top.toggle_menu(&self.text, &fill(&pages, self.home, acts, self.new, self.find), (self.w, self.h));
                        self.fx.reset();
                        cx.mark(self.id);
                        Ev::Done
                    }
                    Part::Tool(a) => {
                        if tools.iter().any(|t| t.id == a && !t.disabled) {
                            Ev::Do(a)
                        } else {
                            Ev::Done
                        }
                    }
                    Part::ToolMore => {
                        if had_panel {
                            self.tools.close_panel();
                        } else {
                            self.tools.open_panel(tools, (self.w, self.h));
                        }
                        cx.mark(self.id);
                        Ev::Done
                    }
                    Part::MoreRow(_) | Part::Answer(_) => Ev::Done,
                }
            }
        }
    }

    fn close_popup<T: App>(&mut self, cx: &mut Cx<T>) -> Option<Popup> {
        self.fx.reset();
        cx.mark(self.id);
        self.popup.take()
    }

    fn popup_pointer<T: App>(&mut self, cx: &mut Cx<T>, ev: Pointer) -> Ev<A> {
        let mods = cx.modifiers();
        let id = self.id;
        match self.popup.as_mut().expect("a popup") {
            Popup::Files(f, tag) => {
                let (e, tag) = (f.pointer(&self.text, ev, mods), *tag);
                self.chooser(cx, e, tag)
            }
            Popup::Menu(m, tag) => {
                let tag = *tag;
                match ev {
                    Pointer::Motion { x, y } => {
                        if m.pointer(&self.text, x, y) {
                            cx.mark(id);
                        }
                        Ev::Done
                    }
                    Pointer::Scroll { dy } => {
                        if m.scroll(self.pointer.0, self.pointer.1, dy) {
                            m.pointer(&self.text, self.pointer.0, self.pointer.1);
                            cx.mark(id);
                        }
                        Ev::Done
                    }
                    Pointer::Press { x, y, .. } => match m.click(&self.text, x, y) {
                        Click::Item(i) => {
                            self.chosen = Some((Instant::now(), tag, scrolled(m)));
                            self.close_popup(cx);
                            Ev::Menu(tag, i)
                        }
                        Click::Inside => {
                            cx.mark(id);
                            Ev::Done
                        }
                        Click::Outside => {
                            self.close_popup(cx);
                            Ev::Cancel(tag)
                        }
                    },
                    _ => Ev::Done,
                }
            }
            Popup::Colors(s, tag) => {
                let tag = *tag;
                match ev {
                    Pointer::Motion { x, y } => {
                        if s.pointer(x, y) {
                            cx.mark_area(id, inflate(s.r, 2.0));
                        }
                        Ev::Done
                    }
                    Pointer::Press { x, y, .. } => match s.at(x, y) {
                        Some(p) => {
                            self.close_popup(cx);
                            match p {
                                Pick::Auto => Ev::Color(tag, None),
                                Pick::Color(c) => Ev::Color(tag, Some(c)),
                                Pick::Custom => Ev::Menu(tag, 0),
                            }
                        }
                        None if inside(s.r, x, y) => Ev::Done,
                        None => {
                            self.close_popup(cx);
                            Ev::Cancel(tag)
                        }
                    },
                    _ => Ev::Done,
                }
            }
            Popup::Question(q, tag) => {
                let tag = *tag;
                match ev {
                    Pointer::Motion { x, y } => {
                        let over = q.at.iter().position(|r| inside(*r, x, y));
                        self.hover(cx, over.map(|i| Part::Answer(i as u8)));
                        Ev::Done
                    }
                    Pointer::Press { x, y, .. } => match q.at.iter().position(|r| inside(*r, x, y)) {
                        Some(i) => {
                            self.close_popup(cx);
                            Ev::Answer(tag, i)
                        }
                        None => Ev::Done,
                    },
                    _ => Ev::Done,
                }
            }
            Popup::Prompt(p, _) => {
                let Pointer::Press { x, y, .. } = ev else { return Ev::Done };
                let e = if inside(p.card, x, y) { p.press(&self.text, x, y) } else { DialogEvent::Cancel };
                self.dialog(cx, e)
            }
            Popup::Form(f, _) => {
                let Pointer::Press { x, y, .. } = ev else { return Ev::Done };
                let e = f.press(&self.text, x, y);
                self.dialog(cx, e)
            }
        }
    }

    fn dialog<T: App>(&mut self, cx: &mut Cx<T>, e: DialogEvent) -> Ev<A> {
        match e {
            DialogEvent::None | DialogEvent::Changed => {
                cx.mark(self.id);
                Ev::Done
            }
            DialogEvent::Cancel => match self.close_popup(cx) {
                Some(Popup::Prompt(_, t) | Popup::Form(_, t)) => Ev::Cancel(t),
                _ => Ev::Done,
            },
            DialogEvent::Submit => match self.close_popup(cx) {
                Some(Popup::Prompt(p, t)) => Ev::Text(t, p.value().to_string()),
                Some(Popup::Form(f, t)) => Ev::Form(t, f),
                _ => Ev::Done,
            },
        }
    }

    fn chooser<T: App>(&mut self, cx: &mut Cx<T>, e: ChooserEvent, tag: u32) -> Ev<A> {
        match e {
            ChooserEvent::None => Ev::Done,
            ChooserEvent::Repaint(Some(r)) => {
                cx.mark_area(self.id, r);
                Ev::Done
            }
            ChooserEvent::Repaint(None) => {
                cx.mark(self.id);
                Ev::Done
            }
            ChooserEvent::Cancel => {
                self.close_popup(cx);
                Ev::Cancel(tag)
            }
            ChooserEvent::Chosen(p) => {
                self.close_popup(cx);
                Ev::Files(tag, p)
            }
        }
    }

    /// A key: the open popup takes it, else it is the document's ([`Ev::Pass`]).
    pub fn key<T: App>(&mut self, cx: &mut Cx<T>, k: Key) -> Ev<A> {
        let id = self.id;
        let open = self.menu_open() || self.tools.panel().is_some();
        match &mut self.popup {
            Some(Popup::Files(f, tag)) => {
                if k.ctrl && k.letter == Some('v') {
                    if let Some(s) = self.clip.as_mut().and_then(Clipboard::request) {
                        let (e, tag) = (f.paste(&s), *tag);
                        return self.chooser(cx, e, tag);
                    }
                    return Ev::Done;
                }
                let (e, tag) = (f.key(k), *tag);
                self.chooser(cx, e, tag)
            }
            Some(Popup::Prompt(p, _)) => {
                let e = p.key(k);
                self.dialog(cx, e)
            }
            Some(Popup::Form(f, _)) => {
                let e = f.key(k);
                self.dialog(cx, e)
            }
            Some(Popup::Question(q, tag)) => {
                let (tag, last) = (*tag, q.buttons.len() - 1);
                let n = match k.code {
                    code::ENTER => 0,
                    code::ESC => last,
                    _ => return Ev::Done,
                };
                self.close_popup(cx);
                Ev::Answer(tag, n)
            }
            Some(Popup::Menu(_, tag) | Popup::Colors(_, tag)) => {
                let tag = *tag;
                if k.code == code::ESC {
                    self.close_popup(cx);
                    return Ev::Cancel(tag);
                }
                Ev::Done
            }
            None if k.code == code::ESC && open => {
                self.close_menu();
                self.tools.close_panel();
                cx.mark(id);
                Ev::Done
            }
            None if self.home => match k.code {
                code::ESC => Ev::Document,
                // The commands that need no document.
                _ if k.ctrl && matches!(k.letter, Some('n' | 'o' | 'w' | 'q')) => Ev::Pass,
                _ => Ev::Done,
            },
            None => Ev::Pass,
        }
    }

    /// The descriptors the shell waits on, after the app's own.
    pub fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let clip = self.clip.iter().flat_map(|c| std::iter::once(c.fd()).chain(c.paste_fd()));
        // The start page's last: it comes and goes.
        clip.chain(self.start.fd()).collect()
    }

    /// Descriptor `index` of [`Shell::fds`] is ready: the text that was pasted, if it is.
    pub fn fd_ready<T: App>(&mut self, cx: &mut Cx<T>, index: usize) -> Option<String> {
        let n = self.clip.as_ref().map_or(0, |c| 1 + usize::from(c.paste_fd().is_some()));
        if index >= n {
            if self.start.take() {
                cx.mark(self.id);
            }
            return None;
        }
        let c = self.clip.as_mut()?;
        if index == 0 {
            c.dispatch();
            return None;
        }
        c.paste_ready()
    }

    /// Advances the shell's motions; an event the file chooser had waiting.
    pub fn tick<T: App>(&mut self, cx: &mut Cx<T>) -> Option<Ev<A>> {
        for k in self.fx.running() {
            if let Some(r) = self.rect_of(k) {
                cx.mark_area(self.id, inflate(r, 2.0));
            }
        }
        if let Some(Popup::Files(f, tag)) = &mut self.popup {
            let (e, tag) = (f.tick(), *tag);
            let e = self.chooser(cx, e, tag);
            if !matches!(e, Ev::Done) {
                self.later.push_back(e);
            }
        }
        if self.toast.expire(Instant::now()) {
            if let Some(r) = self.toast.rect {
                cx.mark_area(self.id, inflate(r, 16.0));
            }
        }
        if self.busy.is_some() {
            cx.mark_area(self.id, self.lay.title);
        }
        if self.home && self.start.scroll.running() {
            cx.mark(self.id);
        }
        self.later.pop_front()
    }

    pub fn animating(&self) -> bool {
        self.fx.current().is_some() && self.fx_moving() || self.busy.is_some() || (self.home && self.start.scroll.running()) || matches!(&self.popup, Some(Popup::Files(f, _)) if f.animating())
    }

    fn fx_moving(&self) -> bool {
        // The fades answer 1 once a hover has settled.
        self.fx.current().is_some_and(|k| self.fx.get(k) < 1.0)
    }

    pub fn wake_in(&self) -> Option<Duration> {
        self.toast.deadline().map(|t| t.saturating_duration_since(Instant::now()))
    }

    // ---------- Painting ----------

    /// The top and the formatting row (over the document), or the start page.
    pub fn paint(&mut self, cv: &mut Canvas, acts: &[Action<A>], tools: &[Item<A>], status: (&str, &str)) {
        if self.home {
            let fx = &self.fx;
            self.start.paint(cv, &mut self.text, &self.kind, |h| fx.get(Part::Start(h)));
            return self.paint_top(cv, acts);
        }
        let l = self.lay;
        {
            let _tint = theme::wear(Some(self.kind.tint));
            self.paint_top(cv, acts);
            if l.format.3 > 0.0 && cv.visible(l.format.0, l.format.1, l.format.2, l.format.3) {
                fill_rect(cv, l.format.0, l.format.1, l.format.2, l.format.3, theme::current().color("palette.tone"));
                let fx = &self.fx;
                self.tools.paint(cv, &mut self.text, tools, |a| fx.get(Part::Tool(a)), fx.get(Part::ToolMore));
            }
        }
        let th = theme::current();
        let muted = th.color("palette.muted");
        let s = l.status;
        if cv.visible(s.0, s.1, s.2, s.3) {
            fill_rect(cv, s.0, s.1, s.2, s.3, opaque(th.color("palette.panel")));
            let base = (s.1 + s.3 / 2.0 + 4.0).round();
            let rw = self.text.width(status.1, 11.5, Weight::Regular);
            self.text.draw_fit(cv, status.0, 12.0, base, 11.5, Weight::Regular, muted, (s.2 - rw - 40.0).max(0.0));
            self.text.draw_right(cv, status.1, s.2 - 12.0, base, 11.5, Weight::Regular, muted);
        }
    }

    fn paint_top(&mut self, cv: &mut Canvas, acts: &[Action<A>]) {
        // The spinner stands for the document's icon.
        let pages = pages(&self.name, if self.busy.is_some() { "" } else { self.kind.glyph });
        let fill = fill(&pages, self.home, acts, self.new, self.find);
        let bar = !self.home || self.start.scrolled();
        let mini = Mini { picture: None, title: t(self.kind.title) };
        let fx = &self.fx;
        self.top.paint(cv, &mut self.text, &fill, Some(mini).filter(|_| self.home), bar, |k| fx.get(k), fx.get(Part::More));
        if let Some(since) = self.busy {
            let (c, home) = (self.lay.title, self.top.rect_of(Part::Home).unwrap_or_default());
            let pad = if home.2 > CELL + 1.0 { CELL_PADS.0 } else { CELL_PADS.1 };
            let x = if c.2 > CELL + 1.0 { c.0 + pad + 8.0 } else { c.0 + c.2 / 2.0 };
            let ink = theme::current().color(if self.home { "palette.text" } else { "palette.on_accent" });
            feedback::spinner(cv, x, c.1 + c.3 / 2.0, 14.0, feedback::spinner_angle(since.elapsed()), ink);
        }
    }

    /// What lies over everything: the popups and the toast.
    pub fn paint_over(&mut self, cv: &mut Canvas, acts: &[Action<A>], tools: &[Item<A>]) {
        let win = (0.0, 0.0, self.w, self.h);
        let fx = &self.fx;
        self.tools.paint_panel(cv, &mut self.text, tools, |a| fx.get(Part::Tool(a)));
        if self.menu_open() {
            // Rows by their place among those shown.
            let rows: Vec<usize> = self.top.bar.menu_rows().map(|(_, i)| i).collect();
            let pages = pages(&self.name, self.kind.glyph);
            self.top.paint_menu(cv, &mut self.text, &fill(&pages, self.home, acts, self.new, self.find), |i| rows.iter().position(|r| *r == i).map_or(0.0, |n| fx.get(Part::MoreRow(n as u8))));
        }
        match &mut self.popup {
            Some(Popup::Menu(m, _)) => m.paint(cv, &mut self.text),
            Some(Popup::Colors(s, _)) => s.paint(cv, &mut self.text),
            Some(Popup::Prompt(p, _)) => p.paint(cv, &mut self.text, win, [0.0, 0.0]),
            Some(Popup::Form(f, _)) => f.paint(cv, &mut self.text, win, |_| 0.0),
            Some(Popup::Files(f, _)) => f.paint(cv, &mut self.text),
            Some(Popup::Question(q, _)) => q.paint(cv, &mut self.text, (self.w, self.h), |i| fx.get(Part::Answer(i))),
            None => {}
        }
        self.toast.paint(cv, &mut self.text);
    }
}

/// The bars cover what scrolls under them.
fn opaque(c: lite_ui::tiny_skia::Color) -> lite_ui::tiny_skia::Color {
    lite_ui::tiny_skia::Color::from_rgba(c.red(), c.green(), c.blue(), 1.0).unwrap_or(c)
}

impl Question {
    fn layout(&mut self, text: &Text, w: f32, h: f32) {
        let cw = 440.0f32.min(w - 24.0);
        let mut lines = Vec::new();
        text.wrap(&self.body, 13.5, Weight::Regular, cw - 40.0, &mut lines);
        self.lines = lines.iter().map(|&(a, b)| self.body[a..b].trim_end().to_string()).collect();
        // Buttons in a row, or one under the other when they do not fit.
        let widths: Vec<f32> = self.buttons.iter().map(|(l, k)| Button::new(l, *k).size(13.5).width(text)).collect();
        let row: f32 = widths.iter().sum::<f32>() + 8.0 * (widths.len() as f32 - 1.0);
        let stacked = row > cw - 40.0;
        let bh = if stacked { widths.len() as f32 * 42.0 - 8.0 } else { 34.0 };
        let ch = 62.0 + self.lines.len() as f32 * theme::line(20.0) + 18.0 + bh + 18.0;
        self.r = dialog::place((w, h), cw, ch);
        self.at.clear();
        let (x1, y1) = (self.r.0 + self.r.2 - 20.0, self.r.1 + self.r.3 - 18.0);
        let mut x = x1;
        for (i, bw) in widths.iter().enumerate() {
            if stacked {
                self.at.push((self.r.0 + 20.0, y1 - bh + i as f32 * 42.0, self.r.2 - 40.0, 34.0));
            } else {
                x -= bw;
                self.at.push((x, y1 - 34.0, *bw, 34.0));
                x -= 8.0;
            }
        }
    }

    fn paint(&self, cv: &mut Canvas, text: &mut Text, win: (f32, f32), hover: impl Fn(u8) -> f32) {
        dialog::frame(cv, text, win, self.r, &self.title);
        let fg = theme::current().color("palette.muted");
        let mut y = self.r.1 + 66.0;
        for l in &self.lines {
            text.draw(cv, l, self.r.0 + 20.0, y, 13.5, Weight::Regular, fg);
            y += theme::line(20.0);
        }
        for (i, (r, (l, k))) in self.at.iter().zip(&self.buttons).enumerate() {
            Button::new(l, *k).size(13.5).paint(cv, text, *r, hover(i as u8));
        }
    }
}

/// Hands a document to Scan & Print, which asks before printing (`lite_core::print`).
/// For a thread: the error is text to show.
pub fn print(title: &str, pdf: Result<Vec<u8>, String>) -> Result<(), String> {
    pdf.and_then(|b| lite_core::print::bytes(&crate::files::file_name(title, "pdf"), &b).map_err(|e| e.to_string()))
}
