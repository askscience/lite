//! lite-monitor: Monitor, CPU, memory, GPU and processes (LiteAura's `monitor`
//! plugin).
//!
//! Two pages: Overview (the processor's live graph, tiles for the rest of the machine, the
//! busiest processes) and Processes (a sortable, searchable list or tree, and beside it
//! the chosen process, which can be ended after a confirmation). The core reads `/proc` and `/sys`
//! on request: the window reads about once a second for the overview and every
//! two seconds for the list, only while it is on screen and not paused. "On
//! screen" is the compositor's word: a reading waits until the frame that showed
//! the previous one was presented (sway sends no frame callbacks to a window on
//! a hidden workspace), so a window out of sight reads nothing.
//!
//! `lite-monitor --widgets` runs the desktop widget (`widget.rs`).

mod icons;
mod list;
mod mcp;
mod model;
mod overview;
mod widget;

use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_monitor_core::kill::{self, Sig};
use lite_monitor_core::sampler::{Sampler, Scope, Snapshot, BASELINE};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT, BTN_RIGHT};
use lite_ui::back::BackStack;
use lite_ui::canvas::fill_rect;
use lite_ui::chart::Series;
use lite_ui::compact::Action;
use lite_ui::dialog::Confirm;
use lite_ui::feedback::{self, Empty, Toast};
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::geom::inflate;
use lite_ui::keys::{self, Key};
use lite_ui::menu::{Click, ContextMenu, Entry as MenuRow, Item as MenuItem, Nav};
use lite_ui::panes::{self, Frame, PaneStack};
use lite_ui::scroll::Scroll;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::{chart, chrome, i18n, inside, theme, Canvas, Text, R};

use crate::model::{Col, Locale, Sort};
use crate::overview::{Hover, Kind, Page, Spot};

pub const APP: &str = "lite-monitor";

/// The app's own tint: nothing here has a picture.
const OWN: Tint = Tint::new(195.0, 0.06);
const OVERVIEW_EVERY: Duration = Duration::from_millis(1000);
const PROCESSES_EVERY: Duration = Duration::from_millis(2000);
/// After ending a process, the list is read again this soon.
const AFTER_KILL: Duration = Duration::from_millis(400);
const KEY_F5: u32 = 63;

/// The histories the overview draws, one [`Series`] each.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sid {
    Cpu,
    Mem,
    Gpu,
    CpuTemp,
    DiskRead,
    DiskWrite,
    NetRx,
    NetTx,
}

const SERIES: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Overview,
    Processes,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    List,
    Detail,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Tab(u8),
    Search,
    SearchClear,
    Tree,
    Refresh,
    Pause,
    More,
    MoreRow(u8),
    Col(u8),
    Row(u32),
    Back,
    End,
    /// What else can be done with the chosen process.
    ProcMore,
    /// Tile n, and the arrow or button that opens its details.
    Tile(u8),
    Open(u8),
    /// Process k of section n of the overview.
    Line(u8, u8),
    /// A graph: item k of tile n, or the head's (hover readout only).
    Graph(u8, u8),
    HeadGraph,
    DlgCancel,
    DlgOk,
    /// Anything under a dialog.
    Modal,
}

impl Hit {
    /// Parts of the window's top and what is over everything (never scrolled).
    fn on_top(self) -> bool {
        matches!(self, Hit::Tab(_) | Hit::Search | Hit::SearchClear | Hit::Tree | Hit::Refresh | Hit::Pause | Hit::More | Hit::MoreRow(_) | Hit::Back | Hit::DlgOk | Hit::DlgCancel)
    }

    /// Shows a readout, not a hover.
    fn graph(self) -> bool {
        matches!(self, Hit::Graph(..) | Hit::HeadGraph)
    }
}

/// What the open menu is about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuFor {
    /// The chosen process.
    Process,
    /// The order of the list (a right click on its column heads).
    Sort,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layer {
    Menu,
    Search,
    Detail,
}

/// A process the user asked to end, waiting for the answer.
pub struct Ask {
    pub dialog: Confirm,
    pub pid: i32,
    pub start: u64,
    pub name: String,
    pub sig: Sig,
}

pub struct Monitor {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    pub loc: Locale,
    sampler: Sampler,
    pub snap: Option<Arc<Snapshot>>,
    pub view: View,
    paused: bool,
    pub tree: bool,
    pub sort: Sort,
    pub search: TextField,
    /// When the next reading is due.
    due: Instant,
    /// A reading was drawn: its frame asks the compositor to say when it shows
    /// (see the module docs).
    want_frame: Cell<bool>,
    /// The frame of the last reading has not been shown yet (a hidden window).
    waiting: bool,
    started: Instant,
    // Overview
    pub page: Page,
    pub ov_scroll: Scroll,
    pub series: [Series; SERIES],
    /// The tiles whose details show.
    pub open: Vec<Kind>,
    /// The readout of the sample under the pointer.
    pub spot: Option<Spot>,
    /// Whether the top was a bar at the last repaint of a scroll.
    barred: bool,
    // Processes
    pub rows: Vec<model::Row>,
    pub list_scroll: Scroll,
    pub detail_scroll: Scroll,
    pub selected: Option<(i32, u64)>,
    pub panes: PaneStack<Pane>,
    /// The CPU of every process over the last readings, and of the chosen one.
    pub trails: model::Trails,
    pub trail: Series,
    pub lay: list::Lay,
    pub empty: Empty,
    // Chrome
    top: Top<Hit>,
    menu: Option<(ContextMenu, MenuFor)>,
    pub fx: Fades<Hit>,
    fx_running: bool,
    pointer: (f32, f32),
    pub back: BackStack<Layer>,
    pub ask: Option<Ask>,
    toast: Toast,
}

