//! lite-calendar: events in calendars with colours, recurring and multi-day
//! events, reminders, ICS import and export, CalDAV accounts.
//!
//! Ported from LiteAura's Calendar plugin: the same logic (the crate
//! lite-calendar-core, detached from the plugin), the same SQLite tables and the
//! same translations (`i18n/`, read with `lite_ui::i18n`). The top (`lite_ui::top`) has
//! the four pages, the search, Today and Calendars under More, and New event; each page
//! has its dates as a large title with Previous and Next beside it ([`views`]).
//!
//! - **Month**: the days, a dot under those with events, and beside them the coming
//!   days from the chosen one. An event dropped on a day moves there. In a narrow window
//!   (640 px and under) the coming days are a pane that slides over the month, with Back.
//! - **Week** and **Day**: a time grid (44 px an hour, opened at 07:00) under an
//!   all-day strip; overlapping events side by side and a red line at the
//!   current time. Week shows three days under 620 px. Events move by dragging,
//!   their bottom edge resizes them, a click on a free slot adds a one-hour
//!   event there.
//! - **Agenda**: the coming days, 60 at a time.
//! - A **search** shows what it found in every page's place, from a year ago to two years
//!   ahead, a series once.
//!
//! The event editor, the Calendars panel and the CalDAV account form are modals
//! ([`editor`], [`panel`]). Reminders fire with the window closed: the process
//! stays, without a window, while a reminder is ahead, and shows each due one
//! as a small card at the top right of the screen ([`remind`]); the desktop
//! widget's process starts it when it is not running ([`widget`]).
//!
//! Keyboard: Ctrl+N new event, Ctrl+F search, T today, Left/Right previous/next, 1 to 4 the
//! views, Page Up/Down scroll, Esc closes what is open.

mod editor;
mod mcp;
mod icons;
mod model;
mod panel;
mod remind;
mod sync;
mod views;
mod widget;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, NaiveDate};

use lite_calendar_core::caldav::{self, Account};
use lite_calendar_core::store::{self, Calendar, Patch, RangeQuery, Scope};
use lite_calendar_core::{transfer, MIGRATIONS};
use lite_compat::Db;
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::canvas::fill_rect;
use lite_ui::compact::Action;
use lite_ui::datepicker::{Date, DatePicker, Part};
use lite_ui::dialog::{Confirm, DialogEvent, Prompt};
use lite_ui::feedback::Toast;
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::filechooser::{Event as ChooserEvent, FileChooser, Filter as FileFilter, Options};
use lite_ui::geom::inflate;
use lite_ui::menu::Menu;
use lite_ui::panes::{self, Frame, PaneStack};
use lite_ui::parts::{self, PageTitle};
use lite_ui::scroll::Scroll;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::{chrome, i18n, inside, keys, theme, Canvas, Key, Text, R};

use editor::Editor;
use model::Item;
use panel::{AccountForm, Panel};

pub const APP: &str = "lite-calendar";
/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";

/// The app's own tones.
const OWN: Tint = Tint::new(262.0, 0.07);
/// From the edges of a page to its title and its days.
pub const PAD: f32 = 30.0;
pub const TITLE_TOP: f32 = parts::DETAILS_TOP;
/// How many of the coming days stand beside the month.
pub const SIDE_DAYS: i64 = 30;
const SIDE_PAD: f32 = 16.0;
/// How far a search looks, in days.
const FIND_BACK: i64 = 366;
const FIND_AHEAD: i64 = 731;
/// Week shows three days in a window narrower than this.
const NARROW_WEEK: f32 = 620.0;
const AGENDA_STEP: i64 = 60;
const DRAG_THRESHOLD: f32 = 5.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum View {
    Month,
    Week,
    Day,
    Agenda,
}

impl View {
    const ALL: [View; 4] = [View::Month, View::Week, View::Day, View::Agenda];

    fn key(self) -> &'static str {
        match self {
            View::Month => "plugin.calendar.view.month",
            View::Week => "plugin.calendar.view.week",
            View::Day => "plugin.calendar.view.day",
            View::Agenda => "plugin.calendar.view.agenda",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            View::Month => "ui/calendar",
            View::Week => "ui/list",
            View::Day => "ui/sun",
            View::Agenda => "ui/align-justify",
        }
    }

    fn name(self) -> &'static str {
        match self {
            View::Month => "month",
            View::Week => "week",
            View::Day => "day",
            View::Agenda => "agenda",
        }
    }

    fn parse(s: &str) -> Option<View> {
        View::ALL.into_iter().find(|v| v.name() == s.trim())
    }
}

/// The panes of the month view while narrow: the month, the day's events over it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Month,
    Day,
}

/// What the pointer is on.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Tab(u8),
    NewEvent,
    Prev,
    Next,
    Today,
    Calendars,
    Search,
    SearchClear,
    More,
    MoreRow(u8),
    Back,
    /// A day of the month grid.
    Cell(u16),
    /// An event of the coming days or of the agenda, and its Delete button.
    Row(u16),
    RowDelete(u16),
    /// A day heading of the time grid.
    DayHead(u8),
    /// A bar of the all-day strip, and the strip itself (a double click adds).
    Bar(u16),
    Strip,
    /// An event block of the time grid, and its bottom edge.
    Seg(u16),
    SegEdge(u16),
    /// A free part of a time grid column.
    Col(u8),
    AgendaMore,
    /// A veil that takes the clicks hitting nothing over it.
    Modal,
    /// A part of the open layer (editor, panel, dialog).
    L(LHit),
    Menu(u16),
    Pick(Part),
}

/// The parts of the layers over the window.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum LHit {
    Close,
    /// A text field.
    Field(u8),
    /// A select (opens a menu).
    Select(u8),
    /// A date or time button (opens a picker or a menu).
    Date(u8),
    Toggle(u8),
    Chip(u8),
    ChipX(u8),
    /// The footer's and dialogs' buttons.
    Button(u8),
    /// A row of the Calendars panel and one of its parts.
    Row(u16, u8),
    /// A colour swatch of a calendar row: (row, colour).
    Color(u16, u8),
    /// A radio choice.
    Choice(u8),
    /// A press anywhere else on the card (blurs the fields).
    Card,
}

/// A press on an event that becomes a drag once the pointer moves.
#[derive(Clone, Debug)]
pub struct Drag {
    pub hit: Hit,
    pub item: usize,
    pub start: (f32, f32),
    pub active: bool,
    /// Minutes between the event's start and the press (time grid moves).
    pub grab: f32,
    /// The day the press was on.
    pub from: NaiveDate,
    /// Where the event would go now.
    pub patch: Option<Patch>,
    /// The month cell under the pointer.
    pub over: Option<usize>,
    pub pointer: (f32, f32),
    /// The moved block's time, written again into the same buffer.
    pub label: String,
}

/// What a menu popup sets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuFor {
    Editor(u8),
    Account,
    PickCalendar,
}

/// What a date popup sets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DateFor {
    Editor(u8),
}

pub enum Popup {
    Menu(MenuFor, Menu),
    Date(DateFor, DatePicker),
}

/// What a confirmation does when accepted.
#[derive(Clone, Debug)]
pub enum Confirmed {
    DeleteEvent(Box<Item>),
    DeleteCalendar(String),
    RemoveAccount(String),
}

/// What a prompt's answer is for.
#[derive(Clone, Debug)]
pub enum Asked {
    NewCalendar,
    Rename(String),
}

/// What the open file chooser is for.
#[derive(Clone, Debug)]
pub enum ChooseFor {
    Import,
    ExportEvent(String),
    ExportCalendar(String),
}

/// The recurring-event question: which occurrences a change applies to.
pub struct ScopeAsk {
    pub item: Box<Item>,
    /// `None`: a delete.
    pub patch: Option<Patch>,
    pub choice: usize,
}

/// Choosing the calendar an import goes to.
pub struct PickCal {
    pub text: String,
    pub ids: Vec<String>,
    pub choice: usize,
}

/// What lies over the window, newest last; only the top one takes input.
pub enum Layer {
    Editor(Box<Editor>),
    Panel(Box<Panel>),
    Account(Box<AccountForm>),
    Scope(ScopeAsk),
    Pick(PickCal),
    Prompt(Prompt, Asked),
    Confirm(Confirm, Confirmed),
}

