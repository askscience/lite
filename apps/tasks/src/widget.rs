//! `lite-tasks --widgets`: the "To do" desktop widget (LiteAura's `widget.js`).
//!
//! One process draws every placed `todo` widget on its own bottom-layer surface
//! (see `lite_core::widgets::Host`), with no window. Sizes:
//!
//! - 2x2: a checklist of open tasks, one line each (overdue titles in red);
//! - 2x4: the same with the due date under each title;
//! - 4x2: two columns, the due date at the end of the line.
//!
//! Open tasks come due first. The box ticks a task off through the core (tap again
//! within a moment to undo), the title opens it in the window (`open <id>`), the
//! header opens the app. `config.list` limits a widget to one list. Data is read
//! again on `refresh` (the app sends it after every change it saves) and every
//! minute, as due times move with the clock; `reload` re-reads the layout.

use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_core::widgets::{self as lw, Host, Item};
use lite_tasks_core::dates;
use lite_tasks_core::store::{self, Filter, Task, TaskList};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::color::fade;
use lite_ui::{i18n, inside, theme, Canvas, Text, Weight, R};

use crate::icons::{self, Icon};
use crate::model::{self, DueTone};
use lite_ui::field;
use crate::{APP, USER};

const REFRESH: Duration = Duration::from_secs(60);
/// How long a ticked task stays (checked) before it leaves the list.
const SETTLE: Duration = Duration::from_millis(1600);
/// Most open tasks read at once (LiteAura asks for 60 per widget).
const LIMIT: i64 = 200;
const PAD_X: f32 = 16.0;
const PAD_Y: f32 = 14.0;
const HEAD_H: f32 = 16.0;
const BOX: f32 = 20.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Head,
    Check(usize),
    Open(usize),
    Empty,
}

/// A laid-out row: texts are fitted once, here, not in `paint`.
struct Row {
    /// Index into `Widgets::tasks`.
    task: usize,
    r: R,
    title: String,
    title_w: f32,
    due: String,
    due_w: f32,
    tone: DueTone,
    overdue: bool,
}

/// One placed widget.
struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    label: String,
    count: String,
    rows: Vec<Row>,
    /// The empty state: the message and the button's label and rectangle.
    empty: Option<(String, String, R)>,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
}

struct Widgets {
    host: Host,
    db: Db,
    text: Text,
    lists: Vec<TaskList>,
    /// Open tasks, due first; ticked ones stay until they settle.
    tasks: Vec<Task>,
    /// Ticked task ids and when they leave.
    ticked: Vec<(String, Instant)>,
    surfs: Vec<Surf>,
    next_refresh: Instant,
    /// A reload asked for while ticks settle.
    reload_later: bool,
}

/// Due tasks first (by date, then timed before untimed, then time), the rest in
/// their order (LiteAura's `dueFirst`). Arguments: (date, time) of each.
fn due_order(a: (&str, &str), b: (&str, &str)) -> std::cmp::Ordering {
    let ((da, ta), (db, tb)) = (a, b);
    if da.is_empty() != db.is_empty() {
        return if da.is_empty() { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Less };
    }
    da.cmp(db).then(ta.is_empty().cmp(&tb.is_empty())).then(ta.cmp(tb))
}

fn due_first(tasks: &mut [Task]) {
    // A stable sort keeps the store's order among equals.
    tasks.sort_by(|a, b| due_order((&a.due_date, &a.due_time), (&b.due_date, &b.due_time)));
}

impl Widgets {
    fn load(&mut self) {
        self.reload_later = false;
        let now = dates::now_local();
        self.lists = store::lists(&self.db, USER).unwrap_or_default();
        let f = Filter { view: "all".into(), limit: LIMIT, ..Default::default() };
        let mut tasks = store::query_tasks(&self.db, USER, &f, now).unwrap_or_default();
        tasks.retain(|t| !t.is_done());
        due_first(&mut tasks);
        self.tasks = tasks;
        self.ticked.clear();
    }

    fn surf_mut(&mut self, id: Id) -> Option<&mut Surf> {
        self.surfs.iter_mut().find(|s| s.id == id)
    }

