//! lite-tasks: to-dos with due dates, repeats, steps and reminders.
//!
//! Ported from LiteAura's Tasks plugin: the same logic (the crate lite-tasks-core,
//! detached from the plugin), the same SQLite tables and the same translations
//! (`i18n/`, read with `lite_ui::i18n`). The window has three panes, as in
//! LiteAura: the rail (smart views with their counts, then the Inbox and the
//! user's lists), the stage (its title, the quick-add field, which reads dates in
//! words, and the tasks grouped by day) and the detail of the open task, edited in
//! place. Over them is the window's top (`lite_ui::top`): the search, what the open
//! task or list can do, the rest under More, and New task; the page wears the color
//! of the open list. Wide, the panes sit side by side; narrower, the detail takes the
//! stage's place; narrow (760 px and under, as LiteAura's window), the panes are a
//! stack: the rail is the floor, the stage slides over it (the window opens on it)
//! and the detail over the stage; Back in the top and Escape pop the top pane.
//!
//! Reminders: while the window is open, fired reminders are collected every 30 s
//! and shown as cards at the top right, with Done and "In 10 minutes".
//!
//! Keyboard: Ctrl+N new task, Ctrl+F search, Ctrl+R reload, Up/Down open the
//! previous or next task, Space completes it, Alt+Up/Down reorder it in a list,
//! Delete deletes it, Esc closes what is open.

mod icons;
mod mcp;
mod model;
mod widget;

use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use chrono::{Datelike, NaiveDate};
use serde_json::{json, Value};

use lite_compat::Db;
use lite_tasks_core::input::TaskInput;
use lite_tasks_core::store::{self, Filter, Task, TaskList, INBOX};
use lite_tasks_core::{dates, parse, MIGRATIONS};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::panes::{self, Frame, PaneStack};
use lite_ui::button::IconButton;
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_ring, fill_rrect};
use lite_ui::color::{fade, oklch, rgba, to_oklch};
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::geom::inflate;
use lite_ui::scroll::Scroll;
use lite_ui::theme::{self, Entry};
use lite_ui::tiny_skia::Color;
use lite_ui::datepicker::{Date, DatePicker, Part};
use lite_ui::data::{self, NAV_ICON_X};
use lite_ui::dialog;
use lite_ui::feedback::{self, Empty, Snack, Tone};
use lite_ui::menu::{Menu, Select};
use lite_ui::textarea::{TaEvent, TaStyle, TextArea};
use lite_ui::head::{still_tone, tone_down};
use lite_ui::parts::{self, PageTitle};
use lite_ui::tint::Tint;
use lite_ui::compact::Action;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::widgets::ButtonKind;
use lite_ui::{chrome, glass, i18n, inside, keys, media, widgets, Canvas, Key, Text, Weight, R};

use icons::Icon;
use model::{View, LIST_COLORS, LIST_ICONS, REPEAT_UNITS, SMART};

pub const APP: &str = "lite-tasks";
/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";

/// The app's own tint: of a list without a color, and of the smart views.
const OWN: Tint = Tint::new(170.0, 0.06);

/// The page over the tasks: from its title to the quick-add field, the field, what the
/// typed text will set, and the space to the tasks.
const TITLE_GAP: f32 = 18.0;
const QUICK_H: f32 = 40.0;
const PREVIEW_H: f32 = 30.0;
const LIST_GAP: f32 = 16.0;
/// How far down the page's tone goes.
const TONE_H: f32 = 340.0;
/// The name of a group of tasks and the spaces under it and over the next one.
const HEADING_H: f32 = 27.55;
const HEADING_GAP: f32 = 8.0;
const NEXT_GAP: f32 = 18.0;
/// Where a task's words start, from its row's edge.
const ROW_TEXT: f32 = 48.0;
/// The space under the last thing of a page.
const FOOT: f32 = 48.0;
const NAV_H: f32 = parts::ROW_ONE;
/// The line that says "Lists" over them.
const LISTS_H: f32 = 24.0;
/// From this width the three panes sit side by side.
const WIDE3: f32 = 900.0;
/// At or under this width one pane shows at a time (LiteAura's Tasks window).
const STACKED: f32 = 760.0;
const SNOOZE_MINUTES: i64 = 10;
const POLL: Duration = Duration::from_secs(30);
const REFRESH: Duration = Duration::from_secs(60);
const REM_W: f32 = 300.0;
const REM_H: f32 = 112.0;

/// The app's own theme keys.
static KEYS: &[Entry] = &[Entry::color("tasks.warn", "#e2a336")];

/// A text field of the detail pane.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum F {
    Title,
    Notes,
    Time,
    Every,
    RemindAt,
    StepAdd,
    Step(u16),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Back,
    NewTask,
    NewList,
    Refresh,
    Search,
    SearchClear,
    /// The top's More button, and a row of its menu.
    More,
    MoreRow(u8),
    Nav(u16),
    Quick,
    QuickAdd,
    ShowCompleted,
    EditList,
    DeleteList,
    Row(u32),
    Check(u32),
    SnackAction,
    DDone,
    DDelete,
    DClose,
    DField(F),
    DDue,
    DPrio(u8),
    DList,
    DRepeat,
    DRemind,
    DStepCheck(u16),
    DStepRemove(u16),
    Menu(u16),
    Pick(Part),
    DlgName,
    DlgColor(u8),
    DlgIcon(u8),
    DlgButton(u8),
    RemDone(u8),
    RemSnooze(u8),
    RemClose(u8),
    /// A card or veil that takes clicks hitting nothing in it.
    Modal,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Focus {
    None,
    Search,
    Quick,
    D(F),
    DlgName,
}

/// What the top's Back button does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Back {
    CloseDetail,
    /// Stacked: pops the top pane.
    Pane,
}

/// The panes, floor first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pane {
    Rail,
    Stage,
    Detail,
}

#[derive(Default)]
struct Layout {
    rail: Option<R>,
    stage: Option<R>,
    detail: Option<R>,
    back: Option<Back>,
    /// From the window's side to what is on the stage and in the detail.
    pad: f32,
    detail_pad: f32,
    /// The quick-add field and the first group, in the stage's content.
    quick_y: f32,
    list_y: f32,
}

/// Open counts for the rail.
#[derive(Default, PartialEq, Hash)]
struct Counts {
    today: i64,
    overdue: i64,
    upcoming: i64,
    lists: Vec<(String, i64)>,
}

impl Counts {
    fn read(v: &Value) -> Counts {
        let n = |k: &str| v.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
        let mut lists: Vec<(String, i64)> = v
            .get("lists")
            .and_then(|l| l.as_object())
            .map(|o| o.iter().map(|(k, c)| (k.clone(), c.as_i64().unwrap_or(0))).collect())
            .unwrap_or_default();
        lists.sort();
        Counts { today: n("today"), overdue: n("overdue"), upcoming: n("upcoming"), lists }
    }

    fn list(&self, id: &str) -> i64 {
        self.lists.iter().find(|(k, _)| k == id).map(|(_, n)| *n).unwrap_or(0)
    }
}

/// A rail row, laid out.
struct NavRow {
    view: View,
    icon: Icon,
    label: String,
    badge: String,
    tone: Tone,
    color: Option<Color>,
    y: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum ChipTone {
    Muted,
    Today,
    Overdue,
    Rgb(u32),
}

/// A part of a row's meta line: an icon and a text, at `x` from the text start.
struct Chip {
    icon: Icon,
    text: String,
    x: f32,
    tone: ChipTone,
}

/// A task row, laid out (content coordinates of the list).
struct Row {
    /// Index into the loaded tasks.
    task: usize,
    y: f32,
    h: f32,
    title: String,
    title_w: f32,
    done: bool,
    priority: i64,
    prio: &'static str,
    chips: Vec<Chip>,
}

struct Head {
    y: f32,
    label: String,
    overdue: bool,
}

/// A chip under the quick-add field: what the typed text will set.
struct PChip {
    icon: Icon,
    text: String,
    w: f32,
}

struct StepRow {
    id: String,
    title: String,
    done: bool,
    fitted: String,
}

/// Where the detail's parts sit: y in content coordinates of the body.
#[derive(Default)]
struct DLay {
    title: R,
    notes: R,
    when_label: f32,
    due: R,
    time: R,
    prio_label: f32,
    prio: R,
    list_label: f32,
    list: R,
    repeat_label: f32,
    repeat: R,
    every: Option<R>,
    remind: R,
    remind_at: Option<R>,
    steps_head: f32,
    steps: Vec<R>,
    step_add: R,
}

/// The open task and its fields.
struct Detail {
    task: Task,
    title: TextField,
    notes: TextArea,
    time: TextField,
    every: TextField,
    remind_at: TextField,
    step_add: TextField,
    steps: Vec<StepRow>,
    /// The step being renamed, with its field.
    step_edit: Option<(usize, TextField)>,
    due_label: String,
    list_label: String,
    repeat_label: String,
    steps_head: String,
    lay: DLay,
}

fn moment_text(m: &str) -> String {
    m.replacen('T', " ", 1)
}

fn step_rows(task: &Task) -> Vec<StepRow> {
    task.subtasks.iter().map(|s| StepRow { id: s.id.clone(), title: s.title.clone(), done: s.done, fitted: String::new() }).collect()
}

impl Detail {
    fn new(task: Task, lists: &[TaskList], text: &Text) -> Detail {
        let mut title = TextField::new(&task.title);
        title.max_len = 300;
        let mut notes = TextArea::new(TaStyle::field(13.5));
        notes.max_len = 10_000;
        notes.ctrl_enter_submits = true;
        notes.set_text(&task.notes, text);
        let mut time = TextField::new(&task.due_time);
        time.max_len = 8;
        let mut every = TextField::new(&task.repeat_interval.max(1).to_string());
        every.max_len = 3;
        every.allow = Some(|c| c.is_ascii_digit());
        let mut remind_at = TextField::new(&moment_text(&task.remind_at));
        remind_at.max_len = 40;
        let mut step_add = TextField::new("");
        step_add.max_len = 300;
        let steps = step_rows(&task);
        let mut d = Detail {
            task,
            title,
            notes,
            time,
            every,
            remind_at,
            step_add,
            steps,
            step_edit: None,
            due_label: String::new(),
            list_label: String::new(),
            repeat_label: String::new(),
            steps_head: i18n::t("plugin.tasks.field.subtasks").to_string(),
            lay: DLay::default(),
        };
        d.labels(lists);
        d
    }

    /// The labels of the closed controls, from the saved task.
    fn labels(&mut self, lists: &[TaskList]) {
        let today = dates::now_local().date();
        let t = &self.task;
        self.due_label = if t.due_date.is_empty() { i18n::t("plugin.tasks.date.noDate").to_string() } else { dates::parse_date(&t.due_date).map(|d| model::field_label(d, today)).unwrap_or_default() };
        self.list_label = lists.iter().find(|l| l.id == t.list_id).map(|l| model::list_name(&l.id, &l.name)).unwrap_or_else(|| model::list_name(&t.list_id, &t.list_name));
        self.repeat_label = if t.repeat_unit.is_empty() { i18n::t("plugin.tasks.repeat.none").to_string() } else { model::repeat_label(&t.repeat_unit, 1) };
    }

    /// Takes the saved task's values into the fields that are not being edited.
    fn refresh(&mut self, task: Task, lists: &[TaskList], focus: Focus, text: &Text) {
        let editing = |f: F| focus == Focus::D(f);
        if !editing(F::Title) {
            self.title.set(&task.title);
        }
        if !editing(F::Notes) && self.notes.text() != task.notes {
            self.notes.set_text(&task.notes, text);
        }
        if !editing(F::Time) {
            self.time.set(&task.due_time);
        }
        if !editing(F::Every) {
            self.every.set(&task.repeat_interval.max(1).to_string());
        }
        if !editing(F::RemindAt) {
            self.remind_at.set(&moment_text(&task.remind_at));
        }
        if self.step_edit.is_none() {
            self.steps = step_rows(&task);
        }
        self.task = task;
        self.labels(lists);
    }

    fn field(&mut self, f: F) -> Option<&mut TextField> {
        Some(match f {
            F::Title => &mut self.title,
            F::Time => &mut self.time,
            F::Every => &mut self.every,
            F::RemindAt => &mut self.remind_at,
            F::StepAdd => &mut self.step_add,
            F::Step(i) => match &mut self.step_edit {
                Some((j, field)) if *j == i as usize => field,
                _ => return None,
            },
            F::Notes => return None,
        })
    }

    fn steps_json(&self) -> Value {
        Value::Array(self.steps.iter().map(|s| json!({ "subtask_id": s.id, "title": s.title, "done": s.done })).collect())
    }
}

enum MenuFor {
    /// A list menu, with the ids of its items.
    List(Vec<String>),
    Repeat,
}

enum Popup {
    Menu(MenuFor, Menu),
    Date(DatePicker),
}

enum Confirm {
    DeleteTask(String),
    DeleteList(String),
}

enum Dialog {
    Confirm { lines: Vec<String>, action: Confirm, button: &'static str },
    List { id: Option<String>, title: &'static str, name: TextField, color: usize, icon: usize },
}

struct Snackbar {
    message: String,
    /// The task an Undo reopens.
    undo: Option<String>,
    until: Instant,
    lay: Snack,
}

struct Reminder {
    id: String,
    title: String,
    sub: String,
}

struct Tasks {
    id: Id,
    w: f32,
    h: f32,
    text: Text,
    db: Db,
    lists: Vec<TaskList>,
    counts: Counts,
    view: View,
    tasks: Vec<Task>,
    show_completed: bool,
    /// Narrow window: one pane at a time.
    panes: PaneStack<Pane>,
    detail: Option<Detail>,
    lay: Layout,
    top: Top<Hit>,
    /// How the top was last painted.
    was_barred: bool,
    /// The title of the open view, on the page.
    page: PageTitle,
    nav: Vec<NavRow>,
    lists_head: (f32, String),
    rows: Vec<Row>,
    heads: Vec<Head>,
    search: TextField,
    quick: TextField,
    preview: Vec<PChip>,
    focus: Focus,
    scroll_rail: Scroll,
    scroll_list: Scroll,
    scroll_detail: Scroll,
    popup: Option<Popup>,
    dialog: Option<Dialog>,
    snack: Option<Snackbar>,
    /// The empty list's words.
    empty: Empty,
    /// Snackbar areas to repaint (a toast came where no `Cx` was at hand).
    snack_marks: Vec<R>,
    reminders: Vec<Reminder>,
    hits: Vec<(R, Hit)>,
    /// Hits from this index on belong to the open popup or dialog.
    modal_from: usize,
    fx: Fades<Hit>,
    fx_running: bool,
    pointer: (f32, f32),
    /// The view's content, to repaint only when it changed.
    signature: u64,
    /// Typed fields not saved yet, and when to save them.
    pending: serde_json::Map<String, Value>,
    save_at: Option<Instant>,
    reload_at: Option<Instant>,
    next_poll: Instant,
    next_refresh: Instant,
    /// A task to open once the window has its size (`lite-tasks open <id>`).
    open_later: Option<String>,
}

/// Tells the desktop widget process the data changed (it is not running when no
/// widget is placed; then nothing is sent).
fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

fn clip(r: R, area: R) -> Option<R> {
    let x0 = r.0.max(area.0);
    let y0 = r.1.max(area.1);
    let x1 = (r.0 + r.2).min(area.0 + area.2);
    let y1 = (r.1 + r.3).min(area.1 + area.3);
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
}

fn rgb(c: u32) -> Color {
    rgba((c >> 16) as u8, (c >> 8) as u8, c as u8, 1.0)
}

/// The color of a list's icon: every one as light as the others.
fn list_ink(c: u32) -> Color {
    let (_, chroma, hue) = to_oklch(rgb(c));
    oklch(0.72, chroma.min(0.13), hue)
}

fn baseline(r: R, size: f32) -> f32 {
    (r.1 + r.3 / 2.0 + size * 0.36).round()
}

fn view_title(view: &View, lists: &[TaskList]) -> String {
    match view {
        View::List(id) => lists.iter().find(|l| &l.id == id).map(|l| model::list_name(&l.id, &l.name)).unwrap_or_default(),
        v => i18n::t(v.label_key()).to_string(),
    }
}

fn picker_title(month: Date) -> String {
    format!("{} {}", model::month_name(month.month as usize - 1), month.year)
}

fn to_date(d: NaiveDate) -> Date {
    Date { year: d.year(), month: d.month(), day: d.day() }
}

fn from_date(d: Date) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(d.year, d.month, d.day)
}

impl Tasks {
    // ---------- Data ----------