pub struct Cal {
    /// The window; `None` while the process waits for reminders without it.
    id: Option<Id>,
    w: f32,
    h: f32,
    pub text: Text,
    pub db: Db,
    view: View,
    selected: NaiveDate,
    today: NaiveDate,
    /// The first day of the week (0 Sunday, 1 Monday).
    pub ws: usize,
    items: Vec<Item>,
    pub calendars: Vec<Calendar>,
    pub accounts: Vec<Account>,
    loaded: (NaiveDate, NaiveDate),
    agenda_days: i64,
    top: Top<Hit>,
    pub title: PageTitle,
    /// The title in words, for the bar of a scrolled page.
    title_text: String,
    search: TextField,
    panes: PaneStack<Pane>,
    /// Whether the top was a bar when it was painted last.
    was_barred: bool,
    month: views::MonthLay,
    detail: views::ListLay,
    agenda: views::ListLay,
    grid: views::GridLay,
    /// The month, the agenda and what a search found.
    scroll: Scroll,
    /// The coming days.
    detail_scroll: Scroll,
    /// The time grid's hours.
    grid_scroll: Scroll,
    grid_scrolled: bool,
    layers: Vec<Layer>,
    /// The file chooser, while it is open (over everything but the toast).
    chooser: Option<(FileChooser, ChooseFor)>,
    popup: Option<Popup>,
    drag: Option<Drag>,
    hits: Vec<(R, Hit)>,
    fx: Fades<Hit>,
    fx_running: bool,
    pointer: (f32, f32),
    /// The last click, for double clicks: when, where, on what.
    last_click: Option<(Instant, Hit)>,
    toast: Toast,
    /// An event to show once the window has its size (`open <id> <date>`).
    open_later: Option<(String, Option<NaiveDate>)>,
    /// A file to import once the window has its size.
    import_later: Option<PathBuf>,
    next_minute: Instant,
    scratch: Vec<usize>,
    /// Hits of what lies under the top layer or pane, thrown away (kept to reuse).
    spare_hits: Vec<(R, Hit)>,
    remind: remind::Reminders,
    pub sync: sync::Syncer,
}

/// Tells the desktop widget process the data changed (nothing is sent when it is
/// not running).
fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

pub fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// `~/Documents`, or the home folder when it has none: where ICS files go and
/// are looked for (LiteAura saves them to Documents too).
pub fn documents_dir() -> std::path::PathBuf {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_else(|| "/".into());
    let docs = home.join("Documents");
    if docs.is_dir() {
        docs
    } else {
        home
    }
}