    /// Lays out every surface again (data or language changed).
    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    fn layout(&mut self, i: usize) {
        let now = dates::now_local();
        let today = now.date();
        let s = &mut self.surfs[i];
        s.rows.clear();
        s.hits.clear();
        s.empty = None;
        if s.w <= 0.0 {
            return;
        }
        let f = lw::FRAME as f32;
        let card = (f, f, s.w - 2.0 * f, s.h - 2.0 * f);
        let c = (card.0 + PAD_X, card.1 + PAD_Y, card.2 - 2.0 * PAD_X, card.3 - 2.0 * PAD_Y);
        let list = s.item.config.get("list").and_then(|v| v.as_str()).filter(|l| !l.is_empty()).map(str::to_string);
        let label = match list.as_deref().and_then(|id| self.lists.iter().find(|l| l.id == id)) {
            Some(l) => model::list_name(&l.id, &l.name),
            None => i18n::t("plugin.tasks.widget.tasks").to_string(),
        };
        let open: Vec<usize> = (0..self.tasks.len()).filter(|&k| list.as_ref().is_none_or(|id| self.tasks[k].list_id == *id)).collect();
        s.count = open.len().to_string();
        let count_w = self.text.width(&s.count, 11.5, Weight::Medium);
        s.label = self.text.fit(&label.to_uppercase(), 11.5, Weight::Medium, c.2 - 20.0 - count_w - 8.0);
        s.hits.push(((card.0, card.1, card.2, PAD_Y + HEAD_H + 4.0), Hit::Head));
        let top = c.1 + HEAD_H + 8.0;
        let area = (c.0, top, c.2, c.1 + c.3 - top);
        if open.is_empty() {
            let msg = i18n::t("plugin.tasks.widget.allDone").to_string();
            let action = i18n::t("plugin.tasks.widget.openTasks").to_string();
            let bw = (self.text.width(&action, 13.0, Weight::Medium) + 28.0).min(area.2);
            let action = self.text.fit(&action, 13.0, Weight::Medium, bw - 28.0);
            // Icon 22, text 16, button 30, gaps 8: centered in the area.
            let y0 = area.1 + (area.3 - (22.0 + 8.0 + 16.0 + 8.0 + 30.0)) / 2.0;
            let b = (area.0 + (area.2 - bw) / 2.0, y0 + 54.0, bw, 30.0);
            s.hits.push((b, Hit::Empty));
            s.empty = Some((self.text.fit(&msg, 13.0, Weight::Regular, area.2), action, b));
            return;
        }
        let wide = s.item.w >= 4;
        let with_due = s.item.h >= 3 || wide;
        // Two columns unless the card is narrow (LiteAura: a container of 400 px).
        let cols = if wide && card.2 > 400.0 { 2 } else { 1 };
        let col_gap = 16.0;
        let col_w = (area.2 - (cols - 1) as f32 * col_gap) / cols as f32;
        let stacked = with_due && !wide;
        let (row_h, gap) = if stacked { (40.0, 6.0) } else { (22.0, 4.0) };
        let lines = (((area.3 + gap) / (row_h + gap)).floor() as usize).max(1);
        for (n, &k) in open.iter().take(lines * cols).enumerate() {
            let t = &self.tasks[k];
            let (col, line) = (n % cols, n / cols);
            let r = (area.0 + col as f32 * (col_w + col_gap), area.1 + line as f32 * (row_h + gap), col_w, row_h);
            let room = col_w - BOX - 9.0 - 4.0;
            let (due, tone) = model::due_info(t, today, t.is_overdue(now));
            let (due, due_w) = if with_due && !due.is_empty() {
                let max = if wide { room * 0.45 } else { room };
                let d = self.text.fit(&due, 12.0, Weight::Regular, max);
                let w = self.text.width(&d, 12.0, Weight::Regular);
                (d, w)
            } else {
                (String::new(), 0.0)
            };
            let title_room = if wide && !due.is_empty() { room - due_w - 8.0 } else { room };
            let title = self.text.fit(&t.title, 14.0, Weight::Regular, title_room);
            let title_w = self.text.width(&title, 14.0, Weight::Regular);
            let overdue = !with_due && tone == DueTone::Overdue;
            s.hits.push(((r.0 - 4.0, r.1 - 1.0, BOX + 8.0, BOX + 4.0), Hit::Check(s.rows.len())));
            s.hits.push(((r.0 + BOX + 9.0, r.1, r.2 - BOX - 9.0, r.3), Hit::Open(s.rows.len())));
            s.rows.push(Row { task: k, r, title, title_w, due, due_w, tone, overdue });
        }
    }