    fn fail(&mut self, key: &str, e: impl std::fmt::Display) {
        eprintln!("lite-tasks: {e}");
        self.toast(i18n::t(key).to_string(), None);
    }

    fn load_lists(&mut self) {
        let now = dates::now_local();
        match store::counts(&self.db, USER, now).and_then(|c| Ok((c, store::lists(&self.db, USER)?))) {
            Ok((c, l)) => {
                self.counts = Counts::read(&c);
                self.lists = l;
            }
            Err(e) => self.fail("plugin.tasks.toast.loadFailed", e),
        }
        if let View::List(id) = &self.view {
            if !self.lists.iter().any(|l| &l.id == id) {
                self.view = View::List(INBOX.into());
            }
        }
    }

    fn load_tasks(&mut self) {
        let now = dates::now_local();
        let f = match &self.view {
            View::List(id) => Filter { list_id: Some(id.clone()), include_completed: self.show_completed, limit: 500, ..Default::default() },
            View::Search => Filter { query: Some(self.search.text().trim().to_string()), include_completed: true, limit: 500, ..Default::default() },
            View::Completed => Filter { view: "completed".into(), limit: 300, ..Default::default() },
            v => Filter { view: v.filter_view().into(), limit: 500, ..Default::default() },
        };
        match store::query_tasks(&self.db, USER, &f, now) {
            Ok(t) => self.tasks = t,
            Err(e) => self.fail("plugin.tasks.toast.loadFailed", e),
        }
    }

    /// What the window shows of the data, hashed.
    fn content_signature(&self) -> u64 {
        let now = dates::now_local();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        now.date().hash(&mut h);
        self.view.hash(&mut h);
        self.counts.hash(&mut h);
        for l in &self.lists {
            (&l.id, &l.name, &l.color, &l.icon).hash(&mut h);
        }
        for t in &self.tasks {
            (&t.id, &t.title, &t.due_date, &t.due_time, t.priority, &t.repeat_unit, t.repeat_interval, &t.remind_at).hash(&mut h);
            (&t.completed_at, &t.list_id, &t.list_name, &t.list_color, t.notes.is_empty(), t.is_overdue(now)).hash(&mut h);
            (t.subtasks.len(), t.subtasks.iter().filter(|s| s.done).count()).hash(&mut h);
        }
        h.finish()
    }

    /// Loads lists and tasks again; true when what shows changed.
    fn reload(&mut self) -> bool {
        self.load_lists();
        self.load_tasks();
        let sig = self.content_signature();
        let changed = sig != self.signature;
        self.signature = sig;
        if changed {
            if let Some(d) = &mut self.detail {
                d.labels(&self.lists);
            }
            self.rebuild();
        }
        changed
    }

    fn go(&mut self, cx: &mut Cx<Self>, view: View) {
        self.flush_save();
        if view != View::Search && !self.search.is_empty() {
            self.search.set("");
        }
        self.view = view;
        self.panes.show(Pane::Stage);
        self.popup = None;
        self.scroll_list.reset();
        self.reload();
        self.relayout(cx);
    }

    // ---------- Layout ----------

    fn layout(&mut self) {
        let (w, h) = (self.w, self.h);
        let body = (0.0, 0.0, w, h);
        let side = parts::SIDE_W;
        let open = self.detail.is_some();
        let mut l = Layout { pad: parts::page_pad(w), detail_pad: parts::page_pad(w), ..Layout::default() };
        if w >= WIDE3 {
            l.rail = Some((0.0, 0.0, side, h));
            let dw = if open { parts::details_w(w).unwrap_or(0.0) } else { 0.0 };
            l.stage = Some((side, 0.0, w - side - dw, h));
            if open {
                l.detail = Some((w - dw, 0.0, dw, h));
                l.detail_pad = parts::DETAILS_PAD;
            }
        } else if !self.panes.is_stacked() {
            l.rail = Some((0.0, 0.0, side, h));
            let rest = (side, 0.0, w - side, h);
            if open {
                l.detail = Some(rest);
                l.back = Some(Back::CloseDetail);
            } else {
                l.stage = Some(rest);
            }
        } else {
            // Stacked: every pane at rest fills the body; the stack shows one.
            l.rail = Some(body);
            l.stage = Some(body);
            l.detail = open.then_some(body);
            if self.panes.top() != Pane::Rail {
                l.back = Some(Back::Pane);
            }
        }
        self.lay = l;
        self.rebuild();
        self.layout_top();
    }

    fn layout_top(&mut self) {
        let fill = self.fill();
        self.top.layout(&self.text, self.w, &fill);
    }

    /// What the top of the window has: the open task's actions, the list's (under More
    /// while a task is open), and a new task.
    fn fill(&self) -> Fill<'static, Hit> {
        let t = i18n::t;
        let covers = self.lay.back == Some(Back::CloseDetail) || self.panes.is_stacked() && self.panes.top() == Pane::Detail;
        let mut actions: Vec<Action<'static, Hit>> = Vec::with_capacity(8);
        let task = self.detail.as_ref().filter(|_| self.pane_live(Pane::Detail));
        if let Some(d) = task {
            let done = d.task.is_done();
            actions.push(Action::named(Hit::DDone, "ui/check", t(if done { "plugin.tasks.action.reopen" } else { "plugin.tasks.action.complete" })).active(done));
            actions.push(Action::named(Hit::DDelete, "ui/trash", t("plugin.tasks.action.delete")).kind(ButtonKind::Danger));
            if self.lay.back.is_none() {
                actions.push(Action::named(Hit::DClose, "ui/close", t("plugin.tasks.action.close")));
            }
        }
        if !covers {
            let place = |a: Action<'static, Hit>| if task.is_some() { a.in_menu() } else { a };
            if let (View::List(id), true) = (&self.view, self.pane_live(Pane::Stage)) {
                let shown = self.show_completed;
                let label = t(if shown { "plugin.tasks.action.hideCompleted" } else { "plugin.tasks.action.showCompleted" });
                actions.push(place(Action::named(Hit::ShowCompleted, "ui/eye", label).active(shown)));
                if id != INBOX {
                    actions.push(place(Action::named(Hit::EditList, "ui/pencil", t("plugin.tasks.action.editList"))));
                    actions.push(Action::named(Hit::DeleteList, "ui/trash", t("plugin.tasks.action.deleteList")).kind(ButtonKind::Danger).in_menu());
                }
            }
            actions.push(Action::named(Hit::NewList, "ui/folder-plus", t("plugin.tasks.action.newList")).in_menu());
            actions.push(Action::named(Hit::Refresh, "ui/refresh", t("plugin.tasks.action.refresh")).in_menu());
        }
        Fill {
            back: self.lay.back.map(|_| (Hit::Back, t("common.back"))),
            search: (!covers).then(|| (Hit::Search, t("plugin.tasks.search.placeholder"))),
            searching: !covers && (self.search.focused || !self.search.is_empty()),
            actions,
            new: Some((Hit::NewTask, "ui/plus", t("plugin.tasks.action.newTask"))),
            ..Fill::default()
        }
    }

    /// Whether what shows is scrolled so far that the top is a bar.
    fn barred(&self) -> bool {
        self.pane_live(Pane::Stage) && top::scrolled(self.scroll_list.offset())
            || self.lay.detail.is_some() && self.pane_live(Pane::Detail) && self.scroll_detail.offset() > parts::DETAILS_TOP - top::H
    }

    /// The page wears the color of the open list.
    fn retint(&self, cx: &mut Cx<Self>) {
        let color = match &self.view {
            View::List(id) => self.lists.iter().find(|l| &l.id == id).and_then(|l| model::list_rgb(&l.color)),
            _ => None,
        };
        cx.set_tint(self.id, Some(color.map_or(OWN, |c| Tint::of_color(rgb(c)))));
    }

    fn toggle_more(&mut self, cx: &mut Cx<Self>) {
        let fill = self.fill();
        self.top.toggle_menu(&self.text, &fill, (self.w, self.h));
        self.fx.reset();
        cx.mark(self.id);
    }

    fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        self.retint(cx);
        self.fx.reset();
        cx.mark(self.id);
    }

    /// Whether pane `p` takes input now: while stacked, only the top one.
    fn pane_live(&self, p: Pane) -> bool {
        if self.panes.is_stacked() {
            self.panes.top() == p
        } else {
            match p {
                Pane::Rail => self.lay.rail.is_some(),
                Pane::Stage => self.lay.stage.is_some(),
                Pane::Detail => self.lay.detail.is_some(),
            }
        }
    }

    /// Stacked: pops the top pane (Back, Escape). Leaving the detail closes the
    /// task once it has slid out.
    fn pane_back(&mut self, cx: &mut Cx<Self>) {
        if self.panes.top() == Pane::Detail {
            self.blur(cx);
            self.flush_save();
            self.popup = None;
        }
        self.panes.back();
        self.settle_panes();
        self.relayout(cx);
    }

    /// Closes the task whose detail left the stack (at once, or when its slide
    /// ended). True when it closed one.
    fn settle_panes(&mut self) -> bool {
        if self.panes.is_stacked() && self.detail.is_some() && !self.panes.is_open(Pane::Detail) && !self.panes.shows(Pane::Detail) {
            self.detail = None;
            return true;
        }
        false
    }

    /// Rebuilds every cache that depends on the data or the sizes.
    fn rebuild(&mut self) {
        self.rebuild_rail();
        self.rebuild_rows();
        self.layout_detail();
        if let Some(s) = &mut self.snack {
            s.lay = Snack::layout(&self.text, (self.w, self.h), &s.message, s.undo.as_ref().map(|_| i18n::t("plugin.tasks.action.undo")));
        }
    }

    fn badge_room(&self, row_w: f32, badge: &str) -> f32 {
        row_w - data::NAV_LABEL_X - 8.0 - if badge.is_empty() { 0.0 } else { feedback::badge_width(&self.text, badge) + 6.0 }
    }

    fn rebuild_rail(&mut self) {
        self.nav.clear();
        let Some(r) = self.lay.rail else { return };
        let row_w = r.2 - 2.0 * parts::SIDE_PAD;
        let mut y = 0.0;
        for v in SMART {
            let n = match v {
                View::Today => self.counts.today,
                View::Upcoming => self.counts.upcoming,
                View::Overdue => self.counts.overdue,
                _ => 0,
            };
            let badge = if n > 0 { n.to_string() } else { String::new() };
            let room = self.badge_room(row_w, &badge);
            let icon = match v {
                View::Today => Icon::Calendar,
                View::Upcoming => Icon::Forward,
                View::Overdue => Icon::Warning,
                _ => Icon::Check,
            };
            let tone = if v == View::Overdue { Tone::Danger } else { Tone::Neutral };
            let label = self.text.fit(i18n::t(v.label_key()), data::NAV_TEXT, Weight::Medium, room);
            self.nav.push(NavRow { view: v, icon, label, badge, tone, color: None, y });
            y += NAV_H + 1.0;
        }
        y += 16.0;
        self.lists_head = (y, i18n::t("plugin.tasks.rail.lists").to_string());
        y += theme::line(LISTS_H) + 4.0;
        for i in 0..self.lists.len() {
            let l = &self.lists[i];
            let n = self.counts.list(&l.id);
            let badge = if n > 0 { n.to_string() } else { String::new() };
            let room = self.badge_room(row_w, &badge);
            let label = self.text.fit(&model::list_name(&l.id, &l.name), data::NAV_TEXT, Weight::Medium, room);
            let icon = if l.icon.is_empty() {
                if l.id == INBOX {
                    Icon::Archive
                } else {
                    Icon::List
                }
            } else {
                Icon::from_name(&l.icon)
            };
            let color = model::list_rgb(&l.color).map(list_ink);
            let view = View::List(l.id.clone());
            self.nav.push(NavRow { view, icon, label, badge, tone: Tone::Neutral, color, y });
            y += NAV_H + 1.0;
        }
        self.scroll_rail.layout(y + parts::SIDE_PAD, (r.3 - parts::SIDE_TOP).max(0.0));
    }