/// A file's change time in the file chooser, in local time.
fn file_date(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0).map(|d| d.with_timezone(&Local).format("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// The iCalendar type of the file chooser.
fn ics_filter() -> FileFilter {
    FileFilter::new("iCalendar", &["ics", "ical", "ifb"])
}

fn window_spec() -> WindowSpec {
    WindowSpec { app_id: APP, title: i18n::t("plugin.calendar.app").to_string(), size: (900, 600), min_size: (340, 420) }
}

pub fn picker_title(month: Date) -> String {
    format!("{} {}", model::month_name(month.month), month.year)
}

pub fn to_date(d: NaiveDate) -> Date {
    Date { year: d.year(), month: d.month(), day: d.day() }
}

fn from_date(d: Date) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(d.year, d.month, d.day)
}

/// The view is kept between runs (LiteAura keeps it in `localStorage`).
fn state_path() -> std::path::PathBuf {
    lite_core::paths::data_dir("calendar").join("view")
}

fn saved_view() -> View {
    std::fs::read_to_string(state_path()).ok().and_then(|s| View::parse(&s)).unwrap_or(View::Month)
}

fn save_view(v: View) {
    let _ = std::fs::write(state_path(), v.name());
}

type Pages = [(Hit, &'static str, &'static str); 4];

fn pages() -> Pages {
    std::array::from_fn(|i| (Hit::Tab(i as u8), i18n::t(View::ALL[i].key()), View::ALL[i].icon()))
}

impl Cal {
    // ---------- Data ----------

    pub fn fail(&mut self, key: &str, e: impl std::fmt::Display) {
        let msg = e.to_string();
        let msg = if msg.trim().is_empty() { i18n::t(key).to_string() } else { msg };
        self.show_toast(msg, true);
    }

    pub fn show_toast(&mut self, msg: String, error: bool) {
        self.toast.show(msg, error);
        if self.w > 0.0 {
            self.toast.place(&self.text, self.w, self.h);
        }
    }

    pub fn load_calendars(&mut self) {
        match store::list_calendars(&self.db, USER) {
            Ok(c) => self.calendars = c,
            Err(e) => eprintln!("{APP}: calendars: {e}"),
        }
        self.accounts = caldav::list_accounts(&self.db, USER).unwrap_or_default();
    }

    /// Whether a search has something to look for.
    pub fn finding(&self) -> bool {
        !self.search.text().trim().is_empty()
    }

    /// Whether the page is a list (the agenda, what a search found).
    pub fn lists(&self) -> bool {
        self.view == View::Agenda || self.finding()
    }

    /// The days to read: more than [`Cal::view_range`] where the coming days stand
    /// beside the month.
    fn data_range(&self) -> (NaiveDate, NaiveDate) {
        if self.finding() {
            return (model::add_days(self.today, -FIND_BACK), model::add_days(self.today, FIND_AHEAD));
        }
        let (from, to) = self.view_range();
        (from, if self.view == View::Month { model::add_days(to, SIDE_DAYS) } else { to })
    }

    /// The days the view covers.
    fn view_range(&self) -> (NaiveDate, NaiveDate) {
        match self.view {
            View::Month => {
                let g = model::month_grid(self.selected.year(), self.selected.month(), self.ws);
                (g.first().copied().unwrap_or(self.selected), g.last().copied().unwrap_or(self.selected))
            }
            View::Week => {
                let (from, n) = self.week_span();
                (from, model::add_days(from, n - 1))
            }
            View::Day => (self.selected, self.selected),
            View::Agenda => (self.selected, model::add_days(self.selected, self.agenda_days - 1)),
        }
    }

    /// The first day and the number of days the week view shows.
    fn week_span(&self) -> (NaiveDate, i64) {
        if self.w > 0.0 && self.w < NARROW_WEEK {
            (self.selected, 3)
        } else {
            (model::start_of_week(self.selected, self.ws), 7)
        }
    }

    /// Reads what the view shows again and lays it out.
    pub fn load(&mut self) {
        let (from, to) = self.data_range();
        self.load_calendars();
        let search = self.finding().then(|| self.search.text().trim().to_string());
        let q = RangeQuery { from: model::iso(from), to: model::iso(to), limit: 5000, search, ..Default::default() };
        match store::occurrences(&self.db, USER, &q) {
            Ok(occ) => {
                let cals = &self.calendars;
                self.items = occ.iter().filter_map(|o| Item::from_occurrence(o, cals)).collect();
                self.items.sort_by(model::cmp_items);
                if self.finding() {
                    self.items = model::found(std::mem::take(&mut self.items), self.today);
                }
                self.loaded = (from, to);
            }
            Err(e) => self.fail("plugin.calendar.toast.loadFailed", e),
        }
        self.relayout();
    }

    /// The data changed here: read it again, tell the widgets, plan reminders.
    pub fn changed(&mut self, cx: &mut Cx<Self>) {
        self.load();
        notify_widgets();
        self.remind.plan(&self.db);
        self.layout_layers();
        self.mark_all(cx);
    }

    pub fn mark_all(&self, cx: &mut Cx<Self>) {
        if let Some(id) = self.id {
            cx.mark(id);
        }
    }

    fn mark_area(&self, cx: &mut Cx<Self>, r: R) {
        if let Some(id) = self.id {
            cx.mark_area(id, r);
        }
    }

    pub fn calendar(&self, id: &str) -> Option<&Calendar> {
        self.calendars.iter().find(|c| c.id == id)
    }

    pub fn writable(&self) -> Vec<Calendar> {
        self.calendars.iter().filter(|c| !c.read_only).cloned().collect()
    }

    // ---------- Navigation ----------

    fn select(&mut self, cx: &mut Cx<Self>, date: NaiveDate, open: bool) {
        let before = self.data_range();
        self.selected = date;
        self.detail_scroll.reset();
        if self.data_range() != before {
            self.load();
        } else {
            self.relayout();
        }
        if open && self.view == View::Month && self.panes.is_stacked() {
            self.panes.show(Pane::Day);
            self.layout_top();
        }
        self.mark_all(cx);
    }

    fn step(&mut self, cx: &mut Cx<Self>, delta: i32) {
        let d = self.selected;
        self.selected = match self.view {
            View::Month => {
                let m0 = d.year() * 12 + d.month0() as i32 + delta;
                let (y, m) = (m0.div_euclid(12), m0.rem_euclid(12) as u32 + 1);
                NaiveDate::from_ymd_opt(y, m, d.day().min(model::days_in_month(y, m))).unwrap_or(d)
            }
            View::Week => model::add_days(d, delta as i64 * self.week_span().1),
            View::Day => model::add_days(d, delta as i64),
            View::Agenda => model::add_days(d, delta as i64 * 30),
        };
        if self.view == View::Month && self.panes.is_stacked() {
            self.panes.reset();
        }
        self.scroll.reset();
        self.detail_scroll.reset();
        self.load();
        self.layout_top();
        self.mark_all(cx);
    }

    fn goto_today(&mut self, cx: &mut Cx<Self>) {
        self.today = today();
        self.selected = self.today;
        self.grid_scrolled = false;
        self.scroll.reset();
        self.detail_scroll.reset();
        self.load();
        self.mark_all(cx);
    }

    fn set_view(&mut self, cx: &mut Cx<Self>, v: View) {
        if self.search.focused || !self.search.is_empty() {
            self.end_search(cx);
        }
        if v == self.view {
            return;
        }
        self.view = v;
        save_view(v);
        self.agenda_days = AGENDA_STEP;
        self.scroll.reset();
        self.panes.reset();
        self.top.bar.close_menu();
        self.load();
        self.layout_top();
        self.mark_all(cx);
    }

    /// Closes the search: the page is back.
    fn end_search(&mut self, cx: &mut Cx<Self>) {
        let had = self.finding();
        self.search.focused = false;
        self.search.set("");
        if had {
            self.scroll.reset();
            self.load();
        }
        self.layout_top();
        self.mark_all(cx);
    }

    /// The text of the search changed.
    fn searched(&mut self, cx: &mut Cx<Self>) {
        self.scroll.reset();
        self.load();
        self.layout_top();
        self.mark_all(cx);
    }

    /// Shows one event: its day, with the event open (`open <id> [date]`).
    fn show_event(&mut self, cx: &mut Cx<Self>, id: &str, date: Option<NaiveDate>) {
        let when = date.or_else(|| store::get_event(&self.db, USER, id).ok().flatten().and_then(|e| model::parse_date(&e.date)));
        let Some(when) = when else { return };
        self.layers.clear();
        self.popup = None;
        self.selected = when;
        self.search.focused = false;
        self.search.set("");
        self.load();
        self.layout_top();
        if self.view == View::Month && self.panes.is_stacked() {
            self.panes.show(Pane::Day);
            self.panes.settle();
            self.layout_top();
        }
        let found = self.items.iter().find(|i| i.on(when) && (i.event_id == id || i.series_id == id)).cloned();
        if let Some(it) = found {
            self.open_edit(&it);
        }
        self.mark_all(cx);
    }

    // ---------- Changes ----------

    pub fn open_new(&mut self, date: NaiveDate, start: &str, end: &str, all_day: bool) {
        let cals = self.writable();
        let e = Editor::new_event(&self.text, &cals, date, start, end, all_day, self.ws);
        self.layers.push(Layer::Editor(Box::new(e)));
        self.popup = None;
        self.layout_layers();
    }

    pub fn open_edit(&mut self, it: &Item) {
        let cals = self.writable();
        let read_only = self.calendar(&it.calendar_id).is_some_and(|c| c.read_only);
        let e = Editor::edit_event(&self.text, &cals, it, read_only, self.ws);
        self.layers.push(Layer::Editor(Box::new(e)));
        self.popup = None;
        self.layout_layers();
    }

    /// Applies a patch to an occurrence; a recurring one asks the scope first.
    pub fn change_item(&mut self, cx: &mut Cx<Self>, it: &Item, patch: Patch) {
        if it.recurring {
            self.layers.push(Layer::Scope(ScopeAsk { item: Box::new(it.clone()), patch: Some(patch), choice: 0 }));
            self.layout_layers();
            self.mark_all(cx);
            return;
        }
        self.apply_change(cx, it, patch, Scope::All);
    }

    fn apply_change(&mut self, cx: &mut Cx<Self>, it: &Item, patch: Patch, scope: Scope) {
        let occ = model::iso(it.occurrence_date);
        match store::update_event(&self.db, USER, &it.event_id, Some(&occ), scope, &patch) {
            Ok(_) => {
                self.show_toast(i18n::t("plugin.calendar.toast.updated").to_string(), false);
                self.changed(cx);
            }
            Err(e) => {
                self.fail("plugin.calendar.toast.saveFailed", e);
                self.load();
                self.mark_all(cx);
            }
        }
    }

    pub fn create_item(&mut self, cx: &mut Cx<Self>, patch: Patch) {
        let date = patch.date.as_deref().and_then(model::parse_date);
        match store::create_event(&self.db, USER, &patch) {
            Ok(_) => {
                if let Some(d) = date {
                    self.selected = d;
                }
                self.show_toast(i18n::t("plugin.calendar.toast.scheduled").to_string(), false);
                self.changed(cx);
            }
            Err(e) => self.fail("plugin.calendar.toast.saveFailed", e),
        }
    }

    pub fn delete_item(&mut self, cx: &mut Cx<Self>, it: &Item) {
        if it.recurring {
            self.layers.push(Layer::Scope(ScopeAsk { item: Box::new(it.clone()), patch: None, choice: 0 }));
        } else {
            let q = i18n::tf("plugin.calendar.confirm.deleteEvent", &[("title", &it.title)]);
            let c = Confirm::new(q, i18n::t("plugin.calendar.detail.delete"), i18n::t("plugin.calendar.dialog.cancel"), true);
            self.layers.push(Layer::Confirm(c, Confirmed::DeleteEvent(Box::new(it.clone()))));
        }
        self.layout_layers();
        self.mark_all(cx);
    }

    fn apply_delete(&mut self, cx: &mut Cx<Self>, it: &Item, scope: Scope) {
        let occ = model::iso(it.occurrence_date);
        match store::delete_event(&self.db, USER, &it.event_id, Some(&occ), scope) {
            Ok(_) => {
                self.show_toast(i18n::t("plugin.calendar.toast.deleted").to_string(), false);
                self.changed(cx);
            }
            Err(e) => {
                self.fail("plugin.calendar.toast.deleteFailed", e);
                self.mark_all(cx);
            }
        }
    }

    // ---------- ICS ----------

    /// Opens the file chooser over the window, in `~/Documents`.
    fn choose(&mut self, cx: &mut Cx<Self>, opts: Options, what: ChooseFor) {
        let mut fc = FileChooser::open(opts.start(documents_dir()).dates(file_date));
        fc.layout(&self.text, self.w, self.h);
        self.popup = None;
        self.top.bar.close_menu();
        self.fx.reset();
        self.chooser = Some((fc, what));
        self.mark_all(cx);
    }

    /// Asks for an ICS file to import.
    pub fn ask_import(&mut self, cx: &mut Cx<Self>) {
        let opts = Options::open(false).title(i18n::t("plugin.calendar.import.title")).filter(ics_filter());
        self.choose(cx, opts, ChooseFor::Import);
    }

    /// What the file chooser answered.
    fn chooser_event(&mut self, cx: &mut Cx<Self>, ev: ChooserEvent) {
        match ev {
            ChooserEvent::None => {}
            ChooserEvent::Repaint(Some(r)) => self.mark_area(cx, r),
            ChooserEvent::Repaint(None) => self.mark_all(cx),
            ChooserEvent::Cancel => {
                self.chooser = None;
                self.mark_all(cx);
            }
            ChooserEvent::Chosen(paths) => {
                let Some((_, what)) = self.chooser.take() else { return };
                if let Some(p) = paths.first() {
                    match what {
                        ChooseFor::Import => self.import_from(cx, p, false),
                        _ => self.export_to(p, &what),
                    }
                }
                self.mark_all(cx);
            }
        }
    }

    /// Asks where to save an event's or a calendar's ICS file.
    pub fn ask_export(&mut self, cx: &mut Cx<Self>, what: ChooseFor) {
        let (ev, cal, title) = match &what {
            ChooseFor::ExportEvent(id) => (Some(id.as_str()), None, "plugin.calendar.dialog.export"),
            ChooseFor::ExportCalendar(id) => (None, Some(id.as_str()), "plugin.calendar.calendars.export"),
            ChooseFor::Import => return,
        };
        match transfer::export_text(&self.db, USER, ev, cal) {
            Ok((name, _, _)) => self.choose(cx, Options::save(&name).title(i18n::t(title)).filter(ics_filter()), what),
            Err(e) => self.fail("plugin.calendar.toast.exportFailed", e),
        }
    }

    fn export_to(&mut self, path: &Path, what: &ChooseFor) {
        let (ev, cal) = match what {
            ChooseFor::ExportEvent(id) => (Some(id.as_str()), None),
            ChooseFor::ExportCalendar(id) => (None, Some(id.as_str())),
            ChooseFor::Import => return,
        };
        let res = transfer::export_text(&self.db, USER, ev, cal).map_err(|e| e.to_string()).and_then(|(_, ics, _)| std::fs::write(path, ics).map_err(|e| e.to_string()));
        match res {
            Ok(()) => {
                let shown = path.to_string_lossy().into_owned();
                self.show_toast(i18n::tf("plugin.calendar.toast.exported", &[("path", &shown)]), false);
            }
            Err(e) => self.fail("plugin.calendar.toast.exportFailed", e),
        }
    }

    /// Reads an ICS file and asks for the calendar when there is a choice, or
    /// always (`ask`): a file opened from Files adds nothing by itself.
    fn import_from(&mut self, cx: &mut Cx<Self>, path: &Path, ask: bool) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => return self.fail("plugin.calendar.import.failed", e),
        };
        self.load_calendars();
        let list = self.writable();
        if list.len() <= 1 && !(ask && !list.is_empty()) {
            let id = list.first().map(|c| c.id.clone()).unwrap_or_default();
            return self.import_text(cx, &text, &id);
        }
        let choice = list.iter().position(|c| c.is_default).unwrap_or(0);
        self.layers.push(Layer::Pick(PickCal { text, ids: list.into_iter().map(|c| c.id).collect(), choice }));
        self.layout_layers();
    }

    fn import_text(&mut self, cx: &mut Cx<Self>, text: &str, calendar_id: &str) {
        match transfer::import_text(&self.db, USER, text, Some(calendar_id)) {
            Ok(done) => {
                let msg = i18n::tf("plugin.calendar.import.done", &[("created", &done.created.to_string()), ("updated", &done.updated.to_string())]);
                self.show_toast(msg, false);
                self.changed(cx);
            }
            Err(e) => self.fail("plugin.calendar.import.failed", e),
        }
    }

    // ---------- Layout ----------

    fn layout(&mut self) {
        if self.w <= 0.0 {
            return;
        }
        self.relayout();
        self.layout_top();
        self.layout_layers();
        if self.toast.shown() {
            self.toast.place(&self.text, self.w, self.h);
        }
    }

    /// Whether the coming days cover the month (a narrow window), with Back.
    fn over(&self) -> bool {
        self.view == View::Month && !self.finding() && self.panes.is_stacked() && self.panes.top() == Pane::Day
    }

    /// What the top of the window has.
    fn fill<'a>(&self, pages: &'a Pages) -> Fill<'a, Hit> {
        Fill {
            pages,
            page: View::ALL.iter().position(|v| *v == self.view).unwrap_or(0),
            back: self.over().then(|| (Hit::Back, i18n::t("common.back"))),
            search: Some((Hit::Search, i18n::t("lite.calendar.search"))),
            searching: self.search.focused || !self.search.is_empty(),
            actions: vec![
                Action::named(Hit::Today, "ui/history", i18n::t("plugin.calendar.toolbar.today")).in_menu(),
                Action::named(Hit::Calendars, "ui/layers", i18n::t("plugin.calendar.calendars.title")).in_menu(),
            ],
            settings: None,
            new: Some((Hit::NewEvent, "ui/plus", i18n::t("plugin.calendar.toolbar.newEvent"))),
        }
    }

    fn layout_top(&mut self) {
        if self.w <= 0.0 {
            return;
        }
        let pages = pages();
        let fill = self.fill(&pages);
        self.top.layout(&self.text, self.w, &fill);
    }

    /// Whether the page is scrolled so far that the top is a bar.
    fn barred(&self) -> bool {
        (self.lists() || self.view == View::Month && !self.over()) && top::scrolled(self.scroll.offset())
    }

    /// The page's title: the dates shown, and the year after it.
    fn layout_title(&mut self) {
        let d = self.selected;
        let month = |d: NaiveDate| model::mid_sentence(model::month_name(d.month()));
        // Two months do not fit beside the buttons of a narrow window.
        let short = |d: NaiveDate| if self.w <= chrome::NARROW { month(d).chars().take(3).collect() } else { month(d) };
        let mut year = d.year().to_string();
        let title = if self.finding() {
            year.clear();
            i18n::tp("plugin.calendar.count.events", self.items.len() as i64, &[])
        } else {
            match self.view {
                View::Month => model::month_name(d.month()).to_string(),
                View::Day => format!("{} {}", model::day_name(d), month(d)),
                View::Week | View::Agenda => {
                    let (a, b) = self.view_range();
                    year = b.year().to_string();
                    if (a.month(), a.year()) == (b.month(), b.year()) {
                        format!("{}–{} {}", a.day(), b.day(), month(a))
                    } else if a.year() == b.year() || self.w <= chrome::NARROW {
                        format!("{} {} – {} {}", a.day(), short(a), b.day(), short(b))
                    } else {
                        format!("{} {} {} – {} {}", a.day(), short(a), a.year(), b.day(), short(b))
                    }
                }
            }
        };
        let buttons = if self.finding() { 0 } else { 2 };
        self.title.layout(&self.text, (PAD, TITLE_TOP, self.main_w() - 2.0 * PAD), parts::title_size(self.w), &title, &year, buttons);
        self.title_text = if year.is_empty() { title } else { format!("{title} {year}") };
    }

    /// Width of the page: the month leaves room for the coming days beside it.
    pub fn main_w(&self) -> f32 {
        if self.view == View::Month && !self.finding() && !self.panes.is_stacked() {
            views::month_w(self.w)
        } else {
            self.w
        }
    }

    /// Where the coming days are: their columns, from their top to the window's foot.
    pub fn side_list(&self) -> R {
        let (x, pad) = if self.panes.is_stacked() { (0.0, parts::page_pad(self.w)) } else { (self.main_w(), SIDE_PAD) };
        (x + pad, TITLE_TOP, (self.w - x - 2.0 * pad).max(40.0), (self.h - TITLE_TOP).max(0.0))
    }

    /// Where the events of the agenda or of a search are, under the title.
    pub fn page_list(&self) -> R {
        let y = TITLE_TOP + self.title.h + 22.0;
        (PAD, y, (self.w - 2.0 * PAD).max(40.0), (self.h - y).max(0.0))
    }

    fn relayout(&mut self) {
        if self.w <= 0.0 {
            return;
        }
        self.today = today();
        self.layout_title();
        if self.lists() {
            return views::layout_agenda(self);
        }
        match self.view {
            View::Month => views::layout_month(self),
            _ => views::layout_grid(self),
        }
    }

    pub fn layout_layers(&mut self) {
        let (w, h) = (self.w, self.h);
        if w <= 0.0 {
            return;
        }
        let mut layers = std::mem::take(&mut self.layers);
        for l in &mut layers {
            match l {
                Layer::Editor(e) => e.layout(&self.text, (w, h)),
                Layer::Panel(p) => p.layout(&self.text, (w, h), &self.calendars, &self.accounts),
                Layer::Account(a) => a.layout((w, h)),
                Layer::Scope(_) | Layer::Pick(_) => {}
                Layer::Prompt(p, _) => p.layout(&self.text, w, h),
                Layer::Confirm(c, _) => c.layout(&self.text, w, h),
            }
        }
        self.layers = layers;
    }

    // ---------- Painting ----------

    fn paint_window(&mut self, cv: &mut Canvas) {
        if self.w < 1.0 {
            return;
        }
        let th = theme::current();
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        let mut hits = std::mem::take(&mut self.hits);
        hits.clear();
        if self.lists() {
            views::paint_agenda(self, cv, &mut hits);
        } else {
            match self.view {
                View::Month => self.paint_month_view(cv, &mut hits),
                _ => views::paint_grid(self, cv, &mut hits),
            }
        }
        // What scrolled under the top cannot be pressed there.
        for (r, _) in &mut hits {
            let cut = (top::H - r.1).clamp(0.0, r.3);
            r.1 += cut;
            r.3 -= cut;
        }
        self.paint_top(cv, &mut hits);
        views::paint_drag(self, cv);
        if self.layers.is_empty() {
            hits.extend(self.top.bar.menu_rows().map(|(r, i)| (r, Hit::MoreRow(i as u8))));
            let pages = pages();
            let fill = self.fill(&pages);
            let fx = &self.fx;
            self.top.paint_menu(cv, &mut self.text, &fill, |i| fx.get(Hit::MoreRow(i as u8)));
        }
        self.paint_layers(cv, &mut hits);
        self.paint_popup(cv, &mut hits);
        if let Some((fc, _)) = &mut self.chooser {
            fc.paint(cv, &mut self.text);
        }
        if self.toast.shown() {
            self.toast.paint(cv, &mut self.text);
        }
        self.hits = hits;
    }

    fn paint_month_view(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        if !self.panes.is_stacked() {
            views::paint_month(self, cv, hits);
            return views::paint_side(self, cv, hits);
        }
        let area = (0.0, 0.0, self.w, self.h);
        match self.panes.frame(area.2) {
            Frame::Still(Pane::Month) => views::paint_month(self, cv, hits),
            Frame::Still(Pane::Day) => views::paint_side(self, cv, hits),
            Frame::Slide { dx, .. } => {
                let mut scratch = std::mem::take(&mut self.spare_hits);
                scratch.clear();
                views::paint_month(self, cv, &mut scratch);
                panes::edge(cv, area, dx);
                let bg = theme::current().color("palette.panel");
                cv.shifted(dx, 0.0, |cv| {
                    fill_rect(cv, area.0, area.1, area.2, area.3, bg);
                    views::paint_side(self, cv, &mut scratch);
                });
                self.spare_hits = scratch;
            }
        }
    }

    fn paint_top(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let pages = pages();
        let fill = self.fill(&pages);
        hits.extend(self.top.hits().map(|(r, k)| (r, k.unwrap_or(Hit::More))));
        let bar = self.barred();
        self.was_barred = bar;
        let fx = &self.fx;
        self.top.paint(cv, &mut self.text, &fill, Some(Mini { picture: None, title: &self.title_text }), bar, |h| fx.get(h), fx.get(Hit::More));
        if let Some(r) = self.top.field {
            hits.push((r, Hit::Search));
            let p = field::search_bar(cv, &mut self.text, r, &self.search, i18n::t("lite.calendar.search"), fx.get(Hit::Search), fx.get(Hit::SearchClear));
            hits.extend(p.clear.map(|c| (c, Hit::SearchClear)));
        }
    }

    fn paint_layers(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let n = self.layers.len();
        let win = (self.w, self.h);
        let mut scratch = std::mem::take(&mut self.spare_hits);
        scratch.clear();
        let mut layers = std::mem::take(&mut self.layers);
        for (i, l) in layers.iter_mut().enumerate() {
            let top = i + 1 == n;
            let hs: &mut Vec<(R, Hit)> = if top { &mut *hits } else { &mut scratch };
            hs.push(((0.0, 0.0, win.0, win.1), Hit::Modal));
            let fx = &self.fx;
            let hover = |h: LHit| if top { fx.get(Hit::L(h)) } else { 0.0 };
            match l {
                Layer::Editor(e) => e.paint(cv, &mut self.text, win, hs, &hover),
                Layer::Panel(p) => p.paint(cv, &mut self.text, win, hs, &hover, &self.calendars, &self.accounts),
                Layer::Account(a) => a.paint(cv, &mut self.text, win, hs, &hover),
                Layer::Scope(s) => views::paint_scope(cv, &mut self.text, win, s, hs, &hover),
                Layer::Pick(p) => views::paint_pick(cv, &mut self.text, win, p, &self.calendars, hs, &hover),
                Layer::Prompt(p, _) => {
                    hs.push((p.card, Hit::L(LHit::Card)));
                    hs.push((p.field_r, Hit::L(LHit::Field(0))));
                    hs.push((p.cancel_r, Hit::L(LHit::Button(0))));
                    hs.push((p.ok_r, Hit::L(LHit::Button(1))));
                    p.paint(cv, &mut self.text, (0.0, 0.0, win.0, win.1), [hover(LHit::Button(0)), hover(LHit::Button(1))]);
                }
                Layer::Confirm(c, _) => {
                    hs.push((c.card, Hit::L(LHit::Card)));
                    hs.push((c.cancel_r, Hit::L(LHit::Button(0))));
                    hs.push((c.ok_r, Hit::L(LHit::Button(1))));
                    c.paint(cv, &mut self.text, (0.0, 0.0, win.0, win.1), [hover(LHit::Button(0)), hover(LHit::Button(1))]);
                }
            }
        }
        self.layers = layers;
        self.spare_hits = scratch;
    }

    fn paint_popup(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let th = theme::current();
        let fg = th.color("palette.text");
        match &self.popup {
            Some(Popup::Menu(_, m)) => {
                hits.push(((0.0, 0.0, self.w, self.h), Hit::Modal));
                for i in m.first..m.items.len() {
                    if let Some(rr) = m.row_rect(i) {
                        hits.push((rr, Hit::Menu(i as u16)));
                    }
                }
                let fx = &self.fx;
                m.paint(cv, &mut self.text, |i| fx.get(Hit::Menu(i as u16)));
            }
            Some(Popup::Date(_, p)) => {
                hits.push(((0.0, 0.0, self.w, self.h), Hit::Modal));
                for (rr, part) in p.parts() {
                    hits.push((rr, Hit::Pick(part)));
                }
                // The picker's weekday row starts where the app's weeks do.
                let ws = self.ws;
                let names: [&str; 7] = std::array::from_fn(|i| model::weekday_name((ws + i) % 7));
                let fx = &self.fx;
                p.paint(cv, &mut self.text, &names, |part| fx.get(Hit::Pick(part)), |cv, x, y, next| {
                    if next {
                        icons::chevron_right(cv, x, y, 16.0, fg)
                    } else {
                        icons::chevron_left(cv, x, y, 16.0, fg)
                    }
                });
            }
            None => {}
        }
    }

    // ---------- Input ----------

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    pub fn rect_of(&self, h: Hit) -> Option<R> {
        self.hits.iter().rev().find(|(_, k)| *k == h).map(|(r, _)| *r)
    }

    fn mark_hit(&self, cx: &mut Cx<Self>, h: Hit) {
        match h {
            // A layer's part: the card it is on may scroll, repaint the layer.
            Hit::L(_) => self.mark_all(cx),
            // The button lies on its event, which shows as hovered too.
            Hit::RowDelete(n) => self.mark_hit(cx, Hit::Row(n)),
            _ => {
                if let Some(r) = self.rect_of(h) {
                    self.mark_area(cx, inflate(r, 6.0));
                }
            }
        }
    }

    pub fn close_layer(&mut self, cx: &mut Cx<Self>) {
        self.layers.pop();
        self.popup = None;
        self.fx.reset();
        self.mark_all(cx);
    }

    /// Whether a press on `h` may start a drag.
    fn drags(&self, h: Hit) -> bool {
        let row = matches!(h, Hit::Row(_)) && self.view == View::Month && !self.finding() && !self.panes.is_stacked();
        (row || matches!(h, Hit::Seg(_) | Hit::SegEdge(_))) && self.layers.is_empty()
    }

    /// A double click: the same target twice within 400 ms.
    fn double(&mut self, h: Hit) -> bool {
        let now = Instant::now();
        let twice = self.last_click.is_some_and(|(t, k)| k == h && now.duration_since(t) < Duration::from_millis(400));
        self.last_click = if twice { None } else { Some((now, h)) };
        twice
    }

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit, x: f32, y: f32) {
        match hit {
            Hit::Tab(i) => self.set_view(cx, View::ALL[i as usize]),
            Hit::Search => {
                if !self.search.focused {
                    self.search.focused = true;
                    self.panes.reset();
                    self.layout_top();
                }
                if let Some(r) = self.top.field.filter(|_| x > 0.0) {
                    self.search.click(&self.text, field::search_parts(r, !self.search.is_empty()).field, x, 13.5);
                }
                self.mark_all(cx);
            }
            Hit::SearchClear => {
                self.search.set("");
                self.search.focused = true;
                self.searched(cx);
            }
            Hit::NewEvent => {
                let d = self.selected;
                self.open_new(d, "", "", false);
                self.mark_all(cx);
            }
            Hit::Prev => self.step(cx, -1),
            Hit::Next => self.step(cx, 1),
            Hit::Today => self.goto_today(cx),
            Hit::Calendars => self.open_calendars(cx),
            Hit::More => {
                let pages = pages();
                let fill = self.fill(&pages);
                self.top.toggle_menu(&self.text, &fill, (self.w, self.h));
                self.fx.reset();
                self.mark_all(cx);
            }
            Hit::MoreRow(i) => {
                let pages = pages();
                let chosen = self.top.menu_action(&self.fill(&pages), i as usize);
                self.top.bar.close_menu();
                self.fx.reset();
                self.mark_all(cx);
                if let Some(h) = chosen {
                    self.press(cx, h, x, y);
                }
            }
            Hit::Back => {
                self.panes.back();
                self.layout_top();
                self.mark_all(cx);
            }
            Hit::Modal | Hit::Menu(_) | Hit::Pick(_) | Hit::L(_) => {}
            _ => views::press(self, cx, hit, x, y),
        }
    }

    pub fn open_calendars(&mut self, cx: &mut Cx<Self>) {
        self.load_calendars();
        self.layers.push(Layer::Panel(Box::default()));
        self.layout_layers();
        self.mark_all(cx);
    }

    fn close_window(&mut self, cx: &mut Cx<Self>) {
        let Some(id) = self.id.take() else { return };
        self.layers.clear();
        self.popup = None;
        self.drag = None;
        self.top.bar.close_menu();
        self.search = TextField::new("");
        cx.destroy(id);
        self.w = 0.0;
        self.remind.plan(&self.db);
        if !self.remind.keeps_running() && !self.sync.busy() {
            cx.quit();
            return;
        }
        // Waiting for reminders without the window: drop what it held.
        self.text = Text::new();
        self.items = Vec::new();
        self.month = views::MonthLay::default();
        self.detail = views::ListLay::default();
        self.agenda = views::ListLay::default();
        self.grid = views::GridLay::default();
        self.hits = Vec::new();
        self.fx.reset();
    }

    fn open_window(&mut self, cx: &mut Cx<Self>) {
        if self.id.is_none() {
            let id = cx.open_window(window_spec());
            cx.set_window_controls(id, Some(top::CY));
            cx.set_tint(id, Some(OWN));
            self.id = Some(id);
            self.w = 0.0;
            self.today = today();
            self.selected = self.today;
            self.panes.reset();
        }
    }

    fn press_layer(&mut self, cx: &mut Cx<Self>, h: LHit, x: f32, y: f32) {
        let Some(top) = self.layers.last_mut() else { return };
        match top {
            Layer::Editor(_) => editor::press(self, cx, h, x, y),
            Layer::Panel(_) => panel::press_panel(self, cx, h),
            Layer::Account(_) => panel::press_account(self, cx, h, x, y),
            Layer::Scope(s) => match h {
                LHit::Choice(i) => {
                    s.choice = i as usize;
                    self.mark_all(cx);
                }
                LHit::Button(0) | LHit::Close => self.close_layer(cx),
                LHit::Button(_) => {
                    let Some(Layer::Scope(s)) = self.layers.pop() else { return };
                    let scope = [Scope::This, Scope::Following, Scope::All][s.choice.min(2)];
                    match s.patch {
                        Some(p) => self.apply_change(cx, &s.item, p, scope),
                        None => self.apply_delete(cx, &s.item, scope),
                    }
                    self.mark_all(cx);
                }
                _ => {}
            },
            Layer::Pick(p) => match h {
                LHit::Select(_) => {
                    let names: Vec<String> = p.ids.iter().map(|id| self.calendars.iter().find(|c| &c.id == id).map(model::calendar_name).unwrap_or_default().to_string()).collect();
                    let choice = p.choice;
                    if let Some(anchor) = self.rect_of(Hit::L(h)) {
                        self.open_menu_popup(MenuFor::PickCalendar, anchor, &names, Some(choice));
                    }
                    self.mark_all(cx);
                }
                LHit::Button(0) | LHit::Close => self.close_layer(cx),
                LHit::Button(_) => {
                    let Some(Layer::Pick(p)) = self.layers.pop() else { return };
                    let id = p.ids.get(p.choice).cloned().unwrap_or_default();
                    self.import_text(cx, &p.text, &id);
                    self.mark_all(cx);
                }
                _ => {}
            },
            Layer::Prompt(p, _) => {
                let ev = p.press(&self.text, x, y);
                self.prompt_event(cx, ev);
            }
            Layer::Confirm(..) => match h {
                LHit::Button(1) => {
                    let Some(Layer::Confirm(_, what)) = self.layers.pop() else { return };
                    self.confirmed(cx, what);
                }
                LHit::Button(_) => self.close_layer(cx),
                _ => {}
            },
        }
    }

    fn prompt_event(&mut self, cx: &mut Cx<Self>, ev: DialogEvent) {
        match ev {
            DialogEvent::Submit => {
                let Some(Layer::Prompt(p, asked)) = self.layers.pop() else { return };
                self.answered(cx, p.value().trim().to_string(), asked);
                self.mark_all(cx);
            }
            DialogEvent::Cancel => self.close_layer(cx),
            _ => self.mark_all(cx),
        }
    }

    fn answered(&mut self, cx: &mut Cx<Self>, value: String, asked: Asked) {
        if value.is_empty() {
            return;
        }
        match asked {
            Asked::NewCalendar => match store::create_calendar(&self.db, USER, &value, None) {
                Ok(_) => self.changed(cx),
                Err(e) => self.fail("plugin.calendar.toast.saveFailed", e),
            },
            Asked::Rename(id) => match store::update_calendar(&self.db, USER, &id, Some(&value), None, None) {
                Ok(_) => self.changed(cx),
                Err(e) => self.fail("plugin.calendar.toast.saveFailed", e),
            },
        }
        self.layout_layers();
    }

    fn confirmed(&mut self, cx: &mut Cx<Self>, what: Confirmed) {
        match what {
            Confirmed::DeleteEvent(it) => self.apply_delete(cx, &it, Scope::All),
            Confirmed::DeleteCalendar(id) => match store::delete_calendar(&self.db, USER, &id) {
                Ok(_) => self.changed(cx),
                Err(e) => self.fail("plugin.calendar.toast.deleteFailed", e),
            },
            Confirmed::RemoveAccount(id) => match caldav::remove_account(&self.db, USER, &id) {
                Ok(_) => self.changed(cx),
                Err(e) => self.fail("plugin.calendar.toast.deleteFailed", e),
            },
        }
        self.layout_layers();
        self.mark_all(cx);
    }

    fn menu_pick(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(Popup::Menu(kind, _)) = self.popup.take() else { return };
        self.fx.reset();
        match kind {
            MenuFor::Editor(which) => {
                if let Some(Layer::Editor(e)) = self.layers.last_mut() {
                    e.menu_pick(&self.text, which, i);
                }
            }
            MenuFor::Account => {
                if let Some(Layer::Account(a)) = self.layers.last_mut() {
                    a.menu_pick(i);
                }
            }
            MenuFor::PickCalendar => {
                if let Some(Layer::Pick(p)) = self.layers.last_mut() {
                    p.choice = i.min(p.ids.len().saturating_sub(1));
                }
            }
        }
        self.layout_layers();
        self.mark_all(cx);
    }

    fn pick_date(&mut self, cx: &mut Cx<Self>, part: Part) {
        let today = self.today;
        let Some(Popup::Date(which, p)) = &mut self.popup else { return };
        let which = *which;
        let date = match part {
            Part::Prev | Part::Next => {
                p.step(if part == Part::Next { 1 } else { -1 });
                p.title = picker_title(p.month);
                let r = p.rect;
                self.mark_area(cx, inflate(r, 14.0));
                return;
            }
            Part::Day(d) => from_date(d),
            Part::Shortcut(_) => Some(today),
        };
        self.popup = None;
        self.fx.reset();
        if let Some(d) = date {
            let DateFor::Editor(f) = which;
            if let Some(Layer::Editor(e)) = self.layers.last_mut() {
                e.set_date(&self.text, f, d);
            }
        }
        self.layout_layers();
        self.mark_all(cx);
    }

    pub fn open_date_popup(&mut self, which: DateFor, anchor: R, value: NaiveDate) {
        let shortcuts = vec![i18n::t("plugin.calendar.toolbar.today").to_string()];
        let mut p = DatePicker::open(&self.text, Some(to_date(value)), to_date(self.today), anchor, (self.w, self.h), shortcuts);
        p.title = picker_title(p.month);
        // The picker counts from Monday (0), the app from Sunday (0).
        p.first_weekday = ((self.ws + 6) % 7) as u32;
        self.popup = Some(Popup::Date(which, p));
        self.fx.reset();
    }

    pub fn open_menu_popup(&mut self, kind: MenuFor, anchor: R, items: &[String], selected: Option<usize>) {
        self.popup = Some(Popup::Menu(kind, Menu::open(&self.text, items, selected, anchor, (self.w, self.h))));
        self.fx.reset();
    }

    fn key_plain(&mut self, cx: &mut Cx<Self>, k: Key) {
        use keys::code;
        if k.ctrl && !k.alt {
            match k.letter {
                Some('n') => self.press(cx, Hit::NewEvent, 0.0, 0.0),
                Some('f') => self.press(cx, Hit::Search, 0.0, 0.0),
                Some('r') => {
                    self.load();
                    self.mark_all(cx);
                }
                _ => {}
            }
            return;
        }
        if self.search.focused && !self.top.bar.menu_open() {
            if k.code == code::ESC {
                return self.end_search(cx);
            }
            match self.search.key(k) {
                FieldEvent::Changed => self.searched(cx),
                FieldEvent::Ignored if matches!(k.code, code::UP | code::DOWN | code::PAGE_UP | code::PAGE_DOWN) => {}
                _ => return self.mark_area(cx, self.top.area()),
            }
        }
        match k.code {
            code::ESC => {
                if self.top.bar.menu_open() {
                    self.top.bar.close_menu();
                    self.mark_all(cx);
                } else if !self.search.is_empty() {
                    self.end_search(cx);
                } else if self.over() {
                    self.press(cx, Hit::Back, 0.0, 0.0);
                } else {
                    self.close_window(cx);
                }
            }
            code::LEFT => self.step(cx, -1),
            code::RIGHT => self.step(cx, 1),
            code::PAGE_UP => self.scroll_body(cx, -300.0),
            code::PAGE_DOWN => self.scroll_body(cx, 300.0),
            code::UP => self.scroll_body(cx, -44.0),
            code::DOWN => self.scroll_body(cx, 44.0),
            _ => match k.text() {
                Some('t') | Some('T') => self.goto_today(cx),
                Some(c @ '1'..='4') => self.set_view(cx, View::ALL[c as usize - '1' as usize]),
                _ => {}
            },
        }
    }

    fn key_layer(&mut self, cx: &mut Cx<Self>, k: Key) {
        use keys::code;
        let Some(top) = self.layers.last_mut() else { return };
        match top {
            Layer::Editor(_) => editor::key(self, cx, k),
            Layer::Panel(_) => {
                if k.code == code::ESC {
                    self.close_layer(cx);
                }
            }
            Layer::Account(_) => panel::key_account(self, cx, k),
            Layer::Prompt(p, _) => {
                let ev = p.key(k);
                self.prompt_event(cx, ev);
            }
            Layer::Scope(_) | Layer::Pick(_) | Layer::Confirm(..) => match k.code {
                code::ESC => self.close_layer(cx),
                code::ENTER => self.press_layer(cx, LHit::Button(1), 0.0, 0.0),
                _ => {}
            },
        }
    }

    fn scroll_body(&mut self, cx: &mut Cx<Self>, dy: f32) {
        let moved = match self.view {
            _ if self.finding() => self.scroll.by(dy),
            View::Week | View::Day => self.grid_scroll.by(dy),
            View::Month if self.over() || self.pointer.0 >= self.main_w() => self.detail_scroll.by(dy),
            _ => self.scroll.by(dy),
        };
        if moved {
            self.mark_scrolled(cx);
        }
    }

    /// What a scroll moves: the hours, the coming days, or the page. The top is painted
    /// too when its bar comes or goes.
    fn mark_scrolled(&self, cx: &mut Cx<Self>) {
        let Some(id) = self.id else { return };
        if self.barred() != self.was_barred {
            return self.mark_area(cx, (0.0, 0.0, self.w, self.h));
        }
        if !self.lists() && matches!(self.view, View::Week | View::Day) {
            return cx.mark_scroll(id, views::hours_area(self), &self.grid_scroll);
        }
        if !self.over() {
            cx.mark_scroll(id, (0.0, 0.0, self.main_w(), self.h), &self.scroll);
        }
        if !self.lists() {
            cx.mark_scroll(id, views::side_view(self), &self.detail_scroll);
        }
    }

    fn layer_scrolling(&self) -> bool {
        self.layers.last().is_some_and(|l| match l {
            Layer::Editor(e) => e.scroll.running(),
            Layer::Panel(p) => p.scroll.running(),
            Layer::Account(a) => a.scroll.running(),
            _ => false,
        })
    }

    /// The CalDAV thread finished: read what it wrote and say how it went.
    fn sync_done(&mut self, cx: &mut Cx<Self>) {
        for (msg, error) in self.sync.collect() {
            self.show_toast(msg, error);
        }
        self.changed(cx);
        if self.id.is_none() && !self.remind.keeps_running() && !self.sync.busy() && !self.remind.showing() {
            cx.quit();
        }
    }
}