    fn hit_at(&self, i: usize, x: f32, y: f32) -> Option<Hit> {
        self.surfs[i].hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn rect_of(s: &Surf, h: Hit) -> Option<R> {
        s.hits.iter().find(|(_, k)| *k == h).map(|(r, _)| match h {
            // A row repaints whole: the check and the title change together.
            Hit::Check(n) | Hit::Open(n) => {
                let row = s.rows[n].r;
                (row.0 - 6.0, row.1 - 2.0, row.2 + 12.0, row.3 + 4.0)
            }
            _ => (r.0 - 2.0, r.1 - 2.0, r.2 + 4.0, r.3 + 4.0),
        })
    }

    fn set_hover(&mut self, cx: &mut Cx<Self>, i: usize, h: Option<Hit>) {
        let s = &mut self.surfs[i];
        if s.hover == h {
            return;
        }
        for k in [s.hover, h].into_iter().flatten() {
            if let Some(r) = Self::rect_of(s, k) {
                cx.mark_area(s.id, r);
            }
        }
        s.hover = h;
    }

    fn is_ticked(&self, id: &str) -> bool {
        self.ticked.iter().any(|(t, _)| t == id)
    }

    /// Ticks a task off, or back on while it settles.
    fn toggle(&mut self, cx: &mut Cx<Self>, k: usize) {
        let id = self.tasks[k].id.clone();
        let done = !self.is_ticked(&id);
        let now = dates::now_local();
        if store::set_completed(&self.db, USER, &id, done, now).is_err() {
            return;
        }
        if done {
            self.ticked.push((id, Instant::now() + SETTLE));
        } else {
            self.ticked.retain(|(t, _)| *t != id);
        }
        lite_core::bus::send(APP, "refresh");
        for s in &self.surfs {
            if let Some(row) = s.rows.iter().find(|r| r.task == k) {
                cx.mark_area(s.id, (row.r.0 - 6.0, row.r.1 - 2.0, row.r.2 + 12.0, row.r.3 + 4.0));
            }
        }
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        let fresh = self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            cx.quit();
            return;
        }
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in &self.host.shown {
            match self.surfs.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.item = item.clone(),
                None => self.surfs.push(Surf {
                    id: *id,
                    item: item.clone(),
                    w: 0.0,
                    h: 0.0,
                    label: String::new(),
                    count: String::new(),
                    rows: Vec::new(),
                    empty: None,
                    hits: Vec::new(),
                    hover: None,
                }),
            }
        }
        for id in fresh {
            if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
                self.layout(i);
                cx.mark(id);
            }
        }
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        let th = theme::current();
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        let danger = th.color("palette.danger");
        let accent = th.color("palette.accent");
        let ink = th.color("palette.background");
        let warn = th.color("tasks.warn");
        let s = &self.surfs[i];
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        let card = lw::paint_card(cv, s.w, s.h);
        let c = (card.0 + PAD_X, card.1 + PAD_Y, card.2 - 2.0 * PAD_X, card.3 - 2.0 * PAD_Y);
        // Head: icon, label, count.
        let hy = c.1 + HEAD_H / 2.0;
        let head_col = if s.hover == Some(Hit::Head) { fg } else { th.color("widget.title") };
        icons::draw(cv, Icon::Check, c.0 + 6.5, hy, 13.0, head_col);
        let base = (hy + 11.5 * 0.36).round();
        self.text.draw(cv, &s.label, c.0 + 20.0, base, 11.5, Weight::Medium, head_col);
        let cw = self.text.width(&s.count, 11.5, Weight::Medium);
        self.text.draw(cv, &s.count, c.0 + c.2 - cw, base, 11.5, Weight::Medium, muted);
        if let Some((msg, action, b)) = &s.empty {
            let top = b.1 - 54.0;
            let mid = c.0 + c.2 / 2.0;
            icons::draw(cv, Icon::Check, mid, top + 11.0, 22.0, muted);
            let mw = self.text.width(msg, 13.0, Weight::Regular);
            self.text.draw(cv, msg, mid - mw / 2.0, top + 30.0 + 12.0, 13.0, Weight::Regular, muted);
            let hover = s.hover == Some(Hit::Empty);
            fill_rrect(cv, b.0, b.1, b.2, b.3, b.3 / 2.0, if hover { fade(fg, 0.85) } else { fg });
            let aw = self.text.width(action, 13.0, Weight::Medium);
            self.text.draw(cv, action, b.0 + (b.2 - aw) / 2.0, (b.1 + b.3 / 2.0 + 13.0 * 0.36).round(), 13.0, Weight::Medium, ink);
            return;
        }
        let wide = s.item.w >= 4;
        for (n, row) in s.rows.iter().enumerate() {
            let r = row.r;
            if !cv.visible(r.0 - 6.0, r.1 - 2.0, r.2 + 12.0, r.3 + 4.0) {
                continue;
            }
            let t = &self.tasks[row.task];
            let done = self.ticked.iter().any(|(id, _)| *id == t.id);
            let (border, width) = match t.priority {
                3 => (Some(danger), 2.0),
                2 => (Some(warn), 1.5),
                _ => (None, 1.5),
            };
            let hover_box = if s.hover == Some(Hit::Check(n)) { 1.0 } else { 0.0 };
            field::text_box(cv, (r.0, r.1 + 2.0, BOX, BOX), done, border, width, ink, hover_box);
            let tx = r.0 + BOX + 9.0;
            let base = r.1 + 2.0 + 14.0;
            let col = if done {
                muted
            } else if row.overdue {
                danger
            } else {
                fg
            };
            self.text.draw(cv, &row.title, tx, base, 14.0, Weight::Regular, col);
            if done {
                fill_rect(cv, tx, base - 4.5, row.title_w, 1.0, muted);
            } else if s.hover == Some(Hit::Open(n)) {
                fill_rect(cv, tx, base + 2.0, row.title_w, 1.0, fade(fg, 0.35));
            }
            if !row.due.is_empty() {
                let dc = match row.tone {
                    DueTone::Overdue => danger,
                    DueTone::Today => accent,
                    DueTone::Plain => muted,
                };
                if wide {
                    self.text.draw(cv, &row.due, r.0 + r.2 - row.due_w, base, 12.0, Weight::Regular, dc);
                } else {
                    self.text.draw(cv, &row.due, tx, base + 18.0, 12.0, Weight::Regular, dc);
                }
            }
        }
    }
}