/// The preferences file: the view, the sort and the tree choice (LiteAura kept
/// them in the window's localStorage).
fn prefs_path() -> std::path::PathBuf {
    lite_core::paths::data_dir("monitor").join("prefs")
}

fn load_prefs() -> (View, Sort, bool) {
    let (mut view, mut sort, mut tree) = (View::Overview, Sort::default(), false);
    let text = std::fs::read_to_string(prefs_path()).unwrap_or_default();
    for line in text.lines() {
        match line.split_once('=') {
            Some(("view", "processes")) => view = View::Processes,
            Some(("tree", "1")) => tree = true,
            Some(("sort", v)) => {
                if let Some((c, d)) = v.split_once(':') {
                    if let (Some(col), Ok(dir)) = (model::Col::parse(c), d.parse::<i8>()) {
                        if dir == 1 || dir == -1 {
                            sort = Sort { col, dir };
                        }
                    }
                }
            }
            _ => {}
        }
    }
    (view, sort, tree)
}

impl Monitor {
    fn save_prefs(&self) {
        let view = if self.view == View::Processes { "processes" } else { "overview" };
        let data = format!("view={view}\nsort={}:{}\ntree={}\n", self.sort.col.key(), self.sort.dir, self.tree as u8);
        let path = prefs_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = lite_core::paths::write_atomic(&path, data.as_bytes());
    }

    /// The page, all of the window: its top floats over it.
    pub fn body(&self) -> R {
        (0.0, 0.0, self.w, self.h)
    }

    fn interval(&self) -> Duration {
        if self.view == View::Overview {
            // Netbook class: a reading costs about 30 ms of CPU there, so the
            // overview refreshes every 2 s (half the idle CPU).
            if lite_ui::machine::is_slow() {
                OVERVIEW_EVERY * 2
            } else {
                OVERVIEW_EVERY
            }
        } else {
            PROCESSES_EVERY
        }
    }