impl Cal {
    /// The top bar's window menu: the four views, then the actions.
    fn menu_list(&self) -> Vec<(Hit, chrome::MenuEntry)> {
        let pages = pages();
        let fill = self.fill(&pages);
        let mut v: Vec<_> = pages.iter().enumerate().map(|(i, (h, name, icon))| (*h, chrome::MenuEntry::section(0, *name, Some(icon), i == fill.page))).collect();
        v.extend(chrome::from_actions(&[
            Action::named(Hit::NewEvent, "ui/plus", i18n::t("plugin.calendar.toolbar.newEvent")),
            Action::named(Hit::Prev, "ui/chevron-left", i18n::t("plugin.calendar.toolbar.previous")),
            Action::named(Hit::Next, "ui/chevron-right", i18n::t("plugin.calendar.toolbar.next")),
            Action::named(Hit::Search, "ui/search", i18n::t("lite.calendar.search")),
        ]));
        v.extend(chrome::from_actions(&fill.actions));
        use chrome::{Spot, Title};
        chrome::arrange(v, |h| match h {
            Hit::NewEvent => Spot::new(Title::File).keys("Ctrl+N"),
            Hit::Calendars => Spot::new(Title::View).line(),
            Hit::Search => Spot::new(Title::Edit).keys("Ctrl+F"),
            Hit::Today => Spot::new(Title::Go).keys("T"),
            Hit::Prev => Spot::new(Title::Go).keys("←"),
            Hit::Next => Spot::new(Title::Go).keys("→"),
            _ => Spot::new(Title::View),
        })
    }
}