    /// The rail's rows, under the window's top.
    fn rail_view(&self) -> Option<R> {
        self.lay.rail.map(|r| (r.0, r.1 + parts::SIDE_TOP, r.2, (r.3 - parts::SIDE_TOP).max(0.0)))
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        self.heads.clear();
        let Some(r) = self.lay.stage else { return };
        let now = dates::now_local();
        let today = now.date();
        let groups = model::group_tasks(&self.tasks, &self.view, today);
        let (pad, narrow) = (self.lay.pad, self.w <= chrome::NARROW);
        let inner = r.2 - 2.0 * pad;
        let in_list = matches!(self.view, View::List(_));
        // The title, the day after it in Today, and the quick-add field under it.
        let title = view_title(&self.view, &self.lists);
        let aside = if self.view == View::Today && !narrow { format!("{} {}", today.day(), model::month_name(today.month0() as usize)) } else { String::new() };
        self.page.layout(&self.text, (r.0 + pad, parts::DETAILS_TOP, inner), parts::title_size(self.w), &title, &aside, 0);
        let mut y = parts::DETAILS_TOP + self.page.h + TITLE_GAP;
        self.lay.quick_y = y;
        if self.view.has_quick_add() {
            y += QUICK_H + if self.preview.is_empty() { 0.0 } else { PREVIEW_H } + LIST_GAP;
        }
        self.lay.list_y = y;
        let mut started = false;
        for g in groups {
            if !g.label.is_empty() {
                if started {
                    y += NEXT_GAP;
                }
                self.heads.push(Head { y, label: g.label.clone(), overdue: g.overdue });
                y += theme::line(HEADING_H) + HEADING_GAP;
            }
            started = true;
            for &ti in &g.tasks {
                let t = &self.tasks[ti];
                let prio: &'static str = match t.priority {
                    1 => "!",
                    2 => "!!",
                    3 => "!!!",
                    _ => "",
                };
                let prio_w = if prio.is_empty() { 0.0 } else { self.text.width(prio, 14.0, Weight::Bold) + 10.0 };
                let room = inner + parts::ROW_PAD - ROW_TEXT - parts::ROW_PAD - prio_w;
                let title = self.text.fit(&t.title, 14.0, Weight::Medium, room);
                let title_w = self.text.width(&title, 14.0, Weight::Medium);
                let mut chips = Vec::new();
                let mut x = 0.0;
                let mut add = |text: &Text, icon: Icon, s: String, tone: ChipTone| {
                    if x >= room - 16.0 {
                        return;
                    }
                    let s = if s.is_empty() { s } else { text.fit(&s, parts::SMALL, Weight::Regular, room - x - 18.0) };
                    let w = 14.0 + if s.is_empty() { 0.0 } else { text.width(&s, parts::SMALL, Weight::Regular) + 4.0 };
                    chips.push(Chip { icon, text: s, x, tone });
                    x += w + 12.0;
                };
                let (due, tone) = model::due_info(t, today, t.is_overdue(now));
                if !due.is_empty() {
                    let tone = match tone {
                        model::DueTone::Overdue => ChipTone::Overdue,
                        model::DueTone::Today => ChipTone::Today,
                        model::DueTone::Plain => ChipTone::Muted,
                    };
                    add(&self.text, Icon::Calendar, due, tone);
                }
                if !t.repeat_unit.is_empty() {
                    add(&self.text, Icon::Repeat, model::repeat_label(&t.repeat_unit, t.repeat_interval), ChipTone::Muted);
                }
                if !t.remind_at.is_empty() && !t.is_done() {
                    add(&self.text, Icon::Reminder, String::new(), ChipTone::Muted);
                }
                if !t.subtasks.is_empty() {
                    let done = t.subtasks.iter().filter(|s| s.done).count();
                    add(&self.text, Icon::List, format!("{done}/{}", t.subtasks.len()), ChipTone::Muted);
                }
                if !t.notes.is_empty() {
                    add(&self.text, Icon::Doc, String::new(), ChipTone::Muted);
                }
                if !in_list && t.list_id != INBOX {
                    let tone = model::list_rgb(&t.list_color).map(ChipTone::Rgb).unwrap_or(ChipTone::Muted);
                    add(&self.text, Icon::List, t.list_name.clone(), tone);
                }
                let h = if chips.is_empty() { 46.0 } else { theme::line(parts::ROW_TWO) };
                let (done, priority) = (t.is_done(), t.priority);
                self.rows.push(Row { task: ti, y, h, title, title_w, done, priority, prio, chips });
                y += h;
            }
        }
        self.scroll_list.layout(y + FOOT, r.3);
    }

    fn rebuild_preview(&mut self) {
        self.preview.clear();
        let text = self.quick.text().trim();
        if text.is_empty() {
            return;
        }
        let now = dates::now_local();
        let p = parse::parse_quick(text, now);
        let mut parts: Vec<(Icon, String)> = Vec::new();
        match (p.due_date, p.due_time) {
            (Some(d), t) => {
                let l = model::date_label(d, now.date());
                parts.push((Icon::Calendar, t.map(|t| format!("{l} {}", dates::fmt_time(t))).unwrap_or(l)));
            }
            (None, Some(t)) => parts.push((Icon::Calendar, dates::fmt_time(t))),
            _ => {}
        }
        if let Some(pr) = p.priority.filter(|p| *p > 0) {
            parts.push((Icon::Star, model::priority_label(pr).to_string()));
        }
        if let Some(l) = p.list {
            parts.push((Icon::List, l));
        }
        if let Some((u, n)) = p.repeat {
            parts.push((Icon::Repeat, model::repeat_label(u, n)));
        }
        if p.remind {
            parts.push((Icon::Reminder, i18n::t("plugin.tasks.field.remind").to_string()));
        }
        for (icon, text) in parts {
            let w = self.text.width(&text, parts::SMALL, Weight::Regular) + 38.0;
            self.preview.push(PChip { icon, text, w });
        }
    }

    fn layout_detail(&mut self) {
        let Some(r) = self.lay.detail else { return };
        let Some(d) = &mut self.detail else { return };
        let x = r.0 + self.lay.detail_pad;
        let w = r.2 - 2.0 * self.lay.detail_pad;
        let cw = ((w - 10.0) / 2.0).floor();
        let mut l = DLay::default();
        let mut y = parts::DETAILS_TOP;
        l.title = (x, y, w, 40.0);
        y += 52.0;
        // Wrapped for the width; placed on screen when painted.
        let shown = d.notes.rect();
        d.notes.set_rect((shown.0, shown.1, w, shown.3), &self.text);
        let nh = d.notes.height(3).max(84.0);
        // As tall as its text: it never scrolls inside.
        d.notes.set_rect((shown.0, shown.1, w, nh), &self.text);
        l.notes = (x, y, w, nh);
        y += nh + 14.0;
        l.when_label = y + 12.0;
        y += 18.0;
        l.due = (x, y, cw, 36.0);
        l.time = (x + cw + 10.0, y, w - cw - 10.0, 36.0);
        y += 50.0;
        l.prio_label = y + 12.0;
        y += 18.0;
        l.prio = (x, y, w, 32.0);
        y += 46.0;
        l.list_label = y + 12.0;
        y += 18.0;
        l.list = (x, y, w, 36.0);
        y += 50.0;
        l.repeat_label = y + 12.0;
        y += 18.0;
        if d.task.repeat_unit.is_empty() {
            l.repeat = (x, y, w, 36.0);
        } else {
            l.repeat = (x, y, cw, 36.0);
            l.every = Some((x + cw + 10.0, y, w - cw - 10.0, 36.0));
        }
        y += 50.0;
        l.remind = (x, y, w, 36.0);
        y += 42.0;
        if !d.task.remind_at.is_empty() {
            l.remind_at = Some((x, y, w, 36.0));
            y += 42.0;
        }
        y += 8.0;
        l.steps_head = y;
        y += theme::line(HEADING_H) + HEADING_GAP;
        for s in &mut d.steps {
            l.steps.push((x, y, w, 34.0));
            s.fitted = self.text.fit(&s.title, 13.5, Weight::Regular, w - 66.0);
            y += 34.0;
        }
        l.step_add = (x, y + 4.0, w, 36.0);
        y += 40.0 + FOOT;
        d.lay = l;
        self.scroll_detail.layout(y, r.3);
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        let from = if self.popup.is_some() || self.dialog.is_some() || self.top.bar.menu_open() { self.modal_from.min(self.hits.len()) } else { 0 };
        self.hits[from..].iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn rect_of(&self, h: Hit) -> Option<R> {
        self.hits.iter().find(|(_, x)| *x == h).map(|(r, _)| *r)
    }

    fn mark_hit(&self, cx: &mut Cx<Self>, h: Hit) {
        if let Some(r) = self.rect_of(h) {
            cx.mark_area(self.id, inflate(r, 3.0));
        }
    }

    fn mark_detail(&self, cx: &mut Cx<Self>) {
        if let Some(r) = self.lay.detail {
            cx.mark_area(self.id, r);
        }
    }

    fn mark_stage(&self, cx: &mut Cx<Self>) {
        if let Some(r) = self.lay.stage {
            cx.mark_area(self.id, r);
        }
    }

    fn mark_rail(&self, cx: &mut Cx<Self>) {
        if let Some(r) = self.lay.rail {
            cx.mark_area(self.id, r);
        }
    }

    /// The column of lists scrolled, or is on its way.
    fn mark_rail_moved(&self, cx: &mut Cx<Self>) {
        if let Some(r) = self.rail_view() {
            cx.mark_scroll(self.id, r, &self.scroll_rail);
        }
    }

    /// A page scrolled: it moves, and the top may turn into a bar over the whole window.
    fn mark_scrolled(&self, cx: &mut Cx<Self>, r: R, scroll: &Scroll) {
        cx.mark_scroll(self.id, r, scroll);
        if self.barred() != self.was_barred {
            cx.mark_area(self.id, self.top.area());
        }
    }

    // ---------- Painting ----------

    fn paint_all(&mut self, cv: &mut Canvas) {
        if self.w < 1.0 {
            return;
        }
        let th = theme::current();
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        let mut hits = std::mem::take(&mut self.hits);
        hits.clear();
        if self.panes.is_stacked() {
            let area = (0.0, 0.0, self.w, self.h);
            match self.panes.frame(self.w) {
                Frame::Still(p) => self.paint_pane(cv, &mut hits, p),
                Frame::Slide { under, over, dx } => {
                    self.paint_pane(cv, &mut hits, under);
                    panes::edge(cv, area, dx);
                    let bg = th.color("palette.panel");
                    cv.shifted(dx, 0.0, |cv| {
                        fill_rect(cv, area.0, area.1, area.2, area.3, bg);
                        self.paint_pane(cv, &mut hits, over);
                    });
                }
            }
        } else {
            self.paint_stage(cv, &mut hits);
            self.paint_detail(cv, &mut hits);
            self.paint_rail(cv, &mut hits);
        }
        // What scrolled under the top cannot be pressed there.
        for (r, _) in &mut hits {
            let cut = (top::H - r.1).clamp(0.0, r.3);
            r.1 += cut;
            r.3 -= cut;
        }
        self.paint_top(cv, &mut hits);
        self.paint_reminders(cv, &mut hits);
        self.paint_snack(cv, &mut hits);
        self.modal_from = hits.len();
        self.paint_more(cv, &mut hits);
        self.paint_popup(cv, &mut hits);
        self.paint_dialog(cv, &mut hits);
        self.hits = hits;
    }

    fn paint_pane(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, p: Pane) {
        match p {
            Pane::Rail => self.paint_rail(cv, hits),
            Pane::Stage => self.paint_stage(cv, hits),
            Pane::Detail => self.paint_detail(cv, hits),
        }
    }

    fn paint_top(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let fill = self.fill();
        hits.extend(self.top.hits().map(|(r, h)| (r, h.unwrap_or(Hit::More))));
        let bar = self.barred();
        self.was_barred = bar;
        let title = match &self.detail {
            Some(d) if self.lay.stage.is_none() || !self.pane_live(Pane::Stage) => d.task.title.clone(),
            _ => view_title(&self.view, &self.lists),
        };
        let fx = &self.fx;
        self.top.paint(cv, &mut self.text, &fill, Some(Mini { picture: None, title: &title }), bar, |h| fx.get(h), fx.get(Hit::More));
        if let Some(r) = self.top.field {
            hits.push((r, Hit::Search));
            let p = field::search_bar(cv, &mut self.text, r, &self.search, i18n::t("plugin.tasks.search.placeholder"), fx.get(Hit::Search), fx.get(Hit::SearchClear));
            hits.extend(p.clear.map(|c| (c, Hit::SearchClear)));
        }
    }

    fn paint_more(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        if self.top.bar.menu_open() {
            hits.extend(self.top.bar.menu_rows().map(|(r, i)| (r, Hit::MoreRow(i as u8))));
            let fill = self.fill();
            let fx = &self.fx;
            self.top.paint_menu(cv, &mut self.text, &fill, |i| fx.get(Hit::MoreRow(i as u8)));
        }
    }

    fn paint_rail(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let (Some(l), Some(r)) = (self.lay.rail, self.rail_view()) else { return };
        if self.panes.is_stacked() {
            still_tone(cv, (l.0, l.1, l.2, 190.0));
        } else {
            parts::side_ground(cv, l);
        }
        let muted = theme::current().color("palette.muted");
        self.scroll_rail.pane(cv, r);
        let off = self.scroll_rail.offset();
        let Tasks { nav, text, fx, view, lists_head, .. } = self;
        for (i, row) in nav.iter().enumerate() {
            if let Some(c) = clip((r.0 + parts::SIDE_PAD, r.1 + row.y - off, r.2 - 2.0 * parts::SIDE_PAD, NAV_H), r) {
                hits.push((c, Hit::Nav(i as u16)));
            }
        }
        clipped(cv, r, |cv| {
            for (i, row) in nav.iter().enumerate() {
                let rr = (r.0 + parts::SIDE_PAD, r.1 + row.y - off, r.2 - 2.0 * parts::SIDE_PAD, NAV_H);
                if !cv.visible(rr.0, rr.1, rr.2, rr.3) {
                    continue;
                }
                let ink = data::nav_row(cv, text, rr, &row.label, &row.badge, row.tone, row.view == *view, fx.get(Hit::Nav(i as u16)));
                icons::draw(cv, row.icon, rr.0 + NAV_ICON_X, rr.1 + NAV_H / 2.0, data::NAV_ICON, row.color.unwrap_or(ink));
            }
            let y = r.1 + lists_head.0 - off;
            text.draw(cv, &lists_head.1, r.0 + parts::SIDE_PAD + parts::ROW_PAD, lite_ui::text::baseline(y, theme::line(LISTS_H), parts::SMALL), parts::SMALL, Weight::Medium, muted);
        });
        self.scroll_rail.paint_bar(cv, r);
    }

    fn paint_stage(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let Some(r) = self.lay.stage else { return };
        let list = r;
        let th = theme::current();
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        let danger = th.color("palette.danger");
        let accent = th.accent_ink();
        let warn = th.color("tasks.warn");
        let pad = self.lay.pad;
        self.scroll_list.pane(cv, r);
        let off = self.scroll_list.offset().round();
        tone_down(cv, (r.0, r.1 - off, r.2, TONE_H));
        self.page.paint(cv, &mut self.text, -off);
        if self.rows.is_empty() {
            let (icon, key) = match self.view {
                View::Today => ("ui/check", "plugin.tasks.empty.today"),
                View::Completed => ("ui/check", "plugin.tasks.empty.completed"),
                _ => ("ui/list", "plugin.tasks.empty.list"),
            };
            let area = (r.0, r.1 + self.lay.list_y - off, r.2, (r.3 - self.lay.list_y - FOOT).max(160.0));
            self.empty.paint_in(cv, &mut self.text, area, icon, i18n::t(key), "");
        } else {
            for head in &self.heads {
                let (y, h) = (list.1 + head.y - off, theme::line(HEADING_H));
                if cv.visible(r.0, y, r.2, h) {
                    let mut x = r.0 + pad;
                    if head.overdue {
                        fill_circle(cv, x + 4.0, (y + h / 2.0).round(), 4.0, danger);
                        x += 18.0;
                    }
                    media::heading(cv, &mut self.text, x, lite_ui::text::baseline(y, h, media::HEADING), &head.label, r.0 + r.2 - pad - x);
                }
            }
            let first = self.rows.partition_point(|row| row.y + row.h < off);
            let selected = self.detail.as_ref().map(|d| d.task.id.as_str());
            for i in first..self.rows.len() {
                let row = &self.rows[i];
                let y = list.1 + row.y - off;
                if y > list.1 + list.3 {
                    break;
                }
                let rr = (r.0 + pad - parts::ROW_PAD, y, r.2 - 2.0 * (pad - parts::ROW_PAD), row.h);
                let x0 = rr.0 + parts::ROW_PAD;
                let mid = y + (row.h / 2.0).round();
                let check = (x0 - 4.0, mid - 15.0, 30.0, 30.0);
                let (row_hit, check_hit) = (Hit::Row(i as u32), Hit::Check(i as u32));
                if let Some(c) = clip(rr, list) {
                    hits.push((c, row_hit));
                }
                if let Some(c) = clip(check, list) {
                    hits.push((c, check_hit));
                }
                if !cv.visible(rr.0, rr.1, rr.2, rr.3) {
                    continue;
                }
                let task = &self.tasks[row.task];
                data::row_ground(cv, rr, selected == Some(task.id.as_str()), self.fx.get(row_hit));
                let (ring, width) = match row.priority {
                    1 => (Some(fade(accent, 0.6)), 1.5),
                    2 => (Some(warn), 1.5),
                    3 => (Some(danger), 2.0),
                    _ => (None, 1.5),
                };
                field::round_check(cv, x0 + 11.0, mid, 22.0, row.done, ring, width, self.fx.get(check_hit));
                let tx = rr.0 + ROW_TEXT;
                let tc = if row.done { muted } else { fg };
                let line = theme::line(20.3);
                let ty = y + (row.h - if row.chips.is_empty() { line } else { 2.0 * line }) / 2.0;
                self.text.draw(cv, &row.title, tx, lite_ui::text::baseline(ty, line, 14.0), 14.0, Weight::Medium, tc);
                if row.done {
                    fill_rect(cv, tx, (ty + line / 2.0).round(), row.title_w, 1.0, muted);
                }
                let cy = ty + line * 1.5;
                for chip in &row.chips {
                    let c = match chip.tone {
                        ChipTone::Muted => muted,
                        ChipTone::Today => accent,
                        ChipTone::Overdue => danger,
                        ChipTone::Rgb(c) => list_ink(c),
                    };
                    let bx = tx + chip.x;
                    icons::draw(cv, chip.icon, bx + 6.0, cy, 13.0, c);
                    if !chip.text.is_empty() {
                        self.text.draw(cv, &chip.text, bx + 17.0, lite_ui::text::baseline(ty + line, line, 14.0), parts::SMALL, Weight::Regular, c);
                    }
                }
                if !row.prio.is_empty() {
                    let pc = match row.priority {
                        1 => muted,
                        2 => warn,
                        _ => danger,
                    };
                    self.text.draw_right(cv, row.prio, rr.0 + rr.2 - parts::ROW_PAD, lite_ui::text::baseline(y, row.h, 14.0), 14.0, Weight::Bold, pc);
                }
            }
        }
        self.scroll_list.paint_bar(cv, (r.0, r.1 + top::H, r.2, r.3 - top::H));
        if !self.view.has_quick_add() {
            return;
        }
        let y = r.1 + self.lay.quick_y - off;
        let (field, add) = ((r.0 + pad, y, r.2 - 2.0 * pad - QUICK_H - 8.0, QUICK_H), (r.0 + r.2 - pad - QUICK_H, y, QUICK_H, QUICK_H));
        self.quick.paint(cv, &mut self.text, field, 14.0, i18n::t("plugin.tasks.quick.placeholder"));
        hits.push((field, Hit::Quick));
        IconButton::new("ui/plus").soft().paint(cv, (add.0 + 2.0, add.1 + 2.0, QUICK_H - 4.0, QUICK_H - 4.0), self.fx.get(Hit::QuickAdd));
        hits.push((add, Hit::QuickAdd));
        let mut x = field.0;
        let y = field.1 + field.3 + 7.0;
        for chip in &self.preview {
            if x + chip.w > r.0 + r.2 - pad {
                break;
            }
            fill_rrect(cv, x, y, chip.w, 24.0, th.round(12.0), data::selected_fill());
            icons::draw(cv, chip.icon, x + 15.0, y + 12.0, 13.0, muted);
            self.text.draw(cv, &chip.text, x + 27.0, lite_ui::text::baseline(y, 24.0, parts::SMALL), parts::SMALL, Weight::Regular, fg);
            x += chip.w + 6.0;
        }
    }

    fn paint_detail(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let Some(r) = self.lay.detail else { return };
        let Some(d) = &self.detail else { return };
        let th = theme::current();
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        let accent = th.color("palette.accent");
        let body = r;
        self.scroll_detail.pane(cv, r);
        let dy = body.1 - self.scroll_detail.offset().round();
        // Alone on the page it has the page's tone; beside the tasks it is on the page.
        if self.lay.back.is_some() {
            tone_down(cv, (r.0, dy, r.2, TONE_H));
        }
        let at = |rr: R| (rr.0, rr.1 + dy, rr.2, rr.3);
        let push = |hits: &mut Vec<(R, Hit)>, rr: R, h: Hit| {
            if let Some(c) = clip(rr, body) {
                hits.push((c, h));
            }
        };
        let label = |s: &mut Tasks, cv: &mut Canvas, x: f32, y: f32, key: &str| {
            s.text.draw(cv, i18n::t(key), x, y + dy, 12.0, Weight::Regular, muted);
        };
        // The screen rects first: painting borrows the text and the fields.
        let l = &d.lay;
        let (title, notes, due, time, prio, list, repeat) = (at(l.title), at(l.notes), at(l.due), at(l.time), at(l.prio), at(l.list), at(l.repeat));
        let every = l.every.map(at);
        let remind = at(l.remind);
        let remind_at = l.remind_at.map(at);
        let steps: Vec<R> = l.steps.iter().map(|s| at(*s)).collect();
        let step_add = at(l.step_add);
        let (when_y, prio_y, list_y, repeat_y, steps_y) = (l.when_label, l.prio_label, l.list_label, l.repeat_label, l.steps_head);
        let remind_on = !d.task.remind_at.is_empty();
        let priority = d.task.priority.clamp(0, 3) as usize;
        let (list_open, repeat_open, due_open) = match &self.popup {
            Some(Popup::Menu(MenuFor::List(_), _)) => (true, false, false),
            Some(Popup::Menu(MenuFor::Repeat, _)) => (false, true, false),
            Some(Popup::Date(_)) => (false, false, true),
            None => (false, false, false),
        };

        push(hits, title, Hit::DField(F::Title));
        push(hits, notes, Hit::DField(F::Notes));
        push(hits, due, Hit::DDue);
        push(hits, time, Hit::DField(F::Time));
        let pw = prio.2 / 4.0;
        for i in 0..4u8 {
            push(hits, (prio.0 + i as f32 * pw, prio.1, pw, prio.3), Hit::DPrio(i));
        }
        push(hits, list, Hit::DList);
        push(hits, repeat, Hit::DRepeat);
        if let Some(e) = every {
            push(hits, e, Hit::DField(F::Every));
        }
        push(hits, remind, Hit::DRemind);
        if let Some(ra) = remind_at {
            push(hits, ra, Hit::DField(F::RemindAt));
        }
        for (i, sr) in steps.iter().enumerate() {
            let k = i as u16;
            push(hits, (sr.0, sr.1, 26.0, sr.3), Hit::DStepCheck(k));
            push(hits, (sr.0 + 28.0, sr.1 + 2.0, sr.2 - 62.0, 30.0), Hit::DField(F::Step(k)));
            push(hits, (sr.0 + sr.2 - 30.0, sr.1 + 3.0, 28.0, 28.0), Hit::DStepRemove(k));
        }
        push(hits, step_add, Hit::DField(F::StepAdd));

        if cv.visible(body.0, body.1, body.2, body.3) {
            if let Some(d) = &mut self.detail {
                d.title.paint(cv, &mut self.text, title, 16.0, i18n::t("plugin.tasks.field.title"));
                d.notes.set_rect(notes, &self.text);
                d.notes.paint(cv, &mut self.text, i18n::t("plugin.tasks.field.notes"));
            }
            label(self, cv, due.0, when_y, "plugin.tasks.field.due");
            label(self, cv, time.0, when_y, "plugin.tasks.field.time");
            if let Some(d) = &mut self.detail {
                Select::new(&d.due_label).icon(lite_ui::icons::calendar).open(due_open).paint(cv, &mut self.text, due, self.fx.get(Hit::DDue));
                d.time.paint(cv, &mut self.text, time, 13.5, "--:--");
            }
            label(self, cv, prio.0, prio_y, "plugin.tasks.field.priority");
            let labels = [model::priority_label(0), model::priority_label(1), model::priority_label(2), model::priority_label(3)];
            let fx = &self.fx;
            widgets::segmented(cv, &mut self.text, prio, &labels, priority, |i| fx.get(Hit::DPrio(i as u8)));
            label(self, cv, list.0, list_y, "plugin.tasks.field.list");
            label(self, cv, repeat.0, repeat_y, "plugin.tasks.field.repeat");
            if let Some(e) = every {
                label(self, cv, e.0, repeat_y, "plugin.tasks.field.every");
            }
            if let Some(d) = &mut self.detail {
                Select::new(&d.list_label).open(list_open).paint(cv, &mut self.text, list, self.fx.get(Hit::DList));
                Select::new(&d.repeat_label).open(repeat_open).paint(cv, &mut self.text, repeat, self.fx.get(Hit::DRepeat));
                if let Some(e) = every {
                    d.every.paint(cv, &mut self.text, e, 13.5, "1");
                }
            }
            // Remind me: a switch row.
            widgets::highlight(cv, remind, th.num("style.control_radius"), 0.06, self.fx.get(Hit::DRemind));
            icons::draw(cv, Icon::Reminder, remind.0 + 12.0, remind.1 + 18.0, 16.0, if remind_on { accent } else { muted });
            self.text.draw(cv, i18n::t("plugin.tasks.field.remind"), remind.0 + 30.0, baseline(remind, 13.5), 13.5, Weight::Regular, fg);
            widgets::switch(cv, remind.0 + remind.2 - widgets::SWITCH_W - 6.0, remind.1 + (remind.3 - widgets::SWITCH_H) / 2.0, if remind_on { 1.0 } else { 0.0 });
            // Steps.
            if let Some(d) = &mut self.detail {
                if let Some(ra) = remind_at {
                    d.remind_at.paint(cv, &mut self.text, ra, 13.5, "");
                }
                let sh = theme::line(HEADING_H);
                media::heading(cv, &mut self.text, step_add.0, lite_ui::text::baseline(steps_y + dy, sh, media::HEADING), &d.steps_head, step_add.2);
                for (i, sr) in steps.iter().enumerate() {
                    let k = i as u16;
                    let Some(s) = d.steps.get(i) else { break };
                    field::checkbox(cv, (sr.0 + 2.0, sr.1 + 8.0, 18.0, 18.0), s.done, self.fx.get(Hit::DStepCheck(k)));
                    let tr = (sr.0 + 28.0, sr.1 + 2.0, sr.2 - 62.0, 30.0);
                    match &d.step_edit {
                        Some((j, f)) if *j == i => f.paint(cv, &mut self.text, tr, 13.5, ""),
                        _ => {
                            let c = if s.done { muted } else { fg };
                            let base = baseline(tr, 13.5);
                            self.text.draw(cv, &s.fitted, tr.0, base, 13.5, Weight::Regular, c);
                            if s.done {
                                let w = self.text.width(&s.fitted, 13.5, Weight::Regular);
                                fill_rect(cv, tr.0, base - 4.5, w, 1.0, muted);
                            }
                        }
                    }
                    IconButton::new("ui/close").size(16.0).color(muted).paint(cv, (sr.0 + sr.2 - 30.0, sr.1 + 3.0, 28.0, 28.0), self.fx.get(Hit::DStepRemove(k)));
                }
                d.step_add.paint(cv, &mut self.text, step_add, 13.5, i18n::t("plugin.tasks.action.addSubtask"));
            }
        }
        self.scroll_detail.paint_bar(cv, (r.0, r.1 + top::H, r.2, r.3 - top::H));
    }

    fn reminder_rect(&self, i: usize) -> R {
        let w = REM_W.min(self.w - 24.0);
        (self.w - w - 12.0, top::H + 6.0 + i as f32 * (REM_H + 8.0), w, REM_H)
    }

    fn reminders_area(&self) -> R {
        let n = self.reminders.len().clamp(1, 3) as f32;
        let r = self.reminder_rect(0);
        (r.0 - 14.0, r.1 - 14.0, r.2 + 28.0, n * (REM_H + 8.0) + 28.0)
    }

    fn paint_reminders(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        if self.reminders.is_empty() {
            return;
        }
        let th = theme::current();
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        let accent = th.color("palette.accent");
        for i in 0..self.reminders.len().min(3) {
            let k = i as u8;
            let r = self.reminder_rect(i);
            let close = (r.0 + r.2 - 36.0, r.1 + 6.0, 30.0, 30.0);
            let bw = (r.2 - 36.0) / 2.0;
            let done = (r.0 + 12.0, r.1 + r.3 - 42.0, bw, 30.0);
            let snooze = (r.0 + 24.0 + bw, r.1 + r.3 - 42.0, bw, 30.0);
            hits.push((r, Hit::Modal));
            hits.push((close, Hit::RemClose(k)));
            hits.push((done, Hit::RemDone(k)));
            hits.push((snooze, Hit::RemSnooze(k)));
            if !cv.visible(r.0 - 12.0, r.1 - 12.0, r.2 + 24.0, r.3 + 24.0) {
                continue;
            }
            glass::card(cv, glass::Kind::Menu, r, th.round(16.0), th.color("control.menu"));
            icons::draw(cv, Icon::Reminder, r.0 + 22.0, r.1 + 20.0, 16.0, accent);
            self.text.draw(cv, i18n::t("plugin.tasks.notify.reminder"), r.0 + 36.0, r.1 + 24.0, 12.0, Weight::Medium, accent);
            let rem = &self.reminders[i];
            self.text.draw(cv, &rem.title, r.0 + 14.0, r.1 + 46.0, 14.0, Weight::Medium, fg);
            if !rem.sub.is_empty() {
                self.text.draw(cv, &rem.sub, r.0 + 14.0, r.1 + 63.0, 12.0, Weight::Regular, muted);
            }
            IconButton::new("ui/close").size(16.0).color(muted).paint(cv, (close.0, close.1, 30.0, 30.0), self.fx.get(Hit::RemClose(k)));
            widgets::button(cv, &mut self.text, done, i18n::t("plugin.tasks.notify.done"), widgets::ButtonKind::Primary, self.fx.get(Hit::RemDone(k)));
            widgets::button(cv, &mut self.text, snooze, i18n::t("plugin.tasks.notify.snooze"), widgets::ButtonKind::Secondary, self.fx.get(Hit::RemSnooze(k)));
        }
    }

    fn paint_snack(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let Some(s) = &self.snack else { return };
        let action = s.undo.as_ref().map(|_| i18n::t("plugin.tasks.action.undo"));
        hits.push((s.lay.pill, Hit::Modal));
        if let Some(a) = s.lay.action {
            hits.push((a, Hit::SnackAction));
        }
        let accent = theme::current().color("palette.accent");
        s.lay.paint(cv, &mut self.text, action, self.fx.get(Hit::SnackAction), |cv, x, y| icons::draw(cv, Icon::Undo, x, y, 15.0, accent));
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
            Some(Popup::Date(p)) => {
                hits.push(((0.0, 0.0, self.w, self.h), Hit::Modal));
                for (rr, part) in p.parts() {
                    hits.push((rr, Hit::Pick(part)));
                }
                let names: [&str; 7] = std::array::from_fn(model::weekday_name);
                let fx = &self.fx;
                p.paint(cv, &mut self.text, &names, |part| fx.get(Hit::Pick(part)), |cv, x, y, next| {
                    icons::draw(cv, if next { Icon::ChevronRight } else { Icon::Back }, x, y, 18.0, fg)
                });
            }
            None => {}
        }
    }

    fn dialog_rect(&self) -> R {
        match &self.dialog {
            Some(Dialog::Confirm { lines, .. }) => dialog::place((self.w, self.h), 380.0, 158.0 + lines.len() as f32 * lite_ui::theme::line(20.0)),
            _ => dialog::place((self.w, self.h), 400.0, 356.0),
        }
    }

    fn paint_dialog(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        if self.dialog.is_none() {
            return;
        }
        let th = theme::current();
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        let accent = th.color("palette.accent");
        let r = self.dialog_rect();
        hits.push(((0.0, 0.0, self.w, self.h), Hit::Modal));
        let win = (self.w, self.h);
        let button_labels: [&str; 2] = match &mut self.dialog {
            Some(Dialog::Confirm { lines, button, .. }) => {
                let body = dialog::frame(cv, &mut self.text, win, r, i18n::t("plugin.tasks.app"));
                for (i, line) in lines.iter().enumerate() {
                    self.text.draw(cv, line, body.0, body.1 + 16.0 + i as f32 * lite_ui::theme::line(20.0), 14.0, Weight::Regular, fg);
                }
                [i18n::t("plugin.tasks.list.cancel"), i18n::t(button)]
            }
            Some(Dialog::List { title, name, color, icon, .. }) => {
                let body = dialog::frame(cv, &mut self.text, win, r, i18n::t(title));
                self.text.draw(cv, i18n::t("plugin.tasks.list.name"), body.0, body.1 + 10.0, 12.0, Weight::Regular, muted);
                let field = (body.0, body.1 + 18.0, body.2, 36.0);
                name.paint(cv, &mut self.text, field, 14.0, i18n::t("plugin.tasks.list.namePlaceholder"));
                hits.push((field, Hit::DlgName));
                self.text.draw(cv, i18n::t("plugin.tasks.list.color"), body.0, body.1 + 84.0, 12.0, Weight::Regular, muted);
                let sy = body.1 + 110.0;
                let step = ((body.2 - 26.0) / 9.0).min(34.0);
                for i in 0..=LIST_COLORS.len() {
                    let cxs = body.0 + 13.0 + i as f32 * step;
                    let rr = (cxs - 15.0, sy - 15.0, 30.0, 30.0);
                    hits.push((rr, Hit::DlgColor(i as u8)));
                    if i == *color {
                        fill_ring(cv, (rr.0, rr.1, 30.0, 30.0, 15.0), (rr.0 + 2.0, rr.1 + 2.0, 26.0, 26.0, 13.0), accent);
                    } else {
                        widgets::highlight(cv, rr, 15.0, 0.1, self.fx.get(Hit::DlgColor(i as u8)));
                    }
                    if i == 0 {
                        // No colour: an empty ring.
                        fill_ring(cv, (cxs - 10.0, sy - 10.0, 20.0, 20.0, 10.0), (cxs - 8.5, sy - 8.5, 17.0, 17.0, 8.5), muted);
                    } else {
                        fill_circle(cv, cxs, sy, 10.0, rgb(LIST_COLORS[i - 1].1));
                    }
                }
                self.text.draw(cv, i18n::t("plugin.tasks.list.icon"), body.0, body.1 + 148.0, 12.0, Weight::Regular, muted);
                let iy = body.1 + 178.0;
                let istep = ((body.2 - 36.0) / 7.0).min(44.0);
                for (i, (name, _)) in LIST_ICONS.iter().enumerate() {
                    let cxs = body.0 + 18.0 + i as f32 * istep;
                    let rr = (cxs - 18.0, iy - 18.0, 36.0, 36.0);
                    hits.push((rr, Hit::DlgIcon(i as u8)));
                    let on = i == *icon;
                    let ring = if on { accent } else { th.color("control.separator") };
                    fill_ring(cv, (rr.0, rr.1, 36.0, 36.0, 18.0), (rr.0 + 1.0, rr.1 + 1.0, 34.0, 34.0, 17.0), ring);
                    if on {
                        fill_ring(cv, (rr.0 - 4.0, rr.1 - 4.0, 44.0, 44.0, 22.0), (rr.0 - 2.0, rr.1 - 2.0, 40.0, 40.0, 20.0), accent);
                    }
                    widgets::highlight(cv, rr, 18.0, 0.1, self.fx.get(Hit::DlgIcon(i as u8)));
                    icons::draw(cv, Icon::from_name(name), cxs, iy, 18.0, if on { fg } else { muted });
                }
                [i18n::t("plugin.tasks.list.cancel"), i18n::t("plugin.tasks.list.save")]
            }
            None => return,
        };
        let bs = dialog::buttons(&self.text, r, &button_labels);
        for (i, b) in bs.iter().enumerate() {
            let kind = if i == 1 { widgets::ButtonKind::Primary } else { widgets::ButtonKind::Secondary };
            widgets::button(cv, &mut self.text, *b, button_labels[i], kind, self.fx.get(Hit::DlgButton(i as u8)));
            hits.push((*b, Hit::DlgButton(i as u8)));
        }
    }

    // ---------- Focus and fields ----------

    fn focus_hit(f: Focus) -> Option<Hit> {
        Some(match f {
            Focus::None => return None,
            Focus::Search => Hit::Search,
            Focus::Quick => Hit::Quick,
            Focus::D(f) => Hit::DField(f),
            Focus::DlgName => Hit::DlgName,
        })
    }

    fn set_focus(&mut self, cx: &mut Cx<Self>, f: Focus) {
        if f == self.focus {
            return;
        }
        let old = self.focus;
        self.blur(cx);
        self.focus = f;
        match f {
            Focus::Search => {
                self.search.focused = true;
                self.layout_top();
                cx.mark_area(self.id, self.top.area());
            }
            Focus::Quick => self.quick.focused = true,
            Focus::D(F::Notes) => {
                if let Some(d) = &mut self.detail {
                    d.notes.focused = true;
                }
            }
            Focus::D(df) => {
                if let Some(field) = self.detail.as_mut().and_then(|d| d.field(df)) {
                    field.focused = true;
                }
            }
            Focus::DlgName => {
                if let Some(Dialog::List { name, .. }) = &mut self.dialog {
                    name.focused = true;
                }
            }
            Focus::None => {}
        }
        for h in [Self::focus_hit(old), Self::focus_hit(f)].into_iter().flatten() {
            self.mark_hit(cx, h);
        }
    }

    /// Leaves the focused field, saving what it holds.
    fn blur(&mut self, cx: &mut Cx<Self>) {
        let f = std::mem::replace(&mut self.focus, Focus::None);
        self.quick.focused = false;
        if std::mem::replace(&mut self.search.focused, false) {
            self.layout_top();
            cx.mark_area(self.id, self.top.area());
        }
        if let Some(Dialog::List { name, .. }) = &mut self.dialog {
            name.focused = false;
        }
        if let Some(h) = Self::focus_hit(f) {
            self.mark_hit(cx, h);
        }
        let Focus::D(df) = f else { return };
        let Some(d) = &mut self.detail else { return };
        d.notes.focused = false;
        if let Some(field) = d.field(df) {
            field.focused = false;
        }
        match df {
            F::Title => {
                let t = d.title.text().trim().to_string();
                if t.is_empty() {
                    let old = d.task.title.clone();
                    d.title.set(&old);
                    self.pending.remove("title");
                } else if t != d.task.title {
                    self.pending.insert("title".into(), json!(t));
                }
                self.flush_save();
                cx.mark(self.id);
            }
            F::Notes => {
                if d.notes.text() != d.task.notes {
                    self.pending.insert("notes".into(), json!(d.notes.text()));
                }
                self.flush_save();
                cx.mark(self.id);
            }
            F::Time => match dates::normalize_time(d.time.text()) {
                Ok(n) if n != d.task.due_time => self.save(cx, json!({ "due_time": n })),
                _ => {
                    let old = d.task.due_time.clone();
                    d.time.set(&old);
                }
            },
            F::Every => {
                let n: i64 = d.every.text().parse().unwrap_or(1).clamp(1, 999);
                if !d.task.repeat_unit.is_empty() && n != d.task.repeat_interval {
                    let unit = d.task.repeat_unit.clone();
                    self.save(cx, json!({ "repeat": { "unit": unit, "interval": n } }));
                } else {
                    let old = d.task.repeat_interval.max(1).to_string();
                    d.every.set(&old);
                }
            }
            F::RemindAt => {
                let t = d.remind_at.text().trim().to_string();
                if !t.is_empty() && t != moment_text(&d.task.remind_at) {
                    self.save(cx, json!({ "remind_at": t }));
                } else {
                    let old = moment_text(&d.task.remind_at);
                    d.remind_at.set(&old);
                }
            }
            F::Step(i) => {
                if let Some((j, field)) = d.step_edit.take() {
                    let t = field.text().trim().to_string();
                    if j == i as usize && !t.is_empty() && d.steps.get(j).is_some_and(|s| s.title != t) {
                        d.steps[j].title = t;
                        let steps = d.steps_json();
                        self.save(cx, json!({ "subtasks": steps }));
                    } else {
                        self.layout_detail();
                    }
                }
            }
            F::StepAdd => {}
        }
        self.mark_detail(cx);
    }

    // ---------- Saving ----------

    /// Saves typed fields now.
    fn flush_save(&mut self) {
        self.save_at = None;
        if self.pending.is_empty() {
            return;
        }
        let patch = Value::Object(std::mem::take(&mut self.pending));
        self.apply(patch);
    }

    /// Saves `patch` to the open task now (with any typed fields), then repaints.
    fn save(&mut self, cx: &mut Cx<Self>, patch: Value) {
        if let Value::Object(m) = patch {
            self.pending.extend(m);
        }
        self.flush_save();
        cx.mark(self.id);
    }

    fn apply(&mut self, patch: Value) {
        let Some(id) = self.detail.as_ref().map(|d| d.task.id.clone()) else { return };
        let now = dates::now_local();
        let res = TaskInput::from_json(&patch, &self.db, USER, now).and_then(|input| store::update_task(&self.db, USER, &id, &input, now));
        let task = match res {
            Ok(task) => {
                notify_widgets();
                self.reload();
                Some(task)
            }
            Err(e) => {
                self.fail("plugin.tasks.toast.saveFailed", e);
                store::get_task(&self.db, USER, &id).ok().flatten()
            }
        };
        if let Some(task) = task {
            let focus = self.focus;
            if let Some(d) = &mut self.detail {
                d.refresh(task, &self.lists, focus, &self.text);
            }
        }
        self.layout_detail();
    }

    // ---------- Actions ----------

    fn open_task(&mut self, cx: &mut Cx<Self>, id: &str) {
        if self.detail.as_ref().is_some_and(|d| d.task.id == id) {
            return;
        }
        self.blur(cx);
        self.flush_save();
        match store::get_task(&self.db, USER, id) {
            Ok(Some(task)) => {
                // A detail slid in over the stage needs the whole layout.
                let slid = self.panes.show(Pane::Detail);
                let had = self.detail.is_some() && !slid;
                self.detail = Some(Detail::new(task, &self.lists, &self.text));
                self.scroll_detail.reset();
                self.popup = None;
                if had {
                    self.layout_detail();
                    self.mark_detail(cx);
                    self.mark_stage(cx);
                } else {
                    self.relayout(cx);
                }
                self.reveal_selected();
            }
            Ok(None) => {}
            Err(e) => self.fail("plugin.tasks.toast.loadFailed", e),
        }
    }

    fn close_detail(&mut self, cx: &mut Cx<Self>) {
        self.blur(cx);
        self.flush_save();
        self.detail = None;
        self.popup = None;
        self.panes.close(Pane::Detail);
        self.panes.settle();
        self.relayout(cx);
    }

    fn reveal_selected(&mut self) {
        let Some(id) = self.detail.as_ref().map(|d| d.task.id.as_str()) else { return };
        if let Some(row) = self.rows.iter().find(|r| self.tasks[r.task].id == id) {
            self.scroll_list.reveal((row.y - top::H - 8.0).max(0.0), row.y + row.h + 8.0);
        }
    }

    fn toast(&mut self, message: String, undo: Option<String>) {
        if let Some(old) = &self.snack {
            self.snack_marks.push(inflate(old.lay.pill, 14.0));
        }
        let lay = Snack::layout(&self.text, (self.w, self.h), &message, undo.as_ref().map(|_| i18n::t("plugin.tasks.action.undo")));
        self.snack_marks.push(inflate(lay.pill, 14.0));
        self.snack = Some(Snackbar { message, undo, until: Instant::now() + Duration::from_secs(6), lay });
    }

    fn hide_snack(&mut self, cx: &mut Cx<Self>) {
        if let Some(s) = self.snack.take() {
            cx.mark_area(self.id, inflate(s.lay.pill, 14.0));
        }
    }

    fn toggle_done(&mut self, cx: &mut Cx<Self>, id: &str) {
        let done = match self.tasks.iter().find(|t| t.id == id).or(self.detail.as_ref().map(|d| &d.task).filter(|t| t.id == id)) {
            Some(t) => !t.is_done(),
            None => return,
        };
        self.flush_save();
        let now = dates::now_local();
        match store::set_completed(&self.db, USER, id, done, now) {
            Ok((task, next)) => {
                notify_widgets();
                // The row changes in place; the view reloads a moment later, so a
                // completed task is seen checked before it leaves.
                if let Some(i) = self.tasks.iter().position(|t| t.id == id) {
                    self.tasks[i] = task.clone();
                    if let Some(ri) = self.rows.iter().position(|r| r.task == i) {
                        self.rows[ri].done = task.is_done();
                        self.mark_hit(cx, Hit::Row(ri as u32));
                    }
                }
                let focus = self.focus;
                if let Some(d) = self.detail.as_mut().filter(|d| d.task.id == id) {
                    d.refresh(task.clone(), &self.lists, focus, &self.text);
                    self.mark_detail(cx);
                }
                self.load_lists();
                self.rebuild_rail();
                self.mark_rail(cx);
                if done {
                    let mut msg = i18n::tf("plugin.tasks.toast.completed", &[("title", &task.title)]);
                    if let Some(n) = next.filter(|n| !n.due_date.is_empty()) {
                        let (d, _) = model::due_info(&n, now.date(), false);
                        msg = format!("{msg} · {}", i18n::tf("plugin.tasks.toast.next", &[("date", &d)]));
                    }
                    self.toast(msg, Some(task.id.clone()));
                } else {
                    self.hide_snack(cx);
                }
                self.reload_at = Some(Instant::now() + Duration::from_millis(1200));
            }
            Err(e) => self.fail("plugin.tasks.toast.saveFailed", e),
        }
    }

    fn undo(&mut self, cx: &mut Cx<Self>, id: &str) {
        self.hide_snack(cx);
        let now = dates::now_local();
        match store::set_completed(&self.db, USER, id, false, now) {
            Ok((task, _)) => {
                notify_widgets();
                let focus = self.focus;
                if let Some(d) = self.detail.as_mut().filter(|d| d.task.id == id) {
                    d.refresh(task, &self.lists, focus, &self.text);
                }
                self.reload_view(cx);
                cx.mark(self.id);
            }
            Err(e) => self.fail("plugin.tasks.toast.saveFailed", e),
        }
    }

    /// Reloads and repaints the panes when what they show changed.
    /// Another process changed the data: reload, and show the open task as stored
    /// unless an edit of it is waiting to be saved.
    fn refresh_from_outside(&mut self, cx: &mut Cx<Self>) {
        self.reload_view(cx);
        // A reminder whose task was completed or deleted elsewhere goes away.
        if !self.reminders.is_empty() {
            let before = self.reminders.len();
            let area = self.reminders_area();
            let db = &self.db;
            self.reminders.retain(|r| store::get_task(db, USER, &r.id).ok().flatten().is_some_and(|t| !t.is_done()));
            if self.reminders.len() != before {
                self.fx.reset();
                cx.mark_area(self.id, area);
            }
        }
        if !self.pending.is_empty() {
            return;
        }
        let Some(id) = self.detail.as_ref().map(|d| d.task.id.clone()) else { return };
        match store::get_task(&self.db, USER, &id) {
            Ok(Some(task)) => {
                let focus = self.focus;
                if let Some(d) = self.detail.as_mut() {
                    d.refresh(task, &self.lists, focus, &self.text);
                }
                self.mark_detail(cx);
            }
            Ok(None) => {
                self.detail = None;
                self.relayout(cx);
            }
            Err(_) => {}
        }
    }

    /// Shows a task in its list, opened (LiteAura's `plugin:focus`).
    fn focus_task(&mut self, cx: &mut Cx<Self>, id: &str) {
        let Ok(Some(task)) = store::get_task(&self.db, USER, id) else { return };
        if task.is_done() {
            self.show_completed = true;
        }
        self.go(cx, View::List(task.list_id.clone()));
        self.open_task(cx, id);
    }

    fn reload_view(&mut self, cx: &mut Cx<Self>) {
        self.reload_at = None;
        if self.reload() {
            self.fx.reset();
            self.mark_stage(cx);
            self.mark_rail(cx);
            self.mark_detail(cx);
        }
    }

    fn quick_add(&mut self, cx: &mut Cx<Self>) {
        let text = self.quick.text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let now = dates::now_local();
        let p = parse::parse_quick(&text, now);
        // Parsed fields win over the view's defaults: "#work tomorrow" typed in
        // Today still lands in Work, due tomorrow.
        let mut body = json!({ "quick": text });
        if let View::List(id) = &self.view {
            if p.list.is_none() {
                body["list_id"] = json!(id);
            }
        }
        if self.view == View::Today && p.due_date.is_none() && p.due_time.is_none() {
            body["due_date"] = json!(dates::fmt_date(now.date()));
        }
        match TaskInput::from_json(&body, &self.db, USER, now).and_then(|i| store::create_task(&self.db, USER, &i, now)) {
            Ok(task) => {
                notify_widgets();
                self.quick.set("");
                self.preview.clear();
                self.reload();
                self.rebuild();
                let (top, h) = (self.scroll_list.offset(), self.h);
                let seen = self.rows.iter().any(|r| self.tasks[r.task].id == task.id && r.y + r.h <= top + h);
                if !seen {
                    // In another list, or under what shows: say where it went, and stay
                    // at the field for the next one.
                    let name = model::list_name(&task.list_id, &task.list_name);
                    self.toast(i18n::tf("plugin.tasks.toast.addedElsewhere", &[("list", &name)]), None);
                }
                self.fx.reset();
                cx.mark(self.id);
            }
            Err(e) => self.fail("plugin.tasks.toast.saveFailed", e),
        }
    }

    fn new_task(&mut self, cx: &mut Cx<Self>) {
        if !self.view.has_quick_add() {
            self.go(cx, View::List(INBOX.into()));
        }
        if !self.pane_live(Pane::Stage) {
            if self.detail.is_some() {
                self.close_detail(cx);
            }
            self.panes.show(Pane::Stage);
            self.panes.settle();
            self.relayout(cx);
        }
        self.scroll_list.reset();
        self.mark_stage(cx);
        self.set_focus(cx, Focus::Quick);
    }

    fn open_list_dialog(&mut self, cx: &mut Cx<Self>, id: Option<String>) {
        self.blur(cx);
        let list = id.as_ref().and_then(|i| self.lists.iter().find(|l| &l.id == i));
        let mut name = TextField::new(list.map(|l| l.name.as_str()).unwrap_or(""));
        name.max_len = 60;
        let color = list.and_then(|l| LIST_COLORS.iter().position(|(n, _)| *n == l.color)).map(|i| i + 1).unwrap_or(0);
        let icon = list.and_then(|l| LIST_ICONS.iter().position(|(n, _)| *n == l.icon)).unwrap_or(0);
        let title = if id.is_some() { "plugin.tasks.action.editList" } else { "plugin.tasks.action.newList" };
        self.dialog = Some(Dialog::List { id, title, name, color, icon });
        self.popup = None;
        self.fx.reset();
        self.set_focus(cx, Focus::DlgName);
        cx.mark(self.id);
    }

    fn confirm(&mut self, cx: &mut Cx<Self>, action: Confirm) {
        self.blur(cx);
        let (msg, button) = match &action {
            Confirm::DeleteTask(id) => {
                let title = self
                    .detail
                    .as_ref()
                    .filter(|d| &d.task.id == id)
                    .map(|d| d.task.title.clone())
                    .or_else(|| self.tasks.iter().find(|t| &t.id == id).map(|t| t.title.clone()))
                    .unwrap_or_default();
                (i18n::tf("plugin.tasks.confirm.deleteTask", &[("title", &title)]), "plugin.tasks.action.delete")
            }
            Confirm::DeleteList(id) => {
                let name = self.lists.iter().find(|l| &l.id == id).map(|l| l.name.clone()).unwrap_or_default();
                (i18n::tf("plugin.tasks.confirm.deleteList", &[("name", &name)]), "plugin.tasks.action.deleteList")
            }
        };
        let max = 380.0f32.min(self.w - 24.0) - 36.0;
        let mut ranges = Vec::new();
        self.text.wrap(&msg, 14.0, Weight::Regular, max, &mut ranges);
        let lines = ranges.iter().map(|&(a, b)| msg[a..b].to_string()).collect();
        self.dialog = Some(Dialog::Confirm { lines, action, button });
        self.popup = None;
        self.fx.reset();
        cx.mark(self.id);
    }

    fn close_dialog(&mut self, cx: &mut Cx<Self>) {
        if self.focus == Focus::DlgName {
            self.focus = Focus::None;
        }
        self.dialog = None;
        self.fx.reset();
        cx.mark(self.id);
    }

    /// The dialog's main button.
    fn dialog_ok(&mut self, cx: &mut Cx<Self>) {
        match self.dialog.take() {
            Some(Dialog::Confirm { action: Confirm::DeleteTask(id), .. }) => {
                self.close_dialog(cx);
                if self.detail.as_ref().is_some_and(|d| d.task.id == id) {
                    self.pending.clear();
                    self.detail = None;
                }
                match store::delete_task(&self.db, USER, &id) {
                    Ok(_) => {
                        notify_widgets();
                        self.reload();
                        self.toast(i18n::t("plugin.tasks.toast.deleted").to_string(), None);
                    }
                    Err(e) => self.fail("plugin.tasks.toast.saveFailed", e),
                }
                self.relayout(cx);
            }
            Some(Dialog::Confirm { action: Confirm::DeleteList(id), .. }) => {
                self.close_dialog(cx);
                match store::delete_list(&self.db, USER, &id, false) {
                    Ok(_) => {
                        notify_widgets();
                        self.go(cx, View::List(INBOX.into()));
                        self.toast(i18n::t("plugin.tasks.toast.listDeleted").to_string(), None);
                    }
                    Err(e) => self.fail("plugin.tasks.toast.saveFailed", e),
                }
            }
            Some(Dialog::List { id, title, name, color, icon }) => {
                let value = name.text().trim().to_string();
                if value.is_empty() {
                    self.dialog = Some(Dialog::List { id, title, name, color, icon });
                    return;
                }
                let c = if color == 0 { "" } else { LIST_COLORS[color - 1].0 };
                let ic = LIST_ICONS[icon].0;
                let res = match &id {
                    Some(id) => store::update_list(&self.db, USER, id, Some(&value), Some(c), Some(ic)),
                    None => store::create_list(&self.db, USER, &value, c, ic),
                };
                match res {
                    Ok(list) => {
                        notify_widgets();
                        self.close_dialog(cx);
                        self.go(cx, View::List(list.id));
                    }
                    Err(e) => {
                        self.dialog = Some(Dialog::List { id, title, name, color, icon });
                        self.fail("plugin.tasks.toast.saveFailed", e);
                        cx.mark(self.id);
                    }
                }
            }
            None => {}
        }
    }

    fn open_popup(&mut self, cx: &mut Cx<Self>, which: Hit) {
        self.blur(cx);
        let Some(anchor) = self.rect_of(which) else { return };
        let Some(d) = &self.detail else { return };
        let bounds = (self.w, self.h);
        self.popup = match which {
            Hit::DList => {
                let ids: Vec<String> = self.lists.iter().map(|l| l.id.clone()).collect();
                let names: Vec<String> = self.lists.iter().map(|l| model::list_name(&l.id, &l.name)).collect();
                let sel = ids.iter().position(|i| *i == d.task.list_id);
                Some(Popup::Menu(MenuFor::List(ids), Menu::open(&self.text, &names, sel, anchor, bounds)))
            }
            Hit::DRepeat => {
                let mut names = vec![i18n::t("plugin.tasks.repeat.none").to_string()];
                names.extend(REPEAT_UNITS.iter().map(|u| model::repeat_label(u, 1)));
                let sel = REPEAT_UNITS.iter().position(|u| *u == d.task.repeat_unit).map(|i| i + 1).unwrap_or(0);
                Some(Popup::Menu(MenuFor::Repeat, Menu::open(&self.text, &names, Some(sel), anchor, bounds)))
            }
            Hit::DDue => {
                let today = dates::now_local().date();
                let sel = dates::parse_date(&d.task.due_date);
                let shortcuts = ["plugin.tasks.date.today", "plugin.tasks.date.tomorrow", "plugin.tasks.date.noDate"]
                    .iter()
                    .map(|k| i18n::t(k).to_string())
                    .collect();
                let mut p = DatePicker::open(&self.text, sel.map(to_date), to_date(today), anchor, bounds, shortcuts);
                p.title = picker_title(p.month);
                Some(Popup::Date(p))
            }
            _ => None,
        };
        self.fx.reset();
        cx.mark(self.id);
    }

    fn close_popup(&mut self, cx: &mut Cx<Self>) {
        self.popup = None;
        self.fx.reset();
        cx.mark(self.id);
    }

    fn menu_pick(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(Popup::Menu(kind, _)) = self.popup.take() else { return };
        self.fx.reset();
        let patch = match kind {
            MenuFor::List(ids) => ids.get(i).map(|id| json!({ "list_id": id })),
            MenuFor::Repeat => {
                let n: i64 = self.detail.as_ref().and_then(|d| d.every.text().parse().ok()).unwrap_or(1).clamp(1, 999);
                Some(if i == 0 { json!({ "repeat": "none" }) } else { json!({ "repeat": { "unit": REPEAT_UNITS[i - 1], "interval": n } }) })
            }
        };
        if let Some(p) = patch {
            self.save(cx, p);
        }
        cx.mark(self.id);
    }

    fn pick(&mut self, cx: &mut Cx<Self>, part: Part) {
        let Some(Popup::Date(p)) = &mut self.popup else { return };
        let today = dates::now_local().date();
        let date = match part {
            Part::Prev | Part::Next => {
                p.step(if part == Part::Next { 1 } else { -1 });
                p.title = picker_title(p.month);
                let r = p.rect;
                cx.mark_area(self.id, inflate(r, 14.0));
                return;
            }
            Part::Day(d) => from_date(d),
            Part::Shortcut(0) => Some(today),
            Part::Shortcut(1) => today.succ_opt(),
            Part::Shortcut(_) => None,
        };
        self.popup = None;
        self.fx.reset();
        self.save(cx, json!({ "due_date": date.map(dates::fmt_date).unwrap_or_default() }));
    }

    fn toggle_remind(&mut self, cx: &mut Cx<Self>) {
        let Some(d) = &self.detail else { return };
        let patch = if !d.task.remind_at.is_empty() {
            json!({ "remind": false })
        } else if !d.task.due_date.is_empty() {
            json!({ "remind": true })
        } else {
            let at = dates::now_local() + chrono::Duration::minutes(60);
            json!({ "remind_at": dates::fmt_moment(at) })
        };
        self.save(cx, patch);
    }

    /// Moves the open task one place up or down in its list.
    fn reorder(&mut self, cx: &mut Cx<Self>, delta: i32) {
        if !matches!(self.view, View::List(_)) {
            return;
        }
        let Some(id) = self.detail.as_ref().map(|d| d.task.id.clone()) else { return };
        let ids: Vec<String> = self.tasks.iter().filter(|t| !t.is_done()).map(|t| t.id.clone()).collect();
        let next = model::step_id(&ids, &id, delta);
        if next == ids {
            return;
        }
        if let Err(e) = store::reorder(&self.db, USER, &next, None) {
            return self.fail("plugin.tasks.toast.saveFailed", e);
        }
        notify_widgets();
        self.reload_view(cx);
        self.reveal_selected();
    }

    /// Opens the task `delta` rows away from the open one.
    fn step_selection(&mut self, cx: &mut Cx<Self>, delta: i32) {
        if self.rows.is_empty() {
            return;
        }
        let cur = self.detail.as_ref().and_then(|d| self.rows.iter().position(|r| self.tasks[r.task].id == d.task.id));
        let next = match cur {
            Some(i) => (i as i32 + delta).clamp(0, self.rows.len() as i32 - 1) as usize,
            None => 0,
        };
        let id = self.tasks[self.rows[next].task].id.clone();
        self.open_task(cx, &id);
        self.mark_stage(cx);
    }

    // ---------- Reminders ----------

    fn poll_reminders(&mut self, cx: &mut Cx<Self>) {
        self.next_poll = Instant::now() + POLL;
        let now = dates::now_local();
        if let Err(e) = store::fire_due_reminders(&self.db, now) {
            eprintln!("lite-tasks: reminders: {e}");
            return;
        }
        let pending = match store::pending_reminders(&self.db, USER) {
            Ok(p) if !p.is_empty() => p,
            _ => return,
        };
        // Shown here: no other desktop shows them again.
        let ids: Vec<String> = pending.iter().map(|t| t.id.clone()).collect();
        let _ = store::ack_reminders(&self.db, USER, &ids);
        let w = REM_W.min(self.w - 24.0) - 28.0;
        for t in pending {
            if self.reminders.iter().any(|r| r.id == t.id) {
                continue;
            }
            let mut parts = Vec::new();
            if !t.due_time.is_empty() {
                parts.push(i18n::tf("plugin.tasks.notify.due", &[("time", &t.due_time)]));
            }
            if t.list_id != INBOX && !t.list_name.is_empty() {
                parts.push(t.list_name.clone());
            }
            let title = self.text.fit(&t.title, 14.0, Weight::Medium, w - 24.0);
            let sub = self.text.fit(&parts.join(" · "), 12.0, Weight::Regular, w);
            self.reminders.push(Reminder { id: t.id, title, sub });
        }
        cx.mark_area(self.id, self.reminders_area());
        self.reload_view(cx);
    }

    fn reminder_action(&mut self, cx: &mut Cx<Self>, i: usize, hit: Hit) {
        if i >= self.reminders.len() {
            return;
        }
        cx.mark_area(self.id, self.reminders_area());
        let rem = self.reminders.remove(i);
        self.fx.reset();
        let now = dates::now_local();
        let res = match hit {
            Hit::RemDone(_) => store::set_completed(&self.db, USER, &rem.id, true, now).map(|_| ()),
            Hit::RemSnooze(_) => store::snooze(&self.db, USER, &rem.id, SNOOZE_MINUTES, now).map(|_| ()),
            _ => Ok(()),
        };
        match res {
            Ok(()) => notify_widgets(),
            Err(e) => self.fail("plugin.tasks.toast.saveFailed", e),
        }
        if let Ok(Some(task)) = store::get_task(&self.db, USER, &rem.id) {
            let focus = self.focus;
            if let Some(d) = self.detail.as_mut().filter(|d| d.task.id == rem.id) {
                d.refresh(task, &self.lists, focus, &self.text);
                self.mark_detail(cx);
            }
        }
        self.reload_view(cx);
    }

    // ---------- Input ----------

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit, x: f32, y: f32) {
        // A click elsewhere ends typing in a field.
        let keeps = matches!(hit, Hit::Search | Hit::SearchClear | Hit::Quick | Hit::DField(_) | Hit::Modal | Hit::DlgName | Hit::DlgColor(_) | Hit::DlgIcon(_));
        if !keeps && !matches!(self.focus, Focus::None | Focus::DlgName) {
            self.blur(cx);
        }
        match hit {
            Hit::Back => match self.lay.back {
                Some(Back::CloseDetail) => self.close_detail(cx),
                Some(Back::Pane) => self.pane_back(cx),
                None => {}
            },
            Hit::NewTask => self.new_task(cx),
            Hit::NewList => self.open_list_dialog(cx, None),
            Hit::Refresh => {
                self.signature = 0;
                self.reload_view(cx);
            }
            Hit::More => self.toggle_more(cx),
            Hit::MoreRow(i) => {
                let chosen = self.top.menu_action(&self.fill(), i as usize);
                self.top.bar.close_menu();
                self.fx.reset();
                cx.mark(self.id);
                if let Some(h) = chosen {
                    self.press(cx, h, x, y);
                }
            }
            Hit::Search => {
                self.set_focus(cx, Focus::Search);
                if let Some(r) = self.top.field.filter(|_| x > 0.0) {
                    self.search.click(&self.text, field::search_parts(r, !self.search.is_empty()).field, x, 13.5);
                }
                self.mark_hit(cx, Hit::Search);
            }
            Hit::SearchClear => {
                self.search.set("");
                self.set_focus(cx, Focus::Search);
                if self.view == View::Search {
                    self.go(cx, View::Today);
                }
                cx.mark(self.id);
            }
            Hit::Nav(i) => {
                if let Some(v) = self.nav.get(i as usize).map(|n| n.view.clone()) {
                    self.go(cx, v);
                }
            }
            Hit::Quick => {
                self.set_focus(cx, Focus::Quick);
                if let Some(r) = self.rect_of(Hit::Quick) {
                    self.quick.click(&self.text, r, x, 14.0);
                }
                self.mark_hit(cx, Hit::Quick);
            }
            Hit::QuickAdd => self.quick_add(cx),
            Hit::ShowCompleted => {
                self.show_completed = !self.show_completed;
                self.reload();
                self.relayout(cx);
            }
            Hit::EditList | Hit::DeleteList => {
                if let View::List(id) = &self.view {
                    let id = id.clone();
                    if hit == Hit::EditList {
                        self.open_list_dialog(cx, Some(id));
                    } else {
                        self.confirm(cx, Confirm::DeleteList(id));
                    }
                }
            }
            Hit::Row(i) | Hit::Check(i) => {
                if let Some(id) = self.rows.get(i as usize).map(|r| self.tasks[r.task].id.clone()) {
                    if matches!(hit, Hit::Check(_)) {
                        self.toggle_done(cx, &id);
                    } else {
                        self.open_task(cx, &id);
                    }
                }
            }
            Hit::SnackAction => {
                if let Some(id) = self.snack.as_ref().and_then(|s| s.undo.clone()) {
                    self.undo(cx, &id);
                }
            }
            Hit::DDone | Hit::DDelete => {
                if let Some(id) = self.detail.as_ref().map(|d| d.task.id.clone()) {
                    if hit == Hit::DDone {
                        self.toggle_done(cx, &id);
                    } else {
                        self.confirm(cx, Confirm::DeleteTask(id));
                    }
                }
            }
            Hit::DClose => self.close_detail(cx),
            Hit::DField(F::Step(i)) => {
                let editing = matches!(self.detail.as_ref().and_then(|d| d.step_edit.as_ref()), Some((j, _)) if *j == i as usize);
                if !editing {
                    self.blur(cx);
                    if let Some(d) = &mut self.detail {
                        if let Some(s) = d.steps.get(i as usize) {
                            let mut f = TextField::new(&s.title);
                            f.max_len = 300;
                            d.step_edit = Some((i as usize, f));
                        }
                    }
                }
                self.set_focus(cx, Focus::D(F::Step(i)));
                self.click_field(cx, F::Step(i), x, y);
            }
            Hit::DField(f) => {
                self.set_focus(cx, Focus::D(f));
                self.click_field(cx, f, x, y);
            }
            Hit::DDue | Hit::DList | Hit::DRepeat => self.open_popup(cx, hit),
            Hit::DPrio(p) => self.save(cx, json!({ "priority": p })),
            Hit::DRemind => self.toggle_remind(cx),
            Hit::DStepCheck(i) | Hit::DStepRemove(i) => {
                let Some(d) = &mut self.detail else { return };
                let i = i as usize;
                if i >= d.steps.len() {
                    return;
                }
                if matches!(hit, Hit::DStepCheck(_)) {
                    d.steps[i].done = !d.steps[i].done;
                } else {
                    d.steps.remove(i);
                    d.step_edit = None;
                    self.fx.reset();
                }
                let steps = d.steps_json();
                self.save(cx, json!({ "subtasks": steps }));
            }
            Hit::Menu(i) => self.menu_pick(cx, i as usize),
            Hit::Pick(p) => self.pick(cx, p),
            Hit::DlgName => {
                self.set_focus(cx, Focus::DlgName);
                let r = self.rect_of(Hit::DlgName);
                if let (Some(Dialog::List { name, .. }), Some(r)) = (&mut self.dialog, r) {
                    name.click(&self.text, r, x, 14.0);
                }
                self.mark_hit(cx, Hit::DlgName);
            }
            Hit::DlgColor(i) | Hit::DlgIcon(i) => {
                if let Some(Dialog::List { color, icon, .. }) = &mut self.dialog {
                    if matches!(hit, Hit::DlgColor(_)) {
                        *color = i as usize;
                    } else {
                        *icon = i as usize;
                    }
                }
                cx.mark_area(self.id, self.dialog_rect());
            }
            Hit::DlgButton(0) => self.close_dialog(cx),
            Hit::DlgButton(_) => self.dialog_ok(cx),
            Hit::RemDone(i) | Hit::RemSnooze(i) | Hit::RemClose(i) => self.reminder_action(cx, i as usize, hit),
            Hit::Modal => {}
        }
    }

    /// Places the cursor of detail field `f` where it was clicked.
    fn click_field(&mut self, cx: &mut Cx<Self>, f: F, x: f32, y: f32) {
        let Some(body_top) = self.lay.detail.map(|r| r.1 - self.scroll_detail.offset().round()) else { return };
        let Some(d) = &mut self.detail else { return };
        // The hit rect may be cut by the scroll view: take the full one.
        let full = match f {
            F::Notes => {
                let n = d.lay.notes;
                d.notes.set_rect((n.0, n.1 + body_top, n.2, n.3), &self.text);
                d.notes.press(x, y, false, &self.text);
                d.notes.release();
                return self.mark_hit(cx, Hit::DField(f));
            }
            F::Title => d.lay.title,
            F::Time => d.lay.time,
            F::Every => d.lay.every.unwrap_or_default(),
            F::RemindAt => d.lay.remind_at.unwrap_or_default(),
            F::StepAdd => d.lay.step_add,
            F::Step(i) => d.lay.steps.get(i as usize).map(|s| (s.0 + 28.0, s.1 + 2.0, s.2 - 62.0, 30.0)).unwrap_or_default(),
        };
        let full = (full.0, full.1 + body_top, full.2, full.3);
        let size = if f == F::Title { 16.0 } else { 13.5 };
        if let Some(field) = d.field(f) {
            field.click(&self.text, full, x, size);
        }
        self.mark_hit(cx, Hit::DField(f));
    }

    fn key_detail(&mut self, cx: &mut Cx<Self>, f: F, k: Key) {
        let Some(d) = &mut self.detail else { return };
        if f == F::Notes {
            let before = d.notes.height(3);
            match d.notes.key(k, &self.text) {
                TaEvent::Changed | TaEvent::Cut(_) => {
                    self.pending.insert("notes".into(), json!(d.notes.text()));
                    self.save_at = Some(Instant::now() + Duration::from_millis(800));
                    if (d.notes.height(3) - before).abs() > 0.5 {
                        self.layout_detail();
                        self.mark_detail(cx);
                    } else {
                        self.mark_hit(cx, Hit::DField(F::Notes));
                    }
                }
                // No clipboard in Tasks: a copy or a paste only moves nothing.
                TaEvent::Moved | TaEvent::Copy(_) | TaEvent::Paste => self.mark_hit(cx, Hit::DField(F::Notes)),
                TaEvent::Submit => self.blur(cx),
                TaEvent::Ignored if k.code == keys::code::ESC => self.blur(cx),
                TaEvent::Ignored => {}
            }
            return;
        }
        let Some(field) = d.field(f) else { return };
        match field.key(k) {
            FieldEvent::Changed => {
                if f == F::Title {
                    let t = field.text().trim().to_string();
                    if !t.is_empty() {
                        self.pending.insert("title".into(), json!(t));
                        self.save_at = Some(Instant::now() + Duration::from_millis(600));
                    }
                }
                self.mark_hit(cx, Hit::DField(f));
            }
            FieldEvent::Moved => self.mark_hit(cx, Hit::DField(f)),
            FieldEvent::Submit if f == F::StepAdd => {
                let t = field.text().trim().to_string();
                if t.is_empty() {
                    return;
                }
                field.set("");
                d.steps.push(StepRow { id: String::new(), title: t, done: false, fitted: String::new() });
                let steps = d.steps_json();
                self.save(cx, json!({ "subtasks": steps }));
                if let Some(d) = &self.detail {
                    let r = d.lay.step_add;
                    self.scroll_detail.reveal(r.1, r.1 + r.3 + 12.0);
                }
            }
            FieldEvent::Submit => self.blur(cx),
            FieldEvent::Ignored if k.code == keys::code::ESC => {
                // Esc drops what was typed.
                field.focused = false;
                match f {
                    F::Title => {
                        let t = d.task.title.clone();
                        d.title.set(&t);
                        self.pending.remove("title");
                    }
                    F::Step(_) => d.step_edit = None,
                    F::StepAdd => d.step_add.set(""),
                    _ => {
                        let t = d.task.clone();
                        d.refresh(t, &self.lists, Focus::None, &self.text);
                    }
                }
                self.focus = Focus::None;
                self.layout_detail();
                self.mark_detail(cx);
            }
            FieldEvent::Ignored => {}
        }
    }

    fn key_dialog(&mut self, cx: &mut Cx<Self>, k: Key) {
        if k.code == keys::code::ESC {
            return self.close_dialog(cx);
        }
        if k.code == keys::code::ENTER {
            return self.dialog_ok(cx);
        }
        if let Some(Dialog::List { name, .. }) = &mut self.dialog {
            if matches!(name.key(k), FieldEvent::Changed | FieldEvent::Moved) {
                self.mark_hit(cx, Hit::DlgName);
            }
        }
    }

    fn key_search(&mut self, cx: &mut Cx<Self>, k: Key) {
        match self.search.key(k) {
            FieldEvent::Changed => {
                if !self.search.text().trim().is_empty() {
                    self.view = View::Search;
                    self.panes.show(Pane::Stage);
                    self.scroll_list.reset();
                    self.reload();
                    self.relayout(cx);
                } else if self.view == View::Search {
                    self.go(cx, View::Today);
                } else {
                    self.mark_hit(cx, Hit::Search);
                }
            }
            FieldEvent::Moved => self.mark_hit(cx, Hit::Search),
            FieldEvent::Submit => self.blur(cx),
            FieldEvent::Ignored if k.code == keys::code::ESC => {
                self.search.set("");
                self.blur(cx);
                if self.view == View::Search {
                    self.go(cx, View::Today);
                }
            }
            FieldEvent::Ignored => {}
        }
    }

    fn key_quick(&mut self, cx: &mut Cx<Self>, k: Key) {
        match self.quick.key(k) {
            FieldEvent::Changed => {
                let had = self.preview.is_empty();
                self.rebuild_preview();
                if had != self.preview.is_empty() {
                    // The rows make room for it, or take it back.
                    self.rebuild_rows();
                    self.fx.reset();
                }
                self.mark_stage(cx);
            }
            FieldEvent::Moved => self.mark_hit(cx, Hit::Quick),
            FieldEvent::Submit => self.quick_add(cx),
            FieldEvent::Ignored if k.code == keys::code::ESC => self.blur(cx),
            FieldEvent::Ignored => {}
        }
    }

    fn key_plain(&mut self, cx: &mut Cx<Self>, k: Key) {
        match k.code {
            keys::code::ESC if self.lay.back == Some(Back::Pane) => self.pane_back(cx),
            keys::code::ESC if self.detail.is_some() => self.close_detail(cx),
            keys::code::UP | keys::code::DOWN if k.alt => self.reorder(cx, if k.code == keys::code::UP { -1 } else { 1 }),
            keys::code::UP => self.step_selection(cx, -1),
            keys::code::DOWN => self.step_selection(cx, 1),
            keys::code::DELETE => {
                if let Some(id) = self.detail.as_ref().map(|d| d.task.id.clone()) {
                    self.confirm(cx, Confirm::DeleteTask(id));
                }
            }
            _ if k.ch == Some(' ') => {
                if let Some(id) = self.detail.as_ref().map(|d| d.task.id.clone()) {
                    self.toggle_done(cx, &id);
                }
            }
            _ => {}
        }
    }
}