    /// What the top of the window has.
    fn fill<'a>(&self, pages: &'a [(Hit, &'static str, &'static str); 2]) -> Fill<'a, Hit> {
        let list = self.view == View::Processes;
        // Narrow, the chosen process is a page of its own.
        let one = list && self.panes.is_stacked() && self.panes.top() == Pane::Detail;
        let mut actions = Vec::with_capacity(3);
        if list && !one {
            actions.push(Action::named(Hit::Tree, "ui/tree", i18n::t("plugin.monitor.tree")).active(self.tree));
        }
        let (icon, label) = if self.paused { ("ui/play", "plugin.monitor.resume") } else { ("ui/pause", "plugin.monitor.pause") };
        actions.push(Action::named(Hit::Pause, icon, i18n::t(label)).active(self.paused));
        actions.push(Action::named(Hit::Refresh, "ui/refresh", i18n::t("plugin.monitor.refresh")));
        Fill {
            pages,
            page: list as usize,
            back: one.then(|| (Hit::Back, i18n::t("lite.monitor.back"))),
            search: (list && !one).then(|| (Hit::Search, i18n::t("plugin.monitor.search"))),
            searching: list && !one && (self.search.focused || !self.search.is_empty()),
            actions,
            ..Fill::default()
        }
    }

    /// Lays out the top of the window and the view.
    fn layout(&mut self) {
        if self.w <= 0.0 {
            return;
        }
        let pages = pages();
        let fill = self.fill(&pages);
        self.top.layout(&self.text, self.w, &fill);
        match self.view {
            View::Overview => self.layout_overview(),
            View::Processes => self.layout_list(),
        }
    }

    fn layout_overview(&mut self) {
        self.page.layout(&self.text, self.w);
        self.ov_scroll.layout(self.page.h, self.h);
        self.barred = self.bar();
    }

    /// Whether the page is scrolled so far that the top is a bar.
    fn bar(&self) -> bool {
        self.view == View::Overview && top::scrolled(self.ov_scroll.offset())
    }

    /// A new reading: histories, cards or rows, the detail.
    fn apply(&mut self, cx: &mut Cx<Self>, snap: Arc<Snapshot>) {
        let h = &snap.history;
        let sources = [&h.cpu, &h.mem, &h.gpu, &h.cpu_temp, &h.disk_read, &h.disk_write, &h.net_rx, &h.net_tx];
        // A series "moved" when its samples differ: its chart repaints.
        let mut moved = [false; 8];
        for ((s, src), m) in self.series.iter_mut().zip(sources).zip(moved.iter_mut()) {
            *m = s.len() != src.len() || src.iter().enumerate().any(|(i, v)| s.get(i) != Some(*v as f32));
            if *m {
                s.assign(src.iter().map(|v| *v as f32));
            }
        }
        let first = self.snap.is_none();
        self.snap = Some(snap);
        if let Some(s) = &self.snap {
            self.trails.add(&s.processes);
        }
        if self.view != View::Overview || first {
            self.rebuild();
            self.layout();
            cx.mark_area(self.id, self.body());
            return;
        }
        // Overview: repaint only what changed (on the Atom a full body costs ~35 ms).
        let old = std::mem::take(&mut self.page);
        self.rebuild();
        self.layout();
        match self.page.changed(&old, |sid| moved.get(sid as usize).copied().unwrap_or(true)) {
            Some(areas) => {
                for r in areas {
                    cx.mark_area(self.id, self.ov_to_window(r));
                }
                if self.barred {
                    // The top says how busy the processor is.
                    cx.mark_area(self.id, self.top.area());
                }
            }
            None => cx.mark_area(self.id, self.body()),
        }
    }

    /// Rebuilds what the view shows from the last reading.
    fn rebuild(&mut self) {
        let Some(snap) = self.snap.clone() else { return };
        match self.view {
            View::Overview => {
                let open = &self.open;
                overview::build(&mut self.page, &snap, |k| open.contains(&k), self.loc);
            }
            View::Processes => self.rebuild_rows(),
        }
    }

    /// The sample of a graph under the pointer.
    fn spot_at(&self, at: Option<(usize, usize)>) -> Option<Spot> {
        let (r, sid, ..) = overview::graph(&self.page, at)?;
        chart::nearest(r, overview::SLOTS, self.series[sid as usize].len(), self.pointer.0).map(|sample| Spot { at, sample })
    }

    /// Takes a reading (it is due and the last one has been shown).
    fn sample(&mut self, cx: &mut Cx<Self>) {
        let scope = match self.view {
            View::Overview => Scope::ALL,
            View::Processes => Scope { processes: true, details: false },
        };
        let now = Instant::now();
        match self.sampler.read(scope) {
            None => self.due = now + BASELINE,
            Some(snap) => {
                self.due = now + self.interval();
                self.want_frame.set(true);
                self.apply(cx, snap);
                // The readout follows its place to the new reading.
                self.spot = self.spot.and_then(|s| self.spot_at(s.at));
            }
        }
    }

    fn refresh_now(&mut self) {
        self.due = Instant::now();
    }

    pub fn set_view(&mut self, cx: &mut Cx<Self>, v: View) {
        if self.view == v {
            return;
        }
        self.view = v;
        self.spot = None;
        self.close_menu(cx);
        if v == View::Overview {
            self.search.focused = false;
            self.back.remove(Layer::Search);
        }
        self.save_prefs();
        self.rebuild();
        self.layout();
        self.refresh_now();
        cx.mark(self.id);
    }

    fn set_paused(&mut self, cx: &mut Cx<Self>, on: bool) {
        self.paused = on;
        if !on {
            self.refresh_now();
        }
        self.layout();
        cx.mark_area(self.id, self.top.area());
    }

    fn set_tree(&mut self, cx: &mut Cx<Self>, on: bool) {
        self.tree = on;
        self.save_prefs();
        self.rebuild_rows();
        self.layout();
        cx.mark(self.id);
    }

    fn close_menu(&mut self, cx: &mut Cx<Self>) {
        if let Some(r) = self.top.bar.close_menu() {
            cx.mark_area(self.id, inflate(r, 14.0));
        }
        if let Some((m, _)) = self.menu.take() {
            cx.mark_area(self.id, m.area());
        }
        self.back.remove(Layer::Menu);
    }

    /// Opens a menu under `anchor`, or where the pointer is.
    fn open_menu(&mut self, cx: &mut Cx<Self>, what: MenuFor, anchor: Option<R>) {
        self.close_menu(cx);
        let rows: Vec<MenuRow> = match what {
            MenuFor::Process => {
                let mut force = MenuItem::new(0, i18n::t("plugin.monitor.force"), "ui/close");
                force.danger = true;
                vec![MenuRow::Item(force)]
            }
            MenuFor::Sort => std::iter::once(MenuRow::Heading(i18n::t("lite.monitor.sort").into()))
                .chain(Col::ALL.iter().enumerate().map(|(i, c)| MenuRow::Item(MenuItem { id: i as u32, label: c.label().into(), checked: self.sort.col == *c, ..MenuItem::default() })))
                .collect(),
        };
        let win = (self.w, self.h);
        let m = match anchor {
            Some(r) => ContextMenu::open(&self.text, rows, r, win),
            None => ContextMenu::at(&self.text, rows, self.pointer.0, self.pointer.1, win),
        };
        cx.mark_area(self.id, m.area());
        self.menu = Some((m, what));
        self.back.push(Layer::Menu);
    }

    fn menu_did(&mut self, cx: &mut Cx<Self>, id: u32) {
        let Some((_, what)) = &self.menu else { return };
        let what = *what;
        self.close_menu(cx);
        match what {
            MenuFor::Process => self.ask_end(cx, Sig::Kill),
            MenuFor::Sort => {
                if let Some(c) = Col::ALL.get(id as usize) {
                    self.sort_by(cx, *c);
                }
            }
        }
    }

    fn sort_by(&mut self, cx: &mut Cx<Self>, col: Col) {
        self.sort = self.sort.press(col);
        self.save_prefs();
        self.rebuild_rows();
        self.layout();
        cx.mark_area(self.id, self.body());
    }

    fn focus_search(&mut self, cx: &mut Cx<Self>, on: bool) {
        if self.search.focused == on {
            return;
        }
        self.search.focused = on;
        if on {
            self.back.push(Layer::Search);
        } else {
            self.back.remove(Layer::Search);
        }
        // The field takes the button's place, or gives it back.
        self.layout();
        cx.mark_area(self.id, self.top.area());
    }

    fn search_changed(&mut self, cx: &mut Cx<Self>) {
        self.list_scroll.reset();
        self.rebuild_rows();
        self.layout();
        cx.mark_area(self.id, self.body());
    }

    /// Opens a process in Processes (a line of the overview, a row).
    pub fn open_process(&mut self, cx: &mut Cx<Self>, pid: i32, start: u64) {
        self.selected = Some((pid, start));
        if self.view != View::Processes {
            self.set_view(cx, View::Processes);
        }
        self.detail_scroll.reset();
        if self.panes.show(Pane::Detail) && self.panes.is_stacked() {
            self.back.push(Layer::Detail);
        }
        self.layout();
        self.reveal_selected();
        cx.mark_area(self.id, self.body());
    }

    pub fn pane_back(&mut self, cx: &mut Cx<Self>) {
        if self.panes.back() {
            self.back.remove(Layer::Detail);
            self.layout();
            cx.mark_area(self.id, self.body());
        }
    }

    /// Asks before ending the selected process.
    fn ask_end(&mut self, cx: &mut Cx<Self>, sig: Sig) {
        let Some(p) = self.current().cloned() else { return };
        if p.protected.is_some() {
            return;
        }
        let pid = p.pid.to_string();
        let (key, ok) = match sig {
            Sig::Term => ("plugin.monitor.confirm.term", "plugin.monitor.end"),
            Sig::Kill => ("plugin.monitor.confirm.kill", "plugin.monitor.force"),
        };
        let msg = i18n::tf(key, &[("name", &p.name), ("pid", &pid)]);
        let mut dialog = Confirm::new(msg, i18n::t(ok), i18n::t("lite.monitor.cancel"), sig == Sig::Kill);
        dialog.layout(&self.text, self.w, self.h);
        self.ask = Some(Ask { dialog, pid: p.pid, start: p.start, name: p.name.clone(), sig });
        self.fx.reset();
        cx.mark(self.id);
    }

    fn answer(&mut self, cx: &mut Cx<Self>, ok: bool) {
        let Some(a) = self.ask.take() else { return };
        cx.mark(self.id);
        if !ok {
            return;
        }
        // The core checks the guard again and that the pid was not reused.
        let (msg, error) = match kill::signal(a.pid, Some(a.start), a.sig, None) {
            Ok(_) => {
                let key = if a.sig == Sig::Kill { "plugin.monitor.toast.killed" } else { "plugin.monitor.toast.ended" };
                (i18n::tf(key, &[("name", &a.name)]), false)
            }
            Err(_) => (i18n::tf("plugin.monitor.toast.failed", &[("name", &a.name)]), true),
        };
        self.toast.show(msg, error);
        let r = self.toast.place(&self.text, self.w, self.h);
        cx.mark_area(self.id, lite_ui::geom::inflate(r, lite_ui::widgets::CARD_MARGIN));
        self.due = Instant::now() + AFTER_KILL;
    }

    // ---------- Hits ----------

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(a) = &self.ask {
            let d = &a.dialog;
            return Some(if inside(d.ok_r, x, y) {
                Hit::DlgOk
            } else if inside(d.cancel_r, x, y) {
                Hit::DlgCancel
            } else {
                Hit::Modal
            });
        }
        if self.top.bar.menu_open() {
            return self.top.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| Hit::MoreRow(i as u8));
        }
        if y < top::H {
            if let Some(r) = self.top.field.filter(|r| inside(*r, x, y)) {
                let clear = field::search_parts(r, !self.search.is_empty()).clear;
                return Some(if clear.is_some_and(|c| inside(c, x, y)) { Hit::SearchClear } else { Hit::Search });
            }
            if let Some((_, h)) = self.top.hits().find(|(r, _)| inside(*r, x, y)) {
                return Some(h.unwrap_or(Hit::More));
            }
            if self.view == View::Processes || self.bar() {
                return None;
            }
        }
        match self.view {
            View::Overview => self.overview_hit(x, y),
            View::Processes => self.list_hit(x, y),
        }
    }

    fn overview_hit(&self, x: f32, y: f32) -> Option<Hit> {
        let y = y + self.ov_scroll.offset();
        let p = &self.page;
        if y < p.head.h {
            return inside(p.head_graph(), x, y).then_some(Hit::HeadGraph);
        }
        if let Some((n, t)) = p.tiles.iter().enumerate().find(|(_, t)| inside(t.r, x, y)) {
            let n = n as u8;
            if t.arrow().or_else(|| t.sensors(&self.text)).is_some_and(|r| inside(r, x, y)) {
                return Some(Hit::Open(n));
            }
            return Some(t.graphs().find(|(_, r)| inside(*r, x, y)).map_or(Hit::Tile(n), |(i, _)| Hit::Graph(n, i as u8)));
        }
        let mut rows = p.sections.iter().enumerate().flat_map(|(s, sec)| (0..sec.rows.len()).map(move |k| (s, k)));
        rows.find(|(s, k)| p.proc_rect(*s, *k).is_some_and(|r| inside(r, x, y))).map(|(s, k)| Hit::Line(s as u8, k as u8))
    }

    /// The rectangle to repaint for hit `h` (window coordinates).
    fn rect_of(&self, h: Hit) -> Option<R> {
        let r = match h {
            Hit::Search | Hit::SearchClear if self.top.field.is_some() => self.top.field?,
            Hit::Tab(_) | Hit::Search | Hit::SearchClear | Hit::Tree | Hit::Refresh | Hit::Pause | Hit::Back => self.top.rect_of(h)?,
            Hit::More => self.top.bar.more?,
            Hit::MoreRow(i) => self.top.bar.menu_rows().find(|(_, k)| *k == i as usize)?.0,
            Hit::DlgOk => self.ask.as_ref()?.dialog.ok_r,
            Hit::DlgCancel => self.ask.as_ref()?.dialog.cancel_r,
            Hit::Modal | Hit::Graph(..) | Hit::HeadGraph => return None,
            // The arrow is all of a tile that its hover shows.
            Hit::Tile(n) => self.ov_to_window(self.page.tiles.get(n as usize)?.arrow()?),
            Hit::Open(n) => {
                let t = self.page.tiles.get(n as usize)?;
                self.ov_to_window(t.arrow().or_else(|| t.sensors(&self.text))?)
            }
            Hit::Line(n, k) => self.ov_to_window(self.page.proc_rect(n as usize, k as usize)?),
            Hit::Col(_) | Hit::Row(_) | Hit::End | Hit::ProcMore => self.list_rect_of(h)?,
        };
        Some(inflate(r, 2.0))
    }

    fn ov_to_window(&self, r: R) -> R {
        (r.0, r.1 - self.ov_scroll.offset(), r.2, r.3)
    }

    pub fn mark_hit(&self, cx: &mut Cx<Self>, h: Hit) {
        if let Some(mut r) = self.rect_of(h) {
            if !h.on_top() && self.view == View::Processes {
                // Cut to under the top: rows scroll away there.
                let y = r.1.max(top::H);
                r = (r.0, y, r.2, r.1 + r.3 - y);
            }
            if r.3 > 0.0 {
                cx.mark_area(self.id, r);
            }
        }
    }

    /// Repaints the page after a scroll.
    fn mark_page(&mut self, cx: &mut Cx<Self>) {
        self.barred = self.bar();
        cx.mark_area(self.id, self.body());
    }

    /// The page scrolled, or is on its way: its pixels move.
    fn mark_scrolled(&mut self, cx: &mut Cx<Self>) {
        if self.bar() == self.barred {
            cx.mark_scroll(self.id, self.body(), &self.ov_scroll);
        } else {
            self.mark_page(cx);
        }
    }

    fn set_spot(&mut self, cx: &mut Cx<Self>, s: Option<Spot>) {
        if self.spot == s {
            return;
        }
        for s in [self.spot, s].into_iter().flatten() {
            if let Some(r) = overview::spot_area(&self.page, s.at) {
                cx.mark_area(self.id, self.ov_to_window(r));
            }
        }
        self.spot = s;
    }

    fn hover(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        self.pointer = (x, y);
        if let Some((m, _)) = &mut self.menu {
            if m.pointer(&self.text, x, y) {
                let r = m.area();
                cx.mark_area(self.id, r);
            }
        }
        let h = if self.menu.is_some() { None } else { self.hit_at(x, y).filter(|h| *h != Hit::Modal) };
        let spot = match h {
            Some(Hit::Graph(n, k)) => self.spot_at(Some((n as usize, k as usize))),
            Some(Hit::HeadGraph) => self.spot_at(None),
            _ => None,
        };
        self.set_spot(cx, spot);
        // Over a graph its tile is still under the pointer.
        let h = match h {
            Some(Hit::Graph(n, _)) => Some(Hit::Tile(n)),
            h => h.filter(|h| !h.graph()),
        };
        for k in self.fx.hover(h) {
            self.mark_hit(cx, k);
        }
    }

    fn press(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32) {
        if !matches!(h, Hit::Search | Hit::SearchClear) {
            self.focus_search(cx, false);
        }
        match h {
            Hit::Tab(0) => self.set_view(cx, View::Overview),
            Hit::Tab(_) => self.set_view(cx, View::Processes),
            Hit::Search => {
                self.focus_search(cx, true);
                if let Some(r) = self.top.field {
                    let f = field::search_parts(r, !self.search.is_empty()).field;
                    self.search.click(&self.text, f, x, 13.5);
                    cx.mark_area(self.id, inflate(r, 2.0));
                }
            }
            Hit::SearchClear => {
                self.search.set("");
                self.search_changed(cx);
            }
            Hit::Tree => self.set_tree(cx, !self.tree),
            Hit::Refresh => self.refresh_now(),
            Hit::Pause => self.set_paused(cx, !self.paused),
            Hit::More => {
                let pages = pages();
                let fill = self.fill(&pages);
                if let Some(r) = self.top.toggle_menu(&self.text, &fill, (self.w, self.h)) {
                    cx.mark_area(self.id, inflate(r, 14.0));
                }
                if self.top.bar.menu_open() {
                    self.back.push(Layer::Menu);
                } else {
                    self.back.remove(Layer::Menu);
                }
            }
            Hit::MoreRow(i) => {
                let pages = pages();
                let chosen = self.top.menu_action(&self.fill(&pages), i as usize);
                self.close_menu(cx);
                if let Some(a) = chosen {
                    self.press(cx, a, x);
                }
            }
            Hit::Open(n) => {
                let Some(kind) = self.page.tiles.get(n as usize).map(|t| t.kind) else { return };
                match self.open.iter().position(|k| *k == kind) {
                    Some(i) => _ = self.open.swap_remove(i),
                    None => self.open.push(kind),
                }
                self.spot = None;
                self.rebuild();
                self.layout();
                cx.mark_area(self.id, self.body());
            }
            Hit::Line(n, k) => {
                let hit = self.page.sections.get(n as usize).and_then(|s| s.rows.get(k as usize)).map(|p| (p.pid, p.start));
                if let Some((pid, start)) = hit {
                    self.open_process(cx, pid, start);
                }
            }
            Hit::Col(i) => self.sort_by(cx, self.lay.cols[i as usize].0),
            Hit::Row(i) => {
                let p = self.rows.get(i as usize).and_then(|r| self.snap.as_ref().map(|s| (s.processes[r.0].pid, s.processes[r.0].start)));
                if let Some((pid, start)) = p {
                    self.open_process(cx, pid, start);
                }
            }
            Hit::Back => self.pane_back(cx),
            Hit::End => self.ask_end(cx, Sig::Term),
            Hit::ProcMore => {
                if self.current().is_some_and(|p| p.protected.is_none()) {
                    let at = self.list_rect_of(Hit::ProcMore);
                    self.open_menu(cx, MenuFor::Process, at);
                }
            }
            Hit::DlgOk => self.answer(cx, true),
            Hit::DlgCancel => self.answer(cx, false),
            Hit::Tile(_) | Hit::Graph(..) | Hit::HeadGraph | Hit::Modal => {}
        }
    }

    // ---------- Painting ----------

    fn paint_all(&mut self, cv: &mut Canvas) {
        if self.w < 1.0 {
            return;
        }
        let th = theme::current();
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        match self.view {
            View::Overview => self.paint_overview(cv),
            View::Processes => self.paint_processes(cv),
        }
        self.paint_top(cv);
        // The menus, the toast and the dialog are over everything.
        if self.top.bar.menu_open() {
            let pages = pages();
            let fill = self.fill(&pages);
            let fx = &self.fx;
            self.top.paint_menu(cv, &mut self.text, &fill, |i| fx.get(Hit::MoreRow(i as u8)));
        }
        if let Some((m, _)) = &self.menu {
            m.paint(cv, &mut self.text);
        }
        self.toast.paint(cv, &mut self.text);
        if let Some(a) = &self.ask {
            let hv = [self.fx.get(Hit::DlgCancel), self.fx.get(Hit::DlgOk)];
            a.dialog.paint(cv, &mut self.text, (0.0, 0.0, self.w, self.h), hv);
        }
    }

    fn paint_top(&mut self, cv: &mut Canvas) {
        if !cv.visible(0.0, 0.0, self.w, top::H) {
            return;
        }
        let pages = pages();
        let fill = self.fill(&pages);
        let bar = self.bar();
        let busy = self.snap.as_ref().filter(|_| bar).map(|s| format!("{} {}%", i18n::t("plugin.monitor.col.cpu"), model::number(s.cpu.usage, 0, self.loc)));
        let fx = &self.fx;
        self.top.paint(cv, &mut self.text, &fill, busy.as_deref().map(|title| Mini { picture: None, title }), bar, |h| fx.get(h), fx.get(Hit::More));
        if let Some(r) = self.top.field {
            field::search_bar(cv, &mut self.text, r, &self.search, i18n::t("plugin.monitor.search"), fx.get(Hit::Search), fx.get(Hit::SearchClear));
        }
    }

    fn paint_overview(&mut self, cv: &mut Canvas) {
        let off = self.ov_scroll.offset();
        if self.snap.is_none() {
            lite_ui::head::tone_down(cv, (0.0, 0.0, self.w, 330.0));
            let a = feedback::spinner_angle(self.started.elapsed());
            feedback::spinner(cv, self.w / 2.0, SPINNER_Y, 22.0, a, theme::current().color("palette.muted"));
            return;
        }
        let fx = &self.fx;
        let hover = Hover { tile: |n| fx.get(Hit::Tile(n)), open: |n| fx.get(Hit::Open(n)), proc: |n, k| fx.get(Hit::Line(n, k)) };
        self.ov_scroll.pane(cv, self.body());
        overview::paint(cv, &mut self.text, &self.page, -off, &self.series, &hover, self.spot, self.loc);
        let y = if self.barred { top::H } else { 0.0 };
        self.ov_scroll.paint_bar(cv, (0.0, y, self.w, self.h - y));
    }

    fn tick_marks(&mut self, cx: &mut Cx<Self>) {
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            self.mark_hit(cx, h);
        }
        if self.view == View::Overview {
            self.mark_scrolled(cx);
        }
        if self.view == View::Processes {
            self.tick_list(cx);
        }
    }
}