impl App for Widgets {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
            self.paint_surf(i, cv);
        }
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if let Some(s) = self.surf_mut(id) {
            if (s.w, s.h) == (w as f32, h as f32) {
                return;
            }
            s.w = w as f32;
            s.h = h as f32;
        }
        if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
            self.layout(i);
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.hit_at(i, x, y);
                self.set_hover(cx, i, h);
            }
            Pointer::Leave => self.set_hover(cx, i, None),
            Pointer::Release { button: BTN_LEFT, x, y } => match self.hit_at(i, x, y) {
                Some(Hit::Head) | Some(Hit::Empty) => lw::open_app(APP, None),
                Some(Hit::Check(n)) => {
                    let k = self.surfs[i].rows[n].task;
                    self.toggle(cx, k);
                }
                Some(Hit::Open(n)) => {
                    let k = self.surfs[i].rows[n].task;
                    lw::open_app(APP, Some(&format!("open {}", self.tasks[k].id)));
                }
                None => {}
            },
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "reload" => self.sync(cx),
            "refresh" => {
                if self.ticked.is_empty() {
                    self.load();
                    self.layout_all(cx);
                } else {
                    self.reload_later = true;
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        let settled = !self.ticked.is_empty() && self.ticked.iter().all(|(_, t)| now >= *t);
        if settled || (self.ticked.is_empty() && (now >= self.next_refresh || self.reload_later)) {
            self.next_refresh = now + REFRESH;
            self.load();
            self.layout_all(cx);
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut t = self.next_refresh;
        if let Some(last) = self.ticked.iter().map(|(_, t)| *t).max() {
            t = t.min(last);
        }
        Some(t.saturating_duration_since(now) + Duration::from_millis(5))
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        icons::clear();
        self.layout_all(cx);
    }
}

/// Runs the widget process until no `todo` widget is placed.
pub fn run(db: Db) {
    // One process draws them all: a second start only asks the first to re-read.
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    app::run(&lw::bus_name(APP), |cx: &mut Cx<Widgets>| {
        let mut w = Widgets {
            host: Host::default(),
            db,
            text: Text::new(),
            lists: Vec::new(),
            tasks: Vec::new(),
            ticked: Vec::new(),
            surfs: Vec::new(),
            next_refresh: Instant::now() + REFRESH,
            reload_later: false,
        };
        w.load();
        w.sync(cx);
        w
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn due_first_orders_like_liteaura() {
        let mut v = [("a", "", ""), ("b", "2026-12-22", ""), ("c", "2026-12-21", "18:00"), ("d", "2026-12-22", "09:00"), ("e", "", "")];
        v.sort_by(|x, y| due_order((x.1, x.2), (y.1, y.2)));
        let ids: Vec<&str> = v.iter().map(|t| t.0).collect();
        assert_eq!(ids, ["c", "d", "b", "a", "e"]);
    }
}