impl Tasks {
    /// The top bar's window menu: the rail's views and lists, then New task
    /// and New list.
    fn menu_list(&self) -> Vec<(Hit, chrome::MenuEntry)> {
        let mut v: Vec<(Hit, chrome::MenuEntry)> = self
            .nav
            .iter()
            .enumerate()
            .map(|(i, n)| (Hit::Nav(i as u16), chrome::MenuEntry::section(0, n.label.as_str(), None, n.view == self.view)))
            .collect();
        v.push((Hit::NewTask, chrome::MenuEntry::action(0, i18n::t("plugin.tasks.action.newTask"), Some("ui/plus"))));
        v.push((Hit::Search, chrome::MenuEntry::action(0, i18n::t("plugin.tasks.search.placeholder"), Some("ui/search"))));
        v.push((Hit::Refresh, chrome::MenuEntry::action(0, i18n::t("plugin.tasks.action.refresh"), Some("ui/refresh"))));
        v.push((Hit::NewList, chrome::MenuEntry::action(0, i18n::t("plugin.tasks.action.newList"), Some("ui/folder-plus"))));
        use chrome::{Spot, Title};
        chrome::arrange(v, |h| match h {
            Hit::NewTask => Spot::new(Title::File).keys("Ctrl+N"),
            Hit::NewList => Spot::new(Title::File),
            Hit::Search => Spot::new(Title::Edit).keys("Ctrl+F"),
            Hit::Refresh => Spot::new(Title::View).keys("Ctrl+R"),
            _ => Spot::new(Title::View),
        })
    }
}