impl App for Cal {
    fn window_menu(&self, _id: Id) -> Vec<chrome::MenuEntry> {
        chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        if let Some(hit) = chrome::pick(self.menu_list(), action) {
            self.press(cx, hit, 0.0, 0.0);
            self.mark_all(cx);
        }
    }

    fn targets(&self, id: Id, out: &mut lite_ui::nav::Targets) {
        if Some(id) == self.id {
            out.hits(&self.hits);
        }
    }

    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if Some(id) == self.id {
            self.paint_window(cv);
        } else {
            self.remind.paint(id, cv);
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if Some(id) != self.id {
            self.remind.configured(cx, id, w, h);
            return;
        }
        let narrow_before = self.w > 0.0 && self.w < NARROW_WEEK;
        self.w = w as f32;
        self.h = h as f32;
        self.popup = None;
        self.top.bar.close_menu();
        if self.panes.resize(self.w) {
            self.panes.settle();
        }
        if self.view == View::Week && narrow_before != (self.w < NARROW_WEEK) || self.items.is_empty() {
            self.load();
        }
        self.layout();
        if let Some((fc, _)) = &mut self.chooser {
            fc.layout(&self.text, self.w, self.h);
        }
        if let Some(p) = self.import_later.take() {
            self.import_from(cx, &p, true);
        }
        if let Some((ev, date)) = self.open_later.take() {
            self.show_event(cx, &ev, date);
        }
    }

