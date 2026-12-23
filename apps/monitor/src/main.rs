//! lite-monitor: Monitor, CPU, memory, GPU and processes (LiteAura's `monitor`
//! plugin).
//!
//! Two views on one window bar: Overview (cards with live sparklines) and
//! Processes (a sortable, searchable list or tree, and a detail pane where a
//! process can be ended after a confirmation). The core reads `/proc` and `/sys`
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
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::back::BackStack;
use lite_ui::canvas::{clipped, fill_rect};
use lite_ui::chart::Series;
use lite_ui::compact::{self, Action, Align, Toolbar};
use lite_ui::data::KeyValue;
use lite_ui::dialog::Confirm;
use lite_ui::feedback::{self, Empty, Toast};
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::geom::inflate;
use lite_ui::keys::{self, Key};
use lite_ui::panes::{self, Frame, PaneStack};
use lite_ui::scroll::Scroll;
use lite_ui::tabs::{self, Tab};
use lite_ui::theme::{self, Entry};
use lite_ui::{chart, i18n, inside, Canvas, Text, Weight, R};

use crate::model::{Locale, Sort};
use crate::overview::Card;

pub const APP: &str = "lite-monitor";

/// Height of the window bar.
pub const BAR: f32 = 52.0;
const OVERVIEW_EVERY: Duration = Duration::from_millis(1000);
const PROCESSES_EVERY: Duration = Duration::from_millis(2000);
/// After ending a process, the list is read again this soon.
const AFTER_KILL: Duration = Duration::from_millis(400);
const SEARCH_MAX: f32 = 420.0;
const KEY_F5: u32 = 63;

/// The app's own theme keys: the overview cards' plate and edge.
static KEYS: &[Entry] = &[Entry::color("monitor.card", "@text/4%"), Entry::color("monitor.card_edge", "@text/9%")];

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
    Force,
    /// The sensors button of card n.
    Sensors(u8),
    /// Process line k of card n.
    Line(u8, u8),
    /// Chart k of card n (hover readout only).
    Spark(u8, u8),
    DlgCancel,
    DlgOk,
    /// Anything under a dialog.
    Modal,
}

impl Hit {
    /// Parts of the window bar and the popups over everything (not cut to the body).
    fn on_top(self) -> bool {
        matches!(
            self,
            Hit::Tab(_) | Hit::Search | Hit::SearchClear | Hit::Tree | Hit::Refresh | Hit::Pause | Hit::More | Hit::MoreRow(_) | Hit::DlgOk | Hit::DlgCancel
        )
    }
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
    pub cards: Vec<Card>,
    pub ov_h: f32,
    pub ov_scroll: Scroll,
    pub series: [Series; SERIES],
    pub all_sensors: bool,
    /// The readout: card, chart, sample.
    pub spark: Option<(usize, usize, usize)>,
    // Processes
    pub rows: Vec<model::Row>,
    pub list_scroll: Scroll,
    pub detail_scroll: Scroll,
    pub selected: Option<(i32, u64)>,
    pub panes: PaneStack<Pane>,
    pub kv: KeyValue,
    pub lay: list::Lay,
    pub empty: Empty,
    // Chrome
    tabs_r: R,
    tab_labels: bool,
    search_r: Option<R>,
    bar: Toolbar<Hit>,
    pub fx: Fades<Hit>,
    fx_running: bool,
    pointer: (f32, f32),
    pub back: BackStack<Layer>,
    pub ask: Option<Ask>,
    toast: Toast,
}