impl Monitor {
    /// The top bar's window menu: the two views, their actions, the order of the list.
    fn menu_list(&self) -> Vec<(MenuKey, chrome::MenuEntry)> {
        use lite_ui::chrome::{MenuEntry, Spot, Title};
        let pages = pages();
        let mut v: Vec<(MenuKey, MenuEntry)> = pages.iter().enumerate().map(|(i, &(h, name, icon))| (MenuKey::Do(h), MenuEntry::section(0, name, Some(icon), (self.view == View::Processes) == (i == 1)))).collect();
        v.extend(chrome::from_actions(&self.fill(&pages).actions).into_iter().map(|(h, e)| (MenuKey::Do(h), e)));
        if self.view == View::Processes {
            v.extend(Col::ALL.map(|c| (MenuKey::Sort(c), MenuEntry::action(0, &i18n::tf("plugin.monitor.sortBy", &[("col", c.label())]), None).on(self.sort.col == c))));
        }
        chrome::arrange(v, |k| match k {
            MenuKey::Do(Hit::Refresh) => Spot::new(Title::View).keys("F5").line(),
            MenuKey::Sort(Col::Name) => Spot::new(Title::View).line(),
            _ => Spot::new(Title::View),
        })
    }

    /// `debug ...` for the screenshot tests.
    fn debug(&mut self, cx: &mut Cx<Self>, d: &str) {
        let (verb, arg) = d.split_once(' ').unwrap_or((d, ""));
        match verb {
            "hits" => lite_ui::hitmap::print(APP, self.w, self.h, |x, y| self.hit_at(x, y)),
            "view" => self.set_view(cx, if arg == "processes" { View::Processes } else { View::Overview }),
            "open" => {
                // By its name, or the first one.
                let found = self.snap.as_ref().and_then(|s| s.processes.iter().find(|p| p.name == arg).or(s.processes.first()).map(|p| (p.pid, p.start)));
                if let Some((pid, start)) = found {
                    self.open_process(cx, pid, start);
                }
            }
            "scroll" => {
                if self.ov_scroll.by(arg.parse().unwrap_or(400.0)) {
                    self.mark_scrolled(cx);
                }
            }
            "click" | "rclick" | "move" => {
                let mut at = arg.split_whitespace().filter_map(|v| v.parse::<f32>().ok());
                let (Some(x), Some(y)) = (at.next(), at.next()) else { return };
                self.hover(cx, x, y);
                if verb != "move" {
                    let button = if verb == "click" { BTN_LEFT } else { BTN_RIGHT };
                    self.pointer(cx, self.id, Pointer::Press { button, x, y });
                }
            }
            _ => {}
        }
    }
}