    /// `show` (a second start), `open <event id> [date]` (a widget, a
    /// reminder), `refresh` (data changed elsewhere), `remind` (the widget
    /// process: a reminder is due) and `synced` (the CalDAV thread is done).
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        let msg = msg.trim();
        if msg == "show" || msg.is_empty() {
            self.open_window(cx);
        } else if let Some(rest) = msg.strip_prefix("open ") {
            let mut parts = rest.split_whitespace();
            let id = parts.next().unwrap_or("").to_string();
            let date = parts.next().and_then(model::parse_date);
            let shown = self.id.is_some() && self.w > 0.0;
            self.open_window(cx);
            if shown {
                self.show_event(cx, &id, date);
            } else {
                self.open_later = Some((id, date));
            }
        } else if let Some(p) = msg.strip_prefix("import ") {
            let shown = self.id.is_some() && self.w > 0.0;
            self.open_window(cx);
            if shown {
                self.import_from(cx, Path::new(p), true);
                self.mark_all(cx);
            } else {
                self.import_later = Some(PathBuf::from(p));
            }
        } else if msg == "refresh" {
            if self.id.is_some() && self.w > 0.0 {
                self.load();
                self.layout_layers();
                self.mark_all(cx);
            }
            self.remind.plan(&self.db);
            // An account added elsewhere (the MCP server) syncs on its interval too.
            if self.sync.wake().is_none() {
                self.sync.start_due(&self.db);
            }
        } else if msg == "remind" {
            self.remind.plan(&self.db);
            self.remind.fire(cx, &self.db);
        } else if msg == "synced" {
            self.sync_done(cx);
        }
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        if Some(id) == self.id {
            self.close_window(cx);
        }
    }

    fn closed(&mut self, cx: &mut Cx<Self>, id: Id) {
        self.remind.closed(id);
        if self.id.is_none() && !self.remind.keeps_running() && !self.sync.busy() && !self.remind.showing() {
            cx.quit();
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if Some(id) != self.id {
            if let Some(open) = self.remind.pointer(cx, id, ev) {
                self.open_window(cx);
                if self.w > 0.0 {
                    self.show_event(cx, &open.0, open.1);
                } else {
                    self.open_later = Some(open);
                }
            }
            if self.id.is_none() && !self.remind.keeps_running() && !self.sync.busy() && !self.remind.showing() {
                cx.quit();
            }
            return;
        }
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.pointer(&self.text, ev, cx.modifiers());
            return self.chooser_event(cx, ev);
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.pointer = (x, y);
                if self.drag.is_some() {
                    views::drag_to(self, cx, x, y);
                    return;
                }
                let h = self.hit_at(x, y).filter(|h| !matches!(h, Hit::Modal | Hit::L(LHit::Card)));
                for k in self.fx.hover(h) {
                    self.mark_hit(cx, k);
                }
                self.fx_running = true;
            }
            Pointer::Leave => {
                for k in self.fx.hover(None) {
                    self.mark_hit(cx, k);
                }
                self.fx_running = true;
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                if self.panes.running() {
                    self.panes.settle();
                    self.layout_top();
                    self.mark_all(cx);
                    return;
                }
                let outside = match &self.popup {
                    Some(Popup::Menu(_, m)) => !m.contains(x, y),
                    Some(Popup::Date(_, p)) => !p.contains(x, y),
                    None => false,
                };
                if outside {
                    self.popup = None;
                    self.fx.reset();
                    self.mark_all(cx);
                    return;
                }
                if self.top.bar.menu_open() && !self.top.bar.menu_contains(x, y) && self.hit_at(x, y) != Some(Hit::More) {
                    self.top.bar.close_menu();
                    self.mark_all(cx);
                    return;
                }
                // A press elsewhere leaves the search: closed when it is empty.
                if self.search.focused && !matches!(self.hit_at(x, y), Some(Hit::Search | Hit::SearchClear)) {
                    self.search.focused = false;
                    self.layout_top();
                    self.mark_all(cx);
                }
                match self.hit_at(x, y) {
                    Some(Hit::Menu(i)) => self.menu_pick(cx, i as usize),
                    Some(Hit::Pick(p)) => self.pick_date(cx, p),
                    Some(Hit::L(h)) => self.press_layer(cx, h, x, y),
                    Some(Hit::Modal) => {}
                    Some(h) if self.drags(h) => views::start_drag(self, h, x, y),
                    Some(h) => self.press(cx, h, x, y),
                    None if y < top::H => cx.begin_move(id),
                    None => {}
                }
            }
            Pointer::Release { button: BTN_LEFT, x, y } => {
                if self.drag.is_some() {
                    views::end_drag(self, cx, x, y);
                } else if let Some(Layer::Editor(e)) = self.layers.last_mut() {
                    e.release();
                }
            }
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                if let Some(Popup::Menu(_, m)) = &mut self.popup {
                    if m.contains(x, y) && m.scroll(dy) {
                        let r = m.rect;
                        self.mark_area(cx, inflate(r, 14.0));
                    }
                    return;
                }
                if self.popup.is_some() {
                    return;
                }
                if let Some(l) = self.layers.last_mut() {
                    let moved = match l {
                        Layer::Editor(e) => e.scroll.by(dy),
                        Layer::Panel(p) => p.scroll.by(dy),
                        Layer::Account(a) => a.scroll.by(dy),
                        _ => false,
                    };
                    if moved {
                        self.mark_all(cx);
                    }
                    return;
                }
                self.scroll_body(cx, dy);
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if self.id.is_none() {
            return;
        }
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.key(k);
            return self.chooser_event(cx, ev);
        }
        if self.popup.is_some() {
            if k.code == keys::code::ESC {
                self.popup = None;
                self.fx.reset();
                self.mark_all(cx);
            }
            return;
        }
        if !self.layers.is_empty() {
            return self.key_layer(cx, k);
        }
        self.key_plain(cx, k);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        self.remind.tick(cx, &self.db);
        if self.sync.tick(&self.db) {
            self.mark_all(cx);
        }
        if self.id.is_none() || self.w <= 0.0 {
            return;
        }
        let all = (0.0, 0.0, self.w, self.h);
        if self.panes.tick() {
            if !self.panes.running() {
                self.layout_top();
            }
            self.mark_area(cx, all);
        }
        if now >= self.next_minute {
            self.next_minute = now + Duration::from_secs(60 - (Local::now().timestamp() % 60) as u64);
            if today() != self.today {
                self.load();
                self.mark_all(cx);
            } else if matches!(self.view, View::Week | View::Day) {
                // The current time's line moves.
                self.mark_area(cx, views::hours_area(self));
            }
        }
        if self.toast.expire(now) {
            if let Some(r) = self.toast.rect {
                self.mark_area(cx, inflate(r, lite_ui::widgets::CARD_MARGIN));
            }
        }
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            self.mark_hit(cx, h);
        }
        if self.layer_scrolling() {
            self.mark_area(cx, all);
        } else {
            self.mark_scrolled(cx);
        }
        if let Some((fc, _)) = &mut self.chooser {
            let ev = fc.tick();
            self.chooser_event(cx, ev);
        }
    }

    fn animating(&self, id: Id) -> bool {
        Some(id) == self.id
            && (self.panes.running()
                || self.fx_running
                || self.scroll.running()
                || self.grid_scroll.running()
                || self.detail_scroll.running()
                || self.layer_scrolling()
                || self.chooser.as_ref().is_some_and(|(fc, _)| fc.animating()))
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut t = self.remind.wake();
        let mut add = |x: Instant| t = Some(t.map_or(x, |y: Instant| y.min(x)));
        if self.id.is_some() {
            add(self.next_minute);
            if let Some(d) = self.toast.deadline() {
                add(d);
            }
        }
        if let Some(s) = self.sync.wake() {
            add(s);
        }
        t.map(|t| t.saturating_duration_since(now) + Duration::from_millis(5))
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        cx.mark_all();
    }
}