impl App for Tasks {
    fn window_menu(&self, _id: Id) -> Vec<chrome::MenuEntry> {
        chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        if let Some(hit) = chrome::pick(self.menu_list(), action) {
            self.press(cx, hit, 0.0, 0.0);
            cx.mark(self.id);
        }
    }

    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.hits);
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn configured(&mut self, cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.w = w as f32;
        self.h = h as f32;
        self.popup = None;
        if self.panes.resize(self.w) {
            self.settle_panes();
        }
        self.layout();
        self.retint(cx);
        if let Some(id) = self.open_later.take() {
            self.focus_task(cx, &id);
        }
    }

    /// `show` (a second start), `open <task id>` (a widget, a reminder) and
    /// `refresh` (the widget changed a task).
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if let Some(id) = msg.strip_prefix("open ") {
            if self.w > 0.0 {
                self.focus_task(cx, id.trim());
            } else {
                self.open_later = Some(id.trim().to_string());
            }
        } else if msg == "refresh" {
            self.refresh_from_outside(cx);
        }
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        self.blur(cx);
        self.flush_save();
        cx.destroy(id);
        cx.quit();
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.pointer = (x, y);
                let h = self.hit_at(x, y).filter(|h| *h != Hit::Modal);
                self.fx.hover(h);
            }
            Pointer::Leave => {
                self.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                // A press during a slide ends it; the panes at rest take the next one.
                if self.panes.running() {
                    self.panes.settle();
                    if self.settle_panes() {
                        self.layout();
                    }
                    cx.mark(id);
                    return;
                }
                let outside = match &self.popup {
                    Some(Popup::Menu(_, m)) => !m.contains(x, y),
                    Some(Popup::Date(p)) => !p.contains(x, y),
                    None => false,
                };
                if outside {
                    return self.close_popup(cx);
                }
                if self.top.bar.menu_open() && !self.top.bar.menu_contains(x, y) {
                    self.top.bar.close_menu();
                    self.fx.reset();
                    cx.mark(id);
                    return;
                }
                match self.hit_at(x, y) {
                    Some(h) => self.press(cx, h, x, y),
                    // The top stands for a title bar: dragging it moves the window.
                    None if y < top::H => {
                        self.blur(cx);
                        cx.begin_move(id);
                    }
                    None if self.dialog.is_none() => self.blur(cx),
                    None => {}
                }
            }
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                if let Some(Popup::Menu(_, m)) = &mut self.popup {
                    if m.contains(x, y) && m.scroll(dy) {
                        let r = m.rect;
                        cx.mark_area(id, inflate(r, 14.0));
                    }
                    return;
                }
                if self.popup.is_some() || self.dialog.is_some() || self.top.bar.menu_open() {
                    return;
                }
                let detail_body = self.lay.detail.filter(|_| self.pane_live(Pane::Detail));
                if self.lay.rail.filter(|r| inside(*r, x, y) && self.pane_live(Pane::Rail)).is_some() {
                    if self.scroll_rail.by(dy) {
                        self.mark_rail_moved(cx);
                    }
                } else if let Some(r) = self.lay.stage.filter(|r| inside(*r, x, y) && self.pane_live(Pane::Stage)) {
                    if self.scroll_list.by(dy) {
                        self.mark_scrolled(cx, r, &self.scroll_list);
                    }
                } else if let Some(r) = detail_body.filter(|r| inside(*r, x, y)) {
                    if self.scroll_detail.by(dy) {
                        self.mark_scrolled(cx, r, &self.scroll_detail);
                    }
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if self.dialog.is_some() {
            return self.key_dialog(cx, k);
        }
        if self.popup.is_some() {
            if k.code == keys::code::ESC {
                self.close_popup(cx);
            }
            return;
        }
        if self.top.bar.menu_open() {
            if k.code == keys::code::ESC {
                self.toggle_more(cx);
            }
            return;
        }
        if k.ctrl && !k.alt {
            match k.letter {
                Some('n') => return self.new_task(cx),
                Some('f') => {
                    if self.lay.back == Some(Back::CloseDetail) || self.panes.is_stacked() && self.panes.top() == Pane::Detail {
                        self.close_detail(cx);
                    }
                    return self.set_focus(cx, Focus::Search);
                }
                Some('r') => {
                    self.signature = 0;
                    return self.reload_view(cx);
                }
                _ => {}
            }
        }
        match self.focus {
            Focus::Search => self.key_search(cx, k),
            Focus::Quick => self.key_quick(cx, k),
            Focus::D(f) => self.key_detail(cx, f, k),
            Focus::DlgName => {}
            Focus::None => self.key_plain(cx, k),
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        // A pane sliding: the body repaints each frame until it rests.
        if self.panes.tick() {
            if !self.panes.running() && self.settle_panes() {
                self.layout();
            }
            cx.mark(self.id);
        }
        if self.save_at.is_some_and(|t| now >= t) {
            self.flush_save();
            self.mark_stage(cx);
            self.mark_rail(cx);
        }
        if self.reload_at.is_some_and(|t| now >= t) {
            self.reload_view(cx);
        }
        if self.snack.as_ref().is_some_and(|s| now >= s.until) {
            self.hide_snack(cx);
        }
        if now >= self.next_poll && self.w > 0.0 {
            self.poll_reminders(cx);
        }
        if now >= self.next_refresh {
            self.next_refresh = now + REFRESH;
            if self.pending.is_empty() {
                self.reload_view(cx);
            }
        }
        for r in self.snack_marks.drain(..) {
            cx.mark_area(self.id, r);
        }
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            self.mark_hit(cx, h);
        }
        // In a narrow window all have the same place: the one that shows.
        if self.pane_live(Pane::Rail) {
            self.mark_rail_moved(cx);
        }
        if let Some(r) = self.lay.stage.filter(|_| self.pane_live(Pane::Stage)) {
            self.mark_scrolled(cx, r, &self.scroll_list);
        }
        if let Some(r) = self.lay.detail.filter(|_| self.pane_live(Pane::Detail)) {
            self.mark_scrolled(cx, r, &self.scroll_detail);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.panes.running() || self.fx_running || self.scroll_rail.running() || self.scroll_list.running() || self.scroll_detail.running()
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut t = self.next_poll.min(self.next_refresh);
        for x in [self.save_at, self.reload_at, self.snack.as_ref().map(|s| s.until)].into_iter().flatten() {
            t = t.min(x);
        }
        Some(t.saturating_duration_since(now) + Duration::from_millis(5))
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        cx.mark_all();
    }
}