/// What a row of the top bar's window menu does.
#[derive(Clone, Copy)]
enum MenuKey {
    Do(Hit),
    Sort(Col),
}

/// The two pages, for the strip of the window's top.
fn pages() -> [(Hit, &'static str, &'static str); 2] {
    [(Hit::Tab(0), i18n::t("plugin.monitor.overview"), "ui/speed"), (Hit::Tab(1), i18n::t("plugin.monitor.processes"), "ui/list")]
}

/// The middle of what turns until the first reading is there.
const SPINNER_Y: f32 = 160.0;

impl App for Monitor {
    fn window_menu(&self, _id: Id) -> Vec<lite_ui::chrome::MenuEntry> {
        lite_ui::chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        match chrome::pick(self.menu_list(), action) {
            Some(MenuKey::Do(hit)) => self.press(cx, hit, 0.0),
            Some(MenuKey::Sort(c)) => self.sort_by(cx, c),
            None => return,
        }
        cx.mark(self.id);
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        // This frame carries the reading: the compositor will say when it shows.
        self.want_frame.set(false);
        self.paint_all(cv);
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.w = w as f32;
        self.h = h as f32;
        if self.panes.resize(self.w) {
            self.panes.settle();
            // Stacked with the detail on top, Escape goes back to the list.
            if self.panes.is_stacked() && self.panes.top() == Pane::Detail {
                if !self.back.contains(Layer::Detail) {
                    self.back.push(Layer::Detail);
                }
            } else {
                self.back.remove(Layer::Detail);
            }
        }
        if let Some(a) = &mut self.ask {
            a.dialog.layout(&self.text, self.w, self.h);
        }
        self.top.bar.close_menu();
        self.menu = None;
        self.back.remove(Layer::Menu);
        self.layout();
    }