fn main() {
    // `lite-calendar --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let dir = lite_core::paths::data_dir("calendar");
    let _ = std::fs::create_dir_all(&dir);
    // CalDAV passwords are encrypted with a key kept next to the database.
    if std::env::var_os("SHINY_CALENDAR_KEY_FILE").is_none() {
        std::env::set_var("SHINY_CALENDAR_KEY_FILE", dir.join("calendar.key"));
    }
    let path = dir.join("calendar.db");
    let db = Db::open_file(&path).unwrap_or_else(|e| {
        eprintln!("{APP}: {}: {e}", path.display());
        std::process::exit(1);
    });
    if let Err(e) = db.migrate(MIGRATIONS) {
        eprintln!("{APP}: migrations: {e}");
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--widgets") {
        widget::run(db);
        return;
    }
    // `lite-calendar <file.ics>` (Files): imported. `open <id> [date]` (a widget, a reminder), `remind` (the
    // widget process: a reminder is due) or nothing (show). Already running:
    // hand it over.
    let line = args.join(" ");
    let file = args.first().filter(|a| a.starts_with("file://") || a.contains('.') && Path::new(a.as_str()).is_file());
    let msg = match file {
        Some(f) => format!("import {}", lite_core::open::arg_path(f).display()),
        None if line.trim().is_empty() => "show".to_string(),
        None => line.trim().to_string(),
    };
    if app::send(APP, &msg) {
        return;
    }
    let windowless = msg == "remind";
    app::run(APP, |cx: &mut Cx<Cal>| {
        let id = (!windowless).then(|| cx.open_window(window_spec()));
        if let Some(id) = id {
            cx.set_window_controls(id, Some(top::CY));
            cx.set_tint(id, Some(OWN));
        }
        let open_later = msg.strip_prefix("open ").map(|rest| {
            let mut p = rest.split_whitespace();
            (p.next().unwrap_or("").to_string(), p.next().and_then(model::parse_date))
        });
        let t = today();
        let mut c = Cal {
            id,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            db,
            view: saved_view(),
            selected: t,
            today: t,
            ws: model::week_start(),
            items: Vec::new(),
            calendars: Vec::new(),
            accounts: Vec::new(),
            loaded: (t, t),
            agenda_days: AGENDA_STEP,
            top: Top::default(),
            title: PageTitle::default(),
            title_text: String::new(),
            search: TextField::new(""),
            panes: PaneStack::new(&[Pane::Month, Pane::Day]).max_width(chrome::NARROW),
            was_barred: false,
            month: views::MonthLay::default(),
            detail: views::ListLay::default(),
            agenda: views::ListLay::default(),
            grid: views::GridLay::default(),
            scroll: Scroll::default(),
            detail_scroll: Scroll::default(),
            grid_scroll: Scroll::default(),
            grid_scrolled: false,
            layers: Vec::new(),
            chooser: None,
            popup: None,
            drag: None,
            hits: Vec::new(),
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
            last_click: None,
            toast: Toast::default(),
            open_later,
            import_later: msg.strip_prefix("import ").map(PathBuf::from),
            next_minute: Instant::now() + Duration::from_secs(60),
            scratch: Vec::new(),
            spare_hits: Vec::new(),
            remind: remind::Reminders::default(),
            sync: sync::Syncer::default(),
        };
        if let Err(e) = store::ensure_default(&c.db, USER) {
            eprintln!("{APP}: {e}");
        }
        c.load_calendars();
        c.remind.plan(&c.db);
        c.remind.fire(cx, &c.db);
        c.sync.start_due(&c.db);
        if windowless && !c.remind.keeps_running() && !c.remind.showing() && !c.sync.busy() {
            cx.quit();
        }
        c
    });
}