fn main() {
    // `lite-tasks --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    lite_core::theme::init();
    theme::register(KEYS);
    i18n::load(APP, include_str!("../i18n/en.json"));
    let path = lite_core::paths::data_dir("tasks").join("tasks.db");
    let db = Db::open_file(&path).unwrap_or_else(|e| {
        eprintln!("lite-tasks: {}: {e}", path.display());
        std::process::exit(1);
    });
    if let Err(e) = db.migrate(MIGRATIONS) {
        eprintln!("lite-tasks: migrations: {e}");
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--widgets") {
        widget::run(db);
        return;
    }
    // `lite-tasks open <id>`: open that task (a widget asks this when the app is
    // not running, with the command as one argument). Already running: hand the
    // request over.
    let line = args.join(" ");
    let open_later = line.strip_prefix("open ").map(str::trim).filter(|id| !id.is_empty()).map(str::to_string);
    let msg = open_later.as_ref().map(|id| format!("open {id}")).unwrap_or_else(|| "show".into());
    if app::send(APP, &msg) {
        return;
    }
    app::run(APP, |cx: &mut Cx<Tasks>| {
        let title = i18n::t("plugin.tasks.app").to_string();
        let id = cx.open_window(WindowSpec { app_id: APP, title, size: (1000, 640), min_size: (320, 400) });
        cx.set_window_controls(id, Some(top::CY));
        cx.set_tint(id, Some(OWN));
        let mut quick = TextField::new("");
        quick.max_len = 500;
        let mut search = TextField::new("");
        search.max_len = 200;
        let mut t = Tasks {
            id,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            db,
            lists: Vec::new(),
            counts: Counts::default(),
            view: View::Today,
            tasks: Vec::new(),
            show_completed: false,
            panes: {
                let mut p = PaneStack::new(&[Pane::Rail, Pane::Stage, Pane::Detail]).max_width(STACKED);
                // The window opens on the tasks; Back shows the lists.
                p.show(Pane::Stage);
                p
            },
            detail: None,
            lay: Layout::default(),
            top: Top::default(),
            was_barred: false,
            page: PageTitle::default(),
            nav: Vec::new(),
            lists_head: (0.0, String::new()),
            rows: Vec::new(),
            heads: Vec::new(),
            search,
            quick,
            preview: Vec::new(),
            focus: Focus::None,
            scroll_rail: Scroll::default(),
            scroll_list: Scroll::default(),
            scroll_detail: Scroll::default(),
            popup: None,
            dialog: None,
            snack: None,
            empty: Empty::default(),
            snack_marks: Vec::new(),
            reminders: Vec::new(),
            hits: Vec::new(),
            modal_from: 0,
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
            signature: 0,
            pending: serde_json::Map::new(),
            save_at: None,
            reload_at: None,
            next_poll: Instant::now(),
            next_refresh: Instant::now() + REFRESH,
            open_later,
        };
        t.reload();
        t
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_cuts_to_the_area() {
        assert_eq!(clip((0.0, 0.0, 10.0, 10.0), (5.0, 5.0, 10.0, 10.0)), Some((5.0, 5.0, 5.0, 5.0)));
        assert_eq!(clip((0.0, 0.0, 4.0, 4.0), (5.0, 5.0, 10.0, 10.0)), None);
    }

    #[test]
    fn counts_read_the_store_json() {
        let c = Counts::read(&json!({ "today": 2, "overdue": 1, "upcoming": 3, "lists": { "inbox": 4, "x": 1 } }));
        assert_eq!((c.today, c.overdue, c.upcoming), (2, 1, 3));
        assert_eq!(c.list("inbox"), 4);
        assert_eq!(c.list("nope"), 0);
    }
}