    /// `show` (a second start, the widget) and `refresh`: read again now.
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if msg == "refresh" || msg == "show" {
            self.refresh_now();
            cx.mark(self.id);
        } else if let Some(d) = msg.strip_prefix("debug ") {
            self.debug(cx, d);
        }
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        cx.destroy(id);
        cx.quit();
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => self.hover(cx, x, y),
            Pointer::Leave => {
                self.set_spot(cx, None);
                for k in self.fx.hover(None) {
                    self.mark_hit(cx, k);
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                if self.panes.running() {
                    self.panes.settle();
                    cx.mark(id);
                    return;
                }
                if let Some((m, _)) = &mut self.menu {
                    match m.click(&self.text, x, y) {
                        Click::Item(i) => self.menu_did(cx, i),
                        Click::Inside => {}
                        Click::Outside => self.close_menu(cx),
                    }
                    return;
                }
                if self.top.bar.menu_open() && !self.top.bar.menu_contains(x, y) {
                    self.close_menu(cx);
                    return;
                }
                match self.hit_at(x, y) {
                    Some(Hit::Modal) => {}
                    Some(h) if h != Hit::HeadGraph || y >= top::H => self.press(cx, h, x),
                    None | Some(Hit::HeadGraph) if y < top::H => {
                        self.focus_search(cx, false);
                        cx.begin_move(id);
                    }
                    _ => self.focus_search(cx, false),
                }
            }
            // The order of the list has more choices than it has columns.
            Pointer::Press { button: BTN_RIGHT, x, y } => {
                if matches!(self.hit_at(x, y), Some(Hit::Col(_))) {
                    self.open_menu(cx, MenuFor::Sort, None);
                }
            }
            Pointer::Scroll { dy } => {
                if self.ask.is_some() || self.top.bar.menu_open() || self.menu.is_some() {
                    return;
                }
                let (x, y) = self.pointer;
                match self.view {
                    View::Overview => {
                        if self.ov_scroll.by(dy) {
                            self.set_spot(cx, None);
                            self.mark_scrolled(cx);
                        }
                    }
                    View::Processes => self.scroll_list(cx, x, y, dy),
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if self.ask.is_some() {
            match k.code {
                keys::code::ESC => self.answer(cx, false),
                keys::code::ENTER => self.answer(cx, true),
                _ => {}
            }
            return;
        }
        if let Some((m, _)) = &mut self.menu {
            match m.key(&self.text, &k) {
                Nav::Item(i) => self.menu_did(cx, i),
                Nav::Close => self.close_menu(cx),
                _ => {
                    let r = m.area();
                    cx.mark_area(self.id, r);
                }
            }
            return;
        }
        if k.ctrl && !k.alt {
            match k.letter {
                Some('f') => {
                    self.set_view(cx, View::Processes);
                    self.focus_search(cx, true);
                    return;
                }
                Some('r') => return self.refresh_now(),
                _ => {}
            }
        }
        if k.code == KEY_F5 {
            return self.refresh_now();
        }
        if self.search.focused {
            match self.search.key(k) {
                FieldEvent::Changed => return self.search_changed(cx),
                FieldEvent::Moved => {
                    if let Some(r) = self.top.field {
                        cx.mark_area(self.id, inflate(r, 2.0));
                    }
                    return;
                }
                FieldEvent::Submit => return self.focus_search(cx, false),
                FieldEvent::Ignored if k.code != keys::code::ESC => {}
                FieldEvent::Ignored => {}
            }
        }
        if k.code == keys::code::ESC {
            match self.back.pop() {
                Some(Layer::Menu) => self.close_menu(cx),
                Some(Layer::Search) => {
                    self.search.focused = false;
                    self.search.set("");
                    self.search_changed(cx);
                }
                Some(Layer::Detail) => self.pane_back(cx),
                None => {}
            }
            return;
        }
        if self.view == View::Processes && !self.search.focused {
            self.key_list(cx, k);
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        let pending = cx.win(self.id).map(|w| !w.configured || w.ui.frame_pending()).unwrap_or(true);
        self.waiting = pending;
        if !self.paused && self.w > 0.0 && now >= self.due && !pending {
            self.sample(cx);
        }
        if self.snap.is_none() && self.view == View::Overview && !pending && self.w > 0.0 {
            // The spinner turns while the first reading's baseline runs.
            cx.mark_area(self.id, (self.w / 2.0 - 14.0, SPINNER_Y - 14.0, 28.0, 28.0));
        }
        if self.toast.expire(now) {
            if let Some(r) = self.toast.rect {
                cx.mark_area(self.id, lite_ui::geom::inflate(r, lite_ui::widgets::CARD_MARGIN));
            }
        }
        if self.panes.tick() {
            cx.mark_area(self.id, self.body());
        }
        self.tick_marks(cx);
    }

    fn animating(&self, _id: Id) -> bool {
        let loading = self.snap.is_none() && self.view == View::Overview && !self.paused;
        (!self.waiting && (self.want_frame.get() || loading))
            || self.fx_running
            || self.panes.running()
            || self.ov_scroll.running()
            || self.list_scroll.running()
            || self.detail_scroll.running()
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut t: Option<Instant> = None;
        // A hidden window waits for the compositor, not for the clock.
        if !self.paused && !self.waiting {
            t = Some(self.due);
        }
        if let Some(d) = self.toast.deadline() {
            t = Some(t.map_or(d, |x| x.min(d)));
        }
        t.map(|t| t.saturating_duration_since(now) + Duration::from_millis(2))
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        cx.mark_all();
    }
}

/// Paints the panes of Processes: both side by side, or the stack (sliding).
pub fn paint_panes(m: &mut Monitor, cv: &mut Canvas, mut paint: impl FnMut(&mut Monitor, &mut Canvas, Pane)) {
    let body = m.body();
    if m.panes.is_stacked() {
        match m.panes.frame(m.w) {
            Frame::Still(p) => paint(m, cv, p),
            Frame::Slide { under, over, dx } => {
                paint(m, cv, under);
                panes::edge(cv, body, dx);
                let bg = theme::current().color("palette.panel");
                cv.shifted(dx, 0.0, |cv| {
                    fill_rect(cv, body.0, body.1, body.2, body.3, bg);
                    paint(m, cv, over);
                });
            }
        }
    } else {
        paint(m, cv, Pane::List);
        paint(m, cv, Pane::Detail);
    }
}

fn main() {
    // `lite-monitor --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--widgets") {
        widget::run();
        return;
    }
    // One window: a second start makes the first one read again.
    if app::send(APP, "show") {
        return;
    }
    let (view, sort, tree) = load_prefs();
    app::run(APP, |cx: &mut Cx<Monitor>| {
        let title = i18n::t("plugin.monitor.title").to_string();
        let id = cx.open_window(WindowSpec { app_id: APP, title, size: (980, 640), min_size: (320, 400) });
        cx.set_window_controls(id, Some(top::CY));
        cx.set_tint(id, Some(OWN));
        let mut search = TextField::new("");
        search.max_len = 200;
        Monitor {
            id,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            loc: Locale::current(),
            sampler: Sampler::default(),
            snap: None,
            view,
            paused: false,
            tree,
            sort,
            search,
            due: Instant::now(),
            want_frame: Cell::new(false),
            waiting: false,
            started: Instant::now(),
            page: Page::default(),
            ov_scroll: Scroll::default(),
            series: std::array::from_fn(|_| Series::new(overview::SLOTS)),
            open: Vec::new(),
            spot: None,
            barred: false,
            rows: Vec::new(),
            list_scroll: Scroll::default(),
            detail_scroll: Scroll::default(),
            selected: None,
            panes: PaneStack::new(&[Pane::List, Pane::Detail]).max_width(chrome::NARROW),
            trails: model::Trails::default(),
            trail: Series::new(model::TRAIL),
            lay: list::Lay::default(),
            empty: Empty::default(),
            top: Top::default(),
            menu: None,
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
            back: BackStack::new(),
            ask: None,
            toast: Toast::default(),
        }
    });
}