pub fn baseline(r: R, size: f32) -> f32 {
    (r.1 + r.3 / 2.0 + size * 0.36).round()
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

    pub fn compact(&self) -> bool {
        compact::is_compact(self.w)
    }

    pub fn body(&self) -> R {
        (0.0, BAR, self.w, (self.h - BAR).max(0.0))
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

    fn tabs(&self) -> [Tab<'static>; 2] {
        [
            Tab { label: i18n::t("plugin.monitor.overview"), icon: icons::monitor },
            Tab { label: i18n::t("plugin.monitor.processes"), icon: icons::list },
        ]
    }

    fn actions(&self) -> Vec<Action<'static, Hit>> {
        let mut acts = Vec::with_capacity(3);
        if self.view == View::Processes {
            acts.push(Action::icon(Hit::Tree, icons::layers, i18n::t("plugin.monitor.tree")).active(self.tree));
        }
        acts.push(Action::icon(Hit::Refresh, icons::refresh, i18n::t("plugin.monitor.refresh")));
        let (icon, label): (lite_ui::icons::IconFn, _) =
            if self.paused { (icons::play, i18n::t("plugin.monitor.resume")) } else { (icons::pause, i18n::t("plugin.monitor.pause")) };
        acts.push(Action::icon(Hit::Pause, icon, label).keep().active(self.paused));
        acts
    }

    /// Lays out the window bar and the view.
    fn layout(&mut self) {
        if self.w <= 0.0 {
            return;
        }
        let compact = self.compact();
        let tabs = self.tabs();
        // Segments as wide as the longest label, or icons alone.
        let label_w = tabs.iter().map(|t| self.text.width(t.label, 13.0, Weight::Medium)).fold(0.0, f32::max);
        let seg = if compact { 44.0 } else { (label_w + 16.0 + 6.0 + 28.0).ceil() };
        let ty = ((BAR - 34.0) / 2.0).round();
        // The window controls come first (lite-ui's chrome).
        self.tabs_r = (lite_ui::chrome::INSET, ty, seg * 2.0, 34.0);
        self.tab_labels = tabs::labels_shown(&self.text, self.tabs_r, &tabs, compact);
        let left = self.tabs_r.0 + self.tabs_r.2 + 12.0;
        let right = self.w - 12.0;
        let acts = self.actions();
        (self.bar.gap, self.bar.icon_w, self.bar.icon_size) = (2.0, 32.0, 18.0);
        let full = acts.len() as f32 * 32.0 + (acts.len() - 1) as f32 * 2.0;
        let by = ((BAR - 32.0) / 2.0).round();
        self.search_r = None;
        if self.view == View::Processes {
            let room = (right - left).max(0.0);
            // Narrow, the actions keep Pause and the More button; the search takes the rest.
            let bar_w = if compact { full.min(2.0 * 32.0 + 2.0) } else { full };
            let sw = (room - bar_w - 8.0).clamp(100.0_f32.min(room), SEARCH_MAX);
            let bar_room = (room - sw - 8.0).max(0.0);
            self.bar.layout(&self.text, &acts, (right - bar_room, by, bar_room, 32.0), compact);
            let bar_left = self.bar.area().map(|a| a.0).unwrap_or(right);
            let sw = sw.min(bar_left - 8.0 - left).max(0.0);
            if sw >= 60.0 {
                self.search_r = Some(((bar_left - 8.0 - sw).max(left), ((BAR - field::SEARCH_H) / 2.0).round(), sw, field::SEARCH_H));
            }
        } else {
            self.bar.layout(&self.text, &acts, (left, by, (right - left).max(0.0), 32.0), compact);
        }
        match self.view {
            View::Overview => self.layout_overview(),
            View::Processes => self.layout_list(),
        }
    }

    fn layout_overview(&mut self) {
        let (body, compact) = (self.body(), self.compact());
        self.ov_h = overview::layout(&mut self.cards, &self.text, body.2, compact);
        self.ov_scroll.layout(self.ov_h, body.3);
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
        if self.view != View::Overview || first {
            self.rebuild();
            self.layout();
            cx.mark_area(self.id, self.body());
            return;
        }
        // Overview: repaint only what changed (on the Atom a full body costs ~35 ms).
        let old = std::mem::take(&mut self.cards);
        let old_h = self.ov_h;
        self.rebuild();
        self.layout();
        if self.ov_h != old_h || old.len() != self.cards.len() {
            cx.mark_area(self.id, self.body());
            return;
        }
        let mut areas = Vec::new();
        for (c, o) in self.cards.iter().zip(&old) {
            match c.changed(o, |sid| moved.get(sid as usize).copied().unwrap_or(true)) {
                Some(rs) => areas.extend(rs),
                None => areas.push(c.r),
            }
        }
        for r in areas {
            self.mark_body(cx, self.ov_to_window(r));
        }
    }

    /// Rebuilds what the view shows from the last reading.
    fn rebuild(&mut self) {
        let Some(snap) = self.snap.clone() else { return };
        match self.view {
            View::Overview => {
                self.cards = overview::build(&snap, self.all_sensors, self.loc);
                // The readout follows its sample to the new reading (after layout).
            }
            View::Processes => self.rebuild_rows(),
        }
    }

    /// The readout under the pointer, again (new reading, new layout).
    fn track_spark(&mut self) {
        let Some((c, k, _)) = self.spark else { return };
        let x = self.pointer.0;
        self.spark = self.cards.get(c).filter(|card| k < card.charts.len()).and_then(|card| {
            let s = &self.series[card.charts[k].series as usize];
            chart::nearest(card.chart_rect(k), chart::SLOTS, s.len(), x).map(|j| (c, k, j))
        });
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
                self.track_spark();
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
        self.spark = None;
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
        cx.mark_area(self.id, (0.0, 0.0, self.w, BAR));
    }

    fn set_tree(&mut self, cx: &mut Cx<Self>, on: bool) {
        self.tree = on;
        self.save_prefs();
        self.rebuild_rows();
        self.layout();
        cx.mark(self.id);
    }

    fn close_menu(&mut self, cx: &mut Cx<Self>) {
        if let Some(r) = self.bar.close_menu() {
            cx.mark_area(self.id, inflate(r, 14.0));
        }
        self.back.remove(Layer::Menu);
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
        if let Some(r) = self.search_r {
            cx.mark_area(self.id, inflate(r, 2.0));
        }
    }

    fn search_changed(&mut self, cx: &mut Cx<Self>) {
        self.list_scroll.reset();
        self.rebuild_rows();
        self.layout();
        cx.mark_area(self.id, self.body());
        if let Some(r) = self.search_r {
            cx.mark_area(self.id, inflate(r, 2.0));
        }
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
        if self.bar.menu_open() {
            return self.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| Hit::MoreRow(i as u8));
        }
        if y < BAR {
            for i in 0..2 {
                if inside(tabs::rect(self.tabs_r, 2, i), x, y) {
                    return Some(Hit::Tab(i as u8));
                }
            }
            if let Some(r) = self.search_r {
                if field::search_parts(r, !self.search.is_empty()).clear.is_some_and(|c| inside(c, x, y)) {
                    return Some(Hit::SearchClear);
                }
                if inside(r, x, y) {
                    return Some(Hit::Search);
                }
            }
            if let Some((_, h)) = self.bar.hits().find(|(r, _)| inside(*r, x, y)) {
                return Some(h.unwrap_or(Hit::More));
            }
            return None;
        }
        match self.view {
            View::Overview => self.overview_hit(x, y),
            View::Processes => self.list_hit(x, y),
        }
    }

    fn overview_hit(&self, x: f32, y: f32) -> Option<Hit> {
        let body = self.body();
        if !inside(body, x, y) {
            return None;
        }
        let (px, py) = (x, y - body.1 + self.ov_scroll.offset());
        let (n, c) = self.cards.iter().enumerate().find(|(_, c)| inside(c.r, px, py))?;
        if c.more_rect(&self.text).is_some_and(|r| inside(r, px, py)) {
            return Some(Hit::Sensors(n as u8));
        }
        if let Some(k) = overview::proc_lines(c).position(|(r, _, _)| inside(r, px, py)) {
            return Some(Hit::Line(n as u8, k as u8));
        }
        (0..c.charts.len()).find(|&k| inside(c.chart_rect(k), px, py)).map(|k| Hit::Spark(n as u8, k as u8))
    }

    /// The rectangle to repaint for hit `h` (window coordinates).
    fn rect_of(&self, h: Hit) -> Option<R> {
        let r = match h {
            Hit::Tab(i) => tabs::rect(self.tabs_r, 2, i as usize),
            Hit::Search | Hit::SearchClear => self.search_r?,
            Hit::Tree | Hit::Refresh | Hit::Pause => self.bar.rect_of(h)?,
            Hit::More => self.bar.more?,
            Hit::MoreRow(i) => self.bar.menu_rows().find(|(_, k)| *k == i as usize)?.0,
            Hit::DlgOk => self.ask.as_ref()?.dialog.ok_r,
            Hit::DlgCancel => self.ask.as_ref()?.dialog.cancel_r,
            Hit::Modal | Hit::Spark(..) => return None,
            Hit::Sensors(n) => {
                let c = self.cards.get(n as usize)?;
                self.ov_to_window(c.more_rect(&self.text)?)
            }
            Hit::Line(n, k) => {
                let c = self.cards.get(n as usize)?;
                self.ov_to_window(overview::proc_lines(c).nth(k as usize)?.0)
            }
            Hit::Col(_) | Hit::Row(_) | Hit::Back | Hit::End | Hit::Force => self.list_rect_of(h)?,
        };
        Some(inflate(r, 2.0))
    }

    fn ov_to_window(&self, r: R) -> R {
        (r.0, r.1 + BAR - self.ov_scroll.offset(), r.2, r.3)
    }

    /// Marks `r` cut to the body (a part scrolled under the bar stays out).
    pub fn mark_body(&self, cx: &mut Cx<Self>, r: R) {
        let top = r.1.max(BAR);
        if r.1 + r.3 > top {
            cx.mark_area(self.id, (r.0, top, r.2, r.1 + r.3 - top));
        }
    }

    pub fn mark_hit(&self, cx: &mut Cx<Self>, h: Hit) {
        if let Some(r) = self.rect_of(h) {
            if h.on_top() {
                cx.mark_area(self.id, r);
            } else {
                self.mark_body(cx, r);
            }
        }
    }

    fn set_spark(&mut self, cx: &mut Cx<Self>, s: Option<(usize, usize, usize)>) {
        if self.spark == s {
            return;
        }
        for (c, k, _) in [self.spark, s].into_iter().flatten() {
            if let Some(r) = self.cards.get(c).and_then(|card| overview::tip_area(card, k)) {
                self.mark_body(cx, self.ov_to_window(r));
            }
        }
        self.spark = s;
    }

    fn hover(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        self.pointer = (x, y);
        let h = self.hit_at(x, y).filter(|h| *h != Hit::Modal);
        let spark = match h {
            Some(Hit::Spark(n, k)) => {
                let (n, k) = (n as usize, k as usize);
                let card = &self.cards[n];
                let s = &self.series[card.charts[k].series as usize];
                let body = self.body();
                let r = card.chart_rect(k);
                let _ = body;
                chart::nearest(r, chart::SLOTS, s.len(), x).map(|j| (n, k, j))
            }
            _ => None,
        };
        self.set_spark(cx, spark);
        let h = h.filter(|h| !matches!(h, Hit::Spark(..)));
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
                if let Some(r) = self.search_r {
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
                let acts = self.actions();
                if let Some(r) = self.bar.toggle_menu(&self.text, &acts, (self.w, self.h)) {
                    cx.mark_area(self.id, inflate(r, 14.0));
                }
                if self.bar.menu_open() {
                    self.back.push(Layer::Menu);
                } else {
                    self.back.remove(Layer::Menu);
                }
            }
            Hit::MoreRow(i) => {
                let acts = self.actions();
                let chosen = self.bar.menu_action(&acts, i as usize);
                self.close_menu(cx);
                if let Some(a) = chosen {
                    self.press(cx, a, x);
                }
            }
            Hit::Sensors(_) => {
                self.all_sensors = !self.all_sensors;
                self.rebuild();
                self.layout();
                cx.mark_area(self.id, self.body());
            }
            Hit::Line(n, k) => {
                let hit = self.cards.get(n as usize).and_then(|c| overview::proc_lines(c).nth(k as usize)).map(|(_, p, s)| (p, s));
                if let Some((pid, start)) = hit {
                    self.open_process(cx, pid, start);
                }
            }
            Hit::Col(i) => {
                let col = self.lay.cols[i as usize].0;
                self.sort = self.sort.press(col);
                self.save_prefs();
                self.rebuild_rows();
                self.layout();
                cx.mark_area(self.id, self.body());
            }
            Hit::Row(i) => {
                let p = self.rows.get(i as usize).and_then(|r| self.snap.as_ref().map(|s| (s.processes[r.0].pid, s.processes[r.0].start)));
                if let Some((pid, start)) = p {
                    self.open_process(cx, pid, start);
                }
            }
            Hit::Back => self.pane_back(cx),
            Hit::End => self.ask_end(cx, Sig::Term),
            Hit::Force => self.ask_end(cx, Sig::Kill),
            Hit::DlgOk => self.answer(cx, true),
            Hit::DlgCancel => self.answer(cx, false),
            Hit::Spark(..) | Hit::Modal => {}
        }
    }

    // ---------- Painting ----------

    fn paint_all(&mut self, cv: &mut Canvas) {
        if self.w < 1.0 {
            return;
        }
        let th = theme::current();
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        let body = self.body();
        if cv.visible(body.0, body.1, body.2, body.3) {
            match self.view {
                View::Overview => self.paint_overview(cv),
                View::Processes => self.paint_processes(cv),
            }
        }
        self.paint_bar(cv);
        // The More menu, the toast and the dialog are over everything.
        if self.bar.menu_open() {
            let acts = self.actions();
            let fx = &self.fx;
            self.bar.paint_menu(cv, &mut self.text, &acts, |i| fx.get(Hit::MoreRow(i as u8)));
        }
        self.toast.paint(cv, &mut self.text);
        if let Some(a) = &self.ask {
            let hv = [self.fx.get(Hit::DlgCancel), self.fx.get(Hit::DlgOk)];
            a.dialog.paint(cv, &mut self.text, (0.0, 0.0, self.w, self.h), hv);
        }
    }

    fn paint_bar(&mut self, cv: &mut Canvas) {
        if !cv.visible(0.0, 0.0, self.w, BAR) {
            return;
        }
        let th = theme::current();
        fill_rect(cv, 0.0, 0.0, self.w, BAR, th.color("palette.panel"));
        fill_rect(cv, 0.0, BAR - 1.0, self.w, 1.0, th.color("control.separator"));
        let tabs = self.tabs();
        let sel = if self.view == View::Overview { 0 } else { 1 };
        let fx = &self.fx;
        tabs::paint(cv, &mut self.text, self.tabs_r, &tabs, sel, self.tab_labels, |i| fx.get(Hit::Tab(i as u8)));
        if let Some(r) = self.search_r {
            // Cut to the pill: a long placeholder stays out of the buttons beside it.
            let (text, search) = (&mut self.text, &self.search);
            clipped(cv, r, |cv| {
                field::search_bar(cv, text, r, search, i18n::t("plugin.monitor.search"), fx.get(Hit::Search), fx.get(Hit::SearchClear));
            });
        }
        let acts = self.actions();
        self.bar.paint(cv, &mut self.text, &acts, |h| fx.get(h), fx.get(Hit::More));
    }

    fn paint_overview(&mut self, cv: &mut Canvas) {
        let body = self.body();
        let off = self.ov_scroll.offset();
        let th = theme::current();
        if self.snap.is_none() {
            let a = feedback::spinner_angle(self.started.elapsed());
            feedback::spinner(cv, self.w / 2.0, body.1 + 40.0 + 11.0, 22.0, a, th.color("palette.muted"));
            return;
        }
        let lk = overview::Look::read();
        let (cards, series, text, fx, spark, loc) = (&self.cards, &self.series, &mut self.text, &self.fx, self.spark, self.loc);
        clipped(cv, body, |cv| {
            cv.shifted(0.0, body.1 - off, |cv| {
                for (n, c) in cards.iter().enumerate() {
                    let cross = spark.filter(|(i, _, _)| *i == n).map(|(_, k, j)| (k, j));
                    overview::paint(cv, text, c, series, &lk, |k| fx.get(Hit::Line(n as u8, k as u8)), fx.get(Hit::Sensors(n as u8)), cross);
                }
                if let Some((n, k, j)) = spark {
                    if let Some(c) = cards.get(n) {
                        overview::paint_tip(cv, text, c, series, k, j, loc);
                    }
                }
            });
        });
        self.ov_scroll.paint_bar(cv, body);
    }

    fn tick_marks(&mut self, cx: &mut Cx<Self>) {
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            self.mark_hit(cx, h);
        }
        if self.ov_scroll.running() && self.view == View::Overview {
            cx.mark_area(self.id, self.body());
        }
        if self.view == View::Processes {
            self.tick_list(cx);
        }
    }
}

impl Monitor {
    /// The top bar's window menu: the two views, then the bar's actions.
    fn menu_list(&self) -> Vec<(Hit, lite_ui::chrome::MenuEntry)> {
        let shown = if self.view == View::Overview { 0 } else { 1 };
        let mut v = lite_ui::chrome::from_tabs(&self.tabs(), shown, |i| Hit::Tab(i as u8));
        v.extend(lite_ui::chrome::from_actions(&self.actions()));
        use lite_ui::chrome::{Spot, Title};
        lite_ui::chrome::arrange(v, |h| match h {
            Hit::Refresh => Spot::new(Title::View).keys("F5").line(),
            _ => Spot::new(Title::View),
        })
    }
}

impl App for Monitor {
    fn window_menu(&self, _id: Id) -> Vec<lite_ui::chrome::MenuEntry> {
        lite_ui::chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        if let Some(hit) = lite_ui::chrome::pick(self.menu_list(), action) {
            self.press(cx, hit, 0.0);
            cx.mark(self.id);
        }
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
        self.bar.close_menu();
        self.back.remove(Layer::Menu);
        self.layout();
    }

    /// `show` (a second start, the widget) and `refresh`: read again now.
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if msg == "refresh" || msg == "show" {
            self.refresh_now();
            cx.mark(self.id);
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
                self.set_spark(cx, None);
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
                if self.bar.menu_open() && !self.bar.menu_contains(x, y) {
                    self.close_menu(cx);
                    return;
                }
                match self.hit_at(x, y) {
                    Some(Hit::Modal) => {}
                    Some(h) => self.press(cx, h, x),
                    None if y < BAR => {
                        self.focus_search(cx, false);
                        cx.begin_move(id);
                    }
                    None => self.focus_search(cx, false),
                }
            }
            Pointer::Scroll { dy } => {
                if self.ask.is_some() || self.bar.menu_open() {
                    return;
                }
                let (x, y) = self.pointer;
                match self.view {
                    View::Overview => {
                        if inside(self.body(), x, y) && self.ov_scroll.by(dy) {
                            self.set_spark(cx, None);
                            cx.mark_area(id, self.body());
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
                    if let Some(r) = self.search_r {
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
                    if !self.search.is_empty() {
                        self.search.set("");
                        self.search_changed(cx);
                    } else if let Some(r) = self.search_r {
                        cx.mark_area(self.id, inflate(r, 2.0));
                    }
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
            let body = self.body();
            cx.mark_area(self.id, (self.w / 2.0 - 14.0, body.1 + 37.0, 28.0, 28.0));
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
    theme::register(KEYS);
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
        let id = cx.open_window(WindowSpec { app_id: APP, title, size: (860, 600), min_size: (320, 400) });
        cx.set_window_controls(id, Some(BAR / 2.0));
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
            cards: Vec::new(),
            ov_h: 0.0,
            ov_scroll: Scroll::default(),
            series: std::array::from_fn(|_| Series::new(chart::SLOTS)),
            all_sensors: false,
            spark: None,
            rows: Vec::new(),
            list_scroll: Scroll::default(),
            detail_scroll: Scroll::default(),
            selected: None,
            panes: PaneStack::new(&[Pane::List, Pane::Detail]),
            kv: KeyValue::default(),
            lay: list::Lay::default(),
            empty: Empty::default(),
            tabs_r: (0.0, 0.0, 0.0, 0.0),
            tab_labels: true,
            search_r: None,
            bar: Toolbar::new(Align::End),
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
            back: BackStack::new(),
            ask: None,
            toast: Toast::default(),
        }
    });
}
